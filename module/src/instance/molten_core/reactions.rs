//! Molten Core ScriptedAI callbacks, vmangos d9173eca. Timed casts live in
//! creatures/cycle/spell_list/named/molten_core.rs.
use super::{boss, live_instance_for, MAP};
use crate::creatures::eventai::mobility::game_creature_ai_summon_origin;
use crate::creatures::spell_list::{self, game_creature_spell_list_state};
use crate::spell::{
    self, CreatureSpellCasterAdmission,
    CreatureSpellStartMode::{self, Direct, Triggered},
};
use crate::{game_world_entity, WorldEntity};
use spacetimedb::ReducerContext;

const GARR: u32 = 12057;
const FIRESWORN: u32 = 12099;
const ENRAGE_TRIGGER: u32 = 19515;
const ENRAGE: u32 = 19516;
const IMMUNITY: u32 = 21087;

pub(super) fn cast(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    id: u32,
    target: u64,
    mode: CreatureSpellStartMode,
) -> bool {
    spell::start_creature_spell(
        ctx,
        spell::CreatureSpellStart {
            caster_guid: unit.guid,
            caster_level: unit.level as u8,
            spell_id: id,
            mode,
            target: spell::CreatureSpellTarget::Unit(target),
            interrupt_previous: false,
            admission: if unit.dead {
                CreatureSpellCasterAdmission::DeadCreatureCallback
            } else {
                CreatureSpellCasterAdmission::Living
            },
        },
    )
    .is_ok()
}

pub(crate) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    match unit.entry {
        super::core_hound::ENTRY => crate::creatures::eventai::start_zone_combat(ctx, unit.guid),
        FIRESWORN if !spell::has_aura(ctx, unit.guid, 3391) => {
            cast(ctx, unit, 3391, unit.guid, Triggered);
        }
        GARR => {
            for add in ctx.db.game_world_entity().by_entry().filter(FIRESWORN) {
                if !add.dead
                    && add.map_id == MAP
                    && add.instance_id == unit.instance_id
                    && crate::world::distance_sq(ctx, unit, &add) <= 150.0 * 150.0
                    && !spell::has_aura(ctx, add.guid, 23487)
                {
                    cast(ctx, unit, 23487, add.guid, Triggered);
                }
            }
        }
        _ => {}
    }
}

fn garr_reaction(entry: u32, dead: bool, spell: u32) -> Option<u32> {
    (entry == GARR && !dead && spell == ENRAGE_TRIGGER).then_some(ENRAGE)
}

pub(crate) fn spell_hit(ctx: &ReducerContext, target: &WorldEntity, spell: u32) {
    if let Some(id) = garr_reaction(target.entry, target.dead, spell) {
        cast(ctx, target, id, target.guid, Triggered);
    }
}

pub(crate) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry != FIRESWORN || !crate::instance::run_is_live(ctx, death.instance_id, MAP) {
        return;
    }
    let units = ctx.db.game_world_entity();
    let Some(add) = units.guid().find(death.creature_guid) else {
        return;
    };
    if let Some(garr) = units
        .by_entry()
        .filter(GARR)
        .find(|unit| !unit.dead && unit.map_id == MAP && unit.instance_id == death.instance_id)
    {
        // SpellHit on Garr owns the stack, so a missed trigger grants none.
        cast(ctx, &add, ENRAGE_TRIGGER, garr.guid, Triggered);
    }
}

