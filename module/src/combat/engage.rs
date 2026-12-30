use spacetimedb::{table, ReducerContext, ScheduleAt, Table, Timestamp};

use crate::{game_faction_template, game_pending_cast, game_spell, game_world_entity, WorldEntity};

use super::swing_clock::HandStamp;
use super::*;
use crate::actor::{ActionRefusal, ActionRefusalKind};
use crate::creatures::eventai::movement::returning_home;
use crate::creatures::tick::CreatureSpline;
use crate::spell::{CastGateRefusal, CastRefusalReason};

pub(crate) const COMBAT_DROP_MS: u64 = 6000;
// vmangos Unit::Update polls PvE combat state every 1,200 ms.
const COMBAT_CHECK_MICROS: i64 = 1_200_000;

#[table(
    accessor = game_combat_check_schedule,
    name = "volatile_game_combat_check_schedule",
    scheduled(check_combat),
)]
pub struct CombatCheckSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    #[unique]
    pub character_guid: u64,
    pub scheduled_at: ScheduleAt,
}

crate::outside_table_catalog!(game_combat_check_schedule);

crate::character_owned!(delete, fn sweep_delete_game_combat_check_schedule(ctx, character_guid) {
    ctx.db.game_combat_check_schedule().character_guid().delete(character_guid);
});
// Combat checks belong to the live entity and do not survive Transfer.
crate::character_owned!(not_transported, fn sweep_transfer_game_combat_check_schedule());

fn schedule_check(ctx: &ReducerContext, character: &mut WorldEntity, due: Timestamp) {
    let guid = character.guid;
    character.combat_until_ms = due.to_micros_since_unix_epoch().max(0) as u64 / 1000;
    ctx.db
        .game_combat_check_schedule()
        .character_guid()
        .delete(guid);
    ctx.db
        .game_combat_check_schedule()
        .insert(CombatCheckSchedule {
            scheduled_id: 0,
            character_guid: guid,
            scheduled_at: crate::time::schedule_time(ctx, due),
        });
}

// Unit::AddToWorld aligns the PvE check to the realm clock. A lethal
// first hit can leave the caster in combat without creating a threat row.
pub(super) fn check_after_kill(ctx: &ReducerContext, character: &mut WorldEntity) {
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let wait = COMBAT_CHECK_MICROS - now.rem_euclid(COMBAT_CHECK_MICROS);
    schedule_check(
        ctx,
        character,
        Timestamp::from_micros_since_unix_epoch(now.saturating_add(wait)),
    );
}

