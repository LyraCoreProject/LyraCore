use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use spacetimedb::ReducerContext;

use super::engine::EventAiWorld;
use super::model::{ThreatOrder, ThreatSelection};
use super::{
    ActionResult, CastInstruction, CreatureInstruction, CycleActor, DefinitionRevision,
    EventAiDefinition, EventAiRule, EventAiSubject, EventAiUnit, EventCondition, EventContext,
    EventKind, FriendlyAuraSelection, InstructionTarget, PostureAdmission, SpawnCondition,
    SpellCastTarget, SpellCasterAdmission, SpellCasterRole, SpellStartMode, SpellTargetRole,
};
use crate::creatures::ai::{rout_close_ms, rout_window_open, SCRIPT_FLEE_MS};
use crate::creatures::TickScope;
use crate::{game_creature_ai_definition, game_creature_ai_state, game_creature_spawn};

#[derive(Clone, Copy)]
pub(super) struct CycleContexts {
    actor: CycleActor,
    spawner_guid: Option<u64>,
    now_ms: u64,
}

impl CycleContexts {
    pub(super) fn creature_guid(&self) -> u64 {
        self.actor.creature_guid
    }

    pub(super) fn for_kind(&self, kind: EventKind) -> Option<EventContext> {
        kind.runs_in_cycle().then(|| EventContext {
            current_target_guid: self.actor.current_target_guid,
            spawner_guid: self.spawner_guid,
            engaged: self.actor.engaged,
            ..EventContext::empty(kind, self.actor.creature_guid, self.now_ms)
        })
    }
}

pub(super) fn cycle_contexts<W: EventAiWorld>(
    world: &W,
    scope: &TickScope,
    active: &HashSet<u64>,
) -> Vec<CycleContexts> {
    let actors = world.eventai_cycle_actors(scope, active);
    let now_ms = world.eventai_now_ms();
    actors
        .into_iter()
        .map(|actor| CycleContexts {
            actor,
            spawner_guid: world.eventai_spawner_guid(actor.creature_guid),
            now_ms,
        })
        .collect()
}

