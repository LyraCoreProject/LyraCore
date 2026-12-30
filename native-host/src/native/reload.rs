use super::{Actor, Instance, Writer, publish, tx::World};
use crate::db::update::{UpdateResult, update_database};
use crate::energy::FunctionBudget;
use crate::host::host_controller::shard_tables;
use crate::host::module_host::{ModuleHost, ModuleInfo, TransactionOffset};
use crate::host::wasm_common::module_host_actor::{check_program, commit_update};
use crate::module_host_context::ModuleCreationContext;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use spacetimedb_datastore::execution_context::Workload;
use spacetimedb_datastore::locking_tx_datastore::MutTxId;
use spacetimedb_datastore::traits::{IsolationLevel, Program};
use spacetimedb_lib::{bsatn, identity::AuthCtx};
use spacetimedb_schema::auto_migrate::{AutoMigrateStep, MigratePlan, ponder_migrate};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;

mod patch;
mod transfer;

#[derive(serde::Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Request {
    protocol: u32,
    kind: String,
    request_id: String,
    shard: String,
    session: String,
    generation: u64,
    patch_revision: u64,
    source: String,
    artifact: String,
}

#[derive(Default)]
pub(in crate::host) struct Session {
    nonce: String,
    generation: u64,
    revision: u64,
    patches: usize,
    receipts: HashMap<String, (Request, Result<Value, String>)>,
}

impl Session {
    pub(in crate::host) async fn request(
        &mut self,
        actor: &Actor,
        module: &watch::Sender<ModuleHost>,
        request: Option<Request>,
        lookup: Option<String>,
    ) -> Result<Value> {
        if self.nonce.is_empty() {
            let mut bytes = [0; 16];
            openssl::rand::rand_bytes(&mut bytes)?;
            self.nonce = bytes.iter().map(|b| format!("{b:02x}")).collect();
        }
        let current = actor.info();
        let shard = current.database_identity.to_string();
        let Some(request) = request else {
            if let Some(id) = lookup {
                let (_, result) = self.receipts.get(&id).context("unknown request")?;
                return result.clone().map_err(anyhow::Error::msg);
            }
            return Ok(json!({
                "protocol": 1, "kinds": patch::KINDS, "shard": shard, "session": self.nonce,
                "generation": self.generation, "patch_revision": self.revision,
                "patch_abi": 2, "program": current.module_hash.to_string()
            }));
        };
        ensure!(
            request.protocol == 1 && patch::KINDS.contains(&request.kind.as_str()),
            "unsupported reload protocol or kind"
        );
        ensure!(
            request.session == self.nonce && request.shard == shard,
            "wrong Host session or Shard"
        );
        ensure!(
            !request.request_id.is_empty() && request.request_id.len() <= 128,
            "invalid request ID"
        );
        if let Some((old, result)) = self.receipts.get(&request.request_id) {
            ensure!(old == &request, "request ID reused");
            return result.clone().map_err(anyhow::Error::msg);
        }
        ensure!(
            request.generation == self.generation && request.patch_revision == self.revision,
            "stale generation"
        );
        ensure!(publish::digest(&request.source), "invalid source digest");
        let result = self
            .install(actor, module, &request, current)
            .await
            .map_err(|err| format!("{err:#}"));
        self.receipts
            .insert(request.request_id.clone(), (request, result.clone()));
        result.map_err(anyhow::Error::msg)
    }

