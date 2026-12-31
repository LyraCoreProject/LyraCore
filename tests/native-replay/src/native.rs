use super::*;
use crate::client::{ClientActorId, ClientName};
use crate::db::relational_db::tests_utils::{TestDB, with_auto_commit};
use crate::energy::NullEnergyMonitor;
use crate::host::{
    FunctionArgs, ModuleHost, Scheduler,
    instance_env::test::instance_env,
    module_host::{CallReducerParams, ModuleWithInstance},
    native::{Actor, Image, Instance, WorldReducer, callbacks, tx},
    scheduler::SchedulerStarter,
};
use crate::module_host_context::ModuleCreationContext;
use lyracore_rules_abi as abi;
use spacetimedb_datastore::{
    execution_context::Workload,
    locking_tx_datastore::state_view::StateView,
    traits::{IsolationLevel, TxData},
};
use spacetimedb_lib::{ConnectionId, Hash, Identity, Timestamp};
use spacetimedb_primitives::TableId;
use spacetimedb_sats::bsatn::ToBsatn;
use std::{
    cell::{Cell, RefCell},
    sync::Arc,
};
use tokio::runtime::Runtime;

type Trace = unsafe extern "C" fn(abi::Sink) -> abi::Status;
type Undo = unsafe extern "C" fn();

thread_local! {
    static COMMITTED: RefCell<Option<Arc<TxData>>> = const { RefCell::new(None) };
    static UNSAVED: Cell<bool> = const { Cell::new(false) };
}

pub fn capture(changes: Arc<TxData>) {
    COMMITTED.with_borrow_mut(|slot| assert!(slot.replace(changes).is_none()));
}

/// The live rows of a call that ends without a commit.
pub fn capture_unsaved(changes: Option<TxData>) {
    let changes = changes.expect("the rules ended the call");
    UNSAVED.set(changes.num_tables_affected() > 0);
    capture(Arc::new(changes));
}

pub struct Host {
    image: Image,
    trace: Trace,
    undo: Undo,
}

impl Host {
    pub fn load() -> Result<Self> {
        let path = Path::new("target/debug/liblyracore_module.so").canonicalize()?;
        // The script built this fixture. The loader keeps the image mapped through writer exit.
        unsafe {
            let image = Image::load(&path)?;
            let library = libloading::Library::new(&path)?;
            let trace = *library.get::<Trace>(b"replay_trace")?;
            let undo = *library.get::<Undo>(b"replay_undo")?;
            Ok(Self { image, trace, undo })
        }
    }

    pub fn def(&self) -> Result<ModuleDef> {
        Ok(ModuleDef::try_from(self.image.describe()?)?)
    }

    pub fn schema(&self) -> Result<Vec<u8>> {
        Ok(bsatn::to_vec(&self.image.describe()?)?)
    }
}

#[derive(Clone)]
struct Table {
    id: TableId,
    live: bool,
}

pub struct Native {
    host: ModuleHost,
    actor: Box<Actor>,
    trace: Trace,
    undo: Undo,
    /// A planted fault: the Host deletes rows of this table and does not tell the rules.
    pub untold: Option<&'static str>,
    /// Each lookup of the last call that the Host served: the table, and how many rows.
    pub host_reads: Vec<(u32, u64)>,
    /// Whether the last call changed only live rows and ended without a commit.
    pub unsaved: bool,
    tables: Arc<BTreeMap<String, Table>>,
    // The recording supplies timer calls. Do not race them with wall-clock delivery.
    _timers: SchedulerStarter,
    runtime: Runtime,
}

fn observe(tables: &BTreeMap<String, Table>, delta: &TxData, result: &mut Observed) -> Result<()> {
    database::observe(
        tables.iter().map(|(name, table)| (name, table.id)),
        delta,
        result,
    )
}

fn identity(words: [u64; 4]) -> Identity {
    let mut bytes = [0; 32];
    for (word, bytes) in words.iter().zip(bytes.chunks_exact_mut(8)) {
        bytes.copy_from_slice(&word.to_le_bytes());
    }
    Identity::from_byte_array(bytes)
}

