use super::*;
use crate::creatures::eventai::{
    self, IdleMovementIntent, MovementOperation, RandomMovementIntent,
};
use crate::creatures::{
    current_life_seq, eventai::RelayFlagOperation, presentation::apply_relay_unit_flags,
};
use crate::game_gameobject;
use lyracore_protocol::codec::ChannelView;
use spacetimedb::{reducer, table, ScheduleAt, Table, TimeDuration};

const CULTIST: u32 = 16230;
const SHADOW: u32 = 16143;
const IMMUNE_TO_PLAYER: u32 = 0x100;
const RUNE: u32 = 22484;
const RARES: [u32; 3] = [16379, 14697, 16380];
const MINIONS: [u32; 3] = [16298, 16141, 16299];

const FINDER: u32 = 16356;
const BUTTRESS: u32 = 28078;
const SHADOW_LINES: [u32; 4] = [12420, 12421, 12422, 12243];

fn boss_visual(player: u64) -> (u64, u32, u64) {
    (player, 31315, player)
}

fn channel_fields(guid: u64, shard: Option<u64>) -> Option<ChannelView> {
    let shard = shard?;
    Some(ChannelView {
        object: (guid != shard).then_some(shard),
        spell_id: BUTTRESS,
    })
}

// Late observers need the same fields as clients present at channel start.
pub(crate) fn channel(ctx: &ReducerContext, unit: &WorldEntity) -> Option<ChannelView> {
    if unit.dead || !matches!(unit.entry, CULTIST | DAMAGED) {
        return None;
    }
    let state = ctx
        .db
        .game_creature_ai_state()
        .creature_guid()
        .find(unit.guid)?;
    channel_fields(unit.guid, state.channel_shard)
}

fn set_channel(ctx: &ReducerContext, guid: u64, shard: Option<u64>) {
    mobility::change_state(ctx, guid, |state| state.channel_shard = shard);
    let view = channel_fields(guid, shard).unwrap_or(ChannelView {
        object: Some(0),
        spell_id: 0,
    });
    crate::native::aura::channel_values(ctx, guid, view.object, view.spell_id);
}

pub(super) fn stop_channel(ctx: &ReducerContext, guid: u64) {
    set_channel(ctx, guid, None);
}

#[table(
    accessor = game_scourge_action,
    name = "volatile_game_scourge_action",
    scheduled(scourge_action),
)]
pub struct ScourgeAction {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub guid: u64,
    pub life: u64,
    pub cultists: bool,
}

crate::outside_table_catalog!(game_scourge_action);

fn schedule(ctx: &ReducerContext, guid: u64, seconds: i64, cultists: bool) {
    let at = crate::time::now(ctx) + TimeDuration::from_micros(seconds * 1_000_000);
    ctx.db.game_scourge_action().insert(ScourgeAction {
        id: 0,
        scheduled_at: crate::time::schedule_time(ctx, at),
        guid,
        life: current_life_seq(ctx, guid),
        cultists,
    });
}

pub(in crate::creatures::eventai) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    if matches!(unit.entry, SHARD | DAMAGED | NECROPOLIS | 16386 | 16398) {
        let _ = mobility::set_active_object(ctx, unit.guid, true);
    }
    let delay = match unit.entry {
        16306 | 16336 | 16338 => 2,
        CULTIST => 1,
        SHADOW => 5,
        DAMAGED => {
            schedule(ctx, unit.guid, 0, true);
            start(ctx, unit);
            return;
        }
        _ => return,
    };
    schedule(ctx, unit.guid, delay, false);
}

fn hour(pose: crate::world::Position) -> SummonLocation {
    SummonLocation {
        x: pose.x,
        y: pose.y,
        z: pose.z,
        orientation: pose.orientation,
        lifetime_ms: 3_600_000,
        despawn: mobility::SummonDespawn::TimedOrDead,
    }
}

