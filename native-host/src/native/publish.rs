use super::{
    Actor, Image, Instance, callbacks,
    tx::{Tables, World},
};
use crate::host::module_host::ModuleWithInstance;
use crate::module_host_context::ModuleCreationContext;
use crate::util::jobs::AllocatedJobCore;
use anyhow::{Context, Result, bail, ensure};
use bytes::Bytes;
use lyracore_rules_abi as abi;
use openssl::sha::Sha256;
use spacetimedb_datastore::{
    locking_tx_datastore::state_view::StateView, system_tables::ModuleKind, traits::Program,
};
use spacetimedb_lib::{RawModuleDef, bsatn, hash_bytes};
use spacetimedb_schema::{
    auto_migrate::{AutoMigrateStep, MigratePlan},
    schema::{Schema, TableSchema},
};
use std::{
    collections::BTreeSet,
    env, fs,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Mutex, atomic::Ordering::Relaxed},
};

#[derive(serde::Serialize, serde::Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct Receipt {
    sha256: String,
    version: String,
    platform: String,
    /// Older Hosts expect 1. The library itself names its version, and `Image::load` checks that.
    abi: u32,
}

fn installed(path: &Path, directory: bool) -> Result<()> {
    unsafe extern "C" {
        safe fn geteuid() -> u32;
    }
    let meta = fs::symlink_metadata(path).with_context(|| format!("missing {}", path.display()))?;
    ensure!(
        if directory {
            meta.is_dir()
        } else {
            meta.is_file()
        },
        "unexpected file type at {}",
        path.display()
    );
    ensure!(
        meta.uid() == geteuid() && meta.mode() & 0o022 == 0,
        "untrusted rules installation at {}",
        path.display()
    );
    Ok(())
}

pub(super) fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn load(hash: &str, expected: Option<&Receipt>, reload: bool) -> Result<(Receipt, Image)> {
    verified(hash, expected, reload, |path| unsafe { Image::load(path) })
}

pub(super) fn patch(hash: &str) -> Result<libloading::Library> {
    verified(hash, None, true, |path| {
        Ok(unsafe { libloading::Library::new(path)? })
    })
    .map(|(_, library)| library)
}

/// The libraries this process opened. The loader takes a file it knows for the library it already
/// has, with the statics of that generation.
static OPENED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn verified<T>(
    hash: &str,
    expected: Option<&Receipt>,
    reload: bool,
    open: impl FnOnce(&Path) -> Result<T>,
) -> Result<(Receipt, T)> {
    ensure!(digest(hash), "expected a SHA-256 digest");
    let root =
        PathBuf::from(env::var_os("LYRACORE_RULES_DIR").context("LYRACORE_RULES_DIR is not set")?);
    ensure!(root.is_absolute(), "rules directory must be absolute");
    installed(&root, true)?;
    let dir = root.join(hash);
    installed(&dir, true)?;
    let receipt = dir.join("receipt.json");
    installed(&receipt, false)?;
    let receipt_file = fs::File::open(receipt)?;
    let receipt: Receipt = serde_json::from_reader(&receipt_file)?;
    let target = if cfg!(target_os = "macos") {
        "apple-darwin"
    } else {
        "unknown-linux-gnu"
    };
    ensure!(
        receipt.platform == format!("{}-{target}", env::consts::ARCH),
        "wrong native platform"
    );
    ensure!(!receipt.version.is_empty(), "invalid native version");
    ensure!(
        receipt.sha256 == hash && expected.is_none_or(|old| *old == receipt),
        "wrong native receipt"
    );

    let path = dir.join("rules").with_extension(env::consts::DLL_EXTENSION);
    installed(&path, false)?;
    let mut file = fs::File::open(&path)?;
    if reload {
        for path in [&root, &dir] {
            ensure!(
                path.metadata()?.mode() & 0o077 == 0,
                "private rules directory required"
            );
        }
    }
    let known = !OPENED.lock().unwrap().insert(hash.to_owned());
    let mut pinned = if reload && known {
        Some(tempfile::NamedTempFile::new_in(&root)?)
    } else {
        None
    };
    let mut sha = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        sha.update(&buffer[..n]);
        if let Some(copy) = &mut pinned {
            copy.write_all(&buffer[..n])?;
        }
    }
    let actual: String = sha.finish().iter().map(|b| format!("{b:02x}")).collect();
    ensure!(actual == hash, "native library digest mismatch");
    if reload {
        file.sync_all()?;
        receipt_file.sync_all()?;
        fs::File::open(&dir)?.sync_all()?;
        fs::File::open(&root)?.sync_all()?;
    }
    if let Some(copy) = pinned {
        // A unique inode keeps this generation's statics separate, even on a revert.
        return Ok((receipt, open(copy.path())?));
    }
    // The Operator stages immutable, content-addressed images with trusted dependencies.
    Ok((receipt, open(&path)?))
}

