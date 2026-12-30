//! Spell and aura hooks from boss_nefarian.cpp and boss_golemagg.cpp.
use super::{auras_on, begin_cast, scripted_aura::cast, CastRequest, CreatureSpellCasterAdmission};
use crate::{game_world_entity, world, Aura, WorldEntity};
use lyracore_shared::constants::unit_flags;
use spacetimedb::{rand::Rng, ReducerContext};

fn shadow_flame(spell: u32, index: u8) -> Option<u32> {
    (spell == 22992 && index == 0).then_some(22986)
}

pub(super) fn execute(ctx: &ReducerContext, spell: u32, index: u8, caster: u64, target: u64) {
    if let Some(child) = shadow_flame(spell, index) {
        cast(ctx, caster, target, child, None);
    }
    if spell != 23414 || index != 0 {
        return;
    }
    let units = ctx.db.game_world_entity();
    let Some(boss) = units.guid().find(caster) else {
        return;
    };
    if !units.guid().find(target).is_some_and(|u| {
        u.is_player() && crate::helpers::in_same_partition(&u, boss.map_id, boss.instance_id)
    }) {
        return;
    }
    let at = world::position(ctx, &boss);
    let angle = ctx.rng().gen_range(0.0..std::f32::consts::TAU);
    let pose = rogue_position([at.x, at.y, at.z], angle, |from, to| {
        crate::vmap::collision_ray(ctx, boss.map_id, boss.instance_id, from, to)
    });
    let [x, y, _, o] = pose;
    let z = crate::terrain::snap_z(ctx, boss.map_id, boss.instance_id, x, y, at.z);
    let _ = world::teleport(ctx, target, boss.map_id, boss.instance_id, [x, y, z, o]);
}

fn rogue_position(
    [x, y, z]: [f32; 3],
    angle: f32,
    hit: impl FnOnce([f32; 3], [f32; 3]) -> Option<[f32; 3]>,
) -> [f32; 4] {
    let (sin, cos) = angle.sin_cos();
    let dist = hit([x, y, z + 1.0], [x + 5.0 * cos, y + 5.0 * sin, z + 1.0])
        .map_or(5.0, |p| ((p[0] - x).hypot(p[1] - y) - 1.0).clamp(0.0, 5.0));
    [
        x + dist * cos,
        y + dist * sin,
        z,
        angle - std::f32::consts::PI,
    ]
}

fn in_combat(dead: bool, flags: u32) -> bool {
    !dead && flags & unit_flags::IN_COMBAT != 0
}

pub(super) fn trust(ctx: &ReducerContext, aura: &Aura) {
    let units = ctx.db.game_world_entity();
    let Some(boss) = units
        .guid()
        .find(aura.caster_guid)
        .filter(|u| in_combat(u.dead, u.unit_flags))
    else {
        return;
    };
    for rager in units.by_entry().filter(11672u32) {
        if crate::helpers::in_same_partition(&rager, boss.map_id, boss.instance_id)
            && world::distance_sq(ctx, &rager, &boss) <= 30.0_f32.powi(2)
        {
            cast(ctx, boss.guid, rager.guid, 20553, Some(aura.spell_id));
        }
    }
}

fn eligible(unit: &WorldEntity, polymorphed: impl FnOnce() -> bool) -> bool {
    unit.is_player() && !unit.dead && !polymorphed()
}

pub(super) fn wild_magic(ctx: &ReducerContext, mage: &WorldEntity) {
    use crate::combat::reach::bounding_radius;
    let available =
        |u: &WorldEntity| eligible(u, || auras_on(ctx, u.guid).any(|a| a.spell_id == 23603));
    if !available(mage) {
        return;
    }
    let radius = 60.0 + bounding_radius(ctx, mage);
    let mut targets: Vec<_> = ctx
        .db
        .game_world_entity()
        .by_cell()
        .filter((mage.map_id, mage.instance_id))
        .filter(|u| {
            available(u)
                && world::distance_sq(ctx, mage, u) < (radius + bounding_radius(ctx, u)).powi(2)
        })
        .map(|u| u.guid)
        .collect();
    if targets.is_empty() {
        return;
    }
    targets.sort_unstable();
    let target = targets[ctx.rng().gen_range(0..targets.len())];
    super::interrupt_non_melee_spells(ctx, mage.guid, 0);
    let request = CastRequest::new(mage.guid, 23603, mage.level as u8, target);
    let _ = begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadow_flame_triggers_once_on_the_first_effect() {
        assert_eq!(shadow_flame(22992, 0), Some(22986));
        assert_eq!(shadow_flame(22992, 1), None);
        assert_eq!(shadow_flame(22986, 0), None);
    }

    #[test]
    fn paralyze_faces_the_boss_and_stops_short_of_obstructions() {
        let start = [2., 3., 4.];
        assert_eq!(
            rogue_position(start, 0., |_, _| None),
            [7., 3., 4., -std::f32::consts::PI]
        );
        assert_eq!(rogue_position(start, 0., |_, _| Some([5., 3., 5.]))[0], 4.);
    }

    #[test]
    fn golemagg_checks_trust_every_second_only_while_alive_in_combat() {
        assert_eq!(
            super::super::scripted_aura::period(20556, crate::spell::A_FLAG, 0),
            Some(1000)
        );
        assert!(in_combat(false, unit_flags::IN_COMBAT));
        assert!(!in_combat(true, unit_flags::IN_COMBAT));
        assert!(!in_combat(false, 0));
    }

    #[test]
    fn wild_magic_allows_the_mage_but_excludes_dead_or_polymorphed_players() {
        let mut mage = WorldEntity::blank(1, 469, 1, [0.; 4]);
        mage.type_mask = lyracore_shared::constants::type_mask::PLAYER_BIT;
        assert!(eligible(&mage, || false));
        assert!(!eligible(&mage, || true));
        mage.dead = true;
        assert!(!eligible(&mage, || false));
    }
}
