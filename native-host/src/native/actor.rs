use super::{Image, callbacks, tx::World};
use crate::energy::FunctionBudget;
use crate::host::NoSuchModule;
use crate::host::instance_env::{InstanceEnv, TxSlot};
use crate::host::module_common::{ModuleCommon, build_common_module_from_raw};
use crate::host::module_host::ModuleWithInstance;
use crate::host::wasm_common::module_host_actor::*;
use crate::module_host_context::ModuleCreationContext;
use crate::replica_context::ReplicaContext;
use crate::subscription::module_subscription_manager::TransactionOffset;
use crate::util::jobs::{AllocatedJobCore, SingleThreadedExecutor};
use anyhow::{Result, anyhow, ensure};
use bytes::Bytes;
use lyracore_rules_abi as abi;
use spacetimedb_lib::{Hash, RawModuleDef};
use spacetimedb_schema::def::ModuleDef;
use std::sync::Arc;
use std::time::Instant;

pub type Writer = WasmModuleInstance<Instance>;

#[cfg_attr(test, derive(Clone))]
pub struct Actor {
    pub(in crate::host) module: ModuleCommon,
    executor: SingleThreadedExecutor<Writer>,
}

impl Image {
    pub fn make_actor(
        self,
        context: ModuleCreationContext,
        core: AllocatedJobCore,
    ) -> Result<ModuleWithInstance> {
        let module = build_common_module_from_raw(context, self.describe()?)?;
        let info = module.info();
        let def = &info.module_def;
        ensure!(
            def.all_views_with_prefix().is_empty()
                && def.all_procedures_with_prefix().is_empty()
                && def.http_handlers().next().is_none(),
            "unsupported native function"
        );
        let instance = Instance {
            env: InstanceEnv::new(
                module.replica_ctx().clone(),
                module.scheduler().clone(),
                module.idc_sender(),
            ),
            def: def.clone(),
            image: self,
            world: None,
            fenced: false,
        };
        let writer = Writer::new_native(instance, &module);
        let executor = core.spawn_executor(writer, format!("rules-{}", info.database_identity));
        Ok(ModuleWithInstance::Native(Box::new(Actor {
            module,
            executor,
        })))
    }
}

impl Actor {
    pub(in crate::host) async fn run<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Writer) -> R + Send + 'static,
    ) -> Result<R, NoSuchModule> {
        self.executor
            .run_sync_job(move |w| {
                if w.fenced() {
                    return Err(NoSuchModule);
                }
                Ok(f(w))
            })
            .await
    }

    pub(in crate::host) fn enqueue(
        &self,
        panic: Arc<dyn Fn() + Send + Sync>,
        f: impl FnOnce(&mut Writer) + Send + 'static,
    ) {
        self.executor.enqueue_sync_job(move |w| {
            if w.fenced() {
                return panic();
            }
            scopeguard::defer_on_unwind! { panic(); }
            f(w);
        });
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

pub struct Instance {
    pub(super) env: InstanceEnv,
    def: Arc<ModuleDef>,
    image: Image,
    pub(super) world: Option<World>,
    pub(in crate::host) fenced: bool,
}

impl Instance {
    fn invoke(&mut self, op: ReducerOp<'_>) -> Result<Result<Option<Bytes>, ExecutionError>> {
        ensure!(!self.fenced, "native writer fenced");
        if self.world.is_none() {
            self.fenced = true;
            self.world = Some(World::open(&self.image, &self.env, &self.def)?);
            self.fenced = false;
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
        let status =
            unsafe { (world.rules.call)(world.handle, &call, callbacks::output(&mut result)) };
        let status = match (status, callbacks.failure) {
            (abi::PANIC, _) | (_, Some(abi::PANIC)) => abi::PANIC,
            (status, failure) => failure.unwrap_or(status),
        };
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
        self.image.describe().map_err(DescribeError::RuntimeError)
    }

    fn set_module_def(&mut self, def: Arc<ModuleDef>, hash: Hash) {
        self.def = def.clone();
        self.env.bind_environment_module(hash, def);
    }

    fn call_reducer(&mut self, op: ReducerOp<'_>, budget: FunctionBudget) -> ReducerExecuteResult {
        let start = Instant::now();
        self.env
            .start_funcall(op.name().clone(), op.timestamp, op.call_type());
        let call_result = self
            .invoke(op)
            .unwrap_or_else(|err| Err(ExecutionError::Recoverable(err)));
        self.env.finish_funcall();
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
