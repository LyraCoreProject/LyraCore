//! Small rules for `convert.py`. The same source is the WASM Module of an old Realm (`old`, and `foreign`,
//! which is no LyraCore) and the native library that takes its place (no feature, `fewer` and `changed`).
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

/// Only the old rules declare it, and nothing writes it.
#[cfg(feature = "old")]
#[table(accessor = retired)]
struct Retired {
    #[primary_key]
    id: u64,
}

#[cfg(not(feature = "fewer"))]
#[table(accessor = note)]
struct Note {
    #[primary_key]
    id: u64,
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
    ctx.db.note().insert(Note { id });
    #[cfg(not(feature = "foreign"))]
    ctx.db.unit().insert(Unit { id });
    #[cfg(not(any(feature = "old", feature = "foreign")))]
    ctx.db.added().insert(Added { id });
}

#[cfg(not(feature = "foreign"))]
#[reducer]
fn native_shard_start(_: &ReducerContext, _tables: Vec<String>) {}

#[cfg(not(feature = "foreign"))]
#[reducer]
fn native_shard_publish(_: &ReducerContext, _tables: Vec<String>) {}

#[cfg(not(feature = "foreign"))]
#[reducer]
fn native_shard_stop(_: &ReducerContext) {}
