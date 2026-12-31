//! Small rules with or without the tables of a Package. The Package reads the rows that the tables hold
//! between calls and watches their writes, as the rules of the game do.
use spacetimedb::{ReducerContext, native, reducer, table};

#[unsafe(no_mangle)]
pub extern "C" fn lyracore_rules() -> *const native::abi::Header {
    &native::RULES.header
}

#[unsafe(no_mangle)]
pub extern "C" fn lyracore_forget() {
    native::outside_write();
    native::drop_watchers();
}

/// How many writes the watchers heard since the last `put`.
#[table(accessor = heard)]
struct Heard {
    #[primary_key]
    id: u32,
    writes: u32,
}

#[reducer]
fn native_shard_publish(_: &ReducerContext, _tables: Vec<String>) {}

#[reducer]
fn native_shard_start(_: &ReducerContext, _tables: Vec<String>) {}

/// Rules without Volatile Tables need none.
#[cfg(feature = "package")]
#[reducer]
fn native_shard_stop(_: &ReducerContext) {}

#[reducer]
fn block(_: &ReducerContext) {
    loop {
        std::hint::spin_loop()
    }
}

#[cfg(feature = "package")]
mod package {
    use super::{Heard, heard};
    use spacetimedb::{ReducerContext, Table, native, reducer, table};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    #[table(accessor = package_row)]
    struct PackageRow {
        #[primary_key]
        id: u32,
        value: u32,
    }

    #[table(accessor = package_note)]
    struct PackageNote {
        #[primary_key]
        id: u32,
    }

    #[table(accessor = package_unit, name = "volatile_package_unit")]
    struct PackageUnit {
        #[primary_key]
        id: u32,
        value: u32,
    }

    thread_local! {
        static WATCHERS: Cell<u64> = const { Cell::new(0) };
        static WRITES: Cell<u32> = const { Cell::new(0) };
        static LAST: RefCell<Option<Rc<PackageRow>>> = const { RefCell::new(None) };
    }

    fn count() {
        WRITES.set(WRITES.get() + 1);
    }

    #[reducer]
    fn put(ctx: &ReducerContext, value: u32) {
        if WATCHERS.replace(native::watchers()) != native::watchers() {
            ctx.db.package_row().on_write(|_, _| count());
            ctx.db.package_unit().on_write(|_, _| count());
        }
        WRITES.set(0);
        LAST.take();
        ctx.db
            .package_row()
            .id()
            .insert_or_update(PackageRow { id: 1, value });
        ctx.db
            .package_unit()
            .id()
            .insert_or_update(PackageUnit { id: 1, value });
        ctx.db
            .package_note()
            .id()
            .insert_or_update(PackageNote { id: 1 });
    }

    /// The values that the saved and the live table must have. 0 stands for no row.
    #[reducer]
    fn check(ctx: &ReducerContext, row: u32, unit: u32) {
        let found = ctx.db.package_row().id().find_shared(1);
        assert_eq!(found.as_ref().map_or(0, |found| found.value), row);
        let live = ctx.db.package_unit().id().find(1);
        assert_eq!(live.map_or(0, |live| live.value), unit);
        assert_eq!(ctx.db.package_note().count(), u64::from(row != 0));
        // Without a write in between, the next check gets the same row and no copy of it.
        let last = LAST.replace(found.clone());
        assert!(last.is_none_or(|last| Rc::ptr_eq(&last, &found.unwrap())));
        ctx.db.heard().id().insert_or_update(Heard {
            id: 1,
            writes: WRITES.get(),
        });
    }

    /// Empties the saved tables as Package Teardown does.
    #[reducer]
    fn clear(_: &ReducerContext) {
        LAST.take();
        for name in ["package_row", "package_note"] {
            let id = native::table_id_from_name(name).unwrap();
            assert_eq!(native::datastore_clear(id).unwrap(), 1);
        }
    }
}
