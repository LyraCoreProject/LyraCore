//! A charmed Character's body under its charmer, vmangos `PlayerControlledAI`. It acts on each
//! tick of the charm Aura; conformance/features/pets/charm.toml lists what it leaves out.

use spacetimedb::ReducerContext;

use super::{held, Charm};
use crate::combat::reach::{in_melee_reach, melee_reach_yd, placed};
use crate::creatures::cycle::{follow_aim, Point};
use crate::creatures::leg::{self, Course};
use crate::creatures::pet::{pet_command_state, CMD_FOLLOW, REACT_PASSIVE};
use crate::{game_melee_attack, game_threat, game_world_entity, WorldEntity};

fn melee_victim(ctx: &ReducerContext, guid: u64) -> Option<u64> {
    ctx.db
        .game_melee_attack()
        .attacker_guid()
        .find(guid)
        .map(|attack| attack.target_guid)
}

fn unit(ctx: &ReducerContext, guid: u64) -> Option<WorldEntity> {
    ctx.db.game_world_entity().guid().find(guid)
}

/// vmangos `SelectAttackingTarget(ATTACKING_TARGET_RANDOM)`: one of the units the creature
/// charmer fights that the body may harm.
fn random_threat_target(
    ctx: &ReducerContext,
    charmer: &WorldEntity,
    body: &WorldEntity,
) -> Option<WorldEntity> {
    let mut candidates: Vec<WorldEntity> = ctx
        .db
        .game_threat()
        .by_creature()
        .filter(&charmer.guid)
        .filter(|row| row.source_guid != body.guid)
        .filter_map(|row| unit(ctx, row.source_guid))
        .filter(|candidate| !candidate.dead && crate::combat::may_harm(ctx, body, candidate))
        .collect();
    if candidates.is_empty() {
        return None;
    }
    candidates.sort_unstable_by_key(|candidate| candidate.guid);
    let last = u32::try_from(candidates.len() - 1).unwrap_or(u32::MAX);
    let pick = crate::spell::rolls::integer_roll(ctx, body.guid, last) as usize;
    Some(candidates.swap_remove(pick.min(candidates.len() - 1)))
}

/// vmangos `PlayerControlledAI::PlayerControlledAI`: a creature's charm turns the body on one of
/// the units the creature fights at once.
pub(super) fn taken(ctx: &ReducerContext, charm: &Charm, body: &WorldEntity) {
    let Some(charmer) = unit(ctx, charm.charmer_guid).filter(|charmer| !charmer.is_player()) else {
        return;
    };
    if let Some(victim) = random_threat_target(ctx, &charmer, body) {
        engage(ctx, charm, body, &victim);
    }
}

/// vmangos `PlayerControlledAI::UpdateAI`; true when the charm ends because its charmer died or,
/// for a creature charmer, left combat.
pub(super) fn act(ctx: &ReducerContext, charm: &Charm) -> bool {
    let Some(body) = unit(ctx, charm.charmed_guid).filter(|body| !body.dead) else {
        return false;
    };
    let Some(charmer) = unit(ctx, charm.charmer_guid) else {
        return false;
    };
    let victim = if charmer.is_player() {
        if charmer.dead {
            return true;
        }
        let (command, react, _) = pet_command_state(ctx, charmer.guid);
        let own = melee_victim(ctx, body.guid);
        let victim = if react == REACT_PASSIVE {
            own
        } else {
            own.filter(|&victim| victim != charmer.guid)
                .or_else(|| melee_victim(ctx, charmer.guid))
        };
        if victim.is_none() && command == CMD_FOLLOW {
            follow(ctx, &body, &charmer);
        }
        victim.and_then(|guid| unit(ctx, guid))
    } else {
        let kept = melee_victim(ctx, body.guid)
            .and_then(|guid| unit(ctx, guid))
            .filter(|victim| !victim.dead && crate::combat::may_harm(ctx, &body, victim));
        let victim = kept.or_else(|| random_threat_target(ctx, &charmer, &body));
        if charmer.dead || !crate::combat::is_engaged(ctx, charmer.guid) {
            return true;
        }
        victim.filter(|victim| crate::combat::is_hostile_target(ctx, &body, victim))
    };
    if let Some(victim) = victim.filter(|victim| victim.guid != body.guid) {
        engage(ctx, charm, &body, &victim);
    }
    false
}