pub(crate) fn guard_died(ctx: &ReducerContext, domo: &WorldEntity) {
    let units = ctx.db.game_world_entity();
    let origins = ctx.db.game_creature_ai_summon_origin();
    let by_entry = units.by_entry();
    let guards: Vec<_> = [11663u32, 11664]
        .into_iter()
        .flat_map(|entry| by_entry.filter(entry))
        .filter(|unit| !unit.dead && unit.map_id == MAP && unit.instance_id == domo.instance_id)
        .filter(|guard| {
            origins
                .creature_guid()
                .find(guard.guid)
                .is_some_and(|row| row.summoner_guid == domo.guid)
        })
        .map(|guard| guard.guid)
        .collect();
    super::guard_count(ctx, domo, guards.len());
    guard_spells(
        &guards,
        |guard| spell::has_aura(ctx, guard, IMMUNITY),
        |guard, spell, mode| {
            cast(ctx, domo, spell, guard, mode);
        },
    );
    if let [last] = guards.as_slice() {
        crate::encounter::dungeons::dialogue::say_by_guid(ctx, domo.guid, 8545);
        cast(ctx, domo, 21090, *last, Triggered);
    }
}

fn guard_spells(
    guards: &[u64],
    immune: impl Fn(u64) -> bool,
    mut grant: impl FnMut(u64, u32, CreatureSpellStartMode),
) {
    for &guard in guards {
        grant(guard, 21086, Direct);
    }
    if guards.len() <= 4 {
        for &guard in guards {
            if !immune(guard) {
                grant(guard, IMMUNITY, Triggered);
            }
        }
    }
}

pub(crate) fn lava_spawn(ctx: &ReducerContext, summoner: u64, spawn: u64) {
    let units = ctx.db.game_world_entity();
    if !units
        .guid()
        .find(summoner)
        .is_some_and(|unit| unit.entry == 11668 && unit.map_id == MAP)
    {
        return;
    }
    if let Some(target) = attacker(ctx, summoner, false) {
        crate::combat::arm_creature_engagement(ctx, spawn, target.guid, true);
    }
}

pub(super) fn attacker(
    ctx: &ReducerContext,
    caster: u64,
    player_only: bool,
) -> Option<WorldEntity> {
    let units = ctx.db.game_world_entity();
    let mut attackers: Vec<_> = crate::threat::ranked(ctx, caster)
        .into_iter()
        .filter_map(|(guid, _)| units.guid().find(guid))
        .filter(|unit| {
            if player_only {
                unit.is_player()
            } else {
                !crate::combat::is_totem(ctx, unit)
            }
        })
        .collect();
    choose_attacker(&mut attackers, || ctx.random())
}

fn choose_attacker<T>(attackers: &mut Vec<T>, roll: impl FnOnce() -> u32) -> Option<T> {
    (!attackers.is_empty()).then(|| attackers.swap_remove(roll() as usize % attackers.len()))
}

pub(crate) fn gate(ctx: &ReducerContext, guid: u64) {
    let Some(target) = attacker(ctx, guid, true) else {
        return;
    };
    let Some(mut boss) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| !u.dead)
    else {
        return;
    };
    let at = crate::world::position(ctx, &target);
    crate::threat::scale_all_threat(
        ctx,
        crate::threat::ScaleAllThreat {
            creature_guid: guid,
            percent: -100,
        },
    );
    crate::creatures::leg::stop(ctx, &mut boss);
    boss.place(at.x, at.y, at.z, crate::world::MoveClock::Unchanged)
        .unexplored();
    boss.turn(at.orientation);
    let boss = boss.update(ctx);
    crate::creatures::leg::park_facing(ctx, &boss, at.orientation);
    let _ = crate::combat::apply_start_attack(ctx, guid, target.guid);
}

// DamageTaken tests current health before the hit. A spent Earthquake slot
// remains armed until combat stop deletes the engagement's timers.
fn attract_rager(ctx: &ReducerContext, unit: &WorldEntity) {
    let states = ctx.db.game_creature_spell_list_state();
    let now = crate::time::now_ms(ctx);
    let existing = states.creature_guid().find(unit.guid);
    if existing
        .as_ref()
        .is_some_and(|s| s.list_id != 0 || s.slot_ready_ms.get(2) != Some(&u64::MAX))
        || !cast(ctx, unit, 20544, unit.guid, Direct)
    {
        return;
    }
    // A burst can reach the threshold before the first UpdateAI.
    if existing.is_none() && !spell_list::set_list(ctx, unit.guid, 0) {
        return;
    }
    let Some(mut state) = states.creature_guid().find(unit.guid) else {
        return;
    };
    if existing.is_none() {
        state.slot_ready_ms = vec![now + 7000, now + 10000, u64::MAX];
    }
    arm_earthquake(&mut state.slot_ready_ms, &mut state.next_pass_ms, now);
    states.creature_guid().update(state);
}

