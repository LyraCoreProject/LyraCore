//! Tells the start of a save that never finished from damage to a complete one.

use crate::{
    commit::{Commit, Header},
    commitlog, error,
    repo::{Repo, SegmentReader as _, TxOffset},
    segment, DEFAULT_LOG_FORMAT_VERSION,
};
use crc32c::{crc32c, crc32c_append, crc32c_combine};
use std::{
    array,
    io::{self, Read as _},
    ops::Range,
};

/// How many bytes after a damaged place a search reads. A publish saves the old and the new WASM Module, and the
/// two of a Release have 69 MB.
pub const SEARCHED: u64 = 256 << 20;

/// How many checksums a search takes, in about 3 s. In the largest WASM Module measured so far, which has 198 MB
/// with its debug information, 791,000 places look like the start of a save.
const CHECKSUMS: u32 = 10_000_000;

/// How many bytes are between two sums.
const STEP: usize = 4096;

/// Searches bytes of a log for whole commits. The sums make each checksum take the same time, however long the
/// commit is. A search returns nothing if it needed too many checksums.
pub struct Search<'a> {
    bytes: &'a [u8],
    /// The checksums of all bytes before each step.
    sums: Vec<u32>,
    /// What each bit of a checksum becomes after 1 zero, after 2, after 4 and so on.
    zeros: Vec<[u32; 32]>,
    left: u32,
}

impl<'a> Search<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        let mut sum = 0;
        let steps = bytes.chunks(STEP).map(|step| {
            sum = crc32c_append(sum, step);
            sum
        });
        let mut zeros = vec![array::from_fn(|bit| crc32c_combine(1 << bit, 0, 1))];
        while bytes.len() >> zeros.len() > 0 {
            let last = zeros[zeros.len() - 1];
            zeros.push(last.map(|sum| times(&last, sum)));
        }
        Self {
            bytes,
            sums: [0].into_iter().chain(steps).collect(),
            zeros,
            left: CHECKSUMS,
        }
    }

    /// Whether a whole commit that belongs after transaction `next` - 1 begins anywhere.
    pub fn goes_on(&mut self, next: TxOffset, epoch: u64) -> Option<bool> {
        for at in 0..self.bytes.len() {
            let bytes = &self.bytes[at..];
            let Ok(Some(header)) = Header::decode(bytes) else {
                continue;
            };
            let payload = at + Header::LEN..at + Header::LEN + header.len as usize;
            if (next..=next + at as TxOffset).contains(&header.min_tx_offset)
                && header.epoch == epoch
                && self.is_whole(&bytes[..Header::LEN], payload)?
            {
                return Some(true);
            }
        }
        Some(false)
    }

    /// Whether the first commit is whole with another length, and ends where commit `next` or nothing follows.
    fn has_other_length(&mut self, next: TxOffset, epoch: u64) -> Option<bool> {
        let written = written(self.bytes);
        // The checksum at the end can have zeros too.
        let longest = self.bytes.len().min(written.len() + Commit::CHECKSUM_LEN);
        for end in Commit::FRAMING_LEN..=longest {
            if !begins(written.get(end..).unwrap_or_default(), next, epoch) {
                continue;
            }
            let payload = Header::LEN..end - Commit::CHECKSUM_LEN;
            let mut header = self.bytes[..Header::LEN].to_vec();
            header[Header::LEN - size_of::<u32>()..]
                .copy_from_slice(&(payload.len() as u32).to_le_bytes());
            if self.is_whole(&header, payload)? {
                return Some(true);
            }
        }
        Some(false)
    }

    /// Whether the checksum of this header and payload follows the payload.
    fn is_whole(&mut self, header: &[u8], payload: Range<usize>) -> Option<bool> {
        let checksum = payload.end..payload.end + Commit::CHECKSUM_LEN;
        let Some(checksum) = self.bytes.get(checksum) else {
            return Some(false);
        };
        self.left = self.left.checked_sub(1)?;
        let before = crc32c(header) ^ self.sum(payload.start);
        let sum = self.after_zeros(before, payload.len()) ^ self.sum(payload.end);
        Some(sum.to_le_bytes() == *checksum)
    }

    /// As `crc32c_combine(sum, 0, len)`, but that takes up to 12 µs.
    fn after_zeros(&self, sum: u32, len: usize) -> u32 {
        let powers = (0..self.zeros.len()).filter(|power| len >> power & 1 == 1);
        powers.fold(sum, |sum, power| times(&self.zeros[power], sum))
    }

    /// The checksum of all bytes before `end`.
    fn sum(&self, end: usize) -> u32 {
        let step = end / STEP;
        crc32c_append(self.sums[step], &self.bytes[step * STEP..end])
    }
}

