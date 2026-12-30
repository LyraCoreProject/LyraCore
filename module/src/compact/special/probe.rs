//! Proves for each entry of [`TABLES`] that its watcher tells of the Characters in a row.

use spacetimedb::sats::bsatn;
use spacetimedb::{ReducerContext, Table};

use super::{may_have, Entry, TABLES, WORDS};

/// No Character of a fixture has it.
const GUID: u64 = 0x7fff_0000;

pub(super) struct Probe<'a> {
    pub(super) ctx: &'a ReducerContext,
    bit: u32,
    silent: Vec<String>,
}

impl Probe<'_> {
    /// Writes and deletes a row of zeros that `name` makes about the Character.
    pub(super) fn row<T: Table>(&mut self, table: T, name: impl FnOnce(&mut T::Row, u64)) {
        let mut row: T::Row = bsatn::from_reader(&mut &[0; 1024][..]).expect("a row of zeros");
        name(&mut row, GUID);
        let row = self.listen::<T, _>("insert", || table.insert(row));
        assert!(self.listen::<T, _>("delete", || table.delete(row)));
    }

    fn listen<T: Table, R>(&mut self, what: &str, write: impl FnOnce() -> R) -> R {
        let unsure = || WORDS.with_borrow(|words| words.get(&GUID).map_or(0, |word| word.unsure));
        may_have(self.ctx, GUID, u32::MAX);
        assert_eq!(unsure(), 0, "every table was asked");
        let written = write();
        if unsure() & self.bit == 0 {
            let row = std::any::type_name::<T::Row>();
            self.silent.push(format!("{what} of {row}"));
        }
        written
    }
}

/// Fails with the writes that made no bit of a Character unsure.
#[spacetimedb::reducer]
pub fn debug_probe_special_word(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if !crate::compact::ready(ctx) {
        return Err("the special word is not in use".into());
    }
    let probe = |entry: &Entry| {
        let mut probe = Probe {
            ctx,
            bit: entry.bit,
            silent: Vec::new(),
        };
        (entry.probe)(&mut probe);
        probe.silent
    };
    let silent: Vec<_> = TABLES.iter().flat_map(probe).collect();
    if silent.is_empty() {
        return Ok(());
    }
    Err(format!("no watcher told of: {}", silent.join(", ")))
}
