//! Named movement, summons, linked respawns and spawn equipment.
use super::{
    argelmach, eventai::mobility::SummonDespawn, leg::ScriptedMove, place_temporary_summon,
    SummonLocation,
};
use spacetimedb::{rand::Rng, ReducerContext};

/// npc_golem_lord_argelmachAI::Aggro pushes point zero over the combat chase.
pub(super) const ARGELMACH_MOVE: ScriptedMove = ScriptedMove {
    to: (846.801, 16.2806, -53.6395),
    run: true,
    travel_ms: 0,
    pathfinding: false,
    inform_point: Some(0),
};

pub(super) fn approaching_protectors(entry: u32, point: Option<u32>) -> bool {
    entry == argelmach::ENTRY && point == ARGELMACH_MOVE.inform_point
}

#[test]
fn argelmach_resumes_pursuit_only_after_the_aggro_point_lands() {
    let movement = ARGELMACH_MOVE;
    assert_eq!(movement.to, (846.801, 16.2806, -53.6395));
    assert_eq!(movement.inform_point, Some(0));
    assert!(approaching_protectors(8983, movement.inform_point));
    assert!(!approaching_protectors(8983, None));
    assert!(!approaching_protectors(8906, movement.inform_point));
}

// boss_dathrohan_balnazzarAI::JustDied. The seven packs beyond the first
// have identical offsets from the front left post.
fn skeletons(mut guardian: impl FnMut() -> bool) -> impl Iterator<Item = (u32, SummonLocation)> {
    let first = [
        (3444.156, -3090.626, 135.002, 2.24),
        (3449.123, -3087.009, 135.002, 2.24),
        (3446.246, -3093.466, 135.002, 2.24),
        (3451.16, -3089.904, 135.002, 2.24),
    ];
    let packs = [
        (3457.995, -3080.916, 135.002),
        (3479.995, -3062.916, 135.002),
        (3501.995, -3074.916, 134.997),
        (3530.995, -3053.916, 134.997),
        (3559.995, -3065.916, 134.997),
        (3591.995, -3085.916, 135.664),
        (3624.995, -3091.916, 134.122),
    ];
    let rest = packs.into_iter().flat_map(|(x, y, z)| {
        [(0., 0.), (-3.693, 4.586), (2.98, 2.015), (-0.657, 6.937)]
            .into_iter()
            .map(move |(dx, dy)| (x + dx, y + dy, z, 3.784))
    });
    first
        .into_iter()
        .chain(rest)
        .map(move |(x, y, z, orientation)| {
            let entry = if guardian() { 10390 } else { 10391 };
            let at = SummonLocation {
                x,
                y,
                z,
                orientation,
                lifetime_ms: 3_600_000,
                despawn: SummonDespawn::WithCorpse,
            };
            (entry, at)
        })
}

pub(super) fn summon_skeletons(ctx: &ReducerContext, boss: &crate::WorldEntity) {
    for (entry, at) in skeletons(|| ctx.rng().gen_range(0..2) == 1) {
        if let Err(error) = place_temporary_summon(ctx, boss, entry, at) {
            spacetimedb::log::warn!("Dathrohan summon {entry}: {error}");
        }
    }
}

#[test]
fn each_of_the_eight_skeletal_packs_rolls_four_independent_summons() {
    let mut rolls = (0..32).map(|i| i % 3 == 0);
    let wave: Vec<_> = skeletons(|| rolls.next().unwrap()).collect();
    assert_eq!(wave.len(), 32);
    for (i, (entry, at)) in wave.iter().enumerate() {
        assert_eq!(*entry, if i % 3 == 0 { 10390 } else { 10391 });
        assert_eq!(at.despawn, SummonDespawn::WithCorpse);
        assert_eq!(at.orientation, if i < 4 { 2.24 } else { 3.784 });
        assert!(wave[..i].iter().all(|(_, p)| (p.x, p.y) != (at.x, at.y)));
    }
    assert_eq!(wave[0].1.x, 3444.156);
    assert!((wave[31].1.y + 3084.979).abs() < 0.001);
}

// The four creature_linking rows for Angerforge have 0x407. Both directions
// of aggro and the spawn dependency are imported separately. On evade the
// remaining 0x04 brings back his dead guards, never the summoned reinforcements.
fn reservist(source: u64) -> bool {
    use lyracore_package_delta::packed_creature_spawn_guid;
    [45955, 45956, 45958, 45959]
        .into_iter()
        .any(|id| source == packed_creature_spawn_guid(8901, id))
}

