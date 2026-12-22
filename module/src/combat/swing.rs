use lyracore_protocol::codec::{SwingContext, WhiteSwing};
use spacetimedb::{reducer, table, ReducerContext, Table, TimeDuration};

use crate::spell::{SpellCastEventKind, SCHOOL_MASK_PHYSICAL};
use crate::{game_item_template, game_spell, game_world_entity, SpellCastEvent, WorldEntity};

use super::folds::SwingRoll;
use super::reach::{in_melee_reach, placed, MeleeBody, Placed};
use super::swing_clock::{parry_haste, Hand, HandStamp, SwingClock};
use super::*;
use crate::{
    game_melee_attack, game_ranged_impact_schedule, CombatEvent, MeleeAttack, MeleeSchedule,
    RangedImpactSchedule,
};

const SHOOT_SPELL_ID: u32 = 5019;

#[reducer]
pub fn tick_melee(ctx: &ReducerContext, _schedule: MeleeSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    crate::pass::run(ctx, || {
        super::regeneration::regenerate_characters(ctx);
        crate::vmap::with_query_cache(|| crate::nav::with_cell_cache(|| melee_pass(ctx)));
    });
}

fn melee_pass(ctx: &ReducerContext) {
    crate::gameobject::lifecycle::advance_deadlines(ctx);
    super::inactive_grid::evade_inactive_grids(ctx);
    leash_pass(ctx);
    ranged_aggro_pass(ctx);
    resolve_swing(ctx);
}

fn leash_pass(ctx: &ReducerContext) {
    let melee = ctx.db.game_melee_attack();
    let now_ms = crate::time::now_ms_u32(ctx);

    // Refresh the shared clock before testing any peer, independent of melee row order.
    let pulse = now_ms % 3_000 < 100;
    if pulse {
        let held: Vec<_> = melee
            .iter()
            .filter(|row| !super::swing_clock::is_character(row.attacker_guid))
            .filter(|row| {
                super::leash::refresh_under_control(now_ms, row.rout_ends_ms, || {
                    let guid = row.attacker_guid;
                    row.rout_remaining_ms.is_some_and(|ms| ms != 0)
                        || crate::spell::is_rooted(ctx, guid)
                        || crate::spell::holds_stun_aura(ctx, guid)
                        || crate::spell::is_fleeing_or_confused(ctx, guid)
                })
            })
            .map(|row| row.attacker_guid)
            .collect();
        for guid in held {
            super::refresh_leash(ctx, guid, 0);
        }
    }
    let mut evaders = Vec::new();
    let mut chasers = Vec::new();
    let mut seeds = Vec::new();
    let mut routs = Vec::new();
    for atk in melee.iter() {
        // A Character's attack has no leash; its guid says so before any read.
        if super::swing_clock::is_character(atk.attacker_guid) {
            continue;
        }
        let Some(attacker) = crate::pass::unit(ctx, atk.attacker_guid) else {
            continue;
        };
        if attacker.is_player() {
            continue;
        }
        // Creature::Update checks the template leash every three seconds (100 ms melee tick).
        if pulse && super::leash::outside_template_leash(ctx, &attacker) {
            evaders.push((attacker.guid, atk.target_guid, atk.pursuit_ends_ms));
            continue;
        }
        let Some(target) = crate::pass::unit(ctx, atk.target_guid) else {
            continue;
        };
        if atk.rout_ends_ms > crate::creatures::ROUT_SPENT_MS {
            routs.push((atk.attacker_guid, atk.target_guid, atk.rout_ends_ms));
        }
        // Reuse the leash pass. A stationary victim never schedules a faster
        // update merely because the clock has passed a deadline.
        if atk.chase_sample.is_some_and(|last| {
            last.due(now_ms)
                && (last.spline_until_ms != 0
                    || last.changed(
                        crate::world::Position::stored(&target).point(),
                        super::is_translating(target.movement_flags),
                    ))
        }) {
            chasers.push((attacker.instance_id, attacker.guid));
        }
        // vmangos `Creature::IsOutOfThreatArea` is false for NO_LEASH_EVADE.
        if attacker.has_trait(lyracore_shared::constants::creature_traits::NO_LEASH_EVADE) {
            continue;
        }
        if atk.pursuit_ends_ms == 0 {
            seeds.push(atk.attacker_guid);
            continue;
        }
        // ThreatContainer checks contenders in order. Only pets and actors
        // without a threat list use the attack victim directly here.
        if (attacker.has_character_owner()
            || attacker.has_trait(lyracore_shared::constants::creature_traits::NO_THREAT_LIST))
            && super::leash::expired(now_ms, atk.pursuit_ends_ms)
            && super::leash::outside_threat_area(ctx, &attacker)(&target)
        {
            evaders.push((atk.attacker_guid, atk.target_guid, atk.pursuit_ends_ms));
        }
    }
    for creature in seeds {
        if let Some(mut row) = melee.attacker_guid().find(creature) {
            row.pursuit_ends_ms = crate::combat::pursuit_deadline_ms(now_ms);
            crate::MeleeAttack::update(ctx, row);
        }
    }
    for (creature, victim, deadline) in evaders {
        // A peer's evade can already have ended or replaced this fight.
        if melee
            .attacker_guid()
            .find(creature)
            .is_some_and(|row| row.target_guid == victim && row.pursuit_ends_ms == deadline)
        {
            evade(ctx, creature);
        }
    }
    for (guid, victim, deadline) in routs {
        if let Some(attack) = melee
            .attacker_guid()
            .find(guid)
            .filter(|a| a.target_guid == victim && a.rout_ends_ms == deadline)
        {
            update_rout(ctx, attack, now_ms);
        }
    }
    if !chasers.is_empty() {
        crate::creatures::cycle::recheck_chases(ctx, now_ms, chasers);
    }
}

// FleeingMovementGenerator.cpp:200–232. Only active time consumes the
// timer. An old build could leave an expired deadline on a live attack
// forever, so only finalize a timer observed running on this build.
pub(crate) fn update_rout(ctx: &ReducerContext, mut attack: MeleeAttack, now: u32) {
    let guid = attack.attacker_guid;
    let paused = attack.rout_remaining_ms.unwrap_or(0);
    if !attack.routing(now) {
        super::engage::finish_rout(ctx, attack);
        return;
    }
    if crate::spell::is_self_movement_suppressed(ctx, guid) || crate::spell::feigns_death(ctx, guid)
    {
        if paused != 0 {
            return;
        }
        attack.rout_remaining_ms = Some(attack.rout_ends_ms.wrapping_sub(now));
    } else if paused != 0 {
        attack.rout_ends_ms = crate::creatures::rout_close_ms(now, paused);
        attack.rout_remaining_ms = Some(0);
    } else if attack.rout_remaining_ms.is_none() {
        attack.rout_remaining_ms = Some(0);
    } else {
        return;
    }
    MeleeAttack::update(ctx, attack);
}

pub(crate) fn evade(ctx: &ReducerContext, creature: u64) {
    // The leash and threat passes choose evaders in batches. An earlier
    // member may already have reset this creature and cleared its fight.
    if !is_engaged(ctx, creature) {
        return;
    }
    if let Some(member) = ctx.db.game_world_entity().guid().find(creature) {
        if member.map_id == 70
            && crate::encounter::dungeons::uldaman::retarget_on_evade(ctx, &member)
        {
            return;
        }
        evade_group_peers(ctx, &member);
    }
    evade_one(ctx, creature);
}

pub(crate) fn evade_group_peers(ctx: &ReducerContext, member: &WorldEntity) {
    use crate::creatures::patrol::{group_peers, living_peer, EVADE_TOGETHER};

    // Like CreatureGroup::OnLeaveCombat, enter each peer's evade mode
    // directly. It must not broadcast the same group event again.
    for source in group_peers(ctx, member.guid, EVADE_TOGETHER) {
        if let Some(guid) = living_peer(ctx, member, source) {
            evade_one(ctx, guid);
        }
    }
    crate::creatures::tick::respawn_on_evade(ctx, member);
}

pub(crate) fn evade_one(ctx: &ReducerContext, creature: u64) {
    stop_casting_for_evade(ctx, creature);
    disengage(ctx, creature);
    finish_evade(ctx, creature);
}

pub(crate) fn finish_evade(ctx: &ReducerContext, creature: u64) {
    if crate::creatures::silithus::idle_on_evade(ctx, creature) {
        return;
    }
    let arrival = crate::creatures::eventai_on_evade(ctx, creature);
    if let Some(mut c) = ctx.db.game_world_entity().guid().find(creature) {
        let regenerates =
            !c.has_trait(lyracore_shared::constants::creature_traits::NO_REGENERATION);
        if regenerates && c.health != c.max_health {
            c.health = c.max_health;
            c.update(ctx);
        }
    }
    if let Some(arrival) = arrival {
        crate::creatures::eventai_arrived_home(ctx, creature, arrival);
    }
}

/// vmangos `CombatStop(true)` interrupts the evading creature's own cast and channel.
pub(crate) fn stop_casting_for_evade(ctx: &ReducerContext, creature: u64) {
    crate::spell::break_channel(ctx, creature);
    super::queued_strike::interrupt_of(ctx, creature);
}

fn ranged_aggro_pass(ctx: &ReducerContext) {
    let melee = ctx.db.game_melee_attack();
    let entities = ctx.db.game_world_entity();

    // Ranged attacks can still be in flight when the hand fires.
    let mut engaged = std::collections::HashSet::new();
    let mut candidates = Vec::new();
    for atk in melee.iter() {
        engaged.insert(atk.attacker_guid);
        if atk.ranged_spell_id != 0 && super::swing_clock::is_character(atk.attacker_guid) {
            let fired = atk.last_swing_ms != 0 || atk.last_offhand_swing_ms != 0;
            candidates.push((atk.attacker_guid, atk.target_guid, fired));
        }
    }
    let mut new_aggro = Vec::new();
    for (source, victim, fired) in candidates {
        if engaged.contains(&victim) {
            continue;
        }
        let (Some(attacker), Some(target)) =
            (entities.guid().find(source), entities.guid().find(victim))
        else {
            continue;
        };
        if attacker.is_player()
            && !target.is_player()
            && !target.dead
            && (target.in_combat() || (fired && within_moving_reach(ctx, &attacker, &target)))
        {
            engaged.insert(target.guid);
            new_aggro.push((target.guid, attacker.guid));
        }
    }
    for (creature, player) in new_aggro {
        engage_passive_creature(ctx, creature, player);
        arm_creature_engagement(ctx, creature, player, false);
    }
}