/// What a checksum becomes, if `bits` has that for each of its bits.
fn times(bits: &[u32; 32], sum: u32) -> u32 {
    let set = (0..32).filter(|bit| sum >> bit & 1 == 1);
    set.fold(0, |all, bit| all ^ bits[bit])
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
    let too_long = "the search for a complete save took too long";
    let mut search = Search::new(&rest);
    match search.goes_on(file, epoch) {
        Some(false) => {}
        Some(true) => return Ok(Some("a complete save follows it")),
        None => return Ok(Some(too_long)),
    }

    let written = written(&rest);
    if !begins(written, file, epoch) {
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
    Ok(
        match search.has_other_length(file + TxOffset::from(header.n), epoch) {
            Some(false) => None,
            Some(true) => Some("only its length is wrong"),
            None => Some(too_long),
        },
    )
}

/// The bytes without the zeros that a file system can leave in place of a missing end.
fn written(bytes: &[u8]) -> &[u8] {
    let last = bytes.iter().rposition(|byte| *byte != 0);
    &bytes[..last.map_or(0, |last| last + 1)]
}

/// Whether these bytes are the start of this save, or of a part of it.
fn begins(bytes: &[u8], save: TxOffset, epoch: u64) -> bool {
    let start = [save.to_le_bytes(), epoch.to_le_bytes()].concat();
    bytes.iter().zip(&start).all(|(found, due)| found == due)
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

    fn whole(save: TxOffset, records: &[u8]) -> Vec<u8> {
        let commit = Commit {
            min_tx_offset: save,
            epoch: Commit::DEFAULT_EPOCH,
            n: 1,
            records: records.to_vec(),
        };
        let mut bytes = Vec::new();
        commit.write(&mut bytes).unwrap();
        bytes
    }

    fn header(save: TxOffset, len: usize) -> Vec<u8> {
        let mut bytes = whole(save, &[]);
        bytes.truncate(Header::LEN);
        bytes[Header::LEN - 4..].copy_from_slice(&(len as u32).to_le_bytes());
        bytes
    }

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
    fn a_large_first_save_that_was_cut_is_left_out_too() {
        let log = Log::new();
        // Each part looks like the header of a later save, and claims as many bytes as fit.
        let size = 1 << 20;
        let mut large = log.newest[..segment::Header::LEN].to_vec();
        large.extend(header(NEWEST, size));
        for left in (0..size).step_by(Header::LEN).map(|at| size - at) {
            large.extend(header(NEWEST + 1, left / 2));
        }
        for cut in [size / 2, segment::Header::LEN + Header::LEN + size] {
            log.reset(&log.earlier(), &large[..cut]);
            assert_eq!(log.last().unwrap(), NEWEST - 1);
        }
    }

    #[test]
    fn a_search_finds_whole_saves_and_ends_at_its_limit() {
        for size in [0, 1, STEP - 48, STEP - 22, 3 * STEP + 7] {
            let mut bytes = header(NEWEST + 1, 30).repeat(3);
            bytes.extend(whole(NEWEST + 1, &vec![7; size]));
            bytes.extend([1; 30]);
            let mut search = Search::new(&bytes);
            assert_eq!(search.goes_on(NEWEST + 1, 0), Some(true), "{size}");
            assert_eq!(search.goes_on(NEWEST + 2, 0), Some(false));
            search.left = 3;
            assert_eq!(search.goes_on(NEWEST + 1, 0), None);

            let mut longer = whole(NEWEST, &vec![7; size]);
            longer[Header::LEN - 2] ^= 1;
            let other = Search::new(&longer).has_other_length(NEWEST + 1, 0);
            assert_eq!(other, Some(true), "{size}");
        }

        let save = [header(NEWEST, 9000), header(NEWEST + 1, 1).repeat(9)].concat();
        let mut search = Search::new(&save);
        assert_eq!(search.has_other_length(NEWEST + 1, 0), Some(false));
        search.left = 5;
        assert_eq!(search.has_other_length(NEWEST + 1, 0), None);
    }

    #[test]
    fn a_log_stays_closed_if_any_bit_of_a_complete_first_save_is_wrong() {
        let log = Log::new();
        let earlier = log.earlier();
        for size in [log.end, log.end + 1, log.end + 30, log.newest.len()] {
            for zeros in [0, 1, 5000] {
                for bit in segment::Header::LEN * 8..log.end * 8 {
                    let mut damaged = [&log.newest[..size], &vec![0; zeros]].concat();
                    damaged[bit / 8] ^= 1 << (bit % 8);
                    log.reset(&earlier, &damaged);
                    log.refuses("it was perhaps complete");
                }
            }
        }
    }

    #[test]
    fn a_log_stays_closed_if_zeros_follow_a_complete_first_save_with_a_damaged_length() {
        let log = Log::new();
        let earlier = log.earlier();
        // The checksum of one of these saves ends with a zero.
        for record in 0..2000u16 {
            let mut damaged = log.newest[..segment::Header::LEN].to_vec();
            damaged.extend(whole(NEWEST, &record.to_le_bytes()));
            if record % 200 != 0 && damaged.last() != Some(&0) {
                continue;
            }
            damaged[segment::Header::LEN + Header::LEN - 2] ^= 1;
            damaged.extend([0; 5000]);
            log.reset(&earlier, &damaged);
            log.refuses("only its length is wrong");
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
