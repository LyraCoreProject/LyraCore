//! Finds what the next open of a Shard leaves out of its log. The engine passes over it without a word.

use crate::{db::relational_db, util::asyncify};
use anyhow::Result;
use spacetimedb_commitlog::{
    self as commitlog, CommittedMeta,
    cut_save::{self, Search},
    repo::{Fs, Repo},
    segment::Header,
};
use spacetimedb_lib::Identity;
use spacetimedb_paths::server::ReplicaDir;
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
};

/// Names the last transaction before a damaged place, if the log goes on after it, and the newest file of the
/// log, if it has only the start of its first save. A last write that a power cut stopped is no damage.
///
/// The system reports a failed write only once, so the caller must not open the Shard after an error.
pub async fn find(
    directory: ReplicaDir,
    identity: Identity,
    replica_id: u64,
) -> Result<Vec<String>> {
    asyncify(move || {
        let log = directory.commit_log();
        let Some(meta) = commitlog::committed_meta(log.clone())? else {
            return Ok(Vec::new());
        };
        let mut found = Vec::new();
        let newest = Fs::new(log.clone(), None)?.existing_offsets()?.pop();
        // The engine passes over a file without a save, and over one with only the start of a save.
        if let Some(newest) = newest.filter(|newest| *newest > meta.metadata().tx_range.start)
            && fs::metadata(log.segment(newest))?.len() > Header::LEN as u64
        {
            let snapshots =
                relational_db::open_snapshot_repo(directory.snapshots(), identity, replica_id)?;
            if snapshots.latest_snapshot()? >= Some(newest) {
                return Err(cut_save::refusal(newest, "a snapshot is newer than it").into());
            }
            found.push(format!(
                "the log file {newest:0>20}.stdb.log has only the start of its first save, as after a power \
                 cut. That save never finished, and no other one is lost. The Host gives the file another \
                 name when it opens the Shard"
            ));
        }
        let CommittedMeta::Prefix { metadata, .. } = meta else {
            return Ok(found);
        };
        let mut segment = fs::File::open(log.segment(metadata.tx_range.start))?;
        segment.seek(SeekFrom::Start(metadata.size_in_bytes))?;
        let mut rest = Vec::new();
        segment.take(cut_save::SEARCHED).read_to_end(&mut rest)?;
        let next = metadata.tx_range.end;
        if Search::new(&rest).goes_on(next, metadata.max_epoch) == Some(true) {
            // The CLI looks for the first half of the first sentence.
            found.push(format!(
                "the log is damaged after transaction {}. It goes on after that, but the rest cannot be \
                 read. Those changes are lost",
                next - 1
            ));
        }
        Ok(found)
    })
    .await
}