/// vmangos `PlayerControlledAI::UpdateTarget`: the body attacks `victim` and runs to it, unless
/// the same charmer holds the victim or the body cannot act.
fn engage(ctx: &ReducerContext, charm: &Charm, body: &WorldEntity, victim: &WorldEntity) {
    let shares_the_charmer =
        held(ctx, victim.guid).is_some_and(|other| other.charmer_guid == charm.charmer_guid);
    if shares_the_charmer || crate::spell::is_action_blocked(ctx, body.guid) {
        crate::combat::stop_attack_for(ctx, body.guid);
        crate::spell::interrupt_cast(ctx, body.guid);
        return;
    }
    if crate::combat::request_attack(ctx, body.guid, victim.guid).is_err() {
        return;
    }
    if let Some(body) = unit(ctx, body.guid) {
        chase(ctx, &body, victim);
    }
}

/// vmangos `Unit::HandlePetCommand` COMMAND_ATTACK for a charmed Character: the body attacks a
/// target its charmer may harm, and runs to it unless its possessor moves it.
pub(crate) fn command_attack(ctx: &ReducerContext, body: &WorldEntity, target_guid: u64) {
    let Some(charm) = held(ctx, body.guid) else {
        return;
    };
    let (Some(charmer), Some(target)) = (unit(ctx, charm.charmer_guid), unit(ctx, target_guid))
    else {
        return;
    };
    if target.dead
        || target.guid == body.guid
        || !crate::combat::is_hostile_target(ctx, &charmer, &target)
    {
        return;
    }
    if charm.moves_the_unit() {
        let _ = crate::combat::request_attack(ctx, body.guid, target.guid);
    } else {
        engage(ctx, &charm, body, &target);
    }
}

/// The body follows at the same offset as a pet.
fn follow(ctx: &ReducerContext, body: &WorldEntity, charmer: &WorldEntity) {
    if body.map_id != charmer.map_id || body.instance_id != charmer.instance_id {
        return;
    }
    let (from, to) = (placed(ctx, body).at, placed(ctx, charmer).at);
    let point = |at: crate::world::Position| Point {
        x: at.x,
        y: at.y,
        z: at.z,
    };
    let radii = crate::combat::reach::bounding_radius(ctx, body)
        + crate::combat::reach::bounding_radius(ctx, charmer);
    let moving = charmer.movement_flags & lyracore_shared::movement_flags::MASK_MOVING != 0;
    if let Some(aim) = follow_aim(point(from), point(to), to.orientation, radii, moving) {
        run_leg(ctx, body, from, aim, to.z);
    }
}

/// Sends the body to within melee reach of `victim`; nothing when it is already there.
fn chase(ctx: &ReducerContext, body: &WorldEntity, victim: &WorldEntity) {
    if body.map_id != victim.map_id || body.instance_id != victim.instance_id {
        return;
    }
    let (from, to) = (placed(ctx, body), placed(ctx, victim));
    if in_melee_reach(&from.body, &to.body) {
        return;
    }
    let (dx, dy) = (to.at.x - from.at.x, to.at.y - from.at.y);
    let distance = dx.hypot(dy);
    let travel = distance - melee_reach_yd(&from.body, &to.body) * 0.5;
    if travel <= 0.5 {
        return;
    }
    let aim = (
        from.at.x + dx / distance * travel,
        from.at.y + dy / distance * travel,
    );
    run_leg(ctx, body, from.at, aim, to.at.z);
}

fn run_leg(
    ctx: &ReducerContext,
    body: &WorldEntity,
    from: crate::world::Position,
    aim: (f32, f32),
    z: f32,
) {
    let speed = crate::modifiers::effective_move_speed(
        ctx,
        body.guid,
        crate::modifiers::base_run_speed(ctx, body.guid),
    );
    if speed <= 0.0 {
        return;
    }
    let travel = (aim.0 - from.x).hypot(aim.1 - from.y);
    let duration_ms = (travel / speed * 1_000.0) as u32;
    let Some(mover) = unit(ctx, body.guid) else {
        return;
    };
    let course = Course::on_ground(ctx, &mover, aim, z, duration_ms, true);
    leg::start(ctx, mover, course);
}