#[allow(clippy::too_many_lines)]
pub(crate) fn condition<W: EventAiWorld>(
    world: &W,
    context: &EventContext,
    rule: &EventAiRule,
    choice: u64,
) -> Option<EventContext> {
    let creature = world.eventai_unit(context.creature_guid)?;
    match rule.event {
        EventCondition::TimedInCombat(_) => context.engaged.then_some(*context),
        EventCondition::TimedOutOfCombat(_) => (!world.eventai_is_engaged(creature.guid)
            && !world.eventai_is_evading(creature.guid))
        .then_some(*context),
        EventCondition::TimedGeneric(_) => Some(*context),
        EventCondition::CreatureHealth(health) => ((context.engaged || health.allow_out_of_combat)
            && in_inclusive_pct(
                creature.health,
                creature.max_health,
                u32::from(health.min_pct),
                u32::from(health.max_pct),
            ))
        .then_some(*context),
        EventCondition::CreaturePower(power) => (context.engaged
            && creature.power_type == lyracore_shared::packing::power_type::MANA
            && in_inclusive_pct(
                creature.power,
                creature.max_power,
                u32::from(power.min_pct),
                u32::from(power.max_pct),
            ))
        .then_some(*context),
        EventCondition::TargetRange(range) => {
            if !context.engaged {
                return None;
            }
            let target = world.eventai_unit(context.current_target_guid?)?;
            if (creature.map_id, creature.instance_id) != (target.map_id, target.instance_id) {
                return None;
            }
            // WorldObject::IsInRange skips the inner boundary for overlapping models.
            let radii = world.eventai_bounding_radius(creature.guid)?
                + world.eventai_bounding_radius(target.guid)?;
            let squared = distance_sq(&creature, &target);
            ((range.min_yd == 0 || squared >= (range.min_yd as f32 + radii).powi(2))
                && squared < (range.max_yd as f32 + radii).powi(2))
            .then_some(*context)
        }
        EventCondition::FriendlyHealthDeficit(deficit) if context.engaged => {
            let exclude_actor = rule.instructions.iter().any(|instruction| {
                matches!(
                    instruction.cast(),
                    Some(CastInstruction {
                        spell_id,
                        target: InstructionTarget::EventSubject,
                        ..
                    }) if world.eventai_spell_excludes_caster(*spell_id)
                )
            });
            wounded_friendly(
                world,
                &creature,
                context.current_target_guid,
                deficit,
                exclude_actor,
            )
            .map(|guid| event_target_context(context, guid))
        }
        EventCondition::FriendlyHealthDeficit(_) => None,
        EventCondition::TargetHealth(health) => {
            if !context.engaged {
                return None;
            }
            let target = world.eventai_unit(context.current_target_guid?)?;
            in_inclusive_pct(
                target.health,
                target.max_health,
                u32::from(health.min_pct),
                u32::from(health.max_pct),
            )
            .then_some(*context)
        }
        EventCondition::TargetPower(power) => {
            let target = world.eventai_unit(context.current_target_guid?)?;
            (context.engaged
                && target.power_type == lyracore_shared::packing::power_type::MANA
                && in_inclusive_pct(
                    target.power,
                    target.max_power,
                    u32::from(power.min_pct),
                    u32::from(power.max_pct),
                ))
            .then_some(*context)
        }
        EventCondition::TargetCasting if context.engaged => context
            .current_target_guid
            .filter(|guid| world.eventai_is_casting(*guid))
            .map(|_| *context),
        EventCondition::TargetCasting => None,
        EventCondition::TargetRooted => (context.engaged
            && world.eventai_is_rooted(context.current_target_guid?))
        .then_some(*context),
        EventCondition::OutOfCombatSight(sight) => sight_context(
            world,
            context,
            rule,
            &creature,
            sight.max_range_yd,
            Some(sight),
        ),
        EventCondition::OutOfCombatSightAny(range) => {
            sight_context(world, context, rule, &creature, range, None)
        }
        EventCondition::OnSpawn(spawn) => match spawn {
            SpawnCondition::Always => Some(*context),
            SpawnCondition::Map(map) => (creature.map_id == map.map_id).then_some(*context),
            SpawnCondition::ZoneOrArea(zone) => world
                .eventai_in_zone_or_area(&creature, zone.zone_or_area_id)
                .then_some(*context),
        },
        EventCondition::FriendlyCrowdControlled(condition) if context.engaged => {
            super::friendly::grid_candidate(world, &creature, condition.radius_yd, |candidate| {
                world.eventai_is_engaged(candidate.guid)
                    && world.eventai_is_crowd_controlled(candidate.guid, 0)
            })
            .map(|guid| event_target_context(context, guid))
        }
        EventCondition::FriendlyCrowdControlled(_) => None,
        EventCondition::FriendlyMissingAura(condition) => {
            let actor_admitted = match condition.selection {
                FriendlyAuraSelection::NearbyWhileEngaged => context.engaged,
                FriendlyAuraSelection::MatchActorCombatState => true,
                FriendlyAuraSelection::AnyWhileDisengaged => !context.engaged,
            };
            if !actor_admitted {
                return None;
            }
            super::friendly::grid_candidate(world, &creature, condition.radius_yd, |candidate| {
                let combat_state_matches = match condition.selection {
                    FriendlyAuraSelection::NearbyWhileEngaged => {
                        world.eventai_is_engaged(candidate.guid)
                    }
                    FriendlyAuraSelection::MatchActorCombatState => {
                        !context.engaged || world.eventai_is_engaged(candidate.guid)
                    }
                    FriendlyAuraSelection::AnyWhileDisengaged => true,
                };
                combat_state_matches && !world.eventai_has_aura(candidate.guid, condition.spell_id)
            })
            .map(|guid| event_target_context(context, guid))
        }
        EventCondition::CreatureAura(aura) => {
            (world.eventai_aura_stacks(creature.guid, aura.spell_id) >= aura.stacks)
                .then_some(*context)
        }
        EventCondition::TargetAura(aura) => {
            if !context.engaged {
                return None;
            }
            let target = context.current_target_guid?;
            (world.eventai_aura_stacks(target, aura.spell_id) >= aura.stacks).then_some(*context)
        }
        EventCondition::CreatureMissingAura(aura) => {
            (world.eventai_aura_stacks(creature.guid, aura.spell_id) < aura.stacks)
                .then_some(*context)
        }
        EventCondition::TargetMissingAura(aura) => {
            if !context.engaged {
                return None;
            }
            let target = context.current_target_guid?;
            (world.eventai_aura_stacks(target, aura.spell_id) < aura.stacks).then_some(*context)
        }
        EventCondition::SelectAttackingTarget(range) => {
            let candidates: Vec<u64> = ranked_threat(
                world,
                &creature,
                InstructionTarget::RandomThreat,
                None,
                SpellCasterAdmission::Living,
            )
            .into_iter()
            .filter(|guid| {
                world.eventai_unit(*guid).is_some_and(|candidate| {
                    let distance = distance_yd(&creature, &candidate);
                    distance >= range.min_yd as f32 && distance <= range.max_yd as f32
                })
            })
            .collect();
            pick(choice, &candidates).map(|guid| event_target_context(context, guid))
        }
        EventCondition::FacingTarget(facing) => {
            let target = world.eventai_unit(context.current_target_guid?)?;
            (distance_sq(&creature, &target) <= crate::combat::MELEE_RANGE_SQ
                && actor_is_behind_target(&creature, &target) == facing.behind)
                .then_some(*context)
        }
        // CreatureEventAI::KilledUnit rejects nonplayers before checking playerOnly.
        EventCondition::OnKill(_) => context
            .invoker_is_player
            .or_else(|| {
                context
                    .invoker_guid
                    .and_then(|guid| world.eventai_unit(guid))
                    .map(|victim| victim.is_player)
            })
            .filter(|is_player| *is_player)
            .map(|_| *context),
        EventCondition::OnHitByAura(aura) => context
            .spell_id
            .filter(|id| aura == 0 || world.eventai_spell_has_aura(*id, aura))
            .map(|_| *context),
        EventCondition::OnSpellHit(spell) | EventCondition::OnSpellHitTarget(spell) => {
            ((spell.spell_id == 0 || context.spell_id == Some(spell.spell_id))
                && (spell.school_mask == 0 || context.spell_school_mask & spell.school_mask != 0))
                .then_some(*context)
        }
        EventCondition::OnGroupMemberDied(death) => context
            .creature_entry
            .filter(|entry| death.creature_entry == 0 || death.creature_entry == *entry)
            .map(|_| *context),
        EventCondition::OnSummoned(entry)
        | EventCondition::OnSummonedDeath(entry)
        | EventCondition::OnSummonedDespawn(entry) => {
            (context.creature_entry == Some(entry.creature_entry)).then_some(*context)
        }
        EventCondition::OnReceiveEmote(receive) => (context.emote_id == Some(receive.emote_id)
            && context
                .beneficiary_guid
                .and_then(|guid| world.eventai_unit(guid))
                .filter(|beneficiary| beneficiary.is_player)
                .is_none_or(|beneficiary| {
                    world.eventai_matches_predicate(beneficiary.guid, receive.predicate)
                }))
        .then_some(*context),
        EventCondition::OnReceiveAiEvent(receive) => {
            let sender_matches = receive.sender_entry == 0
                || context
                    .ai_sender_guid
                    .and_then(|guid| world.eventai_unit(guid))
                    .is_some_and(|sender| sender.entry == receive.sender_entry);
            (context.ai_event == Some(receive.kind) && sender_matches).then_some(*context)
        }
        EventCondition::OnDeath(death) => matches!(death.predicate, super::EventPredicate::Always)
            .then_some(())
            .or_else(|| {
                let beneficiary = context
                    .beneficiary_guid
                    .and_then(|guid| world.eventai_unit(guid))
                    .filter(|beneficiary| beneficiary.is_player)?;
                world
                    .eventai_matches_predicate(beneficiary.guid, death.predicate)
                    .then_some(())
            })
            .map(|_| *context),
        EventCondition::OnAggro
        | EventCondition::OnStealthAlert
        | EventCondition::OnScriptEvent(_)
        | EventCondition::OnMovementInform(_)
        | EventCondition::OnEvade
        | EventCondition::OnLeaveCombat
        | EventCondition::OnReachedHome
        | EventCondition::TargetNotReachable => Some(*context),
    }
}

