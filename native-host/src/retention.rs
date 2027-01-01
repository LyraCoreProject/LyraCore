use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use anyhow::{ensure, Context};
use spacetimedb_durability::{Durability as _, DurableOffset};
use spacetimedb_fs_utils::{available_space, lockfile::Lockfile};
use spacetimedb_paths::server::{ModuleLogsDir, NaiveDate};
use spacetimedb_runtime::{sync::watch, Handle};
use spacetimedb_snapshot::{keep_full_history, SnapshotRepository, CURRENT_MODULE_ABI_VERSION};

use crate::{relational_db::LocalDurability, util::asyncify};

const MODULE_LOG_DAYS: &str = "LYRACORE_MODULE_LOG_DAYS";
const DEFAULT_MODULE_LOG_DAYS: u32 = 14;
/// The newest logs stay whatever their date, so that a wrong clock cannot delete them all.
const KEPT_MODULE_LOGS: usize = 3;
const DISK_CHECK_PERIOD: Duration = Duration::from_secs(60 * 60);

/// The bytes that each opened replica writes before its next cleanup. All replicas share one volume.
static NEXT_ROUNDS: Mutex<BTreeMap<u64, u64>> = Mutex::new(BTreeMap::new());

/// Sends each snapshot offset to `cleaned` after its cleanup, whether or not that succeeded.
pub(crate) async fn run(
    mut snapshots: watch::Receiver<Option<u64>>,
    repo: Arc<SnapshotRepository>,
    replica_id: u64,
    durability: LocalDurability,
    cleaned: watch::Sender<Option<u64>>,
    runtime: Handle,
) {
    snapshots.borrow_and_update();
    let mut durable = durability.durable_tx_offset();
    // The log holds a sender of `snapshots`, so a strong reference would keep the log locked for ever.
    let log = Arc::downgrade(&durability);
    drop(durability);
    while let Some(offset) = next_durable_snapshot(&mut snapshots, &mut durable).await {
        let Some(durability) = log.upgrade() else {
            return;
        };
        let repo = repo.clone();
        let result = asyncify(&runtime, move || {
            let Some(first_required) = retain_snapshots(&repo, replica_id, offset)? else {
                return Ok(0);
            };
            durability
                .prune_before(first_required)
                .map_err(anyhow::Error::from)
        })
        .await;
        match result {
            Ok(removed) if removed > 0 => {
                log::info!("Replica {replica_id} pruned {removed} commit log segments");
            }
            Ok(_) => {}
            Err(error) => log::warn!("Replica {replica_id} history cleanup failed: {error:#}"),
        }
        cleaned.send_replace(Some(offset));
    }
}

/// Deletes old Module logs and warns about low disk space: at once, after each change of the recovery
/// history, and every hour. Ends when the sender of `history_changed` is gone.
pub(crate) async fn watch_disk(
    mut history_changed: watch::Receiver<Option<u64>>,
    repo: Arc<SnapshotRepository>,
    replica_id: u64,
    module_logs: ModuleLogsDir,
    segment_size: u64,
    runtime: Handle,
) {
    let log_days = if keep_full_history() {
        None
    } else {
        let setting = std::env::var_os(MODULE_LOG_DAYS);
        module_log_days(
            setting
                .as_ref()
                .map(|days| days.to_string_lossy())
                .as_deref(),
        )
    };
    loop {
        let repo = repo.clone();
        let module_logs = module_logs.clone();
        asyncify(&runtime, move || {
            if let Some(days) = log_days {
                let today = module_logs.clone().today().date();
                if let Err(error) = remove_old_module_logs(&module_logs, today, days) {
                    log::warn!("Replica {replica_id} Module log cleanup failed: {error}");
                }
            }
            if let Err(error) = warn_of_low_disk_space(&repo, replica_id, segment_size) {
                log::warn!("Replica {replica_id} disk space check failed: {error:#}");
            }
        })
        .await;
        let changed = history_changed.changed();
        if let Ok(Err(_)) = runtime.timeout(DISK_CHECK_PERIOD, changed).await {
            return;
        }
    }
}

pub fn data_disk_full(data_dir: &Path) -> bool {
    [data_dir, &data_dir.join("replicas")]
        .into_iter()
        .any(|path| matches!(available_space(path), Ok(0)))
}

/// `lyracore status` reads this line. Do not change its form.
fn warn_of_low_disk_space(
    repo: &SnapshotRepository,
    replica_id: u64,
    segment_size: u64,
) -> anyhow::Result<()> {
    let next_round = newest_readable_snapshot_size(repo)?.saturating_add(segment_size);
    // Held until the line is written, so that the last line of a start counts every replica.
    let mut next_rounds = NEXT_ROUNDS.lock().unwrap_or_else(PoisonError::into_inner);
    next_rounds.insert(replica_id, next_round);
    let needed = needed_disk_space(&next_rounds);
    let free = available_space(snapshots_path(repo)?)?;
    if free < needed {
        log::warn!(
            "Replica {replica_id} is low on disk space: {} MiB free, {} MiB needed. A full disk \
             stops the Realm. Free some space now",
            free >> 20,
            needed >> 20,
        );
    }
    Ok(())
}

