//! Ahn'Qiraj ScriptedAI callbacks, vmangos d9173eca, kalimdor/silithus.
//! Combat timers belong to the named rotation and end with its engagement.
use super::eventai::{mobility::SummonDespawn, movement::apply_relay_walking, RelayForcedMovement};
use super::spell_list::{self, game_creature_spell_list_state};
use super::{place_temporary_summon, SummonLocation};
use crate::spell::{
    self, CreatureSpellCasterAdmission,
    CreatureSpellStartMode::{self, Direct, Triggered},
};
use crate::{game_aura, game_world_entity, WorldEntity};
use spacetimedb::{log, ReducerContext};

const RUINS: u32 = 509;
const TEMPLE: u32 = 531;
const OSSIRIAN: u32 = 15339;
pub(super) const MOAM: u32 = 15340;
pub(super) const MANA_FIEND: u32 = 15527;
pub(super) const ENERGIZE: u32 = 25685;
pub(super) const STONE_MS: u64 = 90000;
const STRENGTH: u32 = 25176;
const MINDSLAYER: u32 = 15246;
const YAUJ: u32 = 15543;

pub(super) fn direct(ctx: &ReducerContext, unit: &WorldEntity, id: u32, target: u64) -> bool {
    !spell::is_non_melee_spell_casting(ctx, unit.guid)
        && spell::start_creature_spell(
            ctx,
            spell::CreatureSpellStart {
                caster_guid: unit.guid,
                caster_level: unit.level as u8,
                spell_id: id,
                mode: Direct,
                target: spell::CreatureSpellTarget::Unit(target),
                interrupt_previous: false,
                admission: spell::CreatureSpellCasterAdmission::Living,
            },
        )
        .is_ok()
}

pub(super) fn cast(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    spell_id: u32,
    target: u64,
    mode: CreatureSpellStartMode,
) {
    let _ = spell::start_creature_spell(
        ctx,
        spell::CreatureSpellStart {
            caster_guid: unit.guid,
            caster_level: unit.level as u8,
            spell_id,
            mode,
            target: spell::CreatureSpellTarget::Unit(target),
            interrupt_previous: spell_id == 26049,
            admission: if unit.dead {
                CreatureSpellCasterAdmission::DeadCreatureCallback
            } else {
                CreatureSpellCasterAdmission::Living
            },
        },
    );
}

/// ScriptedAI::DoResetThreat, then `addThreatDirectly` of 1000 to 2000 on an attacker picked
/// at random as `SelectAttackingTarget(ATTACKING_TARGET_RANDOM, 0)` picks it, totems excluded.
pub(crate) fn assign_random_threat(ctx: &ReducerContext, guid: u64) {
    let Some(caster) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let attackers: Vec<_> = crate::threat::ranked(ctx, guid)
        .into_iter()
        .filter_map(|(source, _)| ctx.db.game_world_entity().guid().find(source))
        .filter(|unit| !crate::combat::is_totem(ctx, unit))
        .collect();
    if attackers.is_empty() {
        return;
    }
    let target = &attackers[(ctx.random::<u32>() as usize) % attackers.len()];
    // Sartura checks VISIBLE_RANGE after selection. An out-of-range roll preserves threat.
    if caster.entry == 15516 {
        let radius = 166.0
            + crate::combat::reach::bounding_radius(ctx, &caster)
            + crate::combat::reach::bounding_radius(ctx, target);
        if crate::world::position(ctx, &caster).dist_sq(&crate::world::position(ctx, target))
            >= radius * radius
        {
            return;
        }
    }
    crate::threat::scale_all_threat(
        ctx,
        crate::threat::ScaleAllThreat {
            creature_guid: guid,
            percent: -100,
        },
    );
    let amount = 1000 + i64::from(ctx.random::<u32>() % 1001);
    crate::threat::credit_threat(ctx, guid, target.guid, amount);
}

pub(super) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.map_id != RUINS || unit.instance_id == 0 {
        return;
    }
    if unit.entry == 15428 {
        // OssirianTornadoAI casts both spells in its constructor, never on aggro.
        for id in [25160, 10092] {
            cast(ctx, unit, id, unit.guid, Direct);
        }
    } else {
        reset_boss_aura(ctx, unit, None);
    }
}

pub(super) fn moam(unit: &WorldEntity) -> bool {
    unit.entry == MOAM && unit.map_id == RUINS && unit.instance_id != 0 && !unit.dead
}

pub(super) fn reset_moam(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == MOAM {
        reset_boss_aura(ctx, unit, None);
    }
}

pub(super) fn reset_boss_aura(ctx: &ReducerContext, unit: &WorldEntity, aggro: Option<u64>) {
    if unit.map_id != RUINS {
        return;
    }
    match unit.entry {
        OSSIRIAN => cast(ctx, unit, STRENGTH, unit.guid, Direct),
        MOAM if moam(unit) => {
            if aggro.is_some() {
                super::eventai::start_zone_combat(ctx, unit.guid);
            }
            cast(ctx, unit, 23777, unit.guid, Triggered);
            if let Some(target) = aggro {
                crate::encounter::dungeons::dialogue::zone_emote(ctx, unit.guid, 11441, target);
            } else {
                let _ = super::eventai::mobility::remove_guardians(ctx, unit.guid, MANA_FIEND);
            }
        }
        _ => {}
    }
}

