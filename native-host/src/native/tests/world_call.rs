//! The world sockets call the rules in a way of their own. It must do what the call of any client does.

use super::super::Writer;
use super::super::world_call::world_reducers;
use super::super::{
    WorldReducer::{self, Motion},
    WorldReducers,
};
use super::*;
use crate::client::{ClientConnection, ClientName, Protocol, messages::ToProtocol};
use anyhow::Context;
use enum_map::Enum;
use spacetimedb_client_api_messages::websocket::v1;
use spacetimedb_lib::ser::serde::SerializeWrapper;
use spacetimedb_lib::{
    ProductType, RawModuleDef, Timestamp,
    db::raw_def::{
        v9::Lifecycle,
        v10::{RawModuleDefV10Builder, RawModuleDefV10Section},
    },
};
use spacetimedb_schema::def::ModuleDef;
use tokio::sync::watch;

fn connect(host: &ModuleHost) -> ClientConnection {
    let id = ClientActorId {
        identity: Identity::from_byte_array([9; 32]),
        connection_id: ConnectionId::from_u128(3),
        name: ClientName(0),
    };
    let module = watch::channel(host.clone()).1;
    ClientConnection::dummy(id, ClientConfig::for_test(), 0, module)
}

/// Calls a reducer as the world sockets do, or as any client does. The rules write the value and refuse 0.
async fn call(
    client: &ClientConnection,
    reducer: WorldReducer,
    value: u32,
    short: bool,
) -> Result<()> {
    let result = if short {
        client.call_world(reducer, &(value,)).await?
    } else {
        let args = FunctionArgs::Bsatn(value.to_le_bytes().to_vec().into());
        let quiet = v1::CallReducerFlags::NoSuccessNotify;
        client
            .call_reducer(reducer.name(), args, 0, Instant::now(), quiet)
            .await?
    };
    result.outcome.into_result()
}

/// What the rules knew of a call: reducer, sender, connection and claims, and then the time.
async fn known(
    client: &ClientConnection,
    reducer: WorldReducer,
    short: bool,
) -> Result<(String, i64)> {
    let refused = call(client, reducer, 0, short).await.unwrap_err();
    let refused = refused.to_string();
    let (known, time) = refused.rsplit_once(' ').context("no time")?;
    Ok((known.into(), time.parse()?))
}