/// A full disk can cut the newest snapshot short, which must not make the next one look small.
pub fn newest_readable_snapshot_size(repo: &SnapshotRepository) -> anyhow::Result<u64> {
    let mut offsets: Vec<_> = repo.all_snapshots()?.collect();
    offsets.sort_unstable();
    Ok(offsets
        .into_iter()
        .rev()
        .find_map(|offset| repo.size_on_disk_snapshot(offset).ok())
        .map_or(0, |size| size.total_size))
}

/// Cleanup frees nothing before one more snapshot and one more log segment of a replica are complete.
/// Twice that size warns while the next round still fits.
fn needed_disk_space(next_rounds: &BTreeMap<u64, u64>) -> u64 {
    next_rounds
        .values()
        .fold(0u64, |sum, round| sum.saturating_add(*round))
        .saturating_mul(2)
}

/// How many days to keep Module logs, or nothing to keep them all.
fn module_log_days(setting: Option<&str>) -> Option<u32> {
    let Some(setting) = setting else {
        return Some(DEFAULT_MODULE_LOG_DAYS);
    };
    let days = setting.parse().ok();
    if days.is_none() {
        log::warn!(
            "{MODULE_LOG_DAYS}={setting:?} is not a number of days. The Host keeps all Module logs"
        );
    }
    days
}

/// Deletes the logs dated more than `days` before `today`, and no other file.
fn remove_old_module_logs(logs: &ModuleLogsDir, today: NaiveDate, days: u32) -> io::Result<()> {
    let entries = match logs.read_dir() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    let mut dated = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_none_or(|extension| extension != "log") {
            continue;
        }
        let date = path
            .file_stem()
            .and_then(|stem| stem.to_str()?.parse::<NaiveDate>().ok())
            .filter(|date| logs.clone().logfile(*date).0 == path);
        let Some(date) = date.filter(|_| entry.file_type().is_ok_and(|kind| kind.is_file())) else {
            log::warn!("Keeping {}: not a dated Module log", path.display());
            continue;
        };
        dated.push((date, path));
    }
    dated.sort_unstable();
    for (date, path) in dated.into_iter().rev().skip(KEPT_MODULE_LOGS) {
        if (today - date).num_days() > i64::from(days) {
            fs::remove_file(&path)?;
            log::info!("Deleted the old Module log {}", path.display());
        }
    }
    Ok(())
}

/// Deletes snapshots that a crash or a full disk interrupted, if a newer complete one exists. Call it
/// before the database can take a snapshot. A failure only leaves files behind.
pub(crate) fn remove_unfinished_snapshots(repo: &SnapshotRepository) {
    if let Err(error) = try_remove_unfinished_snapshots(repo) {
        log::warn!("Cleanup of unfinished snapshots failed: {error:#}");
    }
}

fn try_remove_unfinished_snapshots(repo: &SnapshotRepository) -> anyhow::Result<()> {
    let newest = repo.latest_snapshot()?;
    for entry in fs::read_dir(snapshots_path(repo)?)? {
        let path = entry?.path();
        if path
            .extension()
            .is_none_or(|extension| extension != "snapshot_dir")
        {
            continue;
        }
        let offset = path
            .file_stem()
            .and_then(|stem| stem.to_str()?.parse::<u64>().ok())
            .filter(|offset| repo.snapshot_dir_path(*offset).0 == path);
        let lock = Lockfile::lock_path(&path);
        if let Some(offset) = offset {
            let file = repo.snapshot_dir_path(offset).snapshot_file(offset);
            if file.0.try_exists()? && !lock.try_exists()? {
                continue;
            }
        }
        let is_older = offset.is_some_and(|offset| newest.is_some_and(|newest| offset < newest));
        if !is_older || !holds_only_objects(&path)? {
            log::warn!(
                "Keeping {}: not a complete snapshot, and not certain to be an old unfinished one",
                path.display()
            );
            continue;
        }
        fs::remove_dir_all(&path).with_context(|| format!("deleting {}", path.display()))?;
        match fs::remove_file(&lock) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            _ => log::info!("Deleted the unfinished snapshot {}", path.display()),
        }
    }
    Ok(())
}

/// Whether `path` is a snapshot directory that never got its snapshot file, which is written last.
fn holds_only_objects(path: &Path) -> io::Result<bool> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return Ok(false);
    }
    for entry in fs::read_dir(path)? {
        if entry?.file_name() != "objects" {
            return Ok(false);
        }
    }
    Ok(true)
}

