//! Encounter scripts that select or change an attacker on a creature's threat list.
use spacetimedb::{log, ReducerContext};

use super::{caster_roll, trigger_self, CastRequest};
use crate::spell::cast::{begin_cast, cast_triggered, CreatureSpellCasterAdmission};
use crate::{game_melee_attack, game_threat, game_world_entity, WorldEntity};

// Arcane Vacuum triggers 21150 without a destination. EffectTeleUnitsFaceCaster
// places the player at the caster's close point, facing back toward Azuregos.
pub(super) fn arcane_vacuum(ctx: &ReducerContext, caster: u64, target: u64, radius: f32) {
    let units = ctx.db.game_world_entity();
    let (Some(source), Some(unit)) = (units.guid().find(caster), units.guid().find(target)) else {
        return;
    };
    if !unit.is_player()
        || crate::taxi::is_in_flight(ctx, target)
        || !crate::helpers::in_same_partition(&unit, source.map_id, source.instance_id)
    {
        return;
    }
    let at = crate::world::position(ctx, &source);
    let distance = radius
        + crate::combat::reach::bounding_radius(ctx, &source)
        + crate::combat::reach::bounding_radius(ctx, &unit);
    let x = at.x + distance * at.orientation.cos();
    let y = at.y + distance * at.orientation.sin();
    let z = crate::terrain::snap_z(ctx, unit.map_id, unit.instance_id, x, y, at.z);
    let facing = (at.orientation + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU);
    if let Err(err) = crate::world::leap(
        ctx,
        target,
        unit.map_id,
        unit.instance_id,
        [x, y, z, facing],
    ) {
        log::info!("Arcane Vacuum could not summon {target}: {err}");
    }
}

pub(super) fn victim(ctx: &ReducerContext, caster: u64) -> Option<u64> {
    ctx.db
        .game_melee_attack()
        .attacker_guid()
        .find(caster)
        .map(|attack| attack.target_guid)
}

pub(super) fn random_attacker(ctx: &ReducerContext, caster: u64, pool: u64) -> Option<u64> {
    // Creature::SelectAttackingTarget defaults to SELECT_FLAG_NO_TOTEM.
    let candidates: Vec<_> = crate::threat::ranked(ctx, pool)
        .into_iter()
        .filter_map(|(guid, _)| ctx.db.game_world_entity().guid().find(guid))
        .filter(|unit| !crate::combat::is_totem(ctx, unit))
        .map(|unit| unit.guid)
        .collect();
    let last = candidates.len().checked_sub(1)?;
    Some(candidates[caster_roll(ctx, caster, last as u32) as usize])
}

pub(super) fn attack(ctx: &ReducerContext, caster: u64, selected: Option<u64>) {
    let units = ctx.db.game_world_entity();
    let Some(unit) = units.guid().find(caster).filter(|u| !u.is_player()) else {
        return;
    };
    let target = if let Some(target) = selected {
        // Dream Fog already picked its single target in the area pass.
        target
    } else {
        // Random Aggro lets a newly summoned guardian draw from its creature owner.
        let owner =
            crate::spell::charm::held(ctx, caster).map_or(unit.owner_guid, |c| c.charmer_guid);
        let pool = (owner != 0)
            .then(|| units.guid().find(owner))
            .flatten()
            .filter(|u| {
                !u.is_player()
                    && crate::helpers::in_same_partition(u, unit.map_id, unit.instance_id)
            })
            .map_or(caster, |u| u.guid);
        let Some(target) = random_attacker(ctx, caster, pool) else {
            return;
        };
        crate::threat::add_threat(ctx, caster, target, 100);
        target
    };
    if crate::combat::apply_start_attack(ctx, caster, target).is_ok() {
        crate::threat::engage_without_threat(ctx, caster, target);
    }
}

