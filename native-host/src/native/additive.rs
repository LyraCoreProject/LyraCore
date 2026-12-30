//! What new rules may do to the tables of a Shard. The tests of the Module use this file too.

use anyhow::Result;
use spacetimedb_schema::{
    auto_migrate::{AutoMigrateStep, MigratePlan},
    schema::{Schema, TableSchema},
};

/// Checks that the plan only adds, and returns the names of the tables that it removes.
pub fn tables_removed<'a>(plan: &'a MigratePlan<'_>) -> Result<Vec<&'a str>> {
    let MigratePlan::Auto(plan) = plan else {
        anyhow::bail!("native rules require an additive migration")
    };
    let mut changed = Vec::new();
    for step in &plan.steps {
        use AutoMigrateStep::*;
        if !matches!(
            step,
            AddTable(_)
                | AddColumns(_)
                | AddIndex(_)
                | AddConstraint(_)
                | AddSequence(_)
                | AddSchedule(_)
                | RemoveTable(_)
                | DisconnectAllUsers
        ) {
            changed.push(format!("{step:?}"));
        }
    }
    let mut removed = Vec::new();
    for old in plan.old.tables() {
        let Some(new) = plan.new.table(&old.name) else {
            removed.push(&old.name[..]);
            continue;
        };
        if old.is_event != new.is_event || old.accessor_name != new.accessor_name {
            changed.push(format!("reclassified or renamed table {}", old.name));
        }
        let row =
            |def, table| TableSchema::from_module_def(def, table, (), Default::default()).row_type;
        let (before, after) = (row(plan.old, old), row(plan.new, new));
        let kept = before
            .elements
            .iter()
            .zip(&after.elements)
            .take_while(|(old, new)| old == new)
            .count();
        if let Some(column) = old.columns.get(kept) {
            changed.push(format!(
                "changed, moved or removed column {} of {}",
                column.name, old.name
            ));
        }
    }
    anyhow::ensure!(
        changed.is_empty(),
        "non-additive native migration: {}",
        changed.join(", ")
    );
    removed.sort_unstable();
    Ok(removed)
}
