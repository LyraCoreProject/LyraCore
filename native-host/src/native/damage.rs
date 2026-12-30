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

/// How many bytes after the damage the search reads, and how many it takes checksums of. The largest commit
/// measured so far, a conversion, has 34 MB, so the next one begins much earlier.
const SEARCHED: u64 = 256 << 20;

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
        segment.take(SEARCHED).read_to_end(&mut rest)?;
        let next = metadata.tx_range.end;
        let mut checked = 0;
        let goes_on = (0..rest.len()).any(|at| {
            let rest = &rest[at..];
            let Ok(Some(header)) = Header::decode(rest) else {
                return false;
            };
            let possible = (next..=next + at as TxOffset).contains(&header.min_tx_offset)
                && header.epoch == metadata.max_epoch
                && header.len as usize <= rest.len();
            if possible {
                checked += u64::from(header.len);
            }
            possible
                && checked <= SEARCHED
                && matches!(StoredCommit::decode(&mut Cursor::new(rest)), Ok(Some(_)))
        });
        Ok(goes_on.then(|| next - 1))
    })
    .await
}