#[spacetimedb::reducer]
pub fn check_combat(ctx: &ReducerContext, schedule: CombatCheckSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    ctx.db
        .game_combat_check_schedule()
        .scheduled_id()
        .delete(schedule.scheduled_id);
    let Some(mut character) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(schedule.character_guid)
    else {
        return;
    };
    let now_ms = crate::time::now_ms(ctx);
    if character.in_combat()
        && now_ms >= character.combat_until_ms
        && !is_engaged(ctx, character.guid)
        && !crate::creatures::pet_of(ctx, character.guid).is_some_and(|pet| {
            is_engaged(ctx, pet.guid) && !crate::spell::feigns_death(ctx, character.guid)
        })
        && !super::regeneration::holds_combat(ctx, &character)
    {
        release_spell_victim(ctx, character.guid, None);
        character.unit_flags &= !lyracore_shared::constants::unit_flags::IN_COMBAT;
        character.combat_until_ms = 0;
        character.update(ctx);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum OwnerResponse {
    Ignore,
    Combat,
    CombatAndThreat,
    Retaliate,
}

fn owner_response(
    suppressed: bool,
    player: bool,
    attacking: bool,
    targetable: bool,
) -> OwnerResponse {
    match (suppressed, player, attacking, targetable) {
        (true, ..) => OwnerResponse::Ignore,
        (false, true, true, true) => OwnerResponse::CombatAndThreat,
        (false, true, true, false) | (false, true, false, true) => OwnerResponse::Combat,
        (false, false, false, true) => OwnerResponse::Retaliate,
        _ => OwnerResponse::Ignore,
    }
}

#[test]
fn no_owner_threat_suppresses_player_combat_and_creature_retaliation() {
    use OwnerResponse::*;
    for (player, attacking, targetable, response) in [
        (true, true, true, CombatAndThreat),
        (true, true, false, Combat),
        (true, false, true, Combat),
        (true, false, false, Ignore),
        (false, false, true, Retaliate),
        (false, true, true, Ignore),
    ] {
        assert_eq!(
            owner_response(false, player, attacking, targetable),
            response
        );
        assert_eq!(owner_response(true, player, attacking, targetable), Ignore);
    }
}

/// Unit::SetInCombatWithVictim, SetInCombatWithAggressor and AttackedBy.
/// HostileReference::addThreat independently lists the source's owner at zero threat.
pub(super) fn enter_hit_combat(ctx: &ReducerContext, attacker: u64, victim: u64) {
    enter_combat_with(ctx, attacker, victim);
    enter_combat_with(ctx, victim, attacker);
    for (guid, enemy, attacking) in [(attacker, victim, true), (victim, attacker, false)] {
        let Some(unit) =
            crate::pass::unit(ctx, guid).filter(|u| u.owner_guid != 0 && !u.is_player())
        else {
            continue;
        };
        let Some(owner) = crate::pass::unit(ctx, unit.owner_guid) else {
            continue;
        };
        let Some(other) = crate::pass::unit(ctx, enemy) else {
            continue;
        };
        if owner.guid == enemy
            || owner.dead
            || (owner.map_id, owner.instance_id) != (other.map_id, other.instance_id)
        {
            continue;
        }
        let suppressed =
            crate::combat::reads::creature(ctx, unit.entry).is_some_and(|t| t.no_owner_threat);
        let targetable = if owner.is_player() {
            !owner.godmode
                && flags_allow_harm(ctx, &other, &owner)
                && !crate::spell::feigns_death(ctx, owner.guid)
        } else {
            !other.dead && !other.godmode && flags_allow_harm(ctx, &owner, &other)
        };
        match owner_response(suppressed, owner.is_player(), attacking, targetable) {
            OwnerResponse::Ignore => {}
            OwnerResponse::Combat => enter_combat(ctx, owner.guid),
            OwnerResponse::CombatAndThreat => {
                if !other.is_player() && !other.dead {
                    crate::threat::add_threat(ctx, enemy, owner.guid, 0);
                }
                enter_combat(ctx, owner.guid);
            }
            OwnerResponse::Retaliate => answer_creature_help(ctx, owner.guid, enemy),
        }
    }
}

pub(crate) fn enter_combat(ctx: &ReducerContext, guid: u64) {
    enter_combat_with(ctx, guid, 0);
}

pub(crate) fn enter_combat_with(ctx: &ReducerContext, guid: u64, opponent: u64) {
    enter_for(ctx, guid, opponent, COMBAT_DROP_MS);
}

// Unit::SetInCombatWithVictim gives a missile its flight plus 500 ms.
// Do not wake the victim or call the caster's pets until the impact.
pub(crate) fn launch_hostile_missile(
    ctx: &ReducerContext,
    caster: u64,
    victim: u64,
    flight_ms: u64,
) {
    let controlled = |guid| {
        crate::pass::unit(ctx, guid).is_some_and(|u| u.is_player() || u.has_character_owner())
    };
    if !controlled(caster) {
        return;
    }
    let minimum = if controlled(victim) {
        COMBAT_DROP_MS
    } else {
        0
    };
    enter_for(ctx, caster, victim, minimum.max(flight_ms + 500));
}

fn enter_for(ctx: &ReducerContext, guid: u64, opponent: u64, duration_ms: u64) {
    let Some(e) = crate::pass::unit(ctx, guid) else {
        return;
    };
    if e.dead || e.is_flying() || returning_home(ctx, guid) {
        return;
    }
    let now_ms = crate::time::now_ms(ctx);
    let already = e.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0;
    if already
        && (e.combat_until_ms >= now_ms + duration_ms
            || (duration_ms == COMBAT_DROP_MS && e.combat_until_ms > now_ms + COMBAT_DROP_MS / 2))
    {
        return;
    }
    let mut e = std::rc::Rc::unwrap_or_clone(e);
    e.combat_until_ms = now_ms + duration_ms;
    e.unit_flags |= lyracore_shared::constants::unit_flags::IN_COMBAT;
    let is_player = e.is_player();
    if !already && !is_player {
        // The creature tick also enters combat from an existing attack or threat row.
        let enemy = if opponent != 0 {
            Some(opponent)
        } else {
            MeleeAttack::get(ctx, guid)
                .map(|attack| attack.target_guid)
                .or_else(|| crate::threat::top_threat_target(ctx, guid))
        };
        if let Some(enemy) = enemy {
            crate::reputation::enter_war(ctx, &e, enemy);
        }
        super::leash::remember_start(ctx, &e);
        e.leave_rest();
        crate::creatures::training_dummy::engage(ctx, &e);
    }
    if !already && e.map_id == 533 && e.entry == 16400 {
        crate::creatures::naxx_hazards::entered(ctx, &e);
    }
    e.update(ctx);
    if !already {
        if is_player {
            crate::pvp::combat_began(ctx, guid);
        } else {
            crate::creatures::tick::critter::enter_combat(ctx, guid);
        }
        interrupt_non_combat_cast(ctx, guid);
        // Renewing combat during an assistance wait must not discard its restart.
        crate::creatures::distraction::clear(ctx, guid);
    }
}

/// Ports the timed non-combat cast interrupt of vmangos `Unit::SetInCombatState`.
fn interrupt_non_combat_cast(ctx: &ReducerContext, guid: u64) {
    let Some(cast) = ctx.db.game_pending_cast().by_caster().filter(&guid).next() else {
        return;
    };
    let preparing_non_combat = ctx
        .db
        .game_spell()
        .spell_id()
        .find(cast.spell_id)
        .is_some_and(|spell| {
            spell.non_combat() && spell.cast_flags & crate::spell::CAST_FLAG_CHANNELED == 0
        });
    if preparing_non_combat {
        crate::spell::interrupt_cast(ctx, guid);
    }
}

/// vmangos `Unit::AttackedBy`. A Character's attack always counts. Against another creature's,
/// `pet::attacked_by` and the pet pass answer for a Character's creature.
pub(crate) fn answers_attack(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    victim: &WorldEntity,
) -> bool {
    !victim.is_player()
        && victim.guid != attacker.guid
        && (attacker.is_player() || !victim.has_character_owner() && !is_totem(ctx, victim))
}

pub(crate) fn arm_creature_engagement(
    ctx: &ReducerContext,
    creature_guid: u64,
    target_guid: u64,
    assist: bool,
) -> bool {
    if !resume_creature_engagement(ctx, creature_guid, target_guid) {
        return false;
    }
    crate::hooks::fire_on_aggro(
        ctx,
        &crate::hooks::AggroPayload {
            creature_guid,
            target_guid,
            assist,
        },
    );
    true
}

/// A creature that gains a victim calls for assistance, as vmangos `Unit::Attack` does.
pub(crate) fn resume_creature_engagement(
    ctx: &ReducerContext,
    creature_guid: u64,
    target_guid: u64,
) -> bool {
    if !start_creature_attack(ctx, creature_guid, target_guid) {
        return false;
    }
    assist_group(ctx, creature_guid, target_guid);
    crate::creatures::linking::aggro_linked(ctx, creature_guid, target_guid);
    crate::creatures::call_assistance(ctx, creature_guid, target_guid);
    true
}

/// An answer to a call for assistance never calls for assistance itself.
pub(crate) fn answer_creature_assistance(
    ctx: &ReducerContext,
    creature_guid: u64,
    target_guid: u64,
) {
    if start_creature_attack(ctx, creature_guid, target_guid) {
        assist_group(ctx, creature_guid, target_guid);
        crate::creatures::linking::aggro_linked(ctx, creature_guid, target_guid);
        join_fight(ctx, creature_guid, target_guid);
    }
}

/// CreatureGroup::MemberAssist runs immediately, with no local call radius.
/// A helper takes a victim directly so it cannot call neighbours or re-enter the group.
fn assist_group(ctx: &ReducerContext, caller: u64, target: u64) {
    use crate::creatures::patrol::{group_peers, living_peer, AGGRO_TOGETHER};

    let sources = group_peers(ctx, caller, AGGRO_TOGETHER);
    if sources.is_empty() {
        return;
    }
    let Some(member) = crate::pass::unit(ctx, caller) else {
        return;
    };
    for source in sources {
        let Some(helper) = living_peer(ctx, &member, source) else {
            continue;
        };
        // An earlier helper's aggro script can change the fight.
        if !crate::pass::unit(ctx, caller).is_some_and(|unit| !unit.dead && unit.health > 0)
            || !crate::pass::unit(ctx, target).is_some_and(|victim| {
                !victim.dead
                    && victim.health > 0
                    && victim.map_id == member.map_id
                    && victim.instance_id == member.instance_id
            })
            || returning_home(ctx, target)
        {
            break;
        }
        if helper != target && start_creature_attack(ctx, helper, target) {
            share_pursuit(ctx, caller, helper);
            join_fight(ctx, helper, target);
        }
    }
}

/// An answer to a Call for Help attacks as vmangos `AttackStart` does, so it calls for assistance.
pub(crate) fn answer_creature_help(ctx: &ReducerContext, creature_guid: u64, target_guid: u64) {
    if resume_creature_engagement(ctx, creature_guid, target_guid) {
        join_fight(ctx, creature_guid, target_guid);
    }
}

fn join_fight(ctx: &ReducerContext, creature_guid: u64, target_guid: u64) {
    enter_combat_with(ctx, creature_guid, target_guid);
    enter_combat(ctx, target_guid);
    crate::hooks::fire_on_aggro(
        ctx,
        &crate::hooks::AggroPayload {
            creature_guid,
            target_guid,
            assist: true,
        },
    );
}

// TimedFleeingMovementGenerator::Finalize restarts Attack, not combat.
// Do not fire another aggro hook or displace a callback's new victim.
pub(crate) fn finish_rout(ctx: &ReducerContext, mut attack: MeleeAttack) {
    let armed = attack.rout_remaining_ms.take().is_some();
    attack.rout_ends_ms = crate::creatures::ROUT_SPENT_MS;
    attack.rout_resume_ms = 0;
    let attack = MeleeAttack::update(ctx, attack);
    if armed {
        restart_creature_attack(ctx, &attack);
    }
}

// Both timed flight and the assistance pause finish with AttackStop(true)
// and AttackStart on the current victim (IdleMovementGenerator.cpp:80–88).
pub(crate) fn restart_creature_attack(ctx: &ReducerContext, attack: &MeleeAttack) {
    let guid = attack.attacker_guid;
    let victim = attack.target_guid;
    let can_restart = || {
        crate::pass::unit(ctx, guid).is_some_and(|unit| {
            !unit.dead
                && unit.health != 0
                && unit.in_combat()
                && unit.unit_flags & lyracore_shared::constants::unit_flags::POSSESSED == 0
        }) && !crate::spell::is_fleeing_or_confused(ctx, guid)
            && crate::pass::unit(ctx, victim)
                .is_some_and(|target| !target.dead && target.health != 0)
    };
    if !can_restart()
        || !MeleeAttack::stop_attack(ctx, guid, AttackEnd::Restart)
        || MeleeAttack::get(ctx, guid).is_some()
    {
        return;
    }
    clear_target(ctx, guid);
    if can_restart() && begin_creature_attack(ctx, guid, victim, Some(attack)) {
        return;
    }
    // No attack to carry the shared timer. Do not detach a replacement.
    if MeleeAttack::get(ctx, guid).is_none() {
        ctx.db
            .game_creature_group_pursuit()
            .creature_guid()
            .delete(guid);
        crate::combat::drop_extra_attacks(ctx, guid);
    }
}

// No unscripted engagement starts during a return home; `start_attack` ends the return first.
fn start_creature_attack(ctx: &ReducerContext, creature_guid: u64, target_guid: u64) -> bool {
    begin_creature_attack(ctx, creature_guid, target_guid, None)
}

// Unit::AttackStop(true) keeps the fight, including its shared leash clock.
// Install those values before AttackStart can schedule a chase or run callbacks.
fn begin_creature_attack(
    ctx: &ReducerContext,
    creature_guid: u64,
    target_guid: u64,
    resumed: Option<&MeleeAttack>,
) -> bool {
    // Scripts and queued retaliation can bypass the player attack checks.
    // Validate both participants before even a passive reaction can add threat.
    let (Some(actor), Some(target)) = (
        crate::pass::unit(ctx, creature_guid),
        crate::pass::unit(ctx, target_guid),
    ) else {
        return false;
    };
    if creature_guid == target_guid
        || actor.dead
        || actor.health == 0
        || target.dead
        || target.health == 0
        || !crate::helpers::in_same_partition(&target, actor.map_id, actor.instance_id)
        || returning_home(ctx, creature_guid)
        || crate::creatures::react_state(ctx, creature_guid)
            == crate::creatures::CreatureReactState::Passive
            && !crate::creatures::didier::enable(ctx, creature_guid, target_guid, false)
    {
        return false;
    }
    if target.is_flying()
        || target.has_attack_protection()
        || (matches!(actor.entry, 10601 | 10602) && crate::spell::has_aura(ctx, actor.guid, 16557))
        || crate::reputation::ashbringer::reaction(ctx, &actor, &target)
            .is_some_and(|rank| rank >= 4)
        || crate::creatures::naxx_hazards::blocks_pull(ctx, &actor, &target)
        || crate::creatures::aq_actors::waiting(ctx, &actor)
    {
        return false;
    }
    if MeleeAttack::get(ctx, creature_guid).is_some() {
        return false;
    }
    // A first hit can put the defender in combat before it has an attack row to refresh.
    let pursuit_ends_ms = match resumed {
        Some(attack) => attack.pursuit_ends_ms,
        None if actor.in_combat() => super::leash::last_protected_ms(crate::time::now_ms(ctx)),
        None => 0,
    };
    crate::MeleeAttack::insert(
        ctx,
        MeleeAttack {
            attacker_guid: creature_guid,
            target_guid,
            last_swing_ms: 0,
            ranged_spell_id: 0,
            last_offhand_swing_ms: 0,
            rout_ends_ms: resumed.map_or(0, |a| a.rout_ends_ms),
            rout_remaining_ms: resumed.and_then(|a| a.rout_remaining_ms),
            rout_resume_ms: resumed.map_or(0, |a| a.rout_resume_ms),
            pursuit_ends_ms,
            leash_x: 0.0,
            leash_y: 0.0,
            swing_error: 0,
            swing_check_ms: 0,
            swing_interval_ms: 0,
            offhand_swing_interval_ms: 0,
            unreachable_since_ms: 0,
            chase_failed: false,
            chase_sample: None,
        },
    );
    if let Some(owner) = pursuit_owner(&actor, resumed.is_some()) {
        share_pursuit(ctx, owner, creature_guid);
    }
    let entities = ctx.db.game_world_entity();
    if let Some(mut creature) = entities.guid().find(creature_guid) {
        // CreatureAI::AttackStart lists the victim before chase and aggro
        // callbacks. EventAI can select it even before the first damaging hit.
        if crate::threat::can_have_threat_list(ctx, &creature) {
            crate::threat::add_threat(ctx, creature_guid, target_guid, 0);
        }
        let instance = creature.instance_id;
        let (running, stopped) =
            crate::creatures::cycle::initialize_chase(ctx, &mut creature, target_guid);
        if running || stopped || creature.target_guid != target_guid {
            creature.target_guid = target_guid;
            creature.update(ctx);
        }
        if running {
            crate::native::charm::walk_mode(ctx, creature_guid, false);
        }
        if crate::pass::with_open(|pass| pass.new_chases.push((instance, creature_guid))).is_none()
        {
            crate::creatures::cycle::recheck_chases(
                ctx,
                crate::time::now_ms_u32(ctx),
                vec![(instance, creature_guid)],
            );
        }
    }
    true
}

pub(crate) fn engage_passive_creature(ctx: &ReducerContext, creature_guid: u64, source_guid: u64) {
    if crate::creatures::react_state(ctx, creature_guid)
        != crate::creatures::CreatureReactState::Passive
    {
        return;
    }
    let (Some(creature), Some(source)) = (
        crate::pass::unit(ctx, creature_guid),
        crate::pass::unit(ctx, source_guid),
    ) else {
        return;
    };
    if creature.is_player()
        || creature.dead
        || source.dead
        || creature.map_id != source.map_id
        || creature.instance_id != source.instance_id
        || returning_home(ctx, creature_guid)
        || !may_harm(ctx, &source, &creature)
    {
        return;
    }
    if crate::creatures::didier::enable(ctx, creature_guid, source_guid, true) {
        answer_creature_assistance(ctx, creature_guid, source_guid);
        return;
    }
    let entering = creature.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT == 0;
    crate::threat::add_threat(ctx, creature_guid, source_guid, 0);
    enter_combat_with(ctx, creature_guid, source_guid);
    enter_combat(ctx, source_guid);
    if entering {
        assist_group(ctx, creature_guid, source_guid);
        crate::creatures::linking::aggro_linked(ctx, creature_guid, source_guid);
        crate::hooks::fire_on_aggro(
            ctx,
            &crate::hooks::AggroPayload {
                creature_guid,
                target_guid: source_guid,
                assist: false,
            },
        );
    }
}

// Creature::OnEnterCombat takes the creature owner's clock. Restarting an
// attack in the same fight keeps the current group, including later assists.
fn pursuit_owner(actor: &WorldEntity, restarting: bool) -> Option<u64> {
    let owner = actor.owner_guid;
    (!restarting && owner != actor.guid && lyracore_shared::guid::is_unit(owner)).then_some(owner)
}

#[test]
fn a_new_creature_attack_links_to_a_creature_owner_only_on_entry() {
    use lyracore_shared::guid::creature;
    let mut actor = WorldEntity::blank(creature(1, 1), 0, 0, [0.; 4]);
    for owner in [0, 1, actor.guid] {
        actor.owner_guid = owner;
        assert_eq!(pursuit_owner(&actor, false), None);
    }
    actor.owner_guid = creature(2, 2);
    assert_eq!(pursuit_owner(&actor, false), Some(actor.owner_guid));
    assert_eq!(pursuit_owner(&actor, true), None);
}

// CreatureGroup::MemberAssist and AssistDelayEvent share the timer only with
// helpers that actually took the victim. Each keeps its own spatial anchor.
#[table(
    accessor = game_creature_group_pursuit,
    name = "volatile_game_creature_group_pursuit",
    index(accessor = by_pursuit, btree(columns = [pursuit_id]))
)]
pub struct CreatureGroupPursuit {
    #[primary_key]
    pub creature_guid: u64,
    #[auto_inc]
    pub pursuit_id: u64,
}

