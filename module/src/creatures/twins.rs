//! Temple of Ahn'Qiraj, vmangos boss_twinemperors.cpp.
use crate::{game_world_entity, spell, world, WorldEntity};
use spacetimedb::ReducerContext;
use std::collections::HashMap;

const TEMPLE: u32 = 531;
const VEKNILASH: u32 = 15275;
const VEKLOR: u32 = 15276;
const SCARAB: u32 = 15316;
const SCORPION: u32 = 15317;
const MUTATE: u32 = 802;
const EXPLODE: u32 = 804;

fn brother(ctx: &ReducerContext, unit: &WorldEntity) -> Option<WorldEntity> {
    let entry = match unit.entry {
        VEKNILASH => VEKLOR,
        VEKLOR => VEKNILASH,
        _ => return None,
    };
    if unit.map_id != TEMPLE || unit.instance_id == 0 || unit.is_player() {
        return None;
    }
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(entry)
        .find(|other| {
            other.map_id == TEMPLE
                && other.instance_id == unit.instance_id
                && !other.dead
                && !other.is_player()
        })
}

#[derive(Clone, Copy)]
pub(crate) enum Change {
    Damage(u32),
    Heal(u32),
}

impl Change {
    fn mirrored(self, max: u32, health: u32, other_max: u32) -> u32 {
        // DamageTaken and HealedBy truncate after scaling in single precision.
        let scale = |amount: u32| (amount as f32 / max as f32 * other_max as f32) as u32;
        match self {
            Self::Damage(amount) => health.saturating_sub(scale(amount)),
            Self::Heal(amount) => health.saturating_add(scale(amount)).min(other_max),
        }
    }
}

// SetHealth does not generate another hit or heal. Periodic ticks must share
// the scheduler's pending pool when both brothers have effects due together.
pub(crate) fn mirror(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    change: Change,
    pending: Option<&mut HashMap<u64, u32>>,
) {
    if unit.dead || unit.max_health == 0 {
        return;
    }
    let Some(mut other) = brother(ctx, unit) else {
        return;
    };
    if let Some(pool) = pending {
        let health = pool.entry(other.guid).or_insert(other.health);
        *health = change.mirrored(unit.max_health, *health, other.max_health);
    } else {
        other.health = change.mirrored(unit.max_health, other.health, other.max_health);
        other.update(ctx);
    }
}

fn bug(unit: &WorldEntity) -> bool {
    matches!(unit.entry, SCARAB | SCORPION) && unit.map_id == TEMPLE && unit.instance_id != 0
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if !bug(unit) {
        return;
    }
    spell::shed_auras(ctx, spell::auras_on(ctx, unit.guid).collect());
    if let Some(mut fresh) = ctx.db.game_world_entity().guid().find(unit.guid) {
        fresh.faction_template = 7;
        fresh.update(ctx);
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if !matches!(death.entry, VEKNILASH | VEKLOR | SCARAB | SCORPION) {
        return;
    }
    let Some(unit) = ctx.db.game_world_entity().guid().find(death.creature_guid) else {
        return;
    };
    if let Some(other) = brother(ctx, &unit) {
        // JustDied finishes the pair even when fractional damage rounded down.
        crate::combat::kill_creature(
            ctx,
            other.guid,
            (death.killer_guid != 0).then_some(death.killer_guid),
        );
    } else {
        reset(ctx, &unit);
    }
}

fn activate(bug: &mut WorldEntity, spell_id: u32) {
    bug.faction_template = 14;
    if spell_id == MUTATE {
        bug.health = bug.max_health;
    }
}

pub(super) fn handle_bug(ctx: &ReducerContext, guid: u64, spell_id: u32) -> bool {
    let units = ctx.db.game_world_entity();
    let Some(boss) = units.guid().find(guid) else {
        return false;
    };
    if boss.map_id != TEMPLE
        || boss.instance_id == 0
        || boss.dead
        || !matches!(
            (boss.entry, spell_id),
            (VEKNILASH, MUTATE) | (VEKLOR, EXPLODE)
        )
    {
        return false;
    }
    // AllCreaturesMatchingOneEntryInRange uses horizontal distance.
    let at = world::position(ctx, &boss);
    let range = 20.0 + crate::combat::reach::bounding_radius(ctx, &boss);
    let mut bugs =
        crate::helpers::area_candidates(ctx, TEMPLE, boss.instance_id, at.x, at.y, range);
    bugs.retain(|b| {
        if !bug(b) || b.dead {
            return false;
        }
        let pos = world::position(ctx, b);
        let radius = range + crate::combat::reach::bounding_radius(ctx, b);
        (pos.x - at.x).powi(2) + (pos.y - at.y).powi(2) < radius * radius
            && !spell::has_aura(ctx, b.guid, MUTATE)
            && !spell::has_aura(ctx, b.guid, EXPLODE)
    });
    if bugs.is_empty() {
        return false;
    }
    bugs.sort_unstable_by_key(|b| b.guid);
    let target = &bugs[(ctx.random::<u32>() as usize) % bugs.len()];
    spell::cast::resolve::apply_script_auras(ctx, spell_id, target.guid, target, false);
    // Refill from the post-aura row so we keep any changes to maximum health.
    let Some(mut fresh) = units.guid().find(target.guid) else {
        return false;
    };
    activate(&mut fresh, spell_id);
    fresh.update(ctx);
    super::eventai::start_zone_combat(ctx, target.guid);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_scales_the_incoming_amount_then_clamps_at_the_brothers_limits() {
        assert_eq!(Change::Damage(11).mirrored(100, 20, 150), 4);
        assert_eq!(Change::Damage(11).mirrored(100, 10, 150), 0);
        assert_eq!(Change::Heal(11).mirrored(150, 20, 100), 27);
        assert_eq!(Change::Heal(11).mirrored(150, 99, 100), 100);
    }

    #[test]
    fn both_bugs_turn_hostile_but_only_mutation_refills_health() {
        for entry in [SCARAB, SCORPION] {
            let mut unit = WorldEntity::blank(1, TEMPLE, 1, [0.0; 4]);
            unit.entry = entry;
            unit.health = 10;
            unit.max_health = 400;
            assert!(bug(&unit));
            activate(&mut unit, EXPLODE);
            assert_eq!((unit.faction_template, unit.health), (14, 10));
            unit.faction_template = 7;
            activate(&mut unit, MUTATE);
            assert_eq!((unit.faction_template, unit.health), (14, 400));
            unit.instance_id = 0;
            assert!(!bug(&unit));
        }
    }
}