// Retaliation always allows the leeway, so a fired swing still counts after either unit stops.
fn within_moving_reach(ctx: &ReducerContext, attacker: &WorldEntity, target: &WorldEntity) -> bool {
    let moving = |unit| MeleeBody {
        moving: true,
        ..MeleeBody::of(ctx, unit)
    };
    in_melee_reach(&moving(attacker), &moving(target))
}

// Unit::AttackerStateUpdate calls AttackedBy even on a miss. Waiting for
// the next melee tick lets proximity aggro choose a bystander first.
fn retaliate_to_swing(ctx: &ReducerContext, attacker: &WorldEntity, target: &WorldEntity) {
    if attacker.is_player()
        && !target.is_player()
        && ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(target.guid)
            .is_none()
    {
        engage_passive_creature(ctx, target.guid, attacker.guid);
        arm_creature_engagement(ctx, target.guid, attacker.guid, false);
    }
}

pub(super) fn usable_offhand(ctx: &ReducerContext, unit: &WorldEntity) -> Option<(u32, u32, u32)> {
    let guid = unit.guid;
    if !unit.is_player() {
        return crate::creatures::presentation::has_weapon(ctx, guid, true).then_some((
            0,
            0,
            unit.base_attack_time_ms,
        ));
    }
    equipped_offhand_weapon_damage(ctx, guid)
        .filter(|_| !crate::form::combat_profile(ctx, guid).is_natural())
}

fn swing_context(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
    roll: &SwingRoll,
) -> SwingContext {
    SwingContext {
        can_dodge: roll.can_dodge,
        can_parry: roll.can_parry,
        ..strike_context(ctx, attacker, target)
    }
}

pub(crate) fn strike_context(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
) -> SwingContext {
    use super::attack_table::character_controls;
    SwingContext {
        can_dodge: false,
        can_parry: false,
        pvp: character_controls(ctx, attacker) && character_controls(ctx, target),
        player_max_health: target.is_player().then_some(target.max_health),
    }
}

fn resolve_offhand_swing(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
    weapon: (u32, u32, u32),
    now_ms: u32,
    target_faces_attacker: bool,
) {
    let attacker_guid = attacker.guid;
    let target_guid = target.guid;
    let melee = ctx.db.game_melee_attack();
    crate::pvp::harmed(ctx, attacker, target);

    let range = offhand_damage(ctx, attacker, weapon);
    crate::conformance_rolls::observe_offhand_range(ctx, integer_bounds(range));
    let roll = super::folds::roll_swing_with_range(
        ctx,
        attacker,
        target,
        super::folds::MeleeRange::Off(range),
        None,
        target_faces_attacker,
    );
    let context = swing_context(ctx, attacker, target, &roll);
    let SwingRoll {
        rolled,
        hit_info,
        blocked,
        avoided,
        ..
    } = roll;

    crate::spell::break_stealth(ctx, attacker_guid);

    let school = attacker.melee_school_mask();
    let landed = if school == SCHOOL_MASK_PHYSICAL {
        rolled
    } else {
        crate::spell::apply_resistance(ctx, target_guid, attacker_guid, school, rolled as i32, 0)
            .max(0) as u32
    };
    let damage = resolve_damage(ctx, attacker_guid, target_guid, landed, school, 0)
        .with_avoided_damage(ctx, attacker_guid, avoided);
    let killing_blow = is_killing_blow(ctx, attacker_guid, target, damage.amount());
    roll_daze(
        ctx,
        attacker,
        target,
        damage.amount(),
        target_faces_attacker,
    );

    CombatEvent::insert_swing(
        ctx,
        CombatEvent {
            damage: damage.amount(),
            hit_info: hit_info.wire(),
            killing_blow,
            blocked_amount: blocked,
            school: attacker.melee_school,
            resisted: rolled.saturating_sub(landed),
            ..CombatEvent::signal_at(ctx, attacker, target_guid)
        },
        WhiteSwing {
            offhand: true,
            context,
            absorbed: damage.absorbed(),
            avoided,
            ..Default::default()
        },
    );

    if hit_info == AttackOutcome::Parry {
        parry_haste(ctx, target);
    } else if hit_info == AttackOutcome::Dodge {
        arm_react(ctx, attacker_guid, ReactKind::Overpower);
    }
    let dealt = damage.amount();
    let hit = Hit::weapon(HitSource::OffHand, hit_info == AttackOutcome::Crit)
        .with_block(blocked)
        .on_seated_victim(seated_character(ctx, target_guid));
    let combat_ended = damage
        .land(ctx, attacker_guid, target_guid, hit)
        .combat_ended();
    if dealt > 0 {
        crate::spell::cast::refresh_on_melee_damage(ctx, attacker_guid, target_guid);
    }
    crate::spell::proc::run_unlanded_proc_pass(
        ctx,
        attacker_guid,
        target_guid,
        &hit,
        hit_info,
        (dealt, damage.absorbed()),
    );
    crate::spell::break_auras_on_melee_swing(ctx, attacker_guid);
    if combat_ended {
        if affects_victim(hit_info, dealt, blocked) {
            super::damage_shield::reflect(ctx, attacker_guid, target_guid);
        }
        return;
    }
    if affects_victim(hit_info, dealt, blocked) {
        crate::spell::chance_on_hit::roll_chance_on_hit(
            ctx,
            attacker_guid,
            target_guid,
            crate::items::equip_slot::OFFHAND,
        );
        super::damage_shield::reflect(ctx, attacker_guid, target_guid);
    }

    if arms_revenge(hit_info, blocked) {
        arm_react(
            ctx,
            target_guid,
            ReactKind::Defense {
                attacker: attacker_guid,
                outcome: hit_info,
            },
        );
    }

    if let Some(mut fresh) = melee.attacker_guid().find(attacker_guid) {
        fresh.swing_error = SWING_ERROR_NONE;
        fresh.stamp_offhand(HandStamp {
            last_ms: now_ms,
            interval_ms: melee_swing_interval(ctx, attacker_guid, weapon.2),
        });
        crate::MeleeAttack::update(ctx, fresh);
    }
    retaliate_to_swing(ctx, attacker, target);
}

pub(crate) fn offhand_damage(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    weapon: (u32, u32, u32),
) -> [f32; 2] {
    if !attacker.is_player() {
        let (min, max) = swing_range_ctx(ctx, attacker);
        return [min, max].map(|base| base as f32 * 0.5);
    }
    super::tables::offhand_range(weapon, melee_attack_power(ctx, attacker), |base| {
        crate::spell::bonuses::weapon_damage(ctx, attacker, crate::items::equip_slot::OFFHAND, base)
    })
}

fn integer_bounds([min, max]: [f32; 2]) -> (u32, u32) {
    (min as u32, max.ceil() as u32)
}

pub(crate) fn offhand_swing_range(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    weapon: (u32, u32, u32),
) -> (u32, u32) {
    integer_bounds(offhand_damage(ctx, attacker, weapon))
}

// The longest wait a swing check stores; a slower hand is checked again when it passes.
const MAX_SWING_CHECK_WAIT_MS: u32 = 5_000;

/// A check further ahead than the longest stored wait was stamped before the clock stepped back.
fn swing_check_due(check_ms: u64, realm_ms: u64) -> bool {
    check_ms <= realm_ms || check_ms > stepped_back_after(realm_ms)
}

fn stepped_back_after(realm_ms: u64) -> u64 {
    realm_ms.saturating_add(u64::from(MAX_SWING_CHECK_WAIT_MS))
}

// Visits due rows in the order of this tick's table snapshot, which decides who swings first.
fn resolve_swing(ctx: &ReducerContext) {
    let realm_ms = crate::time::now_ms(ctx);
    let melee = ctx.db.game_melee_attack();
    let checks = melee.by_swing_check();
    if checks.filter(..=realm_ms).next().is_none()
        && checks
            .filter(stepped_back_after(realm_ms).saturating_add(1)..)
            .next()
            .is_none()
    {
        return;
    }
    // An earlier swing in this pass can hasten its defender and wake its check.
    let attackers: Vec<_> = melee.iter().map(|attack| attack.attacker_guid).collect();
    for guid in attackers {
        let Some(atk) = melee.attacker_guid().find(guid) else {
            continue;
        };
        if swing_check_due(atk.swing_check_ms, realm_ms) {
            if let Some(attacker) = resolve_attack(ctx, atk, realm_ms) {
                schedule_swing_check(ctx, guid, &attacker, realm_ms);
            }
        }
    }
}

// Unit::CanAutoAttackTarget holds both hands and extra attacks without dropping the victim.
fn pacified_melee(unit_flags: u32, ranged_spell_id: u32) -> bool {
    ranged_spell_id == 0 && unit_flags & lyracore_shared::constants::unit_flags::PACIFIED != 0
}

