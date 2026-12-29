//! Tells a module instance that something else wrote to its database, so that it can forget what it
//! remembers of the tables. See `module/src/outside_writes.rs`.

use std::sync::atomic::{AtomicU64, Ordering};

/// Numbers the transactions that can change the tables of the module: each reducer call, each SQL
/// statement that writes and each procedure transaction. The tables the engine itself keeps do not
/// count.
#[derive(Default)]
pub struct Writers(AtomicU64);

/// The last writer that one module instance knows of.
#[derive(Default)]
pub struct LastWriter(Option<u64>);

impl Writers {
    /// Call it once per transaction, while the transaction holds the write lock.
    pub fn count(&self) -> u64 {
        self.0.fetch_add(1, Ordering::Relaxed)
    }
}

impl LastWriter {
    /// Takes the number of a call of this instance. Returns whether another writer ran since the call
    /// before it, or whether this is the first call.
    pub fn missed_one_before(&mut self, writer: u64) -> bool {
        self.0.replace(writer).map(|last| last + 1) != Some(writer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instance_hears_of_each_writer_that_ran_between_its_calls() {
        let writers = Writers::default();
        let (mut old, mut new) = (LastWriter::default(), LastWriter::default());
        assert!(old.missed_one_before(writers.count()), "the first call");
        assert!(!old.missed_one_before(writers.count()));

        writers.count(); // SQL
        assert!(old.missed_one_before(writers.count()));
        assert!(!old.missed_one_before(writers.count()));

        // After a publish, queued calls of the old instance run between those of the new one.
        assert!(new.missed_one_before(writers.count()));
        assert!(old.missed_one_before(writers.count()));
        assert!(new.missed_one_before(writers.count()));
        assert!(!new.missed_one_before(writers.count()));
    }
}