crate::outside_table_catalog!(game_creature_group_pursuit);

pub(crate) fn link_delayed_assistant(ctx: &ReducerContext, caller: u64, helper: u64) {
    share_pursuit(ctx, caller, helper);
}

fn share_pursuit(ctx: &ReducerContext, caller: u64, helper: u64) {
    // AttackStart callbacks can end either fight before assistance returns.
    let (Some(leader), Some(mut member)) =
        (MeleeAttack::get(ctx, caller), MeleeAttack::get(ctx, helper))
    else {
        return;
    };
    if leader.pursuit_ends_ms != 0 && member.pursuit_ends_ms != leader.pursuit_ends_ms {
        member.pursuit_ends_ms = leader.pursuit_ends_ms;
        crate::MeleeAttack::update(ctx, member);
    }
    let pursuits = ctx.db.game_creature_group_pursuit();
    let group = pursuits.creature_guid().find(caller).unwrap_or_else(|| {
        pursuits.insert(CreatureGroupPursuit {
            creature_guid: caller,
            pursuit_id: 0,
        })
    });
    pursuits.creature_guid().delete(helper);
    pursuits.insert(CreatureGroupPursuit {
        creature_guid: helper,
        pursuit_id: group.pursuit_id,
    });
    if leader.pursuit_ends_ms == 0 {
        refresh_leash(ctx, caller);
    }
}

pub(crate) fn refresh_leash(ctx: &ReducerContext, guid: u64) {
    let Some(mut row) = MeleeAttack::get(ctx, guid) else {
        return;
    };
    let deadline = super::leash::last_protected_ms(crate::time::now_ms(ctx));
    row.pursuit_ends_ms = deadline;
    crate::MeleeAttack::update(ctx, row);

    let pursuits = ctx.db.game_creature_group_pursuit();
    let Some(group) = pursuits.creature_guid().find(guid) else {
        return;
    };
    for member in pursuits.by_pursuit().filter(group.pursuit_id) {
        if member.creature_guid == guid {
            continue;
        }
        let Some(mut peer) = MeleeAttack::get(ctx, member.creature_guid) else {
            continue;
        };
        peer.pursuit_ends_ms = deadline;
        crate::MeleeAttack::update(ctx, peer);
    }
}

pub(crate) fn disengage(ctx: &ReducerContext, guid: u64) {
    disengage_with_combat_check(ctx, guid, false, false, &[], None);
}

pub(super) fn disengage_after_kill(ctx: &ReducerContext, victim: u64, killer: Option<u64>) {
    let pet = killer.filter(|&guid| {
        guid != victim && lyracore_shared::guid::high(guid) == lyracore_shared::guid::PET
    });
    disengage_with_combat_check(ctx, victim, false, false, &[], pet);
}

impl crate::WorldEntity {
    // UNIT_FLAG_NOT_ATTACKABLE_1 protects the victim without restricting its own attacks.
    fn has_attack_protection(&self) -> bool {
        self.unit_flags & lyracore_shared::constants::unit_flags::NOT_ATTACKABLE_1 != 0
    }

    /// vmangos `Unit::IsInCombat`.
    pub(crate) fn in_combat(&self) -> bool {
        self.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0
    }
}

/// `disengage`, but `guid` keeps its Loot Tag: vmangos `CombatStop` leaves the loot recipient,
/// which only an evade or a respawn resets.
pub(crate) fn disengage_keeping_tag(ctx: &ReducerContext, guid: u64) {
    disengage_with_combat_check(ctx, guid, false, true, &[], None);
}

pub(crate) fn suspend_hostile_references(ctx: &ReducerContext, guid: u64) {
    disengage_with_combat_check(ctx, guid, true, false, &[], None);
}

pub(crate) fn vanish(ctx: &ReducerContext, guid: u64, guards: &[u64]) {
    disengage_with_combat_check(ctx, guid, false, false, guards, None);
}

// Unit::DealDamage gives a player a victim on a direct spell hit without arming swings.
#[table(
    accessor = game_spell_victim,
    name = "volatile_game_spell_victim",
    index(accessor = by_target, btree(columns = [target_guid])),
)]
pub struct SpellVictim {
    #[primary_key]
    pub attacker_guid: u64,
    pub target_guid: u64,
}

crate::outside_table_catalog!(game_spell_victim);

pub(super) fn remember_spell_victim(ctx: &ReducerContext, attacker_guid: u64, target_guid: u64) {
    let victims = ctx.db.game_spell_victim();
    if MeleeAttack::get(ctx, attacker_guid).is_none()
        && victims.attacker_guid().find(attacker_guid).is_none()
    {
        victims.insert(SpellVictim {
            attacker_guid,
            target_guid,
        });
    }
}

