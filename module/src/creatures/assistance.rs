use spacetimedb::{table, ReducerContext, ScheduleAt, Table, TimeDuration};

use crate::combat::reach::bounding_radius;
use crate::{game_creature_template, game_faction_template, game_world_entity, WorldEntity};

// vmangos World.cpp CreatureFamilyAssistanceDelay default.
const ASSISTANCE_DELAY_MICROS: i64 = 1_500_000;
// vmangos `MoveAwayFromTarget(pEnemy, 10.0f)`, and the distance inside which a creature flees.
const FLEE_DISTANCE_YD: f32 = 10.0;

#[table(
    accessor = game_creature_assistance_call,
    scheduled(answer_assistance_call)
)]
pub struct AssistanceCall {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub creature_guid: u64,
    #[index(btree)]
    pub victim_guid: u64,
    pub assistant_guids: Vec<u64>,
    pub scheduled_at: ScheduleAt,
}

crate::outside_table_catalog!(game_creature_assistance_call);

crate::character_owned!(delete, fn sweep_delete_game_creature_assistance_call(ctx, character_guid) {
    ctx.db.game_creature_assistance_call().victim_guid().delete(character_guid);
});
// A call belongs to the live fight and does not survive Transfer.
crate::character_owned!(not_transported, fn sweep_transfer_game_creature_assistance_call());

/// Which creatures a call reaches: vmangos `CanBeTargetedByCallForHelp` with or without `checkfaction`.
#[derive(Clone, Copy, PartialEq)]
enum Kin {
    SameFactionTemplate,
    Friendly,
}

fn call_for_help_range(ctx: &ReducerContext, creature: &WorldEntity) -> f32 {
    ctx.db
        .game_creature_template()
        .entry()
        .find(creature.entry)
        .map_or(0.0, |template| template.call_for_help_range)
}

// WorldObject::IsWithinDist uses a strict 3D comparison including both model extents.
fn within_call(distance_sq: f32, range: f32, caller_radius: f32, neighbour_radius: f32) -> bool {
    let limit = range + (caller_radius + neighbour_radius);
    distance_sq < limit * limit
}

#[test]
fn calls_include_both_bodies_and_exclude_exact_contact_at_the_limit() {
    for range in [super::ai::ASSIST_RADIUS, 30.0] {
        assert!(within_call((range + 1.25).powi(2), range, 0.5, 1.0));
        assert!(!within_call((range + 1.5).powi(2), range, 0.5, 1.0));
        assert!(!within_call((range + 1.25).powi(2), range, 0.0, 1.0));
    }
}

/// Neighbours of `caller` within `radius` that can be called against `victim` and that it sees.
fn called_neighbours(
    ctx: &ReducerContext,
    caller: &WorldEntity,
    victim: &WorldEntity,
    radius: f32,
    kin: Kin,
) -> Vec<WorldEntity> {
    let caller_at = crate::world::position(ctx, caller);
    let caller_radius = bounding_radius(ctx, caller);
    // Include the next cell for neighbours whose bodies extend across the search boundary.
    let search = radius + caller_radius + lyracore_shared::spatial::GRID_CELL_SIZE;
    crate::helpers::area_candidates(
        ctx,
        caller.map_id,
        caller.instance_id,
        caller_at.x,
        caller_at.y,
        search,
    )
    .into_iter()
    .filter(|n| kin == Kin::Friendly || n.faction_template == caller.faction_template)
    .filter(|n| called_by_row(n, caller, victim))
    .map(|n| (crate::world::position(ctx, &n), n))
    .filter(|(at, n)| {
        let distance_sq = at.dist_sq(&caller_at);
        distance_sq < radius * radius
            || within_call(distance_sq, radius, caller_radius, bounding_radius(ctx, n))
    })
    .filter(|(_, n)| called_by_state(ctx, n, caller, victim, kin))
    .filter(|(at, _)| {
        crate::nav::has_los(
            ctx,
            caller.map_id,
            caller.instance_id,
            caller_at.point(),
            at.point(),
        )
    })
    .map(|(_, n)| n)
    .collect()
}

