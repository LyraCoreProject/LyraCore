//! Finds damage in the log of a Shard that the engine passes over without a word.

use crate::util::asyncify;
use anyhow::Result;
use spacetimedb_commitlog::{self as commitlog, CommittedMeta, StoredCommit, commit::Header};
use spacetimedb_durability::TxOffset;
use spacetimedb_paths::server::CommitLogDir;
use std::{
    fs,
    io::{Cursor, Read, Seek, SeekFrom},
};

/// The last transaction before the damaged place, if the log goes on after it. The next open leaves out
/// everything after that transaction. A last write that a power cut stopped is no damage.
pub async fn damaged_after(log: CommitLogDir) -> Result<Option<TxOffset>> {
    asyncify(move || {
        let Some(CommittedMeta::Prefix { metadata, .. }) = commitlog::committed_meta(log.clone())?
        else {
            return Ok(None);
        };
        let mut segment = fs::File::open(log.segment(metadata.tx_range.start))?;
        segment.seek(SeekFrom::Start(metadata.size_in_bytes))?;
        let mut rest = Vec::new();
        segment.read_to_end(&mut rest)?;
        let next = metadata.tx_range.end;
        let goes_on = (0..rest.len()).any(|at| {
            let rest = &rest[at..];
            let Ok(Some(header)) = Header::decode(rest) else {
                return false;
            };
            // Without these, reading a wrong header is slow, or takes gigabytes.
            (next..=next + at as TxOffset).contains(&header.min_tx_offset)
                && header.epoch == metadata.max_epoch
                && header.len as usize <= rest.len()
                && matches!(StoredCommit::decode(&mut Cursor::new(rest)), Ok(Some(_)))
        });
        Ok(goes_on.then(|| next - 1))
    })
    .await
}