fn release_spell_victim(ctx: &ReducerContext, guid: u64, next: Option<u64>) -> bool {
    let victims = ctx.db.game_spell_victim();
    let Some(old) = victims.attacker_guid().find(guid) else {
        return false;
    };
    victims.attacker_guid().delete(guid);
    if next != Some(old.target_guid) {
        crate::native::combat::attack_stopped(ctx, guid, old.target_guid);
    }
    true
}

fn attackers_of(
    ctx: &ReducerContext,
    guid: u64,
    mut observe: impl FnMut(&MeleeAttack),
) -> Vec<u64> {
    let mut attackers: Vec<u64> = ctx
        .db
        .game_melee_attack()
        .by_target()
        .filter(guid)
        .inspect(|a| observe(a))
        .map(|a| a.attacker_guid)
        .chain(
            ctx.db
                .game_spell_victim()
                .by_target()
                .filter(guid)
                .map(|a| a.attacker_guid),
        )
        .collect();
    attackers.sort_unstable();
    attackers
}

fn disengage_with_combat_check(
    ctx: &ReducerContext,
    guid: u64,
    defer_character_exit: bool,
    keeps_own_tag: bool,
    guards: &[u64],
    killing_pet: Option<u64>,
) {
    // Deletion loses the movement generator. Only CHASE lets an escort
    // leave combat with attackers still present (Unit::SelectHostileTarget).
    let mut chasers = Vec::new();
    let mut attackers_of_guid = attackers_of(ctx, guid, |attack| {
        if attack.chase_sample.is_some() {
            chasers.push(attack.attacker_guid);
        }
    });
    chasers.sort_unstable();
    attackers_of_guid.retain(|a| !guards.contains(a));
    for a in std::iter::once(guid).chain(attackers_of_guid.iter().copied()) {
        crate::MeleeAttack::delete(ctx, a);
    }
    use crate::game_threat;
    let threats = ctx.db.game_threat();
    let threat_members = threats
        .by_creature()
        .filter(&guid)
        .map(|entry| entry.source_guid)
        .chain(
            threats
                .by_source()
                .filter(&guid)
                .map(|entry| entry.creature_guid),
        )
        .collect::<Vec<_>>();
    crate::threat::clear_except(ctx, guid, guards);
    clear_target(ctx, guid);
    for a in &attackers_of_guid {
        clear_target(ctx, *a);
        if Some(*a) != killing_pet {
            crate::creatures::cycle::pet_lost_victim(ctx, *a, guid);
        }
    }
    // Unit.cpp:1182–1188 invokes the killer's AI even for a spell kill
    // without an attack row. The reward recipient is not the killer.
    if let Some(pet) = killing_pet {
        crate::creatures::cycle::pet_killed_unit(ctx, pet, guid);
    }
    if !chasers.is_empty()
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|u| u.dead)
    {
        for actor in chasers {
            if !guards.contains(&actor) {
                crate::creatures::ignatz::lost_chase(ctx, actor);
            }
        }
    }
    let mut freed = attackers_of_guid;
    freed.extend(threat_members);
    freed.push(guid);
    freed.sort_unstable();
    freed.dedup();
    let entities = ctx.db.game_world_entity();
    for g in freed {
        if is_engaged(ctx, g) {
            continue;
        }
        // Death clears the Loot Tag after synchronous hooks; a live disengage clears it now, except
        // the unit's own under `disengage_keeping_tag`.
        let keeps_tag = keeps_own_tag && g == guid;
        if !keeps_tag && !entities.guid().find(g).is_some_and(|entity| entity.dead) {
            crate::loot::tag::clear(ctx, g);
        }
        crate::creatures::spell_list::end_engagement(ctx, g);
        crate::creatures::tick::critter::leave_combat(ctx, g);
        crate::creatures::eventai::edges::on_combat_stop(ctx, g);
        crate::creatures::reset_engagement(ctx, g);
        if let Some(mut e) = entities.guid().find(g) {
            if e.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0 {
                if defer_character_exit && g == guid && e.is_player() {
                    let due = Timestamp::from_micros_since_unix_epoch(
                        crate::time::now(ctx)
                            .to_micros_since_unix_epoch()
                            .saturating_add(COMBAT_CHECK_MICROS),
                    );
                    schedule_check(ctx, &mut e, due);
                } else {
                    e.unit_flags &= !lyracore_shared::constants::unit_flags::IN_COMBAT;
                    e.combat_until_ms = 0;
                }
                let e = e.update(ctx);
                // The disengaged unit itself evades, leaves the world or is directed by its caller.
                if g != guid {
                    crate::creatures::eventai_on_left_combat(ctx, &e);
                }
            }
        }
    }
}

pub(crate) fn stop_duel_combat(ctx: &ReducerContext, first: &[u64], second: &[u64]) {
    use crate::game_threat;

    let victims = ctx.db.game_spell_victim();
    let threats = ctx.db.game_threat();
    for (side, opponents) in [(first, second), (second, first)] {
        for &guid in side {
            if let Some(attack) =
                MeleeAttack::get(ctx, guid).filter(|a| opponents.contains(&a.target_guid))
            {
                crate::MeleeAttack::delete(ctx, guid);
                clear_target(ctx, guid);
                crate::creatures::cycle::pet_lost_victim(ctx, guid, attack.target_guid);
            }
            if victims
                .attacker_guid()
                .find(guid)
                .is_some_and(|a| opponents.contains(&a.target_guid))
            {
                release_spell_victim(ctx, guid, None);
            }
            for entry in threats
                .by_creature()
                .filter(guid)
                .filter(|entry| opponents.contains(&entry.source_guid))
                .collect::<Vec<_>>()
            {
                threats.id().delete(entry.id);
            }
        }
    }
    let entities = ctx.db.game_world_entity();
    for &guid in first.iter().chain(second) {
        if is_engaged(ctx, guid)
            || victims.attacker_guid().find(guid).is_some()
            || victims.by_target().filter(guid).next().is_some()
        {
            continue;
        }
        if let Some(mut entity) = entities
            .guid()
            .find(guid)
            .filter(|entity| entity.in_combat() || entity.combat_until_ms != 0)
        {
            entity.unit_flags &= !lyracore_shared::constants::unit_flags::IN_COMBAT;
            entity.combat_until_ms = 0;
            entity.update(ctx);
        }
    }
}

/// vmangos `Unit::CombatStopWithPets(true)`: the unit, its pet and its guardians stop fighting.
/// Threat stays, so a creature that holds some picks its victim again.
pub(crate) fn stop_combat_with_pets(ctx: &ReducerContext, unit_guid: u64) {
    let pet_guid = crate::creatures::pet_of(ctx, unit_guid).map(|pet| pet.guid);
    let guardians: Vec<u64> = ctx
        .db
        .game_world_entity()
        .by_owner_guid()
        .filter(unit_guid)
        .map(|unit| unit.guid)
        .filter(|&guid| {
            Some(guid) != pet_guid && crate::creatures::guardian::is_guardian(ctx, guid)
        })
        .collect();
    for guid in std::iter::once(unit_guid).chain(pet_guid).chain(guardians) {
        stop_combat(ctx, guid);
    }
}

/// Script command 73 deletes only the source's threat list. Other creatures may
/// still hold threat against it, and the source keeps its loot recipient.
pub(crate) fn script_combat_stop(ctx: &ReducerContext, unit: &WorldEntity) {
    use crate::game_threat;
    if !unit.in_combat() {
        return;
    }
    let guid = unit.guid;
    stop_combat(ctx, guid);
    ctx.db.game_threat().by_creature().delete(guid);
    crate::threat::clear_taunt_lock(ctx, guid);
    crate::creatures::eventai::edges::end_scripted_combat(ctx, guid);
}

/// vmangos `Unit::CombatStop(true)`.
pub(crate) fn stop_combat(ctx: &ReducerContext, guid: u64) {
    crate::spell::break_channel(ctx, guid);
    let attackers = attackers_of(ctx, guid, |_| {});
    for attacker_guid in std::iter::once(guid).chain(attackers) {
        crate::MeleeAttack::delete(ctx, attacker_guid);
        clear_target(ctx, attacker_guid);
    }
    crate::creatures::spell_list::end_engagement(ctx, guid);
    crate::creatures::tick::critter::leave_combat(ctx, guid);
    crate::creatures::eventai::edges::on_combat_stop(ctx, guid);
    let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    if unit.is_player() {
        crate::native::combat::cancel_combat(ctx, guid);
    }
    unit.unit_flags &= !lyracore_shared::constants::unit_flags::IN_COMBAT;
    unit.combat_until_ms = 0;
    unit.update(ctx);
}

pub(crate) fn clear_target(ctx: &ReducerContext, guid: u64) {
    let entities = ctx.db.game_world_entity();
    if let Some(mut e) = entities.guid().find(guid) {
        if !e.is_player() && e.target_guid != 0 {
            e.target_guid = 0;
            e.update(ctx);
        }
    }
}

pub(crate) fn break_own_attacks(ctx: &ReducerContext, guid: u64) {
    crate::MeleeAttack::delete(ctx, guid);
    crate::threat::clear_for_unit(ctx, guid);
    clear_target(ctx, guid);
}

pub(crate) fn is_engaged(ctx: &ReducerContext, guid: u64) -> bool {
    let melee = ctx.db.game_melee_attack();
    use crate::game_threat;
    let threats = ctx.db.game_threat();
    MeleeAttack::get(ctx, guid).is_some()
        || melee.by_target().filter(&guid).next().is_some()
        || threats.by_creature().filter(&guid).next().is_some()
        || threats.by_source().filter(&guid).next().is_some()
}