    async fn install(
        &mut self,
        actor: &Actor,
        module: &watch::Sender<ModuleHost>,
        request: &Request,
        old: Arc<ModuleInfo>,
    ) -> Result<Value> {
        let started = Instant::now();
        if request.kind != "whole" {
            return self.patch(actor, request, old, started).await;
        }
        let common = actor.module.clone();
        let digest = request.artifact.clone();
        let candidate = tokio::task::spawn_blocking(move || {
            let (program, raw, image) = publish::candidate(&digest, true)?;
            let context = ModuleCreationContext {
                replica_ctx: common.replica_ctx().clone(),
                scheduler: common.scheduler().clone(),
                idc_sender: common.idc_sender(),
                program_hash: program.hash,
                energy_monitor: common.energy_monitor(),
            };
            let (_, mut writer) = Actor::prepare(context, raw, Some(image))?;
            let next = writer.native_info();
            let def = &next.module_def;
            let plan = ponder_migrate(&old.module_def, def)?;
            let removed = super::additive::tables_removed(&plan)?;
            ensure!(
                removed.is_empty(),
                "a reload cannot remove tables, only a publish can: {}",
                removed.join(", ")
            );
            // `ponder_migrate` holds the reducers that the Host calls. A queued call to another one
            // fails when that is gone, but an armed timer has to find its reducer again.
            for schedule in old.module_def.schedules() {
                let reducer = old.module_def.reducer_by_name(&*schedule.function_name);
                ensure!(
                    reducer
                        .is_none_or(|(_, reducer)| next.resolve_reducer(&old, reducer).is_some()),
                    "changed scheduled reducer {}",
                    schedule.function_name
                );
            }
            let MigratePlan::Auto(plan) = plan else {
                unreachable!()
            };
            let columns_changed = plan.steps.iter().any(|step| {
                matches!(
                    step,
                    AutoMigrateStep::AddColumns(_) | AutoMigrateStep::AddTable(_)
                )
            });
            let migrate = !plan.steps.is_empty() || !plan.prechecks.is_empty();
            let tables = shard_tables(def)?;
            if def.reducer("native_shard_publish").is_some() {
                writer
                    .native_instance()
                    .check_publish(&bsatn::to_vec(&(&tables,))?)?;
            }
            Ok::<_, anyhow::Error>(Candidate {
                old,
                program,
                writer,
                columns_changed,
                migrate,
            })
        })
        .await??;
        let columns_changed = candidate.columns_changed;
        let prepare_us = started.elapsed().as_micros();
        let watch = actor.watch.clone();
        let module = module.clone();
        let (pause_us, offset) = actor
            .run(move |writer| {
                let start = Instant::now();
                let next = candidate.writer.native_info();
                let offset = candidate.switch(writer)?;
                *watch.info.write() = next.clone();
                module.send_modify(|host| host.info = next);
                Ok::<_, anyhow::Error>((start.elapsed().as_micros(), offset))
            })
            .await??;
        self.generation += 1;
        self.revision = 0;
        let info = actor.info();
        if let Some(mut durable) = info.relational_db().durable_tx_offset() {
            let offset = offset
                .await
                .context("rules installed, commit offset unavailable")?;
            durable
                .wait_for(offset)
                .await
                .context("rules installed, durability unconfirmed")?;
        }
        Ok(json!({
            "request_id": request.request_id, "session": self.nonce, "shard": request.shard,
            "generation": self.generation, "patch_revision": 0, "program": info.module_hash.to_string(),
            "artifact": request.artifact, "source": request.source, "columns_changed": columns_changed,
            "prepare_us": prepare_us, "pause_us": pause_us, "total_us": started.elapsed().as_micros()
        }))
    }
}

struct Candidate {
    old: Arc<ModuleInfo>,
    program: Program,
    writer: Writer,
    columns_changed: bool,
    migrate: bool,
}

impl Candidate {
    fn switch(mut self, writer: &mut Writer) -> Result<TransactionOffset> {
        ensure!(
            Arc::ptr_eq(&writer.native_info(), &self.old),
            "stale writer generation"
        );
        super::idle::long_call();
        let old = writer.native_instance();
        let info = self.writer.native_info();
        let next = self.writer.native_instance();
        let db = info.relational_db();
        let tx = db.begin_mut_tx(IsolationLevel::Serializable, Workload::Internal);
        let (tx, ()) = db.with_auto_rollback(tx, |tx| -> Result<()> {
            check_program(tx, self.old.module_hash)?;
            db.update_program(tx, self.program)?;
            if self.migrate {
                migrate(&self.old, &info, next, tx)?;
            }
            let image = next.image.as_ref().context("missing candidate image")?;
            let world = if !self.migrate
                && let Some(world) = &old.world
            {
                World::from_tables(image, &next.env, world.tables.clone())?
            } else {
                World::from_tx(image, &next.env, &next.def, tx)?
            };
            next.world = Some(world);
            next.transfer(old)?;
            Ok(())
        })?;
        next.current = old.current.clone();
        let offset = commit_update(info, FunctionBudget::ZERO, Duration::ZERO, tx);
        // Close the old world on its owner before publishing the new dispatch.
        drop(old.world.take());
        // The old library stays mapped, so its rules must drop what they hold of the tables.
        if let Some(forget) = old.image.as_ref().and_then(|image| image.forget) {
            unsafe { forget() }
        }
        *writer = self.writer;
        Ok(offset)
    }
}

fn migrate(old: &ModuleInfo, info: &ModuleInfo, next: &Instance, tx: &mut MutTxId) -> Result<()> {
    let db = info.relational_db();
    let MigratePlan::Auto(mut plan) = ponder_migrate(&old.module_def, &info.module_def)? else {
        anyhow::bail!("manual migration requires a restart")
    };
    // AddColumns recreates the table. Only clients bound to its old layout need a restart.
    let mut appended = false;
    for step in &plan.steps {
        let AutoMigrateStep::AddColumns((_, name)) = step else {
            continue;
        };
        let id = db
            .table_id_from_name_mut(tx, name)?
            .context("missing old table")?;
        ensure!(
            !info.subscriptions.reads_table(id),
            "subscription uses the old layout of {name}"
        );
        let schema = db.schema_for_table_mut(tx, id)?;
        ensure!(
            schema.schedule.is_none() && schema.outbox.is_none(),
            "queued calls use the old layout of {name}"
        );
        appended = true;
    }
    if appended {
        plan.steps
            .retain(|step| !matches!(step, AutoMigrateStep::DisconnectAllUsers));
    }
    let result = update_database(
        db,
        tx,
        AuthCtx::for_current(info.owner_identity),
        MigratePlan::Auto(plan),
        next.env.replica_ctx.logger.system_logger(),
    )?;
    ensure!(
        matches!(result, UpdateResult::Success),
        "migration requires a restart"
    );
    Ok(())
}