pub(super) fn fiend_summoned(ctx: &ReducerContext, owner: u64, guid: u64) {
    let units = ctx.db.game_world_entity();
    let Some(boss) = units.guid().find(owner).filter(moam) else {
        return;
    };
    if let Some(fiend) = units.guid().find(guid).filter(|f| {
        f.owner_guid == owner
            && f.entry == MANA_FIEND
            && !f.dead
            && f.map_id == RUINS
            && f.instance_id == boss.instance_id
    }) {
        cast(ctx, &fiend, 25680, guid, Triggered);
    }
}

// The engagement stores one deadline for the current phase, the pre-stun
// victim, then Trample, Double Attack and Drain Mana. Only those three pause.
pub(super) fn leave_stone(slots: &mut [u64], entered: u64, now: u64) -> Option<u64> {
    let [deadline, victim, attacks @ ..] = slots else {
        return None;
    };
    if *victim == 0 || attacks.len() != 3 {
        return None;
    }
    for due in attacks {
        *due += now.saturating_sub(entered);
    }
    *deadline = now + STONE_MS;
    Some(std::mem::take(victim))
}

pub(super) fn resume_moam(ctx: &ReducerContext, guid: u64, victim: u64) {
    spell::strip_spell_auras(ctx, guid, &[ENERGIZE]);
    // If the saved victim has gone, normal threat selection keeps its replacement.
    let _ = crate::combat::apply_start_attack(ctx, guid, victim);
}

pub(super) fn fiend_died(ctx: &ReducerContext, owner: &WorldEntity) {
    if !moam(owner)
        || !spell::has_aura(ctx, owner.guid, ENERGIZE)
        || super::guardian::has_guardian(ctx, owner.guid, MANA_FIEND)
    {
        return;
    }
    let states = ctx.db.game_creature_spell_list_state();
    let Some(mut state) = states
        .creature_guid()
        .find(owner.guid)
        .filter(|s| s.list_id == 0)
    else {
        return;
    };
    let now = crate::time::now_ms(ctx);
    if let Some(victim) = leave_stone(&mut state.slot_ready_ms, state.next_pass_ms, now) {
        state.next_pass_ms = now;
        states.creature_guid().update(state);
        resume_moam(ctx, owner.guid, victim);
    }
}

// A crystal can hit before the first UpdateAI. Preserve the other three
// countdowns on subsequent hits, even when Strength is already gone.
pub(super) fn weaken(slots: &mut Vec<u64>, now: u64) {
    if slots.len() != 4 {
        *slots = vec![now + 30000, u64::MAX, now + 25000, now + 20000];
    }
    slots[1] = now + 45000;
}

pub(super) fn spell_hit(ctx: &ReducerContext, unit: &WorldEntity, spell_id: u32) {
    if unit.entry != OSSIRIAN
        || unit.map_id != RUINS
        || unit.instance_id == 0
        || unit.dead
        || !matches!(spell_id, 25177 | 25178 | 25180 | 25181 | 25183)
    {
        return;
    }
    let auras = ctx
        .db
        .game_aura()
        .by_target()
        .filter(&unit.guid)
        .filter(|a| a.spell_id == STRENGTH)
        .collect();
    spell::shed_auras(ctx, auras);
    let states = ctx.db.game_creature_spell_list_state();
    let mut state = states.creature_guid().find(unit.guid);
    if state.is_none() {
        if !spell_list::set_list(ctx, unit.guid, 0) {
            return;
        }
        state = states.creature_guid().find(unit.guid);
    } else if state
        .as_ref()
        .is_some_and(|s| s.list_id != 0 || s.slot_ready_ms.is_empty())
    {
        return;
    }
    if let Some(mut state) = state {
        let now = crate::time::now_ms(ctx);
        weaken(&mut state.slot_ready_ms, now);
        state.next_pass_ms = state.next_pass_ms.min(now + 45000);
        states.creature_guid().update(state);
    }
}

