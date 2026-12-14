//! A charmed Character's body under its charmer, vmangos `PlayerControlledAI`. It acts on each
//! world update while the charm holds.

use spacetimedb::ReducerContext;

use super::{game_charm, held, Charm};
use crate::combat::reach::{in_melee_reach, melee_reach_yd, placed};
use crate::creatures::cycle::{follow_aim, Point};
use crate::creatures::leg::{self, Course};
use crate::creatures::pet::{pet_command_state, CMD_FOLLOW, REACT_PASSIVE};
use crate::spell::{self, CastRequest, CreatureSpellCasterAdmission, LoadedSpell};
use crate::tables::game_creature_spline;
use crate::{game_melee_attack, game_spell_chain, game_threat, game_world_entity, WorldEntity};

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
        if melee_victim(ctx, body.guid) == Some(victim.guid) {
            cast(ctx, charm, &body, &charmer, &victim);
        }
    }
    false
}

fn usable(header: &crate::Spell) -> bool {
    const NO_AUTOCAST_AI: u32 = 0x0002_0000;
    header.family_name != 0
        && header.attributes & (spell::SPELL_ATTR_PASSIVE | 0x80) == 0
        && header.attributes_ex & NO_AUTOCAST_AI == 0
        && !spell::control::breaks_on_damage(header.aura_interrupt)
}

/// PlayerControlledAI takes one snapshot at landing. PlayerAI defaults to
/// enablePositiveSpells off, though mixed spells can still target the controller.
pub(super) fn spellbook(ctx: &ReducerContext, guid: u64) -> Vec<u32> {
    let mut ranks = std::collections::BTreeMap::new();
    for id in spell::active_spells(ctx, guid) {
        let Ok(s) = LoadedSpell::load(ctx, id) else {
            continue;
        };
        if !usable(&s.header) || !spell::spell_is_harmful(&s.header, &s.effects) {
            continue;
        }
        let (first, rank) = ctx
            .db
            .game_spell_chain()
            .spell_id()
            .find(id)
            .map_or((id, 0), |row| (row.first_spell, row.rank));
        let best = ranks.entry(first).or_insert((rank, id));
        *best = (*best).max((rank, id));
    }
    ranks.into_values().map(|(_, id)| id).collect()
}

fn cast(
    ctx: &ReducerContext,
    charm: &Charm,
    body: &WorldEntity,
    charmer: &WorldEntity,
    victim: &WorldEntity,
) {
    let now = crate::time::now_ms(ctx);
    if now < charm.next_cast_ms || spell::is_action_blocked(ctx, body.guid) {
        return;
    }
    let delay = if spell::is_non_melee_spell_casting(ctx, body.guid) {
        200
    } else {
        let spells = &charm.bar_spells;
        if spells.is_empty() {
            return;
        }
        let pick = spell::rolls::integer_roll(ctx, body.guid, (spells.len() - 1) as u32);
        let Ok(chosen) = LoadedSpell::load(ctx, spells[pick as usize]) else {
            return;
        };
        let target = if chosen.effects.iter().any(|e| spell::helps_units(e.target)) {
            charmer.guid
        } else if chosen.effects.iter().all(|e| e.target == spell::T_SELF) {
            body.guid
        } else {
            victim.guid
        };
        let request = CastRequest::new(body.guid, chosen.header.spell_id, body.level as u8, target);
        if spell::begin_loaded_cast(ctx, &request, &chosen, CreatureSpellCasterAdmission::Living)
            .is_err()
        {
            return;
        }
        1500
    };
    // An instant cast may itself have ended the charm.
    if let Some(mut active) = held(ctx, body.guid)
        .filter(|row| row.charmer_guid == charmer.guid && row.spell_id == charm.spell_id)
    {
        active.next_cast_ms = now.saturating_add(delay);
        ctx.db.game_charm().charmed_guid().update(active);
    }
}

