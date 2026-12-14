//! scourge_invasion.cpp. These passive helpers have no database EventAI rules.
//! Use their per-life AI phase for the zap count or the selected camp type.
use super::{mobility, relay, SummonLocation};
use crate::{game_creature_ai_state, game_creature_spawn, game_world_entity, spell, WorldEntity};
use spacetimedb::{rand::Rng, ReducerContext};

const SHARD: u32 = 16136;
const DAMAGED: u32 = 16172;
const HEALTH: u32 = 16421;
const NECROPOLIS: u32 = 16401;
const CAMP_DEATH: u32 = 28351;
const DESPAWN: u32 = 28349;
const ZAP: u32 = 28386;

pub(crate) fn nearby(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    entry: u32,
    radius_yd: u32,
) -> Vec<u64> {
    relay::creatures_in_range(
        ctx,
        unit.map_id,
        unit.instance_id,
        relay::SearchCenter::unit(ctx, unit),
        relay::RelayNearby { entry, radius_yd },
    )
}

fn hide_objects(ctx: &ReducerContext, unit: &WorldEntity, entries: &[u32], radius_yd: u32) {
    for &entry in entries {
        for guid in relay::objects_in_range(
            ctx,
            (unit.map_id, unit.instance_id),
            relay::SearchCenter::unit(ctx, unit),
            relay::RelayNearby { entry, radius_yd },
        ) {
            crate::gameobject::show_for_events(ctx, guid, false);
        }
    }
}

pub(crate) fn death_cast(ctx: &ReducerContext, unit: &WorldEntity, id: u32, target: u64) {
    let _ = spell::start_creature_spell(
        ctx,
        spell::CreatureSpellStart {
            caster_guid: unit.guid,
            caster_level: unit.level as u8,
            spell_id: id,
            mode: spell::CreatureSpellStartMode::Triggered,
            target: spell::CreatureSpellTarget::Unit(target),
            interrupt_previous: false,
            admission: spell::CreatureSpellCasterAdmission::DeadCreatureCallback,
        },
    );
}

fn phase(ctx: &ReducerContext, guid: u64) -> u8 {
    ctx.db
        .game_creature_ai_state()
        .creature_guid()
        .find(guid)
        .map_or(0, |row| row.phase)
}

fn camp(ctx: &ReducerContext, unit: &WorldEntity, inherited: u8) {
    let kind = if (1..=3).contains(&inherited) {
        inherited
    } else {
        ctx.rng().gen_range(1..=3)
    };
    mobility::change_state(ctx, unit.guid, |row| row.phase = kind);
    let _ = spell::cast_triggered(
        ctx,
        unit.guid,
        28196 + u32::from(kind),
        unit.level as u8,
        unit.guid,
    );
}

fn replace_shard(ctx: &ReducerContext, unit: &WorldEntity) {
    let at = crate::world::position(ctx, unit);
    let location = SummonLocation {
        x: at.x,
        y: at.y,
        z: at.z,
        orientation: unit.orientation,
        lifetime_ms: 0,
        despawn: mobility::SummonDespawn::WithCorpse,
    };
    let Ok(guid) = mobility::place_temporary_summon(ctx, unit, DAMAGED, location) else {
        return;
    };
    if let Some(shard) = ctx.db.game_world_entity().guid().find(guid) {
        camp(ctx, &shard, phase(ctx, unit.guid));
        crate::creatures::despawn_creature_entity(ctx, unit.guid);
    }
}