impl Native {
    pub fn open(source: &Host, schema: &[u8]) -> Result<Self> {
        ensure!(source.schema()? == schema, "different V10 schemas");
        let db = TestDB::in_memory()?.db;
        let (env, runtime) = instance_env(db.clone())?;
        let _entered = runtime.enter();
        let (scheduler, timers) = Scheduler::open(db.clone());
        let context = ModuleCreationContext {
            replica_ctx: env.replica_ctx,
            scheduler,
            idc_sender: env.idc_sender,
            program_hash: Hash::ZERO,
            energy_monitor: Arc::new(NullEnergyMonitor),
        };
        let module = source
            .image
            .clone()
            .make_actor(context, Default::default())?;
        let ModuleWithInstance::Native(actor) = &module else {
            unreachable!()
        };
        let actor = actor.clone();
        let host = ModuleHost::new(module, || panic!("writer failed"), Identity::ZERO);
        let def = &host.info().module_def;
        let mut tables = BTreeMap::new();
        with_auto_commit(&db, |tx| -> Result<()> {
            let mut definitions = def.tables().collect::<Vec<_>>();
            definitions.sort_by_key(|t| &t.accessor_name);
            for t in definitions {
                crate::db::update::create_table_from_def(&db, tx, def, t)?;
                let id = tx.table_id_from_name(&t.name)?.context("missing table")?;
                let live = t.is_event || t.name.starts_with("volatile_");
                tables.insert(t.accessor_name.to_string(), Table { id, live });
            }
            Ok(())
        })?;
        drop(_entered);
        Ok(Self {
            host,
            actor,
            trace: source.trace,
            undo: source.undo,
            untold: None,
            host_reads: vec![],
            unsaved: false,
            tables: Arc::new(tables),
            _timers: timers,
            runtime,
        })
    }

    pub fn step(&mut self, input: &Input) -> Result<Observed> {
        let tables = self.tables.clone();
        let Input::Call(call) = input else {
            let (input, untold) = (input.clone(), self.untold);
            return self.runtime.block_on(
                self.actor
                    .inspect(move |instance| fixture(instance, &tables, &input, untold)),
            );
        };
        let def = &self.host.info().module_def;
        let (id, reducer) = def
            .reducer_by_name(&call.reducer)
            .context("unknown reducer")?;
        let args =
            FunctionArgs::Bsatn(call.args.clone().into()).into_tuple_for_def(def, reducer)?;
        let mut params = CallReducerParams::from_system(
            Timestamp::from_micros_since_unix_epoch(call.clock_micros.try_into()?),
            identity(call.sender),
            id,
            args,
        );
        params.caller_connection_id =
            ConnectionId::from_le_byte_array(call.connection.to_le_bytes());
        let trace = self.trace;
        let undo = call.undo.then_some(self.undo);
        let (result, reads, unsaved) = self.runtime.block_on(self.actor.run(move |writer| {
            if let Some(undo) = undo {
                unsafe { undo() };
            }
            let (mut result, mut reads) = (Observed::default(), vec![]);
            let outcome = writer.call_reducer(params).outcome.into_result();
            let committed = COMMITTED.take();
            ensure!(
                outcome.is_ok() == committed.is_some(),
                "inconsistent commit status"
            );
            if let Err(err) = outcome {
                result.error = Some(err.to_string());
            }
            if let Some(delta) = committed {
                observe(&tables, &delta, &mut result)?;
            }
            let mut bytes = None;
            ensure!(
                unsafe { trace(callbacks::output(&mut bytes)) } == abi::OK,
                "trace failed"
            );
            for (op, name, value) in bsatn::from_slice::<Vec<(String, String, Vec<u8>)>>(
                &bytes.context("missing trace")?,
            )? {
                match op.as_str() {
                    "id" => result.ids.push((name, bsatn::from_slice(&value)?)),
                    "host" => reads.push((bsatn::from_slice(&value)?, 0)),
                    "host_row" => reads.last_mut().context("a row without a lookup")?.1 += 1,
                    _ => result.effects.push((op, name, value)),
                }
            }
            anyhow::Ok((result, reads, UNSAVED.take()))
        }))??;
        self.host_reads = reads;
        self.unsaved = unsaved;
        Ok(result)
    }

    /// Calls a reducer as the world sockets do, with arguments that it must refuse.
    pub fn refuse(
        &mut self,
        reducer: WorldReducer,
        sender: [u64; 4],
        connection: u128,
        args: Vec<u8>,
    ) -> Result<()> {
        let caller = ClientActorId {
            identity: identity(sender),
            connection_id: ConnectionId::from_le_byte_array(connection.to_le_bytes()),
            name: ClientName(0),
        };
        let call = self.host.call_world(caller, reducer, args.into());
        let outcome = self.runtime.block_on(call)?.outcome.into_result();
        let committed = (self.runtime).block_on(self.actor.run(|_| COMMITTED.take()))?;
        ensure!(committed.is_none(), "committed");
        let error = outcome.err().context("succeeded")?.to_string();
        ensure!(
            error == "The instance encountered a fatal error.",
            "ran: {error}"
        );
        Ok(())
    }

    pub fn table_name(&self, id: u32) -> String {
        let table = self.tables.iter().find(|(_, table)| table.id.0 == id);
        table.map_or_else(|| id.to_string(), |(name, _)| name.clone())
    }

