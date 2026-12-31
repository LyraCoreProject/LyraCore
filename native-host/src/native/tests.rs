use super::{Actor, Image, Writer, callbacks, tx};
use crate::client::{
    ClientActorId, ClientConfig, ClientConnectionReceiver, ClientConnectionSender, OutboundMessage,
    WsVersion,
};
use crate::db::relational_db::{
    RelationalDB,
    tests_utils::{TestDB, with_auto_commit, with_read_only},
};
use crate::energy::NullEnergyMonitor;
use crate::host::{
    FunctionArgs, ModuleHost, Scheduler, instance_env::test::instance_env,
    module_host::ModuleWithInstance,
};
use crate::module_host_context::ModuleCreationContext;
use anyhow::{Result, ensure};
use lyracore_rules_abi as abi;
use spacetimedb_auth::identity::ConnectionAuthCtx;
use spacetimedb_client_api_messages::websocket::v2;
use spacetimedb_lib::db::raw_def::v10::{RawModuleDefV10Section, RawReducerDefV10};
use spacetimedb_lib::{ConnectionId, Hash, Identity, RawModuleDef, bsatn, identity::AuthCtx};
use spacetimedb_sats::bsatn::ToBsatn;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use tokio::time::timeout;

fn image(name: &str) -> Result<Image> {
    let root = PathBuf::from(
        std::env::var_os("LYRACORE_TEST_MODULES").expect("build the native-module fixture first"),
    );
    let name = std::path::Path::new(name);
    let path =
        root.join(name.with_file_name(libloading::library_filename(name.file_name().unwrap())));
    // The test runner supplies only the libraries built from the fixture.
    unsafe { Image::load(&path) }
}

struct Shard {
    host: ModuleHost,
    actor: Box<Actor>,
    db: Arc<RelationalDB>,
    runtime: Runtime,
}

impl Shard {
    fn open(db: Arc<RelationalDB>, fresh: bool) -> Result<Self> {
        let shard = Self::with_image(db, fresh, image("native_module")?)?;
        assert_eq!(shard.host.info().module_def.tables().count(), 6);
        Ok(shard)
    }

    fn with_image(db: Arc<RelationalDB>, fresh: bool, image: Image) -> Result<Self> {
        let (env, runtime) = instance_env(db.clone())?;
        let _entered = runtime.enter();
        let (scheduler, starter) = Scheduler::open(db.clone());
        let context = ModuleCreationContext {
            replica_ctx: env.replica_ctx,
            scheduler,
            idc_sender: env.idc_sender,
            program_hash: Hash::ZERO,
            energy_monitor: Arc::new(NullEnergyMonitor),
        };
        let module = image.make_actor(context, Default::default())?;
        let ModuleWithInstance::Native(actor) = &module else {
            unreachable!()
        };
        let actor = actor.clone();
        let host = ModuleHost::new(module, || panic!("writer failed"), Identity::ZERO);
        if fresh {
            let def = &host.info().module_def;
            with_auto_commit(&db, |tx| -> Result<()> {
                for table in def.tables() {
                    crate::db::update::create_table_from_def(&db, tx, def, table)?;
                }
                Ok(())
            })?;
        }
        runtime.block_on(starter.start(&host))?;
        drop(_entered);
        Ok(Self {
            host,
            actor,
            db,
            runtime,
        })
    }

    fn new() -> Result<Self> {
        Self::open(TestDB::in_memory()?.db, true)
    }

    /// With rules that keep the facts of `volatile_fact` in a `Home`.
    fn with_home() -> Result<Self> {
        Self::with_image(TestDB::in_memory()?.db, true, image("examples/home")?)
    }