pub(super) fn candidate(digest: &str, reload: bool) -> Result<(Program, RawModuleDef, Image)> {
    let (receipt, image) = load(digest, None, reload)?;
    let raw = image.describe()?;
    let bytes = bsatn::to_vec(&(serde_json::to_string(&receipt)?, &raw))?;
    Ok((Program::from_bytes(ModuleKind::NATIVE, bytes), raw, image))
}

pub async fn descriptor(request: Bytes) -> Result<Bytes> {
    tokio::task::spawn_blocking(move || {
        let digest = std::str::from_utf8(&request)?;
        Ok(candidate(digest, false)?.0.bytes.into())
    })
    .await?
}

pub(in crate::host) fn make_actor(
    program: &Program,
    context: ModuleCreationContext,
    core: AllocatedJobCore,
) -> Result<ModuleWithInstance> {
    ensure!(
        hash_bytes(&program.bytes) == program.hash,
        "native descriptor digest mismatch"
    );
    let (receipt, raw): (String, RawModuleDef) = bsatn::from_slice(&program.bytes)?;
    ensure!(matches!(raw, RawModuleDef::V10(_)), "expected V10");
    let receipt: Receipt = serde_json::from_str(&receipt)?;
    let checked = load(&receipt.sha256, Some(&receipt), false).and_then(|(_, image)| {
        ensure!(
            bsatn::to_vec(&image.describe()?)? == bsatn::to_vec(&raw)?,
            "native schema mismatch"
        );
        Ok(image)
    });
    let image = match checked {
        Ok(image) => Some(image),
        Err(err)
            if context
                .replica_ctx
                .relational_db()
                .program()?
                .is_some_and(|old| old.hash == program.hash) =>
        {
            log::error!(
                "Shard {} closed: {err:#}",
                context.replica_ctx.database_identity
            );
            None
        }
        Err(err) => return Err(err),
    };
    Actor::build(context, core, raw, image)
}

/// A publish adds to the tables. It also removes whole tables, but none that has rows. A table that lives
/// only in memory has no rows here, so a publish removes it like an empty one.
pub(in crate::host) fn check_plan(plan: &MigratePlan<'_>, tx: &impl StateView) -> Result<()> {
    let mut full = Vec::new();
    for name in additive(plan)? {
        let id = tx.table_id_from_name(name)?.context("missing old table")?;
        let rows = tx.table_row_count(id).unwrap_or_default();
        if rows > 0 {
            full.push(format!("{name} ({rows})"));
        }
    }
    ensure!(
        full.is_empty(),
        "these tables have rows, and the new rules do not declare them: {}",
        full.join(", ")
    );
    Ok(())
}

