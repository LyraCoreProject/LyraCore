use super::{Image, callbacks, tx::World};
use crate::energy::FunctionBudget;
use crate::host::instance_env::{InstanceEnv, TxSlot};
use crate::host::module_common::{ModuleCommon, build_common_module_from_raw};
use crate::host::module_host::{
    CallReducerParams, EventStatus, ModuleEvent, ModuleFunctionCall, ModuleInfo,
    ModuleWithInstance, ReducerCallError,
};
use crate::host::wasm_common::module_host_actor::*;
use crate::host::{NoSuchModule, ReducerId};
use crate::module_host_context::ModuleCreationContext;
use crate::replica_context::ReplicaContext;
use crate::subscription::module_subscription_actor::commit_and_broadcast_event;
use crate::subscription::module_subscription_manager::TransactionOffset;
use crate::util::jobs::{AllocatedJobCore, SingleThreadedExecutor};
use crate::worker_metrics::WORKER_METRICS;
use anyhow::{Result, anyhow, ensure};
use bytes::Bytes;
use lyracore_rules_abi as abi;
use spacetimedb_datastore::execution_context::Workload;
use spacetimedb_datastore::locking_tx_datastore::state_view::StateView;
use spacetimedb_datastore::system_tables::ST_CONNECTION_CREDENTIALS_ID;
use spacetimedb_datastore::traits::IsolationLevel;
use spacetimedb_lib::{ConnectionId, Hash, RawModuleDef};
use spacetimedb_primitives::TableId;
use spacetimedb_schema::def::{ModuleDef, ReducerDef};
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering::Relaxed},
};
use std::time::{Duration, Instant};

pub type Writer = WasmModuleInstance<Instance>;

#[cfg_attr(test, derive(Clone))]
pub struct Actor {
    pub(in crate::host) module: ModuleCommon,
    executor: SingleThreadedExecutor<Writer>,
    pub(super) watch: Arc<super::watchdog::Probe>,
    pub(in crate::host) reload: Arc<tokio::sync::Mutex<super::reload::Session>>,
    pub(in crate::host) fence: tokio::sync::watch::Sender<bool>,
}

impl Image {
    pub fn make_actor(
        self,
        context: ModuleCreationContext,
        core: AllocatedJobCore,
    ) -> Result<ModuleWithInstance> {
        Actor::build(context, core, self.describe()?, Some(self))
    }
}

impl Actor {
    pub(super) fn build(
        context: ModuleCreationContext,
        core: AllocatedJobCore,
        raw: RawModuleDef,
        image: Option<Image>,
    ) -> Result<ModuleWithInstance> {
        let (module, mut writer) = Self::prepare(context, raw, image)?;
        let info = module.info();
        let current = writer.native_instance().current.clone();
        let fence = tokio::sync::watch::Sender::new(writer.fenced());
        let executor = core.spawn_executor(writer, format!("rules-{}", info.database_identity));
        Ok(ModuleWithInstance::Native(Box::new(Actor {
            watch: super::watchdog::Probe::register(
                info.database_identity.to_string(),
                info,
                current,
                executor.clone(),
            ),
            reload: Default::default(),
            module,
            executor,
            fence,
        })))
    }

    pub(super) fn prepare(
        context: ModuleCreationContext,
        raw: RawModuleDef,
        image: Option<Image>,
    ) -> Result<(ModuleCommon, Writer)> {
        let module = build_common_module_from_raw(context, raw)?;
        let info = module.info();
        let def = &info.module_def;
        super::idc::validate_outboxes(def)?;
        ensure!(
            def.all_views_with_prefix().is_empty()
                && def.all_procedures_with_prefix().is_empty()
                && def.http_handlers().next().is_none(),
            "unsupported native function"
        );
        let current = Arc::new(AtomicU32::new(u32::MAX));
        let instance = Instance {
            env: InstanceEnv::new(
                module.replica_ctx().clone(),
                module.scheduler().clone(),
                module.idc_sender(),
            ),
            def: def.clone(),
            current,
            fenced: image.is_none(),
            image,
            world: None,
            query_panic: Default::default(),
            live_reports: Default::default(),
            committed_live: Default::default(),
            last_writer: Default::default(),
            stale: Some("start"),
            lengths: Default::default(),
            last: None,
        };
        let writer = Writer::new_native(instance, &module);
        Ok((module, writer))
    }
}

impl Actor {
    pub(in crate::host) fn info(&self) -> Arc<ModuleInfo> {
        self.watch.info.read().clone()
    }

