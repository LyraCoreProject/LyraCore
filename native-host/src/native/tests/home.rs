//! Rules that name a table without numbers, as they do for a table whose facts live in a `Home`.
use super::*;
use crate::host::native::{actor::Writer, live_commits, tx::World};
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

struct Facts {
    table: u32,
    changed: bool,
    rows: Vec<Vec<u8>>,
}

fn fact(id: u64) -> Vec<u8> {
    bsatn::to_vec(&(id, 11u32)).unwrap()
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
    let facts = Facts {
        table,
        changed: false,
        rows: vec![],
    };
    unsafe { world.write(Box::into_raw(Box::new(facts)).cast()) };
    abi::OK
}

unsafe extern "C" fn close(world: abi::Handle) -> abi::Status {
    drop(unsafe { Box::from_raw(world.cast::<Facts>()) });
    abi::OK
}

unsafe extern "C" fn call(world: abi::Handle, call: *const abi::Call, _: abi::Sink) -> abi::Status {
    let reducer = unsafe { (*call).reducer };
    unsafe { &mut *world.cast::<Facts>() }.changed = REDUCERS[reducer as usize] == "change";
    abi::OK
}

unsafe extern "C" fn prepare(world: abi::Handle, changes: abi::Changes) -> abi::Status {
    let world = unsafe { &*world.cast::<Facts>() };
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
    let row = fact(7);
    unsafe { (changes.emit)(changes.ctx, world.table, abi::ADDED, row.as_slice().into()) }
}

unsafe extern "C" fn end(_: abi::Handle) -> abi::Status {
    abi::OK
}

unsafe extern "C" fn scan(world: abi::Handle, _: abi::Scan, rows: abi::Rows) -> abi::Status {
    for row in &unsafe { &*world.cast::<Facts>() }.rows {
        let status = unsafe { (rows.row)(rows.ctx, row.as_slice().into(), (&[][..]).into()) };
        if status != abi::OK {
            return status;
        }
    }
    abi::OK
}

unsafe extern "C" fn edit(_: abi::Handle, _: abi::Edit, _: abi::Sink, _: *mut u64) -> abi::Status {
    abi::OVERFLOW
}

unsafe extern "C" fn count(world: abi::Handle, _: u32, count: *mut u64) -> abi::Status {
    unsafe { count.write((*world.cast::<Facts>()).rows.len() as u64) };
    abi::OK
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
    assert!(rows.added.iter().eq([&fact(7)[..]]));
    assert_eq!(rows.removed.iter().count(), 0);
    Ok(())
}

#[test]
fn sql_tells_that_a_home_cannot_keep_an_id() -> Result<()> {
    let shard = Shard::with_image(TestDB::in_memory()?.db, true, IMAGE)?;
    let refused = shard.sql("INSERT INTO volatile_fact (id, value) VALUES (7, 11)");
    let error = format!("{:#}", refused.unwrap_err());
    assert!(error.contains("does not fit its live table"), "{error}");
    Ok(())
}

/// A writer with its world, before the actor owns it. The runtime must live as long.
fn writer(image: Image) -> Result<(Writer, Runtime)> {
    let db = TestDB::in_memory()?.db;
    let (env, runtime) = instance_env(db.clone())?;
    let _entered = runtime.enter();
    let context = ModuleCreationContext {
        replica_ctx: env.replica_ctx,
        scheduler: Scheduler::open(db.clone()).0,
        idc_sender: env.idc_sender,
        program_hash: Hash::ZERO,
        energy_monitor: Arc::new(NullEnergyMonitor),
    };
    let (_, mut writer) = Actor::prepare(context, image.describe()?, Some(image.clone()))?;
    let instance = writer.native_instance();
    let world = with_auto_commit(&db, |tx| {
        for table in instance.def.tables() {
            crate::db::update::create_table_from_def(&db, tx, &instance.def, table)?;
        }
        World::from_tx(&image, &instance.env, &instance.def, tx)
    })?;
    instance.world = Some(world);
    drop(_entered);
    Ok((writer, runtime))
}

fn rows(writer: &mut Writer) -> &mut Vec<Vec<u8>> {
    let world = writer.native_instance().world.as_ref().unwrap();
    &mut unsafe { &mut *world.handle.cast::<Facts>() }.rows
}

unsafe extern "C" fn import(
    world: abi::Handle,
    _: u32,
    bytes: abi::Bytes,
    ends: abi::Slice<usize>,
) -> abi::Status {
    let rows = &mut unsafe { &mut *world.cast::<Facts>() }.rows;
    let mut start = 0;
    for &end in unsafe { ends.get() } {
        rows.push(unsafe { bytes.get() }[std::mem::replace(&mut start, end)..end].to_vec());
    }
    rows.sort();
    abi::OK
}

#[test]
fn a_reload_moves_rows_into_a_home_with_an_order_of_its_own() -> Result<()> {
    let (mut old, _old) = writer(IMAGE)?;
    *rows(&mut old) = vec![fact(2), fact(1)];
    let sorts = Image {
        import: Some(import),
        ..IMAGE
    };
    let (mut next, _next) = writer(sorts)?;
    let next_instance = next.native_instance();
    next_instance.transfer(old.native_instance())?;
    assert_eq!(*rows(&mut next), [fact(1), fact(2)]);

    unsafe extern "C" fn doubles(
        world: abi::Handle,
        table: u32,
        bytes: abi::Bytes,
        ends: abi::Slice<usize>,
    ) -> abi::Status {
        let status = unsafe { import(world, table, bytes, ends) };
        let rows = &mut unsafe { &mut *world.cast::<Facts>() }.rows;
        rows[0] = rows[1].clone();
        status
    }
    let doubles = Image {
        import: Some(doubles),
        ..IMAGE
    };
    let (mut next, _next) = writer(doubles)?;
    let doubled = next.native_instance().transfer(old.native_instance());
    assert_eq!(
        doubled.unwrap_err().to_string(),
        "live rows changed in volatile_fact"
    );
    assert!(!old.fenced());
    Ok(())
}

#[test]
fn a_panic_in_the_running_rules_fences_them_when_a_reload_reads() -> Result<()> {
    unsafe extern "C" fn panics(_: abi::Handle, _: abi::Scan, _: abi::Rows) -> abi::Status {
        abi::PANIC
    }
    static PANICS: abi::Rules = abi::Rules {
        header: abi::HEADER,
        describe,
        open,
        call,
        prepare,
        finish: end,
        undo: end,
        close,
        scan: panics,
        edit,
        count,
    };
    let broken = Image {
        rules: &PANICS,
        import: Some(import),
        ..IMAGE
    };
    let whole = Image {
        import: Some(import),
        ..IMAGE
    };
    // The panic of the candidate, then the one of the running rules.
    for (running, candidate) in [(whole.clone(), broken.clone()), (broken, whole)] {
        let running_panics = std::ptr::eq(running.rules, &PANICS);
        let (mut old, _old) = writer(running)?;
        rows(&mut old).push(fact(1));
        let (mut next, _next) = writer(candidate)?;
        let moved = next.native_instance().transfer(old.native_instance());
        assert!(moved.is_err());
        assert_eq!(old.fenced(), running_panics);
    }
    Ok(())
}