fn sight_context<W: EventAiWorld>(
    world: &W,
    context: &EventContext,
    rule: &EventAiRule,
    creature: &EventAiUnit,
    range: u32,
    filter: Option<super::OutOfCombatSightCondition>,
) -> Option<EventContext> {
    if context.engaged {
        return None;
    }
    let candidate = world.eventai_unit(context.invoker_guid?)?;
    let reach = range as f32
        + world
            .eventai_bounding_radius(creature.guid)
            .unwrap_or_default()
        + world
            .eventai_bounding_radius(candidate.guid)
            .unwrap_or_default();
    if candidate.guid == creature.guid
        || candidate.dead
        || candidate.map_id != creature.map_id
        || candidate.instance_id != creature.instance_id
        || distance_sq(creature, &candidate) >= reach * reach
        || !world.eventai_line_of_sight(creature, &candidate)
    {
        return None;
    }
    let beneficiary = beneficiary_guid(world, candidate.guid);
    if let Some(sight) = filter {
        if (sight.character_only && !candidate.is_player)
            || sight.require_non_hostile
                == world
                    .eventai_factions_hostile(creature.faction_template, candidate.faction_template)
            || beneficiary
                .and_then(|guid| world.eventai_unit(guid))
                .filter(|unit| unit.is_player)
                .is_some_and(|unit| !world.eventai_matches_predicate(unit.guid, sight.predicate))
        {
            return None;
        }
    }
    if let super::ExecutionPolicy::ScriptEvent(policy) = rule.execution {
        if !super::engine::script_predicate_holds(
            world,
            creature.guid,
            Some(candidate.guid),
            policy.predicate,
        ) {
            return None;
        }
    }
    Some(EventContext {
        invoker_guid: Some(candidate.guid),
        beneficiary_guid: beneficiary,
        ..*context
    })
}

pub(super) fn posture_matches<W: EventAiWorld>(
    world: &W,
    context: &EventContext,
    posture: PostureAdmission,
) -> bool {
    let ranged = world
        .eventai_creature_state(context.creature_guid)
        .ranged_posture_active;
    match posture {
        PostureAdmission::Any => true,
        PostureAdmission::RangedOnly => ranged,
        PostureAdmission::MeleeOnly => !ranged,
    }
}

/// Map::ScriptCommand_AssistUnit and AddThreat. Only missing participants abort a step.
pub(super) fn script_combat<W: EventAiWorld>(
    world: &mut W,
    source: u64,
    selected: Option<u64>,
    assist: bool,
) -> ActionResult {
    let Some(actor) = world.eventai_unit(source).filter(|unit| !unit.is_player) else {
        return ActionResult::Refused;
    };
    if !assist && (actor.dead || !world.eventai_is_engaged(source)) {
        return ActionResult::Applied;
    }
    let Some(unit) = selected.and_then(|guid| world.eventai_unit(guid)) else {
        return ActionResult::Refused;
    };
    let enemy = if assist {
        // Unit::GetAttackerForHelper prefers the assisted unit's own victim.
        let Some(enemy) = world
            .eventai_victim(unit.guid)
            .or_else(|| world.eventai_first_attacker(unit.guid))
            .and_then(|guid| world.eventai_unit(guid))
        else {
            return ActionResult::Applied;
        };
        enemy
    } else {
        unit
    };
    if actor.dead
        || enemy.dead
        || source == enemy.guid
        || actor.map_id != enemy.map_id
        || actor.instance_id != enemy.instance_id
        || !world.eventai_valid_attack(&actor, &enemy, assist.then_some(40.0))
    {
        return ActionResult::Applied;
    }
    if assist {
        // Creature::EnterCombatWithTarget never replaces an existing victim.
        let join = match world.eventai_victim(source) {
            Some(current) => current != enemy.guid,
            None => world.eventai_start_attack(source, enemy.guid),
        };
        if join {
            world.eventai_engage_without_threat(source, enemy.guid);
        }
    } else {
        world.eventai_add_zero_threat(source, enemy.guid);
    }
    ActionResult::Applied
}