    pub(in crate::host) async fn run<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Writer) -> R + Send + 'static,
    ) -> Result<R, NoSuchModule> {
        let fence = self.fence.clone();
        self.executor
            .run_sync_job(move |w| {
                if w.fenced() {
                    return Err(NoSuchModule);
                }
                let result = logged(w, f);
                if w.fenced() {
                    fence.send_replace(true);
                }
                Ok(result)
            })
            .await
    }

    pub(in crate::host) fn enqueue(
        &self,
        panic: Arc<dyn Fn() + Send + Sync>,
        f: impl FnOnce(&mut Writer) + Send + 'static,
    ) {
        let fence = self.fence.clone();
        self.executor.enqueue_sync_job(move |w| {
            if w.fenced() {
                return;
            }
            scopeguard::defer_on_unwind! { panic(); }
            logged(w, f);
            if w.fenced() {
                fence.send_replace(true);
            }
        });
    }

    /// Runs `last` after every earlier job, and no other job until `decision`. A message retires the
    /// writer before its next call. The writer goes on if the sender is dropped without one.
    pub(in crate::host) async fn run_last<R: Send + 'static>(
        &self,
        decision: std::sync::mpsc::Receiver<()>,
        last: impl FnOnce(&mut Writer) -> R + Send + 'static,
    ) -> Result<R, NoSuchModule> {
        let (ready, result) = tokio::sync::oneshot::channel();
        let fence = self.fence.clone();
        self.executor.enqueue_sync_job(move |w| {
            if w.fenced() {
                return;
            }
            super::idle::long_call();
            let result = logged(w, last);
            if w.fenced() {
                fence.send_replace(true);
            }
            let _ = ready.send(result);
            if decision.recv().is_ok() {
                w.native_instance().fenced = true;
            }
        });
        result.await.map_err(|_| NoSuchModule)
    }

    pub(in crate::host) fn share(&self, idle: Arc<dyn super::idle::Idle>) {
        self.executor
            .enqueue_sync_job(move |_| super::idle::set(idle));
    }

    #[cfg(test)]
    pub(super) async fn inspect<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Instance) -> R + Send + 'static,
    ) -> R {
        self.executor
            .run_sync_job(move |w| f(w.native_instance()))
            .await
    }
}

/// Runs one job. The debug log names each job that kept all players waiting for long.
fn logged<R>(writer: &mut Writer, job: impl FnOnce(&mut Writer) -> R) -> R {
    writer.native_instance().last = None;
    let start = Instant::now();
    let result = job(writer);
    let took = start.elapsed();
    if took > super::idle::Lengths::LONG {
        let instance = writer.native_instance();
        let (id, opcode) = instance.last.unwrap_or((u32::MAX, 0));
        let reducer = instance.def.get_reducer_by_id(ReducerId(id));
        log::debug!(
            "{} with opcode {opcode:#x} kept the writer for {} us",
            reducer.map_or("no reducer", |reducer| &reducer.name),
            took.as_micros()
        );
    }
    result
}

impl ModuleInfo {
    pub(super) fn resolve_reducer(&self, submitted: &Self, old: &ReducerDef) -> Option<ReducerId> {
        let (id, new) = self.module_def.reducer_by_name(&old.name)?;
        (new.lifecycle == old.lifecycle
            && new.visibility == old.visibility
            && self.reducer_signature_hash(&new.name)
                == submitted.reducer_signature_hash(&old.name))
        .then_some(id)
    }
}

impl Writer {
    pub(in crate::host) fn rebind(
        &self,
        submitted: &ModuleInfo,
        mut params: CallReducerParams,
    ) -> Result<CallReducerParams, NoSuchModule> {
        params.reducer_id = self
            .current_id(submitted, params.reducer_id)
            .ok_or(NoSuchModule)?;
        Ok(params)
    }

    /// The number of a reducer now, or nothing if a reload removed or changed it since `submitted`.
    fn current_id(&self, submitted: &ModuleInfo, id: ReducerId) -> Option<ReducerId> {
        let current = self.native_info();
        if current.module_hash == submitted.module_hash {
            return Some(id);
        }
        current.resolve_reducer(submitted, submitted.module_def.reducer_by_id(id))
    }

    /// Runs a call that nobody awaits, so its client hears of a failure in a message.
    pub(in crate::host) fn call_queued(
        &mut self,
        submitted: &ModuleInfo,
        mut params: CallReducerParams,
    ) {
        match self.current_id(submitted, params.reducer_id) {
            Some(id) => {
                params.reducer_id = id;
                let _ = self.call_reducer(params);
            }
            None => self.refuse(submitted, params),
        }
    }