    /// The writer of a reload to the same rules, whose definition has other reducers.
    fn with_other_reducers(
        &self,
        change: impl FnOnce(&mut Vec<RawReducerDefV10>),
    ) -> Result<Writer> {
        let image = image("native_module")?;
        let RawModuleDef::V10(mut def) = image.describe()? else {
            panic!("another version")
        };
        let mut sections = def.sections.iter_mut();
        change(
            sections
                .find_map(|section| match section {
                    RawModuleDefV10Section::Reducers(reducers) => Some(reducers),
                    _ => None,
                })
                .unwrap(),
        );
        let module = &self.actor.module;
        let context = ModuleCreationContext {
            replica_ctx: module.replica_ctx().clone(),
            scheduler: module.scheduler().clone(),
            idc_sender: module.idc_sender(),
            program_hash: Hash::from_byte_array([1; 32]),
            energy_monitor: module.energy_monitor(),
        };
        Ok(Actor::prepare(context, RawModuleDef::V10(def), Some(image))?.1)
    }

    fn call(&self, name: &str, value: Option<u32>) -> Result<()> {
        let args = value.map_or(FunctionArgs::Nullary, |n| {
            FunctionArgs::Bsatn(n.to_le_bytes().to_vec().into())
        });
        self.runtime
            .block_on(self.host.call_reducer(
                Identity::from_byte_array([9; 32]),
                None,
                None,
                None,
                None,
                name,
                args,
            ))?
            .outcome
            .into_result()
    }

    fn engine_rows(&self, table: &str) -> Vec<Vec<u8>> {
        with_read_only(&self.db, |tx| {
            let id = self.db.table_id_from_name(tx, table).unwrap().unwrap();
            self.db
                .iter(tx, id)
                .unwrap()
                .map(|r| r.to_bsatn_vec().unwrap())
                .collect()
        })
    }

    fn live_row(&self, table: &str) -> Option<Vec<u8>> {
        let id = with_read_only(&self.db, |tx| {
            self.db.table_id_from_name(tx, table).unwrap().unwrap()
        });
        self.runtime.block_on(self.actor.inspect(move |instance| {
            unsafe extern "C" fn take(
                ctx: abi::Handle,
                bytes: abi::Bytes,
                _: abi::Slice<u16>,
            ) -> abi::Status {
                let sink = unsafe { &*ctx.cast::<abi::Sink>() };
                unsafe { (sink.write)(sink.ctx, bytes) }
            }
            let world = instance.world.as_ref().unwrap();
            let mut row = None;
            let mut sink = callbacks::output(&mut row);
            let rows = abi::Rows {
                ctx: std::ptr::from_mut(&mut sink).cast(),
                row: take,
            };
            assert_eq!(
                unsafe { (world.rules.scan)(world.handle, tx::all(id), rows) },
                abi::OK
            );
            row
        }))
    }

    fn assert_state(&self, value: u32) {
        let expected = bsatn::to_vec(&(7u64, value)).unwrap();
        assert_eq!(self.engine_rows("saved"), [expected.clone()]);
        assert_eq!(self.live_row("volatile_live"), Some(expected));
        for table in ["volatile_live", "volatile_alarm", "volatile_notice"] {
            assert!(self.engine_rows(table).is_empty());
        }
        assert_eq!(self.live_row("volatile_notice"), None);
    }

    fn client(&self) -> (Arc<ClientConnectionSender>, ClientConnectionReceiver) {
        let config = ClientConfig {
            version: WsVersion::V2,
            ..ClientConfig::for_test()
        };
        let _entered = self.runtime.enter();
        let (sender, rx) = ClientConnectionSender::dummy_with_channel(
            ClientActorId::for_test(Identity::ZERO),
            config,
            self.db.clone(),
        );
        (Arc::new(sender), rx)
    }

