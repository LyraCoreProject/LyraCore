//! Spell List timers. Before changing them, read docs/schema.md#creature-spell-lists.

use spacetimedb::{table, ReducerContext};

use crate::{
    game_creature_cast, game_creature_spell, game_creature_spell_list,
    game_creature_spell_list_slot, CreatureSpellListSlot,
};

/// One row per fighting creature that casts from a Spell List, for one Engagement.
#[table(accessor = game_creature_spell_list_state)]
pub struct CreatureSpellListState {
    #[primary_key]
    pub creature_guid: u64,
    pub list_id: u32,
    pub next_pass_ms: u64,
    pub slot_ready_ms: Vec<u64>,
    pub holds_position: bool,
    // When the chase last found no path to the victim; 0 when it never did.
    pub victim_unreachable_ms: u64,
    // The cast-time spell the list last started; 0 when it started none.
    pub cast_spell_id: u32,
    // When that cast ends, counted from its pass's due time.
    pub cast_ends_ms: u64,
}

crate::outside_table_catalog!(game_creature_spell_list_state);

/// The Spell List `creature` casts from; none for a Character's pet or an authored Flat Cast.
pub(crate) fn list_of(ctx: &ReducerContext, creature: &crate::WorldEntity) -> Option<u32> {
    if creature.is_player() || creature.has_character_owner() {
        return None;
    }
    let list = ctx
        .db
        .game_creature_spell_list()
        .creature_entry()
        .find(creature.entry)?;
    (!has_flat_cast(ctx, creature.entry)).then_some(list.list_id)
}

fn has_flat_cast(ctx: &ReducerContext, entry: u32) -> bool {
    let db = &ctx.db;
    db.game_creature_cast()
        .creature_entry()
        .find(entry)
        .is_some()
        || db
            .game_creature_spell()
            .by_entry()
            .filter(&entry)
            .next()
            .is_some()
}

/// The list's slots in slot order.
pub(crate) fn slots_of(ctx: &ReducerContext, list_id: u32) -> Vec<CreatureSpellListSlot> {
    let mut slots: Vec<CreatureSpellListSlot> = ctx
        .db
        .game_creature_spell_list_slot()
        .by_list()
        .filter(&list_id)
        .collect();
    slots.sort_unstable_by_key(|slot| slot.slot);
    slots
}

/// vmangos `CreatureAI::OnCombatStop`: the next Engagement rolls the list's first delays again.
pub(crate) fn end_engagement(ctx: &ReducerContext, creature_guid: u64) {
    ctx.db
        .game_creature_spell_list_state()
        .creature_guid()
        .delete(creature_guid);
}

/// Whether the creature's main ranged spell holds it where it stands.
pub(crate) fn holds_position(ctx: &ReducerContext, creature_guid: u64) -> bool {
    ctx.db
        .game_creature_spell_list_state()
        .creature_guid()
        .find(creature_guid)
        .is_some_and(|state| state.holds_position)
}

/// vmangos `ChaseMovementGenerator::Update`: no chase while held or in a cast that moving ends.
pub(crate) fn stands_still(ctx: &ReducerContext, creature_guid: u64) -> bool {
    ctx.db
        .game_creature_spell_list_state()
        .creature_guid()
        .find(creature_guid)
        .is_some_and(|state| {
            state.holds_position
                || crate::spell::is_casting_a_spell_movement_ends(ctx, creature_guid)
        })
}

/// Whether `spell_id` is the cast-time spell the creature's Spell List last started.
pub(crate) fn is_casting(ctx: &ReducerContext, creature_guid: u64, spell_id: u32) -> bool {
    ctx.db
        .game_creature_spell_list_state()
        .creature_guid()
        .find(creature_guid)
        .is_some_and(|state| state.cast_spell_id == spell_id)
}

/// vmangos `CreatureAI::SetMeleeAttack`: a script or a held main ranged spell stops the swings.
pub(crate) fn melee_enabled(ctx: &ReducerContext, creature_guid: u64) -> bool {
    super::eventai::melee_enabled(ctx, creature_guid) && !holds_position(ctx, creature_guid)
}

pub(crate) fn note_victim_unreachable(ctx: &ReducerContext, creature_guid: u64) {
    let states = ctx.db.game_creature_spell_list_state();
    if let Some(mut state) = states.creature_guid().find(creature_guid) {
        state.victim_unreachable_ms = crate::time::now_ms(ctx);
        states.creature_guid().update(state);
    }
}