/// How `unit` stands toward `other`. An active Duel or an arena can make their controllers hostile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Relation {
    SelfUnit,
    Friendly,
    Neutral,
    Hostile,
}

pub(crate) fn relation(ctx: &ReducerContext, unit: &WorldEntity, other: &WorldEntity) -> Relation {
    if unit.guid == other.guid {
        return Relation::SelfUnit;
    }
    // Player orders and pet hits must agree with area selection. A creature
    // initiating combat still uses its own reaction, which can start a temporary war.
    let rank = if (unit.is_player() || unit.has_character_owner())
        && !(other.is_player() || other.has_character_owner())
    {
        crate::pvp::affecting_character(ctx, unit).and_then(|controller| {
            super::area_target::character_reaction(ctx, controller.guid, other.faction_template)
        })
    } else {
        crate::reputation::ashbringer::reaction(ctx, unit, other)
    };
    if let Some(rank) = rank {
        return match rank {
            0..=1 => Relation::Hostile,
            2 | 3 => Relation::Neutral,
            _ => Relation::Friendly,
        };
    }
    relation_from(
        crate::pvp::rival_units(ctx, unit, other),
        crate::faction::is_hostile(ctx, unit.faction_template, other.faction_template),
        || crate::faction::is_friendly(ctx, unit.faction_template, other.faction_template),
    )
}

fn relation_from(rivals: bool, hostile: bool, friendly: impl FnOnce() -> bool) -> Relation {
    if rivals || hostile {
        Relation::Hostile
    } else if friendly() {
        Relation::Friendly
    } else {
        Relation::Neutral
    }
}

pub(crate) fn may_harm(ctx: &ReducerContext, attacker: &WorldEntity, target: &WorldEntity) -> bool {
    !target.is_flying()
        && !target.has_attack_protection()
        && relation(ctx, attacker, target) != Relation::Friendly
        && pvp_permits_harm(ctx, attacker, target)
}

pub(crate) fn may_help(ctx: &ReducerContext, helper: &WorldEntity, target: &WorldEntity) -> bool {
    relation(ctx, helper, target) != Relation::Hostile && pvp_permits_help(ctx, helper, target)
}

pub(crate) fn is_hostile_target(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
) -> bool {
    !target.is_flying()
        && !target.has_attack_protection()
        && relation(ctx, attacker, target) == Relation::Hostile
        && pvp_permits_harm(ctx, attacker, target)
}

/// vmangos `WorldObject::IsValidAttackTarget`: one Character, or its pet, harms another only when
/// the target is flagged for PvP, both are FFA PvP or the two Characters duel.
fn pvp_permits_harm(ctx: &ReducerContext, attacker: &WorldEntity, target: &WorldEntity) -> bool {
    let (Some(by), Some(of)) = (
        crate::pvp::affecting_character(ctx, attacker),
        crate::pvp::affecting_character(ctx, target),
    ) else {
        return true;
    };
    by.guid == of.guid
        || of.flagged
        || by.both_ffa(of)
        || crate::duel::active_opponents(ctx, by.guid, of.guid)
}

/// vmangos `WorldObject::IsValidHelpfulTarget`: blocks help from another Character in an active Duel.
pub(crate) fn pvp_permits_help(
    ctx: &ReducerContext,
    helper: &WorldEntity,
    target: &WorldEntity,
) -> bool {
    let (Some(by), Some(of)) = (
        crate::pvp::affecting_character(ctx, helper),
        crate::pvp::affecting_character(ctx, target),
    ) else {
        return true;
    };
    by.guid == of.guid || !crate::duel::in_active_duel(ctx, of.guid)
}

#[table(
    accessor = game_melee_attack,
    name = "volatile_game_melee_attack",
    public,
    index(accessor = by_target, btree(columns = [target_guid])),
    index(accessor = by_swing_check, btree(columns = [swing_check_ms]))
)]
#[derive(Clone)]
pub struct MeleeAttack {
    #[primary_key]
    pub attacker_guid: u64,
    pub target_guid: u64,
    pub last_swing_ms: u32,
    #[default(0)]
    pub ranged_spell_id: u32,
    #[default(0)]
    pub last_offhand_swing_ms: u32,
    #[default(0)]
    pub rout_ends_ms: u32,
    #[default(0)]
    pub pursuit_ends_ms: u32,
    #[default(0.0)]
    pub leash_x: f32,
    #[default(0.0)]
    pub leash_y: f32,
    /// `SWING_ERROR_*`; the Module sends each change only to the attacker.
    #[default(0u8)]
    pub swing_error: u8,
    /// Realm Clock ms from which the melee tick resolves this row; 0 resolves it on the next tick.
    #[default(0u64)]
    pub swing_check_ms: u64,
    /// The interval `last_swing_ms` began; 0 waits the current one.
    #[default(0u32)]
    pub swing_interval_ms: u32,
    /// The interval `last_offhand_swing_ms` began; 0 waits the current one.
    #[default(0u32)]
    pub offhand_swing_interval_ms: u32,
    /// Start of the current uninterrupted chase failure, scoped to this victim.
    #[default(0u64)]
    pub unreachable_since_ms: u64,
    /// A chase can fail even when the creature is exempt from unreachable evade.
    #[default(false)]
    pub chase_failed: bool,
    #[default(0u64)]
    pub rout_resume_ms: u64,
    #[default(None::<ChaseSample>)]
    pub chase_sample: Option<ChaseSample>,
    /// None for unarmed or legacy deadlines, Some(0) while running, positive
    /// remaining time while another control prevents the timed flee updating.
    #[default(None::<u32>)]
    pub rout_remaining_ms: Option<u32>,
}

/// The target position used by the last chase decision. Kept on the attack so
/// changing victims and leaving combat discard it without a separate sweep.
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct ChaseSample {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub moving: bool,
    pub spline_until_ms: u32,
    pub recheck_ms: u32,
}

impl ChaseSample {
    pub(crate) fn due(self, now: u32) -> bool {
        now.wrapping_sub(self.recheck_ms) < 1 << 31
    }

    pub(crate) fn changed(self, at: (f32, f32, f32), moving: bool) -> bool {
        (self.x, self.y, self.z) != at || self.moving != moving
    }
}

#[test]
fn chase_recheck_requires_a_changed_target_after_the_deadline() {
    let sample = ChaseSample {
        x: 1.0,
        y: 2.0,
        z: 3.0,
        moving: true,
        spline_until_ms: 0,
        recheck_ms: 100,
    };
    assert!(!sample.due(99));
    assert!(sample.due(100));
    assert!(!sample.changed((1.0, 2.0, 3.0), true));
    assert!(sample.changed((1.1, 2.0, 3.0), true));
    assert!(sample.changed((1.0, 2.0, 3.1), true));
    assert!(sample.changed((1.0, 2.0, 3.0), false));
}

// SpellShapeshiftForm.dbc 1.12 SHAPESHIFT_FLAG_DONT_USE_WEAPON (0x10).
// Travel and Aquatic have the flag even though neither grants a natural attack.
fn form_ignores_disarm(form_id: u32, natural_attack_ms: u32) -> bool {
    natural_attack_ms != 0 || matches!(form_id, 3 | 4)
}

/// A Disarm Aura that lands restarts a Character's main hand, and the last one to end restarts each
/// hand that holds a weapon; vmangos Aura::HandleAuraModDisarm. A Form without weapons is untouched.
pub(crate) fn disarm_changed(
    ctx: &ReducerContext,
    previous: Option<&crate::Aura>,
    current: Option<&crate::Aura>,
) {
    use super::swing_clock::{is_character, restart, Hand};
    use crate::items::equip_slot::{MAINHAND, OFFHAND, RANGED};

    let disarmed = |aura: Option<&crate::Aura>| {
        aura.filter(|aura| aura.eff_kind == lyracore_shared::spell::taxonomy::A_DISARM)
            .map(|aura| aura.target_guid)
    };
    let (landed, guid) = match (disarmed(previous), disarmed(current)) {
        (None, Some(guid)) => (true, guid),
        (Some(guid), None) => (false, guid),
        _ => return,
    };
    if !is_character(guid)
        || crate::form::active_form(ctx, guid)
            .is_some_and(|form| form_ignores_disarm(form.form_id, form.natural_attack_ms))
    {
        return;
    }
    if landed {
        restart(ctx, guid, Hand::Main);
        return;
    }
    if crate::spell::is_disarmed(ctx, guid) {
        return;
    }
    for (slot, hand) in [
        (MAINHAND, Hand::Main),
        (OFFHAND, Hand::Off),
        (RANGED, Hand::Ranged),
    ] {
        if super::folds::weapon_profile_in_slot(ctx, guid, slot).is_some() {
            restart(ctx, guid, hand);
        }
    }
}