pub(super) fn returning_guards(ctx: &ReducerContext, master: u64) -> Vec<u64> {
    use super::linking::game_creature_aggro_link;
    if master != lyracore_package_delta::packed_creature_spawn_guid(9033, 45954) {
        return Vec::new();
    }
    ctx.db
        .game_creature_aggro_link()
        .by_master()
        .filter(master)
        .map(|link| link.source_guid)
        .filter(|&source| reservist(source))
        .collect()
}

#[test]
fn only_angerforges_four_linked_reservists_return_on_evade() {
    use lyracore_package_delta::packed_creature_spawn_guid as guid;
    let guards: Vec<_> = (45954..=45960)
        .filter(|&id| reservist(guid(8901, id)))
        .collect();
    assert_eq!(guards, [45955, 45956, 45958, 45959]);
    assert!(!reservist(guid(9033, 45955)));
}

#[test]
fn doomrel_resolves_vilerel_in_his_own_tomb() {
    use crate::WorldEntity;
    use lyracore_shared::guid::creature;
    let doomrel = WorldEntity::blank(creature(9039, 1), 230, 7, [0.; 4]);
    let target = super::cycle::instance_creature(&doomrel, 16, |entry| {
        assert_eq!(entry, 9036);
        [7, 8]
            .map(|run| WorldEntity::blank(creature(entry, run as u32), 230, run, [0.; 4]))
            .into_iter()
    });
    assert_eq!(target, Some(creature(9036, 7)));
}

#[test]
fn lakotas_bandits_do_not_inherit_a_scripted_spell_rotation_at_low_health() {
    use super::cycle::spell_list::named::Named;
    for health in [100, 15, 14, 1] {
        assert!(Named::for_entry(10758, health, 100, || 3.).is_none());
    }
}

pub(super) fn trey_target(escort: &crate::WorldEntity, spirit: &crate::WorldEntity) -> bool {
    !spirit.dead
        && spirit.entry == super::felwood::TREY
        && spirit.map_id == escort.map_id
        && spirit.instance_id == escort.instance_id
}

#[test]
fn arkonarin_only_attacks_the_living_spirit_in_her_own_partition() {
    use crate::WorldEntity;
    let escort = WorldEntity::blank(1, 1, 0, [0.; 4]);
    let mut spirit = WorldEntity::blank(2, 1, 0, [0.; 4]);
    spirit.entry = 11141;
    assert!(trey_target(&escort, &spirit));
    spirit.dead = true;
    assert!(!trey_target(&escort, &spirit));
    spirit.dead = false;
    spirit.instance_id = 1;
    assert!(!trey_target(&escort, &spirit));
    spirit.instance_id = 0;
    spirit.entry = 9862;
    assert!(!trey_target(&escort, &spirit));
}

pub(super) fn scarshield_equipment(
    ctx: &ReducerContext,
    unit: &crate::WorldEntity,
) -> Option<[u32; 3]> {
    use super::catalogue::game_creature_equipment;
    use crate::game_creature_spawn;

    scarshield_override(
        unit.entry,
        || {
            let spawn = ctx.db.game_creature_spawn().guid().find(unit.guid)?;
            Some(super::source_of(&spawn))
        },
        |source| {
            let choice = ctx.db.game_creature_equipment().id().find(source)?;
            Some([choice.main_hand, choice.off_hand, choice.ranged])
        },
    )
}

fn scarshield_override(
    entry: u32,
    spawn: impl FnOnce() -> Option<u64>,
    equipment: impl FnOnce(u64) -> Option<[u32; 3]>,
) -> Option<[u32; 3]> {
    if !matches!(entry, 9097 | 9098) {
        return None;
    }
    let source = spawn().filter(|id| lyracore_shared::guid::is_creature(*id))?;
    equipment(source)
}

#[test]
fn either_scarshield_roll_uses_the_authored_spawns_weapons() {
    use lyracore_shared::guid::creature;
    let lookup = |id| (id == creature(9097, 300451)).then_some([2711, 1900, 0]);
    for entry in [9097, 9098] {
        let gear = |guid| scarshield_override(entry, || Some(guid), lookup);
        assert_eq!(gear(creature(9097, 300451)), Some([2711, 1900, 0]));
        assert_eq!(gear(creature(9098, 42878)), None);
        assert_eq!(gear(9097 << 8), None);
    }
    assert_eq!(scarshield_override(8901, || unreachable!(), lookup), None);
}