    fn subscribe(&self) -> Result<ClientConnectionReceiver> {
        let (sender, mut rx) = self.client();
        let request = v2::Subscribe {
            request_id: 1,
            query_set_id: v2::QuerySetId::new(1),
            query_strings: ["select * from volatile_notice".into()].into(),
        };
        self.runtime.block_on(async {
            self.host
                .call_view_add_v2_subscription(
                    sender,
                    AuthCtx::for_current(Identity::ZERO),
                    request,
                    Instant::now(),
                )
                .await?;
            let msg = timeout(Duration::from_secs(5), rx.recv()).await?;
            ensure!(
                matches!(
                    msg,
                    Some(OutboundMessage::V2(v2::ServerMessage::SubscribeApplied(_)))
                ),
                "{msg:?}"
            );
            Ok(rx)
        })
    }

    fn no_event(&self, rx: &mut ClientConnectionReceiver) {
        self.runtime.block_on(async {
            assert!(
                timeout(Duration::from_millis(100), rx.recv())
                    .await
                    .is_err()
            );
        });
    }

    fn event(&self, rx: &mut ClientConnectionReceiver, value: u32) -> Result<()> {
        self.runtime.block_on(async {
            let msg = timeout(Duration::from_secs(5), rx.recv()).await?;
            let Some(OutboundMessage::V2(v2::ServerMessage::TransactionUpdate(update))) = msg
            else {
                panic!("{msg:?}")
            };
            assert_eq!(update.query_sets.len(), 1);
            let tables = &update.query_sets[0].tables;
            assert_eq!(tables.len(), 1);
            assert_eq!(&tables[0].table_name[..], "volatile_notice");
            let [v2::TableUpdateRows::EventTable(rows)] = &tables[0].rows[..] else {
                panic!("expected event rows")
            };
            assert_eq!(rows.events.get(0).unwrap().as_ref(), value.to_le_bytes());
            assert!(rows.events.get(1).is_none());
            Ok(())
        })
    }
}