pub(in crate::creatures::eventai) fn disrupt(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    invoker: u64,
) {
    let Some(player) = ctx.db.game_world_entity().guid().find(invoker).filter(|p| {
        p.is_player()
            && !p.dead
            && crate::helpers::in_same_partition(p, unit.map_id, unit.instance_id)
    }) else {
        return;
    };
    if crate::items::item_count(ctx, player.guid, RUNE) < 8 {
        return;
    }
    let mut location = hour(crate::world::position(ctx, unit));
    let pose = crate::world::position(ctx, &player);
    location.orientation = (pose.y - location.y).atan2(pose.x - location.x);
    if let Ok(guid) = mobility::place_temporary_summon(ctx, &player, SHADOW, location) {
        if crate::items::remove_items(ctx, player.guid, RUNE, 8).is_err() {
            crate::creatures::despawn_creature_entity(ctx, guid);
            return;
        }
        let _ = apply_relay_unit_flags(ctx, guid, IMMUNE_TO_PLAYER, RelayFlagOperation::Add);
        if let Some(shadow) = ctx.db.game_world_entity().guid().find(guid) {
            let level = shadow.level as u8;
            crate::encounter::dungeons::dialogue::speak(
                ctx,
                shadow,
                SHADOW_LINES[ctx.rng().gen_range(0..SHADOW_LINES.len())],
                player.guid,
                Some(lyracore_shared::chat::broadcast_chat::SAY),
            );
            let _ = spell::cast_triggered(ctx, guid, 10389, level, guid);
        }
    }
    let (caster, spell, target) = boss_visual(player.guid);
    crate::native::spell::send_spell_go(ctx, caster, spell, target);
    crate::combat::force_creature_death(ctx, unit.guid);
}

fn awaken(ctx: &ReducerContext, unit: &WorldEntity) {
    use mobility::game_creature_ai_summon_origin;
    let _ = apply_relay_unit_flags(ctx, unit.guid, IMMUNE_TO_PLAYER, RelayFlagOperation::Remove);
    let Some(player) = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(unit.guid)
        .and_then(|o| ctx.db.game_world_entity().guid().find(o.summoner_guid))
        .filter(|p| {
            p.is_player()
                && !p.dead
                && crate::helpers::in_same_partition(p, unit.map_id, unit.instance_id)
        })
    else {
        return;
    };
    if crate::nav::has_los(
        ctx,
        unit.map_id,
        unit.instance_id,
        crate::world::position(ctx, unit).point(),
        crate::world::position(ctx, &player).point(),
    ) {
        mobility::engage_summon(ctx, unit.guid, player.guid);
    }
}

fn minion_pair(spawner: u32, rare: bool) -> Option<[u32; 2]> {
    let [ghost, ghoul, skeleton] = if rare { RARES } else { MINIONS };
    match spawner {
        16306 => Some([ghost, ghoul]),
        16336 => Some([ghost, skeleton]),
        16338 => Some([ghoul, skeleton]),
        _ => None,
    }
}

fn minion_movement() -> MovementOperation {
    MovementOperation::ReplaceIdle(IdleMovementIntent::RandomAroundHomePosition(
        RandomMovementIntent { radius_yd: 1 },
    ))
}

fn in_range(distance_sq: f32, first: f32, second: f32, range: f32) -> bool {
    distance_sq < (range + first + second).powi(2)
}

fn within(ctx: &ReducerContext, unit: &WorldEntity, other: &WorldEntity, range: f32) -> bool {
    use crate::combat::reach::bounding_radius;
    in_range(
        crate::world::distance_sq(ctx, unit, other),
        bounding_radius(ctx, unit),
        bounding_radius(ctx, other),
        range,
    )
}

fn spawn_minion(ctx: &ReducerContext, unit: &WorldEntity) {
    // UncommonMinionspawner counts corpses as well as living rares.
    let pose = crate::world::position(ctx, unit);
    let rare = ctx.rng().gen_range(1..=217) == 1
        && !crate::helpers::area_candidates(
            ctx,
            unit.map_id,
            unit.instance_id,
            pose.x,
            pose.y,
            100. + lyracore_shared::spatial::GRID_CELL_SIZE,
        )
        .into_iter()
        .any(|other| {
            !other.is_player() && RARES.contains(&other.entry) && within(ctx, unit, &other, 100.)
        });
    if let Some(pair) = minion_pair(unit.entry, rare) {
        let entry = pair[ctx.rng().gen_range(0..2)];
        if let Ok(guid) = mobility::place_temporary_summon(ctx, unit, entry, hour(pose)) {
            eventai::movement::apply(
                ctx,
                guid,
                eventai::current_definition_revision(ctx, guid),
                minion_movement(),
            );
            crate::native::spell::send_spell_go(ctx, unit.guid, 28234, unit.guid);
        }
    }
}

