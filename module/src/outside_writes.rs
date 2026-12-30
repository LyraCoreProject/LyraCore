//! What the Module remembers of the tables between calls is right only while it sees every write.
//! An edit by SQL and a queued call of the old instance after a publish are writes that it does not
//! see. `native-host/outside-writes.patch` reports them.

use spacetimedb::Timestamp;

/// The Native Host calls this under the write lock of the Shard, before the first reducer of this
/// instance and before the next one after a write that this instance did not make. Memory that does
/// not check its own rows must be dropped here.
#[unsafe(no_mangle)]
pub extern "C" fn lyracore_forget() {
    crate::aoi::held::start_over();
    crate::combat::reach::start_over();
    crate::hunter_trap::start_over();
    crate::items::start_over();
    crate::creatures::patrol::start_over();
    crate::creatures::patrol_sleep::forget_imported();
    crate::quest::reward_casts::forget();
    crate::rest::start_over();
    crate::spell::movement::start_over();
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

#[cfg(test)]
mod tests {
    use super::*;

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