fn death_spell(entry: u32) -> Option<u32> {
    match entry {
        16143 => Some(28056),
        16383 => Some(28323),
        _ => None,
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    let id = death_spell(death.entry);
    if id.is_none()
        && !matches!(
            death.entry,
            SHARD | DAMAGED | HEALTH | 16230 | 16382 | 16394
        )
    {
        return;
    }
    let Some(unit) = ctx.db.game_world_entity().guid().find(death.creature_guid) else {
        return;
    };
    if let Some(id) = id {
        death_cast(ctx, &unit, id, unit.guid);
        return;
    }
    match death.entry {
        16382 | 16394 => crate::game_events::scourge::cities::died(ctx, &unit),
        HEALTH => {
            if let Some(spawn) = ctx.db.game_creature_spawn().guid().find(unit.guid) {
                crate::game_events::scourge::necropolis_destroyed(
                    ctx,
                    crate::creatures::source_of(&spawn),
                );
            }
            if let Some(&target) = nearby(ctx, &unit, NECROPOLIS, 5).first() {
                death_cast(ctx, &unit, DESPAWN, target);
            }
        }
        16230 => {
            camp_events::stop_channel(ctx, unit.guid);
            if let Some(shard) = nearby(ctx, &unit, DAMAGED, 15)
                .first()
                .and_then(|&guid| ctx.db.game_world_entity().guid().find(guid))
            {
                let _ =
                    spell::cast_triggered(ctx, shard.guid, 28041, shard.level as u8, shard.guid);
                spell::strip_spell_auras(ctx, shard.guid, &[28078]);
                camp_events::stop_channel(ctx, shard.guid);
            }
            hide_objects(ctx, &unit, &[181142], 1);
        }
        SHARD => replace_shard(ctx, &unit),
        DAMAGED => {
            death_cast(ctx, &unit, 28681, unit.guid);
            if let Some(&relay) = nearby(ctx, &unit, 16386, 200).first() {
                death_cast(ctx, &unit, CAMP_DEATH, relay);
            }
            for (entry, radius) in [(16230, 10), (16356, 60)] {
                for guid in nearby(ctx, &unit, entry, radius) {
                    crate::creatures::despawn_creature_entity(ctx, guid);
                }
            }
            hide_objects(
                ctx,
                &unit,
                &[
                    181136, 181173, 181174, 181191, 181192, 181193, 181194, 181142,
                ],
                60,
            );
        }
        _ => unreachable!(),
    }
}

fn next_zap(previous: u8) -> u8 {
    previous.saturating_add(1).min(3)
}

pub(super) fn hit(ctx: &ReducerContext, unit: &WorldEntity, caster: u64, id: u32) {
    if unit.is_player() || unit.dead {
        return;
    }
    let guid = unit.guid;
    let cast = |spell_id| spell::cast_triggered(ctx, guid, spell_id, unit.level as u8, guid);
    match (unit.entry, id) {
        (HEALTH, CAMP_DEATH) => {
            let _ = cast(ZAP);
        }
        (HEALTH, ZAP) => {
            let count = next_zap(phase(ctx, guid));
            if count == 3 {
                crate::combat::force_creature_death(ctx, guid);
            } else {
                mobility::change_state(ctx, guid, |row| row.phase = count);
            }
        }
        (NECROPOLIS, DESPAWN)
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(caster)
                .is_some_and(|c| !c.is_player() && c.entry == HEALTH) =>
        {
            hide_objects(ctx, unit, &[181154, 181373, 181374, 181215, 181223], 5);
            crate::creatures::despawn_creature_entity(ctx, guid);
            crate::creatures::despawn_creature_entity(ctx, caster);
        }
        (SHARD | DAMAGED, 28056) => {
            let Some(mut shard) = ctx.db.game_world_entity().guid().find(guid) else {
                return;
            };
            shard.health = shard.health.saturating_sub(shard.max_health / 4);
            if shard.health == 0 {
                crate::combat::force_creature_death(ctx, guid);
            } else {
                shard.update(ctx);
            }
        }
        (SHARD | DAMAGED, 28326) => {
            let _ = cast(28449);
        }
        (SHARD, 28449) if phase(ctx, guid) == 0 => {
            let _ = cast(28201);
        }
        (SHARD | DAMAGED, 28201) => {
            let fresh = unit.entry == SHARD && phase(ctx, guid) == 0;
            camp(ctx, unit, 0);
            if fresh {
                camp_events::start(ctx, unit);
            }
        }
        (SHARD | DAMAGED, 28203) => camp_events::found(ctx, unit, caster),
        (16143 | 16383, 17680) => {
            let _ = mobility::force_despawn(ctx, guid, 3000);
        }
        _ => (),
    }
}

// Spell 28344 has one summon effect. A circle has no Unit caster.
pub(crate) fn circle(ctx: &ReducerContext, object: &crate::GameObject, shown: bool) {
    let (x, y, z) = (object.x, object.y, object.z);
    for unit in crate::helpers::area_candidates(ctx, object.map_id, object.instance_id, x, y, 1.) {
        if !unit.is_player()
            && !unit.dead
            && matches!(unit.entry, SHARD | DAMAGED)
            && (unit.x - x).powi(2) + (unit.y - y).powi(2) + (unit.z - z).powi(2) <= 1.
        {
            if shown {
                return;
            }
            crate::creatures::despawn_creature_entity(ctx, unit.guid);
        }
    }
    if shown {
        let _ = mobility::place_object_summon(
            ctx,
            object,
            SHARD,
            SummonLocation {
                x,
                y,
                z,
                orientation: object.orientation,
                lifetime_ms: 0,
                despawn: mobility::SummonDespawn::WithCorpse,
            },
        );
    }
}

pub(crate) mod camp_events;
pub(super) use camp_events::{created, disrupt};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_camps_destroy_one_necropolis_and_only_bound_minions_cast_on_death() {
        assert_eq!([0, 1, 2, 3].map(next_zap), [1, 2, 3, 3]);
        assert_eq!(death_spell(16143), Some(28056));
        assert_eq!(death_spell(16383), Some(28323));
        for entry in [16141, 16298, 16299, 16379, 16380, 14697] {
            assert_eq!(death_spell(entry), None);
        }
    }
}