fn cultists(ctx: &ReducerContext, mut unit: WorldEntity) {
    unit.health = unit.max_health;
    let unit = unit.update(ctx);
    for guid in nearby(ctx, &unit, SHADOW, 200) {
        if !crate::combat::is_engaged(ctx, guid) {
            crate::creatures::despawn_creature_entity(ctx, guid);
        }
    }
    hide_objects(ctx, &unit, &[181142], 10);
    let circle = relay::objects_in_range(
        ctx,
        (unit.map_id, unit.instance_id),
        relay::SearchCenter::unit(ctx, &unit),
        relay::RelayNearby {
            entry: 181136,
            radius_yd: 1,
        },
    );
    let Some(circle) = circle
        .first()
        .and_then(|&guid| ctx.db.game_gameobject().guid().find(guid))
    else {
        return;
    };
    for i in 0..4 {
        let angle = circle.orientation + i as f32 * std::f32::consts::FRAC_PI_2;
        let x = circle.x + 6.95 * angle.cos();
        let y = circle.y + 6.75 * angle.sin();
        let z = crate::terrain::snap_z(ctx, unit.map_id, unit.instance_id, x, y, circle.z + 5.);
        let location = SummonLocation {
            x,
            y,
            z,
            orientation: angle - std::f32::consts::PI,
            lifetime_ms: 3_600_000,
            despawn: mobility::SummonDespawn::TimedOrDead,
        };
        if let Ok(guid) = mobility::place_temporary_summon(ctx, &unit, CULTIST, location) {
            for id in [28132, 28234] {
                let _ = spell::cast_triggered(ctx, guid, id, unit.level as u8, guid);
            }
        }
    }
    schedule(ctx, unit.guid, 3600, true);
}

#[reducer]
pub fn scourge_action(ctx: &ReducerContext, row: ScourgeAction) {
    if !crate::time::scheduler_authorized(ctx) || current_life_seq(ctx, row.guid) != row.life {
        return;
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.guid)
        .filter(|u| !u.dead && !u.is_player())
    else {
        return;
    };
    match unit.entry {
        SHADOW => awaken(ctx, &unit),
        CULTIST => {
            if let Some(shard) = nearby(ctx, &unit, DAMAGED, 15)
                .first()
                .and_then(|&guid| ctx.db.game_world_entity().guid().find(guid))
            {
                set_channel(ctx, unit.guid, Some(shard.guid));
                set_channel(ctx, shard.guid, Some(shard.guid));
                spell::cast::resolve::apply_script_auras(ctx, BUTTRESS, shard.guid, &shard, false);
            }
        }
        DAMAGED if row.cultists => cultists(ctx, unit),
        SHARD | DAMAGED => finders(ctx, &unit),
        _ => spawn_minion(ctx, &unit),
    }
}

pub(super) fn start(ctx: &ReducerContext, unit: &WorldEntity) {
    // GetFindersAmount counts dead finders too.
    let pose = crate::world::position(ctx, unit);
    let finders = crate::helpers::area_candidates(
        ctx,
        unit.map_id,
        unit.instance_id,
        pose.x,
        pose.y,
        60. + lyracore_shared::spatial::GRID_CELL_SIZE,
    )
    .into_iter()
    .filter(|f| !f.is_player() && f.entry == FINDER && within(ctx, unit, f, 60.))
    .count() as u32;
    mobility::change_state(ctx, unit.guid, |state| state.camp_finders = finders);
    schedule(ctx, unit.guid, 0, false);
}

fn living_minion(m: &WorldEntity) -> bool {
    !m.is_player() && !m.dead && (MINIONS.contains(&m.entry) || RARES.contains(&m.entry))
}

fn finders(ctx: &ReducerContext, unit: &WorldEntity) {
    let candidates = nearby(ctx, unit, FINDER, 60);
    if candidates.is_empty() {
        // Disappeared finders leave this grid until their respawn timer fires.
        if ctx
            .db
            .game_creature_ai_state()
            .creature_guid()
            .find(unit.guid)
            .is_some_and(|state| state.camp_finders != 0)
        {
            schedule(ctx, unit.guid, 5, false);
        }
        return;
    }
    let mut left = ctx.rng().gen_range(1..=3);
    // Gather the occupied positions once per camp instead of searching the same
    // cells for each of up to 28 finder placements.
    let pose = crate::world::position(ctx, unit);
    let minions: Vec<_> =
        crate::helpers::area_candidates(ctx, unit.map_id, unit.instance_id, pose.x, pose.y, 70.)
            .into_iter()
            .filter(|m| living_minion(m))
            .collect();
    for guid in candidates {
        let Some(finder) = ctx.db.game_world_entity().guid().find(guid) else {
            continue;
        };
        if minions.iter().any(|m| within(ctx, &finder, m, 5.)) {
            continue;
        }
        if spell::cast_triggered(ctx, guid, 28203, finder.level as u8, unit.guid).is_err() {
            continue;
        }
        if let Some(mut spawn) = ctx.db.game_creature_spawn().guid().find(guid) {
            crate::creatures::despawn_creature_entity(ctx, guid);
            spawn.respawn_at = crate::time::now(ctx)
                + TimeDuration::from_micros(ctx.rng().gen_range(150i64..=200) * 1_000_000);
            ctx.db.game_creature_spawn().guid().update(spawn);
        }
        left -= 1;
        if left == 0 {
            break;
        }
    }
    schedule(ctx, unit.guid, 5, false);
}