    fn refuse(&self, submitted: &ModuleInfo, params: CallReducerParams) {
        let reducer = &submitted.module_def.reducer_by_id(params.reducer_id).name;
        let error = ReducerCallError::NoSuchReducer.to_string();
        log::warn!("a reload came before a call of {reducer}: {error}");
        let event = ModuleEvent {
            timestamp: params.timestamp,
            caller_identity: params.caller_identity,
            caller_connection_id: Some(params.caller_connection_id),
            function_call: ModuleFunctionCall {
                reducer: Some(reducer.clone()),
                reducer_id: params.reducer_id,
                args: params.args,
            },
            status: EventStatus::FailedInternal(error),
            reducer_return_value: None,
            execution_budget_used: FunctionBudget::ZERO,
            host_execution_duration: Duration::ZERO,
            request_id: params.request_id,
            timer: params.timer,
        };
        let info = self.native_info();
        let db = info.relational_db();
        let tx = db.begin_mut_tx(IsolationLevel::Serializable, Workload::Internal);
        // The failed event rolls the empty transaction back.
        commit_and_broadcast_event(&info.subscriptions, params.client, event, tx);
    }
}

pub struct Instance {
    pub(super) current: Arc<AtomicU32>,
    pub(super) env: InstanceEnv,
    pub(super) def: Arc<ModuleDef>,
    pub(super) image: Option<Image>,
    pub(super) world: Option<World>,
    pub(in crate::host) fenced: bool,
    pub(in crate::host) query_panic: std::cell::Cell<bool>,
    pub(super) live_reports: super::subscription::LiveReports,
    pub(super) committed_live: Vec<super::subscription::LiveDelta>,
    pub(crate) last_writer: spacetimedb_engine::writers::LastWriter,
    /// Why the rules must drop all that they hold before the next call.
    pub(crate) stale: Option<&'static str>,
    lengths: super::idle::Lengths,
    /// Reducer and opcode of the last call.
    last: Option<(u32, u32)>,
}

impl Instance {
    pub(super) fn open(&mut self) -> Result<()> {
        ensure!(!self.fenced, "native writer fenced");
        if self.world.is_none() {
            self.fenced = true;
            self.world = Some(World::open(
                self.image
                    .as_ref()
                    .ok_or_else(|| anyhow!("missing native rules"))?,
                &self.env,
                &self.def,
            )?);
            self.fenced = false;
        }
        Ok(())
    }

    /// The Host itself wrote to this saved table. The rules drop what they hold of it, and nothing else.
    pub(in crate::host) fn wrote(&mut self, table: TableId, cause: &'static str) {
        let Some(world) = &self.world else {
            return;
        };
        match self.image.as_ref().and_then(|image| image.outside_write) {
            Some(tell) => {
                self.count_forget(cause);
                self.fenced |= unsafe { tell(world.handle, table.0) } != abi::OK;
            }
            None => self.stale = Some(cause),
        }
    }

    fn count_forget(&self, cause: &str) {
        let forgets = &WORKER_METRICS.native_forgets;
        forgets
            .with_label_values(self.env.database_identity(), cause)
            .inc();
    }

    /// Calls the rules and measures the time.
    pub(super) fn run(
        &mut self,
        op: ReducerOp<'_>,
    ) -> (Result<Option<Bytes>, ExecutionError>, Duration) {
        self.current.store(op.id.0, Relaxed);
        let kind = super::idle::Lengths::kind(&op);
        let start = Instant::now();
        self.lengths.starts(kind, start);
        self.last = Some(kind);
        self.env
            .start_funcall(op.name().clone(), op.timestamp, op.call_type());
        let call_result = self
            .invoke(op)
            .unwrap_or_else(|err| Err(ExecutionError::Recoverable(err)));
        self.env.finish_funcall();
        self.current.store(u32::MAX, Relaxed);
        let duration = start.elapsed();
        self.lengths.ended(kind, duration);
        (call_result, duration)
    }