#[test]
#[ignore = "requires native-module cdylib"]
fn each_world_call_reaches_its_reducer_with_its_caller() -> Result<()> {
    let shard = Shard::new()?;
    let _entered = shard.runtime.enter();
    let client = connect(&shard.host);
    let ClientActorId {
        identity,
        connection_id,
        ..
    } = client.id;
    let caller = ConnectionAuthCtx {
        identity,
        jwt_payload: Some("claims".into()),
    };
    let connected = shard.host.call_identity_connected(caller, connection_id);
    shard.runtime.block_on(connected)?;
    let (sender, id) = (identity.to_byte_array(), connection_id.as_le_byte_array());
    for (i, value) in (0..WorldReducer::LENGTH).zip(1..) {
        let reducer = WorldReducer::from_usize(i);
        let now = || Timestamp::now().to_micros_since_unix_epoch();
        let before = now();
        let (found, time) = shard.runtime.block_on(known(&client, reducer, true))?;
        assert!((before..=now()).contains(&time));
        let name = reducer.name();
        assert_eq!(found, format!("{name} {sender:?} {id:?} claims"));
        shard
            .runtime
            .block_on(call(&client, reducer, value, true))?;
        assert_eq!(shard.engine_rows("saved"), [bsatn::to_vec(&(7u64, value))?]);
    }
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn a_world_call_with_wrong_arguments_fails_alone() -> Result<()> {
    let shard = Shard::new()?;
    let _entered = shard.runtime.enter();
    let id = connect(&shard.host).id;
    let put = |args: &[u8]| {
        let call = (shard.host).call_world(id, Motion, args.to_vec().into());
        shard.runtime.block_on(call)?.outcome.into_result()
    };
    put(&1u32.to_le_bytes())?;
    let rows = || (shard.engine_rows("saved"), shard.live_row("volatile_live"));
    let before = rows();
    // Too short, and one byte left.
    assert!(put(&[2, 0]).is_err());
    assert!(put(&[2, 0, 0, 0, 0]).is_err());
    assert_eq!(rows(), before);
    put(&3u32.to_le_bytes())?;
    assert_eq!(shard.engine_rows("saved"), [bsatn::to_vec(&(7u64, 3u32))?]);
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn rules_without_the_reducers_of_the_sockets_refuse_them() -> Result<()> {
    let shard = Shard::with_home()?;
    let _entered = shard.runtime.enter();
    let refused = shard
        .runtime
        .block_on(call(&connect(&shard.host), Motion, 5, true));
    assert_eq!(
        format!("{:#}", refused.unwrap_err()),
        "native_world_motion: no such reducer"
    );
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn a_closed_module_runs_no_world_call() -> Result<()> {
    let shard = Shard::new()?;
    let _entered = shard.runtime.enter();
    let client = connect(&shard.host);
    shard.runtime.block_on(shard.host.exit());
    let refused = shard.runtime.block_on(call(&client, Motion, 5, true));
    assert_eq!(
        format!("{:#}", refused.unwrap_err()),
        "native_world_motion: no such module"
    );
    assert!(shard.engine_rows("saved").is_empty());
    Ok(())
}

/// The same rules, but the definition numbers two reducers the other way round.
fn renumbered(shard: &Shard) -> Result<Writer> {
    let image = image("native_module")?;
    let RawModuleDef::V10(mut def) = image.describe()? else {
        panic!("another version")
    };
    for section in &mut def.sections {
        if let RawModuleDefV10Section::Reducers(reducers) = section {
            let [open, motion] = [WorldReducer::Open, Motion].map(|wanted| {
                let mut names = reducers.iter().map(|reducer| &*reducer.source_name);
                names.position(|name| name == wanted.name()).unwrap()
            });
            reducers.swap(open, motion);
        }
    }
    let module = &shard.actor.module;
    let context = ModuleCreationContext {
        replica_ctx: module.replica_ctx().clone(),
        scheduler: module.scheduler().clone(),
        idc_sender: module.idc_sender(),
        program_hash: Hash::from_byte_array([1; 32]),
        energy_monitor: module.energy_monitor(),
    };
    Ok(Actor::prepare(context, RawModuleDef::V10(def), Some(image))?.1)
}

#[test]
#[ignore = "requires native-module cdylib"]
fn a_waiting_world_call_finds_its_reducer_after_a_reload() -> Result<()> {
    for short in [true, false] {
        let shard = Shard::new()?;
        let _entered = shard.runtime.enter();
        let client = connect(&shard.host);
        let next = renumbered(&shard)?;
        let (ran, _) = shard.runtime.block_on(async {
            let (busy, decision) = std::sync::mpsc::channel();
            shard.actor.run_last(decision, |_| ()).await?;
            let mut reload = std::pin::pin!(shard.actor.run(move |writer| *writer = next));
            let mut waiting = std::pin::pin!(known(&client, Motion, short));
            assert!(futures::poll!(reload.as_mut()).is_pending());
            assert!(futures::poll!(waiting.as_mut()).is_pending());
            drop(busy);
            reload.await?;
            waiting.await
        })?;
        // The code kept its order, so its name tells which number ran.
        assert!(
            ran.starts_with("native_world_open "),
            "short {short}: {ran}"
        );
    }
    Ok(())
}

#[test]
fn a_world_call_never_runs_a_lifecycle_reducer() -> Result<()> {
    let mut def = RawModuleDefV10Builder::new();
    def.add_reducer("native_world_open", ProductType::unit());
    def.add_lifecycle_reducer(
        Lifecycle::OnConnect,
        "native_world_adopt",
        ProductType::unit(),
    );
    let def = ModuleDef::try_from(def.finish())?;
    let found: WorldReducers = world_reducers(&def);
    let open = def.reducer_by_name("native_world_open").unwrap().0;
    for (reducer, id) in found {
        let expected = matches!(reducer, WorldReducer::Open).then_some(open);
        assert_eq!(id, expected, "{reducer:?}");
    }
    Ok(())
}

/// What a client that reads JSON gets for a call that changes a row, and for one that the rules refuse.
fn heard(short: bool) -> Result<serde_json::Value> {
    let shard = Shard::new()?;
    let _entered = shard.runtime.enter();
    let client = connect(&shard.host);
    let config = ClientConfig {
        protocol: Protocol::Text,
        ..ClientConfig::for_test()
    };
    let id = ClientActorId::for_test(Identity::ONE);
    let (reader, mut rx) = ClientConnectionSender::dummy_with_channel(id, config, shard.db.clone());
    let query = v1::SubscribeSingle {
        query: "select * from volatile_live".into(),
        request_id: 1,
        query_id: v1::QueryId::new(1),
    };
    let next = async |rx: &mut ClientConnectionReceiver| {
        let Some(OutboundMessage::V1(message)) = timeout(Duration::from_secs(5), rx.recv()).await?
        else {
            panic!("the client is gone")
        };
        let v1::FormatSwitch::Json(message) = message.to_protocol(Protocol::Text) else {
            panic!("expected JSON")
        };
        anyhow::Ok(serde_json::to_value(SerializeWrapper::new(message))?)
    };
    shard.runtime.block_on(async {
        let auth = AuthCtx::for_current(Identity::ZERO);
        shard
            .host
            .call_view_add_single_subscription(Arc::new(reader), auth, query, Instant::now())
            .await?;
        next(&mut rx).await?;
        let refused = known(&client, Motion, short).await?.0;
        call(&client, Motion, 5, short).await?;
        let mut update = next(&mut rx).await?;
        let nothing = timeout(Duration::from_millis(100), rx.recv()).await;
        assert!(nothing.is_err(), "{nothing:?}");
        // Two Shards can number their tables differently.
        let table = &mut update["TransactionUpdateLight"]["update"]["tables"][0];
        assert!(table.as_object_mut().unwrap().remove("table_id").is_some());
        Ok(serde_json::json!([refused, update]))
    })
}

#[test]
#[ignore = "requires native-module cdylib"]
fn a_client_that_reads_json_hears_the_same_of_a_world_call() -> Result<()> {
    let [short, long] = [heard(true)?, heard(false)?];
    assert_eq!(short, long);
    // The rows, but not the reducer and its arguments: those only its own client hears.
    let tables = &short[1]["TransactionUpdateLight"]["update"]["tables"];
    assert_eq!(tables[0]["table_name"], "volatile_live", "{short}");
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn a_world_call_needs_little_memory_in_its_connection() -> Result<()> {
    let shard = Shard::new()?;
    let _entered = shard.runtime.enter();
    let client = connect(&shard.host);
    let body = vec![0u8; 64];
    let args = (0u32, &body);
    let call = client.call_world(Motion, &args);
    // Each packet of each player writes all of it.
    assert!(size_of_val(&call) <= 1024, "{} bytes", size_of_val(&call));
    Ok(())
}