pub(super) fn found(ctx: &ReducerContext, shard: &WorldEntity, caster: u64) {
    let Some(finder) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster)
        .filter(|f| !f.dead && !f.is_player() && f.entry == FINDER)
    else {
        return;
    };
    let Some(camp) = ctx
        .db
        .game_creature_ai_state()
        .creature_guid()
        .find(shard.guid)
    else {
        return;
    };
    // HasMinion ignores its range argument and always uses ATTACK_DISTANCE.
    let pose = crate::world::position(ctx, shard);
    let count = crate::helpers::area_candidates(
        ctx,
        shard.map_id,
        shard.instance_id,
        pose.x,
        pose.y,
        5. + lyracore_shared::spatial::GRID_CELL_SIZE,
    )
    .into_iter()
    .filter(|m| living_minion(m))
    .filter(|m| within(ctx, shard, m, 5.))
    .count() as u32;
    if let Some(id) = trap(camp.camp_finders, count, |id| {
        spell::has_aura(ctx, shard.guid, id)
    }) {
        let _ = spell::cast_triggered(ctx, finder.guid, id, finder.level as u8, finder.guid);
    }
}

fn trap(finders: u32, minions: u32, has_aura: impl Fn(u32) -> bool) -> Option<u32> {
    if minions > finders {
        return None;
    }
    [(28197, 28186), (28198, 27883), (28199, 28187)]
        .into_iter()
        .find_map(|(aura, spell)| has_aura(aura).then_some(spell))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finder_checks_surface_distance_and_the_initial_camp_limit() {
        assert!(in_range(5.9_f32.powi(2), 0.25, 0.75, 5.));
        assert!(!in_range(36., 0.25, 0.75, 5.));
        for (aura, spell) in [(28197, 28186), (28198, 27883), (28199, 28187)] {
            assert_eq!(trap(3, 3, |id| id == aura), Some(spell));
        }
        assert_eq!(trap(3, 4, |_| true), None);
        assert_eq!(trap(3, 0, |_| false), None);
        assert_eq!(trap(3, 0, |_| true), Some(28186));
    }

    #[test]
    fn spawner_minions_wander_one_yard_from_home() {
        assert!(matches!(
            minion_movement(),
            MovementOperation::ReplaceIdle(IdleMovementIntent::RandomAroundHomePosition(
                RandomMovementIntent { radius_yd: 1 }
            ))
        ));
    }

    #[test]
    fn only_the_cultist_targets_the_shard_during_buttress() {
        assert_eq!(
            channel_fields(1, Some(2)),
            Some(ChannelView {
                object: Some(2),
                spell_id: 28078
            })
        );
        assert_eq!(
            channel_fields(2, Some(2)),
            Some(ChannelView {
                object: None,
                spell_id: 28078
            })
        );
        assert_eq!(channel_fields(2, None), None);
    }

    #[test]
    fn shadow_has_four_taunts_and_the_invoker_shows_the_summon() {
        assert_eq!(SHADOW_LINES, [12420, 12421, 12422, 12243]);
        assert_eq!(boss_visual(42), (42, 31315, 42));
    }

    #[test]
    fn each_spawner_draws_only_its_two_families_in_both_rarity_bands() {
        for (id, normal, rare) in [
            (16306, [16298, 16141], [16379, 14697]),
            (16336, [16298, 16299], [16379, 16380]),
            (16338, [16141, 16299], [14697, 16380]),
        ] {
            assert_eq!(minion_pair(id, false), Some(normal));
            assert_eq!(minion_pair(id, true), Some(rare));
        }
        assert_eq!(minion_pair(16356, true), None);
    }
}