// Returns the attacker while its row may remain, for the next swing check.
#[expect(
    clippy::too_many_lines,
    reason = "Keep the ordered swing gates and hand timers in one attack resolution path"
)]
fn resolve_attack(
    ctx: &ReducerContext,
    mut atk: MeleeAttack,
    realm_ms: u64,
) -> Option<WorldEntity> {
    let now_ms = realm_ms as u32;
    let melee = ctx.db.game_melee_attack();
    let entities = ctx.db.game_world_entity();
    let Some(mut attacker) = entities.guid().find(atk.attacker_guid) else {
        crate::MeleeAttack::delete(ctx, atk.attacker_guid);
        return None;
    };
    let Some(mut target) = entities.guid().find(atk.target_guid) else {
        crate::MeleeAttack::delete(ctx, atk.attacker_guid);
        crate::creatures::cycle::pet_lost_victim(ctx, atk.attacker_guid, atk.target_guid);
        return None;
    };

    if crate::encounter::dungeons::maraudon::hidden(&attacker)
        || crate::encounter::dungeons::scholomance::paused(&attacker)
        || crate::creatures::renataki::hidden(&attacker)
        || crate::creatures::stratholme_named::anastari::hidden(&attacker)
    {
        return Some(attacker);
    }
    let invalid_victim =
        !attacker.dead && (target.dead || !crate::combat::may_harm(ctx, &attacker, &target));
    if attacker.dead
        || invalid_victim
        || (atk.ranged_spell_id == 0
            && crate::encounter::dungeons::naxxramas::sapphiron::airborne(ctx, &target))
    {
        let stopped = crate::MeleeAttack::delete(ctx, atk.attacker_guid);
        if stopped && invalid_victim && attacker.is_player() && atk.ranged_spell_id == 0 {
            crate::native::combat::invalid_melee_victim(ctx, attacker.guid, target.dead);
        }
        crate::creatures::cycle::pet_lost_victim(ctx, atk.attacker_guid, atk.target_guid);
        return None;
    }

    // Unit.cpp:290–316 handles extra attacks independently of the AI's
    // auto-attack switch. Neither they nor a scripted bite bypass a phase hold.
    let extra = atk.ranged_spell_id == 0
        && has_extra_attacks(ctx, attacker.guid)
        && (attacker.is_player() || attacker.in_combat());
    let bite = !attacker.is_player()
        && attacker.map_id == 409
        && attacker.entry == 11673
        && !crate::spell::charm::runs_pet_ai(ctx, &attacker);
    let ordinary = attacker.is_player() || crate::creatures::melee_enabled(ctx, &attacker);
    if !ordinary {
        use crate::game_creature_ai_state;
        if !(extra || bite)
            || ctx
                .db
                .game_creature_ai_state()
                .creature_guid()
                .find(attacker.guid)
                .is_some_and(|state| !state.melee_enabled)
        {
            return Some(attacker);
        }
    }
    if !attacker.is_player()
        && (crate::creatures::obsidion::holds_attacks(ctx, &attacker)
            || crate::creatures::doan::holds_attacks(ctx, &attacker)
            || crate::creatures::smite::holds_attacks(ctx, &attacker)
            || crate::creatures::regional_ai::holds_attacks(ctx, &attacker)
            || crate::creatures::aq_actors::holds(ctx, &attacker)
            || crate::creatures::onyxia::holds_attacks(ctx, &attacker)
            || crate::creatures::ouro::submerged(&attacker)
            || crate::instance::molten_core::core_hound::feigning(&attacker)
            || crate::instance::molten_core::ragnaros::holds_attacks(ctx, &attacker))
    {
        return Some(attacker);
    }
    if (!attacker.is_player() && atk.routing(now_ms))
        || pacified_melee(attacker.unit_flags, atk.ranged_spell_id)
        || crate::spell::is_action_blocked(ctx, atk.attacker_guid)
    {
        if ordinary
            && !bite
            && atk.ranged_spell_id == 0
            && !crate::spell::is_non_melee_spell_casting(ctx, attacker.guid)
        {
            delay_blocked_hands(ctx, &atk, &attacker, None, realm_ms);
        }
        return Some(attacker);
    }

    let ranged = if atk.ranged_spell_id != 0 {
        match equipped_ranged_weapon(ctx, atk.attacker_guid) {
            Some(w) => Some(w),
            None => {
                crate::MeleeAttack::end_auto_repeat(ctx, atk.attacker_guid);
                return None;
            }
        }
    } else {
        None
    };

    let clock = SwingClock::of(ctx, atk.attacker_guid);
    let ranged_interval_ms = |delay| ranged_swing_interval(ctx, atk.attacker_guid, delay);
    let ranged_due = ranged.is_some_and(|(_, _, delay, _)| {
        clock.wait_ms(
            Hand::Ranged,
            atk.swing_stamp(),
            || ranged_interval_ms(delay),
            realm_ms,
        ) == 0
    });

    if let Some((_, _, delay, subclass)) = ranged {
        use crate::items::weapon_subclass as ws;
        if attacker.is_player() && is_translating(attacker.movement_flags) {
            if subclass == ws::WAND {
                crate::MeleeAttack::end_auto_repeat(ctx, atk.attacker_guid);
                return None;
            }
            if ranged_due {
                if let Some(mut fresh) = melee.attacker_guid().find(atk.attacker_guid) {
                    let interval_ms = ranged_interval_ms(delay);
                    fresh.stamp_swing(HandStamp {
                        last_ms: now_ms
                            .wrapping_add(RANGED_INITIAL_SHOT_MS)
                            .wrapping_sub(interval_ms)
                            .max(1),
                        interval_ms,
                    });
                    crate::MeleeAttack::update(ctx, fresh);
                }
            }
            return Some(attacker);
        }
    }

    // Unit::UpdateMeleeAttackingState holds normal swings through casts and channels.
    if ranged.is_none()
        && !extra
        && !bite
        && crate::spell::is_non_melee_spell_casting(ctx, attacker.guid)
    {
        return Some(attacker);
    }
    let attacker_placed = placed(ctx, &attacker);
    // A Character a leg moves, such as a Charge, neither swings nor reports until it lands.
    if ranged.is_none() && attacker.is_player() && attacker_placed.in_flight {
        return Some(attacker);
    }
    let target_placed = placed(ctx, &target);
    let dist_sq = attacker_placed.at.dist_sq(&target_placed.at);
    let target_faces_attacker = super::attack_table::faces(target_placed.at, attacker_placed.at);
    if attacker.map_id == 209 && attacker.entry == 7607 && ranged.is_none() && !extra {
        let ready = clock.wait_ms(
            Hand::Main,
            atk.swing_stamp(),
            || effective_swing_time(ctx, &attacker),
            realm_ms,
        ) == 0;
        crate::encounter::dungeons::zulfarrak::weegli_attack(
            ctx,
            &attacker,
            target.guid,
            ready,
            in_melee_reach(&attacker_placed.body, &target_placed.body),
        );
    }
    let block = swing_blocked(
        ctx,
        &attacker,
        &attacker_placed,
        target.guid,
        &target_placed,
        ranged.is_some(),
        dist_sq,
    );
    // molten_core.cpp:239–246 checks only readiness and reach for Vicious
    // Bite. A held extra attack still requires facing and spends the hand first.
    if bite && (!extra || block.is_some()) {
        if in_melee_reach(&attacker_placed.body, &target_placed.body)
            && clock.wait_ms(
                Hand::Main,
                atk.swing_stamp(),
                || effective_swing_time(ctx, &attacker),
                realm_ms,
            ) == 0
        {
            let _ = crate::spell::cast_triggered(
                ctx,
                attacker.guid,
                19319,
                attacker.level as u8,
                target.guid,
            );
            stamp_main_hand(ctx, &attacker, now_ms);
            super::engage::enter_hit_combat(ctx, attacker.guid, target.guid);
        }
        return Some(attacker);
    }
    if let Some(block) = block {
        if ranged_due {
            crate::MeleeAttack::end_auto_repeat(ctx, atk.attacker_guid);
            return None;
        }
        if ordinary && ranged.is_none() {
            delay_blocked_hands(ctx, &atk, &attacker, Some(block.swing_error()), realm_ms);
        }
        return Some(attacker);
    }

    if let Some(weapon) = ranged {
        if ranged_due {
            fire_ranged_shot(
                ctx,
                &attacker,
                &target,
                weapon,
                atk.ranged_spell_id,
                dist_sq,
                now_ms,
            );
        }
        return Some(attacker);
    }

    if extra {
        if !spend_extra_attacks(ctx, &attacker, &target, now_ms) {
            return Some(attacker);
        }
        atk = melee.attacker_guid().find(attacker.guid)?;
        // Extra-hit callbacks can interrupt or replace the creature's queued strike.
        if !attacker.is_player() {
            attacker = entities.guid().find(attacker.guid)?;
            if attacker.dead {
                return None;
            }
            // A proc can change posture, too. Do not leak an off-hand swing.
            if bite || !crate::creatures::melee_enabled(ctx, &attacker) {
                return Some(attacker);
            }
        }
        target = entities.guid().find(target.guid)?;
        if target.dead
            || atk.target_guid != target.guid
            || atk.ranged_spell_id != 0
            || crate::spell::is_non_melee_spell_casting(ctx, attacker.guid)
        {
            return Some(attacker);
        }
    }

    let main = clock.remaining_ms(
        Hand::Main,
        atk.swing_stamp(),
        || effective_swing_time(ctx, &attacker),
        realm_ms,
    );
    let off = usable_offhand(ctx, &attacker).map(|weapon| {
        let wait = clock.remaining_ms(
            Hand::Off,
            atk.offhand_stamp(),
            || melee_swing_interval(ctx, attacker.guid, weapon.2),
            realm_ms,
        );
        (weapon, wait)
    });
    // Unit.cpp:309–316,435–451 clamps expired timers to zero. After a cast
    // holds both hands, the main hand fires first even if the off hand was due
    // earlier. Keep the existing signed-deadline ordering for player swings.
    const ATTACK_DISPLAY_DELAY: u32 = 200;
    let delay = HandStamp {
        last_ms: now_ms,
        interval_ms: ATTACK_DISPLAY_DELAY,
    };
    if main <= 0 && (!attacker.is_player() || off.is_none_or(|(_, wait)| main <= wait)) {
        if off.is_some_and(|(_, wait)| wait < i64::from(ATTACK_DISPLAY_DELAY)) {
            atk.stamp_offhand(delay);
            MeleeAttack::update(ctx, atk);
        }
        fire_melee_swing(
            ctx,
            &attacker,
            &target,
            now_ms,
            false,
            target_faces_attacker,
        );
    } else if let Some((weapon, _)) = off.filter(|(_, wait)| *wait <= 0) {
        if main < i64::from(ATTACK_DISPLAY_DELAY) {
            atk.stamp_swing(delay);
            MeleeAttack::update(ctx, atk);
        }
        resolve_offhand_swing(
            ctx,
            &attacker,
            &target,
            weapon,
            now_ms,
            target_faces_attacker,
        );
    } else {
        return Some(attacker);
    }
    if attacker.entry == 11583 && !attacker.is_player() {
        crate::creatures::nefarian::after_melee(ctx, &attacker);
    }
    Some(attacker)
}

/// Stamps the earliest Realm Clock ms at which a hand or a held Extra Attack is due.
fn schedule_swing_check(
    ctx: &ReducerContext,
    attacker_guid: u64,
    attacker: &WorldEntity,
    realm_ms: u64,
) {
    let melee = ctx.db.game_melee_attack();
    let Some(atk) = melee.attacker_guid().find(attacker_guid) else {
        return;
    };
    let hands = if has_extra_attacks(ctx, attacker_guid) {
        SwingHands::HeldExtraAttack
    } else if atk.ranged_spell_id != 0 {
        SwingHands::Ranged {
            delay_ms: equipped_ranged_weapon(ctx, attacker_guid).map(|(_, _, delay, _)| delay),
        }
    } else {
        SwingHands::Melee {
            off_hand_delay_ms: usable_offhand(ctx, attacker).map(|(_, _, delay)| delay),
        }
    };
    // Folded only for a hand whose deciding stamp carries no interval.
    let interval_ms = |hand, delay_ms| match hand {
        Hand::Main => effective_swing_time(ctx, attacker),
        Hand::Off => melee_swing_interval(ctx, attacker_guid, delay_ms),
        Hand::Ranged => ranged_swing_interval(ctx, attacker_guid, delay_ms),
    };
    let clock = SwingClock::of(ctx, attacker_guid);
    let wait_ms = swing_check_wait_ms(realm_ms, &atk, hands, &clock, interval_ms);
    // A due hand keeps the row's past check, so a held swing retries each tick without a write.
    if wait_ms == 0 {
        return;
    }
    atk.schedule_check(ctx, realm_ms.saturating_add(u64::from(wait_ms)));
}