/// vmangos `Creature::CallAssistance`: neighbours able to help when the call lands attack the victim.
pub(crate) fn call_assistance(ctx: &ReducerContext, caller_guid: u64, victim_guid: u64) {
    let entities = ctx.db.game_world_entity();
    let (Some(caller), Some(victim)) = (
        entities.guid().find(caller_guid),
        entities.guid().find(victim_guid),
    ) else {
        return;
    };
    if caller.is_player()
        || caller.owner_guid != 0
        || (caller.map_id == 409 && caller.entry == 11673)
        || (caller.map_id == 533 && matches!(caller.entry, 16236 | 16056 | 16057))
        || call_for_help_range(ctx, &caller) <= 0.0
    {
        return;
    }
    let mut assistant_guids: Vec<u64> = called_neighbours(
        ctx,
        &caller,
        &victim,
        super::ai::ASSIST_RADIUS,
        Kin::SameFactionTemplate,
    )
    .iter()
    .filter(|n| answers_against(ctx, n, &victim))
    .map(|n| n.guid)
    .collect();
    if assistant_guids.is_empty() {
        return;
    }
    assistant_guids.sort_unstable();
    let Some(due) =
        crate::time::now(ctx).checked_add(TimeDuration::from_micros(ASSISTANCE_DELAY_MICROS))
    else {
        return;
    };
    ctx.db
        .game_creature_assistance_call()
        .insert(AssistanceCall {
            scheduled_id: 0,
            creature_guid: caller_guid,
            victim_guid,
            assistant_guids,
            scheduled_at: crate::time::schedule_time(ctx, due),
        });
}

/// vmangos `Creature::CallForHelp`. Script command 50 supplies its own range.
pub(crate) fn call_for_help(
    ctx: &ReducerContext,
    caller_guid: u64,
    victim_guid: u64,
    script_range: Option<f32>,
) {
    let entities = ctx.db.game_world_entity();
    let (Some(caller), Some(victim)) = (
        entities.guid().find(caller_guid),
        entities.guid().find(victim_guid),
    ) else {
        return;
    };
    let range = script_range.unwrap_or_else(|| call_for_help_range(ctx, &caller));
    if caller.is_player() || caller.owner_guid != 0 || range <= 0.0 {
        return;
    }
    let mut neighbours = called_neighbours(ctx, &caller, &victim, range, Kin::Friendly);
    neighbours.sort_unstable_by_key(|n| n.guid);
    for neighbour in neighbours {
        if answers_against(ctx, &neighbour, &victim) {
            crate::combat::answer_creature_help(ctx, neighbour.guid, victim.guid);
        } else if flees_from(
            ctx,
            &neighbour,
            &victim,
            super::cycle::home_of(ctx, neighbour.guid).is_some_and(|home| home.wanders),
        ) {
            super::leg::distance_from(ctx, neighbour.guid, victim.guid, FLEE_DISTANCE_YD);
        }
    }
}

#[spacetimedb::reducer]
pub fn answer_assistance_call(ctx: &ReducerContext, call: AssistanceCall) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    ctx.db
        .game_creature_assistance_call()
        .scheduled_id()
        .delete(call.scheduled_id);
    let entities = ctx.db.game_world_entity();
    let (Some(caller), Some(victim)) = (
        entities.guid().find(call.creature_guid),
        entities.guid().find(call.victim_guid),
    ) else {
        return;
    };
    if victim.map_id != caller.map_id || victim.instance_id != caller.instance_id {
        return;
    }
    for guid in call.assistant_guids {
        if entities.guid().find(guid).is_some_and(|assistant| {
            can_be_called(ctx, &assistant, &caller, &victim, Kin::SameFactionTemplate)
                && answers_against(ctx, &assistant, &victim)
        }) {
            crate::combat::answer_creature_assistance(ctx, guid, victim.guid);
            crate::combat::engage::link_delayed_assistant(ctx, caller.guid, guid);
        }
    }
}

/// vmangos `Creature::CanBeTargetedByCallForHelp`.
fn can_be_called(
    ctx: &ReducerContext,
    neighbour: &WorldEntity,
    caller: &WorldEntity,
    victim: &WorldEntity,
    kin: Kin,
) -> bool {
    called_by_row(neighbour, caller, victim) && called_by_state(ctx, neighbour, caller, victim, kin)
}

/// The checks `can_be_called` answers from the two rows alone.
fn called_by_row(neighbour: &WorldEntity, caller: &WorldEntity, victim: &WorldEntity) -> bool {
    use lyracore_shared::constants::unit_flags;

    neighbour.guid != caller.guid
        && !neighbour.is_player()
        && !neighbour.dead
        && neighbour.owner_guid == 0
        && crate::helpers::in_same_partition(neighbour, caller.map_id, caller.instance_id)
        && neighbour.unit_flags
            & (unit_flags::IN_COMBAT | unit_flags::NOT_SELECTABLE | unit_flags::SPAWNING)
            == 0
        && !victim.dead
}

