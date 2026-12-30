//! What the Module remembers of the tables between calls is right only while it sees every write.
//! An edit by SQL and a queued call of the old instance after a publish are writes that it does not
//! see. `native-host/outside-writes.patch` reports them.

use std::cell::Cell;

use spacetimedb::Timestamp;

/// The Native Host calls this under the write lock of the Shard, before the first reducer of this
/// instance and before the next one after a write that this instance did not make. Memory that does
/// not check its own rows must be dropped here.
#[unsafe(no_mangle)]
pub extern "C" fn lyracore_forget() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        spacetimedb::native::outside_write();
        // A patch would leave closures of the old code.
        spacetimedb::native::drop_watchers();
    }
    crate::aoi::held::start_over();
    crate::compact::start_over();
    crate::combat::reach::start_over();
    crate::hunter_trap::start_over();
    crate::creatures::patrol::start_over();
    crate::creatures::patrol_sleep::start_over();
    crate::creatures::quiet::start_over();
    crate::quest::reward_casts::forget();
    crate::rest::start_over();
    crate::spell::movement::start_over();
}

/// Whether the tables have the watchers of one memory. A patch and a write from outside drop them all.
#[derive(Default)]
pub(crate) struct Watched(Cell<u64>);

impl Watched {
    /// Never in WASM, whose tables cannot tell of every write.
    pub(crate) fn holds(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.0.get() == spacetimedb::native::watchers();
        #[cfg(target_arch = "wasm32")]
        false
    }

    /// The tables have the watchers now. What they missed must be dropped.
    pub(crate) fn set(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.0.set(spacetimedb::native::watchers());
    }
}

/// Something read from tables that only imports and edits of content write. Each of those writers in
/// the Module must call `forget`.
#[derive(Default)]
pub(crate) struct Remembered<T> {
    /// The last call that wrote. It can fail, so what it reads lasts for one read.
    written: Option<Timestamp>,
    held: Option<T>,
}

impl<T> Remembered<T> {
    /// A call that writes may roll back, so its reads cannot be shared.
    pub(crate) fn can_hold(&self, call: Timestamp) -> bool {
        self.written != Some(call) && crate::aoi::held::host_reports()
    }

    pub(crate) fn read(&mut self, call: Timestamp, load: impl FnOnce() -> T) -> &mut T {
        self.read_on(crate::aoi::held::host_reports(), call, load)
    }

    fn read_on(&mut self, reports: bool, call: Timestamp, load: impl FnOnce() -> T) -> &mut T {
        if self.written.is_some() || !reports {
            self.held = None;
            self.written = self.written.filter(|&written| written == call);
        }
        self.held.get_or_insert_with(load)
    }

    pub(crate) fn forget(&mut self, call: Timestamp) {
        *self = Self {
            written: Some(call),
            held: None,
        };
    }
}

/// What a pass derives from content tables. It starts empty again once one of them was written, so
/// no writer has to name it. `at` takes the sum of `Table::revision` over the tables that it reads.
#[derive(Default)]
pub(crate) struct Derived<T> {
    revision: Option<u64>,
    held: T,
}

impl<T: Default> Derived<T> {
    /// Without revisions, what this returns is always empty.
    pub(crate) fn at(&mut self, revision: Option<u64>) -> &mut T {
        if revision.is_none() || self.revision != revision {
            *self = Self {
                revision,
                held: T::default(),
            };
        }
        &mut self.held
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tables_drop_their_watchers_when_the_module_forgets() {
        let before = spacetimedb::native::watchers();
        lyracore_forget();
        assert_ne!(spacetimedb::native::watchers(), before);
    }

    #[test]
    fn a_memory_learns_that_the_tables_dropped_its_watchers() {
        let watched = Watched::default();
        assert!(!watched.holds());
        watched.set();
        assert!(watched.holds());
        spacetimedb::native::drop_watchers();
        assert!(!watched.holds());
    }

    #[test]
    fn what_a_pass_derives_ends_with_the_next_write() {
        let mut held = Derived::<Vec<u8>>::default();
        held.at(Some(3)).push(1);
        held.at(Some(3)).push(2);
        assert_eq!(*held.at(Some(3)), [1, 2]);
        assert!(held.at(Some(4)).is_empty());
        held.at(None).push(1);
        assert!(held.at(None).is_empty());
    }

    #[test]
    fn a_write_and_its_rollback_are_both_seen() {
        let call = Timestamp::from_micros_since_unix_epoch;
        let mut row = Remembered::default();
        assert_eq!(*row.read_on(true, call(1), || "old"), "old");
        assert_eq!(*row.read_on(true, call(2), || unreachable!()), "old");
        // This call writes, reads its own write and fails.
        row.forget(call(3));
        assert_eq!(*row.read_on(true, call(3), || "new"), "new");
        assert_eq!(*row.read_on(true, call(4), || "old"), "old");
        assert_eq!(*row.read_on(true, call(5), || unreachable!()), "old");
    }

    #[test]
    fn a_host_that_reports_nothing_gets_a_fresh_read_each_time() {
        let call = Timestamp::from_micros_since_unix_epoch;
        let mut row = Remembered::default();
        assert_eq!(*row.read_on(false, call(1), || 1), 1);
        assert_eq!(*row.read_on(false, call(1), || 2), 2);
    }
}