/// What an attack's next swing check waits on, read when the check is stamped.
#[derive(Clone, Copy)]
enum SwingHands {
    HeldExtraAttack,
    /// `None` when no ranged weapon is equipped, which the next pass ends.
    Ranged {
        delay_ms: Option<u32>,
    },
    Melee {
        off_hand_delay_ms: Option<u32>,
    },
}

/// The ms until the earliest due hand, at most `MAX_SWING_CHECK_WAIT_MS`; 0 is due now.
/// `interval_ms` gives a hand's current interval from its weapon delay.
fn swing_check_wait_ms(
    realm_ms: u64,
    atk: &MeleeAttack,
    hands: SwingHands,
    clock: &SwingClock,
    interval_ms: impl Fn(Hand, u32) -> u32,
) -> u32 {
    match hands {
        SwingHands::HeldExtraAttack => 0,
        SwingHands::Ranged { delay_ms } => delay_ms.map_or(0, |delay_ms| {
            let current_ms = || interval_ms(Hand::Ranged, delay_ms);
            clock.wait_ms(Hand::Ranged, atk.swing_stamp(), current_ms, realm_ms)
        }),
        SwingHands::Melee { off_hand_delay_ms } => {
            let main_ms = || interval_ms(Hand::Main, 0);
            let main_wait_ms = clock.wait_ms(Hand::Main, atk.swing_stamp(), main_ms, realm_ms);
            off_hand_delay_ms.map_or(main_wait_ms, |delay_ms| {
                let off_hand_ms = || interval_ms(Hand::Off, delay_ms);
                main_wait_ms.min(clock.wait_ms(
                    Hand::Off,
                    atk.offhand_stamp(),
                    off_hand_ms,
                    realm_ms,
                ))
            })
        }
    }
    .min(MAX_SWING_CHECK_WAIT_MS)
}

/// A Character that starts moving has its Auto Shot checked next tick; vmangos stops a wand at once.
pub(crate) fn character_moved(ctx: &ReducerContext, old: &WorldEntity, character: &WorldEntity) {
    if is_translating(old.movement_flags) || !is_translating(character.movement_flags) {
        return;
    }
    let auto_repeat = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(character.guid)
        .is_some_and(|atk| atk.ranged_spell_id != 0);
    if auto_repeat {
        crate::MeleeAttack::wake(ctx, character.guid);
    }
}

/// Main-hand swings granted by an extra-attack effect; the next melee tick spends them. They belong
/// to the melee auto-attack: stopping it drops them.
#[table(accessor = game_extra_attack, name = "volatile_game_extra_attack")]
pub struct ExtraAttack {
    #[primary_key]
    pub attacker_guid: u64,
    pub count: u8,
}

crate::outside_table_catalog!(game_extra_attack);

fn reckoning_count(held: u8) -> Option<u8> {
    (held < 4).then(|| held + 1)
}

// PaladinReckoningScript banks swings even before the paladin starts attacking.
pub(crate) fn reckoning(ctx: &ReducerContext, guid: u64) {
    let attacks = ctx.db.game_extra_attack();
    if let Some(mut held) = attacks.attacker_guid().find(guid) {
        let Some(count) = reckoning_count(held.count) else {
            return;
        };
        held.count = count;
        attacks.attacker_guid().update(held);
    } else {
        attacks.insert(ExtraAttack {
            attacker_guid: guid,
            count: 1,
        });
    }
    crate::MeleeAttack::wake(ctx, guid);
}

// vmangos SPELL_EFFECT_ADD_EXTRA_ATTACKS: a unit that still holds Extra Attacks gains none.
pub(crate) fn grant_extra_attacks(ctx: &ReducerContext, guid: u64, count: i32) -> bool {
    let alive = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .is_some_and(|unit| !unit.dead);
    let meleeing = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(guid)
        .is_some_and(|atk| atk.ranged_spell_id == 0);
    if !alive || !meleeing || count <= 0 || has_extra_attacks(ctx, guid) {
        return false;
    }
    ctx.db.game_extra_attack().insert(ExtraAttack {
        attacker_guid: guid,
        count: count.min(i32::from(u8::MAX)) as u8,
    });
    crate::MeleeAttack::wake(ctx, guid);
    true
}

pub(crate) fn has_extra_attacks(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_extra_attack()
        .attacker_guid()
        .find(guid)
        .is_some()
}

pub(crate) fn drop_extra_attacks(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_extra_attack().attacker_guid().delete(guid);
}

// Spends each Extra Attack after its swing, so a proc mid-swing grants none (vmangos).
// Returns false when the engagement ended.
fn spend_extra_attacks(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
    now_ms: u32,
) -> bool {
    let held = ctx.db.game_extra_attack();
    let entities = ctx.db.game_world_entity();
    let meleeing = || {
        ctx.db
            .game_melee_attack()
            .attacker_guid()
            .find(attacker.guid)
            .is_some()
    };
    loop {
        if !has_extra_attacks(ctx, attacker.guid) {
            return meleeing();
        }
        let (Some(attacker), Some(target)) = (
            entities.guid().find(attacker.guid),
            entities.guid().find(target.guid),
        ) else {
            drop_extra_attacks(ctx, attacker.guid);
            return false;
        };
        if attacker.dead || target.dead {
            drop_extra_attacks(ctx, attacker.guid);
            continue;
        }
        let faces = super::attack_table::target_faces(ctx, &attacker, &target);
        fire_melee_swing(ctx, &attacker, &target, now_ms, true, faces);
        let Some(mut extra) = held.attacker_guid().find(attacker.guid) else {
            return meleeing();
        };
        extra.count = extra.count.saturating_sub(1);
        if extra.count == 0 {
            drop_extra_attacks(ctx, attacker.guid);
        } else {
            held.attacker_guid().update(extra);
        }
    }
}

