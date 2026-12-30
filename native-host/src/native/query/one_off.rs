use super::super::idle;
use super::Instance;
use crate::db::{
    relational_db::{RelationalDB, Tx},
    sql::ast::SchemaViewer,
};
use crate::subscription::module_subscription_manager::TransactionOffset;
use anyhow::Result;
use spacetimedb_datastore::execution_context::Workload;
use spacetimedb_lib::identity::AuthCtx;
use spacetimedb_physical_plan::plan::{PhysicalPlan, ProjectPlan};
use spacetimedb_query::compile_subscription;
use spacetimedb_schema::table_name::TableName;
use std::sync::Arc;
use tokio::sync::oneshot;

pub(in crate::host) type Plan = Result<(Vec<ProjectPlan>, TableName)>;

pub(in crate::host) struct OneOff<'a> {
    pub writer: Option<&'a Instance>,
    pub tx: scopeguard::ScopeGuard<Tx, Box<dyn FnOnce(Tx)>>,
    pub offset: TransactionOffset,
    pub plan: Plan,
}

impl<'a> OneOff<'a> {
    pub fn begin(
        db: &Arc<RelationalDB>,
        auth: &AuthCtx,
        sql: &str,
        writer: Option<&'a Instance>,
    ) -> Self {
        if writer.is_some() {
            idle::long_call();
        }
        let (send, offset) = oneshot::channel();
        let release: Box<dyn FnOnce(Tx)> = {
            let db = db.clone();
            Box::new(move |tx| {
                let (offset, metrics, reducer) = db.release_tx(tx);
                let _ = send.send(offset);
                db.report_read_tx_metrics(reducer, metrics);
            })
        };
        let tx = scopeguard::guard(db.begin_tx(Workload::Sql), release);
        let plan = compile_subscription(sql, &SchemaViewer::new(&*tx, auth), auth)
            .map(|(plans, _, name, _)| (plans, name));
        Self {
            writer,
            tx,
            offset,
            plan,
        }
    }

    // Inspect every input, including joins introduced by row-level security.
    pub fn needs_writer(&self) -> bool {
        self.plan.as_ref().is_ok_and(|(plans, _)| {
            plans.iter().any(|plan| {
                plan.any(&|op| {
                    let table = match op {
                        PhysicalPlan::TableScan(scan, _) => &scan.schema,
                        PhysicalPlan::IxScan(scan, _) => &scan.schema,
                        PhysicalPlan::IxJoin(join, _) => &join.rhs,
                        _ => return false,
                    };
                    table.is_event || table.is_volatile()
                })
            })
        })
    }
}