/// A usable weapon's change in combat restarts its hand's swing, attacking or not, Auto Shot
/// included; vmangos Player::_ApplyItemBonuses. Every change brings the swing check forward,
/// since a hand's delay or presence may change.
pub(crate) fn weapon_changed(ctx: &ReducerContext, character_guid: u64, slot: u8) {
    use super::swing_clock::{restart, Hand};
    use crate::items::equip_slot::{MAINHAND, OFFHAND, RANGED};

    let applies = ctx
        .db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .is_some_and(|character| {
            character.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0
                && crate::spell::chance_on_hit::holds_weapon(
                    crate::form::combat_profile(ctx, character_guid),
                    slot,
                    || crate::spell::is_disarmed(ctx, character_guid),
                )
        });
    match slot {
        MAINHAND if applies => restart(ctx, character_guid, Hand::Main),
        OFFHAND if applies => restart(ctx, character_guid, Hand::Off),
        RANGED if applies => restart(ctx, character_guid, Hand::Ranged),
        _ => MeleeAttack::wake(ctx, character_guid),
    }
}

enum AttackEnd {
    Stop,
    AutoRepeat,
    Restart,
}

impl MeleeAttack {
    /// Swing callbacks can replace the attack or wake another unit before its turn.
    pub(crate) fn get(ctx: &ReducerContext, guid: u64) -> Option<Self> {
        let find = || ctx.db.game_melee_attack().attacker_guid().find(guid);
        let Some(row) =
            crate::pass::with_open(|pass| pass.attacks.entry(guid).or_insert_with(find).clone())
        else {
            return find();
        };
        let encoded = |row: Option<&Self>| {
            row.map(|row| spacetimedb::sats::bsatn::to_vec(row).unwrap_or_default())
        };
        crate::pass::audit(
            "a melee attack",
            || encoded(row.as_ref()),
            || encoded(find().as_ref()),
        );
        row
    }

    pub(super) fn hold(&self) {
        crate::pass::with_open(|pass| pass.attacks.insert(self.attacker_guid, Some(self.clone())));
    }

    pub(crate) fn routing(&self, now: u32) -> bool {
        self.rout_remaining_ms.is_some_and(|ms| ms != 0)
            || crate::creatures::rout_window_open(now, self.rout_ends_ms)
    }

    pub(crate) fn cant_path_to_victim(&self) -> bool {
        self.target_guid != 0
            && self.rout_ends_ms <= crate::creatures::ROUT_SPENT_MS
            && self.chase_failed
    }

    pub(crate) fn unreachable_evade(&self, now: u64) -> bool {
        self.unreachable_since_ms != 0 && now.saturating_sub(self.unreachable_since_ms) > 3000
    }

    pub(crate) fn insert(ctx: &ReducerContext, mut row: Self) -> Self {
        row.swing_check_ms = 0;
        if !lyracore_shared::guid::is_unit(row.attacker_guid) {
            release_spell_victim(ctx, row.attacker_guid, Some(row.target_guid));
        } else if row.ranged_spell_id == 0 {
            super::swing_clock::take_creature_reset(ctx, &mut row);
        }
        let row = ctx.db.game_melee_attack().insert(row);
        row.hold();
        crate::creatures::pet_spell::victim_taken(ctx, row.attacker_guid);
        crate::native::combat::engagement_changed(ctx, None, Some(&row));
        row
    }

    /// A new target, swing clock, or switch between melee and Auto Shot brings the check forward.
    /// A new target or a switch to or from Auto Shot keeps a Character's old stamps in
    /// `game_swing_clock`, as deleting the row does.
    pub(crate) fn update(ctx: &ReducerContext, mut row: Self) -> Self {
        let table = ctx.db.game_melee_attack();
        let old = MeleeAttack::get(ctx, row.attacker_guid);
        if let Some(old) = &old {
            if super::swing_clock::is_character(row.attacker_guid)
                && (old.target_guid, old.ranged_spell_id) != (row.target_guid, row.ranged_spell_id)
            {
                super::swing_clock::park(ctx, old);
            }
            if old.target_guid != row.target_guid {
                // Unit::Attack calls AttackStop(true) before changing victims.
                // It interrupts CURRENT_MELEE_SPELL even on a target switch.
                if old.target_guid != 0 && lyracore_shared::guid::is_unit(row.attacker_guid) {
                    super::queued_strike::interrupt_of(ctx, row.attacker_guid);
                }
                if row.target_guid != 0
                    && row.ranged_spell_id == 0
                    && lyracore_shared::guid::is_unit(row.attacker_guid)
                {
                    // A scripted AttackStart can supply a new row, whereas
                    // threat rotation and pet commands edit the previous row.
                    // AttackStop(true) is not CombatStop. Even a scripted
                    // replacement must retain the old group's extension.
                    row.pursuit_ends_ms = old.pursuit_ends_ms;
                    row.stamp_swing(old.swing_stamp());
                    if let Some(unit) = crate::pass::unit(ctx, row.attacker_guid) {
                        super::swing_clock::restart_creature_offhand(ctx, &mut row, &unit);
                    }
                }
                row.unreachable_since_ms = 0;
                row.chase_failed = false;
                row.chase_sample = None;
                crate::creatures::pet_spell::victim_taken(ctx, row.attacker_guid);
            }
            if old.swing_inputs_differ(&row) {
                row.swing_check_ms = 0;
            }
        }
        let row = table.attacker_guid().update(row);
        row.hold();
        crate::native::combat::engagement_changed(ctx, old.as_ref(), Some(&row));
        row
    }

    // The swing pass has already read this row after all attack callbacks.
    // Moving its check changes no swing inputs or client-visible state.
    pub(super) fn schedule_check(mut self, ctx: &ReducerContext, due: u64) {
        if self.swing_check_ms != due {
            self.swing_check_ms = due;
            ctx.db
                .game_melee_attack()
                .attacker_guid()
                .update(self)
                .hold();
        }
    }

    // A sample changes neither the stance nor either hand. Check the current
    // victim once in case a chase callback switched targets or ended combat.
    pub(crate) fn remember_chase(
        ctx: &ReducerContext,
        guid: u64,
        victim: u64,
        sample: Option<ChaseSample>,
    ) -> bool {
        let table = ctx.db.game_melee_attack();
        let Some(mut row) = MeleeAttack::get(ctx, guid) else {
            return false;
        };
        if row.target_guid != victim || row.chase_sample == sample {
            return false;
        }
        row.chase_sample = sample;
        table.attacker_guid().update(row).hold();
        true
    }

    fn swing_inputs_differ(&self, other: &Self) -> bool {
        let inputs = |row: &Self| {
            (
                row.target_guid,
                row.swing_stamp(),
                row.offhand_stamp(),
                row.ranged_spell_id,
            )
        };
        inputs(self) != inputs(other)
    }

    /// The main hand's stamp, or Auto Shot's on an Auto Shot row.
    pub(crate) fn swing_stamp(&self) -> HandStamp {
        HandStamp {
            last_ms: self.last_swing_ms,
            interval_ms: self.swing_interval_ms,
        }
    }

    pub(crate) fn offhand_stamp(&self) -> HandStamp {
        HandStamp {
            last_ms: self.last_offhand_swing_ms,
            interval_ms: self.offhand_swing_interval_ms,
        }
    }

    pub(crate) fn stamp_swing(&mut self, stamp: HandStamp) {
        self.last_swing_ms = stamp.last_ms;
        self.swing_interval_ms = stamp.interval_ms;
    }

    pub(crate) fn stamp_offhand(&mut self, stamp: HandStamp) {
        self.last_offhand_swing_ms = stamp.last_ms;
        self.offhand_swing_interval_ms = stamp.interval_ms;
    }

    /// Brings the swing check forward to the next tick, for a change the row does not record.
    pub(crate) fn wake(ctx: &ReducerContext, guid: u64) {
        let table = ctx.db.game_melee_attack();
        if let Some(mut row) = MeleeAttack::get(ctx, guid) {
            if row.swing_check_ms != 0 {
                row.swing_check_ms = 0;
                table.attacker_guid().update(row).hold();
            }
        }
    }

    // Stops the attack; vmangos AttackStop also interrupts the queued strike.
    pub(crate) fn delete(ctx: &ReducerContext, guid: u64) -> bool {
        if lyracore_shared::guid::is_unit(guid) {
            return Self::stop_attack(ctx, guid, AttackEnd::Stop);
        }
        let deleted = Self::end_auto_repeat(ctx, guid) || release_spell_victim(ctx, guid, None);
        if deleted {
            crate::combat::queued_strike::interrupt_of(ctx, guid);
        }
        deleted
    }

    // Ends only an Auto Shot loop; vmangos interrupts just the repeat, not a queued strike.
    pub(crate) fn end_auto_repeat(ctx: &ReducerContext, guid: u64) -> bool {
        Self::stop_attack(ctx, guid, AttackEnd::AutoRepeat)
    }

    fn stop_attack(ctx: &ReducerContext, guid: u64, end: AttackEnd) -> bool {
        let table = ctx.db.game_melee_attack();
        let Some(old) = MeleeAttack::get(ctx, guid) else {
            return false;
        };
        table.attacker_guid().delete(guid);
        crate::pass::with_open(|pass| pass.attacks.insert(guid, None));
        // Unit.cpp:4590–4645 distinguishes AttackStop(true) from CombatStop.
        // A vanished or invalid target must still detach from the old group.
        if !matches!(end, AttackEnd::Restart) {
            ctx.db
                .game_creature_group_pursuit()
                .creature_guid()
                .delete(guid);
            crate::combat::drop_extra_attacks(ctx, guid);
        }
        super::swing_clock::park(ctx, &old);
        // Unit::AttackStop detaches the victim and interrupts the melee slot
        // before sending ATTACKSTOP. Leave any replacement attack intact.
        if !matches!(end, AttackEnd::AutoRepeat) {
            super::queued_strike::interrupt_of(ctx, guid);
        }
        crate::native::combat::engagement_changed(ctx, Some(&old), None);
        true
    }
}

