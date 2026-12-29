//! vmangos go_mark_of_detonation, Eastern Plaguelands.
use crate::{game_world_entity, GameObject, SpellEffect, WorldEntity};
use lyracore_package_delta::{packed_creature_spawn_guid, packed_gameobject_spawn_guid};
use spacetimedb::ReducerContext;

const STRUCTURE: u32 = 12247;
const RANGE: f32 = 8.;

pub(crate) fn explosives(effect: &SpellEffect) -> bool {
    effect.spell_id == 19250 && effect.effect_index == 0
}

pub(crate) fn mark(ctx: &ReducerContext, caster: &WorldEntity) -> Option<GameObject> {
    crate::creatures::spell_focus_near(ctx, caster, 983, 10.)
        .filter(|object| object.template_entry == 177668)
}

// Each structure has its own ten consecutive summoned fire spawns.
fn fires(guid: u64) -> impl Iterator<Item = u64> {
    [
        (53157, 35947),
        (53168, 35936),
        (54270, 35903),
        (54271, 35892),
        (56689, 35958),
        (92232, 35881),
        (92254, 35925),
        (92262, 35914),
    ]
    .into_iter()
    .find(|&(spawn, _)| packed_creature_spawn_guid(STRUCTURE, spawn) == guid)
    .into_iter()
    .flat_map(|(_, first)| first..first + 10)
    .map(packed_gameobject_spawn_guid)
}

fn nearest(
    units: impl IntoIterator<Item = WorldEntity>,
    at: [f32; 3],
    position: impl Fn(&WorldEntity) -> crate::world::Position,
) -> Option<u64> {
    units
        .into_iter()
        .filter(|unit| unit.entry == STRUCTURE && !unit.dead && !unit.is_player())
        .filter_map(|unit| {
            let (x, y, z) = position(&unit).point();
            let d = (x - at[0]).powi(2) + (y - at[1]).powi(2) + (z - at[2]).powi(2);
            (d <= RANGE * RANGE).then_some((d, unit.guid))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
        .map(|(_, guid)| guid)
}

pub(crate) fn detonate(ctx: &ReducerContext, caster: u64) {
    let Some(object) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster)
        .filter(WorldEntity::is_player)
        .and_then(|player| mark(ctx, &player))
    else {
        return;
    };
    let map = (object.map_id, object.instance_id);
    let units = crate::helpers::entities_near(ctx, map.0, map.1, object.x, object.y, RANGE);
    let units = units.into_iter().map(std::rc::Rc::unwrap_or_clone);
    if let Some(guid) = nearest(units, [object.x, object.y, object.z], |unit| {
        crate::world::position(ctx, unit)
    }) {
        super::credit_kill(ctx, caster, STRUCTURE, guid);
        crate::combat::force_creature_death(ctx, guid);
        for fire in fires(guid) {
            let _ = crate::gameobject::summon_from_relay(ctx, map, fire, 180);
        }
    }
    crate::gameobject::deactivate_from_script(ctx, object, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_living_structure_lights_only_its_ten_fires() {
        let structure = |spawn, z, dead| {
            let mut unit = WorldEntity::blank(
                packed_creature_spawn_guid(STRUCTURE, spawn),
                0,
                0,
                [0., 0., z, 0.],
            );
            unit.entry = STRUCTURE;
            unit.dead = dead;
            unit
        };
        let guid = nearest(
            vec![
                structure(53157, 1., true),
                structure(54270, 8., false),
                structure(92262, 7., false),
            ],
            [0.; 3],
            crate::world::Position::stored,
        )
        .unwrap();
        assert_eq!(
            fires(guid).collect::<Vec<_>>(),
            (35914..=35923)
                .map(packed_gameobject_spawn_guid)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            nearest(
                vec![structure(53157, 8.1, false)],
                [0.; 3],
                crate::world::Position::stored
            ),
            None
        );
        assert_eq!(fires(0).count(), 0);
    }
}
