use spacetimedb::{reducer, table, ReducerContext, ScheduleAt};

#[table(accessor = game_table_removal_empty)]
pub struct TableRemovalEmpty {
    #[primary_key]
    pub id: u64,
}

#[table(accessor = game_table_removal_held)]
pub struct TableRemovalHeld {
    #[primary_key]
    pub id: u64,
}

#[table(accessor = game_table_removal_schedule, scheduled(tick_table_removal))]
pub struct TableRemovalSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
}

#[reducer]
pub fn tick_table_removal(
    ctx: &ReducerContext,
    _schedule: TableRemovalSchedule,
) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Err("scheduler only".into());
    }
    Ok(())
}
