use super::*;

impl HostController {
    pub(super) fn watch_native(&self, host: &Host, replica_id: u64) {
        let Some(mut fence) = host.native_fence() else {
            return;
        };
        let Some(cell) = self.hosts.lock().get(&replica_id).map(Arc::downgrade) else {
            return;
        };
        let launches = self.launches.clone();
        let energy = self.energy_monitor.clone();
        let cores = self.db_cores.clone();
        let runtimes = self.runtimes.clone();
        let identity = host.replica_ctx.database_identity;
        let unregister = Arc::new(self.unregister_fn(replica_id, identity));
        tokio::spawn(async move {
            loop {
                if fence.wait_for(|closed| *closed).await.is_err() {
                    break;
                }
                let Some(cell) = cell.upgrade() else { break };
                let mut guard = cell.write().await;
                let Some(host) = guard.as_mut() else { break };
                if launches.lock().stopping || !host.current_fence(&fence) {
                    break;
                }
                log::warn!("Reopening fenced native Shard {identity}");
                let unregister = unregister.clone();
                let result = host
                    .reopen_native(runtimes.clone(), energy.clone(), cores.take(), move || {
                        unregister()
                    })
                    .await;
                if let Err(err) = result {
                    log::error!("Native Shard {identity} stays closed until publication: {err:#}");
                    break;
                }
                let Some(next) = host.native_fence() else {
                    break;
                };
                fence = next;
            }
        });
    }
}

impl Host {
    fn native_fence(&self) -> Option<watch::Receiver<bool>> {
        self.idc_actor.as_ref()?;
        let module = self.module.borrow();
        let actor = module.native_actor()?;
        (actor.fence.receiver_count() == 0).then(|| actor.fence.subscribe())
    }

    fn current_fence(&self, fence: &watch::Receiver<bool>) -> bool {
        self.module
            .borrow()
            .native_actor()
            .is_some_and(|actor| fence.same_channel(&actor.fence.subscribe()))
    }

    async fn reopen_native(
        &mut self,
        runtimes: Arc<HostRuntimes>,
        energy: Arc<dyn EnergyMonitor>,
        core: AllocatedJobCore,
        unregister: impl Fn() + Send + Sync + 'static,
    ) -> anyhow::Result<()> {
        let previous = self.module.borrow().clone();
        previous.exit().await;
        self.idc_actor = None;
        let ctx = self.replica_ctx.clone();
        let db = ctx.relational_db();
        let program = db.program()?.context("missing installed program")?;
        anyhow::ensure!(
            program.kind == ModuleKind::NATIVE,
            "native program kind changed"
        );
        let (scheduler, starter) = Scheduler::open(db.clone());
        let (idc, sender) = idc_actor::channel(&ctx.database_identity);
        let (_, module) = make_module_host(
            runtimes,
            ctx,
            scheduler.clone(),
            sender,
            program,
            energy,
            unregister,
            core,
        )
        .await?;
        self.start_native(module, scheduler, starter, idc).await
    }

    pub(super) async fn start_native(
        &mut self,
        module: ModuleHost,
        scheduler: Scheduler,
        starter: SchedulerStarter,
        idc: IdcActorStarter,
    ) -> anyhow::Result<()> {
        // A cold replacement breaks existing connections, even when the schema did not change.
        self.module = watch::Sender::new(module.clone());
        self.scheduler = scheduler;
        self.idc_actor = None;
        let start = async {
            start_module(&module).await?;
            starter.start(&module).await?;
            idc.start(
                self.replica_ctx.relational_db().clone(),
                self.replica_ctx.database_identity,
                self.idc_client.clone(),
                self.idc_config.clone(),
                module.downgrade(),
            )
        }
        .await;
        match start {
            Ok(actor) => self.idc_actor = Some(actor),
            Err(error) => {
                module.exit().await;
                bail!("native rules installed, but the Shard stayed closed: {error:#}");
            }
        }
        Ok(())
    }
}

impl HostController {
    pub async fn native_reload(
        &self,
        replica_id: u64,
        request: Option<crate::host::native::reload::Request>,
        lookup: Option<String>,
    ) -> anyhow::Result<serde_json::Value> {
        anyhow::ensure!(
            std::env::var_os("LYRACORE_NATIVE_DEV").is_some_and(|v| v == "1"),
            "development Host required"
        );
        // A lost HTTP reply must not cancel an install or lose its receipt.
        let guard = self.acquire_read_lock(replica_id).await?;
        tokio::spawn(async move {
            let host = guard.as_ref().context("missing Shard")?;
            anyhow::ensure!(host.started(), "Shard is closed");
            let module = host.module.borrow().clone();
            let actor = module.native_actor().context("native Shard required")?;
            actor
                .reload
                .lock()
                .await
                .request(actor, &host.module, request, lookup)
                .await
        })
        .await?
    }
}
