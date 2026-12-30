use super::{Image, beat::Jobs, callbacks, tx::World};
use crate::energy::FunctionBudget;
use crate::host::instance_env::{InstanceEnv, TxSlot};
use crate::host::module_common::{ModuleCommon, build_common_module_from_raw};
use crate::host::module_host::{CallReducerParams, ModuleInfo, ModuleWithInstance};
use crate::host::wasm_common::module_host_actor::*;
use crate::host::{NoSuchModule, ReducerId};
use crate::module_host_context::ModuleCreationContext;
use crate::replica_context::ReplicaContext;
use crate::subscription::module_subscription_manager::TransactionOffset;
use crate::util::jobs::AllocatedJobCore;
use crate::worker_metrics::WORKER_METRICS;
use anyhow::{Result, anyhow, ensure};
use bytes::Bytes;
use lyracore_rules_abi as abi;
use spacetimedb_lib::{Hash, RawModuleDef};
use spacetimedb_primitives::TableId;
use spacetimedb_schema::def::{ModuleDef, ReducerDef};
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering::Relaxed},
};
use std::time::Instant;
use tokio::sync::oneshot;

pub type Writer = WasmModuleInstance<Instance>;

#[cfg_attr(test, derive(Clone))]
pub struct Actor {
    pub(in crate::host) module: ModuleCommon,
    jobs: Jobs,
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
            jobs: Jobs::new(executor),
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
            live_sizes: Default::default(),
            committed_live: Default::default(),
            last_writer: Default::default(),
            stale: Some("start"),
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
        self.jobs
            .executor()
            .run_sync_job(move |w| {
                if w.fenced() {
                    return Err(NoSuchModule);
                }
                let result = f(w);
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
        self.jobs.executor().enqueue_sync_job(move |w| {
            if w.fenced() {
                return;
            }
            scopeguard::defer_on_unwind! { panic(); }
            f(w);
            if w.fenced() {
                fence.send_replace(true);
            }
        });
    }

    /// `f` can wait for `run_waiting_moves`. The result comes after the last move that runs with it.
    pub(in crate::host) fn enqueue_move<R: Send + 'static>(
        &self,
        panic: Arc<dyn Fn() + Send + Sync>,
        f: impl FnOnce(&mut Writer) -> Result<R, NoSuchModule> + Send + 'static,
    ) -> oneshot::Receiver<Result<R, NoSuchModule>> {
        let (answer, answered) = oneshot::channel();
        let fence = self.fence.clone();
        self.jobs.add(Box::new(move |w| {
            scopeguard::defer_on_unwind! { panic(); }
            let result = if w.fenced() { Err(NoSuchModule) } else { f(w) };
            if w.fenced() {
                fence.send_replace(true);
            }
            Box::new(move || drop(answer.send(result)))
        }));
        answered
    }

    /// Counts a move. Returns whether it has to wait for `run_waiting_moves`.
    pub(in crate::host) fn moves_wait(&self) -> bool {
        self.jobs.moves_wait()
    }

    /// Returns whether the Shard is busy, so that moves wait.
    pub(in crate::host) fn run_waiting_moves(&self) -> bool {
        self.jobs.run_waiting()
    }

    #[cfg(test)]
    pub(super) fn keep_busy(&self) {
        self.jobs.keep_busy();
    }

    // Dropping the sender resumes the old writer on failure. Sending retires it before another call.
    pub(in crate::host) async fn pause(&self) -> Result<std::sync::mpsc::Sender<()>> {
        let (ready, paused) = oneshot::channel();
        let (retire, decision) = std::sync::mpsc::channel();
        // The Host forgets a writer that retires, so nobody would run a move that waits for it.
        let resume = self.jobs.pause();
        self.jobs.executor().enqueue_sync_job(move |writer| {
            let _ = ready.send(());
            match decision.recv() {
                Ok(()) => writer.native_instance().fenced = true,
                Err(_) => resume(),
            }
        });
        paused.await?;
        Ok(retire)
    }

    #[cfg(test)]
    pub(super) async fn inspect<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Instance) -> R + Send + 'static,
    ) -> R {
        self.jobs
            .executor()
            .run_sync_job(move |w| f(w.native_instance()))
            .await
    }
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
        let current = self.native_info();
        if current.module_hash != submitted.module_hash {
            let old = submitted.module_def.reducer_by_id(params.reducer_id);
            params.reducer_id = current
                .resolve_reducer(submitted, old)
                .ok_or(NoSuchModule)?;
        }
        Ok(params)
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
    pub(super) live_sizes: super::subscription::LiveSizes,
    pub(super) committed_live: Vec<super::subscription::LiveDelta>,
    pub(crate) last_writer: spacetimedb_engine::writers::LastWriter,
    /// Why the rules must drop all that they hold before the next call.
    pub(crate) stale: Option<&'static str>,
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
        let claims = if *op.caller_connection_id == spacetimedb_lib::ConnectionId::ZERO {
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
        let status =
            unsafe { (world.rules.call)(world.handle, &call, callbacks::output(&mut result)) };
        // Only an unwind through a replacement is recoverable. A Host panic still fences.
        if dispatch.is_some_and(|take| unsafe { take(false, None) })
            && callbacks.failure != Some(abi::PANIC)
        {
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
        self.env.bind_environment_module(hash, def);
    }

    fn call_reducer(&mut self, op: ReducerOp<'_>, budget: FunctionBudget) -> ReducerExecuteResult {
        self.current.store(op.id.0, Relaxed);
        let start = Instant::now();
        self.env
            .start_funcall(op.name().clone(), op.timestamp, op.call_type());
        let call_result = self
            .invoke(op)
            .unwrap_or_else(|err| Err(ExecutionError::Recoverable(err)));
        self.env.finish_funcall();
        self.current.store(u32::MAX, Relaxed);
        let mut stats = ExecutionStats {
            energy: EnergyStats::from_used(budget, FunctionBudget::ZERO),
            ..Default::default()
        };
        stats.timings.total_duration = start.elapsed();
        ExecutionResult { stats, call_result }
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