fn swing_blocked(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    attacker_placed: &Placed,
    target_guid: u64,
    target_placed: &Placed,
    is_ranged: bool,
    dist_sq: f32,
) -> Option<SwingBlock> {
    if !is_ranged {
        if !in_melee_reach(&attacker_placed.body, &target_placed.body) {
            return Some(SwingBlock::OutOfRange);
        }
        let from = attacker_placed.at;
        let to = target_placed.at;
        return (!melee_facing(from.orientation, to.x - from.x, to.y - from.y))
            .then_some(SwingBlock::BadFacing);
    }
    if dist_sq > RANGED_RANGE_SQ {
        return Some(SwingBlock::OutOfRange);
    }
    if dist_sq < MELEE_RANGE_SQ {
        return Some(SwingBlock::TooClose);
    }
    if !crate::nav::unit_los(
        ctx,
        attacker,
        attacker_placed.at.point(),
        target_guid,
        target_placed.at.point(),
    ) {
        return Some(SwingBlock::NoLineOfSight);
    }
    if attacker.is_player()
        && !crate::geometry::is_facing(
            attacker_placed.at.x,
            attacker_placed.at.y,
            attacker_placed.at.orientation,
            target_placed.at.x,
            target_placed.at.y,
        )
    {
        return Some(SwingBlock::BadFacing);
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SwingBlock {
    OutOfRange,
    TooClose,
    NoLineOfSight,
    BadFacing,
}

impl SwingBlock {
    /// 1.12 has no swing message for line of sight (vmangos `Unit::CanAutoAttackTarget`).
    fn swing_error(self) -> u8 {
        match self {
            Self::OutOfRange => SWING_ERROR_NOT_IN_RANGE,
            Self::BadFacing => SWING_ERROR_BAD_FACING,
            Self::TooClose | Self::NoLineOfSight => SWING_ERROR_NONE,
        }
    }
}

// Unit::CanAutoAttackTarget checks the horizontal center distance and
// the same 120-degree arc for creatures and Characters. Only ranged attacks
// above require a sight ray.
fn melee_facing(orientation: f32, dx: f32, dy: f32) -> bool {
    dx * dx + dy * dy <= 1.4 * 1.4
        || crate::geometry::in_arc(orientation, (dx, dy), std::f32::consts::TAU / 3.0)
}

fn retry_delay_ms(now: u64) -> u32 {
    let interval = crate::time::SPELL_BATCH_MS;
    (interval - now % interval).max(100) as u32
}

// Unit::DelayAutoAttacks delays only the hands that were ready. A cast
// suspends the check itself, while pacification delays it without an error.
fn delay_blocked_hands(
    ctx: &ReducerContext,
    atk: &MeleeAttack,
    attacker: &WorldEntity,
    error: Option<u8>,
    realm_ms: u64,
) {
    let clock = SwingClock::of(ctx, attacker.guid);
    let main = clock.wait_ms(
        Hand::Main,
        atk.swing_stamp(),
        || effective_swing_time(ctx, attacker),
        realm_ms,
    ) == 0;
    let off = usable_offhand(ctx, attacker).is_some_and(|(_, _, delay)| {
        clock.wait_ms(
            Hand::Off,
            atk.offhand_stamp(),
            || melee_swing_interval(ctx, attacker.guid, delay),
            realm_ms,
        ) == 0
    });
    if !main && !off {
        return;
    }
    let delay = retry_delay_ms(realm_ms);
    let Some(mut fresh) = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(attacker.guid)
        .filter(|row| row.target_guid == atk.target_guid && row.ranged_spell_id == 0)
    else {
        return;
    };
    if attacker.is_player() {
        super::swing_clock::delay_ready_hands(ctx, attacker.guid, realm_ms, delay, main, off);
        let Some(error) = error.filter(|&code| code != fresh.swing_error) else {
            return;
        };
        fresh.swing_error = error;
    } else {
        let retry = HandStamp {
            last_ms: (realm_ms as u32).max(1),
            interval_ms: delay,
        };
        if main {
            fresh.stamp_swing(retry);
        }
        if off {
            fresh.stamp_offhand(retry);
        }
    }
    MeleeAttack::update(ctx, fresh);
}

fn arms_revenge(hit_info: AttackOutcome, blocked: u32) -> bool {
    let avoided = match hit_info {
        AttackOutcome::Dodge | AttackOutcome::Parry | AttackOutcome::Block => true,
        AttackOutcome::Normal
        | AttackOutcome::Crit
        | AttackOutcome::Miss
        | AttackOutcome::Glancing
        | AttackOutcome::Crushing
        | AttackOutcome::Immune
        | AttackOutcome::Resist
        | AttackOutcome::Evade => false,
    };
    avoided || blocked > 0
}

// Unit::RollDazeOutcome. ChrRaces.dbc field 11 names 1604 for every playable race,
// also the default for non-player victims.
const DAZE: u32 = 1604;

fn daze_chance_bp(level: u32, melee: u32, defense: u32) -> u32 {
    let base = 50 + 65 * level.min(30);
    (i64::from(base) + 20 * (i64::from(melee) - i64::from(defense))).clamp(0, 4000) as u32
}

fn can_daze(
    attacker: &WorldEntity,
    damage: u32,
    facing: bool,
    charmed: impl FnOnce() -> bool,
) -> bool {
    damage != 0 && !facing && !attacker.is_player() && attacker.owner_guid == 0 && !charmed()
}

fn roll_daze(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
    damage: u32,
    target_faces_attacker: bool,
) {
    use crate::conformance_rolls::{draw, RollStream};
    use crate::creatures::catalogue::game_creature_defense;

    if !can_daze(attacker, damage, target_faces_attacker, || {
        crate::spell::charm::held(ctx, attacker.guid).is_some()
    }) {
        return;
    }
    let defense = if !target.is_player()
        && ctx
            .db
            .game_creature_defense()
            .entry()
            .find(target.entry)
            .is_some_and(|flags| flags.no_defense)
    {
        0
    } else {
        crate::skill::effective_defense_skill(ctx, target)
    };
    let melee = crate::skill::skill_cap_for_level(attacker.level);
    let chance = daze_chance_bp(target.level, melee, defense);
    if chance != 0 && draw(ctx, RollStream::Swing(attacker.guid)) % 10_000 < chance {
        let _ = crate::spell::cast_triggered(
            ctx,
            attacker.guid,
            DAZE,
            attacker.level as u8,
            target.guid,
        );
    }
}

fn report_melee_interrupt(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    queued_spell: u32,
    failure_reason: u8,
) {
    SpellCastEvent::insert(
        ctx,
        SpellCastEvent {
            is_interrupted: true,
            failure_reason,
            ..SpellCastEvent::signal_at(ctx, attacker, queued_spell, SpellCastEventKind::Interrupt)
        },
    );
}

// vmangos AttackerStateUpdate; an extra attack never fires the queued strike.
fn fire_melee_swing(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
    now_ms: u32,
    extra: bool,
    target_faces_attacker: bool,
) {
    let attacker_guid = attacker.guid;
    let target_guid = target.guid;
    // vmangos UpdateMeleeAttackingState flags a Character's swing, landed or not; DealDamage flags
    // a pet's owner.
    crate::pvp::harmed(ctx, attacker, target);

    let mut queued_spell = if extra { 0 } else { attacker.next_swing_spell };
    if queued_spell != 0 && !attacker.is_player() {
        // Preserve the physical strike fold (including Cleave chains). Other
        // spells need their actual effects, with one hit roll for the whole cast.
        use crate::spell::cast::resolve::MeleeLaunch;
        match crate::spell::LoadedSpell::load(ctx, queued_spell) {
            Ok(spell)
                if spell.uses_strike_damage() || spell.creature_melee_spell(attacker_guid) =>
            {
                // Consume before callbacks can grant extra attacks or queue another spell.
                super::queued_strike::clear(ctx, attacker_guid);
                match spell.finish_melee_spell(ctx, attacker, target_guid) {
                    Ok(MeleeLaunch::WeaponStrike) => {}
                    Ok(MeleeLaunch::Resolved) => {
                        stamp_main_hand(ctx, attacker, now_ms);
                        return;
                    }
                    Err(refusal) => {
                        report_melee_interrupt(
                            ctx,
                            attacker,
                            queued_spell,
                            refusal.reason.failure_code(),
                        );
                        // Unit::AttackerStateUpdate falls through to a normal swing.
                        queued_spell = 0;
                    }
                }
            }
            _ => {
                super::queued_strike::interrupt_of(ctx, attacker_guid);
                queued_spell = 0;
            }
        }
    }
    let queued_header = ctx.db.game_spell().spell_id().find(queued_spell);
    let paid_cost = (queued_spell != 0)
        .then(|| super::queued_strike::charge(ctx, attacker, queued_spell, queued_header.as_ref()))
        .flatten();
    let swing_is_spell = paid_cost.is_some();
    let strike = swing_is_spell.then(|| super::queued_strike::QueuedStrike {
        damage: queued_header
            .as_ref()
            .map_or_else(Default::default, |strike| {
                super::queued_strike::damage(ctx, attacker, strike)
            }),
        spell: DeliveredSpell::queued_strike(queued_header.as_ref()),
    });

    let roll = roll_swing(ctx, attacker, target, strike, target_faces_attacker);
    let context = swing_context(ctx, attacker, target, &roll);
    let SwingRoll {
        mut rolled,
        hit_info,
        blocked,
        avoided,
        ..
    } = roll;
    let fired = swing_is_spell.then_some(FiredStrike {
        spell_id: queued_spell,
        header: queued_header.as_ref(),
        paid_cost: paid_cost.unwrap_or(0),
    });
    let chained = strike.map_or_else(Vec::new, |strike| {
        roll_chained_strikes(ctx, attacker, target_guid, queued_header.as_ref(), strike)
    });

    // A queued spell needs its charged modifiers through every roll, including Cleave's chain.
    if let (Some(strike), Some(header)) = (strike, queued_header.as_ref()) {
        crate::spell::ModifierCharges::used_by(ctx, attacker, header, || {
            let reads_crit = |unit: &WorldEntity, outcome| {
                crate::spell::weapon_reads_crit(outcome, unit.is_player() && !unit.is_standing_up())
            };
            crate::spell::ModifiedCast {
                began_at: crate::time::now(ctx),
                pays_cost: attacker.pays_cost_in(header.power_type),
                rolls_crit: !strike.spell.cannot_crit
                    && (reads_crit(target, hit_info)
                        || chained
                            .iter()
                            .any(|hit| reads_crit(&hit.target, hit.hit_info))),
            }
        })
        .spend(ctx);
    }

    if hit_info == AttackOutcome::Dodge {
        arm_react(ctx, attacker_guid, ReactKind::Overpower);
    }

    let seal = (rolled > 0).then(|| seal_holy_on_swing(ctx, attacker, target_guid));
    // A creature's magic melee is resisted as vmangos `CalculateDamageAbsorbAndResist` does.
    let school_mask = attacker.melee_school_mask();
    let dealt_mask = fired.map_or(school_mask, FiredStrike::school_mask);
    let mut resisted = 0;
    if school_mask != SCHOOL_MASK_PHYSICAL && dealt_mask == school_mask {
        let landed = crate::spell::apply_resistance(
            ctx,
            target_guid,
            attacker_guid,
            school_mask,
            rolled as i32,
            0,
        )
        .max(0) as u32;
        resisted = rolled.saturating_sub(landed);
        rolled = landed;
    }

    if !extra && attacker.is_player() {
        super::queued_strike::clear(ctx, attacker_guid);
    }

    crate::spell::break_stealth(ctx, attacker_guid);

    let damage = resolve_damage(
        ctx,
        attacker_guid,
        target_guid,
        rolled,
        dealt_mask,
        if swing_is_spell { queued_spell } else { 0 },
    )
    .with_avoided_damage(ctx, attacker_guid, avoided);

    // vmangos reports a queued strike before the damage lands, so a killing blow follows it.
    if swing_is_spell {
        let cooldown_ms = queued_header.as_ref().map_or(0, |header| {
            crate::spell::cast::cooldown::start_strike_recovery(ctx, attacker, header)
        });
        send_strike_go(
            ctx,
            SpellCastEvent {
                target_guid,
                is_completion: true,
                damage: damage.amount(),
                absorbed: damage.absorbed(),
                is_crit: hit_info == AttackOutcome::Crit,
                swing_hit_info: hit_info.wire(),
                cooldown_ms,
                blocked_amount: blocked,
                strike_swing_report: super::queued_strike::swing_report(queued_header.as_ref())
                    as u8,
                ..SpellCastEvent::signal_at(ctx, attacker, queued_spell, SpellCastEventKind::Go)
            },
            hit_info,
            context,
            &chained,
        );
        if let Some(header) = queued_header.as_ref() {
            let hits = std::iter::once((target, hit_info))
                .chain(chained.iter().map(|hit| (&hit.target, hit.hit_info)));
            super::queued_strike::knock_back(ctx, attacker, target_guid, header, hits);
        }
    } else {
        roll_daze(
            ctx,
            attacker,
            target,
            damage.amount(),
            target_faces_attacker,
        );
    }
    CombatEvent::insert_swing(
        ctx,
        CombatEvent {
            damage: damage.amount(),
            hit_info: hit_info.wire(),
            killing_blow: is_killing_blow(ctx, attacker_guid, target, damage.amount()),
            blocked_amount: blocked,
            spell_swing: swing_is_spell,
            school: attacker.melee_school,
            resisted,
            ..CombatEvent::signal_at(ctx, attacker, target_guid)
        },
        WhiteSwing {
            context,
            absorbed: damage.absorbed(),
            avoided,
            ..Default::default()
        },
    );
    if !swing_is_spell && hit_info == AttackOutcome::Parry {
        parry_haste(ctx, target);
    }
    let combat_ended = land_main_hand(
        ctx,
        attacker_guid,
        target_guid,
        fired.map_or(MainHandHit::White, MainHandHit::Victim),
        hit_info,
        damage,
        blocked,
    );
    if let Some(fired) = fired {
        for unit in chained {
            land_chained_strike(ctx, attacker, fired, unit);
        }
    } else {
        // A queued spell uses the cast interrupt rules instead.
        crate::spell::break_auras_on_melee_swing(ctx, attacker_guid);
    }
    if combat_ended {
        return;
    }
    if seal.is_some_and(|(points, spell_id)| {
        points > 0 && land_seal(ctx, attacker_guid, target_guid, points, spell_id)
    }) {
        return;
    }

    stamp_main_hand(ctx, attacker, now_ms);

    // Enter combat after entity writes so a stale snapshot cannot erase the flag.
    super::engage::enter_hit_combat(ctx, attacker_guid, target_guid);
    retaliate_to_swing(ctx, attacker, target);
}

fn stamp_main_hand(ctx: &ReducerContext, attacker: &WorldEntity, now_ms: u32) {
    let melee = ctx.db.game_melee_attack();
    let attacker_guid = attacker.guid;
    // Read the interval after the swing so haste it procs speeds the next one.
    if let Some(mut fresh) = melee.attacker_guid().find(attacker_guid) {
        fresh.stamp_swing(HandStamp {
            last_ms: now_ms,
            interval_ms: effective_swing_time(ctx, attacker),
        });
        fresh.swing_error = SWING_ERROR_NONE;
        crate::MeleeAttack::update(ctx, fresh);
    }
}

/// A queued strike that fires with the swing; `header` is `None` when its Spell row is gone.
#[derive(Clone, Copy)]
struct FiredStrike<'a> {
    spell_id: u32,
    header: Option<&'a crate::Spell>,
    /// The cost the attacker paid when the swing fired.
    paid_cost: u32,
}

impl FiredStrike<'_> {
    fn school_mask(self) -> u8 {
        self.header.map_or(SCHOOL_MASK_PHYSICAL, |spell| {
            crate::spell::damage_school_mask(spell.school_mask)
        })
    }

    fn weapon_procs(self) -> bool {
        self.header
            .is_some_and(|spell| spell.cast_flags & crate::spell::CAST_FLAG_WEAPON_PROCS != 0)
    }
}