/// The checks `can_be_called` answers from other tables.
fn called_by_state(
    ctx: &ReducerContext,
    neighbour: &WorldEntity,
    caller: &WorldEntity,
    victim: &WorldEntity,
    kin: Kin,
) -> bool {
    (neighbour.faction_template == caller.faction_template
        || (kin == Kin::Friendly
            && crate::faction::creature_reaction(ctx, neighbour, caller)
                == crate::combat::Relation::Friendly))
        && ctx
            .db
            .game_faction_template()
            .id()
            .find(neighbour.faction_template)
            .is_some_and(|template| template.reacts_to_call_for_help())
        && !crate::combat::is_engaged(ctx, neighbour.guid)
        && !crate::spell::auras_on(ctx, neighbour.guid)
            .any(|a| crate::spell::blocks_creature_assistance(&a))
        && crate::faction::creature_reaction(ctx, neighbour, victim)
            != crate::combat::Relation::Friendly
        && crate::combat::spell_targetable(ctx, neighbour, victim, false)
        && !crate::spell::feigns_death(ctx, victim.guid)
}

/// vmangos `Creature::CanRespondToCallForHelpAgainst`.
fn answers_against(ctx: &ReducerContext, neighbour: &WorldEntity, victim: &WorldEntity) -> bool {
    !neighbour.has_trait(lyracore_shared::constants::creature_traits::NO_ASSIST)
        && ctx
            .db
            .game_faction_template()
            .id()
            .find(neighbour.faction_template)
            .is_some_and(|template| template.answers_call_for_help())
        && super::react_state(ctx, neighbour.guid) != super::CreatureReactState::Passive
        && !super::eventai::movement::returning_home(ctx, neighbour.guid)
        && (crate::pvp::affecting_character(ctx, victim).is_none()
            || crate::instance::dungeon_row(ctx, neighbour.map_id).is_some()
            || visible_to_enemy(
                crate::world::position(ctx, neighbour),
                crate::world::position(ctx, victim),
                crate::aoi::creature_range(
                    neighbour.map_id,
                    neighbour.visibility_milliyards,
                    false,
                ),
                bounding_radius(ctx, neighbour),
                bounding_radius(ctx, victim),
            ))
}

// WorldObject::IsWithinVisibilityDistanceOf uses horizontal distance, with no held-unit margin.
fn visible_to_enemy(
    helper: crate::world::Position,
    enemy: crate::world::Position,
    range: f32,
    helper_radius: f32,
    enemy_radius: f32,
) -> bool {
    within_call(
        helper.dist_2d_sq(&enemy),
        range,
        helper_radius,
        enemy_radius,
    )
}

#[test]
fn outdoor_assistance_requires_visibility_to_the_enemy_on_the_horizontal_plane() {
    let at = |x, z| crate::world::Position {
        x,
        y: 0.,
        z,
        orientation: 0.,
    };
    let visible = |x, modifier| {
        visible_to_enemy(
            at(0., 0.),
            at(x, 50.),
            crate::aoi::creature_range(0, modifier, false),
            0.5,
            1.,
        )
    };
    assert!(visible(101.49, 0));
    assert!(!visible(101.5, 0));
    assert!(visible(101.5, 150_000));
}

/// vmangos `Creature::CanFleeFromCallForHelpAgainst`.
fn flees_from(
    ctx: &ReducerContext,
    neighbour: &WorldEntity,
    victim: &WorldEntity,
    moves_randomly: bool,
) -> bool {
    moves_randomly
        && ctx
            .db
            .game_faction_template()
            .id()
            .find(neighbour.faction_template)
            .is_some_and(|template| template.flees_from_call_for_help())
        && !neighbour.has_trait(lyracore_shared::constants::creature_traits::SESSILE)
        && !crate::spell::is_rooted(ctx, neighbour.guid)
        && within_call(
            crate::world::distance_sq(ctx, neighbour, victim),
            FLEE_DISTANCE_YD,
            bounding_radius(ctx, neighbour),
            bounding_radius(ctx, victim),
        )
}

// Internal MovePoint completion consumed before EventAI sees scripted point ids.
pub(crate) const ASSISTANCE_POINT: u32 = u32::MAX - 47;

