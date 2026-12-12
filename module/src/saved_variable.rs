//! Realm-wide vmangos ObjectMgr saved variables, independent of map and instance lifetime.

use spacetimedb::{table, ReducerContext, Table};

#[table(accessor = game_saved_variable)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SavedVariable {
    #[primary_key]
    pub variable_id: u32,
    pub value: u32,
}

crate::outside_table_catalog!(game_saved_variable);

impl SavedVariable {
    pub(crate) fn save(self, ctx: &ReducerContext) {
        let variables = ctx.db.game_saved_variable();
        match variables.variable_id().find(self.variable_id) {
            None => {
                variables.insert(self);
            }
            Some(old) if old != self => {
                variables.variable_id().update(self);
            }
            Some(_) => {}
        }
    }
}

pub(crate) fn get(ctx: &ReducerContext, index: u32) -> u32 {
    ctx.db
        .game_saved_variable()
        .variable_id()
        .find(index)
        .map_or(0, |row| row.value)
}