pub(crate) fn arm_earthquake(slots: &mut [u64], next: &mut u64, now: u64) {
    if let Some(quake) = slots.get_mut(2).filter(|due| **due == u64::MAX) {
        *quake = now + 5000;
        *next = (*next).min(*quake);
    }
}

fn below_half(health: u32, max: u32, damage: u32) -> bool {
    u64::from(health.saturating_sub(damage)) * 2 < u64::from(max)
}

pub(crate) fn prevent_damage(ctx: &ReducerContext, unit: &mut WorldEntity, damage: u32) -> bool {
    if unit.map_id != MAP || unit.instance_id == 0 {
        return false;
    }
    if unit.entry == super::core_hound::ENTRY {
        return super::core_hound::prevent_damage(ctx, unit, damage);
    }
    if unit.entry == 11988 && u64::from(unit.health) * 10 < u64::from(unit.max_health) {
        attract_rager(ctx, unit);
        if let Some(fresh) = ctx.db.game_world_entity().guid().find(unit.guid) {
            *unit = fresh;
        }
    }
    if unit.entry != 11672
        || !below_half(unit.health, unit.max_health, damage)
        || live_instance_for(ctx, unit.instance_id, MAP)
            .is_none_or(|run| run.molten_core_progress & boss(11988) != 0)
    {
        return false;
    }
    if unit.target_guid == 0 || !cast(ctx, unit, 17683, unit.target_guid, Direct) {
        if let Some(mut fresh) = ctx.db.game_world_entity().guid().find(unit.guid) {
            fresh.health = fresh.max_health;
            fresh.update(ctx);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firelord_can_send_a_spawn_to_a_lower_ranked_attacker() {
        assert_eq!(choose_attacker(&mut vec![42, 71], || 3), Some(71));
        assert_eq!(choose_attacker::<u64>(&mut vec![], || panic!()), None);
    }

    #[test]
    fn majordomo_encourages_all_then_grants_missing_immunity_at_four() {
        let mut casts = Vec::new();
        guard_spells(
            &[1, 2, 3, 4, 5],
            |_| panic!(),
            |unit, spell, mode| casts.push((unit, spell, mode)),
        );
        assert_eq!(casts.len(), 5);
        assert!(casts
            .iter()
            .all(|&(_, spell, mode)| (spell, mode) == (21086, Direct)));
        casts.clear();
        guard_spells(
            &[1, 2, 3, 4],
            |unit| unit == 2,
            |unit, spell, mode| casts.push((unit, spell, mode)),
        );
        assert_eq!(
            &casts[4..],
            &[
                (1, 21087, Triggered),
                (3, 21087, Triggered),
                (4, 21087, Triggered)
            ]
        );
    }

    #[test]
    fn only_the_trigger_landing_on_living_garr_grants_a_stack() {
        assert_eq!(garr_reaction(12057, false, 19515), Some(19516));
        assert_eq!(garr_reaction(12057, true, 19515), None);
        assert_eq!(garr_reaction(12099, false, 19515), None);
        assert_eq!(garr_reaction(12057, false, 19516), None);
    }

    #[test]
    fn rager_checks_post_hit_health_strictly_including_overkill() {
        assert!(!below_half(70, 100, 20));
        assert!(below_half(70, 101, 20));
        assert!(below_half(70, 100, 71));
    }
}