fn nearest(choices: impl Iterator<Item = (f32, u64)>) -> Option<u64> {
    choices
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
        .map(|(_, guid)| guid)
}

/// vmangos d9173eca Creature::DoFleeToGetAssistance and NearestAssistCreatureInCreatureRangeCheck.
pub(crate) fn seek(ctx: &ReducerContext, guid: u64) -> bool {
    use crate::game_melee_attack;
    let entities = ctx.db.game_world_entity();
    let Some(caller) = entities.guid().find(guid) else {
        return false;
    };
    let Some(victim) = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(guid)
        .and_then(|fight| entities.guid().find(fight.target_guid))
    else {
        return false;
    };
    let at = crate::world::position(ctx, &caller);
    let size = bounding_radius(ctx, &caller);
    let choices = called_neighbours(ctx, &caller, &victim, 30.0, Kin::SameFactionTemplate);
    let Some(helper) = nearest(
        choices
            .iter()
            .filter(|n| {
                answers_against(ctx, n, &victim) && !crate::spell::charm::is_charmed(ctx, n.guid)
            })
            .map(|n| {
                (
                    (crate::world::position(ctx, n).dist_sq(&at).sqrt()
                        - size
                        - bounding_radius(ctx, n))
                    .max(0.0),
                    n.guid,
                )
            }),
    )
    .and_then(|id| entities.guid().find(id)) else {
        return false;
    };
    if crate::spell::is_casting_a_spell_movement_ends(ctx, guid) {
        crate::spell::interrupt_cast(ctx, guid);
    }
    let Some(mut caller) = entities.guid().find(guid) else {
        return false;
    };
    let destination = crate::world::position(ctx, &helper);
    if at.dist_sq(&destination) <= f32::EPSILON {
        arrived(ctx, caller);
        return true;
    }
    caller.target_guid = 0;
    caller.update(ctx);
    super::leg::ScriptedMove {
        to: destination.point(),
        run: true,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(ASSISTANCE_POINT),
    }
    .start(ctx, guid)
    .is_ok()
}

/// AssistanceMovementGenerator::Finalize calls the pack at the destination, then waits.
pub(crate) fn arrived(ctx: &ReducerContext, mut caller: WorldEntity) {
    use super::distraction::{game_creature_distraction, CreatureDistraction};
    use crate::game_melee_attack;
    let Some(fight) = ctx.db.game_melee_attack().attacker_guid().find(caller.guid) else {
        return;
    };
    if caller.dead {
        return;
    }
    let guid = caller.guid;
    caller.unit_bytes_1 &= !0xff;
    caller.target_guid = fight.target_guid;
    caller.update(ctx);
    call_assistance(ctx, guid, fight.target_guid);
    super::distraction::clear(ctx, guid);
    ctx.db
        .game_creature_distraction()
        .insert(CreatureDistraction {
            creature_guid: guid,
            ends_ms: crate::time::now_ms(ctx) + (ASSISTANCE_DELAY_MICROS / 1000) as u64,
        });
}

#[test]
fn assistance_runs_to_the_nearest_eligible_body_or_falls_back_to_flight() {
    assert_eq!(
        nearest([(24.0, 5), (4.0, 9), (12.0, 2)].into_iter()),
        Some(9)
    );
    assert_eq!(nearest(std::iter::empty()), None);
}

pub(super) fn can_assist_players(extra: u32, faction: u32) -> bool {
    // Creature::CanAssistPlayers and FACTION_TEMPLATE_FLAG_ASSIST_PLAYERS.
    extra & lyracore_shared::constants::creature_extra::CAN_ASSIST != 0 || faction & 0x800 != 0
}