// Snapshot before the first charm alters the threat list. The victim is always included,
// even if it is a pet or the only player. Each pair of casts precedes the next random draw.
fn chain_targets(
    mut players: Vec<u64>,
    victim: Option<u64>,
    mut roll: impl FnMut(u32) -> u32,
    mut cast: impl FnMut(u64),
) {
    let mut remaining = players.len().min(5).saturating_sub(1);
    if let Some(tank) = victim {
        players.retain(|&guid| guid != tank);
        remaining = remaining.saturating_sub(1);
        cast(tank);
    }
    for _ in 0..remaining {
        let index = roll(players.len() as u32 - 1);
        cast(players.remove(index as usize));
    }
}

pub(super) fn chains(ctx: &ReducerContext, caster: u64, level: u8) {
    let players = crate::threat::ranked(ctx, caster)
        .into_iter()
        .filter_map(|(guid, _)| ctx.db.game_world_entity().guid().find(guid))
        .filter(WorldEntity::is_player)
        .map(|player| player.guid)
        .collect();
    chain_targets(
        players,
        victim(ctx, caster),
        |max| caster_roll(ctx, caster, max),
        |target| {
            trigger_self(ctx, target, 28409);
            if let Err(err) = cast_triggered(ctx, caster, 28410, level, target) {
                log::info!("Chains of Kel'Thuzad could not charm {target}: {err}");
            }
        },
    );
}

fn tesla_shocks(has_victim: bool, distance_sq: f32, radii: f32) -> bool {
    has_victim && distance_sq >= (60.0 + radii).powi(2)
}

pub(super) fn tesla(ctx: &ReducerContext, caster: u64, target: u64, aura: u32, chain: u32) {
    let units = ctx.db.game_world_entity();
    let Some(coil) = units
        .guid()
        .find(target)
        .filter(|u| !u.is_player() && u.guid != caster)
    else {
        return;
    };
    let Some(boss) = units.guid().find(caster) else {
        return;
    };
    let radii = crate::combat::reach::bounding_radius(ctx, &boss)
        + crate::combat::reach::bounding_radius(ctx, &coil);
    let request = if tesla_shocks(
        victim(ctx, caster).is_some(),
        crate::world::distance_sq(ctx, &boss, &coil),
        radii,
    ) {
        let Some(attacker) = random_attacker(ctx, caster, caster) else {
            return;
        };
        CastRequest::new(target, 28099, coil.level as u8, attacker)
    } else {
        let removed = crate::spell::auras_on(ctx, target)
            .filter(|a| a.spell_id == aura)
            .collect();
        crate::spell::shed_auras(ctx, removed);
        // CombatStop is a no-op out of combat, but DeleteThreatList still runs.
        if !coil.in_combat() {
            ctx.db.game_threat().by_creature().delete(target);
        }
        crate::combat::engage::script_combat_stop(ctx, &coil);
        CastRequest::new(target, chain, coil.level as u8, caster)
    };
    if let Err(err) = begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living) {
        log::info!(
            "Tesla coil {target} could not start {}: {err:?}",
            request.spell_id
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chains_cast_on_the_victim_first_and_leave_one_player_free() {
        let select = |players: Vec<u64>, victim| {
            let mut selected = Vec::new();
            chain_targets(players, victim, |max| max, |guid| selected.push(guid));
            selected
        };
        assert_eq!(select(vec![1], Some(1)), [1]);
        assert!(select(vec![1], None).is_empty());
        assert_eq!(select(vec![1, 2, 3], Some(2)), [2, 3]);
        assert_eq!(select(vec![1, 2, 3], None), [3, 2]);
        assert_eq!(select(vec![1, 2, 3, 4, 5, 6], Some(4)), [4, 6, 5, 3]);
        assert_eq!(select(vec![1, 2, 3, 4, 5], Some(9)), [9, 5, 4, 3]);
    }

    #[test]
    fn tesla_shock_requires_a_victim_and_includes_both_bounding_radii() {
        assert!(!tesla_shocks(false, 10000.0, 2.0));
        assert!(!tesla_shocks(true, 61.0 * 61.0, 2.0));
        assert!(tesla_shocks(true, 62.0 * 62.0, 2.0));
    }
}