pub(super) fn execute<W: EventAiWorld>(
    world: &mut W,
    context: &EventContext,
    instruction: &CreatureInstruction,
    choice: u64,
) -> ActionResult {
    match instruction {
        CreatureInstruction::AssistUnit(target) | CreatureInstruction::AddThreat(target) => {
            let selected = unit_target(world, context, *target, None, choice);
            script_combat(
                world,
                context.creature_guid,
                selected,
                matches!(instruction, CreatureInstruction::AssistUnit(_)),
            )
        }
        CreatureInstruction::AttackStart(target) => {
            let Some(selected) = unit_target(world, context, *target, None, choice) else {
                return ActionResult::Refused;
            };
            if selected == context.creature_guid
                || world
                    .eventai_unit(context.creature_guid)
                    .is_none_or(|actor| actor.dead)
            {
                return ActionResult::Refused;
            }
            if world.eventai_start_attack(context.creature_guid, selected) {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        CreatureInstruction::PlaySound(play) => {
            let Some(playback) = play.sound.playback(|| {
                let guid = unit_target(world, context, play.target, None, choice)?;
                world.eventai_unit(guid)?.is_player.then_some(guid)
            }) else {
                return ActionResult::Refused;
            };
            if world.eventai_play_sound(context.creature_guid, play.sound.sound_id, playback) {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        CreatureInstruction::Emote(emote) | CreatureInstruction::TargetedEmote(emote) => {
            let Some(target_guid) = unit_target(world, context, emote.target, None, choice) else {
                return ActionResult::Refused;
            };
            let applied = if matches!(instruction, CreatureInstruction::TargetedEmote(_)) {
                world.eventai_targeted_emote(context.creature_guid, emote.emote_id, target_guid)
            } else {
                world.eventai_deliver_emote(context.creature_guid, emote.emote_id, target_guid)
            };
            if applied {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        CreatureInstruction::RandomEmote(emote) => {
            let Some(emote_id) = emote
                .emote_ids
                .get(choice as usize % emote.emote_ids.len())
                .copied()
            else {
                return ActionResult::Refused;
            };
            if emote_id < 0 {
                return ActionResult::Applied;
            }
            if world.eventai_deliver_emote(context.creature_guid, emote_id as u32, 0) {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        CreatureInstruction::FleeForAssist | CreatureInstruction::FleeWithText(_) => {
            if world
                .eventai_unit(context.creature_guid)
                .is_none_or(|actor| actor.dead || actor.is_player)
            {
                return ActionResult::Refused;
            }
            let Some(rout_ends_ms) = world.eventai_rout_ends_ms(context.creature_guid) else {
                return ActionResult::Refused;
            };
            if rout_window_open(context.now_ms as u32, rout_ends_ms)
                || (matches!(instruction, CreatureInstruction::FleeForAssist)
                    && world.seek_assistance(context.creature_guid))
            {
                return ActionResult::Applied;
            }
            world.stamp_eventai_rout(
                context.creature_guid,
                rout_close_ms(context.now_ms as u32, SCRIPT_FLEE_MS),
            );
            ActionResult::Applied
        }
        CreatureInstruction::CallForHelp(help) => call_for_help(world, context, help.radius_yd),
        _ => ActionResult::Unsupported,
    }
}

fn selected_creature<W: EventAiWorld>(
    world: &W,
    actor: &EventAiUnit,
    subject: super::relay::RelaySubject,
) -> Option<u64> {
    world.eventai_subject(actor.guid, 0, subject, 0)
}

pub(super) fn target<W: EventAiWorld>(
    world: &W,
    context: &EventContext,
    target_policy: InstructionTarget,
    cast: Option<&CastInstruction>,
    choice: u64,
) -> Option<SpellCastTarget> {
    let creature = world.eventai_unit(context.creature_guid)?;
    let admission = spell_caster_admission(context, &creature);
    if target_policy == InstructionTarget::NoExplicitSpellTarget {
        return cast
            .is_none_or(|cast| {
                spell_target_eligible(world, &creature, &creature, cast, admission, false)
            })
            .then_some(SpellCastTarget::None);
    }
    if target_policy == InstructionTarget::EligibleCasterArea {
        nearest_area(world, &creature, target_policy, cast, admission)?;
        return Some(SpellCastTarget::CasterArea);
    }
    let provided = context
        .event_target_guid
        .or(context.invoker_guid)
        .or(context.current_target_guid);
    // Fieldless policies remain readable in previously stored definitions.
    let unflagged = |order| {
        attacking_target(
            world,
            &creature,
            ThreatSelection { order, flags: 0 },
            cast,
            choice,
        )
    };
    let target_guid = match target_policy {
        InstructionTarget::Friendly(selector) => {
            super::friendly::select(world, &creature, provided, selector, cast, choice)
        }
        InstructionTarget::GameObjectTarget(_) => return None,
        InstructionTarget::CreatureTarget(subject)
        | InstructionTarget::CreatureSource(subject)
        | InstructionTarget::CreatureSelf(subject) => selected_creature(world, &creature, subject),
        InstructionTarget::NearbyRelaySource(super::relay::RelayNearby {
            entry,
            radius_yd: radius,
        }) => {
            let radius = radius as f32;
            let mut nearby: Vec<_> = world
                .eventai_units_near(&creature, radius)
                .into_iter()
                .filter(|unit| {
                    unit.guid != creature.guid
                        && !unit.is_player
                        && unit.entry == entry
                        && distance_sq(&creature, unit) <= radius * radius
                })
                .map(|unit| unit.guid)
                .collect();
            nearby.sort_unstable();
            pick(choice, &nearby)
        }
        InstructionTarget::MapEventTarget(event) => {
            world.eventai_map_unit(&creature, event, crate::map_event::Participant::Target)
        }
        InstructionTarget::MapEventSource(event) => {
            world.eventai_map_unit(&creature, event, crate::map_event::Participant::Source)
        }
        InstructionTarget::CurrentOpponent => context.current_target_guid,
        InstructionTarget::SelfActor => Some(context.creature_guid),
        InstructionTarget::Invoker => context.invoker_guid,
        InstructionTarget::Beneficiary => context.beneficiary_guid,
        InstructionTarget::AiSender => context.ai_sender_guid,
        InstructionTarget::Spawner => context.spawner_guid,
        InstructionTarget::EventSubject => context.event_target_guid,
        InstructionTarget::ProvidedTarget => provided,
        InstructionTarget::HighestThreat | InstructionTarget::HighestThreatCharacter => {
            ranked_threat(world, &creature, target_policy, cast, admission)
                .first()
                .copied()
        }
        InstructionTarget::RandomThreat
        | InstructionTarget::RandomThreatCharacter
        | InstructionTarget::RandomHostileManaUser => pick(
            choice,
            &ranked_threat(world, &creature, target_policy, cast, admission),
        ),
        InstructionTarget::RandomThreatCharacterExceptHighest => {
            let candidates = ranked_threat(world, &creature, target_policy, cast, admission);
            pick(choice, candidates.get(1..).unwrap_or_default())
        }
        InstructionTarget::EligibleCasterArea | InstructionTarget::NoExplicitSpellTarget => {
            unreachable!("target shape handled before unit selection")
        }
        InstructionTarget::OwnerOrSelf => {
            let (charmer, owner) = world.eventai_charmer_and_owner(&creature);
            let guid = if charmer != 0 { charmer } else { owner };
            let controller = (guid != 0)
                .then(|| world.eventai_unit(guid))
                .flatten()
                .filter(|unit| {
                    unit.map_id == creature.map_id && unit.instance_id == creature.instance_id
                });
            Some(controller.map_or(creature.guid, |unit| unit.guid))
        }
        InstructionTarget::Owner => {
            let (_, owner) = world.eventai_charmer_and_owner(&creature);
            (owner != 0).then_some(owner)
        }
        InstructionTarget::NearestHostilePlayer(radius) => {
            let radius = if radius == 0 {
                world.eventai_spell_range(cast?.spell_id)?
            } else {
                radius
            };
            nearest_hostile_player(world, &creature, radius as f32)
        }
        InstructionTarget::Threat(selection) => {
            attacking_target(world, &creature, selection, cast, choice)
        }
        InstructionTarget::SecondThreat => unflagged(ThreatOrder::Second),
        InstructionTarget::RandomThreatExceptHighest => unflagged(ThreatOrder::RandomExceptHighest),
        InstructionTarget::FarthestHostile => unflagged(ThreatOrder::Farthest),
    }?;
    let candidate = world.eventai_unit(target_guid)?;
    if candidate.is_player
        && matches!(
            target_policy,
            InstructionTarget::CreatureTarget(_)
                | InstructionTarget::CreatureSource(_)
                | InstructionTarget::CreatureSelf(_)
        )
    {
        return None;
    }
    candidate_eligible(
        world,
        &creature,
        &candidate,
        target_policy,
        cast,
        admission,
        killed_invoker_target(context, target_policy, target_guid),
    )
    .then_some(SpellCastTarget::Unit(target_guid))
}

pub(super) fn unit_target<W: EventAiWorld>(
    world: &W,
    context: &EventContext,
    target_policy: InstructionTarget,
    cast: Option<&CastInstruction>,
    choice: u64,
) -> Option<u64> {
    match target(world, context, target_policy, cast, choice)? {
        SpellCastTarget::Unit(guid) => Some(guid),
        SpellCastTarget::None | SpellCastTarget::CasterArea => None,
    }
}

pub(super) fn cast<W: EventAiWorld>(
    world: &mut W,
    context: &EventContext,
    cast: &CastInstruction,
    selected: SpellCastTarget,
    forced: bool,
) -> ActionResult {
    let Some(actor) = world.eventai_unit(context.creature_guid) else {
        return ActionResult::Refused;
    };
    let admission = spell_caster_admission(context, &actor);
    let selected_guid = match selected {
        SpellCastTarget::Unit(guid) => Some(guid),
        SpellCastTarget::None | SpellCastTarget::CasterArea => None,
    };
    let caster = match cast.caster_role {
        SpellCasterRole::Actor => actor,
        SpellCasterRole::Selected => {
            let Some(caster) = selected_guid.and_then(|guid| world.eventai_unit(guid)) else {
                return ActionResult::Refused;
            };
            caster
        }
    };
    let spell_target = match cast.target_role {
        SpellTargetRole::Selected => selected,
        SpellTargetRole::Actor => SpellCastTarget::Unit(actor.guid),
        SpellTargetRole::Caster => SpellCastTarget::Unit(caster.guid),
        SpellTargetRole::None => SpellCastTarget::None,
        SpellTargetRole::CasterArea => SpellCastTarget::CasterArea,
    };
    if let SpellCastTarget::Unit(target_guid) = spell_target {
        let Some(target) = world.eventai_unit(target_guid) else {
            return ActionResult::Refused;
        };
        if !spell_target_eligible(
            world,
            &caster,
            &target,
            cast,
            admission,
            context.kind == EventKind::OnKill && context.invoker_guid == Some(target_guid),
        ) {
            return ActionResult::Refused;
        }
    }
    if world.eventai_is_casting(caster.guid)
        && !cast.interrupt_previous
        && cast.start_mode == SpellStartMode::Direct
    {
        return ActionResult::Refused;
    }
    // vmangos `Map::ScriptCommand_CastSpell` uses `Creature::TryToCast` for a creature caster.
    let judged_guid = match spell_target {
        SpellCastTarget::Unit(guid) => guid,
        SpellCastTarget::None | SpellCastTarget::CasterArea => caster.guid,
    };
    if !forced
        && !caster.is_player
        && world.eventai_unforced_cast_refused(caster.guid, judged_guid, cast.spell_id)
    {
        return ActionResult::Refused;
    }
    if world.eventai_start_spell(
        &caster,
        cast.spell_id,
        cast.start_mode,
        spell_target,
        cast.interrupt_previous,
        admission,
    ) {
        if cast.distance_after_start {
            let distance = world.eventai_spell_range(cast.spell_id).unwrap_or(0) as f32;
            world.set_eventai_ranged_posture(actor.guid, distance, 0.0);
        }
        ActionResult::Applied
    } else {
        ActionResult::Refused
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct AuthoredCombat {
    pub casting: bool,
    pub main_spell_posture: bool,
}

impl AuthoredCombat {
    pub(crate) fn of(definition: &EventAiDefinition) -> Self {
        let mut authored = AuthoredCombat::default();
        for rule in &definition.rules {
            if !rule.event.runs_while_engaged() {
                continue;
            }
            for instruction in &rule.instructions {
                let cast = instruction.cast();
                authored.casting |= cast.is_some();
                authored.main_spell_posture |= cast.is_some_and(|cast| cast.main_spell);
            }
        }
        authored
    }
}

pub(crate) fn authored_combat(ctx: &ReducerContext, creature_guid: u64) -> AuthoredCombat {
    composed_definition(ctx, creature_guid, None).authored
}

pub(crate) fn current_definition_revision(
    ctx: &ReducerContext,
    creature_guid: u64,
) -> DefinitionRevision {
    definition_for(ctx, creature_guid).revision
}

pub(super) fn definition_for(ctx: &ReducerContext, creature_guid: u64) -> Rc<EventAiDefinition> {
    composed_definition(ctx, creature_guid, None).definition
}

pub(super) fn definition_with_state(
    ctx: &ReducerContext,
    guid: u64,
    state: Option<crate::CreatureAiState>,
) -> (Rc<EventAiDefinition>, super::CreatureState) {
    let original = state.as_ref().map_or(0, |row| row.original_ai_entry);
    let definition = composed_definition(ctx, guid, Some(original)).definition;
    (
        definition,
        state.map(super::CreatureState::from).unwrap_or_default(),
    )
}

#[derive(Clone)]
struct ComposedDefinition {
    definition: Rc<EventAiDefinition>,
    authored: AuthoredCombat,
}

impl ComposedDefinition {
    fn of(definition: EventAiDefinition) -> Self {
        Self {
            authored: AuthoredCombat::of(&definition),
            definition: Rc::new(definition),
        }
    }
}

#[derive(Default)]
struct DefinitionCache {
    entries: HashMap<u32, Option<EventAiDefinition>>,
    has_individual_rules: Option<bool>,
    // For a creature without rules of its own: the subject alone tells two of an entry apart, and
    // nothing reads it after the composition.
    shared: HashMap<u32, ComposedDefinition>,
    // A creature's spawn source guid, the other input to its definition, is fixed for its life.
    creatures: HashMap<(u64, u32), ComposedDefinition>,
}

thread_local! {
    static DEFINITION_CACHE: RefCell<Option<DefinitionCache>> = const { RefCell::new(None) };
}

/// Decodes each definition at most once while `body` runs; `body` must not write a definition.
pub(crate) fn with_definition_cache<T>(body: impl FnOnce() -> T) -> T {
    struct RestoreCache(Option<DefinitionCache>);
    impl Drop for RestoreCache {
        fn drop(&mut self) {
            DEFINITION_CACHE.with(|cache| *cache.borrow_mut() = self.0.take());
        }
    }
    let _restore = RestoreCache(
        DEFINITION_CACHE.with(|cache| cache.replace(Some(DefinitionCache::default()))),
    );
    body()
}

fn composed_definition(
    ctx: &ReducerContext,
    creature_guid: u64,
    original: Option<u32>,
) -> ComposedDefinition {
    let Some(creature) = crate::pass::unit(ctx, creature_guid) else {
        return ComposedDefinition::of(EventAiDefinition::empty(creature_guid));
    };
    // CreatureAISelector gives these named scripts priority over EventAI.
    if matches!(
        (creature.map_id, creature.entry),
        (409, 11666)
            | (90, 7800)
            | (
                531,
                crate::creatures::ouro::SCARAB | crate::creatures::ouro::MOUND
            )
    ) || crate::creatures::bat_rider::rider(&creature)
        || crate::creatures::cycle::aq_trash::scripted(&creature)
        || !super::runs_eventai(ctx, &creature)
    {
        return ComposedDefinition::of(EventAiDefinition::empty(creature_guid));
    }
    let entry = || {
        let original = original.unwrap_or_else(|| {
            ctx.db
                .game_creature_ai_state()
                .creature_guid()
                .find(creature.guid)
                .map_or(0, |state| state.original_ai_entry)
        });
        if original == 0 {
            creature.entry
        } else {
            original
        }
    };
    DEFINITION_CACHE.with(|cache| match cache.borrow_mut().as_mut() {
        Some(cache) => {
            let key = (creature.guid, creature.entry);
            if let Some(composed) = cache.creatures.get(&key) {
                return composed.clone();
            }
            let ai_entry = entry();
            let of_entry = cache
                .entries
                .entry(ai_entry)
                .or_insert_with(|| entry_definition(ctx, ai_entry));
            let compose = |own| {
                let rows = of_entry.iter().cloned().chain(own).collect();
                ComposedDefinition::of(EventAiDefinition::compose(creature_guid, rows))
            };
            // Entry definitions have guid zero. Only an individual definition needs the spawn source.
            let individual = *cache.has_individual_rules.get_or_insert_with(|| {
                ctx.db
                    .game_creature_ai_definition()
                    .by_guid()
                    .filter(1u64..)
                    .next()
                    .is_some()
            });
            let own = if individual || creature_guid == 0 {
                own_definition(ctx, creature_guid)
            } else {
                crate::pass::audit(
                    "individual AI definition",
                    || false,
                    || own_definition(ctx, creature_guid).is_some(),
                );
                None
            };
            let composed = match own {
                None => cache
                    .shared
                    .entry(ai_entry)
                    .or_insert_with(|| compose(None))
                    .clone(),
                own => compose(own),
            };
            cache.creatures.insert(key, composed.clone());
            composed
        }
        None => {
            let rows = entry_definition(ctx, entry())
                .into_iter()
                .chain(own_definition(ctx, creature_guid))
                .collect();
            ComposedDefinition::of(EventAiDefinition::compose(creature_guid, rows))
        }
    })
}

fn entry_definition(ctx: &ReducerContext, entry: u32) -> Option<EventAiDefinition> {
    ctx.db
        .game_creature_ai_definition()
        .by_entry()
        .filter(&entry)
        .min_by_key(|row| row.id)
        .map(|row| restore_definition(ctx, EventAiSubject::Entry(row.creature_entry), row))
}

fn restore_definition(
    ctx: &ReducerContext,
    subject: EventAiSubject,
    row: super::tables::CreatureAiDefinition,
) -> EventAiDefinition {
    EventAiDefinition {
        subject,
        revision: DefinitionRevision {
            value: row.definition_revision,
        },
        rules: row
            .rules
            .into_iter()
            .filter(|rule| {
                !matches!(
                    (row.creature_entry, rule.source_rule_id),
                    (12339, 1233905 | 1233906)
                ) && !crate::encounter::dungeons::zulgurub::creatures::replaces(
                    row.creature_entry,
                    rule.source_rule_id,
                )
            })
            .filter_map(|rule| rule.restore(ctx, row.definition_revision))
            .collect(),
    }
}

/// The definition of this one creature, or of the spawn that it stands for.
fn own_definition(ctx: &ReducerContext, creature_guid: u64) -> Option<EventAiDefinition> {
    let definitions = ctx.db.game_creature_ai_definition();
    let source_guid = ctx
        .db
        .game_creature_spawn()
        .guid()
        .find(creature_guid)
        .map_or(0, |spawn| spawn.source_guid);
    definitions
        .by_guid()
        .filter(&creature_guid)
        .min_by_key(|row| row.id)
        .or_else(|| {
            (source_guid != 0)
                .then(|| {
                    definitions
                        .by_guid()
                        .filter(&source_guid)
                        .min_by_key(|row| row.id)
                })
                .flatten()
        })
        .map(|row| restore_definition(ctx, EventAiSubject::Guid(row.creature_guid), row))
}

fn in_inclusive_pct(value: u32, max: u32, min_pct: u32, max_pct: u32) -> bool {
    if max == 0 {
        return false;
    }
    let percent = u64::from(value) * 100 / u64::from(max);
    percent >= u64::from(min_pct) && percent <= u64::from(max_pct)
}

fn wounded_friendly<W: EventAiWorld>(
    world: &W,
    creature: &EventAiUnit,
    victim: Option<u64>,
    condition: super::FriendlyHealthDeficitCondition,
    exclude_actor: bool,
) -> Option<u64> {
    let radius = condition.radius_yd as f32 + world.eventai_bounding_radius(creature.guid)?;
    let qualifies = |other: &EventAiUnit| {
        let missing = other.max_health.saturating_sub(other.health);
        let wounded = if condition.percent {
            u64::from(missing) * 100
                > u64::from(condition.missing_health) * u64::from(other.max_health)
        } else {
            missing > condition.missing_health
        };
        wounded
            && !other.dead
            && !other.is_player
            && other.owner_guid == 0
            && (!exclude_actor || other.guid != creature.guid)
            && other.map_id == creature.map_id
            && other.instance_id == creature.instance_id
            && (other.guid == creature.guid
                || world
                    .eventai_factions_friendly(creature.faction_template, other.faction_template))
            && world.eventai_selectable(other.guid)
            && world
                .eventai_bounding_radius(other.guid)
                .is_some_and(|other_radius| {
                    distance_sq(creature, other) < (radius + other_radius).powi(2)
                })
    };
    if let Some(victim) = victim {
        return world
            .eventai_hostile_references(victim)
            .into_iter()
            .filter_map(|guid| world.eventai_unit(guid))
            .find(qualifies)
            .map(|unit| unit.guid);
    }
    world
        .eventai_units_near(creature, radius)
        .into_iter()
        .find(|unit| qualifies(unit) && world.eventai_is_engaged(unit.guid))
        .map(|unit| unit.guid)
}

fn event_target_context(context: &EventContext, guid: u64) -> EventContext {
    EventContext {
        event_target_guid: Some(guid),
        ..*context
    }
}

pub(crate) fn beneficiary_guid<W: EventAiWorld>(world: &W, guid: u64) -> Option<u64> {
    let invoker = world.eventai_unit(guid)?;
    (invoker.owner_guid != 0 && world.eventai_unit(invoker.owner_guid).is_some())
        .then_some(invoker.owner_guid)
        .or(Some(invoker.guid))
}

fn compare_distance(origin: &EventAiUnit, first: &EventAiUnit, second: &EventAiUnit) -> Ordering {
    distance_sq(origin, first)
        .partial_cmp(&distance_sq(origin, second))
        .unwrap_or(Ordering::Equal)
        .then(first.guid.cmp(&second.guid))
}

fn actor_is_behind_target(actor: &EventAiUnit, target: &EventAiUnit) -> bool {
    let direction = (actor.y - target.y).atan2(actor.x - target.x);
    (direction - target.orientation).cos() < 0.0
}

fn ranked_threat<W: EventAiWorld>(
    world: &W,
    creature: &EventAiUnit,
    target: InstructionTarget,
    cast: Option<&CastInstruction>,
    admission: SpellCasterAdmission,
) -> Vec<u64> {
    world
        .eventai_threat(creature.guid)
        .into_iter()
        .filter_map(|(guid, _)| {
            let source = world.eventai_unit(guid)?;
            candidate_eligible(world, creature, &source, target, cast, admission, false)
                .then_some(guid)
        })
        .collect()
}

fn nearest_area<W: EventAiWorld>(
    world: &W,
    creature: &EventAiUnit,
    target: InstructionTarget,
    cast: Option<&CastInstruction>,
    admission: SpellCasterAdmission,
) -> Option<u64> {
    ranked_threat(world, creature, target, cast, admission)
        .into_iter()
        .filter_map(|guid| {
            let target = world.eventai_unit(guid)?;
            Some((guid, distance_yd(creature, &target)))
        })
        .min_by(|a, b| {
            a.1.partial_cmp(&b.1)
                .unwrap_or(Ordering::Equal)
                .then(a.0.cmp(&b.0))
        })
        .map(|(guid, _)| guid)
}

fn nearest_hostile_player<W: EventAiWorld>(
    world: &W,
    actor: &EventAiUnit,
    radius: f32,
) -> Option<u64> {
    let size = world.eventai_bounding_radius(actor.guid)?;
    world
        .eventai_units_near(
            actor,
            radius + size + lyracore_shared::spatial::GRID_CELL_SIZE,
        )
        .into_iter()
        .filter(|unit| unit.is_player && world.eventai_hostile_player(actor, unit))
        .filter_map(|unit| {
            let distance =
                (distance_yd(actor, &unit) - size - world.eventai_bounding_radius(unit.guid)?)
                    .max(0.0);
            (distance < radius).then_some((unit.guid, distance))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
        .map(|(guid, _)| guid)
}

fn attacking_target<W: EventAiWorld>(
    world: &W,
    actor: &EventAiUnit,
    selection: ThreatSelection,
    cast: Option<&CastInstruction>,
    choice: u64,
) -> Option<u64> {
    use lyracore_shared::creature_spell_list::select_flag;
    use ThreatOrder::*;
    let flags = if selection.flags == 0 {
        select_flag::NO_TOTEM
    } else {
        selection.flags
    };
    let range = match cast {
        Some(cast) => world.eventai_spell_range(cast.spell_id)?,
        None => 0,
    };
    // Creature::SelectAttackingTarget advances the raw iterator before testing a unit.
    let skipped = usize::from(matches!(selection.order, Second | RandomExceptHighest));
    let mut candidates = world
        .eventai_threat(actor.guid)
        .into_iter()
        .skip(skipped)
        .filter_map(|(guid, _)| {
            let unit = world.eventai_unit(guid)?;
            if unit.dead || unit.map_id != actor.map_id || unit.instance_id != actor.instance_id {
                return None;
            }
            let distance = world.eventai_attack_distance(actor, &unit, flags)?;
            if (range != 0 && distance >= range as f32)
                || (flags & select_flag::IN_LOS != 0 && !world.eventai_line_of_sight(actor, &unit))
            {
                return None;
            }
            Some((
                guid,
                if selection.order == Nearest {
                    distance_sq(actor, &unit)
                } else {
                    distance
                },
            ))
        });
    match selection.order {
        Second => candidates.next(),
        Last => candidates.next_back(),
        Random | RandomExceptHighest => pick(choice, &candidates.collect::<Vec<_>>()),
        Nearest => candidates.min_by(|a, b| a.1.total_cmp(&b.1)),
        // Keep the first threat entry on equal combat distances.
        Farthest => candidates.rev().max_by(|a, b| a.1.total_cmp(&b.1)),
    }
    .map(|(guid, _)| guid)
}

fn candidate_eligible<W: EventAiWorld>(
    world: &W,
    actor: &EventAiUnit,
    candidate: &EventAiUnit,
    target: InstructionTarget,
    cast: Option<&CastInstruction>,
    admission: SpellCasterAdmission,
    allow_dead_selected: bool,
) -> bool {
    if (candidate.dead
        && !allow_dead_selected
        && !(admission == SpellCasterAdmission::DeadCreatureCallback
            && candidate.guid == actor.guid
            && !candidate.is_player))
        || candidate.map_id != actor.map_id
        || candidate.instance_id != actor.instance_id
    {
        return false;
    }
    let hostile = matches!(
        target,
        InstructionTarget::CurrentOpponent
            | InstructionTarget::HighestThreat
            | InstructionTarget::RandomThreat
            | InstructionTarget::HighestThreatCharacter
            | InstructionTarget::RandomThreatCharacter
            | InstructionTarget::RandomThreatCharacterExceptHighest
            | InstructionTarget::RandomHostileManaUser
            | InstructionTarget::EligibleCasterArea
    );
    if hostile
        && !world.eventai_factions_hostile(actor.faction_template, candidate.faction_template)
    {
        return false;
    }
    let character = matches!(
        target,
        InstructionTarget::HighestThreatCharacter
            | InstructionTarget::RandomThreatCharacter
            | InstructionTarget::RandomThreatCharacterExceptHighest
    );
    if character && !candidate.is_player {
        return false;
    }
    if target == InstructionTarget::RandomHostileManaUser
        && candidate.power_type != lyracore_shared::packing::power_type::MANA
    {
        return false;
    }
    cast.is_none_or(|cast| {
        selection_spell_eligible(
            world,
            actor,
            candidate,
            cast,
            admission,
            allow_dead_selected,
        )
    })
}

fn selection_spell_eligible<W: EventAiWorld>(
    world: &W,
    actor: &EventAiUnit,
    selected: &EventAiUnit,
    cast: &CastInstruction,
    admission: SpellCasterAdmission,
    allow_dead_selected: bool,
) -> bool {
    if cast.start_mode == SpellStartMode::Triggered {
        return true;
    }
    if cast.caster_role == SpellCasterRole::Selected
        && cast.target_role == SpellTargetRole::Actor
        && !spell_target_eligible(world, actor, selected, cast, admission, allow_dead_selected)
    {
        return false;
    }
    let caster = match cast.caster_role {
        SpellCasterRole::Actor => actor,
        SpellCasterRole::Selected => selected,
    };
    let target = match cast.target_role {
        SpellTargetRole::Selected => selected,
        SpellTargetRole::Actor => actor,
        SpellTargetRole::Caster => caster,
        SpellTargetRole::CasterArea => selected,
        SpellTargetRole::None => caster,
    };
    spell_target_eligible(
        world,
        caster,
        target,
        cast,
        admission,
        allow_dead_selected && target.guid == selected.guid,
    )
}

fn spell_target_eligible<W: EventAiWorld>(
    world: &W,
    caster: &EventAiUnit,
    target: &EventAiUnit,
    cast: &CastInstruction,
    admission: SpellCasterAdmission,
    allow_dead_target: bool,
) -> bool {
    if (target.dead
        && !allow_dead_target
        && !(admission == SpellCasterAdmission::DeadCreatureCallback
            && target.guid == caster.guid
            && !target.is_player))
        || target.map_id != caster.map_id
        || target.instance_id != caster.instance_id
        || !world.eventai_line_of_sight(caster, target)
        || (cast.character_only && !target.is_player)
        || (cast.aura_absent && world.eventai_has_aura(target.guid, cast.spell_id))
        || (cast.target_must_be_casting && !world.eventai_is_casting(target.guid))
    {
        return false;
    }
    let Some(range) = world.eventai_spell_range(cast.spell_id) else {
        return false;
    };
    range == 0 || target.guid == caster.guid || distance_yd(caster, target) <= range as f32
}

fn killed_invoker_target(
    context: &EventContext,
    target_policy: InstructionTarget,
    selected_guid: u64,
) -> bool {
    context.kind == EventKind::OnKill
        && matches!(
            target_policy,
            InstructionTarget::Invoker | InstructionTarget::ProvidedTarget
        )
        && context.invoker_guid == Some(selected_guid)
}

fn spell_caster_admission(context: &EventContext, actor: &EventAiUnit) -> SpellCasterAdmission {
    if matches!(
        context.kind,
        EventKind::OnDeath | EventKind::OnSpellHit | EventKind::OnSpellHitTarget
    ) && !actor.is_player
    {
        SpellCasterAdmission::DeadCreatureCallback
    } else {
        SpellCasterAdmission::Living
    }
}

fn call_for_help<W: EventAiWorld>(
    world: &mut W,
    context: &EventContext,
    radius: u32,
) -> ActionResult {
    let Some(caller) = world
        .eventai_unit(context.creature_guid)
        .filter(|unit| !unit.dead && !unit.is_player)
    else {
        return ActionResult::Refused;
    };
    // ScriptCommand_CallForHelp succeeds even when Creature::CallForHelp has no victim.
    // The selected script target may be someone else entirely.
    if radius > 0 && caller.owner_guid == 0 {
        if let Some(victim) = world.eventai_victim(caller.guid) {
            world.eventai_call_for_help(caller.guid, victim, radius as f32);
        }
    }
    ActionResult::Applied
}

pub(super) fn pick<T: Copy>(choice: u64, candidates: &[T]) -> Option<T> {
    if candidates.is_empty() {
        return None;
    }
    candidates.get(choice as usize % candidates.len()).copied()
}

fn distance_yd(first: &EventAiUnit, second: &EventAiUnit) -> f32 {
    distance_sq(first, second).sqrt()
}

pub(super) fn distance_sq(first: &EventAiUnit, second: &EventAiUnit) -> f32 {
    let (dx, dy, dz) = (second.x - first.x, second.y - first.y, second.z - first.z);
    dx * dx + dy * dy + dz * dz
}

pub(super) fn zone_combat<W: EventAiWorld>(
    world: &mut W,
    creature_guid: u64,
    initial: bool,
) -> ActionResult {
    let Some(creature) = world
        .eventai_unit(creature_guid)
        .filter(|unit| !unit.dead && !unit.is_player)
    else {
        return ActionResult::Refused;
    };
    if !crate::instance::is_dungeon_map(creature.map_id) {
        return ActionResult::Applied;
    }
    let targets = world.eventai_zone_players(creature_guid);
    // Creature::SetInCombatWithZone limits only the opening AttackStart to one grid.
    if initial && world.eventai_victim(creature_guid).is_none() {
        if let Some(target) = targets
            .iter()
            .map(|(player, _)| player)
            .filter(|target| {
                distance_yd(&creature, target) <= lyracore_shared::terrain::ADT_SIZE
                    && world.eventai_factions_hostile(
                        creature.faction_template,
                        target.faction_template,
                    )
            })
            .min_by(|first, second| compare_distance(&creature, first, second))
        {
            world.eventai_start_attack(creature_guid, target.guid);
        }
    }
    for (target, pet) in targets {
        if initial || !world.eventai_is_engaged(target.guid) {
            world.eventai_engage_without_threat(creature_guid, target.guid);
            if let Some(pet) = pet {
                world.eventai_engage_without_threat(creature_guid, pet);
            }
        }
    }
    ActionResult::Applied
}