#[test]
#[ignore = "requires native-module cdylib"]
fn both_stores_commit_and_an_event_arrives_once() -> Result<()> {
    let shard = Shard::new()?;
    shard.call("exercise", None)?;
    let mut rx = shard.subscribe()?;
    for value in [12, 24] {
        shard.call("put", Some(value))?;
        shard.call("verify", Some(value))?;
        shard.assert_state(value);
        shard.event(&mut rx, value)?;
    }
    shard.call("notice", None)?;
    shard.event(&mut rx, 63)?;
    shard.no_event(&mut rx);
    shard.assert_state(24);
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn failures_undo_both_stores_and_discard_output() -> Result<()> {
    let shard = Shard::new()?;
    shard.call("put", Some(11))?;
    let mut rx = shard.subscribe()?;
    for (name, error) in [
        ("fail", "refused"),
        ("conflict", "duplicate key"),
        ("bad_delta", "live prepare failed (3)"),
        ("panic", "The instance encountered a fatal error."),
    ] {
        assert_eq!(shard.call(name, None).unwrap_err().to_string(), error);
        shard.assert_state(11);
        assert_eq!(shard.live_row("volatile_alarm"), None);
    }
    assert!(shard.call("put", Some(42)).is_err());
    shard.no_event(&mut rx);
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn rows_that_nobody_reads_stay_in_the_rules() -> Result<()> {
    // The event of this call has wrong bytes, and the rules panic if the Host takes it.
    Shard::new()?.call("bad_delta", None)
}

#[test]
#[ignore = "requires native-module cdylib"]
fn failed_finish_fences_the_writer_without_retrying_the_commit() -> Result<()> {
    let shard = Shard::new()?;
    let mut rx = shard.subscribe()?;
    shard.call("bad_finish", None)?;
    assert!(shard.call("put", Some(42)).is_err());
    assert_eq!(shard.engine_rows("saved"), [bsatn::to_vec(&(7u64, 89u32))?]);
    shard.no_event(&mut rx);
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn scheduler_invokes_and_removes_a_live_one_shot() -> Result<()> {
    let shard = Shard::new()?;
    shard.call("put", Some(40))?;
    let mut rx = shard.subscribe()?;
    shard.call("arm", None)?;
    shard.event(&mut rx, 41)?;
    shard.assert_state(41);
    assert_eq!(shard.live_row("volatile_alarm"), None);
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn a_connection_with_a_token_shows_it_to_the_rules() -> Result<()> {
    let shard = Shard::new()?;
    let identity = Identity::from_byte_array([9; 32]);
    let [world, operator] = [1, 2].map(ConnectionId::from_u128);
    let connect = |id, token: Option<&str>| {
        let caller = ConnectionAuthCtx {
            identity,
            jwt_payload: token.map(Into::into),
        };
        shard
            .runtime
            .block_on(shard.host.call_identity_connected(caller, id))
    };
    // The reducer fails with the token as its message.
    let shown = |id| {
        let args = FunctionArgs::Nullary;
        let call = shard
            .host
            .call_reducer(identity, Some(id), None, None, None, "token", args);
        let outcome = shard.runtime.block_on(call).unwrap().outcome;
        outcome.into_result().unwrap_err().to_string()
    };
    connect(world, None)?;
    assert_eq!(shown(world), "");
    connect(operator, Some("claims"))?;
    assert_eq!(shown(operator), "claims");
    assert_eq!(shown(world), "");
    shard
        .runtime
        .block_on(shard.host.call_identity_disconnected(identity, operator))?;
    assert_eq!(shown(operator), "");
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn only_saved_rows_reopen() -> Result<()> {
    let db = TestDB::durable()?;
    {
        let shard = Shard::open(db.db.clone(), true)?;
        shard.call("put", Some(53))?;
        shard.assert_state(53);
    }
    let db = db.reopen()?;
    let shard = Shard::open(db.db.clone(), false)?;
    shard.call("empty", None)?;
    assert_eq!(shard.engine_rows("saved"), [bsatn::to_vec(&(7u64, 53u32))?]);
    for table in ["volatile_live", "volatile_alarm", "volatile_notice"] {
        assert!(shard.engine_rows(table).is_empty());
        assert_eq!(shard.live_row(table), None);
    }
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn equal_keys_belong_to_different_shards() -> Result<()> {
    let a = Shard::new()?;
    let b = Shard::new()?;
    a.call("put", Some(1))?;
    b.call("put", Some(2))?;
    a.assert_state(1);
    b.assert_state(2);
    Ok(())
}

#[test]
#[ignore = "requires wrong_version cdylib"]
fn rejects_wrong_version_before_reading_the_table() {
    let err = image("examples/wrong_version").err().unwrap();
    assert!(
        err.to_string()
            .contains("incompatible native rules ABI 4, this Host needs 3"),
        "{err}"
    );
}

#[test]
#[ignore = "requires handles cdylib"]
fn generated_table_handles_use_both_stores() -> Result<()> {
    let shard = Shard::with_image(TestDB::in_memory()?.db, true, image("examples/handles")?)?;
    shard.call("exercise", None)?;
    // `refuse` checks first that the rules still remember, so the second call shows that an error keeps it.
    for _ in 0..2 {
        let err = shard.call("refuse", None).unwrap_err();
        assert!(err.to_string().contains("both go back"), "{err:#}");
    }
    let row = bsatn::to_vec(&(1u64, 11u32, -2i16, true))?;
    assert_eq!(shard.engine_rows("saved"), [row.clone()]);
    assert!(shard.engine_rows("volatile_live").is_empty());
    assert_eq!(shard.live_row("volatile_live"), Some(row));
    with_auto_commit(&shard.db, |tx| -> Result<()> {
        shard.db.writers.count();
        let id = shard.db.table_id_from_name_mut(tx, "saved")?.unwrap();
        shard
            .db
            .insert(tx, id, &bsatn::to_vec(&(8u64, 23u32, 1i16, false))?)?;
        Ok(())
    })?;
    // `verify` checks that this write from outside made the rules forget.
    shard.call("verify", None)?;
    Ok(())
}

mod home;
mod names;
mod query;
mod reload;
mod subscription;
mod unsaved;
mod world_call;