#[test]
fn controlled_spellbook_excludes_generic_passive_hidden_and_damage_cancelled_spells() {
    let mut spell = crate::Spell::blank(133, "Fireball");
    assert!(!usable(&spell));
    spell.family_name = 3;
    assert!(usable(&spell));
    for attr in [spell::SPELL_ATTR_PASSIVE, 0x80] {
        spell.attributes = attr;
        assert!(!usable(&spell));
    }
    spell.attributes = 0;
    spell.attributes_ex = 0x0002_0000;
    assert!(!usable(&spell));
    spell.attributes_ex = 0;
    spell.aura_interrupt = 1;
    assert!(!usable(&spell));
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
    if melee_victim(ctx, body.guid) != Some(victim.guid)
        && crate::combat::request_attack(ctx, body.guid, victim.guid).is_err()
    {
        return;
    }
    if let Some(body) = unit(ctx, body.guid) {
        let ranged = lyracore_shared::guid::high(charm.charmer_guid) != 0
            && !matches!(body.class(), 1 | 2 | 4 | 11);
        chase(ctx, &body, victim, ranged);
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

/// Creature-controlled casters chase to 25 yards and hold within 30.
fn chase(ctx: &ReducerContext, body: &WorldEntity, victim: &WorldEntity, ranged: bool) {
    if body.map_id != victim.map_id || body.instance_id != victim.instance_id {
        return;
    }
    let (from, to) = (placed(ctx, body), placed(ctx, victim));
    let (dx, dy) = (to.at.x - from.at.x, to.at.y - from.at.y);
    let distance = dx.hypot(dy);
    if in_melee_reach(&from.body, &to.body) || (ranged && distance <= 30.0 && !moving(ctx, body)) {
        let arc = if ranged { 0.5 } else { 0.2 };
        if (dy.atan2(dx) - from.at.orientation).cos() < (arc * 0.5_f32).cos() || moving(ctx, body) {
            if let Some(mut mover) = unit(ctx, body.guid) {
                leg::stop_facing(ctx, &mut mover, (to.at.x, to.at.y));
                mover.update(ctx);
            }
        }
        return;
    }
    let travel = distance
        - if ranged {
            25.0
        } else {
            melee_reach_yd(&from.body, &to.body) * 0.5
        };
    if travel <= 0.5 {
        return;
    }
    let aim = (
        from.at.x + dx / distance * travel,
        from.at.y + dy / distance * travel,
    );
    run_leg(ctx, body, from.at, aim, to.at.z);
}

fn moving(ctx: &ReducerContext, body: &WorldEntity) -> bool {
    let leg = ctx.db.game_creature_spline().guid().find(body.guid);
    crate::world::leg_in_flight(body, leg.as_ref(), crate::time::now_micros(ctx))
}

fn run_leg(
    ctx: &ReducerContext,
    body: &WorldEntity,
    from: crate::world::Position,
    aim: (f32, f32),
    z: f32,
) {
    if spell::is_movement_blocked(ctx, body.guid)
        || spell::is_non_melee_spell_casting(ctx, body.guid)
    {
        return;
    }
    if ctx
        .db
        .game_creature_spline()
        .guid()
        .find(body.guid)
        .is_some_and(|leg| {
            (leg.dx - aim.0).hypot(leg.dy - aim.1) < 1.0
                && crate::world::leg_in_flight(body, Some(&leg), crate::time::now_micros(ctx))
        })
    {
        return;
    }
    let speed = crate::modifiers::effective_move_speed(
        ctx,
        body.guid,
        crate::modifiers::base_run_speed(ctx, body.guid),
    );
    if speed <= 0.0 {
        return;
    }
    let start = (from.x, from.y, from.z);
    let aboard = body.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0;
    let points = if aboard {
        vec![(aim.0, aim.1, z)]
    } else {
        crate::nav::route_path(
            ctx,
            body.map_id,
            body.instance_id,
            start,
            (aim.0, aim.1, z),
            0.0,
        )
        .points
    };
    let travel = lyracore_shared::movement_path::length(start, &points);
    if !travel.is_finite() || travel <= 0.0 {
        return;
    }
    let duration_ms = (travel / speed * 1_000.0) as u32;
    let Some(mover) = unit(ctx, body.guid) else {
        return;
    };
    let course = if aboard {
        if crate::transport::control_deck(ctx, &mover).is_none() {
            return;
        }
        Course::straight(points[0], duration_ms, true)
    } else {
        leg::path_course(ctx, mover.map_id, &points, duration_ms, true)
    };
    leg::start(ctx, mover, course);
}
