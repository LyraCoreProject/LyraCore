use super::*;
use spacetimedb_lib::ConnectionId;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::ops::Bound;

thread_local! { static FORGOT: Cell<bool> = const { Cell::new(false) }; }

#[unsafe(no_mangle)]
pub extern "C" fn lyracore_forget() {
    FORGOT.set(true);
}

pub fn forgot() -> bool {
    FORGOT.replace(false)
}

/// Refuses what generated rules refuse.
pub fn decode<T: spacetimedb_lib::de::DeserializeOwned>(mut args: &[u8]) -> Result<T, CallError> {
    let wrong = CallError::InvalidArguments;
    let value = bsatn::from_reader(&mut args).map_err(|error| wrong(error.to_string()))?;
    if !args.is_empty() {
        return Err(wrong(format!("{} trailing bytes", args.len())));
    }
    Ok(value)
}

/// A reducer that the world sockets call.
pub fn of_a_socket(name: &str) -> bool {
    name.starts_with("native_world_") || name.starts_with("native_logon_")
}

/// The value 0 fails, and the error tells all that the rules know of the call.
pub fn answer(name: &str, value: u32, ctx: &Context<'_>) -> Result<Option<Vec<u8>>, CallError> {
    if value != 0 {
        return Ok(None);
    }
    let claims = std::str::from_utf8(ctx.claims).unwrap();
    let (sender, id, time) = (ctx.sender().unwrap(), ctx.connection, ctx.time().unwrap());
    let known = format!("{name} {sender:?} {id:?} {claims} {time}");
    Err(CallError::User(known.into()))
}

pub fn tables(def: &mut RawModuleDefV10Builder) {
    def.build_table_with_new_type("ordinary", [("id", Ty::U64), ("value", Ty::U32)], false)
        .with_access(spacetimedb_lib::db::raw_def::v9::TableAccess::Public)
        .with_auto_inc_primary_key(0u16)
        .with_index(btree(0u16), "ordinary_key", "id")
        .finish();
    def.build_table_with_new_type(
        "outgoing",
        [("id", Ty::U64), ("target", Ty::identity()), ("value", Ty::U32)],
        true,
    )
    .with_auto_inc_primary_key(0u16)
    .with_index(btree(0u16), "outgoing_key", "id")
    .finish();
    def.add_outbox(
        "outgoing",
        "put",
        1u16,
        [2u16.into()],
        None::<&str>,
        spacetimedb_lib::hash_bytes(b"fixture"),
    );
}

#[derive(Default)]
pub struct Values {
    rows: BTreeMap<u64, u32>,
    before: BTreeMap<u64, Option<u32>>,
}

impl Values {
    pub fn value(&self) -> Option<u32> {
        self.rows.get(&KEY).copied()
    }

    pub fn len(&self) -> u64 {
        self.rows.len() as u64
    }

    pub fn set(&mut self, key: u64, value: Option<u32>) {
        let previous = match value {
            Some(v) => self.rows.insert(key, v),
            None => self.rows.remove(&key),
        };
        self.before.entry(key).or_insert(previous);
    }

    /// Keeps the first byte of each turn under the number of its connection, and 100 higher if its player
    /// asked for it. An empty turn is refused.
    pub fn turn(&mut self, args: &[u8]) -> bool {
        type Args = (Vec<(ConnectionId, Vec<u8>, Option<(f32, f32)>)>,);
        let (turns,): Args = bsatn::from_slice(args).unwrap();
        for (connection, info, sample) in turns {
            let Some(first) = info.first() else {
                return false;
            };
            let key = connection.to_u128() as u64 + 100 * u64::from(sample.is_some());
            self.set(key, Some((*first).into()));
        }
        true
    }

    pub fn scan(
        &self,
        scan: &abi::Scan,
        visit: &mut dyn FnMut(&[u8]) -> Result<(), abi::Status>,
    ) -> Result<(), abi::Status> {
        let bounds = match scan.kind {
            abi::ALL => (Bound::Unbounded, Bound::Unbounded),
            abi::POINT => {
                let key = bsatn::from_slice::<u64>(unsafe { scan.key.get() }).unwrap();
                (Bound::Included(key), Bound::Included(key))
            }
            abi::RANGE => (
                bsatn::from_slice(unsafe { scan.lower.get() }).unwrap(),
                bsatn::from_slice(unsafe { scan.upper.get() }).unwrap(),
            ),
            _ => return Err(abi::FAILURE),
        };
        for (id, value) in self.rows.range(bounds) {
            let mut row = [0; 12];
            row[..8].copy_from_slice(&id.to_le_bytes());
            row[8..].copy_from_slice(&value.to_le_bytes());
            visit(&row)?;
        }
        Ok(())
    }

    pub fn edit(&mut self, kind: u32, bytes: &[u8]) -> Result<(u64, Vec<u8>), abi::Status> {
        let (key, value) = bsatn::from_slice::<(u64, u32)>(bytes).map_err(|_| abi::FAILURE)?;
        let old = self.rows.get(&key);
        match kind {
            abi::INSERT if old.is_some_and(|v| *v != value) => Err(abi::UNIQUE),
            abi::INSERT => {
                self.set(key, Some(value));
                Ok((0, vec![]))
            }
            abi::DELETE if old == Some(&value) => {
                self.set(key, None);
                Ok((1, vec![]))
            }
            abi::DELETE => Ok((0, vec![])),
            _ => Err(abi::FAILURE),
        }
    }

    pub fn prepare(&self, changes: &Changes, table: Table) -> Result<(), abi::Status> {
        let changed = self.before.iter().map(|(key, old)| (key, old.as_ref(), self.rows.get(key)));
        let changed: Vec<_> = changed.filter(|(_, old, new)| old != new).collect();
        let numbers = abi::Changed {
            table: table.0,
            rows: self.rows.len() as u64,
            added: changed.iter().filter(|(_, _, new)| new.is_some()).count() as u64,
            removed: changed.iter().filter(|(_, old, _)| old.is_some()).count() as u64,
        };
        if changed.is_empty() || !changes.table(numbers)? {
            return Ok(());
        }
        for (key, old, new) in changed {
            for (kind, value) in [(abi::REMOVED, old), (abi::ADDED, new)] {
                if let Some(value) = value {
                    changes.emit(table, kind, &bsatn::to_vec(&(key, value)).unwrap())?;
                }
            }
        }
        Ok(())
    }

    pub fn finish(&mut self) {
        self.before.clear();
    }

    pub fn undo(&mut self) {
        for (id, old) in std::mem::take(&mut self.before) {
            match old {
                Some(v) => self.rows.insert(id, v),
                None => self.rows.remove(&id),
            };
        }
    }
}
