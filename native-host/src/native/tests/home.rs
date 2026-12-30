//! Rules that name a table without numbers, as they do for a table whose facts live in a `Home`.
use super::*;
use crate::host::native::live_commits;
use spacetimedb_lib::{
    RawModuleDef,
    db::raw_def::{v9::direct, v10::RawModuleDefV10Builder},
};
use spacetimedb_sats::{AlgebraicType, ProductType};

static RULES: abi::Rules = abi::Rules {
    header: abi::HEADER,
    describe,
    open,
    call,
    prepare,
    finish: end,
    undo: end,
    close,
    scan,
    edit,
    count,
};
const IMAGE: Image = Image {
    dispatch: None,
    import: None,
    forget: None,
    outside_write: None,
    limit_drops: None,
    rules: &RULES,
};
const REDUCERS: [&str; 2] = ["change", "touch"];

struct World {
    table: u32,
    changed: bool,
}

unsafe extern "C" fn describe(sink: abi::Sink) -> abi::Status {
    let mut module = RawModuleDefV10Builder::new();
    let row = ProductType::from([("id", AlgebraicType::U64), ("value", AlgebraicType::U32)]);
    module
        .build_table_with_new_type("volatile_fact", row, true)
        .with_primary_key(0)
        .with_unique_constraint(0)
        .with_index_no_accessor_name(direct(0), "volatile_fact_id_idx")
        .finish();
    for name in REDUCERS {
        module.add_reducer(name, ProductType::unit());
    }
    let bytes = bsatn::to_vec(&RawModuleDef::V10(module.finish())).unwrap();
    unsafe { (sink.write)(sink.ctx, bytes.as_slice().into()) }
}

unsafe extern "C" fn open(open: *const abi::Open, world: *mut abi::Handle) -> abi::Status {
    let table = unsafe { (*open).tables.get() }[0].id;
    let changed = false;
    unsafe { world.write(Box::into_raw(Box::new(World { table, changed })).cast()) };
    abi::OK
}

unsafe extern "C" fn close(world: abi::Handle) -> abi::Status {
    drop(unsafe { Box::from_raw(world.cast::<World>()) });
    abi::OK
}

unsafe extern "C" fn call(world: abi::Handle, call: *const abi::Call, _: abi::Sink) -> abi::Status {
    let reducer = unsafe { (*call).reducer };
    unsafe { &mut *world.cast::<World>() }.changed = REDUCERS[reducer as usize] == "change";
    abi::OK
}

unsafe extern "C" fn prepare(world: abi::Handle, changes: abi::Changes) -> abi::Status {
    let world = unsafe { &*world.cast::<World>() };
    let numbers = abi::Changed {
        table: world.table,
        rows: 0,
        added: 0,
        removed: 0,
    };
    let mut read = false;
    let status = unsafe { (changes.table)(changes.ctx, numbers, &mut read) };
    if status != abi::OK || !read || !world.changed {
        return status;
    }
    let row = bsatn::to_vec(&(7u64, 11u32)).unwrap();
    unsafe { (changes.emit)(changes.ctx, world.table, abi::ADDED, row.as_slice().into()) }
}

unsafe extern "C" fn end(_: abi::Handle) -> abi::Status {
    abi::OK
}

unsafe extern "C" fn scan(_: abi::Handle, _: abi::Scan, _: abi::Rows) -> abi::Status {
    abi::FAILURE
}

unsafe extern "C" fn edit(_: abi::Handle, _: abi::Edit, _: abi::Sink, _: *mut u64) -> abi::Status {
    abi::FAILURE
}

unsafe extern "C" fn count(_: abi::Handle, _: u32, _: *mut u64) -> abi::Status {
    abi::FAILURE
}

#[test]
fn a_reader_hears_nothing_of_a_call_that_left_every_row() -> Result<()> {
    let shard = Shard::with_image(TestDB::in_memory()?.db, true, IMAGE)?;
    let (sender, mut commits) = live_commits();
    shard.host.read_live(&["volatile_fact"], sender)?;
    shard.call("touch", None)?;
    assert!(commits.try_recv().is_err());
    shard.call("change", None)?;
    let commit = commits.try_recv()?;
    let [rows] = &commit.tables[..] else {
        panic!("{} tables", commit.tables.len())
    };
    let row = bsatn::to_vec(&(7u64, 11u32))?;
    assert!(rows.added.iter().eq([&row[..]]));
    assert_eq!(rows.removed.iter().count(), 0);
    Ok(())
}
