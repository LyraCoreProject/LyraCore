//! `convert` gives the Shards of a stopped Realm new rules, and `start` refuses a Realm that needs it.

use crate::{control_db::ControlDb, StandaloneEnv};
use anyhow::{ensure, Context, Result};
use clap::{ArgMatches, CommandFactory, FromArgMatches};
use spacetimedb::config::LogConfig;
use spacetimedb::host::native::{convert::Conversion, watchdog};
use spacetimedb::messages::control_db::{Database, HostType};
use spacetimedb::startup::{configure_tracing, TracingOptions};
use spacetimedb_paths::{server::ServerDataDir, standalone::StandaloneDataDirExt};
use std::sync::Arc;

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
    let mut conversion = Conversion::new(data_dir, args.rules).await?;

    let mut shards = Vec::new();
    let mut refusals = Vec::new();
    for (name, database, replica_id) in leaders(&control_db)? {
        println!("{name}: trying the new rules");
        match conversion.check(&database, replica_id).await {
            Ok(changes) => shards.push((name, database, replica_id, changes)),
            Err(error) => refusals.push(format!("{name}: {error:#}")),
        }
    }
    ensure!(
        refusals.is_empty(),
        "{}\nNothing was changed.",
        refusals.join("\n")
    );
    if args.check {
        for (name, .., changes) in shards {
            let answer = if changes { "takes" } else { "already has" };
            println!("{name}: {answer} the new rules");
        }
        return Ok(());
    }
    // The log ends the process when it cannot write, so the advice comes from here.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        eprintln!("Error: not every Shard was saved. If the disk is full, free some space and run the command again. After any other disk error, go back to your copy of the data directory");
        hook(panic);
    }));
    for (name, database, replica_id, changes) in shards {
        if changes {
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
