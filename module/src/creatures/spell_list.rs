//! Spell List timers. Before changing them, read docs/schema.md#creature-spell-lists.

use spacetimedb::{table, ReducerContext, Table};

use crate::{
    game_creature_cast, game_creature_spell, game_creature_spell_list,
    game_creature_spell_list_slot, game_world_entity, CreatureSpellListSlot,
};

/// A script can choose a list even before combat. Combat stop drops the choice and timers.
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
pub(crate) fn list_of(
    ctx: &ReducerContext,
    creature: &crate::WorldEntity,
    state: Option<&CreatureSpellListState>,
    named: bool,
) -> Option<u32> {
    if creature.is_player() || creature.has_character_owner() {
        return None;
    }
    // Named AI has no catalogue list. Command 55 clears slot timers even for
    // list zero, so an explicit disable remains distinct from a running script.
    if named && state.is_none_or(|s| s.list_id == 0 && !s.slot_ready_ms.is_empty()) {
        return (!has_flat_cast(ctx, creature.entry)).then_some(0);
    }
    let list = match state {
        Some(state) => state.list_id,
        None => {
            ctx.db
                .game_creature_spell_list()
                .creature_entry()
                .find(creature.entry)?
                .list_id
        }
    };
    (list != 0 && !has_flat_cast(ctx, creature.entry)).then_some(list)
}

fn list_exists(ctx: &ReducerContext, list_id: u32) -> bool {
    list_id == 0
        || ctx
            .db
            .game_creature_spell_list_slot()
            .by_list()
            .filter(&list_id)
            .next()
            .is_some()
}

pub(crate) fn validate_choices(ctx: &ReducerContext, choices: &[u32]) -> Result<(), String> {
    // Each weighted choice occupies a contiguous range of percentiles.
    for range in choices.chunk_by(|a, b| a == b) {
        let id = range[0];
        if !list_exists(ctx, id) {
            return Err(format!(
                "missing creature spell list {id}, import casts before creature-ai"
            ));
        }
    }
    Ok(())
}

/// CreatureAI::SetSpellsList replaces every slot even for the same list. The current
/// cast and the movement and melee switches belong to the creature and survive the change.
pub(crate) fn set_list(ctx: &ReducerContext, creature_guid: u64, list_id: u32) -> bool {
    let Some(creature) = ctx.db.game_world_entity().guid().find(creature_guid) else {
        return false;
    };
    if creature.is_player()
        || creature.dead
        || creature.has_character_owner()
        || !list_exists(ctx, list_id)
    {
        return false;
    }
    let states = ctx.db.game_creature_spell_list_state();
    if let Some(mut state) = states.creature_guid().find(creature_guid) {
        state.list_id = list_id;
        state.next_pass_ms = 0;
        state.slot_ready_ms.clear();
        states.creature_guid().update(state);
    } else {
        states.insert(CreatureSpellListState {
            creature_guid,
            list_id,
            next_pass_ms: 0,
            slot_ready_ms: Vec::new(),
            holds_position: false,
            victim_unreachable_ms: 0,
            cast_spell_id: 0,
            cast_ends_ms: 0,
        });
    }
    true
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

/// Spell::CheckCast and CheckPetCast check recovery for players and pets.
/// Scripts pace other creatures themselves, including ordinary owned summons.
pub(crate) fn uses_spell_cooldown(
    caster: &crate::WorldEntity,
    guardian: impl FnOnce() -> bool,
) -> bool {
    caster.is_player() || super::pet::is_pet(caster.guid, caster.owner_guid, guardian)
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

/// vmangos `CreatureAI::SetMeleeAttack`: whether the main ranged spell's hold turning on or off
/// stops (`Some(false)`) or resumes (`Some(true)`) the swings a script has left on.
pub(crate) fn melee_toggled(
    held_before: bool,
    held_after: bool,
    script_melee: bool,
) -> Option<bool> {
    (held_before != held_after && script_melee).then_some(!held_after)
}

impl CreatureSpellListState {
    pub(crate) fn failed_path(&self, now_ms: u64) -> bool {
        !self.holds_position
            && self.victim_unreachable_ms != 0
            && now_ms.saturating_sub(self.victim_unreachable_ms)
                <= lyracore_shared::creature_spell_list::PASS_INTERVAL_MS
    }
}

pub(crate) fn cant_path_to_victim(ctx: &ReducerContext, guid: u64) -> bool {
    use crate::game_melee_attack;
    let Some(fight) = ctx.db.game_melee_attack().attacker_guid().find(guid) else {
        return false;
    };
    fight.target_guid != 0
        && fight.rout_ends_ms == 0
        && ctx
            .db
            .game_creature_spell_list_state()
            .creature_guid()
            .find(guid)
            .is_some_and(|state| state.failed_path(crate::time::now_ms(ctx)))
}

pub(crate) fn note_victim_unreachable(ctx: &ReducerContext, creature_guid: u64) {
    let states = ctx.db.game_creature_spell_list_state();
    if let Some(mut state) = states.creature_guid().find(creature_guid) {
        state.victim_unreachable_ms = crate::time::now_ms(ctx);
        states.creature_guid().update(state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripted_creatures_ignore_recovery_but_players_and_pets_still_check_it() {
        use lyracore_shared::{constants::type_mask, guid};
        let mut caster = crate::WorldEntity::blank(guid::creature(42, 1), 0, 0, [0.0; 4]);
        caster.type_mask = type_mask::CREATURE;
        assert!(!uses_spell_cooldown(&caster, || unreachable!()));
        caster.owner_guid = 5;
        assert!(!uses_spell_cooldown(&caster, || false));
        assert!(uses_spell_cooldown(&caster, || true));
        caster.guid = guid::character_pet(5);
        assert!(uses_spell_cooldown(&caster, || unreachable!()));
        caster.guid = 5;
        caster.owner_guid = 0;
        caster.type_mask = type_mask::PLAYER;
        assert!(uses_spell_cooldown(&caster, || unreachable!()));
    }

    #[test]
    fn a_hold_change_stops_or_resumes_swings_a_script_left_on() {
        assert_eq!(melee_toggled(false, true, true), Some(false));
        assert_eq!(melee_toggled(true, false, true), Some(true));
        assert_eq!(melee_toggled(true, true, true), None);
        assert_eq!(melee_toggled(false, false, true), None);
        assert_eq!(
            melee_toggled(false, true, false),
            None,
            "a script stopped them"
        );
    }
}