/// Checks that the plan only adds, and returns the names of the tables that it removes.
pub(in crate::host) fn additive<'a>(plan: &'a MigratePlan<'_>) -> Result<Vec<&'a str>> {
    let MigratePlan::Auto(plan) = plan else {
        bail!("native rules require an additive migration")
    };
    for step in &plan.steps {
        use AutoMigrateStep::*;
        ensure!(
            matches!(
                step,
                AddTable(_)
                    | AddColumns(_)
                    | AddIndex(_)
                    | AddConstraint(_)
                    | AddSequence(_)
                    | AddSchedule(_)
                    | RemoveTable(_)
                    | DisconnectAllUsers
            ),
            "non-additive native migration: {step:?}"
        );
    }
    let mut removed = Vec::new();
    for old in plan.old.tables() {
        let Some(new) = plan.new.table(&old.name) else {
            removed.push(&old.name[..]);
            continue;
        };
        ensure!(
            old.is_event == new.is_event && old.accessor_name == new.accessor_name,
            "reclassified or renamed table {}",
            old.name
        );
        let before = TableSchema::from_module_def(
            plan.old,
            old,
            (),
            spacetimedb_primitives::TableId::SENTINEL,
        );
        let after = TableSchema::from_module_def(
            plan.new,
            new,
            (),
            spacetimedb_primitives::TableId::SENTINEL,
        );
        ensure!(
            after
                .row_type
                .elements
                .starts_with(&before.row_type.elements),
            "changed existing columns of {}",
            old.name
        );
    }
    removed.sort_unstable();
    Ok(removed)
}

impl Instance {
    // Before migration there are no real IDs for added tables. Give the check an isolated world.
    pub(in crate::host) fn check_publish(&self, args: &[u8]) -> Result<()> {
        unsafe extern "C" fn reject_change(
            _: abi::Handle,
            _: abi::Changed,
            _: *mut bool,
        ) -> abi::Status {
            abi::FAILURE
        }
        unsafe extern "C" fn reject_row(
            _: abi::Handle,
            _: u32,
            _: u32,
            _: abi::Bytes,
        ) -> abi::Status {
            abi::FAILURE
        }

        let (reducer, _) = self
            .def
            .reducer_by_name("native_shard_publish")
            .context("missing publish reducer")?;
        self.current.store(reducer.0, Relaxed);
        scopeguard::defer! { self.current.store(u32::MAX, Relaxed); }
        let image = self.image.as_ref().context("missing installed rules")?;
        let tables: Vec<_> = self
            .def
            .tables()
            .enumerate()
            .map(|(n, t)| abi::Binding {
                name: t.name.as_bytes().into(),
                id: n as u32 + 1,
            })
            .collect();
        let indexes: Vec<_> = self
            .def
            .indexes()
            .enumerate()
            .map(|(n, i)| abi::Binding {
                name: i.name.as_bytes().into(),
                id: n as u32 + 1,
            })
            .collect();
        let identity = self.env.database_identity().to_byte_array();
        let mut world = World::bind(image, Tables::default(), identity, &tables, &indexes)?;
        let mut callbacks = callbacks::Context::new(&self.env, &mut world.tables, identity);
        let host = callbacks.host();
        let call = abi::Call {
            reducer: reducer.0,
            args: args.into(),
            connection: [0; 16],
            claims: [].as_slice().into(),
            host: &host,
        };
        let mut output = None;
        let status =
            unsafe { (world.rules.call)(world.handle, &call, callbacks::output(&mut output)) };
        let sink = abi::Changes {
            ctx: std::ptr::null_mut(),
            table: reject_change,
            emit: reject_row,
        };
        let changed =
            status == abi::OK && unsafe { (world.rules.prepare)(world.handle, sink) } != abi::OK;
        let undo = unsafe { (world.rules.undo)(world.handle) };
        ensure!(
            callbacks.failure.is_none() && !changed,
            "native_shard_publish accessed a table"
        );
        ensure!(
            status == abi::OK && undo == abi::OK,
            "native_shard_publish failed ({status}): {}",
            String::from_utf8_lossy(&output.unwrap_or_default())
        );
        Ok(())
    }
}
