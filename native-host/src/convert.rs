//! `convert` gives the Shards of a stopped Realm new rules, and `start` refuses a Realm that needs it.

use crate::{control_db::ControlDb, StandaloneEnv};
use anyhow::{ensure, Context, Result};
use clap::{ArgMatches, CommandFactory, FromArgMatches};
use spacetimedb::config::LogConfig;
use spacetimedb::host::native::{convert::Conversion, damage::damaged_after, watchdog};
use spacetimedb::messages::control_db::{Database, HostType};
use spacetimedb::startup::{configure_tracing, TracingOptions};
use spacetimedb_fs_utils::available_space;
use spacetimedb_paths::{server::ServerDataDir, standalone::StandaloneDataDirExt};
use std::sync::{
    atomic::{AtomicBool, Ordering::Relaxed},
    Arc,
};

/// Free space for all that a save writes beside the logs of the Shards.
const RESERVE: u64 = 64 << 20;

/// Gives every Shard of a stopped Realm new native rules, also in place of the WASM Module of
/// LyraCore 0.1.
///
/// The Shards keep their rows. The command first tries the change on every Shard, and saves nothing if
/// one of them refuses. If it is interrupted later, run it again. It makes no backup, and LyraCore 0.1
/// cannot open a converted Shard: copy the data directory first.
///
/// LYRACORE_RULES_DIR names the directory of the installed rules.
#[derive(clap::Parser)]
#[command(name = "convert")]
struct Args {
    /// The data directory of the Realm
    #[arg(long)]
    data_dir: ServerDataDir,

    /// The SHA-256 of the installed library
    #[arg(long)]
    rules: String,

    /// Only try the change
    #[arg(long)]
    check: bool,
}

pub fn cli() -> clap::Command {
    Args::command()
}

pub async fn exec(args: &ArgMatches) -> Result<()> {
    let args = Args::from_arg_matches(args)?;
    let data_dir = Arc::new(args.data_dir);
    ensure!(
        data_dir.control_db().0.is_dir(),
        "{} holds no Realm",
        data_dir.display()
    );
    configure_tracing(TracingOptions {
        config: LogConfig {
            directives: vec!["warn".into()],
            ..Default::default()
        },
        ..Default::default()
    });
    let _held = data_dir.pid_file().context("the Realm must be stopped")?;
    let control_db = ControlDb::new(&data_dir.control_db())?;
    // The engine ends the process when it cannot read or write a log, so the advice comes from here.
    static SAVING: AtomicBool = AtomicBool::new(false);
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        eprintln!(
            "Error: {}",
            if SAVING.load(Relaxed) {
                "not every Shard was saved. If the disk is full, free some space and run the command \
                 again. Otherwise go back to your copy of the data directory"
            } else {
                "the new rules could not be tried. Nothing was changed. If the files of the Realm are \
                 damaged, go back to your copy of the data directory"
            }
        );
        hook(panic);
    }));
    let mut conversion = Conversion::new(data_dir.clone(), args.rules)
        .await
        .context("the new rules cannot be used. Nothing was changed")?;

    let mut shards = Vec::new();
    let mut refusals = Vec::new();
    for (name, database, replica_id) in leaders(&control_db)? {
        println!("{name}: trying the new rules");
        let log = data_dir.replica(replica_id).commit_log();
        // The check gives the reason if the log cannot be read at all.
        if let Ok(Some(last)) = damaged_after(log).await {
            eprintln!("{}", damaged(&name, last));
        }
        match conversion.check(&database, replica_id).await {
            Ok(growth) => shards.push((name, database, replica_id, growth)),
            Err(error) => refusals.push(format!("{name}: {error:#}")),
        }
    }
    ensure!(
        refusals.is_empty(),
        "{}\nNothing was changed.",
        refusals.join("\n")
    );
    if args.check {
        for (name, .., growth) in shards {
            let answer = growth.map_or("already has", |_| "takes");
            println!("{name}: {answer} the new rules");
        }
        return Ok(());
    }
    let growth: u64 = shards.iter().filter_map(|(.., growth)| *growth).sum();
    if growth > 0 {
        enough_space(available_space(&*data_dir)?, growth + RESERVE)?;
    }
    SAVING.store(true, Relaxed);
    for (name, database, replica_id, growth) in shards {
        if growth.is_some() {
            println!("{name}: saving");
            conversion
                .save(&database, replica_id)
                .await
                .with_context(|| {
                    format!("{name} was not saved. Run the command again to finish")
                })?;
        }
        // `start` trusts this, so it comes after the Shard.
        if database.host_type != HostType::Native {
            control_db.set_host_type(database, HostType::Native)?;
        }
        println!("{name}: has the new rules");
    }
    Ok(())
}

fn enough_space(free: u64, needed: u64) -> Result<()> {
    ensure!(
        free >= needed,
        "the disk has {} MiB free, and the change needs {} MiB. Free {} MiB and run the command again.\n\
         Nothing was changed.",
        free >> 20,
        needed.div_ceil(1 << 20),
        (needed - free).div_ceil(1 << 20),
    );
    Ok(())
}

/// The CLI looks for "the log is damaged after transaction" on stderr.
fn damaged(name: &str, last: u64) -> String {
    format!(
        "{name}: the log is damaged after transaction {last}. It goes on after that, but the rest \
         cannot be read. Those changes are lost"
    )
}

/// Names each Shard with a damaged log. The Shard then opens without what follows the damage.
pub async fn report_damage(ctx: &StandaloneEnv) -> Result<()> {
    for (name, _, replica_id) in leaders(&ctx.control_db)? {
        let log = ctx.data_dir().replica(replica_id).commit_log();
        // A log that cannot be read at all only stops its own Shard, when that opens.
        if let Ok(Ok(Some(last))) = tokio::spawn(damaged_after(log)).await {
            log::warn!("{}", damaged(&name, last));
        }
    }
    Ok(())
}

/// Every Shard with its name and the id of its replica.
fn leaders(control_db: &ControlDb) -> Result<Vec<(String, Database, u64)>> {
    let mut shards = Vec::new();
    for replica in control_db.get_replicas()? {
        if !replica.leader {
            continue;
        }
        if let Some(database) = control_db.get_database_by_id(replica.database_id)? {
            let identity = database.database_identity;
            let names = control_db.spacetime_reverse_dns(&identity)?;
            let name = names.first().map(ToString::to_string);
            shards.push((name.unwrap_or(identity.to_string()), database, replica.id));
        }
    }
    Ok(shards)
}

/// Ends a Host with native rules, and its watchdog, before any Shard of a LyraCore 0.1 Realm opens.
pub fn require_native(ctx: &StandaloneEnv) -> Result<()> {
    if std::env::var_os("LYRACORE_RULES_DIR").is_none() {
        return Ok(());
    }
    let shards = leaders(&ctx.control_db)?.into_iter();
    let old: Vec<_> = shards
        .filter(|(_, database, _)| database.host_type != HostType::Native)
        .map(|(name, ..)| name)
        .collect();
    if old.is_empty() {
        return Ok(());
    }
    // The CLI looks for the first sentence.
    eprintln!(
        "Error: this Realm still has the rules of LyraCore 0.1 and must be converted first. \
         The update to 0.2 does that and keeps the data. Nothing was changed. Shards: {}",
        old.join(", ")
    );
    std::process::exit(watchdog::REFUSED);
}