    pub fn snapshot(&mut self) -> Result<Tables> {
        let tables = self.tables.clone();
        self.runtime.block_on(
            self.actor
                .inspect(move |instance| snapshot(instance, &tables)),
        )
    }
}

fn fixture(
    instance: &mut Instance,
    tables: &BTreeMap<String, Table>,
    input: &Input,
    untold: Option<&str>,
) -> Result<Observed> {
    let db = instance.env.replica_ctx.relational_db().clone();
    let mut tx = db.begin_mut_tx(IsolationLevel::Serializable, Workload::Internal);
    if !matches!(input, Input::Finish { .. }) {
        db.writers.count();
    }
    let world = instance.world.as_ref().context("missing world")?;
    let edit = |table: &Table, kind, row: &[u8]| -> Result<()> {
        let mut count = 0;
        let edit = abi::Edit {
            kind,
            scan: tx::all(table.id),
            row: row.into(),
        };
        let status = unsafe {
            (world.rules.edit)(world.handle, edit, callbacks::output(&mut None), &mut count)
        };
        ensure!(status == abi::OK, "live fixture edit failed ({status})");
        Ok(())
    };
    match input {
        Input::Insert { table, row } => {
            let table = &tables[table];
            if table.live {
                edit(table, abi::INSERT, row)?;
            } else {
                let (generated, _, _) = db.insert(&mut tx, table.id, row)?;
                ensure!(generated.is_empty(), "fixture needs explicit ids");
            }
        }
        Input::Finish { table, row } if tables[table].live => {
            instance.remove_schedule(tables[table].id, row)?;
        }
        Input::Finish { table: name, row } => {
            let id = tables[name].id;
            let mut finished = None;
            for stored in db.iter_mut(&tx, id)? {
                if stored.to_bsatn_vec()? == *row {
                    finished = Some(stored.pointer());
                }
            }
            ensure!(db.delete(&mut tx, id, finished) == 1, "missing row");
            if untold != Some(name.as_str()) {
                instance.wrote(id, "replay");
            }
        }
        Input::Restart { tables: names } => {
            for name in names {
                let table = &tables[name];
                ensure!(table.live, "attempt to clear saved rows on restart");
                edit(table, abi::CLEAR, &[])?;
            }
        }
        Input::Call(_) => unreachable!(),
    }
    let prepared = instance.prepare()?;
    let (saved, _, read) = db.commit_tx_downgrade(tx, Workload::Update);
    let delta = instance.finish(prepared, saved);
    COMMITTED.take();
    let _ = db.release_tx(read);
    ensure!(!instance.fenced, "fixture commit failed");
    let mut result = Observed::default();
    observe(tables, &delta, &mut result)?;
    Ok(result)
}

fn live_rows(world: &tx::World, table: TableId) -> Result<Rows> {
    unsafe extern "C" fn take(
        ctx: abi::Handle,
        row: abi::Bytes,
        _: abi::Slice<u16>,
    ) -> abi::Status {
        callbacks::catch(|| {
            unsafe { (&mut *ctx.cast::<Rows>()).push(row.get().to_vec()) };
            abi::OK
        })
    }
    let mut rows = Rows::new();
    let mut count = 0;
    ensure!(unsafe { (world.rules.count)(world.handle, table.0, &mut count) } == abi::OK);
    if count > 0 {
        let sink = abi::Rows {
            ctx: std::ptr::from_mut(&mut rows).cast(),
            row: take,
        };
        ensure!(unsafe { (world.rules.scan)(world.handle, tx::all(table), sink) } == abi::OK);
        ensure!(rows.len() as u64 == count, "live row count mismatch");
    }
    Ok(rows)
}

fn snapshot(instance: &Instance, names: &BTreeMap<String, Table>) -> Result<Tables> {
    let db = instance.env.replica_ctx.relational_db();
    let world = instance.world.as_ref().context("missing world")?;
    let tx = db.begin_mut_tx(IsolationLevel::Serializable, Workload::Internal);
    let mut tables = Tables::new();
    let read = |id| {
        tx.iter(id)?
            .map(|row| Ok(row.to_bsatn_vec()?))
            .collect::<Result<Rows>>()
    };
    for (name, table) in names {
        let count = tx
            .table_row_count(table.id)
            .context("missing engine table")?;
        let rows = if table.live {
            ensure!(count == 0, "engine retained live rows of {name}");
            live_rows(world, table.id)?
        } else if count > 0 {
            read(table.id)?
        } else {
            continue;
        };
        if !rows.is_empty() {
            tables.insert(name.clone(), rows);
        }
    }
    database::check_indexes(&tx, &mut tables)?;
    let _ = db.rollback_mut_tx(tx);
    Ok(tables)
}