    fn invoke(&mut self, op: ReducerOp<'_>) -> Result<Result<Option<Bytes>, ExecutionError>> {
        self.open()?;
        let writer = self.env.relational_db().writers.count();
        let missed = self.last_writer.missed_one_before(writer);
        if let Some(cause) = self.stale.take().or(missed.then_some("outside_write")) {
            self.count_forget(cause);
            if let Some(forget) = self.image.as_ref().and_then(|image| image.forget) {
                unsafe { forget() }
            }
        }
        let world = self.world.as_mut().unwrap();
        // World connections have no token, so a Realm without an operator connection has none.
        let tokens = self
            .env
            .tx
            .get()?
            .table_row_count(ST_CONNECTION_CREDENTIALS_ID);
        let claims = if tokens == Some(0) || *op.caller_connection_id == ConnectionId::ZERO {
            None
        } else {
            self.env.get_jwt_payload(*op.caller_connection_id)?
        };
        let mut callbacks = callbacks::Context::new(
            &self.env,
            &mut world.tables,
            op.caller_identity.to_byte_array(),
        );
        let host = callbacks.host();
        let call = abi::Call {
            reducer: op.id.0,
            args: op.args.get_bsatn().as_ref().into(),
            connection: op.caller_connection_id.as_le_byte_array(),
            claims: claims.as_deref().unwrap_or_default().as_bytes().into(),
            host: &host,
        };
        let mut result = None;
        let dispatch = self.image.as_ref().and_then(|image| image.dispatch);
        // A replacement that panicked outside a call has fenced its writer. This call is not to blame.
        if let Some(take) = dispatch {
            unsafe { take(false, None) };
        }
        let status =
            unsafe { (world.rules.call)(world.handle, &call, callbacks::output(&mut result)) };
        // Only an unwind through a replacement is recoverable. A Host panic still fences.
        if dispatch.is_some_and(|take| unsafe { take(false, None) })
            && callbacks.failure != Some(abi::PANIC)
        {
            // The rules can hold what the call left half done.
            self.stale = Some("patch_panic");
            return Ok(Err(ExecutionError::User(
                "development patch panicked".into(),
            )));
        }
        let status = match (status, callbacks.failure) {
            (abi::PANIC, _) | (_, Some(abi::PANIC)) => abi::PANIC,
            (status, failure) => failure.unwrap_or(status),
        };
        let drops = self.image.as_ref().and_then(|image| image.limit_drops);
        for _ in 0..drops.map_or(0, |drops| unsafe { drops() }) {
            self.count_forget("limit");
        }
        Ok(match status {
            abi::OK => Ok(result.map(Bytes::from)),
            abi::USER => Err(ExecutionError::User(
                String::from_utf8(result.unwrap_or_default())?.into(),
            )),
            abi::PANIC => {
                self.fenced = true;
                Err(ExecutionError::Trap(anyhow!("native reducer panicked")))
            }
            code => Err(ExecutionError::Recoverable(anyhow!(
                "native call failed ({code})"
            ))),
        })
    }
}

/// Native rules use no energy.
pub(crate) fn executed(
    call_result: Result<Option<Bytes>, ExecutionError>,
    duration: Duration,
    budget: FunctionBudget,
) -> ReducerExecuteResult {
    let mut stats = ExecutionStats {
        energy: EnergyStats::from_used(budget, FunctionBudget::ZERO),
        ..Default::default()
    };
    stats.timings.total_duration = duration;
    ExecutionResult { stats, call_result }
}

impl WasmInstance for Instance {
    fn native(&mut self) -> Option<&mut Self> {
        Some(self)
    }

    fn replica_ctx(&self) -> &Arc<ReplicaContext> {
        &self.env.replica_ctx
    }

    fn tx_slot(&self) -> TxSlot {
        self.env.tx.clone()
    }

    fn extract_descriptions(&mut self) -> Result<RawModuleDef, DescribeError> {
        self.image
            .as_ref()
            .ok_or_else(|| anyhow!("missing native rules"))
            .and_then(Image::describe)
            .map_err(DescribeError::RuntimeError)
    }

    fn set_module_def(&mut self, def: Arc<ModuleDef>, hash: Hash) {
        self.def = def.clone();
        self.lengths = Default::default();
        self.env.bind_environment_module(hash, def);
    }

    fn call_reducer(&mut self, op: ReducerOp<'_>, budget: FunctionBudget) -> ReducerExecuteResult {
        let (call_result, duration) = self.run(op);
        executed(call_result, duration, budget)
    }

    fn log_traceback(&self, kind: &str, name: &str, err: &anyhow::Error) {
        self.env.console_log_simple_message(
            0.into(),
            Some(name),
            &format!("{kind} failed: {err:#}"),
        );
    }

    fn call_view(&mut self, _: ViewOp<'_>, _: FunctionBudget) -> ViewExecuteResult {
        unreachable!("views rejected on load")
    }

    fn call_view_anon(&mut self, _: AnonymousViewOp<'_>, _: FunctionBudget) -> ViewExecuteResult {
        unreachable!("views rejected on load")
    }

    async fn call_procedure(
        &mut self,
        _: ProcedureOp,
        _: FunctionBudget,
    ) -> (ProcedureExecuteResult, Option<TransactionOffset>) {
        unreachable!("procedures rejected on load")
    }

    async fn call_http_handler(
        &mut self,
        _: HttpHandlerOp,
        _: FunctionBudget,
    ) -> (HttpHandlerExecuteResult, Option<TransactionOffset>) {
        unreachable!("HTTP handlers rejected on load")
    }
}