fn death_spell(entry: u32) -> Option<(u32, u32, CreatureSpellStartMode)> {
    Some(match entry {
        15333 => (RUINS, 17742, Direct),   // Cloud of Disease
        MOAM => (RUINS, 27631, Triggered), // Obsidian
        MINDSLAYER => (TEMPLE, 26049, Triggered),
        15511 => (TEMPLE, 25786, Triggered), // Kri's Toxic Vapors
        15544 => (TEMPLE, 25790, Triggered), // Vem's Vengeance
        _ => return None,
    })
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    let reaction = death_spell(death.entry);
    let map = match reaction {
        Some((map, ..)) => map,
        None if death.entry == YAUJ => TEMPLE,
        None => return,
    };
    if !crate::instance::run_is_live(ctx, death.instance_id, map) {
        return;
    }
    let units = ctx.db.game_world_entity();
    let Some(unit) = units.guid().find(death.creature_guid) else {
        return;
    };
    let Some((_, id, mode)) = reaction else {
        brood(ctx, &unit);
        return;
    };
    // Mana Burn uses every living player in the run, including non-mana
    // users outside the threat list.
    let target = if unit.entry == MINDSLAYER {
        let at = crate::world::position(ctx, &unit);
        let radius = crate::combat::reach::bounding_radius(ctx, &unit);
        let Some(player) = units
            .by_cell()
            .filter((map, unit.instance_id))
            .filter(|p| p.is_player() && !p.dead)
            .map(|p| {
                let distance = at.dist_sq(&crate::world::position(ctx, &p)).sqrt()
                    - radius
                    - crate::combat::reach::bounding_radius(ctx, &p);
                (distance.max(0.0), p.guid)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
        else {
            return;
        };
        player.1
    } else {
        unit.guid
    };
    cast(ctx, &unit, id, target, mode);
}

// Bound retries so obstructed terrain cannot hang the reducer.
fn brood_locations(
    mut candidate: impl FnMut() -> Option<(f32, f32, f32)>,
    mut visible: impl FnMut((f32, f32, f32)) -> bool,
) -> impl Iterator<Item = SummonLocation> {
    (0..100)
        .filter_map(move |_| candidate())
        .filter(move |&point| visible(point))
        .take(10)
        .map(|(x, y, z)| SummonLocation {
            x,
            y,
            z,
            orientation: 0.,
            lifetime_ms: 10000,
            despawn: SummonDespawn::TimedOutOfCombat,
        })
}

fn brood(ctx: &ReducerContext, unit: &WorldEntity) {
    let at = crate::world::position(ctx, unit);
    let positions = brood_locations(
        || {
            let (x, y) = super::ai::wander_point(at.x, at.y, ctx.random(), ctx.random(), 40.0);
            if crate::nav::walkable(ctx, TEMPLE, x, y) == Some(false) {
                return None;
            }
            let z = crate::terrain::snap_z(ctx, TEMPLE, unit.instance_id, x, y, at.z);
            Some((x, y, z))
        },
        |point| crate::nav::has_los(ctx, TEMPLE, unit.instance_id, (-8590., 2138., 0.), point),
    );
    for location in positions {
        if let Err(error) = place_temporary_summon(ctx, unit, 15621, location) {
            log::warn!("Yauj {} could not summon brood: {error}", unit.guid);
            return;
        }
    }
}

fn larva_location(second: bool) -> SummonLocation {
    let (x, y, z) = if second {
        (-9659.253, 1530.8766, 22.336987)
    } else {
        (-9700.2, 1567.9808, 23.901463)
    };
    SummonLocation {
        x,
        y,
        z,
        orientation: 0.,
        lifetime_ms: 15000,
        despawn: SummonDespawn::Timed,
    }
}

pub(super) fn paralyzed(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.map_id != RUINS || unit.instance_id == 0 || unit.entry != 15369 {
        return;
    }
    let location = larva_location(ctx.random::<u32>() & 1 != 0);
    if let Err(error) = place_temporary_summon(ctx, unit, 15555, location)
        .and_then(|guid| apply_relay_walking(ctx, guid, RelayForcedMovement::Walk))
    {
        log::warn!("Ayamiss {} could not start larva: {error}", unit.guid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn death_callbacks_use_the_source_cast_mode_and_raid() {
        assert_eq!(death_spell(15333), Some((509, 17742, Direct)));
        assert_eq!(death_spell(15340), Some((509, 27631, Triggered)));
        assert_eq!(death_spell(15246), Some((531, 26049, Triggered)));
        assert_eq!(death_spell(15511), Some((531, 25786, Triggered)));
        assert_eq!(death_spell(15544), Some((531, 25790, Triggered)));
        assert_eq!(death_spell(15543), None);
    }

    #[test]
    fn yauj_replaces_obstructed_points_until_ten_brood_can_spawn() {
        let mut x = 0;
        let brood: Vec<_> = brood_locations(
            || {
                x += 1;
                Some((x as f32, 1., 0.))
            },
            |point| point.0 > 3.,
        )
        .collect();
        assert_eq!(brood.len(), 10);
        assert_eq!(x, 13);
        for location in brood {
            assert_eq!(location.despawn, SummonDespawn::TimedOutOfCombat);
            assert_eq!(location.lifetime_ms, 10000);
        }
        assert_eq!(brood_locations(|| None, |_| true).count(), 0);
    }

    #[test]
    fn both_larva_positions_have_a_fixed_lifetime_even_in_combat() {
        let first = larva_location(false);
        let second = larva_location(true);
        assert!(first.x < second.x && first.y > second.y);
        for point in [first, second] {
            assert_eq!(point.despawn, SummonDespawn::Timed);
            assert_eq!(point.lifetime_ms, 15000);
        }
    }
}
