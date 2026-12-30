//! Proves for each entry of a list of watchers that the watcher tells of a write to its table.

use spacetimedb::sats::bsatn;
use spacetimedb::{ReducerContext, Table};

/// No object of a fixture has it, and it reads as the GUID of a Character.
const GUID: u64 = 0x7fff_0000;

pub(super) struct Probe<'a> {
    pub(super) ctx: &'a ReducerContext,
    /// Makes the memory know something about the GUID.
    learn: &'a dyn Fn(u64),
    /// Whether it has forgotten that since.
    forgot: &'a dyn Fn(u64) -> bool,
    silent: Vec<String>,
}

impl Probe<'_> {
    /// Writes and deletes a row of zeros that `name` makes about the GUID.
    pub(super) fn row<T: Table>(&mut self, table: T, name: impl FnOnce(&mut T::Row, u64)) {
        let mut row: T::Row = bsatn::from_reader(&mut &[0; 1024][..]).expect("a row of zeros");
        name(&mut row, GUID);
        let row = self.listen::<T, _>("insert", || table.insert(row));
        assert!(self.listen::<T, _>("delete", || table.delete(row)));
    }

    fn listen<T: Table, R>(&mut self, what: &str, write: impl FnOnce() -> R) -> R {
        (self.learn)(GUID);
        assert!(!(self.forgot)(GUID), "the memory learned nothing");
        let written = write();
        if !(self.forgot)(GUID) {
            let row = std::any::type_name::<T::Row>();
            self.silent.push(format!("{what} of {row}"));
        }
        written
    }
}

/// Fails with the writes that no watcher told of.
pub(super) fn run(
    ctx: &ReducerContext,
    probe: impl FnOnce(&mut Probe),
    learn: impl Fn(u64),
    forgot: impl Fn(u64) -> bool,
) -> Vec<String> {
    let mut found = Probe {
        ctx,
        learn: &learn,
        forgot: &forgot,
        silent: Vec::new(),
    };
    probe(&mut found);
    found.silent
}

pub(super) fn verdict(silent: Vec<String>) -> Result<(), String> {
    if silent.is_empty() {
        return Ok(());
    }
    Err(format!("no watcher told of: {}", silent.join(", ")))
}