/// What one main-hand hit lands: a white swing, or a queued strike on its victim or a chained unit.
#[derive(Clone, Copy)]
enum MainHandHit<'a> {
    White,
    Victim(FiredStrike<'a>),
    Chained(FiredStrike<'a>),
}

impl<'a> MainHandHit<'a> {
    fn strike(self) -> Option<FiredStrike<'a>> {
        match self {
            Self::White => None,
            Self::Victim(strike) | Self::Chained(strike) => Some(strike),
        }
    }

    fn hit(self, crit: bool) -> Hit {
        match self {
            Self::White => Hit::weapon(HitSource::MainHand, crit),
            Self::Victim(strike) => Hit::spell(HitSource::MainHand, strike.spell_id, crit),
            Self::Chained(strike) => {
                Hit::spell(HitSource::MainHand, strike.spell_id, crit).as_secondary_target()
            }
        }
    }
}

/// A unit past the victim that a queued strike's chain reached, with its own swing roll.
struct ChainedStrike {
    target: WorldEntity,
    rolled: u32,
    hit_info: AttackOutcome,
    blocked: u32,
}

// vmangos casts the queued Spell at the victim; each unit its chain reaches rolls its own hit.
fn roll_chained_strikes(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    victim_guid: u64,
    header: Option<&crate::Spell>,
    strike: super::queued_strike::QueuedStrike,
) -> Vec<ChainedStrike> {
    let Some(header) = header else {
        return Vec::new();
    };
    let entities = ctx.db.game_world_entity();
    crate::spell::queued_strike_chain(ctx, attacker.guid, victim_guid, header)
        .into_iter()
        .filter_map(|guid| entities.guid().find(guid))
        .map(|target| {
            let faces = super::attack_table::target_faces(ctx, attacker, &target);
            let SwingRoll {
                rolled,
                hit_info,
                blocked,
                ..
            } = roll_swing(ctx, attacker, &target, Some(strike), faces);
            ChainedStrike {
                target,
                rolled,
                hit_info,
                blocked,
            }
        })
        .collect()
}

/// Sends the queued strike's GO; a chain's GO lists the victim and every unit it reached.
fn send_strike_go(
    ctx: &ReducerContext,
    row: SpellCastEvent,
    hit_info: AttackOutcome,
    context: SwingContext,
    chained: &[ChainedStrike],
) {
    let delivery = crate::native::spell::GoDelivery::Strike {
        context,
        launched: !chained.is_empty(),
    };
    if chained.is_empty() {
        SpellCastEvent::insert_at(ctx, row, delivery);
        return;
    }
    let units: Vec<(u64, u8)> = std::iter::once((row.target_guid, hit_info))
        .chain(chained.iter().map(|unit| (unit.target.guid, unit.hit_info)))
        .map(|(unit, outcome)| (unit, crate::spell::cast::resolve::cast_miss(outcome, true)))
        .collect();
    crate::native::spell::cast_launch(ctx, &row, None, &units, false, crate::spell::CAST_MISS_NONE);
    SpellCastEvent::insert_at(ctx, row, delivery);
}

// vmangos Spell::DoAllEffectOnTarget: a unit other than the victim gets a damage log, no swing.
fn land_chained_strike(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    strike: FiredStrike,
    unit: ChainedStrike,
) {
    let target_guid = unit.target.guid;
    crate::pvp::harmed(ctx, attacker, &unit.target);
    if unit.hit_info == AttackOutcome::Dodge {
        arm_react(ctx, attacker.guid, ReactKind::Overpower);
    }
    let damage = resolve_damage(
        ctx,
        attacker.guid,
        target_guid,
        unit.rolled,
        strike.school_mask(),
        strike.spell_id,
    );
    SpellCastEvent::insert(
        ctx,
        SpellCastEvent {
            target_guid,
            damage: damage.amount(),
            absorbed: damage.absorbed(),
            blocked_amount: unit.blocked,
            is_crit: unit.hit_info == AttackOutcome::Crit,
            school: strike
                .header
                .map_or(0, |spell| crate::spell::school_index(spell.school_mask)),
            is_proc_log: true,
            ..SpellCastEvent::signal_at(ctx, attacker, strike.spell_id, SpellCastEventKind::ProcLog)
        },
    );
    land_main_hand(
        ctx,
        attacker.guid,
        target_guid,
        MainHandHit::Chained(strike),
        unit.hit_info,
        damage,
        unit.blocked,
    );
    enter_combat(ctx, target_guid);
}

/// Lands a resolved main-hand hit with its threat, procs and reflection; true when it ended combat.
fn land_main_hand(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
    swing: MainHandHit,
    hit_info: AttackOutcome,
    damage: super::damage::ResolvedDamage,
    blocked: u32,
) -> bool {
    let dealt = damage.amount();
    let hit = swing
        .hit(hit_info == AttackOutcome::Crit)
        .with_block(blocked)
        .on_seated_victim(seated_character(ctx, target_guid));
    let strike = swing.strike();
    if let Some((header, paid_cost)) = strike
        .filter(|strike| strike.paid_cost > 0)
        .and_then(|strike| strike.header.map(|header| (header, strike.paid_cost)))
    {
        let miss = crate::spell::cast::resolve::cast_miss(hit_info, true);
        crate::spell::refund_avoided_cost(ctx, attacker_guid, header, paid_cost, miss);
    }
    // vmangos adds a queued strike's table threat unless it was avoided or refused as immune.
    if let Some(strike) = strike.filter(|_| !hit_info.is_avoided()) {
        crate::threat::add_table_threat(
            ctx,
            attacker_guid,
            strike.spell_id,
            &[(target_guid, crate::threat::EVERY_EFFECT)],
        );
    }
    let combat_ended = damage
        .land(ctx, attacker_guid, target_guid, hit)
        .combat_ended();
    // vmangos `Unit::DealMeleeDamage` refreshes Judgements; a queued strike is a Spell.
    if strike.is_none() && dealt > 0 {
        crate::spell::cast::refresh_on_melee_damage(ctx, attacker_guid, target_guid);
    }
    crate::spell::proc::run_unlanded_proc_pass(
        ctx,
        attacker_guid,
        target_guid,
        &hit,
        hit_info,
        (dealt, damage.absorbed()),
    );
    let reflects = match strike {
        Some(strike) => dealt > 0 && strike.weapon_procs(),
        None => affects_victim(hit_info, dealt, blocked),
    };
    if let Some(strike) = strike.filter(|_| !hit_info.refuses_spell()) {
        let school_mask = strike
            .header
            .map_or(1, |spell| u32::from(spell.school_mask));
        crate::creatures::eventai_on_spell_hit(
            ctx,
            attacker_guid,
            target_guid,
            strike.spell_id,
            school_mask,
        );
    }
    if combat_ended {
        if reflects {
            super::damage_shield::reflect(ctx, attacker_guid, target_guid);
        }
        return true;
    }
    // vmangos: a weapon-proc strike rolls even when avoided; a white swing must affect the victim.
    let rolls_weapon = match strike {
        Some(strike) => strike.weapon_procs(),
        None => affects_victim(hit_info, dealt, blocked),
    };
    if rolls_weapon {
        crate::spell::chance_on_hit::roll_chance_on_hit(
            ctx,
            attacker_guid,
            target_guid,
            crate::items::equip_slot::MAINHAND,
        );
    }
    if reflects {
        super::damage_shield::reflect(ctx, attacker_guid, target_guid);
    }
    // Arm Revenge after damage so a stale defender snapshot cannot erase its deadline.
    if arms_revenge(hit_info, blocked) {
        arm_react(
            ctx,
            target_guid,
            ReactKind::Defense {
                attacker: attacker_guid,
                outcome: hit_info,
            },
        );
    }
    false
}

// Read before the hit lands, since the hit stands the Character up.
fn seated_character(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .is_some_and(|unit| unit.is_player() && !unit.is_standing_up())
}

// vmangos HITINFO_AFFECTS_VICTIM: the swing connected and either dealt damage or was blocked.
fn affects_victim(hit_info: AttackOutcome, dealt: u32, blocked: u32) -> bool {
    !hit_info.is_avoided() && (dealt > 0 || blocked > 0)
}

