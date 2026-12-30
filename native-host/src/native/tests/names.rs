//! The Host deletes the row of a finished timer and of an answered message itself. The scheduler and
//! the message actor run here with rules that only note which tables the Host names.
use super::*;
use crate::host::idc_actor::{self, IdcConfig};
use crate::host::native::loader::Lookup;
use anyhow::Context;
use spacetimedb_lib::{
    RawModuleDef, ScheduleAt, Timestamp,
    db::raw_def::{v9::direct, v10::RawModuleDefV10Builder},
};
use spacetimedb_primitives::{ColId, TableId};
use spacetimedb_sats::{AlgebraicType, ProductType};
use spacetimedb_schema::def::ModuleDef;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

type Named = Vec<u32>;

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
    outside_write: Some(name),
    limit_drops: None,
    rules: &RULES,
};

unsafe extern "C" fn describe(sink: abi::Sink) -> abi::Status {
    let mut module = RawModuleDefV10Builder::new();
    let alarm = module
        .build_table_with_new_type(
            "alarm",
            ProductType::from([("id", AlgebraicType::U64), ("at", ScheduleAt::get_type())]),
            true,
        )
        .with_auto_inc_primary_key(0)
        .with_index_no_accessor_name(direct(0), "alarm_id_idx")
        .finish();
    module.add_reducer("ring", ProductType::from([("row", alarm.into())]));
    module.add_schedule("alarm", 1, "ring");
    let letter = module
        .build_table_with_new_type(
            "letter",
            ProductType::from([
                ("id", AlgebraicType::U64),
                ("target", AlgebraicType::identity()),
                ("text", AlgebraicType::String),
            ]),
            true,
        )
        .with_auto_inc_primary_key(0)
        .with_index_no_accessor_name(direct(0), "letter_id_idx")
        .finish();
    let answer = AlgebraicType::result(AlgebraicType::unit(), AlgebraicType::String);
    module.add_reducer(
        "answered",
        ProductType::from([("row", letter.into()), ("answer", answer)]),
    );
    module.add_outbox(
        "letter",
        "receive",
        1,
        [ColId(2)],
        Some("answered"),
        Hash::ZERO,
    );
    module.add_reducer("nothing", ProductType::unit());
    let bytes = bsatn::to_vec(&RawModuleDef::V10(module.finish())).unwrap();
    unsafe { (sink.write)(sink.ctx, bytes.as_slice().into()) }
}

unsafe extern "C" fn open(_: *const abi::Open, world: *mut abi::Handle) -> abi::Status {
    unsafe { world.write(Box::into_raw(Box::new(Named::new())).cast()) };
    abi::OK
}

unsafe extern "C" fn close(world: abi::Handle) -> abi::Status {
    drop(unsafe { Box::from_raw(world.cast::<Named>()) });
    abi::OK
}

unsafe extern "C" fn name(world: abi::Handle, table: u32) -> abi::Status {
    unsafe { &mut *world.cast::<Named>() }.push(table);
    abi::OK
}

unsafe extern "C" fn call(_: abi::Handle, _: *const abi::Call, _: abi::Sink) -> abi::Status {
    abi::OK
}