pub const SWING_ERROR_NONE: u8 = 0;
pub const SWING_ERROR_NOT_IN_RANGE: u8 = 1;
pub const SWING_ERROR_BAD_FACING: u8 = 2;

#[table(accessor = game_combat_event_live, name = "volatile_game_combat_event_live", public, event)]
pub struct CombatEvent {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub attacker_guid: u64,
    pub target_guid: u64,
    pub damage: u32,
    pub hit_info: u8,
    pub killing_blow: bool,
    pub created_at: Timestamp,
    #[default(0)]
    pub blocked_amount: u32,
    #[default(0)]
    pub ranged_spell_id: u32,
    #[default(0)]
    pub ammo_display_id: u32,
    #[default(false)]
    pub spell_swing: bool,
    #[default(0)]
    pub impact_delay_ms: u32,
    #[default(0u32)]
    pub map_id: u32,
    #[default(0u64)]
    pub instance_id: u64,
    #[default(0i32)]
    pub grid_x: i32,
    #[default(0i32)]
    pub grid_y: i32,
    /// SpellSchool index 0..=6 of the swing's damage.
    #[default(0u8)]
    pub school: u8,
    #[default(0u32)]
    pub resisted: u32,
}

impl CombatEvent {
    pub(crate) fn insert(ctx: &ReducerContext, row: Self) -> Self {
        Self::insert_swing(ctx, row, Default::default())
    }

    pub(crate) fn insert_swing(
        ctx: &ReducerContext,
        row: Self,
        swing: lyracore_protocol::codec::WhiteSwing,
    ) -> Self {
        crate::native::combat::combat_event(ctx, &row, swing);
        ctx.db.game_combat_event_live().insert(row)
    }

    pub(crate) fn signal_at(
        ctx: &ReducerContext,
        attacker: &WorldEntity,
        target_guid: u64,
    ) -> Self {
        let (map_id, instance_id, grid_x, grid_y) = crate::helpers::entity_addr(attacker);
        Self {
            id: 0,
            attacker_guid: attacker.guid,
            target_guid,
            damage: 0,
            hit_info: 0,
            killing_blow: false,
            created_at: crate::time::now(ctx),
            blocked_amount: 0,
            ranged_spell_id: 0,
            ammo_display_id: 0,
            spell_swing: false,
            impact_delay_ms: 0,
            map_id,
            instance_id,
            grid_x,
            grid_y,
            school: 0,
            resisted: 0,
        }
    }
}

#[table(accessor = game_melee_schedule, scheduled(tick_melee))]
pub struct MeleeSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
}

#[table(
    accessor = game_ranged_impact_schedule,
    name = "volatile_game_ranged_impact_schedule",
    scheduled(ranged_impact),
)]
pub struct RangedImpactSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub attacker_guid: u64,
    pub target_guid: u64,
    pub damage: u32,
    #[default(0u32)]
    pub ranged_spell_id: u32,
    #[default(false)]
    pub is_crit: bool,
    #[default(0)]
    pub school: u8,
    #[default(0u32)]
    pub resisted: u32,
    #[default(0u32)]
    pub blocked: u32,
    #[default(0u32)]
    pub absorbed: u32,
}

pub(crate) enum AttackRefusal {
    DeadTarget,
    FriendlyTarget,
    UnselectableTarget,
    /// The target creature is returning home.
    Evading,
    Refused(ActionRefusal),
}