/// Seal of Righteousness triggers a separate holy hit on a surviving victim.
/// Return whether the proc ended combat, as for the main-hand hit.
fn land_seal(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
    points: u32,
    spell_id: u32,
) -> bool {
    const HOLY: u8 = 1 << 1;
    // Weapon procs and damage shields can kill either unit during the swing.
    let entities = ctx.db.game_world_entity();
    let Some(attacker) = entities.guid().find(attacker_guid) else {
        return true;
    };
    let Some(target) = entities.guid().find(target_guid) else {
        return true;
    };
    if attacker.dead
        || target.dead
        || !may_harm(ctx, &attacker, &target)
        || crate::creatures::eventai::movement::evading(ctx, target_guid)
    {
        return true;
    }
    let immune = match ctx.db.game_spell().spell_id().find(spell_id) {
        Some(spell) => {
            crate::spell::school_refuses_spell(ctx, attacker_guid, &target, &spell, true)
        }
        None => crate::spell::immune_to_school(ctx, &target, HOLY),
    };
    if immune {
        return false;
    }
    let damage = resolve_damage(ctx, attacker_guid, target_guid, points, HOLY, spell_id);
    crate::SpellCastEvent::insert(
        ctx,
        SpellCastEvent {
            target_guid,
            damage: damage.amount(),
            absorbed: damage.absorbed(),
            school: 1,
            is_proc_log: true,
            ..SpellCastEvent::signal_at(ctx, &attacker, spell_id, SpellCastEventKind::ProcLog)
        },
    );
    let hit = Hit::spell(HitSource::Triggered, spell_id, false).raised_by_proc();
    damage
        .land(ctx, attacker_guid, target_guid, hit)
        .combat_ended()
}

// vmangos Spell::Spell gives Shoot, the wand spell, the school of the equipped wand.
fn ranged_damage_school_mask(ctx: &ReducerContext, attacker_guid: u64, ranged_spell_id: u32) -> u8 {
    if ranged_spell_id == SHOOT_SPELL_ID {
        1 << super::folds::ranged_school(ctx, attacker_guid)
    } else {
        crate::spell::spell_school_mask(ctx, ranged_spell_id)
    }
}

fn fire_ranged_shot(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
    weapon: (u32, u32, u32, u8),
    ranged_spell_id: u32,
    dist_sq: f32,
    now_ms: u32,
) {
    use crate::items::weapon_subclass as ws;
    let (dmin, dmax, delay, subclass) = weapon;
    let attacker_guid = attacker.guid;
    let target_guid = target.guid;
    let melee = ctx.db.game_melee_attack();
    let launcher = matches!(subclass, ws::BOW | ws::GUN | ws::CROSSBOW);

    let ammo_display_id: u32 = if launcher {
        match crate::items::ammunition::repeat_ammo(ctx, attacker_guid, ranged_spell_id, subclass) {
            Ok(a) => {
                let disp = ctx
                    .db
                    .game_item_template()
                    .entry()
                    .find(a.entry)
                    .map(|t| t.display_id)
                    .unwrap_or(0);
                super::folds::spend_one(ctx, a);
                disp
            }
            Err(_) => {
                crate::MeleeAttack::end_auto_repeat(ctx, attacker_guid);
                return;
            }
        }
    } else {
        0
    };
    crate::pvp::harmed(ctx, attacker, target);

    // vmangos MeleeDamageBonusDone: the target's attacker bonus, such as Hunter's Mark, adds
    // attack power at the weapon's speed.
    let marked = super::folds::attack_power_damage(
        super::folds::ranged_attacker_ap_bonus(ctx, target_guid),
        delay,
    );
    let (rdmin, rdmax) = if attacker.is_player() {
        let (_, rdmin, rdmax) = ranged_values(ctx, attacker, Some(weapon));
        (
            crate::spell::bonuses::weapon_damage(
                ctx,
                attacker,
                crate::items::equip_slot::RANGED,
                rdmin + marked,
            ) as u32,
            crate::spell::bonuses::weapon_damage(
                ctx,
                attacker,
                crate::items::equip_slot::RANGED,
                rdmax + marked,
            ) as u32,
        )
    } else {
        let marked = marked.max(0.0) as u32;
        (dmin + marked, dmax + marked)
    };
    let roll = roll_ranged_swing(ctx, attacker, target, ranged_spell_id, (rdmin, rdmax));
    let hit_info = roll.outcome;

    crate::spell::break_stealth(ctx, attacker_guid);

    let damage = FrozenDamage::launch(
        ctx,
        attacker_guid,
        target_guid,
        roll.damage,
        ranged_damage_school_mask(ctx, attacker_guid, ranged_spell_id),
        ranged_spell_id,
    );

    let speed_yps = ctx
        .db
        .game_spell()
        .spell_id()
        .find(ranged_spell_id)
        .map_or(0.0, |spell| spell.speed_yps);
    let travel_ms = crate::geometry::projectile_travel_ms(dist_sq.sqrt(), speed_yps);
    CombatEvent::insert(
        ctx,
        CombatEvent {
            damage: 0,
            hit_info: hit_info.wire(),
            ranged_spell_id,
            ammo_display_id,
            impact_delay_ms: travel_ms,
            ..CombatEvent::signal_at(ctx, attacker, target_guid)
        },
    );
    if hit_info.is_avoided() {
        // A shot that cannot land has no impact to carry its Miss or Immune procs.
        crate::spell::proc::run_unlanded_proc_pass(
            ctx,
            attacker_guid,
            target_guid,
            &Hit::spell(HitSource::Ranged, ranged_spell_id, false),
            hit_info,
            (0, 0),
        );
    }
    schedule_ranged_impact(
        ctx,
        attacker_guid,
        target_guid,
        RangedShot {
            damage,
            ranged_spell_id,
            is_crit: hit_info == AttackOutcome::Crit,
            resisted: roll.resisted,
            blocked: roll.blocked,
        },
        travel_ms,
    );
    if let Some(mut fresh) = melee.attacker_guid().find(attacker_guid) {
        fresh.stamp_swing(HandStamp {
            last_ms: now_ms,
            interval_ms: ranged_swing_interval(ctx, attacker_guid, delay),
        });
        crate::MeleeAttack::update(ctx, fresh);
    }
}

pub(crate) fn launch_ranged_strike(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
    rolled: u32,
    spell: &crate::Spell,
    is_crit: bool,
) {
    let (rolled, blocked) = super::block_cast_spell(
        ctx,
        attacker,
        target,
        spell,
        super::AttackType::Ranged,
        rolled,
    );
    let damage = FrozenDamage::launch(
        ctx,
        attacker.guid,
        target.guid,
        rolled,
        crate::spell::damage_school_mask(spell.school_mask),
        spell.spell_id,
    );
    let distance = crate::world::position(ctx, attacker)
        .dist_sq(&crate::world::position(ctx, target))
        .sqrt();
    let travel_ms = crate::geometry::projectile_travel_ms(distance, spell.speed_yps);
    if travel_ms > 0 && spell.allows_initial_threat() {
        super::engage::launch_hostile_missile(
            ctx,
            attacker.guid,
            target.guid,
            u64::from(travel_ms),
        );
    }
    schedule_ranged_impact(
        ctx,
        attacker.guid,
        target.guid,
        RangedShot {
            damage,
            ranged_spell_id: spell.spell_id,
            is_crit,
            resisted: 0,
            blocked,
        },
        travel_ms,
    );
}

struct RangedShot {
    damage: FrozenDamage,
    ranged_spell_id: u32,
    is_crit: bool,
    resisted: u32,
    blocked: u32,
}

fn schedule_ranged_impact(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
    shot: RangedShot,
    travel_ms: u32,
) {
    let RangedShot {
        damage,
        ranged_spell_id,
        is_crit,
        resisted,
        blocked,
    } = shot;
    if damage.amount() == 0 && damage.absorbed() == 0 && resisted == 0 && blocked == 0 {
        return;
    }
    let land_at = crate::time::now(ctx)
        .checked_add(TimeDuration::from_micros((travel_ms as i64) * 1000))
        .unwrap_or(crate::time::now(ctx));
    ctx.db
        .game_ranged_impact_schedule()
        .insert(RangedImpactSchedule {
            scheduled_id: 0,
            scheduled_at: crate::time::schedule_time(ctx, land_at),
            attacker_guid,
            target_guid,
            damage: damage.amount(),
            ranged_spell_id,
            is_crit,
            school: if ranged_spell_id == SHOOT_SPELL_ID {
                super::folds::ranged_school(ctx, attacker_guid)
            } else {
                ctx.db
                    .game_spell()
                    .spell_id()
                    .find(ranged_spell_id)
                    .map_or(0, |spell| crate::spell::school_index(spell.school_mask))
            },
            resisted,
            blocked,
            absorbed: damage.absorbed(),
        });
}

