use spacetimedb::{reducer, ReducerContext};

/// Sets a Character's rank points, which give its rank, and the kills and honor of its open week.
#[reducer]
pub fn debug_set_honor(
    ctx: &ReducerContext,
    character_guid: u64,
    rank_points: f32,
    week_honorable_kills: u32,
    week_honor: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::helpers::require_character(ctx, character_guid)?;
    crate::honor::debug_set(
        ctx,
        character_guid,
        rank_points,
        week_honorable_kills,
        week_honor,
    );
    Ok(())
}

/// Ages every Character's honor by one day: today's kills and honor become yesterday's.
#[reducer]
pub fn debug_roll_honor_day(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::honor::debug_roll_day(ctx);
    Ok(())
}

/// Runs the weekly honor pass now: standings, rank points and ranks for every Character.
#[reducer]
pub fn debug_roll_honor_week(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::honor::debug_roll_week(ctx);
    Ok(())
}