/// Only an active escort or follower has AssistPlayerInCombat. Its own quest
/// starter enables the AI, but any player's attacker can become the victim.
pub(super) fn escort_ranges(
    ctx: &ReducerContext,
    active: &std::collections::HashSet<u64>,
) -> Vec<(u64, f32)> {
    use super::{
        darkshore_follow::{game_darkshore_follow, DarkshoreStage},
        felwood::game_felwood_escort,
        ignatz::game_ignatz_escort,
        remulos::game_remulos_escort,
        u2_e::{follow::Stage, game_creature_reaction},
    };
    use crate::encounter::dungeons::{
        razorfen::game_razorfen_escort, wailing_caverns::escort::game_naralex_escort,
    };
    let mut ranges = Vec::new();
    for (guid, player, life) in ctx
        .db
        .game_ignatz_escort()
        .iter()
        .map(|e| (e.actor, e.player, e.life))
        .chain(
            ctx.db
                .game_felwood_escort()
                .iter()
                .map(|e| (e.actor, e.player, e.life)),
        )
        .chain(
            ctx.db
                .game_remulos_escort()
                .iter()
                .map(|e| (e.actor, e.player, e.life)),
        )
        .chain(
            ctx.db
                .game_razorfen_escort()
                .iter()
                .map(|e| (e.actor, e.player, e.life)),
        )
        .chain(
            ctx.db
                .game_naralex_escort()
                .iter()
                .map(|e| (e.actor, e.starter, e.life)),
        )
    {
        if player != 0 && active.contains(&guid) && super::current_life_seq(ctx, guid) == life {
            ranges.push((guid, 40.0));
        }
    }
    for row in ctx.db.game_darkshore_follow().iter() {
        if active.contains(&row.creature_guid)
            && row.player != 0
            && row.stage == DarkshoreStage::Following
        {
            ranges.push((row.creature_guid, 100.0));
        }
    }
    for row in ctx.db.game_creature_reaction().iter() {
        if active.contains(&row.creature_guid)
            && row.escort.is_some_and(|e| {
                e.player != 0 && matches!(e.stage, Stage::Following | Stage::Wandering)
            })
        {
            ranges.push((row.creature_guid, 100.0));
        }
    }
    ranges.sort_unstable_by_key(|&(guid, _)| guid);
    ranges.dedup_by_key(|e| e.0);
    ranges
}

pub(super) fn escort_enemies(
    ctx: &ReducerContext,
    guid: u64,
    range: f32,
    attacks: &[crate::MeleeAttack],
) -> Vec<u64> {
    let Some(actor) = crate::pass::unit(ctx, guid) else {
        return vec![];
    };
    if actor.dead
        || actor.owner_guid != 0
        || crate::spell::is_action_blocked(ctx, guid)
        || crate::spell::feigns_death(ctx, guid)
        || super::eventai::movement::returning_home(ctx, guid)
        || super::react_state(ctx, guid) == super::CreatureReactState::Passive
    {
        return vec![];
    }
    let extra = ctx
        .db
        .game_creature_template()
        .entry()
        .find(actor.entry)
        .map_or(0, |t| t.extra_flags);
    let faction = ctx
        .db
        .game_faction_template()
        .id()
        .find(actor.faction_template)
        .map_or(0, |f| f.flags);
    if !can_assist_players(extra, faction) {
        return vec![];
    }
    let at = crate::world::position(ctx, &actor);
    let radius = bounding_radius(ctx, &actor);
    let mut enemies = Vec::new();
    for attack in attacks {
        let Some(enemy) = crate::pass::unit(ctx, attack.attacker_guid) else {
            continue;
        };
        if enemy.guid == guid
            || enemy.dead
            || enemy.godmode
            || enemy.is_flying()
            || !crate::helpers::in_same_partition(&enemy, actor.map_id, actor.instance_id)
        {
            continue;
        }
        let pos = crate::world::position(ctx, &enemy);
        let distance = at.dist_sq(&pos);
        if !within_call(distance, range, radius, bounding_radius(ctx, &enemy))
            || !crate::pass::unit(ctx, attack.target_guid)
                .is_some_and(|v| !v.dead && crate::pvp::affecting_character(ctx, &v).is_some())
            || !crate::combat::flags_allow_harm(ctx, &actor, &enemy)
            || crate::combat::area_may_help(ctx, &actor, &enemy)
            || crate::spell::is_stealthed(ctx, enemy.guid)
            || crate::npc_interaction::invisible_to_living(ctx, &enemy)
            || !crate::nav::has_los(
                ctx,
                actor.map_id,
                actor.instance_id,
                at.point(),
                pos.point(),
            )
        {
            continue;
        }
        enemies.push((distance, enemy.guid));
    }
    enemies.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    enemies.into_iter().map(|(_, guid)| guid).collect()
}

#[test]
fn player_assistance_uses_either_template_and_the_escort_or_follower_range() {
    assert!(can_assist_players(0x80000, 0));
    assert!(can_assist_players(0, 0x800));
    assert!(!can_assist_players(0x10000, 1));
    assert!(!within_call(41.0 * 41.0, 40., 0.5, 0.5));
    assert!(within_call(41.0 * 41.0, 100., 0.5, 0.5));
}
