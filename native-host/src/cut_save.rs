//! Tells the start of a save that never finished from damage to a complete one.

use crate::{
    commit::{Commit, Header, StoredCommit},
    commitlog, error,
    repo::{Repo, SegmentReader as _, TxOffset},
    segment, DEFAULT_LOG_FORMAT_VERSION,
};
use std::io::{self, Cursor, Read as _};

/// How many bytes after a damaged place a search reads, and how many it takes checksums of. The largest commit
/// measured so far, a conversion, has 34 MB, so the next one begins much earlier.
pub const SEARCHED: u64 = 256 << 20;

/// Whether a whole commit that belongs after transaction `next` - 1 begins anywhere in `rest`. Returns nothing
/// if the search took too many checksums to go on.
pub fn goes_on(rest: &[u8], next: TxOffset, epoch: u64) -> Option<bool> {
    let mut checked = 0;
    for at in 0..rest.len() {
        let rest = &rest[at..];
        let Ok(Some(header)) = Header::decode(rest) else {
            continue;
        };
        let possible = (next..=next + at as TxOffset).contains(&header.min_tx_offset)
            && header.epoch == epoch
            && header.len as usize <= rest.len();
        if !possible {
            continue;
        }
        checked += u64::from(header.len);
        if checked > SEARCHED {
            return None;
        }
        if is_whole(rest) {
            return Some(true);
        }
    }
    Some(false)
}

/// Fails unless the log file `file` is the newest one and holds only the start of its first save, which a power
/// cut stopped. Every complete save is then in the files before it. `native-host/tests/life.md` has the rule.
pub(crate) fn ensure_cut(repo: &impl Repo, file: TxOffset) -> io::Result<()> {
    match doubt(repo, file)? {
        None => Ok(()),
        Some(doubt) => Err(refusal(file, doubt)),
    }
}

/// The error of a log that stays closed because the first save in `file` was perhaps complete.
pub fn refusal(file: TxOffset, doubt: &str) -> io::Error {
    let message = format!(
        "the first save in the log file {file:0>20}.stdb.log is damaged, and it was perhaps complete: {doubt}"
    );
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Why the first save in `file` was perhaps complete.
fn doubt(repo: &impl Repo, file: TxOffset) -> io::Result<Option<&'static str>> {
    let files = repo.existing_offsets()?;
    let Some((_, [first, ..])) = files.split_last().filter(|(newest, _)| **newest == file) else {
        return Ok(Some("it is the only file, or not the newest one"));
    };
    let mut reader = repo.open_segment_reader(file)?;
    if reader.sealed() || segment::Header::decode(&mut reader)? != segment::Header::default() {
        return Ok(Some("the header of the file is not that of a new file"));
    }
    let mut rest = Vec::new();
    reader.take(SEARCHED + 1).read_to_end(&mut rest)?;
    if rest.len() as u64 > SEARCHED {
        return Ok(Some("the file is too large for a search"));
    }
    // The index gets an entry only after a sync of the file.
    let index = repo.get_offset_index(file);
    if index.is_ok_and(|index| index.key_lookup(TxOffset::MAX).is_ok()) {
        return Ok(Some("the index of the file names a complete save"));
    }

    let (end, epoch) = whole_before(repo, *first)?;
    if end != file {
        return Ok(Some("the files before it do not end where it begins"));
    }
    match goes_on(&rest, file, epoch) {
        Some(false) => {}
        Some(true) => return Ok(Some("a complete save follows it")),
        None => return Ok(Some("the search for a later save took too long")),
    }

    let begins = |bytes: &[u8], save: TxOffset| {
        let start = [save.to_le_bytes(), epoch.to_le_bytes()].concat();
        bytes.iter().zip(&start).all(|(found, due)| found == due)
    };
    // A file system can also leave zeros in place of the missing end.
    let written = rest.iter().rposition(|byte| *byte != 0);
    let written = &rest[..written.map_or(0, |last| last + 1)];
    if !begins(written, file) {
        return Ok(Some("it does not begin as that save would"));
    }
    let Some(header) = Header::decode(rest.as_slice())? else {
        return Ok(None);
    };
    let checksum = Header::LEN + header.len as usize;
    if written.len() > checksum && rest.len() >= checksum + Commit::CHECKSUM_LEN {
        return Ok(Some("its end is in the file"));
    }
    // A damaged length can make a complete save look longer than the file.
    let next = file + TxOffset::from(header.n);
    let whole = (Commit::FRAMING_LEN..=rest.len()).any(|end| {
        begins(&rest[end..], next) && {
            let len = (end - Commit::FRAMING_LEN) as u32;
            let mut save = rest[..end].to_vec();
            save[Header::LEN - size_of::<u32>()..Header::LEN].copy_from_slice(&len.to_le_bytes());
            is_whole(&save)
        }
    });
    Ok(whole.then_some("only its length is wrong"))
}

