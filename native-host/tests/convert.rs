//! Small rules for `convert.py`. The same source is the WASM Module of an old Realm (`old`, and `foreign`,
//! which is no LyraCore) and the native library that takes its place (no feature, and the ones that
//! something refuses: `fewer`, `changed` and `picky`). `stuck` is the library of an old Realm.
use spacetimedb::{ReducerContext, reducer, table};

#[cfg(not(target_arch = "wasm32"))]
mod library {
    use spacetimedb::native;

    #[unsafe(no_mangle)]
    pub extern "C" fn lyracore_rules() -> *const native::abi::Header {
        &native::RULES.header
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn lyracore_forget() {
        native::outside_write();
        native::drop_watchers();
    }
}

#[cfg(not(feature = "changed"))]
type Value = u32;
#[cfg(feature = "changed")]
type Value = String;

#[table(accessor = saved)]
struct Saved {
    #[primary_key]
    #[auto_inc]
    id: u64,
    value: Value,
}

/// With it a log is the largest file of the Realm, so that `convert.py` can limit the logs alone.
#[cfg(feature = "old")]
#[used]
static LARGE: [u8; 1 << 20] = [1; 1 << 20];

/// Only the old rules declare it, and nothing writes it.
#[cfg(feature = "old")]
#[table(accessor = retired)]
struct Retired {
    #[primary_key]
    id: u64,
}

#[cfg(any(feature = "old", feature = "foreign"))]
#[table(accessor = note)]
struct Note {
    #[primary_key]
    id: u64,
}

/// The new rules append a column.
#[cfg(not(any(feature = "old", feature = "foreign", feature = "fewer")))]
#[table(accessor = note)]
struct Note {
    #[primary_key]
    id: u64,
    #[default(7u32)]
    extra: u32,
}

/// The Host runs no Module that has such a table and not the three reducers below.
#[cfg(not(feature = "foreign"))]
#[table(accessor = unit, name = "volatile_unit")]
struct Unit {
    #[primary_key]
    id: u64,
}

#[cfg(not(any(feature = "old", feature = "foreign")))]
#[table(accessor = added)]
struct Added {
    #[primary_key]
    id: u64,
}

#[cfg(not(any(feature = "fewer", feature = "changed")))]
#[reducer]
fn put(ctx: &ReducerContext, value: u32) {
    use spacetimedb::Table;

    let id = ctx.db.saved().insert(Saved { id: 0, value }).id;
    ctx.db.note().insert(Note {
        id,
        #[cfg(not(any(feature = "old", feature = "foreign")))]
        extra: 1,
    });
    #[cfg(not(feature = "foreign"))]
    ctx.db.unit().insert(Unit { id });
    #[cfg(not(any(feature = "old", feature = "foreign")))]
    ctx.db.added().insert(Added { id });
}

#[cfg(feature = "old")]
#[reducer]
fn fill(ctx: &ReducerContext, notes: u64) {
    use spacetimedb::Table;

    for id in 0..notes {
        ctx.db.note().insert(Note { id: 1 << 32 | id });
    }
}

#[cfg(not(feature = "foreign"))]
#[reducer]
fn native_shard_start(_: &ReducerContext, _tables: Vec<String>) {}

#[cfg(not(any(feature = "foreign", feature = "picky")))]
#[reducer]
fn native_shard_publish(_: &ReducerContext, _tables: Vec<String>) {}

/// The rules of LyraCore refuse a Host that treats other tables as Volatile Tables.
#[cfg(feature = "picky")]
#[reducer]
fn native_shard_publish(_: &ReducerContext, tables: Vec<String>) -> Result<(), String> {
    Err(format!("not for {tables:?}"))
}

#[cfg(not(any(feature = "foreign", feature = "stuck")))]
#[reducer]
fn native_shard_stop(_: &ReducerContext) {}

/// A Host never replaces rules that fail their save.
#[cfg(feature = "stuck")]
#[reducer]
fn native_shard_stop(_: &ReducerContext) -> Result<(), String> {
    Err("the save fails".into())
}