fn snapshots_path(repo: &SnapshotRepository) -> anyhow::Result<PathBuf> {
    let directory = repo.snapshot_dir_path(0).0;
    let parent = directory
        .parent()
        .context("snapshot directory has no parent")?;
    Ok(parent.to_path_buf())
}

async fn next_durable_snapshot(
    snapshots: &mut watch::Receiver<Option<u64>>,
    durable: &mut DurableOffset,
) -> Option<u64> {
    loop {
        snapshots.changed().await.ok()?;
        let offset = *snapshots.borrow_and_update();
        if let Some(offset) = offset {
            durable.wait_for(offset).await.ok()?;
            return Some(offset);
        }
    }
}

fn retain_snapshots(
    repo: &SnapshotRepository,
    replica_id: u64,
    durable: u64,
) -> anyhow::Result<Option<u64>> {
    let mut offsets: Vec<_> = repo
        .all_snapshots()?
        .filter(|offset| *offset <= durable)
        .collect();
    offsets.sort_unstable();
    if offsets.len() < 2 {
        return Ok(None);
    }
    let retained = &offsets[offsets.len() - 2..];
    for &offset in retained {
        let snapshot = repo
            .verify_for_retention(offset)
            .with_context(|| format!("validating snapshot {offset}"))?;
        ensure!(
            snapshot.database_identity == repo.database_identity()
                && snapshot.replica_id == replica_id
                && snapshot.tx_offset == offset
                && snapshot.module_abi_version == CURRENT_MODULE_ABI_VERSION,
            "snapshot {offset} does not match this database"
        );
        fs::File::open(repo.snapshot_dir_path(offset))?.sync_all()?;
    }
    let oldest_retained = retained[0];
    let first_required = oldest_retained
        .checked_add(1)
        .context("snapshot offset overflow")?;
    let parent = snapshots_path(repo)?;
    // Persist snapshot names and removed lockfiles before deleting any recovery history.
    fs::File::open(&parent)?.sync_all()?;
    for offset in offsets
        .into_iter()
        .take_while(|offset| *offset < oldest_retained)
    {
        fs::remove_dir_all(repo.snapshot_dir_path(offset))?;
    }
    fs::File::open(parent)?.sync_all()?;
    Ok(Some(first_required))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relational_db::{
        local_durability, open_snapshot_repo, snapshot_watching_commitlog_compressor,
    };
    use crate::snapshot::{Compression, SnapshotWorker};
    use spacetimedb_commitlog::{Commitlog, Options};
    use spacetimedb_lib::Identity;
    use spacetimedb_paths::server::{CommitLogDir, ReplicaDir, SnapshotsPath};
    use spacetimedb_paths::FromPathUnchecked;
    use spacetimedb_snapshot::{ReconstructedSnapshot, Snapshot, SnapshotError};
    use spacetimedb_table::blob_store::{BlobHash, BlobStore, HashMapBlobStore};

    struct Fixture {
        _directory: tempfile::TempDir,
        snapshots: SnapshotsPath,
        repo: SnapshotRepository,
        log_path: CommitLogDir,
        log: Commitlog<()>,
    }

    impl Fixture {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let snapshots = SnapshotsPath::from_path_unchecked(directory.path().join("snapshots"));
            snapshots.create().unwrap();
            let repo = SnapshotRepository::open(snapshots.clone(), Identity::ZERO, 1).unwrap();
            for offset in [9, 19, 29] {
                let mut blobs = HashMapBlobStore::default();
                blobs.insert_blob(&vec![offset as u8; 2048]);
                repo.create_snapshot(std::iter::empty(), &blobs, offset)
                    .unwrap()
                    .sync_all()
                    .unwrap();
            }
            let log_path = CommitLogDir::from_path_unchecked(directory.path().join("clog"));
            log_path.create().unwrap();
            let log = Commitlog::open(
                log_path.clone(),
                Options {
                    max_segment_size: 1,
                    ..Options::default()
                },
                None,
            )
            .unwrap();
            for offset in (0..48).step_by(3) {
                log.commit((offset..offset + 3).map(|offset| (offset, ())))
                    .unwrap();
                log.flush_and_sync().unwrap();
            }
            Self {
                _directory: directory,
                snapshots,
                repo,
                log_path,
                log,
            }
        }

        fn offsets(&self) -> Vec<u64> {
            let mut offsets: Vec<_> = self.repo.all_snapshots().unwrap().collect();
            offsets.sort_unstable();
            offsets
        }
    }

    #[test]
    fn snapshot_capture_keeps_the_original_blob_allocation_from_restore() {
        let bytes = vec![7; 4096].into_boxed_slice();
        let original = bytes.as_ptr();
        let hash = BlobHash::hash_from_bytes(&bytes);
        let mut blobs = HashMapBlobStore::default();
        blobs.insert_with_uses(&hash, 1, bytes);

        let captured = blobs.clone();
        assert_eq!(captured.retrieve_blob(&hash).unwrap().as_ptr(), original);
    }

    #[test]
    fn snapshot_keeps_the_captured_rows_and_blob_counts_while_writes_continue() {
        use spacetimedb_sats::{product, AlgebraicType, ProductType};
        use spacetimedb_schema::schema::TableSchema;
        use spacetimedb_table::{indexes::SquashedOffset, page_pool::PagePool, table::Table};

        let fixture = Fixture::new();
        let pool = PagePool::new_for_test();
        let schema = TableSchema::from_product_type(ProductType::from([
            ("id", AlgebraicType::U64),
            ("data", AlgebraicType::String),
        ]));
        let mut table = Table::new(schema.into(), SquashedOffset::COMMITTED_STATE);
        let mut blobs = HashMapBlobStore::default();
        let row = |id: u64| product![id, "x".repeat(2048).into_boxed_str()];
        table.insert(&pool, &mut blobs, &row(1)).unwrap();
        let id = table.schema.table_id;
        let pages = table.snapshot_pages();
        let hash = pages[0].as_ref().unwrap().save_or_get_content_hash();
        assert_eq!(
            table.snapshot_pages()[0]
                .as_ref()
                .unwrap()
                .unmodified_hash(),
            Some(&hash)
        );
        let captured = blobs.clone();

        table.insert(&pool, &mut blobs, &row(2)).unwrap();
        assert_eq!(blobs.num_blobs(), 2);
        assert_eq!(blobs.distinct_blobs(), 1);
        assert_eq!(
            table.snapshot_pages()[0]
                .as_ref()
                .unwrap()
                .unmodified_hash(),
            None
        );
        let returned = pool.returned_count();
        fixture
            .repo
            .create_snapshot(std::iter::once((id, pages, pool.clone())), &captured, 39)
            .unwrap()
            .sync_all()
            .unwrap();
        assert_eq!(pool.returned_count(), returned + 1);
        let restored = fixture.repo.read_snapshot(39, &pool).unwrap();
        let page = restored.tables[&id][0].as_ref().unwrap();
        assert_eq!(page.num_rows(), 1);
        assert_eq!(page.content_hash(), hash);
        assert_eq!(page.unmodified_hash(), Some(&hash));
        assert_eq!(restored.blob_store.num_blobs(), 1);
    }

    /// A snapshot at offset 39 of many blobs and three tables. Each table has an absent page, and the
    /// last has no other. Returns the hash of every page, in order.
    fn wide_snapshot(fixture: &Fixture) -> (Vec<Option<[u8; 32]>>, HashMapBlobStore) {
        use spacetimedb_sats::{product, AlgebraicType, ProductType};
        use spacetimedb_schema::schema::TableSchema;
        use spacetimedb_table::{indexes::SquashedOffset, page_pool::PagePool, table::Table};

        let pool = PagePool::new_for_test();
        let mut blobs = HashMapBlobStore::default();
        let mut pages = Vec::new();
        let tables: Vec<_> = [(1u32, 20_000u64), (2, 3_000), (3, 0)]
            .into_iter()
            .map(|(id, rows)| {
                let columns = [("id", AlgebraicType::U64), ("data", AlgebraicType::String)];
                let mut schema = TableSchema::from_product_type(ProductType::from(columns));
                schema.table_id = id.into();
                let mut table = Table::new(schema.into(), SquashedOffset::COMMITTED_STATE);
                for row in 0..rows {
                    // Every tenth value is long enough for the blob store.
                    let long = if row % 10 == 0 { 2048 } else { 8 };
                    let data = format!("{id}-{row}-{}", "x".repeat(long));
                    let row = product![row, data.into_boxed_str()];
                    table.insert(&pool, &mut blobs, &row).unwrap();
                }
                let mut slots = table.snapshot_pages();
                slots.insert(slots.len() / 2, None);
                pages.extend(slots.iter().map(|page| {
                    let page = page.as_ref()?;
                    Some(*page.save_or_get_content_hash().as_bytes())
                }));
                (table.schema.table_id, slots, pool.clone())
            })
            .collect();
        fixture
            .repo
            .create_snapshot(tables.into_iter(), &blobs, 39)
            .unwrap()
            .sync_all()
            .unwrap();
        (pages, blobs)
    }

    fn read(repo: &SnapshotRepository) -> Result<ReconstructedSnapshot, SnapshotError> {
        repo.read_snapshot(39, &spacetimedb_table::page_pool::PagePool::new_for_test())
    }

    #[test]
    fn a_wide_snapshot_reads_back_every_page_in_order_and_every_blob() {
        let fixture = Fixture::new();
        let (pages, blobs) = wide_snapshot(&fixture);
        assert!(pages.len() > 20 && blobs.distinct_blobs() > 2_000);
        let restored = read(&fixture.repo).unwrap();
        let ids: Vec<u32> = restored.tables.keys().map(|id| id.0).collect();
        assert_eq!(ids, [1, 2, 3]);
        assert_eq!(restored.tables[&3.into()].len(), 1);
        let restored_pages = restored.tables.values().flatten().map(|page| {
            let page = page.as_ref()?;
            Some(*page.content_hash().as_bytes())
        });
        assert_eq!(restored_pages.collect::<Vec<_>>(), pages);
        assert!(restored.blob_store == blobs);

        let directory = fixture.repo.snapshot_dir_path(39);
        let objects = SnapshotRepository::object_repo(&directory).unwrap();
        let (snapshot, _) = Snapshot::read_from_file(&directory.snapshot_file(39)).unwrap();
        let sizes = snapshot
            .files(&objects)
            .map(|(_, path)| fs::metadata(path).unwrap().len());
        let metrics = restored.read_metrics;
        assert_eq!(
            metrics.blob.disk_bytes + metrics.page.disk_bytes,
            sizes.sum::<u64>()
        );
    }

    #[test]
    fn a_damaged_object_fails_as_a_read_error_or_as_corruption() {
        use std::path::Path;
        type Damage = fn(&Path);
        let missing: Damage = |path| fs::remove_file(path).unwrap();
        // Opens, and then fails to read, as a bad sector does.
        let unreadable: Damage = |path| {
            fs::remove_file(path).unwrap();
            fs::create_dir(path).unwrap();
        };
        let truncated: Damage = |path| {
            let length = fs::metadata(path).unwrap().len();
            let file = fs::OpenOptions::new().write(true).open(path).unwrap();
            file.set_len(length - 1).unwrap();
        };
        let flipped: Damage = |path| {
            let mut bytes = fs::read(path).unwrap();
            let last = bytes.len() - 1;
            bytes[last] ^= 1;
            fs::write(path, bytes).unwrap();
        };
        // The start keeps a snapshot after a read error, and marks it invalid after corruption.
        let corrupt = |error: &SnapshotError| match error {
            SnapshotError::ReadObject { .. } | SnapshotError::Io(_) => false,
            SnapshotError::HashMismatch { .. } | SnapshotError::Deserialize { .. } => true,
            other => panic!("{other}"),
        };

        let fixture = Fixture::new();
        let (pages, blobs) = wide_snapshot(&fixture);
        let directory = fixture.repo.snapshot_dir_path(39);
        let objects = SnapshotRepository::object_repo(&directory).unwrap();
        let (snapshot, _) = Snapshot::read_from_file(&directory.snapshot_file(39)).unwrap();
        // In the order in which the snapshot lists them: all blobs, then all pages.
        let files: Vec<_> = snapshot.files(&objects).map(|(_, path)| path).collect();
        let first_page = blobs.distinct_blobs();
        assert_eq!(files.len(), first_page + pages.iter().flatten().count());
        let metadata = directory.snapshot_file(39).0;

        let check = |damages: &[(&Path, Damage)], expected: bool| {
            let saved: Vec<_> = damages
                .iter()
                .map(|(path, _)| fs::read(path).unwrap())
                .collect();
            damages.iter().for_each(|(path, damage)| damage(path));
            let error = read(&fixture.repo)
                .err()
                .expect("a damaged snapshot opened");
            assert_eq!(corrupt(&error), expected, "{error}");
            for ((path, _), bytes) in damages.iter().zip(saved) {
                let _ = fs::remove_dir(path);
                fs::write(path, bytes).unwrap();
            }
        };
        for path in [
            &files[0],
            &files[first_page / 2],
            &files[first_page],
            files.last().unwrap(),
            &metadata,
        ] {
            check(&[(path, missing)], false);
            check(&[(path, unreadable)], false);
            check(&[(path, flipped)], true);
        }
        for path in [&files[first_page / 2], &files[first_page]] {
            check(&[(path, truncated)], true);
        }
        // With several damaged objects the first one listed decides, whichever thread reads fastest.
        for _ in 0..20 {
            for at in [0, first_page / 2, first_page - 1, first_page] {
                check(&[(&files[at], missing), (&files[at + 1], flipped)], false);
                check(&[(&files[at], flipped), (&files[at + 1], missing)], true);
            }
        }
        read(&fixture.repo).unwrap();
    }

    #[test]
    fn retained_snapshots_and_log_reopen_with_the_fallback_replay_range() {
        let fixture = Fixture::new();
        let first_required = retain_snapshots(&fixture.repo, 1, 47).unwrap().unwrap();
        assert_eq!(first_required, 20);
        assert_eq!(fixture.offsets(), [19, 29]);
        assert_eq!(fixture.log.prune_before(first_required).unwrap(), 6);
        assert_eq!(fixture.log.min_committed_offset(), Some(18));
        let paths = fixture.log.existing_segment_offsets().unwrap();
        assert_eq!(paths, (18..=48).step_by(3).collect::<Vec<_>>());
        assert_eq!(fixture.log.prune_before(first_required).unwrap(), 0);
        drop(fixture.log);
        let reopened = Commitlog::<()>::open(fixture.log_path, Options::default(), None).unwrap();
        assert_eq!(reopened.min_committed_offset(), Some(18));
        assert_eq!(reopened.max_committed_offset(), Some(47));
        let replayed: Vec<_> = reopened
            .commits_from(20)
            .flat_map(|commit| commit.unwrap().tx_range())
            .filter(|offset| *offset >= 20)
            .collect();
        assert_eq!(replayed, (20..48).collect::<Vec<_>>());
        assert_eq!(reopened.prune_before(u64::MAX).unwrap(), 9);
        assert_eq!(reopened.existing_segment_offsets().unwrap(), [45]);
    }

    #[test]
    fn an_unfinished_snapshot_goes_only_when_a_newer_complete_one_exists() {
        let fixture = Fixture::new();
        let unfinished = |offset: u64, locked: bool| {
            let path = fixture.repo.snapshot_dir_path(offset).0;
            fs::create_dir_all(path.join("objects/ab")).unwrap();
            fs::write(path.join("objects/ab/cdef"), b"object").unwrap();
            if locked {
                fs::write(Lockfile::lock_path(&path), b"").unwrap();
            }
            path
        };
        let deleted = [unfinished(5, true), unfinished(15, false)];
        let foreign = unfinished(6, true);
        fs::write(foreign.join("notes.txt"), b"mine").unwrap();
        let newer = unfinished(35, true);
        let oddly_named = foreign.with_file_name("7.snapshot_dir");
        fs::create_dir(&oddly_named).unwrap();
        // A crash during compression leaves a lockfile beside a snapshot that is still readable.
        let compressing = fixture.repo.snapshot_dir_path(9).0;
        fs::write(Lockfile::lock_path(&compressing), b"").unwrap();

        remove_unfinished_snapshots(&fixture.repo);

        for path in deleted {
            assert!(!path.exists() && !Lockfile::lock_path(&path).exists());
        }
        for path in [foreign, newer, oddly_named, compressing.clone()] {
            assert!(path.exists(), "{}", path.display());
        }
        fs::remove_file(Lockfile::lock_path(&compressing)).unwrap();
        assert_eq!(fixture.offsets(), [9, 19, 29]);
    }

    #[test]
    fn an_unfinished_snapshot_stays_without_a_complete_one() {
        let directory = tempfile::tempdir().unwrap();
        let root = SnapshotsPath::from_path_unchecked(directory.path());
        let repo = SnapshotRepository::open(root, Identity::ZERO, 1).unwrap();
        repo.snapshot_dir_path(5).create().unwrap();
        remove_unfinished_snapshots(&repo);
        assert!(repo.snapshot_dir_path(5).0.exists());
    }

    #[test]
    fn only_module_logs_dated_before_the_kept_days_go() {
        let directory = tempfile::tempdir().unwrap();
        let logs = ModuleLogsDir::from_path_unchecked(directory.path().join("module_logs"));
        let today: NaiveDate = "2026-03-10".parse().unwrap();
        remove_old_module_logs(&logs, today, 14).unwrap();

        logs.create().unwrap();
        let old = ["2025-12-31.log", "2026-02-23.log"];
        let kept = [
            "2026-02-24.log",
            "2026-03-10.log",
            "2026-03-11.log",
            "2025-1-2.log",
            "2025-13-01.log",
            "2025-01-01.log.gz",
            "notes.log",
        ];
        for name in old.iter().chain(&kept) {
            fs::write(logs.0.join(name), b"line").unwrap();
        }
        fs::create_dir(logs.0.join("2025-01-01.log")).unwrap();

        remove_old_module_logs(&logs, today, 14).unwrap();
        for name in old {
            assert!(!logs.0.join(name).exists(), "{name}");
        }
        for name in kept.iter().chain(&["2025-01-01.log"]) {
            assert!(logs.0.join(name).exists(), "{name}");
        }
    }

    #[test]
    fn the_newest_module_logs_stay_when_the_clock_is_far_ahead() {
        let directory = tempfile::tempdir().unwrap();
        let logs = ModuleLogsDir::from_path_unchecked(directory.path());
        let log = |day: u32| logs.0.join(format!("2026-01-0{day}.log"));
        for day in 1..=5 {
            fs::write(log(day), b"line").unwrap();
        }
        remove_old_module_logs(&logs, "2036-03-10".parse().unwrap(), 14).unwrap();
        let kept: Vec<_> = (1..=5).filter(|day| log(*day).exists()).collect();
        assert_eq!(kept, [3, 4, 5]);
    }

    #[test]
    fn an_unreadable_number_of_days_keeps_all_module_logs() {
        assert_eq!(module_log_days(None), Some(14));
        assert_eq!(module_log_days(Some("0")), Some(0));
        assert_eq!(module_log_days(Some("90")), Some(90));
        for setting in ["", "-1", "two weeks"] {
            assert_eq!(module_log_days(Some(setting)), None, "{setting}");
        }
    }

    #[test]
    fn the_needed_space_counts_the_next_round_of_every_replica() {
        const GIB: u64 = 1 << 30;
        let four_shards = (1..=4).map(|replica| (replica, 3 * GIB)).collect();
        assert_eq!(needed_disk_space(&four_shards), 24 * GIB);
        assert_eq!(needed_disk_space(&[(1, u64::MAX), (2, 1)].into()), u64::MAX);
    }

    #[test]
    fn a_cut_snapshot_file_counts_as_the_readable_snapshot_before_it() {
        let fixture = Fixture::new();
        let before = fixture.repo.size_on_disk_snapshot(19).unwrap().total_size;
        assert!(before > 0);
        fs::write(fixture.repo.snapshot_dir_path(29).snapshot_file(29), b"").unwrap();
        assert_eq!(
            newest_readable_snapshot_size(&fixture.repo).unwrap(),
            before
        );
    }

    #[tokio::test]
    async fn snapshot_notification_waits_for_its_durable_offset() {
        let (snapshots, mut notifications) = watch::channel(None);
        let (persisted, offsets) = watch::channel(Some(18));
        let mut durable = DurableOffset::from(offsets);
        let next = next_durable_snapshot(&mut notifications, &mut durable);
        futures::pin_mut!(next);
        snapshots.send(Some(29)).unwrap();
        assert!(futures::poll!(&mut next).is_pending());
        persisted.send(Some(28)).unwrap();
        assert!(futures::poll!(&mut next).is_pending());
        persisted.send(Some(29)).unwrap();
        assert_eq!(next.await, Some(29));
    }

    #[tokio::test]
    async fn durability_shutdown_cannot_authorize_snapshot_cleanup() {
        let (snapshots, mut notifications) = watch::channel(None);
        let (persisted, offsets) = watch::channel(Some(18));
        let mut durable = DurableOffset::from(offsets);
        let next = next_durable_snapshot(&mut notifications, &mut durable);
        futures::pin_mut!(next);
        snapshots.send(Some(29)).unwrap();
        assert!(futures::poll!(&mut next).is_pending());
        drop(persisted);
        assert_eq!(next.await, None);
    }

    #[tokio::test]
    async fn a_start_that_fails_gives_the_log_back() {
        for full_history in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let replica = ReplicaDir::from_path_unchecked(directory.path());
            replica.snapshots().create().unwrap();
            let repo = open_snapshot_repo(replica.snapshots(), Identity::ZERO, 1).unwrap();
            let runtime = Handle::tokio_current();
            let worker = SnapshotWorker::new(repo.clone(), Compression::Disabled, runtime.clone());
            let (log, size) = local_durability(replica.clone(), runtime.clone(), Some(&worker))
                .await
                .unwrap();
            let (snapshots, started) = (worker.subscribe(), log.clone());
            if full_history {
                runtime.spawn(snapshot_watching_commitlog_compressor(
                    snapshots,
                    None,
                    None,
                    started,
                    runtime.clone(),
                ));
            } else {
                let (cleaned, _) = watch::channel(None);
                runtime.spawn(run(snapshots, repo, 1, started, cleaned, runtime.clone()));
            }
            tokio::task::yield_now().await;

            drop((log, size, worker));
            let again = async {
                while local_durability(replica.clone(), runtime.clone(), None)
                    .await
                    .is_err()
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let opened = tokio::time::timeout(Duration::from_secs(10), again).await;
            assert!(
                opened.is_ok(),
                "full history {full_history}: the log stayed locked"
            );
        }
    }

    #[tokio::test]
    async fn a_second_request_for_one_transaction_keeps_the_finished_snapshot() {
        use spacetimedb_datastore::locking_tx_datastore::datastore::Locking;
        use spacetimedb_table::page_pool::PagePool;

        async fn request(worker: &SnapshotWorker) -> Option<u64> {
            let mut finished = worker.subscribe();
            worker.request_snapshot();
            let answer = tokio::time::timeout(Duration::from_secs(10), finished.changed());
            answer.await.expect("no answer").unwrap();
            *finished.borrow()
        }
        let first_entry = |path: &Path| fs::read_dir(path).unwrap().next().unwrap().unwrap().path();

        let directory = tempfile::tempdir().unwrap();
        let snapshots = SnapshotsPath::from_path_unchecked(directory.path());
        let repo = open_snapshot_repo(snapshots, Identity::ZERO, 1).unwrap();
        let database = Locking::bootstrap(Identity::ZERO, PagePool::new_for_test()).unwrap();
        let state = database.committed_state.clone();
        state.write().next_tx_offset = 40;
        let start = || {
            let runtime = Handle::tokio_current();
            let worker = SnapshotWorker::new(repo.clone(), Compression::Disabled, runtime);
            worker.set_state(state.clone());
            worker
        };
        let replaced = repo
            .snapshot_dir_path(39)
            .0
            .with_extension("invalid_snapshot");

        let worker = start();
        assert_eq!(request(&worker).await, Some(39));
        assert_eq!(request(&worker).await, Some(39));
        assert!(!replaced.exists(), "the finished snapshot was replaced");

        // A damaged snapshot, and one that another worker wrote, do not count.
        let objects = repo.snapshot_dir_path(39).0.join("objects");
        fs::write(first_entry(&first_entry(&objects)), b"damaged").unwrap();
        assert_eq!(request(&worker).await, Some(39));
        repo.verify_for_retention(39).unwrap();
        fs::remove_dir_all(&replaced).unwrap();
        assert_eq!(request(&start()).await, Some(39));
        assert!(replaced.exists());

        state.write().next_tx_offset += 1;
        assert_eq!(request(&worker).await, Some(40));
    }

    #[test]
    fn snapshots_ahead_of_durable_history_do_not_allow_cleanup() {
        let fixture = Fixture::new();
        assert_eq!(retain_snapshots(&fixture.repo, 1, 18).unwrap(), None);
        assert_eq!(fixture.offsets(), [9, 19, 29]);
        assert_eq!(retain_snapshots(&fixture.repo, 1, 19).unwrap(), Some(10));
        assert_eq!(fixture.offsets(), [9, 19, 29]);
    }

    #[test]
    fn deletion_failure_stops_before_removing_later_segments() {
        let fixture = Fixture::new();
        let blocked = fixture.log_path.segment(3);
        let saved = fs::read(&blocked).unwrap();
        fs::remove_file(&blocked).unwrap();
        fs::create_dir(&blocked).unwrap();
        assert!(fixture.log.prune_before(20).is_err());
        assert_eq!(fixture.log.min_committed_offset(), Some(3));
        assert!(fixture.log_path.segment(6).0.exists());
        fs::remove_dir(&blocked).unwrap();
        fs::write(&blocked, saved).unwrap();
        assert_eq!(fixture.log.prune_before(20).unwrap(), 5);
        assert_eq!(fixture.log.min_committed_offset(), Some(18));
    }

    #[test]
    fn damage_at_the_end_of_a_previously_verified_blob_blocks_pruning() {
        let fixture = Fixture::new();
        let repo = &fixture.repo;
        let mut bytes = vec![7; 256 * 1024];
        let mut blobs = HashMapBlobStore::default();
        let hash = blobs.insert_blob(&bytes);
        repo.create_snapshot(std::iter::empty(), &blobs, 39)
            .unwrap()
            .sync_all()
            .unwrap();
        assert_eq!(retain_snapshots(repo, 1, 39).unwrap(), Some(30));

        repo.create_snapshot(std::iter::empty(), &HashMapBlobStore::default(), 44)
            .unwrap()
            .sync_all()
            .unwrap();
        let objects = SnapshotRepository::object_repo(&repo.snapshot_dir_path(39)).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(objects.file_path(&hash.data), bytes).unwrap();

        assert!(retain_snapshots(repo, 1, 47).is_err());
        assert_eq!(fixture.offsets(), [29, 39, 44]);
    }

    #[test]
    fn damaged_snapshot_preserves_all_history() {
        let fixture = Fixture::new();
        let latest = fixture.repo.snapshot_dir_path(29);
        fs::write(latest.snapshot_file(29), b"damaged snapshot").unwrap();
        assert!(retain_snapshots(&fixture.repo, 1, 47).is_err());
        assert_eq!(fixture.offsets(), [9, 19, 29]);
    }

    #[test]
    fn a_damaged_snapshot_replaces_an_invalid_one_of_the_same_offset() {
        let fixture = Fixture::new();
        let snapshot = fixture.repo.snapshot_dir_path(29).0;
        let invalid = snapshot.with_extension("invalid_snapshot");
        fs::create_dir(&invalid).unwrap();
        fs::write(invalid.join("older"), b"older").unwrap();
        fs::write(snapshot.join("newer"), b"newer").unwrap();
        fixture.repo.invalidate_snapshot(29).unwrap();
        assert!(invalid.join("newer").exists() && !invalid.join("older").exists());
        assert_eq!(fixture.offsets(), [9, 19]);
    }

    #[test]
    fn a_snapshot_for_another_replica_cannot_authorize_cleanup() {
        let fixture = Fixture::new();
        let foreign =
            SnapshotRepository::open(fixture.snapshots.clone(), Identity::ZERO, 2).unwrap();
        foreign
            .create_snapshot(std::iter::empty(), &HashMapBlobStore::default(), 39)
            .unwrap()
            .sync_all()
            .unwrap();
        let error = retain_snapshots(&fixture.repo, 1, 47).unwrap_err();
        assert!(error.to_string().contains("does not match this database"));
        assert_eq!(fixture.offsets(), [9, 19, 29, 39]);
    }
}