impl From<ActionRefusal> for AttackRefusal {
    fn from(refusal: ActionRefusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<AttackRefusal> for ActionRefusal {
    fn from(refusal: AttackRefusal) -> Self {
        match refusal {
            AttackRefusal::DeadTarget => {
                ActionRefusal::new(ActionRefusalKind::DeadTarget, "target is dead")
            }
            AttackRefusal::FriendlyTarget => "target is friendly".to_string().into(),
            AttackRefusal::UnselectableTarget => "target is not selectable".to_string().into(),
            AttackRefusal::Evading => "target is evading".to_string().into(),
            AttackRefusal::Refused(refusal) => refusal,
        }
    }
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn validate_attack_target(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target_guid: u64,
) -> Result<WorldEntity, ActionRefusal> {
    melee_target(ctx, attacker, target_guid).map_err(Into::into)
}

fn attack_target(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target_guid: u64,
) -> Result<WorldEntity, AttackRefusal> {
    let target = crate::helpers::live_entity(ctx, target_guid)
        .map_err(|_| ActionRefusal::new(ActionRefusalKind::MissingTarget, "no such target"))?;
    if target.map_id != attacker.map_id || target.instance_id != attacker.instance_id {
        return Err(
            ActionRefusal::new(ActionRefusalKind::OtherPartition, "target on another map").into(),
        );
    }
    if target.dead {
        return Err(AttackRefusal::DeadTarget);
    }
    // Isillien remains immune to players after his protection against NPCs ends.
    if !target.detectable_at(crate::time::now_ms(ctx)) || !flags_allow_harm(ctx, attacker, &target)
    {
        return Err(AttackRefusal::UnselectableTarget);
    }
    if target_guid == attacker.guid
        || (ctx.db.game_faction_template().count() > 0 && !may_harm(ctx, attacker, &target))
    {
        return Err(AttackRefusal::FriendlyTarget);
    }
    Ok(target)
}

fn melee_target(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target_guid: u64,
) -> Result<WorldEntity, AttackRefusal> {
    let target = attack_target(ctx, attacker, target_guid)?;
    // vmangos `Unit::Attack` refuses an evading victim.
    if returning_home(ctx, target_guid) {
        return Err(AttackRefusal::Evading);
    }
    Ok(target)
}

pub(crate) fn apply_start_attack(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
) -> Result<(), String> {
    start_melee_attack(ctx, attacker_guid, target_guid)
        .map(|_| ())
        .map_err(|refusal| ActionRefusal::from(refusal).into())
}

pub(crate) fn start_melee_attack(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
) -> Result<AttackStart, AttackRefusal> {
    start_attack(ctx, attacker_guid, target_guid)
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttackStart {
    Armed,
    AlreadyArmed,
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn request_attack(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
) -> Result<AttackStart, ActionRefusal> {
    let accepted = start_attack(ctx, attacker_guid, target_guid).map_err(ActionRefusal::from)?;
    face_requested_melee_target(ctx, attacker_guid, target_guid);
    Ok(accepted)
}

fn face_requested_melee_target(ctx: &ReducerContext, attacker_guid: u64, target_guid: u64) {
    let entities = ctx.db.game_world_entity();
    let Some(mut attacker) = entities.guid().find(attacker_guid) else {
        return;
    };
    if !attacker.is_player() {
        return;
    }
    let Some(target) = entities.guid().find(target_guid) else {
        return;
    };
    let now_micros = crate::time::now_micros(ctx);
    let retained = CreatureSpline::find(ctx, attacker_guid);
    let attacker_at = crate::world::position_on_leg(&attacker, retained.as_deref(), now_micros);
    let attacker_body = super::reach::MeleeBody::on_leg(ctx, &attacker, retained.as_deref());
    let target = super::reach::placed(ctx, &target);
    let (target_body, target_at) = (target.body, target.at);
    let (dx, dy) = (target_at.x - attacker_at.x, target_at.y - attacker_at.y);
    let in_reach = super::reach::in_melee_reach(&attacker_body, &target_body);
    if !in_reach || (dx.abs() <= f32::EPSILON && dy.abs() <= f32::EPSILON) {
        return;
    }

    if retained.as_ref().is_some_and(|spline| {
        spline.dur_ms > 0
            && spline
                .start_micros
                .saturating_add(u64::from(spline.dur_ms) * 1_000)
                > now_micros
    }) {
        return;
    }

    let orientation = dy.atan2(dx);
    if crate::geometry::is_facing(
        attacker_at.x,
        attacker_at.y,
        attacker_at.orientation,
        target_at.x,
        target_at.y,
    ) {
        return;
    }
    crate::creatures::leg::face(ctx, &mut attacker, orientation);
    attacker.update(ctx);
}

fn start_attack(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
) -> Result<AttackStart, AttackRefusal> {
    let attacker = crate::helpers::live_entity(ctx, attacker_guid).map_err(|_| {
        ActionRefusal::new(ActionRefusalKind::MissingActor, "attacker not in world")
    })?;
    if attacker.dead {
        return Err(ActionRefusal::new(
            ActionRefusalKind::DeadActor,
            "dead attackers cannot attack",
        )
        .into());
    }
    if crate::spell::is_action_blocked(ctx, attacker.guid) {
        return Err(ActionRefusal::new(
            ActionRefusalKind::CannotAct,
            format!("attacker {} cannot act (stun/poly/fear)", attacker.guid),
        )
        .into());
    }
    melee_target(ctx, &attacker, target_guid)?;
    if attacker.is_player() && crate::mount::active_mount_spell(ctx, attacker.guid).is_some() {
        return Err(ActionRefusal::new(
            ActionRefusalKind::CannotAct,
            "cannot attack while mounted",
        )
        .into());
    }
    let current = MeleeAttack::get(ctx, attacker_guid);
    let on_target = current
        .as_ref()
        .filter(|attack| attack.target_guid == target_guid);
    // vmangos Unit::Attack leaves an attack on the current victim untouched.
    if on_target.is_some_and(|attack| attack.ranged_spell_id == 0) {
        return Ok(AttackStart::AlreadyArmed);
    }

    if !attacker.is_player() {
        crate::creatures::eventai::movement::end_return(ctx, attacker.guid);
        if arm_creature_engagement(ctx, attacker.guid, target_guid, false) {
            return Ok(AttackStart::Armed);
        }
        if let Some(mut creature) = ctx.db.game_world_entity().guid().find(attacker.guid) {
            if creature.target_guid != target_guid {
                creature.target_guid = target_guid;
                creature.update(ctx);
            }
        }
    }

    let leaves_auto_shot_on_target = on_target.is_some();
    let row = MeleeAttack {
        attacker_guid: attacker.guid,
        target_guid,
        last_swing_ms: 0,
        ranged_spell_id: 0,
        last_offhand_swing_ms: 0,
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
    };
    if MeleeAttack::get(ctx, attacker.guid).is_some() {
        crate::MeleeAttack::update(ctx, row);
    } else {
        crate::MeleeAttack::insert(ctx, row);
    }
    // vmangos Unit::Attack delays the off hand of a new attack to its next swing.
    if attacker.is_player()
        && !leaves_auto_shot_on_target
        && equipped_offhand_weapon_damage(ctx, attacker.guid).is_some()
    {
        super::swing_clock::restart(ctx, attacker.guid, super::swing_clock::Hand::Off);
    }
    Ok(AttackStart::Armed)
}

pub(crate) fn apply_start_ranged_attack(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
    spell_id: u32,
) -> Result<(), CastGateRefusal> {
    use CastRefusalReason as Reason;
    let attacker = crate::helpers::live_entity(ctx, attacker_guid)
        .map_err(|_| "attacker not in world".to_string())?;
    if attacker.dead {
        return Err("dead attackers cannot attack".to_string().into());
    }
    if crate::spell::is_action_blocked(ctx, attacker.guid) {
        return Err(CastGateRefusal::other(
            Reason::Stunned,
            format!("attacker {} cannot act (stun/poly/fear)", attacker.guid),
        ));
    }
    if target_guid == attacker.guid {
        return Err("cannot attack self".to_string().into());
    }

    let ranged_weapon = equipped_ranged_weapon(ctx, attacker.guid)
        .ok_or_else(|| "no ranged weapon equipped".to_string())?;
    // vmangos lets a shot go at an evading creature and shows the evade.
    let target = attack_target(ctx, &attacker, target_guid).map_err(|refusal| {
        let reason = match &refusal {
            AttackRefusal::DeadTarget => Reason::TargetDead,
            AttackRefusal::Refused(refusal)
                if refusal.kind == ActionRefusalKind::OtherPartition =>
            {
                Reason::OutOfRange
            }
            AttackRefusal::FriendlyTarget
            | AttackRefusal::UnselectableTarget
            | AttackRefusal::Evading
            | AttackRefusal::Refused(_) => Reason::Unreported,
        };
        CastGateRefusal::other(reason, ActionRefusal::from(refusal).detail)
    })?;
    {
        let attacker_at = crate::world::position(ctx, &attacker);
        let target_at = crate::world::position(ctx, &target);
        let dist_sq = attacker_at.dist_sq(&target_at);
        if dist_sq > RANGED_RANGE_SQ {
            return Err(CastGateRefusal::other(
                Reason::OutOfRange,
                "ranged target out of range",
            ));
        }
        if dist_sq < MELEE_RANGE_SQ {
            return Err(CastGateRefusal::other(
                Reason::TooClose,
                "ranged target too close",
            ));
        }
        if !crate::geometry::is_facing(
            attacker_at.x,
            attacker_at.y,
            attacker_at.orientation,
            target_at.x,
            target_at.y,
        ) {
            return Err(CastGateRefusal::other(
                Reason::NotInFront,
                "target must be in front of you",
            ));
        }
        if !crate::nav::unit_los(
            ctx,
            &attacker,
            attacker_at.point(),
            target.guid,
            target_at.point(),
        ) {
            return Err(CastGateRefusal::other(
                Reason::NoLineOfSight,
                "target not in line of sight",
            ));
        }

        use crate::items::weapon_subclass as ws;
        if matches!(ranged_weapon.3, ws::BOW | ws::GUN | ws::CROSSBOW) {
            crate::items::ammunition::repeat_ammo(ctx, attacker.guid, spell_id, ranged_weapon.3)?;
        }
    }
    crate::mount::dismount(ctx, attacker.guid);
    let current = MeleeAttack::get(ctx, attacker.guid);
    let interval_ms = super::folds::ranged_swing_interval(ctx, attacker.guid, ranged_weapon.2);
    let first_shot = super::swing_clock::first_shot_stamp(
        ctx,
        attacker.guid,
        current.as_ref(),
        interval_ms,
        crate::time::now_ms(ctx),
    );
    let row = MeleeAttack {
        attacker_guid: attacker.guid,
        target_guid,
        last_swing_ms: first_shot.last_ms,
        ranged_spell_id: spell_id,
        last_offhand_swing_ms: 0,
        rout_ends_ms: 0,
        rout_remaining_ms: None,
        rout_resume_ms: 0,
        pursuit_ends_ms: 0,
        leash_x: 0.0,
        leash_y: 0.0,
        swing_error: 0,
        swing_check_ms: 0,
        swing_interval_ms: first_shot.interval_ms,
        offhand_swing_interval_ms: 0,
        unreachable_since_ms: 0,
        chase_failed: false,
        chase_sample: None,
    };
    if current.is_some() {
        crate::MeleeAttack::update(ctx, row);
    } else {
        crate::MeleeAttack::insert(ctx, row);
    }
    Ok(())
}

pub(crate) fn stop_attack_for(ctx: &ReducerContext, attacker_guid: u64) {
    crate::MeleeAttack::delete(ctx, attacker_guid);
}

#[cfg(test)]
mod swing_input_tests {
    use super::MeleeAttack;

    #[test]
    fn a_failed_chase_needs_neither_a_spell_list_nor_an_evade_timer() {
        let mut row = attack();
        assert!(!row.cant_path_to_victim());
        row.chase_failed = true;
        assert!(row.cant_path_to_victim());
        assert!(!row.unreachable_evade(30_000));
        row.rout_ends_ms = 10;
        assert!(!row.cant_path_to_victim());
        row.rout_ends_ms = 0;
        row.target_guid = 0;
        assert!(!row.cant_path_to_victim());
    }

    #[test]
    fn a_failed_chase_enters_temporary_evade_only_after_three_seconds() {
        let mut row = attack();
        assert!(!row.unreachable_evade(5000));
        row.unreachable_since_ms = 100;
        assert!(!row.unreachable_evade(3100));
        assert!(row.unreachable_evade(3101));
    }

    #[test]
    fn disarm_spares_the_five_forms_that_set_weapons_aside() {
        for form in lyracore_shared::form::FORM_FACTS {
            assert_eq!(
                super::form_ignores_disarm(form.form_id, form.natural_attack_ms),
                matches!(form.form_id, 1 | 3 | 4 | 5 | 8),
                "Form {}",
                form.form_id
            );
        }
    }

    fn attack() -> MeleeAttack {
        MeleeAttack {
            attacker_guid: 1,
            target_guid: 2,
            last_swing_ms: 5_000,
            ranged_spell_id: 0,
            last_offhand_swing_ms: 5_500,
            rout_ends_ms: 0,
            rout_remaining_ms: None,
            rout_resume_ms: 0,
            pursuit_ends_ms: 0,
            leash_x: 0.0,
            leash_y: 0.0,
            swing_error: 0,
            swing_check_ms: 7_000,
            swing_interval_ms: 0,
            offhand_swing_interval_ms: 0,
            unreachable_since_ms: 0,
            chase_failed: false,
            chase_sample: None,
        }
    }

    #[test]
    fn a_target_switch_or_a_switch_to_auto_shot_brings_the_swing_check_forward() {
        let old = attack();
        let switched = |change: fn(&mut MeleeAttack)| {
            let mut new = attack();
            change(&mut new);
            old.swing_inputs_differ(&new)
        };
        assert!(switched(|atk| atk.target_guid = 3));
        assert!(switched(|atk| atk.ranged_spell_id = 75));
        assert!(switched(|atk| atk.last_swing_ms = 6_000));
        assert!(switched(|atk| atk.last_offhand_swing_ms = 6_000));
        assert!(!switched(|atk| {
            atk.pursuit_ends_ms = 20_000;
            atk.leash_x = 1.0;
            atk.swing_error = 1;
            atk.rout_ends_ms = 9_000;
        }));
    }
}

#[cfg(test)]
mod duel_relation_tests {
    use super::{relation_from, Relation};

    #[test]
    fn an_active_duel_makes_a_friendly_opponent_hostile() {
        assert_eq!(relation_from(true, false, || true), Relation::Hostile);
        assert_eq!(relation_from(false, false, || true), Relation::Friendly);
        assert_eq!(relation_from(false, false, || false), Relation::Neutral);
    }
}