#[reducer]
pub fn ranged_impact(ctx: &ReducerContext, shot: RangedImpactSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let Some(attacker) = entities.guid().find(shot.attacker_guid) else {
        return;
    };
    let Some(target) = entities.guid().find(shot.target_guid) else {
        return;
    };
    if target.dead
        || (shot.damage == 0 && shot.absorbed == 0 && shot.resisted == 0 && shot.blocked == 0)
    {
        return;
    }
    if !crate::combat::may_harm(ctx, &attacker, &target) {
        return;
    }
    // vmangos Spell::CheckAtDelay tests evade again when the shot lands.
    if crate::creatures::eventai::movement::evading(ctx, shot.target_guid) {
        if shot.ranged_spell_id != 0 {
            crate::native::combat::spell_log_miss(
                ctx,
                shot.attacker_guid,
                shot.target_guid,
                shot.ranged_spell_id,
                crate::spell::CAST_MISS_EVADE,
            );
        }
        return;
    }
    let ranged_spell = ctx.db.game_spell().spell_id().find(shot.ranged_spell_id);
    // vmangos DoAllEffectOnTarget checks a travelling spell's immunity again when it lands, with
    // the schools its launch checked.
    let school_mask = ranged_spell
        .as_ref()
        .map_or(SCHOOL_MASK_PHYSICAL, |spell| spell.school_mask)
        | (1 << shot.school);
    if crate::spell::immune_to_school(ctx, &target, school_mask) {
        if shot.ranged_spell_id != 0 {
            crate::native::combat::spell_log_miss(
                ctx,
                shot.attacker_guid,
                shot.target_guid,
                shot.ranged_spell_id,
                crate::spell::CAST_MISS_IMMUNE,
            );
        }
        return;
    }
    // An auto-repeat shot lands as a white hit; a Weapon Strike also keeps its spell.
    let strike = ranged_spell.as_ref().is_some_and(|spell| {
        spell.cast_flags & lyracore_shared::spell::taxonomy::CAST_FLAG_RANGED_AUTO_REPEAT == 0
    });
    // vmangos breaks a Weapon Strike's stealth on hit, not at launch.
    if strike {
        crate::spell::break_stealth(ctx, shot.attacker_guid);
    }
    if strike && shot.blocked > 0 {
        arm_react(
            ctx,
            shot.target_guid,
            ReactKind::Defense {
                attacker: shot.attacker_guid,
                outcome: AttackOutcome::Block,
            },
        );
    }

    let damage = FrozenDamage::stored(shot.damage, shot.absorbed).resolve(ctx, &target);
    let hit = if strike {
        Hit::spell(HitSource::Ranged, shot.ranged_spell_id, shot.is_crit)
    } else {
        Hit::weapon(HitSource::Ranged, shot.is_crit)
    }
    .with_block(shot.blocked);
    let dealt = damage.amount();
    let reports_damage = damage.amount() > 0 || shot.resisted > 0 || shot.blocked > 0;
    if reports_damage && shot.ranged_spell_id != 0 {
        crate::SpellCastEvent::insert(
            ctx,
            SpellCastEvent {
                target_guid: shot.target_guid,
                damage: damage.amount(),
                is_crit: shot.is_crit,
                school: shot.school,
                resisted: shot.resisted,
                blocked_amount: shot.blocked,
                is_proc_log: true,
                ..SpellCastEvent::signal_at(
                    ctx,
                    &attacker,
                    shot.ranged_spell_id,
                    SpellCastEventKind::ProcLog,
                )
            },
        );
    }
    let outcome = damage.land(ctx, shot.attacker_guid, shot.target_guid, hit);
    if strike
        && attacker.is_player()
        && !outcome.killed
        && ranged_spell.is_some_and(|spell| spell.speed_yps > 0.0 && spell.allows_initial_threat())
    {
        crate::spell::arm_spell_retaliation(ctx, shot.attacker_guid, shot.target_guid);
    }
    // Shoot bypasses spell resolution. Viscidus checks the equipped wand at impact.
    if !outcome.killed
        && target.entry == crate::creatures::viscidus::BOSS
        && shot.ranged_spell_id == SHOOT_SPELL_ID
        && attacker.is_player()
    {
        let school = super::folds::ranged_school(ctx, attacker.guid);
        crate::creatures::viscidus::spell_hit(ctx, &target, 1 << school);
    }
    crate::spell::proc::run_unlanded_proc_pass(
        ctx,
        shot.attacker_guid,
        shot.target_guid,
        &hit,
        AttackOutcome::Normal,
        (dealt, damage.absorbed()),
    );
    if outcome.duel_completed {
        return;
    }
    super::engage::enter_hit_combat(ctx, shot.attacker_guid, shot.target_guid);
}

#[cfg(test)]
mod swing_check_tests {
    use super::{
        swing_check_due, swing_check_wait_ms, Hand, MeleeAttack, SwingClock, SwingHands,
        MAX_SWING_CHECK_WAIT_MS,
    };

    #[test]
    fn melee_centers_within_one_point_four_yards_ignore_the_facing_arc() {
        assert!(super::melee_facing(0.0, -1.4, 0.0));
        assert!(!super::melee_facing(0.0, -1.41, 0.0));
        for angle in [59.0_f32, -59.0, 61.0, -61.0] {
            let (y, x) = angle.to_radians().sin_cos();
            assert_eq!(
                super::melee_facing(0.0, 2.0 * x, 2.0 * y),
                angle.abs() < 60.0
            );
        }
    }

    #[test]
    fn blocked_melee_retries_at_the_next_batch_with_a_hundred_ms_floor() {
        for (now, delay) in [(800, 400), (900, 300), (1100, 100), (1199, 100)] {
            assert_eq!(super::retry_delay_ms(now), delay);
        }
    }

    #[test]
    fn reckoning_banks_one_swing_per_proc_without_overwriting_a_full_stack() {
        let mut held = 0;
        for expected in 1..=4 {
            held = super::reckoning_count(held).unwrap();
            assert_eq!(held, expected);
        }
        assert_eq!(super::reckoning_count(held), None);
        assert_eq!(super::reckoning_count(5), None);
    }

    const NOW_MS: u32 = 10_000;

    // Each hand's interval is its delay; the main hand's is `main_ms`.
    fn wait_ms(atk: &MeleeAttack, hands: SwingHands, main_ms: u32) -> u32 {
        let nothing_carried = SwingClock::none(1);
        let interval_ms = |hand, delay_ms| match hand {
            Hand::Main => main_ms,
            Hand::Off | Hand::Ranged => delay_ms,
        };
        swing_check_wait_ms(u64::from(NOW_MS), atk, hands, &nothing_carried, interval_ms)
    }

    fn attack(last_swing_ms: u32, last_offhand_swing_ms: u32) -> MeleeAttack {
        MeleeAttack {
            attacker_guid: 1,
            target_guid: 2,
            last_swing_ms,
            ranged_spell_id: 0,
            last_offhand_swing_ms,
            rout_ends_ms: 0,
            rout_remaining_ms: None,
            rout_resume_ms: 0,
            pursuit_ends_ms: 0,
            leash_x: 0.0,
            leash_y: 0.0,
            swing_error: 0,
            swing_check_ms: 0,
            swing_interval_ms: 0,
            offhand_swing_interval_ms: 0,
            unreachable_since_ms: 0,
            chase_failed: false,
            chase_sample: None,
        }
    }

    #[test]
    fn only_damaging_rear_swings_by_uncontrolled_creatures_can_daze() {
        use super::can_daze;
        let mut attacker = crate::WorldEntity::blank(2, 0, 0, [0.0; 4]);
        assert!(can_daze(&attacker, 1, false, || false));
        assert!(!can_daze(&attacker, 0, false, || false));
        assert!(!can_daze(&attacker, 1, true, || false));
        assert!(!can_daze(&attacker, 1, false, || true));
        attacker.owner_guid = 1;
        assert!(!can_daze(&attacker, 1, false, || false));
        attacker.owner_guid = 0;
        attacker.type_mask = lyracore_shared::constants::type_mask::PLAYER;
        assert!(!can_daze(&attacker, 1, false, || false));
    }

    #[test]
    fn daze_uses_the_victims_level_and_current_defense_and_caps_at_forty_percent() {
        use super::daze_chance_bp;
        assert_eq!(daze_chance_bp(10, 50, 50), 700);
        assert_eq!(daze_chance_bp(29, 145, 145), 1935);
        assert_eq!(daze_chance_bp(30, 150, 150), 2000);
        assert_eq!(daze_chance_bp(60, 300, 295), 2100);
        assert_eq!(daze_chance_bp(60, 300, 305), 1900);
        assert_eq!(daze_chance_bp(60, 300, 0), 4000);
        assert_eq!(daze_chance_bp(60, 5, 300), 0);
    }

    #[test]
    fn pacification_holds_melee_without_confusing_it_with_attack_protection() {
        use lyracore_shared::constants::unit_flags::{NOT_ATTACKABLE_1, PACIFIED};
        assert!(super::pacified_melee(PACIFIED, 0));
        assert!(!super::pacified_melee(NOT_ATTACKABLE_1, 0));
        assert!(!super::pacified_melee(PACIFIED, 75));
    }

    #[test]
    fn a_check_stamped_before_the_clock_stepped_back_is_due() {
        let realm_ms = 1_800_000_000_000;
        assert!(swing_check_due(0, realm_ms));
        assert!(swing_check_due(realm_ms, realm_ms));
        assert!(!swing_check_due(realm_ms + 2_000, realm_ms));
        let longest_ms = u64::from(MAX_SWING_CHECK_WAIT_MS);
        assert!(!swing_check_due(realm_ms + longest_ms, realm_ms));
        assert!(
            swing_check_due(realm_ms + longest_ms + 1, realm_ms),
            "a 2 s check after the clock stepped back by just over 3 s"
        );
    }

    #[test]
    fn the_check_waits_for_the_earlier_of_the_main_hand_and_the_off_hand() {
        let melee = |off_hand_delay_ms| SwingHands::Melee { off_hand_delay_ms };
        let atk = attack(NOW_MS - 500, NOW_MS - 1_000);
        assert_eq!(wait_ms(&atk, melee(None), 2_000), 1_500);
        assert_eq!(wait_ms(&atk, melee(Some(1_500)), 2_000), 500);
        assert_eq!(
            wait_ms(&attack(NOW_MS - 500, 0), melee(Some(1_500)), 2_000),
            0,
            "an off-hand that never swung is due"
        );
    }

    #[test]
    fn a_held_extra_attack_or_a_missing_ranged_weapon_keeps_the_attack_due() {
        let atk = attack(NOW_MS - 500, 0);
        assert_eq!(wait_ms(&atk, SwingHands::HeldExtraAttack, 2_000), 0);
        let ranged = |delay_ms| SwingHands::Ranged { delay_ms };
        assert_eq!(wait_ms(&atk, ranged(None), 2_000), 0);
        assert_eq!(wait_ms(&atk, ranged(Some(3_000)), 2_000), 2_500);
    }

    #[test]
    fn a_slow_hand_is_checked_again_after_the_longest_stored_wait() {
        let atk = attack(NOW_MS - 500, 0);
        let slow = SwingHands::Melee {
            off_hand_delay_ms: None,
        };
        assert_eq!(wait_ms(&atk, slow, 60_000), MAX_SWING_CHECK_WAIT_MS);
    }

    #[test]
    fn a_hand_waits_out_the_rest_of_its_interval_on_the_wrapping_swing_clock() {
        let swing_wait_ms = |now_ms: u32, last_ms: u32, interval_ms: u32| {
            let clock = SwingClock::none(1);
            clock.wait_ms(
                Hand::Main,
                super::HandStamp {
                    last_ms,
                    interval_ms,
                },
                || interval_ms,
                u64::from(now_ms) + (1u64 << 32),
            )
        };
        assert_eq!(swing_wait_ms(5_000, 0, 2_000), 0, "a hand that never swung");
        assert_eq!(swing_wait_ms(5_000, 4_500, 2_000), 1_500);
        assert_eq!(swing_wait_ms(5_000, 3_000, 2_000), 0);
        assert_eq!(
            swing_wait_ms(5_000, 1, 2_000),
            0,
            "a hand past due stays due"
        );
        assert_eq!(swing_wait_ms(200, u32::MAX - 299, 2_000), 1_500);
    }
}

#[cfg(test)]
mod revenge_tests {
    use super::{arms_revenge, AttackOutcome};

    #[test]
    fn a_blocked_crit_arms_revenge() {
        assert!(arms_revenge(AttackOutcome::Crit, 30));
        assert!(arms_revenge(AttackOutcome::Dodge, 0));
        assert!(!arms_revenge(AttackOutcome::Normal, 0));
    }
}