unsafe extern "C" fn prepare(_: abi::Handle, _: abi::Changes) -> abi::Status {
    abi::OK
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

/// A Shard that finds this row in its database when it starts.
fn shard_with(table: &str, row: &[u8]) -> Result<(Shard, TableId)> {
    let db = TestDB::in_memory()?.db;
    let def = ModuleDef::try_from(IMAGE.describe()?)?;
    let id = with_auto_commit(&db, |tx| -> Result<TableId> {
        for table in def.tables() {
            crate::db::update::create_table_from_def(&db, tx, &def, table)?;
        }
        let id = db.table_id_from_name_mut(tx, table)?.context("no table")?;
        let (_, stored, flags) = db.insert(tx, id, row)?;
        let stored = stored.pointer();
        if flags.is_outbox_table {
            tx.record_outbox_insert(id, stored)?;
        }
        Ok(id)
    })?;
    Ok((Shard::with_image(db, false, IMAGE)?, id))
}

/// The tables that the Host has named once it deleted the only row of `table`.
fn named_after_delete(shard: &Shard, table: &str) -> Result<Named> {
    let deleted = async {
        while !shard.engine_rows(table).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    shard.runtime.block_on(async {
        timeout(Duration::from_secs(10), deleted)
            .await
            .context("the Host did not delete the row")?;
        let named = shard.actor.inspect(|instance| {
            let world = instance.world.as_ref().expect("the rules ran");
            unsafe { &*world.handle.cast::<Named>() }.clone()
        });
        Ok(named.await)
    })
}

#[test]
fn the_host_names_the_table_of_a_finished_saved_timer() -> Result<()> {
    let due = ScheduleAt::Time(Timestamp::now());
    let (shard, alarm) = shard_with("alarm", &bsatn::to_vec(&(1u64, due))?)?;
    assert_eq!(named_after_delete(&shard, "alarm")?, [alarm.0]);
    Ok(())
}

#[test]
fn the_host_names_the_table_of_an_answered_message() -> Result<()> {
    let row = bsatn::to_vec(&(1u64, Identity::ONE, "hello".to_string()))?;
    let (shard, letter) = shard_with("letter", &row)?;
    let _actor = shard.runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let config = IdcConfig {
            http_port: listener.local_addr()?.port(),
            token_signer: Arc::new(crate::auth::JwtKeys::generate()?.private),
        };
        let receiver = axum::Router::new().fallback(|| async { axum::http::StatusCode::OK });
        tokio::spawn(async move { axum::serve(listener, receiver).await });
        let (starter, _) = idc_actor::channel(&Identity::ZERO);
        let client = idc_actor::http_client();
        let host = shard.host.downgrade();
        let actor = starter.start(shard.db.clone(), Identity::ZERO, client, config, host)?;
        Ok::<_, anyhow::Error>(actor)
    })?;
    assert_eq!(named_after_delete(&shard, "letter")?, [letter.0]);
    Ok(())
}

/// Such a panic leaves the writer open, as an error of a user does. The rules stopped halfway all the same.
#[test]
fn the_rules_forget_after_a_panic_in_a_development_patch() -> Result<()> {
    static PANICS: AtomicBool = AtomicBool::new(false);
    static PANICKED: AtomicBool = AtomicBool::new(false);
    static FORGOTTEN: AtomicU32 = AtomicU32::new(0);
    unsafe extern "C" fn panicked(_: bool, _: Option<Lookup>) -> bool {
        PANICKED.swap(false, Ordering::SeqCst)
    }
    unsafe extern "C" fn forget() {
        FORGOTTEN.fetch_add(1, Ordering::SeqCst);
    }
    unsafe extern "C" fn call(_: abi::Handle, _: *const abi::Call, _: abi::Sink) -> abi::Status {
        PANICKED.fetch_or(PANICS.load(Ordering::SeqCst), Ordering::SeqCst);
        abi::OK
    }
    static PATCHED: abi::Rules = abi::Rules {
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
    let image = Image {
        dispatch: Some(panicked),
        forget: Some(forget),
        rules: &PATCHED,
        ..IMAGE
    };
    let shard = Shard::with_image(TestDB::in_memory()?.db, true, image)?;
    // Every start forgets once.
    shard.call("nothing", None)?;
    shard.call("nothing", None)?;
    assert_eq!(FORGOTTEN.load(Ordering::SeqCst), 1);
    PANICS.store(true, Ordering::SeqCst);
    let err = shard.call("nothing", None).unwrap_err().to_string();
    assert_eq!(err, "development patch panicked");
    PANICS.store(false, Ordering::SeqCst);
    shard.call("nothing", None)?;
    assert_eq!(FORGOTTEN.load(Ordering::SeqCst), 2);
    // From a panic at the commit of the writer before, which the Host closed.
    PANICKED.store(true, Ordering::SeqCst);
    shard.call("nothing", None)
}
