use super::tx::Table;
use anyhow::{Result, ensure};
use lyracore_rules_abi as abi;
use spacetimedb_schema::{def::ModuleDef, table_name::TableName};

pub(super) fn validate_outboxes(def: &ModuleDef) -> Result<()> {
    for table in def.tables().filter(|table| table.outbox.is_some()) {
        let name = TableName::new(table.name.clone());
        ensure!(!name.is_volatile(), "outbox {name} must be a saved table");
    }
    Ok(())
}

impl Table {
    // InstanceEnv::insert records the stream entry. Only IDC cleanup may remove it.
    pub(super) fn check_outbox_edit(&self, kind: u32) -> Result<()> {
        ensure!(
            self.schema.outbox.is_none() || kind == abi::INSERT,
            "rules may only insert into outbox {}",
            self.schema.table_name
        );
        Ok(())
    }
}