/// Where the whole saves end that follow each other from the log file `first` on, and the epoch of the last one.
fn whole_before(repo: &impl Repo, first: TxOffset) -> io::Result<(TxOffset, u64)> {
    let (mut end, mut epoch) = (first, Commit::DEFAULT_EPOCH);
    for commit in commitlog::commits_from(repo, DEFAULT_LOG_FORMAT_VERSION, first)? {
        match commit {
            Ok(commit) if commit.min_tx_offset == end => {
                (end, epoch) = (commit.tx_range().end, commit.epoch);
            }
            Err(error::Traversal::Io(error)) if !is_damage(&error) => return Err(error),
            _ => break,
        }
    }
    Ok((end, epoch))
}

fn is_damage(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
    )
}

fn is_whole(bytes: &[u8]) -> bool {
    matches!(StoredCommit::decode(&mut Cursor::new(bytes)), Ok(Some(_)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{repo::Fs, Commitlog, Options};
    use spacetimedb_paths::{server::CommitLogDir, FromPathUnchecked};
    use std::{collections::BTreeMap, fs, os::unix::fs::PermissionsExt, path::PathBuf};

    type Files = BTreeMap<String, Vec<u8>>;

    /// A log of three files that begin at the saves 0, 2 and 4. A crash cut the end of the first two. The last
    /// file has two whole saves.
    struct Log {
        directory: tempfile::TempDir,
        newest: Vec<u8>,
        /// Where the first save in `newest` ends.
        end: usize,
    }

    const NEWEST: TxOffset = 4;

    impl Log {
        fn new() -> Self {
            let mut log = Self {
                directory: tempfile::tempdir().unwrap(),
                newest: Vec::new(),
                end: 0,
            };
            for file in [0, 2, 4] {
                let size = log.save(file);
                if file == NEWEST {
                    log.end = size;
                }
                log.save(file + 1);
                log.newest = fs::read(log.path(file)).unwrap();
                if file != NEWEST {
                    let cut = [&log.newest[..], &log.newest[10..40]].concat();
                    fs::write(log.path(file), cut).unwrap();
                }
            }
            log
        }

        fn dir(&self) -> CommitLogDir {
            CommitLogDir::from_path_unchecked(self.directory.path())
        }

        fn path(&self, file: TxOffset) -> PathBuf {
            self.dir().segment(file).0
        }

        /// Opens the log as a Host does, saves once and returns the size of the newest file.
        fn save(&self, save: TxOffset) -> usize {
            let log = Commitlog::<[u8; 40]>::open(self.dir(), Options::default(), None).unwrap();
            log.commit([(save, [save as u8 + 1; 40])]).unwrap();
            log.flush_and_sync().unwrap();
            let newest = log.existing_segment_offsets().unwrap().pop().unwrap();
            fs::metadata(self.path(newest)).unwrap().len() as usize
        }

        /// Puts the log back and gives its newest file this content.
        fn reset(&self, earlier: &Files, newest: &[u8]) {
            for entry in fs::read_dir(self.directory.path()).unwrap() {
                fs::remove_file(entry.unwrap().path()).unwrap();
            }
            for (name, content) in earlier {
                fs::write(self.directory.path().join(name), content).unwrap();
            }
            fs::write(self.path(NEWEST), newest).unwrap();
        }

        /// The names and contents of all files but the indexes.
        fn files(&self) -> Files {
            let entries = fs::read_dir(self.directory.path()).unwrap();
            entries
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.extension().unwrap() != "ofs")
                .map(|path| {
                    let name = path.file_name().unwrap().to_str().unwrap().to_owned();
                    (name, fs::read(path).unwrap())
                })
                .collect()
        }

        fn earlier(&self) -> Files {
            let mut files = self.files();
            files.remove("00000000000000000004.stdb.log").unwrap();
            files
        }

        fn last(&self) -> io::Result<TxOffset> {
            let meta = commitlog::committed_meta(Fs::new(self.dir(), None)?)?.unwrap();
            Ok(meta.metadata().tx_range.end - 1)
        }

        fn saves(&self) -> Vec<(TxOffset, u8)> {
            crate::commits(self.dir())
                .unwrap()
                .map(|commit| commit.unwrap())
                .map(|commit| (commit.min_tx_offset, commit.records[0]))
                .collect()
        }

        /// Neither a reader nor a writer opens the log, and both leave its files as they are.
        fn refuses(&self, doubt: &str) {
            let before = self.files();
            let writer =
                Commitlog::<[u8; 40]>::open(self.dir(), Options::default(), None).map(drop);
            for refused in [self.last().map(drop), writer] {
                let error = refused.unwrap_err().to_string();
                assert!(error.contains(doubt), "{error}");
            }
            assert_eq!(self.files(), before);
        }
    }

    #[test]
    fn a_log_opens_without_a_first_save_that_was_cut() {
        let log = Log::new();
        let earlier = log.earlier();
        let save = log.end - Commit::CHECKSUM_LEN;
        let short = (segment::Header::LEN + 1..log.end).map(|cut| log.newest[..cut].to_vec());
        let with_zeros = (segment::Header::LEN..=save).map(|cut| {
            let zeros = vec![0; log.newest.len() - cut];
            [&log.newest[..cut], &zeros].concat()
        });
        for cut in short.chain(with_zeros) {
            log.reset(&earlier, &cut);
            let before = log.files();
            assert_eq!(log.last().unwrap(), 3);
            assert_eq!(log.files(), before);

            log.save(NEWEST);
            let files = log.files();
            assert_eq!(files["00000000000000000004.stdb.cut-1"], cut);
            assert!(earlier
                .iter()
                .all(|(name, content)| files[name] == *content));
            assert_eq!(log.saves(), [(0, 1), (1, 2), (2, 3), (3, 4), (4, 5)]);
        }
        // The first file name is taken now.
        fs::write(log.path(NEWEST), &log.newest[..20]).unwrap();
        log.save(NEWEST);
        let files = log.files();
        assert_eq!(files["00000000000000000004.stdb.cut-2"], log.newest[..20]);
        assert_eq!(files.len(), 5);
    }

    #[test]
    fn a_log_stays_closed_if_any_bit_of_a_complete_first_save_is_wrong() {
        let log = Log::new();
        let earlier = log.earlier();
        for size in [log.end, log.end + 1, log.end + 30, log.newest.len()] {
            for bit in segment::Header::LEN * 8..log.end * 8 {
                let mut damaged = log.newest[..size].to_vec();
                damaged[bit / 8] ^= 1 << (bit % 8);
                log.reset(&earlier, &damaged);
                log.refuses("it was perhaps complete");
            }
        }
    }

    #[test]
    fn a_log_stays_closed_if_a_complete_save_could_be_lost() {
        let log = Log::new();
        let earlier = log.earlier();
        let cut = &log.newest[..30];
        let refuses = |earlier: &Files, newest: &[u8], doubt| {
            log.reset(earlier, newest);
            log.refuses(doubt);
        };

        let hole = [cut, &vec![0; log.end - 30], &log.newest[log.end..]].concat();
        refuses(&earlier, &hole, "a complete save follows it");
        let foreign = [&log.newest[..10], b"something else"].concat();
        refuses(&earlier, &foreign, "it does not begin as that save would");
        refuses(&Files::new(), cut, "it is the only file");
        for name in earlier.keys() {
            let mut fewer = earlier.clone();
            fewer.remove(name);
            // The first file of a log that a Host has pruned begins at a later save.
            if name.starts_with("00000000000000000002") {
                refuses(&fewer, cut, "the files before it do not end");
            }
            let mut damaged = earlier.clone();
            damaged.get_mut(name).unwrap()[40] ^= 1;
            refuses(&damaged, cut, "the files before it do not end");
        }

        log.reset(&earlier, cut);
        let index = Fs::new(log.dir(), None)
            .unwrap()
            .create_offset_index(NEWEST, 4);
        index.unwrap().append(NEWEST, 10).unwrap();
        log.refuses("the index of the file names a complete save");

        log.reset(&earlier, cut);
        let fs = Fs::new(log.dir(), None).unwrap();
        fs.compress_segment(NEWEST).unwrap();
        log.refuses("the header of the file is not that of a new file");

        log.reset(&earlier, cut);
        let large = fs::File::options().write(true).open(log.path(NEWEST));
        large.unwrap().set_len(SEARCHED + 100).unwrap();
        let error = log.last().unwrap_err().to_string();
        assert!(error.contains("the file is too large"), "{error}");

        log.reset(&earlier, cut);
        let unreadable = log.path(2);
        fs::set_permissions(&unreadable, fs::Permissions::from_mode(0)).unwrap();
        assert_eq!(
            log.last().unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(log.last().unwrap(), 3);
    }
}
