use crate::{CreatureAiRuleState, CreatureAiState};
use std::collections::BTreeMap;

use spacetimedb::{ReducerContext, Table};

use super::mobility::game_creature_ai_summon_origin;
use super::{
    ActionResult, BroadcastLine, CreatureInstruction, CreatureState, CycleActor,
    DefinitionRevision, EngagedFight, EventAiDefinition, EventAiRequest, EventAiRule, EventAiUnit,
    EventCondition, EventContext, EventPredicate, ExecutionPolicy, InstructionSelection,
    RecurrencePolicy, RuleState, SpeakInstruction, SpeechMode, SummonLocation,
};
use crate::chat::{is_supported_chat_type, CHAT_SAY, CHAT_TEXT_EMOTE, CHAT_YELL};
use crate::creatures::herd::{self, Awake};
use crate::creatures::TickScope;
use crate::quest::{EventAiQuestCredit, EventAiQuestCreditContext, QuestCreditOutcome};
use crate::{game_aura, game_spell};
use crate::{
    game_creature_ai_broadcast_text, game_creature_ai_rule_state, game_creature_ai_spell_metadata,
    game_creature_ai_state, game_creature_ai_summon, game_creature_template, game_faction_template,
    game_melee_attack, game_world_entity, WorldEntity,
};

pub(crate) trait EventAiWorld {
    fn eventai_now_ms(&self) -> u64;
    /// Whether an evaluation without a fight has nothing to do now.
    fn eventai_quiet(&self, _creature_guid: u64) -> bool {
        false
    }
    /// Takes the result of [`quiet_until`].
    fn eventai_note_quiet(&mut self, _creature_guid: u64, _until_ms: u64) {}
    fn eventai_fights(&self, scope: &TickScope) -> Vec<EngagedFight>;
    /// In GUID order.
    fn eventai_cycle_actors(&self, scope: &TickScope, active: &Awake) -> Vec<CycleActor>;
    /// Those after `visited` that were quiet until an earlier creature of the cycle changed one of
    /// their rows.
    fn eventai_woken(&self, _active: &Awake, _visited: u64) -> Vec<CycleActor> {
        Vec::new()
    }
    fn eventai_definition(&self, creature_guid: u64) -> std::rc::Rc<EventAiDefinition>;
    fn eventai_creature_state(&self, creature_guid: u64) -> CreatureState;
    fn eventai_definition_and_state(
        &self,
        guid: u64,
    ) -> (std::rc::Rc<EventAiDefinition>, CreatureState) {
        (
            self.eventai_definition(guid),
            self.eventai_creature_state(guid),
        )
    }
    fn eventai_rule_state(&self, creature_guid: u64, rule_id: u64) -> Option<RuleState>;
    fn eventai_unit(&self, guid: u64) -> Option<EventAiUnit>;
    fn credit_source(&self, guid: u64) -> Option<EventAiUnit> {
        self.eventai_unit(guid)
    }
    fn eventai_bounding_radius(&self, guid: u64) -> Option<f32>;
    fn eventai_spawner_guid(&self, creature_guid: u64) -> Option<u64>;
    /// The living units in the cells around `center`; callers check the distance.
    fn eventai_units_near(&self, center: &EventAiUnit, radius_yd: f32) -> Vec<EventAiUnit>;
    /// NearestFriendlyUnitCheck includes dead players. Spell admission runs after selection.
    fn eventai_players_near(&self, center: &EventAiUnit, radius_yd: f32) -> Vec<EventAiUnit>;
    /// Unit::AddHatedBy inserts at the front, independently of threat amount.
    fn eventai_hostile_references(&self, victim: u64) -> Vec<u64>;
    fn eventai_selectable(&self, guid: u64) -> bool;
    fn eventai_charmer_and_owner(&self, actor: &EventAiUnit) -> (u64, u64);
    fn eventai_attack_distance(
        &self,
        actor: &EventAiUnit,
        target: &EventAiUnit,
        flags: u32,
    ) -> Option<f32>;
    fn eventai_hostile_player(&self, actor: &EventAiUnit, player: &EventAiUnit) -> bool;
    /// Raw rows in `threat::rank` order. A skipped rank can refer to an ineligible unit.
    fn eventai_threat(&self, creature_guid: u64) -> Vec<(u64, i64)>;
    fn eventai_has_aura(&self, guid: u64, spell_id: u32) -> bool;
    fn eventai_aura_stacks(&self, guid: u64, spell_id: u32) -> u32;
    fn eventai_is_crowd_controlled(&self, guid: u64, dispel_type: u32) -> bool;
    fn eventai_is_casting(&self, guid: u64) -> bool;
    fn eventai_is_rooted(&self, guid: u64) -> bool;
    fn eventai_spell_has_aura(&self, spell_id: u32, aura: u32) -> bool;
    fn eventai_unforced_cast_refused(
        &self,
        caster_guid: u64,
        target_guid: u64,
        spell_id: u32,
    ) -> bool;
    fn eventai_factions_friendly(&self, first: u32, second: u32) -> bool;
    fn eventai_factions_hostile(&self, first: u32, second: u32) -> bool;
    fn eventai_line_of_sight(&self, first: &EventAiUnit, second: &EventAiUnit) -> bool;
    fn eventai_spell_range(&self, spell_id: u32) -> Option<u32>;
    fn eventai_spell_excludes_caster(&self, spell_id: u32) -> bool;
    fn eventai_is_engaged(&self, guid: u64) -> bool;
    fn eventai_is_evading(&self, guid: u64) -> bool;
    fn eventai_matches_predicate(&self, guid: u64, predicate: EventPredicate) -> bool;
    /// vmangos `IsConditionSatisfied(id, target, map, creature, CONDITION_FROM_EVENTAI)`.
    fn eventai_condition_holds(&self, creature_guid: u64, target: Option<u64>, id: u32) -> bool;
    fn eventai_in_zone_or_area(&self, unit: &EventAiUnit, zone_or_area_id: u32) -> bool;
    fn eventai_combat_action_ready(&self, guid: u64) -> bool;
    /// None for a creature that cannot flee: it has no fight, or it prevents fleeing.
    fn eventai_rout_ends_ms(&self, creature_guid: u64) -> Option<u32>;
    fn eventai_broadcast(&self, id: u32, speaker_guid: u64) -> Option<BroadcastLine>;
    fn eventai_summon_location(&self, id: u32) -> Option<SummonLocation>;
    fn eventai_summon_template_exists(&self, entry: u32) -> bool;
    fn eventai_roll(&self) -> u32;

    fn set_eventai_phase(&mut self, creature_guid: u64, phase: u8);
    fn eventai_appearance(
        &mut self,
        source: u64,
        selected: u64,
        condition: u32,
        step: super::relay::DirectAppearance,
    ) -> bool;
    fn apply_eventai_presentation(
        &mut self,
        creature_guid: u64,
        lifecycle_id: u64,
        revision: DefinitionRevision,
        instruction: super::CreaturePresentationInstruction,
    ) -> bool;
    fn adopt_eventai_revision(
        &mut self,
        creature_guid: u64,
        revision: DefinitionRevision,
    ) -> CreatureState;
    fn put_eventai_rule_state(&mut self, creature_guid: u64, rule_id: u64, state: RuleState);
    fn delete_eventai_rule_state(&mut self, creature_guid: u64, rule_id: u64);
    fn reap_eventai_rule_state(&mut self, creature_guid: u64, definition: &EventAiDefinition);
    fn eventai_deliver_line(
        &mut self,
        speaker_guid: u64,
        target_guid: u64,
        chat_type: u8,
        language: u8,
        message: String,
        broadcast_id: Option<u32>,
    ) -> bool;
    fn eventai_script_taxi(&mut self, player: u64, path: u32) -> bool;
    fn eventai_meeting_stone(&mut self, player: u64, area: u32) -> bool;
    fn eventai_set_pvp(&mut self, _player: u64, _enabled: bool) -> bool {
        false
    }
    fn eventai_create_item(&mut self, player: u64, item: super::relay::ScriptItem);
    fn eventai_change(&mut self, guid: u64, change: super::relay::ScriptChange) -> bool;
    fn eventai_play_sound(&mut self, source: u64, id: u32, playback: super::SoundPlayback) -> bool;
    fn eventai_deliver_sound(&mut self, source_guid: u64, sound_id: u32, chat_type: u8);
    fn eventai_deliver_emote(&mut self, source_guid: u64, emote_id: u32, target_guid: u64) -> bool;
    fn eventai_targeted_emote(&mut self, source_guid: u64, emote_id: u32, target_guid: u64)
        -> bool;
    fn eventai_start_spell(
        &mut self,
        caster: &EventAiUnit,
        spell_id: u32,
        mode: super::SpellStartMode,
        target: super::SpellCastTarget,
        interrupt_previous: bool,
        admission: super::SpellCasterAdmission,
    ) -> bool;
    fn eventai_scale_selected_threat(&mut self, operation: crate::threat::ScaleSelectedThreat);
    fn eventai_scale_all_threat(&mut self, operation: crate::threat::ScaleAllThreat);
    fn eventai_credit_quest(
        &mut self,
        request: EventAiQuestCredit,
        credit_context: EventAiQuestCreditContext,
    ) -> QuestCreditOutcome;
    fn seek_assistance(&mut self, _guid: u64) -> bool {
        false
    }
    fn stamp_eventai_rout(&mut self, creature_guid: u64, ends_ms: u32);
    fn set_eventai_ranged_posture(&mut self, creature_guid: u64, distance_yd: f32, angle_rad: f32);
    fn apply_eventai_movement(
        &mut self,
        creature_guid: u64,
        operation: super::MovementOperation,
    ) -> bool;
    fn eventai_move_to(&mut self, guid: u64, selected: u64, step: super::model::PointMove) -> bool;
    fn eventai_teleport(&mut self, _guid: u64, _step: super::relay::ScriptTeleport) -> bool {
        false
    }
    fn eventai_change_npc_flags(&mut self, guid: u64, change: super::RelayFlagChange) -> bool;
    fn eventai_nearest_player(&self, guid: u64, radius: u32) -> Option<u64>;
    fn eventai_turn(&mut self, guid: u64, angle: f32, only_stopped: bool) -> bool;
    fn eventai_move_home(&mut self, guid: u64) -> bool;
    fn eventai_chase(&mut self, guid: u64, target: u64, motion: super::FollowInstruction) -> bool;
    fn eventai_distance_from(&mut self, guid: u64, target: u64, yards: f32) -> bool;
    fn eventai_victim(&self, creature_guid: u64) -> Option<u64>;
    fn eventai_call_for_help(&mut self, creature_guid: u64, victim_guid: u64, radius: f32);
    fn eventai_claim_summon_sequence(&mut self, lifetime_ms: u32) -> u64;
    fn eventai_release_summon_sequence(&mut self, sequence: u64);
    fn eventai_place_summon(
        &mut self,
        sequence: u64,
        guid: u64,
        entry: u32,
        location: &SummonLocation,
        summoner: &EventAiUnit,
        at_contact: bool,
    ) -> bool;
    fn eventai_summon_at_random_object(
        &mut self,
        _actor: u64,
        _rule: super::model::RandomObjectSummon,
        _choice: u64,
    ) -> bool {
        false
    }
    fn eventai_engage_summon(&mut self, summon_guid: u64, target_guid: u64);
    fn eventai_map_unit(
        &self,
        actor: &EventAiUnit,
        event: u32,
        role: crate::map_event::Participant,
    ) -> Option<u64>;
    fn eventai_first_attacker(&self, guid: u64) -> Option<u64>;
    fn eventai_valid_attack(
        &self,
        actor: &EventAiUnit,
        target: &EventAiUnit,
        range: Option<f32>,
    ) -> bool;
    fn eventai_add_zero_threat(&mut self, creature: u64, target: u64);
    fn eventai_start_attack(&mut self, creature_guid: u64, target_guid: u64) -> bool;
    fn eventai_combat_stop(&mut self, guid: u64);
    fn eventai_interrupt_casts(&mut self, guid: u64, spell_id: u32, with_delayed: bool);
    fn eventai_follow(&mut self, guid: u64, target: u64, follow: super::FollowInstruction) -> bool;
    fn eventai_escort(&mut self, _guid: u64, _leader: Option<u64>) -> bool {
        false
    }
    fn eventai_add_aura(&mut self, guid: u64, caster: u64, aura: super::ScriptAura) -> bool;
    fn eventai_remove_aura(&mut self, target_guid: u64, spell_id: u32) -> bool;
    fn eventai_send_script_event(
        &mut self,
        source: u64,
        target: Option<u64>,
        event: super::model::ScriptEventCondition,
    ) -> bool;
    fn eventai_send_nearby(&mut self, source: u64, send: super::NearbyEvent) -> bool;
    fn eventai_subject(
        &self,
        actor: u64,
        selected: u64,
        subject: super::relay::RelaySubject,
        choice: u64,
    ) -> Option<u64>;
    fn eventai_group(
        &mut self,
        source: u64,
        selected: u64,
        action: super::relay::DirectGroup,
        condition: u32,
    ) -> bool;
    fn eventai_respawn(&mut self, source: u64, spawn: u64, even_alive: bool) -> bool;
    fn eventai_force_despawn(
        &mut self,
        creature_guid: u64,
        delay_ms: u32,
        respawn_secs: u32,
    ) -> bool;
    fn eventai_throw_ai_event(
        &mut self,
        source_guid: u64,
        invoker_guid: u64,
        kind: super::AiEventKind,
        radius_yd: u32,
    ) -> bool;
    fn eventai_set_spell_list(&mut self, creature_guid: u64, list: u32) -> bool;
    fn eventai_set_auto_attack(&mut self, creature_guid: u64, enabled: bool) -> bool;
    fn eventai_zone_players(&self, creature_guid: u64) -> Vec<(EventAiUnit, Option<u64>)>;
    fn eventai_engage_without_threat(&mut self, creature_guid: u64, target_guid: u64);
    fn eventai_set_sheath(&mut self, creature_guid: u64, state: u8) -> bool;
    fn eventai_update_entry(&mut self, creature_guid: u64, entry: u32) -> bool;
    fn eventai_set_stand_state(&mut self, creature_guid: u64, stand_state: u8) -> bool;
    fn eventai_set_react_state(
        &mut self,
        creature_guid: u64,
        state: super::CreatureReactState,
    ) -> bool;
    fn eventai_set_command_state(
        &mut self,
        guid: u64,
        state: crate::creatures::pet::ScriptPetCommand,
        target: u64,
    ) -> bool;
    fn eventai_remove_guardians(&mut self, summoner_guid: u64, creature_entry: u32) -> bool;
    fn eventai_set_lethal_damage_floor(
        &mut self,
        creature_guid: u64,
        revision: DefinitionRevision,
        threshold: u32,
    ) -> bool;
    fn eventai_lethal_self_damage(&mut self, guid: u64) -> bool;
    fn eventai_force_death(&mut self, creature_guid: u64) -> bool;
    fn eventai_notify_encounter(
        &mut self,
        source_guid: u64,
        notification: super::NotifyEncounterInstruction,
    ) -> bool;
    fn eventai_set_variable(&mut self, variable: crate::saved_variable::SavedVariable);
    fn eventai_summon_object(
        &mut self,
        source: u64,
        summon: crate::gameobject::script::ObjectSummon,
    ) -> bool;
    fn eventai_custom_animation(
        &mut self,
        source: u64,
        anim: crate::gameobject::script::SpawnAnimation,
    ) -> bool;
    fn eventai_object(&mut self, source: u64, selected: u64, command: super::ObjectCommand)
        -> bool;
    fn eventai_map_event(
        &mut self,
        source: u64,
        target: u64,
        command: super::MapEventCommand,
    ) -> bool;
    fn eventai_start_for_all(
        &mut self,
        source: u64,
        target: u64,
        command: super::relay::StartForAll,
        catalogue_version: u64,
    ) -> bool;
    fn eventai_object_target(&self, actor: u64, spawn: u64) -> Option<u64>;
    fn eventai_instance_write(
        &mut self,
        actor: u64,
        source: u64,
        write: crate::encounter::script::InstanceWrite,
    ) -> bool;
    fn eventai_start_relay(
        &mut self,
        relay_id: u32,
        source_guid: u64,
        selected_guid: u64,
        random_state: u64,
        catalogue_version: u64,
    ) -> bool;
}

pub(crate) fn evaluate<W: EventAiWorld>(world: &mut W, request: EventAiRequest<'_>) -> u64 {
    let (scope, active) = match request {
        EventAiRequest::Edge(context) => {
            return evaluate_creature(world, RequestContexts::Edge(context));
        }
        EventAiRequest::Cycle { scope, active } => (scope, active),
    };
    let actors = world.eventai_cycle_actors(scope, active);
    let mut left = super::combat::cycle_contexts(world, actors);
    left.reverse();
    let mut visited = 0;
    while let Some(contexts) = left.pop() {
        let guid = contexts.creature_guid();
        visited += evaluate_cycle(world, contexts);
        let woken = world.eventai_woken(active, guid);
        let woken = super::combat::cycle_contexts(world, woken);
        herd::take_turns(&mut left, woken, |contexts| contexts.creature_guid());
    }
    visited
}

fn evaluate_cycle<W: EventAiWorld>(world: &mut W, contexts: super::combat::CycleContexts) -> u64 {
    let idle = (!contexts.engaged()).then(|| contexts.creature_guid());
    let contexts = RequestContexts::Cycle(contexts);
    if idle.is_some_and(|guid| world.eventai_quiet(guid)) {
        herd::check_skipped("EventAI", || evaluate_creature(world, contexts));
        return 0;
    }
    let visited = evaluate_creature(world, contexts);
    if let Some(guid) = idle {
        // The rules may have given the creature another entry or phase.
        let (definition, state) = world.eventai_definition_and_state(guid);
        let until = quiet_until(world, guid, &definition, state);
        world.eventai_note_quiet(guid, until);
    }
    visited
}

/// Returns the number of instructions of the creature's rules.
fn evaluate_creature<W: EventAiWorld>(world: &mut W, contexts: RequestContexts) -> u64 {
    let creature_guid = match &contexts {
        RequestContexts::Edge(context) => context.creature_guid,
        RequestContexts::Cycle(contexts) => contexts.creature_guid(),
    };
    let (definition, mut initial) = world.eventai_definition_and_state(creature_guid);
    let instructions = definition
        .rules
        .iter()
        .map(|rule| rule.instructions.len() as u64)
        .sum::<u64>();
    if initial.definition_revision != definition.revision {
        initial = world.adopt_eventai_revision(creature_guid, definition.revision);
    }
    world.reap_eventai_rule_state(creature_guid, &definition);
    // MoveInLineOfSight presents one unit to every matching rule before
    // continuing to the next visitor. Each invocation sees the last one's
    // cooldowns, phase changes and once-only state.
    let mut visited_sight = false;
    let entering_combat = matches!(
        contexts,
        RequestContexts::Edge(EventContext {
            kind: super::EventKind::OnAggro,
            ..
        })
    );
    for (index, rule) in definition.rules.iter().enumerate() {
        if entering_combat
            && matches!(rule.execution, ExecutionPolicy::ScriptEvent(_))
            && world
                .eventai_rule_state(creature_guid, rule.source_rule_id)
                .is_some_and(|state| !state.executing)
        {
            world.delete_eventai_rule_state(creature_guid, rule.source_rule_id);
        }
        let Some(context) = contexts.for_kind(rule.event.kind()) else {
            // UpdateEventsOn_UpdateAI also ticks cooldowns for callback-only events.
            if matches!(contexts, RequestContexts::Cycle(_))
                && rule.allowed_phases.bits != u32::MAX
                && matches!(rule.recurrence, RecurrencePolicy::Repeat(_))
            {
                if let Some(state) = world.eventai_rule_state(creature_guid, rule.source_rule_id) {
                    let phase = world.eventai_creature_state(creature_guid).phase;
                    update_phase_timer(world, creature_guid, rule, state, phase);
                }
            }
            continue;
        };
        if context.kind == super::EventKind::OutOfCombatSight && context.invoker_guid.is_none() {
            if !visited_sight && !context.engaged {
                visited_sight = true;
                visit_sight(world, context, &definition.rules);
            }
            continue;
        }
        // A preceding rule may have changed phase, engagement or even the creature's life.
        let state = if index == 0 {
            initial
        } else {
            world.eventai_creature_state(creature_guid)
        };
        evaluate_rule(world, &context, rule, state);
    }
    instructions
}

/// Until when an evaluation without a fight does nothing, as long as no row of the creature changes.
/// 0 when the next one can act, or when that depends on other units.
pub(crate) fn quiet_until<W: EventAiWorld>(
    world: &W,
    guid: u64,
    definition: &EventAiDefinition,
    creature: CreatureState,
) -> u64 {
    let now = world.eventai_now_ms();
    let mut until = herd::UNTIL_CHANGED;
    if creature.definition_revision != definition.revision {
        return 0;
    }
    for rule in &definition.rules {
        let state = world.eventai_rule_state(guid, rule.source_rule_id);
        let waits = state.is_some_and(|state| now < state.next_eligible_ms);
        let spent = state.is_some_and(|state| state.consumed || state.executing);
        let in_cycle = rule.event.kind().runs_in_cycle();
        // `update_phase_timer` writes on each visit.
        if waits && !spent && rule.allowed_phases.bits != u32::MAX {
            return 0;
        }
        if !in_cycle {
            continue;
        }
        let stale = state.is_some_and(|state| {
            state.lifecycle_id != creature.lifecycle_id
                || state.engagement_id != creature.engagement_id
        });
        if stale || (state.is_none() && initial_window(rule, false).is_some()) {
            return 0;
        }
        if spent || !phase_allowed(rule, creature.phase) || needs_combat(rule.event) {
            continue;
        }
        match state {
            Some(state) if waits => until = until.min(state.next_eligible_ms),
            _ => return 0,
        }
    }
    until
}

enum RequestContexts {
    Edge(EventContext),
    Cycle(super::combat::CycleContexts),
}

impl RequestContexts {
    fn for_kind(&self, kind: super::EventKind) -> Option<EventContext> {
        match self {
            RequestContexts::Edge(context) => (context.kind == kind).then_some(*context),
            RequestContexts::Cycle(contexts) => contexts.for_kind(kind),
        }
    }
}

fn visit_sight<W: EventAiWorld>(
    world: &mut W,
    mut context: super::EventContext,
    rules: &[super::EventAiRule],
) {
    let Some(actor) = world.eventai_unit(context.creature_guid) else {
        return;
    };
    let sight = rules
        .iter()
        .filter_map(|rule| match rule.event {
            super::EventCondition::OutOfCombatSight(s) => Some((rule, s.max_range_yd)),
            super::EventCondition::OutOfCombatSightAny(range) => Some((rule, range)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let range = sight.iter().map(|(_, r)| *r).max().unwrap_or(0) as f32;
    let reach = range
        + world
            .eventai_bounding_radius(actor.guid)
            .unwrap_or_default();
    let visitors =
        super::friendly::visitors(&actor, reach, |r| world.eventai_units_near(&actor, r))
            .filter(|visitor| visitor.guid != actor.guid && !visitor.dead)
            .map(|visitor| (visitor.guid, visitor.is_player))
            .collect::<Vec<_>>();
    if visitors.is_empty() {
        return;
    }
    // Without a player, character-only sight cannot fire. Existing state
    // still needs its lifecycle and paused timer checks on each visit.
    if !visitors.iter().any(|&(_, player)| player)
        && sight.iter().all(|(rule, _)| {
            matches!(rule.event, EventCondition::OutOfCombatSight(s) if s.character_only)
                && world
                    .eventai_rule_state(actor.guid, rule.source_rule_id)
                    .is_none()
        })
    {
        return;
    }
    for (visitor, _) in visitors {
        context.invoker_guid = Some(visitor);
        for &(rule, _) in &sight {
            let state = world.eventai_creature_state(actor.guid);
            evaluate_rule(world, &context, rule, state);
        }
    }
}

fn needs_combat(event: EventCondition) -> bool {
    match event {
        EventCondition::TimedInCombat(_)
        | EventCondition::CreaturePower(_)
        | EventCondition::TargetRange(_)
        | EventCondition::FriendlyHealthDeficit(_)
        | EventCondition::FriendlyCrowdControlled(_)
        | EventCondition::TargetHealth(_)
        | EventCondition::TargetPower(_)
        | EventCondition::TargetCasting
        | EventCondition::TargetRooted
        | EventCondition::TargetAura(_)
        | EventCondition::TargetMissingAura(_) => true,
        EventCondition::CreatureHealth(health) => !health.allow_out_of_combat,
        EventCondition::FriendlyMissingAura(condition) => {
            condition.selection == super::FriendlyAuraSelection::NearbyWhileEngaged
        }
        _ => false,
    }
}

fn timer_checkpoint(rule: &EventAiRule, now_ms: u64) -> u64 {
    if rule.allowed_phases.bits == u32::MAX {
        0
    } else {
        now_ms.saturating_add(1)
    }
}

fn phase_allowed(rule: &EventAiRule, phase: u8) -> bool {
    phase < 32 && rule.allowed_phases.bits & (1u32 << phase) != 0
}

// Store the last update plus one so a timer can start at time zero. An excluded
// phase freezes only delays longer than this update. Once due, a timer stays due.
fn update_phase_timer<W: EventAiWorld>(
    world: &mut W,
    guid: u64,
    rule: &EventAiRule,
    mut state: RuleState,
    phase: u8,
) {
    let now = world.eventai_now_ms();
    if state.next_eligible_ms <= now || state.consumed || state.executing {
        return;
    }
    if let Some(previous) = state.paused_at_ms.checked_sub(1) {
        if previous == now {
            return;
        }
        if !phase_allowed(rule, phase) {
            state.next_eligible_ms = state
                .next_eligible_ms
                .saturating_add(now.saturating_sub(previous));
        }
    }
    state.paused_at_ms = now.saturating_add(1);
    world.put_eventai_rule_state(guid, rule.source_rule_id, state);
}

pub(super) fn script_predicate_holds<W: EventAiWorld>(
    world: &W,
    creature_guid: u64,
    target: Option<u64>,
    predicate: EventPredicate,
) -> bool {
    match predicate {
        EventPredicate::Always => true,
        EventPredicate::Condition(id) => world.eventai_condition_holds(creature_guid, target, id),
        EventPredicate::Map(_)
        | EventPredicate::GameEventRunning(_)
        | EventPredicate::GameEventNotRunning(_) => {
            world.eventai_matches_predicate(creature_guid, predicate)
        }
        _ => target.is_some_and(|guid| world.eventai_matches_predicate(guid, predicate)),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep EventAI event predicates together for comparison with the source event table"
)]
fn evaluate_rule<W: EventAiWorld>(
    world: &mut W,
    context: &EventContext,
    rule: &EventAiRule,
    mut creature_state: CreatureState,
) {
    if rule.event.kind() != context.kind {
        return;
    }
    let mut state = world.eventai_rule_state(context.creature_guid, rule.source_rule_id);
    if state.is_some_and(|s| {
        s.lifecycle_id != creature_state.lifecycle_id
            || s.engagement_id != creature_state.engagement_id
    }) {
        world.delete_eventai_rule_state(context.creature_guid, rule.source_rule_id);
        state = None;
    }
    if let (Some(window), None) = (initial_window(rule, context.engaged), state) {
        let delay = roll_window(world, window.min_ms, window.max_ms);
        let initial = RuleState {
            next_eligible_ms: context.now_ms.saturating_add(delay),
            consumed: false,
            lifecycle_id: creature_state.lifecycle_id,
            engagement_id: creature_state.engagement_id,
            invocation_seed: 0,
            invocation_started: false,
            executing: false,
            invocation_branch: 0,
            paused_at_ms: timer_checkpoint(rule, context.now_ms),
        };
        world.put_eventai_rule_state(context.creature_guid, rule.source_rule_id, initial);
        // A zero-delay script timer is due on the first update. Native rules
        // reserve that update for initialization.
        if delay != 0 || !matches!(rule.execution, ExecutionPolicy::ScriptEvent(_)) {
            return;
        }
        state = Some(initial);
    }
    if let Some(waiting) = state.filter(|state| context.now_ms < state.next_eligible_ms) {
        if rule.allowed_phases.bits != u32::MAX && context.kind.runs_in_cycle() {
            update_phase_timer(
                world,
                context.creature_guid,
                rule,
                waiting,
                creature_state.phase,
            );
        }
        return;
    }
    if !phase_allowed(rule, creature_state.phase)
        || state.is_some_and(|state| state.consumed || state.executing)
    {
        return;
    }

    // Cooldowns, initial draws and stale-state cleanup above still apply
    // when combat::condition cannot accept this event outside combat.
    if !context.engaged && needs_combat(rule.event) {
        return;
    }
    if rule.posture != super::PostureAdmission::Any
        && !super::combat::posture_matches(world, context, rule.posture)
    {
        return;
    }
    if rule.execution == ExecutionPolicy::CombatAction
        && !world.eventai_combat_action_ready(context.creature_guid)
    {
        return;
    }

    if let ExecutionPolicy::ScriptEvent(policy) = rule.execution {
        if policy.not_casting && world.eventai_is_casting(context.creature_guid) {
            return;
        }
        // Sight has no invoker until the scan tests each candidate.
        if context.kind != super::EventKind::OutOfCombatSight
            && !script_predicate_holds(
                world,
                context.creature_guid,
                context.invoker_guid.or(context.current_target_guid),
                policy.predicate,
            )
        {
            return;
        }
    }

    let Some(eligible) = super::combat::condition(world, context, rule, 0) else {
        return;
    };
    let (seed, branch) = state.filter(|state| state.invocation_started).map_or_else(
        || fresh_invocation(world, context, rule),
        |state| (state.invocation_seed, state.invocation_branch),
    );
    let linked_choice = invocation_choice(seed, branch, 1);
    let context = if matches!(
        context.kind,
        super::EventKind::OutOfCombatSight | super::EventKind::FriendlyHpDeficit
    ) {
        eligible
    } else {
        super::combat::condition(world, context, rule, linked_choice)
            .expect("a linked choice cannot remove the last eligible condition candidate")
    };

    let open_state = RuleState {
        next_eligible_ms: state.map_or(0, |state| state.next_eligible_ms),
        consumed: false,
        lifecycle_id: creature_state.lifecycle_id,
        engagement_id: creature_state.engagement_id,
        invocation_seed: seed,
        invocation_started: true,
        executing: true,
        invocation_branch: branch,
        paused_at_ms: 0,
    };
    world.put_eventai_rule_state(context.creature_guid, rule.source_rule_id, open_state);

    // A chance miss spends the saved opportunity and starts the next repeat window.
    if rule.chance_pct < 100
        && invocation_choice(seed, branch, 0) % 100 >= u64::from(rule.chance_pct)
    {
        finish_opportunity(world, &context, rule, creature_state);
        return;
    }

    if let Some((lists, guards)) = rule.selection.lists() {
        let selected = lists.random.then(|| branch as usize % lists.ends.len());
        let mut start = 0;
        let mut aborted = false;
        for (group, &end) in lists.ends.iter().enumerate() {
            if selected.is_none_or(|selected| selected == group) {
                for index in start..end as usize {
                    let condition = guards.get(index).copied().unwrap_or(0);
                    let instruction = &rule.instructions[index];
                    let selector = rule
                        .selection
                        .selectors()
                        .and_then(|selectors| selectors[index]);
                    if selector.is_none()
                        && condition != 0
                        && !matches!(
                            instruction,
                            CreatureInstruction::Cast(_)
                                | CreatureInstruction::ForcedCast(_)
                                | CreatureInstruction::AddAura(_)
                                | CreatureInstruction::SendScriptEvent(_)
                                | CreatureInstruction::MapEvent(_)
                                | CreatureInstruction::CreatureGroup(_)
                                | CreatureInstruction::Presentation(
                                    super::CreaturePresentationInstruction::Appearance(_)
                                )
                                | CreatureInstruction::Object(_)
                                | CreatureInstruction::AsExtraCreature(_)
                                | CreatureInstruction::AsSelectedCreature(_)
                                | CreatureInstruction::Speak(_)
                                | CreatureInstruction::InstanceWrite(_)
                                | CreatureInstruction::StartRelay(_)
                                | CreatureInstruction::StartForAll(_)
                        )
                        && !world.eventai_condition_holds(
                            context.creature_guid,
                            context
                                .event_target_guid
                                .or(context.invoker_guid)
                                .or(context.current_target_guid),
                            condition,
                        )
                    {
                        if lists.abort_on_failure.contains(&(index as u32)) {
                            aborted = true;
                            break;
                        }
                        continue;
                    }
                    let choice = if instruction_uses_linked_choice(instruction) {
                        u64::from(world.eventai_roll())
                    } else {
                        linked_choice
                    };
                    let result = if let Some(selector) = selector {
                        execute_resolved(world, &context, instruction, selector, choice, condition)
                    } else {
                        execute_guarded_instruction(world, &context, instruction, choice, condition)
                    };
                    if result == ActionResult::Terminate
                        || (result != ActionResult::Applied
                            && lists.abort_on_failure.contains(&(index as u32)))
                    {
                        aborted = true;
                        break;
                    }
                }
            }
            start = end as usize;
        }
        // A command can stop combat or remove this creature during the callback.
        let Some(active) = world
            .eventai_rule_state(context.creature_guid, rule.source_rule_id)
            .filter(|state| state.executing && state.invocation_seed == open_state.invocation_seed)
        else {
            return;
        };
        creature_state.engagement_id = active.engagement_id;
        if aborted
            && matches!(
                rule.execution,
                ExecutionPolicy::ScriptEvent(super::ScriptEventPolicy {
                    check_result: true,
                    ..
                })
            )
        {
            world.put_eventai_rule_state(
                context.creature_guid,
                rule.source_rule_id,
                RuleState {
                    next_eligible_ms: context.now_ms,
                    invocation_started: false,
                    executing: false,
                    ..active
                },
            );
            return;
        }
    } else {
        let instructions: Vec<&CreatureInstruction> =
            match (&rule.selection, rule.instructions.len()) {
                (InstructionSelection::RandomOne, 0) => Vec::new(),
                (InstructionSelection::RandomOne, len) => rule
                    .instructions
                    .get(invocation_choice(seed, branch, 2) as usize % len)
                    .into_iter()
                    .collect(),
                _ => rule.instructions.iter().collect(),
            };
        for (index, instruction) in instructions.into_iter().enumerate() {
            if context.assisted && matches!(instruction, CreatureInstruction::Speak(_)) {
                continue;
            }
            let result = execute_instruction(world, &context, instruction, linked_choice);
            match result {
                ActionResult::Applied => {}
                // A later action's Refusal keeps earlier effects and spends the opportunity.
                ActionResult::Refused
                    if index == 0 && rule.execution == ExecutionPolicy::CombatAction =>
                {
                    hold_opportunity_open(world, &context, rule, open_state);
                    return;
                }
                ActionResult::Refused => {}
                ActionResult::Terminate | ActionResult::Unsupported => {
                    finish_opportunity(world, &context, rule, creature_state);
                    return;
                }
            }
        }
    }
    finish_opportunity(world, &context, rule, creature_state);
}

fn flee_with_text<W: EventAiWorld>(
    world: &mut W,
    context: &EventContext,
    instruction: &CreatureInstruction,
    text: u32,
    linked_choice: u64,
) -> ActionResult {
    let result = super::combat::execute(world, context, instruction, linked_choice);
    if result == ActionResult::Applied {
        // A delayed script's selected target need not be the creature's victim.
        let victim = world.eventai_victim(context.creature_guid);
        speak(
            world,
            context.creature_guid,
            &SpeakInstruction {
                mode: SpeechMode::Emote,
                broadcast_ids: vec![text],
                legacy_text: String::new(),
                target: super::InstructionTarget::CurrentOpponent,
            },
            victim.unwrap_or(0),
            linked_choice,
        );
    }
    result
}

pub(super) fn execute_instruction<W: EventAiWorld>(
    world: &mut W,
    context: &EventContext,
    instruction: &CreatureInstruction,
    linked_choice: u64,
) -> ActionResult {
    execute_guarded_instruction(world, context, instruction, linked_choice, 0)
}

// Map::FindScriptFinalTargets performs the lookup even when TARGET_SELF will
// hide the result. A missing selection must still trigger abort-on-failure.
fn execute_resolved<W: EventAiWorld>(
    world: &mut W,
    context: &EventContext,
    instruction: &CreatureInstruction,
    selector: super::model::DirectSelector,
    choice: u64,
    condition: u32,
) -> ActionResult {
    use super::model::DirectLookup;
    let actor = context.creature_guid;
    let provided = context
        .event_target_guid
        .or(context.invoker_guid)
        .or(context.current_target_guid)
        .unwrap_or(0);
    let (mut source, initial) = if selector.flags & 1 != 0 {
        (provided, actor)
    } else {
        (actor, provided)
    };
    let lookup = match selector.lookup {
        DirectLookup::Provided => Some(initial),
        DirectLookup::Subject(subject) => {
            let roll = match subject {
                super::relay::RelaySubject::CreatureSearch(search)
                | super::relay::RelaySubject::ObjectSearch(search)
                    if search.random =>
                {
                    u64::from(world.eventai_roll())
                }
                _ => choice,
            };
            world.eventai_subject(actor, provided, subject, roll)
        }
        DirectLookup::Unit(policy) => {
            let origin = EventContext {
                creature_guid: source,
                event_target_guid: (initial != 0).then_some(initial),
                ..*context
            };
            super::combat::unit_target(
                world,
                &origin,
                policy,
                None,
                if random_target(policy) {
                    u64::from(world.eventai_roll())
                } else {
                    choice
                },
            )
        }
    };
    let Some(mut target) = lookup else {
        return ActionResult::Refused;
    };
    if selector.flags & 2 != 0 {
        std::mem::swap(&mut source, &mut target);
    }
    if selector.flags & 4 != 0 {
        target = source;
    }
    let selected = (target != 0).then_some(target);
    if condition != 0 && !world.eventai_condition_holds(source, selected, condition) {
        return ActionResult::Refused;
    }
    if let CreatureInstruction::InstanceWrite(step) = instruction {
        return action_outcome(world.eventai_instance_write(actor, source, step.write));
    }
    let resolved = EventContext {
        creature_guid: source,
        event_target_guid: selected,
        invoker_guid: selected,
        current_target_guid: selected,
        invoker_is_player: selected
            .and_then(|id| world.eventai_unit(id))
            .map(|unit| unit.is_player),
        ..*context
    };
    execute_instruction(world, &resolved, instruction, choice)
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep guarded EventAI instruction dispatch exhaustive in one match"
)]
fn execute_guarded_instruction<W: EventAiWorld>(
    world: &mut W,
    context: &EventContext,
    instruction: &CreatureInstruction,
    linked_choice: u64,
    condition: u32,
) -> ActionResult {
    let script_target = |target| {
        super::combat::unit_target(world, context, target, None, linked_choice)
            .or_else(|| (target == super::InstructionTarget::ProvidedTarget).then_some(0))
    };
    let participant = |target| match target {
        super::InstructionTarget::ProvidedTarget => Some(
            context
                .event_target_guid
                .or(context.invoker_guid)
                .or(context.current_target_guid)
                .unwrap_or(0),
        ),
        super::InstructionTarget::GameObjectTarget(spawn) => {
            world.eventai_object_target(context.creature_guid, spawn)
        }
        _ => script_target(target),
    };
    let script_pair = |target| {
        use super::InstructionTarget::*;
        let selected = match target {
            CreatureSource(super::relay::RelaySubject::Selected)
            | CreatureSelf(super::relay::RelaySubject::Selected) => {
                script_target(ProvidedTarget).filter(|guid| *guid != 0)?
            }
            CreatureSource(subject) | CreatureSelf(subject) | CreatureTarget(subject) => {
                world.eventai_subject(context.creature_guid, 0, subject, linked_choice)?
            }
            _ => participant(target)?,
        };
        let (source, target) = match target {
            NearbyRelaySource(_) | CreatureSource(_) => (selected, context.creature_guid),
            CreatureSelf(_) => (selected, selected),
            _ => (context.creature_guid, selected),
        };
        (condition == 0
            || world.eventai_condition_holds(source, (target != 0).then_some(target), condition))
        .then_some((source, target))
    };
    match instruction {
        CreatureInstruction::LethalSelfDamage => {
            action_outcome(world.eventai_lethal_self_damage(context.creature_guid))
        }
        CreatureInstruction::FollowEscort(enabled) => {
            let leader = if *enabled {
                script_target(super::InstructionTarget::ProvidedTarget)
            } else {
                None
            };
            action_outcome(world.eventai_escort(context.creature_guid, leader))
        }
        CreatureInstruction::Teleport(step) => {
            action_outcome(world.eventai_teleport(context.creature_guid, *step))
        }
        CreatureInstruction::MoveTo(step) => {
            let selected = context
                .event_target_guid
                .or(context.invoker_guid)
                .or(context.current_target_guid)
                .unwrap_or(0);
            action_outcome(world.eventai_move_to(context.creature_guid, selected, *step))
        }
        CreatureInstruction::FleeForAssist => {
            flee_with_text(world, context, instruction, 1150, linked_choice)
        }
        CreatureInstruction::FleeWithText(text) => {
            flee_with_text(world, context, instruction, *text, linked_choice)
        }
        CreatureInstruction::Speak(speech) => {
            let Some((speaker, target)) = script_pair(speech.target) else {
                return ActionResult::Refused;
            };
            if speak(world, speaker, speech, target, linked_choice) {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        CreatureInstruction::Cast(cast) | CreatureInstruction::ForcedCast(cast) => {
            let Some(context) = super::friendly::cast_context(context, cast.target) else {
                return ActionResult::Refused;
            };
            let context = &context;
            let Some(target) =
                super::combat::target(world, context, cast.target, Some(cast), linked_choice)
            else {
                return ActionResult::Refused;
            };
            // Resolve once so a random selector cannot reroll between the check and cast.
            if condition != 0 {
                let super::SpellCastTarget::Unit(guid) = target else {
                    return ActionResult::Refused;
                };
                let (source, subject) =
                    super::friendly::guard_pair(cast, context.creature_guid, guid);
                if !world.eventai_condition_holds(source, Some(subject), condition) {
                    return ActionResult::Refused;
                }
            }
            if cast.spell_id == 0 {
                ActionResult::Refused
            } else {
                let forced = matches!(instruction, CreatureInstruction::ForcedCast(_));
                super::combat::cast(world, context, cast, target, forced)
            }
        }
        CreatureInstruction::SetPhase(_)
        | CreatureInstruction::IncrementPhase(_)
        | CreatureInstruction::CheckedIncrementPhase(_)
        | CreatureInstruction::RandomPhase(_)
        | CreatureInstruction::RandomPhaseRange(_) => {
            execute_phase(world, context, instruction, linked_choice)
        }
        CreatureInstruction::SetPvp(flag) => {
            let player =
                super::combat::unit_target(world, context, flag.target, None, linked_choice);
            action_outcome(player.is_some_and(|guid| world.eventai_set_pvp(guid, flag.enabled)))
        }
        CreatureInstruction::TaxiPath(taxi) => {
            let player =
                super::combat::unit_target(world, context, taxi.target, None, linked_choice)
                    .filter(|&guid| world.eventai_unit(guid).is_some_and(|unit| unit.is_player));
            action_outcome(player.is_some_and(|guid| world.eventai_script_taxi(guid, taxi.path)))
        }
        CreatureInstruction::MeetingStone(stone) => {
            let joined =
                super::combat::unit_target(world, context, stone.target, None, linked_choice)
                    .filter(|&guid| world.eventai_unit(guid).is_some_and(|unit| unit.is_player))
                    .is_some_and(|player| world.eventai_meeting_stone(player, stone.area));
            if joined {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        CreatureInstruction::Change(step) => {
            let guid = match step.target {
                super::InstructionTarget::SelfActor => context.creature_guid,
                target => {
                    let Some(guid) = script_target(target) else {
                        return ActionResult::Refused;
                    };
                    guid
                }
            };
            let recipient = if matches!(step.change, super::relay::ScriptChange::RemoveItem(_)) {
                let Some(player) = [guid, context.creature_guid]
                    .into_iter()
                    .find(|&id| world.eventai_unit(id).is_some_and(|unit| unit.is_player))
                else {
                    return ActionResult::Refused;
                };
                player
            } else {
                guid
            };
            action_outcome(world.eventai_change(recipient, step.change))
        }
        CreatureInstruction::CreateItem(create) => {
            let Some(player) =
                super::combat::unit_target(world, context, create.target, None, linked_choice)
                    .into_iter()
                    .chain([context.creature_guid])
                    .find(|&guid| world.eventai_unit(guid).is_some_and(|unit| unit.is_player))
            else {
                return ActionResult::Refused;
            };
            world.eventai_create_item(player, create.item);
            ActionResult::Applied
        }
        CreatureInstruction::AssistUnit(_)
        | CreatureInstruction::AddThreat(_)
        | CreatureInstruction::AttackStart(_)
        | CreatureInstruction::PlaySound(_)
        | CreatureInstruction::Emote(_)
        | CreatureInstruction::TargetedEmote(_)
        | CreatureInstruction::RandomEmote(_)
        | CreatureInstruction::CallForHelp(_) => {
            super::combat::execute(world, context, instruction, linked_choice)
        }
        CreatureInstruction::RandomObjectSummon(rule) => action_outcome(
            world.eventai_summon_at_random_object(context.creature_guid, *rule, linked_choice),
        ),
        CreatureInstruction::Summon(_)
        | CreatureInstruction::SpawnAtActor(_)
        | CreatureInstruction::LimitedSummon(_)
        | CreatureInstruction::ScriptedSummon(_)
        | CreatureInstruction::RunningSummon(_)
        | CreatureInstruction::RuledSummon(_)
        | CreatureInstruction::RuledSpawnAtActor(_)
        | CreatureInstruction::SetRangedPosture(_)
        | CreatureInstruction::Movement(_)
        | CreatureInstruction::TurnTo(_)
        | CreatureInstruction::DistanceFromTarget(_)
        | CreatureInstruction::MoveHome
        | CreatureInstruction::Chase(_)
        | CreatureInstruction::Follow(_)
        | CreatureInstruction::SetFacing(_) => {
            super::mobility::execute(world, context, instruction, linked_choice)
        }
        CreatureInstruction::SetLethalDamageFloor(_)
        | CreatureInstruction::SetLethalFloorPercent(_)
        | CreatureInstruction::ForceDeath => super::death::execute(world, context, instruction),
        CreatureInstruction::InterruptCasts(spell_id) => {
            world.eventai_interrupt_casts(context.creature_guid, *spell_id, false);
            ActionResult::Applied
        }
        CreatureInstruction::InterruptDelayedCasts(spell_id) => {
            world.eventai_interrupt_casts(context.creature_guid, *spell_id, true);
            ActionResult::Applied
        }
        CreatureInstruction::AddAura(aura) => {
            let Some((recipient, caster)) = script_pair(aura.target) else {
                return ActionResult::Refused;
            };
            action_outcome(world.eventai_add_aura(
                recipient,
                if caster == 0 { recipient } else { caster },
                *aura,
            ))
        }
        CreatureInstruction::SendScriptEvent(send) => {
            let Some((receiver, invoker)) = script_pair(send.target) else {
                return ActionResult::Refused;
            };
            if world
                .eventai_unit(receiver)
                .is_none_or(|unit| unit.is_player)
            {
                return ActionResult::Refused;
            }
            action_outcome(world.eventai_send_script_event(
                receiver,
                (invoker != 0).then_some(invoker),
                send.event,
            ))
        }
        CreatureInstruction::RemoveAura(remove) => {
            let Some(target_guid) =
                super::combat::unit_target(world, context, remove.target, None, linked_choice)
            else {
                return ActionResult::Refused;
            };
            if world.eventai_remove_aura(target_guid, remove.spell_id) {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        CreatureInstruction::SendNearbyEvent(send) => {
            action_outcome(world.eventai_send_nearby(context.creature_guid, *send))
        }
        CreatureInstruction::RespawnCreature(respawn) => {
            if world.eventai_respawn(
                context.creature_guid,
                respawn.spawn_guid,
                respawn.even_alive,
            ) {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        CreatureInstruction::ForceDespawn(despawn) => {
            if world.eventai_force_despawn(context.creature_guid, despawn.delay_ms, 0) {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        CreatureInstruction::DespawnAndReturn(plan) => {
            if world.eventai_force_despawn(context.creature_guid, plan.delay_ms, plan.respawn_secs)
            {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        CreatureInstruction::ThrowAiEvent(event) => {
            let Some(invoker_guid) =
                super::combat::unit_target(world, context, event.target, None, linked_choice)
            else {
                return ActionResult::Refused;
            };
            if world.eventai_throw_ai_event(
                context.creature_guid,
                invoker_guid,
                event.kind,
                event.radius_yd,
            ) {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        CreatureInstruction::SetStandState(stand) => {
            if world.eventai_set_stand_state(context.creature_guid, stand.stand_state) {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        CreatureInstruction::SetCommandState(state) => {
            let target = context
                .event_target_guid
                .or(context.invoker_guid)
                .or(context.current_target_guid)
                .unwrap_or(0);
            action_outcome(world.eventai_set_command_state(context.creature_guid, *state, target))
        }
        CreatureInstruction::SetReactState(react) => {
            if world.eventai_set_react_state(context.creature_guid, react.state) {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        CreatureInstruction::RemoveGuardians(remove) => {
            if world.eventai_remove_guardians(context.creature_guid, remove.creature_entry) {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        CreatureInstruction::UpdateCreatureTemplate(entry) => {
            action_outcome(world.eventai_update_entry(context.creature_guid, *entry))
        }
        CreatureInstruction::SetSpellList(choices) => {
            set_spell_list(world, context.creature_guid, choices)
        }
        CreatureInstruction::SetAutoAttack(enabled) => {
            action_outcome(world.eventai_set_auto_attack(context.creature_guid, *enabled))
        }
        CreatureInstruction::CombatStop(source) => {
            let Some(guid) =
                super::combat::unit_target(world, context, *source, None, linked_choice)
            else {
                return ActionResult::Refused;
            };
            world.eventai_combat_stop(guid);
            ActionResult::Applied
        }
        CreatureInstruction::ZoneCombat => {
            super::combat::zone_combat(world, context.creature_guid, true)
        }
        CreatureInstruction::ZoneCombatRefresh => {
            super::combat::zone_combat(world, context.creature_guid, false)
        }
        CreatureInstruction::SetSheath(state) => {
            action_outcome(world.eventai_set_sheath(context.creature_guid, *state))
        }
        CreatureInstruction::EmptyTextNoEffect => ActionResult::Refused,
        CreatureInstruction::MissingTextTemplateNoEffect(_) => ActionResult::Applied,
        CreatureInstruction::ScaleSelectedThreat(_) | CreatureInstruction::ScaleAllThreat(_) => {
            super::threat::execute(world, context, instruction, linked_choice)
        }
        CreatureInstruction::Presentation(super::CreaturePresentationInstruction::Appearance(
            step,
        )) => {
            let selected = context
                .event_target_guid
                .or(context.invoker_guid)
                .or(context.current_target_guid)
                .unwrap_or(0);
            action_outcome(world.eventai_appearance(
                context.creature_guid,
                selected,
                condition,
                *step,
            ))
        }
        CreatureInstruction::Presentation(instruction) => {
            let state = world.eventai_creature_state(context.creature_guid);
            if world.apply_eventai_presentation(
                context.creature_guid,
                state.lifecycle_id,
                state.definition_revision,
                *instruction,
            ) {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        CreatureInstruction::InstanceWrite(step) => {
            let mut source = context.creature_guid;
            let mut target = if step.target == super::InstructionTarget::ProvidedTarget {
                context
                    .event_target_guid
                    .or(context.invoker_guid)
                    .or(context.current_target_guid)
                    .unwrap_or(0)
            } else if let Some(guid) = participant(step.target) {
                guid
            } else {
                return ActionResult::Refused;
            };
            if matches!(step.flags & 3, 1 | 2) {
                std::mem::swap(&mut source, &mut target);
            }
            if step.flags & 4 != 0 {
                target = source;
            }
            if condition != 0
                && !world.eventai_condition_holds(
                    source,
                    (target != 0).then_some(target),
                    condition,
                )
            {
                return ActionResult::Refused;
            }
            action_outcome(world.eventai_instance_write(context.creature_guid, source, step.write))
        }
        CreatureInstruction::NotifyEncounter(notification) => {
            if world.eventai_notify_encounter(context.creature_guid, *notification) {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        CreatureInstruction::TerminateCondition(stop) => {
            let target = context.invoker_guid.or(context.current_target_guid);
            if !stop.matches(world.eventai_condition_holds(
                context.creature_guid,
                target,
                stop.condition_id,
            )) {
                return ActionResult::Applied;
            }
            if stop.fail_quest != 0 {
                let request = CreatureInstruction::QuestCredit(
                    crate::quest::EventAiQuestCredit::FailQuest(stop.fail_quest),
                );
                let credit = EventContext {
                    invoker_guid: target,
                    ..*context
                };
                super::quest_credit::execute(world, &credit, &request);
            }
            ActionResult::Terminate
        }
        CreatureInstruction::SelectedQuestCredit(credit) => {
            let Some(player) =
                super::combat::unit_target(world, context, credit.target, None, linked_choice)
            else {
                return ActionResult::Refused;
            };
            let selected = EventContext {
                invoker_guid: Some(player),
                ..*context
            };
            super::quest_credit::execute(
                world,
                &selected,
                &CreatureInstruction::QuestCredit(credit.request),
            )
        }
        CreatureInstruction::QuestCredit(_) => {
            super::quest_credit::execute(world, context, instruction)
        }
        CreatureInstruction::SetVariable(variable) => {
            world.eventai_set_variable(*variable);
            ActionResult::Applied
        }
        CreatureInstruction::SummonObject(summon) => {
            action_outcome(world.eventai_summon_object(context.creature_guid, *summon))
        }
        CreatureInstruction::CustomAnimation(anim) => {
            action_outcome(world.eventai_custom_animation(context.creature_guid, *anim))
        }
        CreatureInstruction::CreatureGroup(action) => {
            let selected = context
                .event_target_guid
                .or(context.invoker_guid)
                .or(context.current_target_guid)
                .unwrap_or_default();
            action_outcome(world.eventai_group(context.creature_guid, selected, *action, condition))
        }
        CreatureInstruction::Object(command) => {
            let selected = context
                .event_target_guid
                .or(context.invoker_guid)
                .or(context.current_target_guid);
            if condition != 0
                && !world.eventai_condition_holds(context.creature_guid, selected, condition)
            {
                return ActionResult::Refused;
            }
            action_outcome(world.eventai_object(
                context.creature_guid,
                selected.unwrap_or(0),
                *command,
            ))
        }
        CreatureInstruction::MapEvent(event) => {
            let Some((source, target)) = script_pair(event.target) else {
                return ActionResult::Refused;
            };
            action_outcome(world.eventai_map_event(source, target, event.command))
        }
        CreatureInstruction::AsExtraCreature(_) | CreatureInstruction::AsSelectedCreature(_) => {
            use super::model::ExtraCreatureAction;
            let (selector, action) = match instruction {
                CreatureInstruction::AsExtraCreature(step) => (
                    super::InstructionTarget::CreatureSource(
                        super::relay::RelaySubject::MapEventExtraCreature(step.source),
                    ),
                    &step.action,
                ),
                CreatureInstruction::AsSelectedCreature(step) => (step.source, &step.action),
                _ => unreachable!(),
            };
            let pair = if selector == super::InstructionTarget::ProvidedTarget {
                script_target(selector)
                    .filter(|&guid| {
                        world
                            .eventai_unit(guid)
                            .is_some_and(|unit| !unit.is_player && !unit.dead)
                    })
                    .filter(|&guid| {
                        condition == 0
                            || world.eventai_condition_holds(
                                guid,
                                Some(context.creature_guid),
                                condition,
                            )
                    })
                    .map(|guid| (guid, context.creature_guid))
            } else {
                script_pair(selector)
            };
            let Some((source, target)) = pair else {
                return ActionResult::Refused;
            };
            let action = match action {
                ExtraCreatureAction::UnitFlags(change) => CreatureInstruction::Presentation(
                    super::CreaturePresentationInstruction::ModifyUnitFlags(*change),
                ),
                ExtraCreatureAction::NpcFlags(change) => {
                    return action_outcome(world.eventai_change_npc_flags(source, *change));
                }
                ExtraCreatureAction::Speak(speech) => {
                    return action_outcome(speak(world, source, speech, target, linked_choice));
                }
                ExtraCreatureAction::Emote(id) => {
                    return action_outcome(world.eventai_deliver_emote(source, *id, target));
                }
                ExtraCreatureAction::Movement(op) => CreatureInstruction::Movement(*op),
                ExtraCreatureAction::LethalFloor(floor) => {
                    CreatureInstruction::SetLethalDamageFloor(*floor)
                }
                ExtraCreatureAction::Phase(phase) => CreatureInstruction::SetPhase(*phase),
                ExtraCreatureAction::Idle => CreatureInstruction::Movement(
                    super::MovementOperation::ReplaceIdle(super::IdleMovementIntent::Stationary),
                ),
                ExtraCreatureAction::AutoAttack(enabled) => {
                    CreatureInstruction::SetAutoAttack(*enabled)
                }
                ExtraCreatureAction::SpellList(choices) => {
                    return set_spell_list(world, source, choices);
                }
                ExtraCreatureAction::Interrupt(spell) => {
                    CreatureInstruction::InterruptCasts(*spell)
                }
                ExtraCreatureAction::CombatStop => {
                    CreatureInstruction::CombatStop(super::InstructionTarget::SelfActor)
                }
            };
            let swapped = EventContext {
                creature_guid: source,
                event_target_guid: Some(target),
                ..*context
            };
            execute_instruction(world, &swapped, &action, linked_choice)
        }
        CreatureInstruction::StartForAll(start) => {
            let Some((source, target)) = script_pair(start.target) else {
                return ActionResult::Refused;
            };
            action_outcome(world.eventai_start_for_all(
                source,
                target,
                start.command,
                start.catalogue_version,
            ))
        }
        CreatureInstruction::StartRelay(start) => {
            let Some((source, target)) = script_pair(start.target) else {
                return ActionResult::Refused;
            };
            let Some(relay_id) = start
                .relay_ids
                .get(linked_choice as usize % start.relay_ids.len())
                .copied()
            else {
                return ActionResult::Refused;
            };
            if relay_id != 0
                && world.eventai_start_relay(
                    relay_id,
                    source,
                    target,
                    linked_choice,
                    start.catalogue_version,
                )
            {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
    }
}

fn set_spell_list<W: EventAiWorld>(world: &mut W, source: u64, choices: &[u32]) -> ActionResult {
    // Each command rolls independently, including two in the same action list.
    let list = choices[(world.eventai_roll() % 100) as usize];
    action_outcome(world.eventai_set_spell_list(source, list))
}

fn execute_phase<W: EventAiWorld>(
    world: &mut W,
    context: &EventContext,
    instruction: &CreatureInstruction,
    linked_choice: u64,
) -> ActionResult {
    match instruction {
        CreatureInstruction::SetPhase(set_phase) => {
            if set_phase.phase >= 32 {
                return ActionResult::Refused;
            }
            world.set_eventai_phase(context.creature_guid, set_phase.phase);
            ActionResult::Applied
        }
        CreatureInstruction::IncrementPhase(increment) => {
            let phase = i32::from(world.eventai_creature_state(context.creature_guid).phase)
                .saturating_add(increment.amount)
                .clamp(0, 31) as u8;
            world.set_eventai_phase(context.creature_guid, phase);
            ActionResult::Applied
        }
        CreatureInstruction::CheckedIncrementPhase(increment) => {
            let phase = i32::from(world.eventai_creature_state(context.creature_guid).phase)
                .saturating_add(increment.amount)
                .max(0);
            if phase >= 32 {
                return ActionResult::Refused;
            }
            world.set_eventai_phase(context.creature_guid, phase as u8);
            ActionResult::Applied
        }
        CreatureInstruction::RandomPhase(random) => {
            if random.phases.is_empty() {
                return ActionResult::Refused;
            }
            let phase = random.phases[linked_choice as usize % random.phases.len()];
            world.set_eventai_phase(context.creature_guid, phase);
            ActionResult::Applied
        }
        CreatureInstruction::RandomPhaseRange(range) => {
            if range.min_phase >= range.max_phase || range.max_phase >= 32 {
                return ActionResult::Refused;
            }
            let span = u32::from(range.max_phase - range.min_phase) + 1;
            let phase = range.min_phase + (linked_choice % u64::from(span)) as u8;
            world.set_eventai_phase(context.creature_guid, phase);
            ActionResult::Applied
        }
        _ => ActionResult::Unsupported,
    }
}

fn speak<W: EventAiWorld>(
    world: &mut W,
    speaker: u64,
    speech: &SpeakInstruction,
    target_guid: u64,
    linked_choice: u64,
) -> bool {
    let chat_type = match speech.mode {
        SpeechMode::Say => CHAT_SAY,
        SpeechMode::Yell => CHAT_YELL,
        SpeechMode::Emote => CHAT_TEXT_EMOTE,
        SpeechMode::BossEmote => lyracore_shared::chat::broadcast_chat::CREATURE_BOSS_EMOTE,
        SpeechMode::ZoneYell => lyracore_shared::chat::broadcast_chat::CREATURE_ZONE_YELL,
        SpeechMode::ZoneEmote => lyracore_shared::chat::broadcast_chat::CREATURE_ZONE_EMOTE,
        SpeechMode::Whisper => lyracore_shared::chat::broadcast_chat::CREATURE_WHISPER,
    };
    let ids = &speech.broadcast_ids;
    let picked = match ids.len() {
        0 => None,
        1 => Some(ids[0]),
        len => Some(ids[linked_choice as usize % len]),
    };
    let (message, chat_type, language, emote, sound) = match picked {
        None => (speech.legacy_text.clone(), chat_type, 0, 0, 0),
        Some(id) => {
            let Some(line) = world.eventai_broadcast(id, speaker) else {
                return false;
            };
            (
                line.text,
                // ScriptCommand_Talk passes zero (say) to inherit the chosen line's
                // chat type. Any other command mode overrides the broadcast.
                if speech.mode == SpeechMode::Say && is_supported_chat_type(line.chat_type) {
                    line.chat_type
                } else {
                    chat_type
                },
                line.language,
                line.emote,
                line.sound,
            )
        }
    };
    if sound != 0 {
        world.eventai_deliver_sound(speaker, sound, chat_type);
    }
    if emote != 0 {
        world.eventai_deliver_emote(speaker, emote, 0);
    }
    if lyracore_shared::chat::broadcast_chat::is_whisper(chat_type)
        && !world
            .eventai_unit(target_guid)
            .is_some_and(|unit| unit.is_player)
    {
        return false;
    }
    world.eventai_deliver_line(speaker, target_guid, chat_type, language, message, picked)
}

fn finish_opportunity<W: EventAiWorld>(
    world: &mut W,
    context: &EventContext,
    rule: &EventAiRule,
    creature_state: CreatureState,
) {
    let state = repeat_state(world, context, rule, creature_state).unwrap_or(RuleState {
        next_eligible_ms: 0,
        consumed: true,
        lifecycle_id: creature_state.lifecycle_id,
        engagement_id: creature_state.engagement_id,
        invocation_seed: 0,
        invocation_started: false,
        executing: false,
        invocation_branch: 0,
        paused_at_ms: 0,
    });
    world.put_eventai_rule_state(context.creature_guid, rule.source_rule_id, state);
}

// A primary combat Refusal retains the saved chance and linked choices for the next firing.
fn hold_opportunity_open<W: EventAiWorld>(
    world: &mut W,
    context: &EventContext,
    rule: &EventAiRule,
    open_state: RuleState,
) {
    if rule.execution != ExecutionPolicy::CombatAction {
        return;
    }
    let mut state = open_state;
    state.next_eligible_ms = context.now_ms;
    state.executing = false;
    world.put_eventai_rule_state(context.creature_guid, rule.source_rule_id, state);
}

fn repeat_state<W: EventAiWorld>(
    world: &W,
    context: &EventContext,
    rule: &EventAiRule,
    creature_state: CreatureState,
) -> Option<RuleState> {
    match rule.recurrence {
        RecurrencePolicy::Repeat(window) if rule.event.kind().supports_repeat_cooldown() => {
            Some(RuleState {
                next_eligible_ms: context.now_ms.saturating_add(roll_window(
                    world,
                    window.min_ms,
                    window.max_ms,
                )),
                consumed: false,
                lifecycle_id: creature_state.lifecycle_id,
                engagement_id: creature_state.engagement_id,
                invocation_seed: 0,
                invocation_started: false,
                executing: false,
                invocation_branch: 0,
                paused_at_ms: timer_checkpoint(rule, context.now_ms),
            })
        }
        RecurrencePolicy::RepeatOnEvent => Some(RuleState {
            next_eligible_ms: context.now_ms,
            consumed: false,
            lifecycle_id: creature_state.lifecycle_id,
            engagement_id: creature_state.engagement_id,
            invocation_seed: 0,
            invocation_started: false,
            executing: false,
            invocation_branch: 0,
            paused_at_ms: 0,
        }),
        RecurrencePolicy::Once | RecurrencePolicy::Repeat(_) => None,
    }
}

fn roll_window<W: EventAiWorld>(world: &W, min: u32, max: u32) -> u64 {
    if max <= min {
        return min as u64;
    }
    min as u64 + (world.eventai_roll() as u64 % (u64::from(max) - u64::from(min) + 1))
}

fn initial_window(rule: &EventAiRule, engaged: bool) -> Option<super::TimeWindow> {
    match rule.event {
        EventCondition::TimedInCombat(window) if engaged => Some(window),
        EventCondition::TimedOutOfCombat(window) if !engaged => Some(window),
        EventCondition::TimedGeneric(window) => Some(window),
        EventCondition::FriendlyHealthDeficit(_)
        | EventCondition::FriendlyCrowdControlled(_)
        | EventCondition::FriendlyMissingAura(_)
        | EventCondition::SelectAttackingTarget(_)
            // EnterCombat clears script conditions. Their window is a repeat delay only.
            if engaged && !matches!(rule.execution, ExecutionPolicy::ScriptEvent(_)) =>
        {
            match rule.recurrence {
                RecurrencePolicy::Repeat(window) => Some(window),
                RecurrencePolicy::Once | RecurrencePolicy::RepeatOnEvent => None,
            }
        }
        _ => None,
    }
}

fn fresh_invocation<W: EventAiWorld>(
    world: &W,
    context: &EventContext,
    rule: &EventAiRule,
) -> (u64, u32) {
    let deterministic = (context.creature_guid
        ^ rule.source_rule_id.rotate_left(23)
        ^ context.now_ms.rotate_left(41)) as u32;
    let chance = if rule.chance_pct < 100 {
        world.eventai_roll()
    } else {
        deterministic
    };
    let linked = if rule_uses_linked_random(rule) {
        world.eventai_roll()
    } else {
        deterministic.rotate_left(11)
    };
    let branch = if matches!(&rule.selection, InstructionSelection::RandomOne)
        || rule
            .selection
            .lists()
            .is_some_and(|(lists, _)| lists.random)
    {
        world.eventai_roll()
    } else {
        linked
    };
    (u64::from(chance) | (u64::from(linked) << 32), branch)
}

fn invocation_choice(seed: u64, branch: u32, lane: u64) -> u64 {
    match lane {
        0 => seed & u64::from(u32::MAX),
        1 => seed >> 32,
        2 => u64::from(branch),
        _ => unreachable!("invocation random has three lanes"),
    }
}

fn rule_uses_linked_random(rule: &EventAiRule) -> bool {
    matches!(rule.event, EventCondition::SelectAttackingTarget(_))
        || rule.instructions.iter().any(instruction_uses_linked_choice)
}

pub(super) fn instruction_uses_linked_choice(instruction: &CreatureInstruction) -> bool {
    match instruction {
        CreatureInstruction::Speak(speech) => {
            speech.broadcast_ids.len() > 1 || random_target(speech.target)
        }
        CreatureInstruction::AsSelectedCreature(super::model::SelectedCreatureInstruction {
            action: super::model::ExtraCreatureAction::Speak(speech),
            ..
        })
        | CreatureInstruction::AsExtraCreature(super::model::ExtraCreatureInstruction {
            action: super::model::ExtraCreatureAction::Speak(speech),
            ..
        }) => speech.broadcast_ids.len() > 1,
        CreatureInstruction::Cast(cast) | CreatureInstruction::ForcedCast(cast) => {
            random_target(cast.target)
        }
        CreatureInstruction::AssistUnit(target)
        | CreatureInstruction::AddThreat(target)
        | CreatureInstruction::AttackStart(target) => random_target(*target),
        CreatureInstruction::Emote(emote) | CreatureInstruction::TargetedEmote(emote) => {
            random_target(emote.target)
        }
        CreatureInstruction::SelectedQuestCredit(credit) => random_target(credit.target),
        CreatureInstruction::SetPvp(flag) => random_target(flag.target),
        CreatureInstruction::TaxiPath(taxi) => random_target(taxi.target),
        CreatureInstruction::MeetingStone(stone) => random_target(stone.target),
        CreatureInstruction::Change(step) => random_target(step.target),
        CreatureInstruction::CreateItem(create) => random_target(create.target),
        CreatureInstruction::PlaySound(play) => random_target(play.target),
        CreatureInstruction::MapEvent(event) => random_target(event.target),
        CreatureInstruction::RandomEmote(_) => true,
        CreatureInstruction::Summon(summon) => random_target(summon.target),
        CreatureInstruction::SpawnAtActor(spawn) => random_target(spawn.target),
        CreatureInstruction::RuledSummon(summon) => random_target(summon.target),
        CreatureInstruction::RuledSpawnAtActor(spawn) => random_target(spawn.target),
        CreatureInstruction::SendScriptEvent(send) => random_target(send.target),
        CreatureInstruction::AddAura(aura) => random_target(aura.target),
        CreatureInstruction::RemoveAura(remove) => random_target(remove.target),
        CreatureInstruction::ThrowAiEvent(event) => random_target(event.target),
        CreatureInstruction::ScaleSelectedThreat(scale) => random_target(scale.target),
        CreatureInstruction::SetFacing(facing) => random_target(facing.target),
        CreatureInstruction::RandomPhase(_) | CreatureInstruction::RandomPhaseRange(_) => true,
        CreatureInstruction::StartForAll(start) => {
            random_target(start.target)
                || matches!(start.target, super::InstructionTarget::NearbyRelaySource(_))
        }
        CreatureInstruction::RandomObjectSummon(_)
        | CreatureInstruction::StartRelay(_)
        | CreatureInstruction::ScriptedSummon(_)
        | CreatureInstruction::RunningSummon(_) => true,
        CreatureInstruction::LimitedSummon(_) => false,
        CreatureInstruction::FleeForAssist
        | CreatureInstruction::FleeWithText(_)
        | CreatureInstruction::CallForHelp(_)
        | CreatureInstruction::SetPhase(_)
        | CreatureInstruction::IncrementPhase(_)
        | CreatureInstruction::CheckedIncrementPhase(_)
        | CreatureInstruction::SetRangedPosture(_)
        | CreatureInstruction::SetLethalDamageFloor(_)
        | CreatureInstruction::SetLethalFloorPercent(_)
        | CreatureInstruction::ForceDeath
        | CreatureInstruction::LethalSelfDamage
        | CreatureInstruction::SendNearbyEvent(_)
        | CreatureInstruction::RespawnCreature(_)
        | CreatureInstruction::ForceDespawn(_)
        | CreatureInstruction::DespawnAndReturn(_)
        | CreatureInstruction::SetStandState(_)
        | CreatureInstruction::SetCommandState(_)
        | CreatureInstruction::SetReactState(_)
        | CreatureInstruction::InterruptCasts(_)
        | CreatureInstruction::InterruptDelayedCasts(_)
        | CreatureInstruction::RemoveGuardians(_)
        | CreatureInstruction::UpdateCreatureTemplate(_)
        | CreatureInstruction::SetVariable(_)
        | CreatureInstruction::AsExtraCreature(_)
        | CreatureInstruction::AsSelectedCreature(_)
        | CreatureInstruction::SetSpellList(_)
        | CreatureInstruction::SetAutoAttack(_)
        | CreatureInstruction::SummonObject(_)
        | CreatureInstruction::CustomAnimation(_)
        | CreatureInstruction::CombatStop(_)
        | CreatureInstruction::ZoneCombat
        | CreatureInstruction::ZoneCombatRefresh
        | CreatureInstruction::SetSheath(_)
        | CreatureInstruction::EmptyTextNoEffect
        | CreatureInstruction::MissingTextTemplateNoEffect(_)
        | CreatureInstruction::ScaleAllThreat(_)
        | CreatureInstruction::Presentation(_)
        | CreatureInstruction::TerminateCondition(_)
        | CreatureInstruction::QuestCredit(_)
        | CreatureInstruction::Movement(_)
        | CreatureInstruction::FollowEscort(_)
        | CreatureInstruction::Teleport(_)
        | CreatureInstruction::MoveTo(_)
        | CreatureInstruction::TurnTo(_)
        | CreatureInstruction::DistanceFromTarget(_)
        | CreatureInstruction::MoveHome
        | CreatureInstruction::Chase(_)
        | CreatureInstruction::Follow(_)
        | CreatureInstruction::CreatureGroup(_)
        | CreatureInstruction::Object(_)
        | CreatureInstruction::InstanceWrite(_)
        | CreatureInstruction::NotifyEncounter(_) => false,
    }
}

fn random_target(target: super::InstructionTarget) -> bool {
    use super::model::{ThreatOrder, ThreatSelection};
    matches!(
        target,
        super::InstructionTarget::Threat(ThreatSelection {
            order: ThreatOrder::Random | ThreatOrder::RandomExceptHighest,
            ..
        }) | super::InstructionTarget::RandomThreat
            | super::InstructionTarget::RandomThreatExceptHighest
            | super::InstructionTarget::RandomThreatCharacter
            | super::InstructionTarget::RandomThreatCharacterExceptHighest
            | super::InstructionTarget::RandomHostileManaUser
            | super::InstructionTarget::Friendly(super::friendly::FriendlyTarget {
                search: super::friendly::FriendlySearch::Random,
                ..
            })
    )
}

pub(crate) struct DatabaseWorld<'a> {
    ctx: &'a ReducerContext,
    // The cycle collects its actors and fights before any rule writes.
    melee_rows: std::cell::Cell<Option<std::rc::Rc<[crate::MeleeAttack]>>>,
}

impl<'a> DatabaseWorld<'a> {
    pub(crate) fn new(ctx: &'a ReducerContext) -> Self {
        Self {
            ctx,
            melee_rows: std::cell::Cell::new(None),
        }
    }

    pub(crate) fn with_melee_rows(
        ctx: &'a ReducerContext,
        melee_rows: std::rc::Rc<[crate::MeleeAttack]>,
    ) -> Self {
        Self {
            ctx,
            melee_rows: std::cell::Cell::new(Some(melee_rows)),
        }
    }

    fn rule_rows(&self, guid: u64) -> impl Iterator<Item = CreatureAiRuleState> + '_ {
        self.ctx
            .db
            .game_creature_ai_rule_state()
            .by_creature()
            .filter(guid)
    }

    fn state_row(&self, creature_guid: u64) -> Option<CreatureAiState> {
        self.ctx
            .db
            .game_creature_ai_state()
            .creature_guid()
            .find(creature_guid)
    }
}

pub(super) fn unit_of(ctx: &ReducerContext, entity: &WorldEntity) -> EventAiUnit {
    let at = crate::world::position(ctx, entity);
    EventAiUnit {
        guid: entity.guid,
        entry: entity.entry,
        x: at.x,
        y: at.y,
        z: at.z,
        map_id: entity.map_id,
        instance_id: entity.instance_id,
        zone_id: entity.zone_id,
        health: entity.health,
        max_health: entity.max_health,
        power: entity.power,
        max_power: entity.max_power,
        power_type: (entity.unit_bytes_0 >> 24) as u8,
        level: entity.level,
        faction_template: entity.faction_template,
        dead: entity.dead,
        is_player: entity.is_player(),
        orientation: at.orientation,
        owner_guid: entity.owner_guid,
    }
}

impl EventAiWorld for DatabaseWorld<'_> {
    fn eventai_now_ms(&self) -> u64 {
        crate::time::now_ms(self.ctx)
    }

    fn eventai_quiet(&self, guid: u64) -> bool {
        herd::has_nothing_to_do(guid, herd::Pass::EventAi, self.eventai_now_ms())
    }

    fn eventai_note_quiet(&mut self, guid: u64, until_ms: u64) {
        let now = self.eventai_now_ms();
        // Whether a unit with an owner runs EventAI depends on a row that ends no note.
        let plain = |unit: std::rc::Rc<WorldEntity>| unit.owner_guid == 0 && !unit.dead;
        if now < until_ms && crate::pass::unit(self.ctx, guid).is_some_and(plain) {
            herd::note(guid, herd::Pass::EventAi, now..until_ms);
        }
    }

    fn eventai_fights(&self, scope: &TickScope) -> Vec<EngagedFight> {
        let fights = self
            .melee_rows
            .take()
            .unwrap_or_else(|| self.ctx.db.game_melee_attack().iter().collect());
        let now = crate::time::now_ms(self.ctx);
        fights
            .iter()
            .filter(|fight| !fight.unreachable_evade(now))
            .filter_map(|fight| {
                let creature = crate::pass::unit(self.ctx, fight.attacker_guid)?;
                (super::runs_eventai(self.ctx, &creature)
                    && !creature.dead
                    && scope.owns(creature.guid, creature.instance_id))
                .then_some(EngagedFight {
                    creature_guid: creature.guid,
                    victim_guid: fight.target_guid,
                })
            })
            .collect()
    }

    fn eventai_woken(&self, active: &Awake, visited: u64) -> Vec<CycleActor> {
        (active
            .woken(herd::Pass::EventAi, self.eventai_now_ms(), visited)
            .into_iter())
        .map(CycleActor::idle)
        .collect()
    }

    fn eventai_cycle_actors(&self, scope: &TickScope, active: &Awake) -> Vec<CycleActor> {
        // Snapshot the targets before executing any rules. The same melee
        // rows supply actors outside active cells and unreachable evades.
        let fights = self
            .melee_rows
            .take()
            .unwrap_or_else(|| self.ctx.db.game_melee_attack().iter().collect());
        let now = self.eventai_now_ms();
        let due = active.due(herd::Pass::EventAi, now);
        let by_attacker: std::collections::HashMap<_, _> = if due.is_empty() {
            std::collections::HashMap::new()
        } else {
            fights
                .iter()
                .map(|fight| (fight.attacker_guid, fight))
                .collect()
        };
        let mut actors = BTreeMap::new();
        for guid in due {
            let Some(creature) = crate::pass::unit(self.ctx, guid) else {
                continue;
            };
            if creature.dead {
                herd::note(guid, herd::Pass::EventAi, now..herd::UNTIL_CHANGED);
                continue;
            }
            if self.eventai_quiet(guid) {
                actors.insert(guid, CycleActor::idle(guid));
                continue;
            }
            if !scope.owns(creature.guid, creature.instance_id)
                || !super::runs_eventai(self.ctx, &creature)
            {
                continue;
            }
            let fight = by_attacker.get(&creature.guid);
            if fight.is_some_and(|row| row.unreachable_evade(now)) {
                continue;
            }
            let target = fight.map(|fight| fight.target_guid);
            actors.insert(
                creature.guid,
                CycleActor {
                    creature_guid: creature.guid,
                    current_target_guid: target,
                    engaged: target.is_some(),
                },
            );
        }
        self.melee_rows.set(Some(fights));
        for fight in self.eventai_fights(scope) {
            actors.entry(fight.creature_guid).or_insert(CycleActor {
                creature_guid: fight.creature_guid,
                current_target_guid: Some(fight.victim_guid),
                engaged: true,
            });
        }
        actors.into_values().collect()
    }

    fn eventai_definition(&self, creature_guid: u64) -> std::rc::Rc<EventAiDefinition> {
        super::combat::definition_for(self.ctx, creature_guid)
    }

    fn eventai_definition_and_state(
        &self,
        guid: u64,
    ) -> (std::rc::Rc<EventAiDefinition>, CreatureState) {
        super::combat::definition_with_state(self.ctx, guid, self.state_row(guid))
    }

    fn eventai_creature_state(&self, creature_guid: u64) -> CreatureState {
        self.state_row(creature_guid)
            .map_or_else(CreatureState::default, CreatureState::from)
    }

    fn eventai_rule_state(&self, creature_guid: u64, rule_id: u64) -> Option<RuleState> {
        self.rule_rows(creature_guid)
            .find(|row| row.source_rule_id == rule_id)
            .map(|row| RuleState {
                next_eligible_ms: row.next_eligible_ms,
                consumed: row.consumed,
                lifecycle_id: row.lifecycle_id,
                engagement_id: row.engagement_id,
                invocation_seed: row.invocation_seed,
                invocation_started: row.invocation_started,
                executing: row.executing,
                invocation_branch: row.invocation_branch,
                paused_at_ms: row.paused_at_ms,
            })
    }

    fn credit_source(&self, guid: u64) -> Option<EventAiUnit> {
        super::relay::script_unit(self.ctx, guid).map(|source| unit_of(self.ctx, &source))
    }

    fn eventai_unit(&self, guid: u64) -> Option<EventAiUnit> {
        crate::pass::unit(self.ctx, guid).map(|entity| unit_of(self.ctx, &entity))
    }

    fn eventai_bounding_radius(&self, guid: u64) -> Option<f32> {
        let unit = crate::pass::unit(self.ctx, guid)?;
        Some(crate::combat::reach::bounding_radius(self.ctx, &unit))
    }

    fn eventai_spawner_guid(&self, creature_guid: u64) -> Option<u64> {
        self.ctx
            .db
            .game_creature_ai_summon_origin()
            .creature_guid()
            .find(creature_guid)
            .map(|origin| origin.summoner_guid)
    }

    fn eventai_units_near(&self, center: &EventAiUnit, radius_yd: f32) -> Vec<EventAiUnit> {
        crate::helpers::entities_near(
            self.ctx,
            center.map_id,
            center.instance_id,
            center.x,
            center.y,
            radius_yd,
        )
        .iter()
        .filter(|unit| !unit.dead)
        .map(|unit| unit_of(self.ctx, unit))
        .collect()
    }

    fn eventai_players_near(&self, center: &EventAiUnit, radius_yd: f32) -> Vec<EventAiUnit> {
        crate::helpers::entities_near(
            self.ctx,
            center.map_id,
            center.instance_id,
            center.x,
            center.y,
            radius_yd,
        )
        .iter()
        .filter(|unit| unit.is_player())
        .map(|unit| unit_of(self.ctx, unit))
        .collect()
    }

    fn eventai_hostile_references(&self, victim: u64) -> Vec<u64> {
        use crate::threat::game_threat;
        let mut references: Vec<_> = self
            .ctx
            .db
            .game_threat()
            .by_source()
            .filter(&victim)
            .map(|row| (row.id, row.creature_guid))
            .collect();
        references.sort_unstable_by_key(|&(id, _)| std::cmp::Reverse(id));
        references.into_iter().map(|(_, guid)| guid).collect()
    }

    fn eventai_charmer_and_owner(&self, actor: &EventAiUnit) -> (u64, u64) {
        let Some(unit) = self.ctx.db.game_world_entity().guid().find(actor.guid) else {
            return (0, 0);
        };
        let (_, charmer, owner) = crate::spell::charm::create_fields(self.ctx, &unit);
        (charmer, owner)
    }

    fn eventai_hostile_player(&self, actor: &EventAiUnit, player: &EventAiUnit) -> bool {
        let entities = self.ctx.db.game_world_entity();
        let (Some(source), Some(target)) = (
            entities.guid().find(actor.guid),
            entities.guid().find(player.guid),
        ) else {
            return false;
        };
        crate::combat::is_hostile_target(self.ctx, &source, &target)
            && crate::combat::valid_attack_target(self.ctx, &source, &target)
    }

    fn eventai_attack_distance(
        &self,
        actor: &EventAiUnit,
        target: &EventAiUnit,
        flags: u32,
    ) -> Option<f32> {
        use crate::combat::reach::{in_melee_reach, MeleeBody};
        use crate::creatures::cycle::{selectable_for_attack, spell_list::AttackCandidate};
        use lyracore_shared::creature_spell_list::select_flag;
        let entities = self.ctx.db.game_world_entity();
        let source = entities.guid().find(actor.guid)?;
        let unit = entities.guid().find(target.guid)?;
        if !selectable_for_attack(unit.unit_flags)
            || matches!(
                crate::combat::relation(self.ctx, &source, &unit),
                crate::combat::Relation::Friendly | crate::combat::Relation::SelfUnit
            )
        {
            return None;
        }
        let a = MeleeBody::of(self.ctx, &source);
        let b = MeleeBody::of(self.ctx, &unit);
        let candidate = AttackCandidate {
            is_character: target.is_player,
            is_game_master: unit.godmode,
            is_totem: flags & select_flag::NO_TOTEM != 0
                && !target.is_player
                && crate::combat::is_totem(self.ctx, &unit),
            is_pet: flags & select_flag::PET != 0
                && !target.is_player
                && crate::creatures::pet::is_pet(unit.guid, unit.owner_guid, || {
                    crate::creatures::guardian::is_guardian(self.ctx, unit.guid)
                }),
            power_type: target.power_type,
            in_melee_reach: in_melee_reach(&a, &b),
        };
        candidate.matches(flags).then(|| {
            (super::combat::distance_sq(actor, target).sqrt() - a.combat_reach - b.combat_reach)
                .max(0.0)
        })
    }

    fn eventai_selectable(&self, guid: u64) -> bool {
        self.ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|unit| {
                unit.unit_flags & lyracore_shared::constants::unit_flags::NOT_SELECTABLE == 0
            })
    }

    fn eventai_threat(&self, creature_guid: u64) -> Vec<(u64, i64)> {
        use crate::threat::game_threat;
        crate::threat::rank_entries(
            self.ctx
                .db
                .game_threat()
                .by_creature()
                .filter(&creature_guid)
                .collect(),
        )
    }

    fn eventai_scale_selected_threat(&mut self, operation: crate::threat::ScaleSelectedThreat) {
        crate::threat::scale_selected_threat(self.ctx, operation);
    }

    fn eventai_scale_all_threat(&mut self, operation: crate::threat::ScaleAllThreat) {
        crate::threat::scale_all_threat(self.ctx, operation);
    }

    fn eventai_credit_quest(
        &mut self,
        request: EventAiQuestCredit,
        credit_context: EventAiQuestCreditContext,
    ) -> QuestCreditOutcome {
        crate::quest::apply_eventai_credit(self.ctx, request, &credit_context)
    }

    fn eventai_has_aura(&self, guid: u64, spell_id: u32) -> bool {
        crate::spell::has_aura(self.ctx, guid, spell_id)
    }

    fn eventai_aura_stacks(&self, guid: u64, spell_id: u32) -> u32 {
        self.ctx
            .db
            .game_aura()
            .by_target()
            .filter(&guid)
            .filter(|aura| aura.spell_id == spell_id)
            .map(|aura| u32::from(aura.stacks.max(1)))
            .max()
            .unwrap_or(0)
    }

    fn eventai_is_crowd_controlled(&self, guid: u64, dispel_type: u32) -> bool {
        let spells = self.ctx.db.game_spell();
        self.ctx
            .db
            .game_aura()
            .by_target()
            .filter(&guid)
            .any(|aura| {
                (aura.eff_kind == crate::spell::A_CONTROL
                    || (aura.eff_kind == crate::spell::A_MOD_SPEED
                        && aura.eff_p0 == i32::from(crate::spell::SPEED_MOVE)
                        && aura.amount < 0))
                    && (dispel_type == 0
                        || spells
                            .spell_id()
                            .find(aura.spell_id)
                            .is_some_and(|spell| u32::from(spell.dispel_type) == dispel_type))
            })
    }

    fn eventai_is_rooted(&self, guid: u64) -> bool {
        crate::spell::is_rooted(self.ctx, guid)
    }

    fn eventai_spell_has_aura(&self, spell_id: u32, aura: u32) -> bool {
        self.ctx
            .db
            .game_creature_ai_spell_metadata()
            .spell_id()
            .find(spell_id)
            .is_some_and(|row| [row.aura_1, row.aura_2, row.aura_3].contains(&aura))
    }

    fn eventai_is_casting(&self, guid: u64) -> bool {
        crate::spell::is_non_melee_spell_casting(self.ctx, guid)
    }

    fn eventai_unforced_cast_refused(
        &self,
        caster_guid: u64,
        target_guid: u64,
        spell_id: u32,
    ) -> bool {
        let entities = self.ctx.db.game_world_entity();
        let (Some(caster), Some(target)) = (
            entities.guid().find(caster_guid),
            entities.guid().find(target_guid),
        ) else {
            return false;
        };
        crate::creatures::cycle::unforced_cast_refused(self.ctx, &caster, &target, spell_id)
    }

    fn eventai_factions_friendly(&self, first: u32, second: u32) -> bool {
        crate::faction::is_friendly(self.ctx, first, second)
            || (self.ctx.db.game_faction_template().count() == 0 && first == second)
    }

    fn eventai_factions_hostile(&self, first: u32, second: u32) -> bool {
        crate::faction::is_hostile(self.ctx, first, second)
    }

    fn eventai_line_of_sight(&self, first: &EventAiUnit, second: &EventAiUnit) -> bool {
        first.map_id == second.map_id
            && first.instance_id == second.instance_id
            && crate::pass::unit(self.ctx, first.guid).is_some_and(|source| {
                crate::nav::unit_los(
                    self.ctx,
                    &source,
                    (first.x, first.y, first.z),
                    second.guid,
                    (second.x, second.y, second.z),
                )
            })
    }

    fn eventai_spell_range(&self, spell_id: u32) -> Option<u32> {
        self.ctx
            .db
            .game_spell()
            .spell_id()
            .find(spell_id)
            .map(|spell| spell.range_yd)
    }

    fn eventai_spell_excludes_caster(&self, spell_id: u32) -> bool {
        self.ctx
            .db
            .game_creature_ai_spell_metadata()
            .spell_id()
            .find(spell_id)
            .is_some_and(|metadata| metadata.exclude_caster)
    }

    fn eventai_is_engaged(&self, guid: u64) -> bool {
        self.ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|e| e.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0)
    }

    fn eventai_is_evading(&self, guid: u64) -> bool {
        super::movement::returning_home(self.ctx, guid)
    }

    fn eventai_matches_predicate(&self, guid: u64, predicate: EventPredicate) -> bool {
        match predicate {
            EventPredicate::Always => true,
            EventPredicate::Alliance | EventPredicate::Horde => {
                let Some(character) = crate::helpers::character_by_guid(self.ctx, guid) else {
                    return false;
                };
                use lyracore_shared::faction::{team_for_race, TEAM_ALLIANCE, TEAM_HORDE};
                let wanted = if predicate == EventPredicate::Alliance {
                    TEAM_ALLIANCE
                } else {
                    TEAM_HORDE
                };
                team_for_race(character.race) == wanted
            }
            EventPredicate::QuestTaken(quest) => {
                crate::quest::quest_is_taken(self.ctx, guid, quest.quest_entry)
            }
            EventPredicate::QuestIncomplete(quest_entry) => {
                crate::quest::character_quest_row(self.ctx, guid, quest_entry).is_some_and(
                    |quest| quest.is_active() && !crate::quest::quest_is_complete(self.ctx, &quest),
                )
            }
            EventPredicate::Map(map_id) => self
                .eventai_unit(guid)
                .is_some_and(|unit| unit.map_id == map_id),
            EventPredicate::GameEventRunning(event_entry) => {
                crate::game_events::running(self.ctx, event_entry)
            }
            EventPredicate::GameEventNotRunning(event_entry) => {
                !crate::game_events::running(self.ctx, event_entry)
            }
            // Only a script event carries a full condition; `eventai_condition_holds` reads it.
            EventPredicate::Condition(_) => false,
        }
    }

    fn eventai_condition_holds(&self, creature_guid: u64, target: Option<u64>, id: u32) -> bool {
        use crate::condition::{Check, Party};
        let source = if crate::gameobject::is_gameobject_guid(creature_guid) {
            Party::Object(creature_guid)
        } else {
            Party::Unit(creature_guid)
        };
        let check = Check::new(self.ctx);
        let check = if creature_guid == 0 {
            check
        } else {
            check.source(source)
        };
        match target {
            Some(target) if crate::gameobject::is_gameobject_guid(target) => {
                check.target(Party::Object(target))
            }
            Some(target) => check.target(Party::Unit(target)),
            None => check,
        }
        .holds(id)
    }

    fn eventai_in_zone_or_area(&self, unit: &EventAiUnit, zone_or_area_id: u32) -> bool {
        unit.zone_id == zone_or_area_id
            || crate::terrain::area_id_at_height(self.ctx, unit.map_id, unit.x, unit.y, unit.z)
                == Some(zone_or_area_id)
    }

    fn eventai_combat_action_ready(&self, guid: u64) -> bool {
        !crate::spell::is_action_blocked(self.ctx, guid)
            && !self.eventai_is_casting(guid)
            && !self.eventai_rout_ends_ms(guid).is_some_and(|ends| {
                crate::creatures::ai::rout_window_open(self.eventai_now_ms() as u32, ends)
            })
    }

    fn eventai_rout_ends_ms(&self, creature_guid: u64) -> Option<u32> {
        self.ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(creature_guid)
            .filter(|_| {
                !crate::spell::prevents_fleeing(self.ctx, creature_guid)
                    && !crate::spell::feigns_death(self.ctx, creature_guid)
                    && !crate::spell::auras_on(self.ctx, creature_guid).any(|a| {
                        a.eff_p0 == crate::spell::M_POLY
                            && crate::spell::flees_or_confuses(a.eff_kind, a.eff_p0, a.eff_p1)
                    })
                    && crate::spell::charm::possessor_of(self.ctx, creature_guid).is_none()
                    && !crate::creatures::distraction::active(self.ctx, creature_guid)
            })
            .map(|fight| match fight.rout_remaining_ms {
                Some(ms) if ms != 0 => {
                    crate::creatures::rout_close_ms(self.eventai_now_ms() as u32, ms)
                }
                // Do not overwrite a due Finalize before the melee pass.
                Some(0) if !fight.routing(self.eventai_now_ms() as u32) => {
                    crate::creatures::rout_close_ms(self.eventai_now_ms() as u32, 1)
                }
                _ => fight.rout_ends_ms,
            })
    }

    fn eventai_broadcast(&self, id: u32, speaker_guid: u64) -> Option<BroadcastLine> {
        let speaker = self.ctx.db.game_world_entity().guid().find(speaker_guid)?;
        let gender = crate::creatures::catalogue::display_gender(self.ctx, speaker.display_id);
        self.ctx
            .db
            .game_creature_ai_broadcast_text()
            .id()
            .find(id)
            .map(|text| BroadcastLine {
                text: text.text_for_gender(gender).to_owned(),
                chat_type: text.chat_type,
                language: text.language_id,
                emote: text.emote_id_1,
                sound: text.sound_id,
            })
    }

    fn eventai_summon_location(&self, id: u32) -> Option<SummonLocation> {
        self.ctx
            .db
            .game_creature_ai_summon()
            .id()
            .find(id)
            .map(|row| SummonLocation {
                x: row.x,
                y: row.y,
                z: row.z,
                orientation: row.orientation,
                lifetime_ms: row.lifetime_ms,
                despawn: super::mobility::SummonDespawn::TimedOrCorpse,
            })
    }

    fn eventai_summon_template_exists(&self, entry: u32) -> bool {
        self.ctx
            .db
            .game_creature_template()
            .entry()
            .find(entry)
            .is_some()
    }

    fn eventai_roll(&self) -> u32 {
        self.ctx.random()
    }

    fn set_eventai_phase(&mut self, creature_guid: u64, phase: u8) {
        super::mobility::change_state(self.ctx, creature_guid, |state| {
            state.phase = phase;
        });
    }

    fn eventai_appearance(
        &mut self,
        source: u64,
        selected: u64,
        condition: u32,
        step: super::relay::DirectAppearance,
    ) -> bool {
        step.apply(self.ctx, source, selected, condition).is_ok()
    }

    fn apply_eventai_presentation(
        &mut self,
        creature_guid: u64,
        lifecycle_id: u64,
        revision: DefinitionRevision,
        instruction: super::CreaturePresentationInstruction,
    ) -> bool {
        crate::creatures::presentation::apply_eventai_instruction(
            self.ctx,
            creature_guid,
            lifecycle_id,
            revision.value,
            instruction,
        )
    }

    fn adopt_eventai_revision(
        &mut self,
        creature_guid: u64,
        revision: DefinitionRevision,
    ) -> CreatureState {
        crate::combat::clear_stale_lethal_damage_floor(self.ctx, creature_guid, revision.value);
        crate::creatures::presentation::clear_for_definition_revision(
            self.ctx,
            creature_guid,
            revision.value,
        );
        let rule_state = self.ctx.db.game_creature_ai_rule_state();
        for row in self.rule_rows(creature_guid).collect::<Vec<_>>() {
            rule_state.id().delete(row.id);
        }

        let table = self.ctx.db.game_creature_ai_state();
        super::movement::reset_revision(self.ctx, creature_guid);
        let row = match self.state_row(creature_guid) {
            Some(mut row) => {
                row.phase = 0;
                row.set_encounter_melee(true);
                row.ranged_distance = 0.0;
                row.ranged_angle = 0.0;
                row.ranged_posture_active = false;
                row.definition_revision = revision.value;
                table.creature_guid().update(row)
            }
            None => table.insert(CreatureAiState {
                definition_revision: revision.value,
                ..super::mobility::default_state(self.ctx, creature_guid)
            }),
        };
        CreatureState::from(row)
    }

    fn put_eventai_rule_state(&mut self, creature_guid: u64, rule_id: u64, state: RuleState) {
        if self
            .ctx
            .db
            .game_world_entity()
            .guid()
            .find(creature_guid)
            .is_none()
        {
            return;
        }
        let table = self.ctx.db.game_creature_ai_rule_state();
        if let Some(mut row) = self
            .rule_rows(creature_guid)
            .find(|row| row.source_rule_id == rule_id)
        {
            row.next_eligible_ms = state.next_eligible_ms;
            row.consumed = state.consumed;
            row.lifecycle_id = state.lifecycle_id;
            row.engagement_id = state.engagement_id;
            row.invocation_seed = state.invocation_seed;
            row.invocation_started = state.invocation_started;
            row.executing = state.executing;
            row.invocation_branch = state.invocation_branch;
            row.paused_at_ms = state.paused_at_ms;
            table.id().update(row);
        } else {
            table.insert(CreatureAiRuleState {
                id: 0,
                creature_guid,
                source_rule_id: rule_id,
                next_eligible_ms: state.next_eligible_ms,
                consumed: state.consumed,
                lifecycle_id: state.lifecycle_id,
                engagement_id: state.engagement_id,
                invocation_seed: state.invocation_seed,
                invocation_started: state.invocation_started,
                executing: state.executing,
                invocation_branch: state.invocation_branch,
                paused_at_ms: state.paused_at_ms,
            });
        }
    }

    fn delete_eventai_rule_state(&mut self, creature_guid: u64, rule_id: u64) {
        let table = self.ctx.db.game_creature_ai_rule_state();
        for row in self
            .rule_rows(creature_guid)
            .filter(|row| row.source_rule_id == rule_id)
            .collect::<Vec<_>>()
        {
            table.id().delete(row.id);
        }
    }

    fn reap_eventai_rule_state(&mut self, creature_guid: u64, definition: &EventAiDefinition) {
        let state = self.ctx.db.game_creature_ai_rule_state();
        for row in self.rule_rows(creature_guid).collect::<Vec<_>>() {
            if !definition.has_rule(row.source_rule_id) {
                state.id().delete(row.id);
            }
        }
    }

    fn eventai_deliver_line(
        &mut self,
        speaker_guid: u64,
        target_guid: u64,
        chat_type: u8,
        language: u8,
        message: String,
        broadcast_id: Option<u32>,
    ) -> bool {
        let Some(creature) = self.ctx.db.game_world_entity().guid().find(speaker_guid) else {
            return false;
        };
        crate::chat::apply_broadcast_to(
            self.ctx,
            creature,
            target_guid,
            chat_type,
            language,
            message,
            broadcast_id,
        )
        .is_ok()
    }

    fn eventai_set_pvp(&mut self, player: u64, enabled: bool) -> bool {
        let Some(unit) = self.ctx.db.game_world_entity().guid().find(player) else {
            return false;
        };
        if !unit.is_player() {
            return false;
        }
        crate::pvp::script_flag(self.ctx, unit, enabled);
        true
    }

    fn eventai_script_taxi(&mut self, player: u64, path: u32) -> bool {
        crate::taxi::script_flight(self.ctx, player, path)
    }
    fn eventai_meeting_stone(&mut self, player: u64, area: u32) -> bool {
        crate::native::meeting_stone::script_join(self.ctx, player, area)
    }

    fn eventai_change(&mut self, guid: u64, change: super::relay::ScriptChange) -> bool {
        change.apply(self.ctx, guid).is_ok()
    }

    fn eventai_create_item(&mut self, player: u64, item: super::relay::ScriptItem) {
        item.store(self.ctx, player);
    }

    fn eventai_play_sound(&mut self, source: u64, id: u32, playback: super::SoundPlayback) -> bool {
        crate::native::chat::script_sound(self.ctx, source, id, playback)
    }

    fn eventai_deliver_sound(&mut self, source_guid: u64, sound_id: u32, chat_type: u8) {
        crate::native::chat::creature_sound(self.ctx, source_guid, sound_id, chat_type);
    }

    fn eventai_targeted_emote(
        &mut self,
        source_guid: u64,
        emote_id: u32,
        target_guid: u64,
    ) -> bool {
        super::targeted_emote::start(self.ctx, source_guid, emote_id, target_guid)
    }

    fn eventai_deliver_emote(&mut self, source_guid: u64, emote_id: u32, target_guid: u64) -> bool {
        let Some(source) = self.ctx.db.game_world_entity().guid().find(source_guid) else {
            return false;
        };
        crate::creatures::rest::play_emote(self.ctx, source, emote_id, target_guid).is_ok()
    }

    fn eventai_start_spell(
        &mut self,
        caster: &EventAiUnit,
        spell_id: u32,
        mode: super::SpellStartMode,
        target: super::SpellCastTarget,
        interrupt_previous: bool,
        admission: super::SpellCasterAdmission,
    ) -> bool {
        let mode = match mode {
            super::SpellStartMode::Direct => crate::spell::CreatureSpellStartMode::Direct,
            super::SpellStartMode::Triggered => crate::spell::CreatureSpellStartMode::Triggered,
        };
        let target = match target {
            super::SpellCastTarget::Unit(guid) => crate::spell::CreatureSpellTarget::Unit(guid),
            super::SpellCastTarget::None => crate::spell::CreatureSpellTarget::None,
            super::SpellCastTarget::CasterArea => crate::spell::CreatureSpellTarget::CasterArea,
        };
        let admission = match admission {
            super::SpellCasterAdmission::Living => {
                crate::spell::CreatureSpellCasterAdmission::Living
            }
            super::SpellCasterAdmission::DeadCreatureCallback => {
                crate::spell::CreatureSpellCasterAdmission::DeadCreatureCallback
            }
        };
        crate::spell::start_creature_spell(
            self.ctx,
            crate::spell::CreatureSpellStart {
                caster_guid: caster.guid,
                caster_level: caster.level as u8,
                spell_id,
                mode,
                target,
                interrupt_previous,
                admission,
            },
        )
        .is_ok()
    }

    fn seek_assistance(&mut self, guid: u64) -> bool {
        crate::creatures::assistance::seek(self.ctx, guid)
    }

    fn stamp_eventai_rout(&mut self, creature_guid: u64, ends_ms: u32) {
        let melee = self.ctx.db.game_melee_attack();
        let Some(old) = melee.attacker_guid().find(creature_guid) else {
            return;
        };
        let now = self.eventai_now_ms() as u32;
        if !crate::creatures::rout_window_open(now, ends_ms)
            || crate::pass::unit(self.ctx, creature_guid)
                .is_none_or(|unit| crate::combat::is_totem(self.ctx, &unit))
        {
            return;
        }
        // Creature::DoFlee passes the victim as caster. Unit::ModConfuseSpell
        // interrupts all non-melee slots, not just movement-sensitive casts.
        if old.target_guid != creature_guid {
            crate::spell::interrupt_non_melee_spells(self.ctx, creature_guid, 0);
        }
        let Some(mut actor) = self
            .ctx
            .db
            .game_world_entity()
            .guid()
            .find(creature_guid)
            .filter(|actor| !actor.dead && actor.health != 0)
        else {
            return;
        };
        let still_current = |fight: &crate::MeleeAttack| {
            fight.target_guid == old.target_guid
                && fight.rout_ends_ms == old.rout_ends_ms
                && fight.rout_remaining_ms == old.rout_remaining_ms
        };
        if !melee
            .attacker_guid()
            .find(creature_guid)
            .is_some_and(|fight| still_current(&fight))
        {
            return;
        }
        let paused = crate::spell::is_self_movement_suppressed(self.ctx, creature_guid);
        if !paused {
            crate::creatures::leg::stop(self.ctx, &mut actor);
        }
        actor.target_guid = 0;
        actor.update(self.ctx);
        if let Some(mut fight) = melee
            .attacker_guid()
            .find(creature_guid)
            .filter(still_current)
        {
            fight.rout_ends_ms = ends_ms;
            fight.rout_remaining_ms = Some(if paused { ends_ms.wrapping_sub(now) } else { 0 });
            fight.rout_resume_ms = 0;
            crate::MeleeAttack::update(self.ctx, fight);
        }
    }

    fn set_eventai_ranged_posture(&mut self, creature_guid: u64, distance_yd: f32, angle_rad: f32) {
        super::mobility::change_state(self.ctx, creature_guid, |state| {
            state.ranged_distance = distance_yd;
            state.ranged_angle = angle_rad;
            state.ranged_posture_active = true;
        });
    }

    fn eventai_change_npc_flags(&mut self, guid: u64, change: super::RelayFlagChange) -> bool {
        crate::creatures::presentation::apply_relay_npc_flags(
            self.ctx,
            guid,
            change.flags,
            change.operation,
        )
        .is_ok()
    }

    fn eventai_teleport(&mut self, guid: u64, step: super::relay::ScriptTeleport) -> bool {
        self.ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|unit| step.apply(self.ctx, unit))
    }

    fn eventai_move_to(&mut self, guid: u64, selected: u64, step: super::model::PointMove) -> bool {
        step.start(self.ctx, guid, selected).is_ok()
    }

    fn apply_eventai_movement(
        &mut self,
        creature_guid: u64,
        operation: super::MovementOperation,
    ) -> bool {
        if matches!(operation, super::MovementOperation::SetCombatMovement(_))
            && self.eventai_is_casting(creature_guid)
        {
            return false;
        }
        match operation {
            super::MovementOperation::SetRangedMode(ranged) => {
                if !super::authored_combat(self.ctx, creature_guid).main_spell_posture {
                    return false;
                }
                let distance = if ranged.mode == super::RangedMode::None {
                    0.0
                } else {
                    ranged.distance_yd as f32
                };
                self.set_eventai_ranged_posture(creature_guid, distance, 0.0);
                true
            }
            super::MovementOperation::Evade(evade) => {
                super::edges::script_evade(self.ctx, creature_guid, evade.combat_only);
                true
            }
            operation => super::movement::apply(
                self.ctx,
                creature_guid,
                super::current_definition_revision(self.ctx, creature_guid),
                operation,
            ),
        }
    }

    fn eventai_nearest_player(&self, guid: u64, radius: u32) -> Option<u64> {
        super::movement::nearest_player(self.ctx, guid, radius)
    }

    fn eventai_turn(&mut self, guid: u64, angle: f32, only_stopped: bool) -> bool {
        super::movement::turn(self.ctx, guid, angle, only_stopped).is_ok()
    }

    fn eventai_chase(&mut self, guid: u64, target: u64, motion: super::FollowInstruction) -> bool {
        self.ctx
            .db
            .game_world_entity()
            .guid()
            .find(target)
            .is_some_and(|unit| super::movement::targeted(self.ctx, guid, &unit, motion, true))
    }

    fn eventai_move_home(&mut self, guid: u64) -> bool {
        let Some(actor) = self
            .ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|u| !u.dead && !u.is_player())
        else {
            return false;
        };
        if let Some(arrival) = super::edges::move_targeted_home(self.ctx, &actor) {
            super::eventai_arrived_home(self.ctx, guid, arrival);
        }
        true
    }

    fn eventai_distance_from(&mut self, guid: u64, target: u64, yards: f32) -> bool {
        crate::creatures::leg::distance_from(self.ctx, guid, target, yards)
    }

    fn eventai_victim(&self, creature_guid: u64) -> Option<u64> {
        self.ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(creature_guid)
            .map(|fight| fight.target_guid)
    }

    fn eventai_call_for_help(&mut self, creature_guid: u64, victim_guid: u64, radius: f32) {
        crate::creatures::call_for_help(self.ctx, creature_guid, victim_guid, Some(radius));
    }

    fn eventai_claim_summon_sequence(&mut self, lifetime_ms: u32) -> u64 {
        super::mobility::claim_summon_sequence(self.ctx, lifetime_ms)
    }

    fn eventai_release_summon_sequence(&mut self, sequence: u64) {
        super::mobility::release_summon_sequence(self.ctx, sequence)
    }

    fn eventai_place_summon(
        &mut self,
        sequence: u64,
        guid: u64,
        entry: u32,
        location: &SummonLocation,
        summoner: &EventAiUnit,
        at_contact: bool,
    ) -> bool {
        super::mobility::place_summon(
            self.ctx, sequence, guid, entry, location, summoner, at_contact,
        )
    }

    fn eventai_summon_at_random_object(
        &mut self,
        actor: u64,
        rule: super::model::RandomObjectSummon,
        choice: u64,
    ) -> bool {
        super::relay::summon_at_random_object(self.ctx, actor, rule, choice)
    }

    fn eventai_engage_summon(&mut self, summon_guid: u64, target_guid: u64) {
        super::mobility::engage_summon(self.ctx, summon_guid, target_guid)
    }

    fn eventai_map_unit(
        &self,
        actor: &EventAiUnit,
        event: u32,
        role: crate::map_event::Participant,
    ) -> Option<u64> {
        crate::map_event::participant(self.ctx, actor.map_id, actor.instance_id, event, role)
    }

    fn eventai_first_attacker(&self, guid: u64) -> Option<u64> {
        self.ctx
            .db
            .game_melee_attack()
            .by_target()
            .filter(&guid)
            .map(|row| row.attacker_guid)
            .min()
    }

    fn eventai_valid_attack(
        &self,
        actor: &EventAiUnit,
        target: &EventAiUnit,
        range: Option<f32>,
    ) -> bool {
        let units = self.ctx.db.game_world_entity();
        let (Some(source), Some(enemy)) = (
            units.guid().find(actor.guid),
            units.guid().find(target.guid),
        ) else {
            return false;
        };
        crate::combat::valid_attack_target(self.ctx, &source, &enemy)
            && range.is_none_or(|yards| {
                let limit = yards
                    + crate::combat::reach::bounding_radius(self.ctx, &source)
                    + crate::combat::reach::bounding_radius(self.ctx, &enemy);
                super::combat::distance_sq(actor, target) < limit * limit
            })
    }

    fn eventai_add_zero_threat(&mut self, creature: u64, target: u64) {
        crate::threat::add_threat(self.ctx, creature, target, 0);
    }

    fn eventai_start_attack(&mut self, creature_guid: u64, target_guid: u64) -> bool {
        crate::combat::apply_start_attack(self.ctx, creature_guid, target_guid).is_ok()
    }

    fn eventai_combat_stop(&mut self, guid: u64) {
        if let Some(unit) = self.ctx.db.game_world_entity().guid().find(guid) {
            crate::combat::engage::script_combat_stop(self.ctx, &unit);
        }
    }

    fn eventai_interrupt_casts(&mut self, guid: u64, spell_id: u32, with_delayed: bool) {
        crate::spell::interrupt_scripted(self.ctx, guid, spell_id, with_delayed);
    }

    fn eventai_escort(&mut self, guid: u64, leader: Option<u64>) -> bool {
        super::movement::escort(self.ctx, guid, leader)
    }

    fn eventai_follow(&mut self, guid: u64, target: u64, follow: super::FollowInstruction) -> bool {
        let Some(target) = self.ctx.db.game_world_entity().guid().find(target) else {
            return false;
        };
        super::movement::follow(self.ctx, guid, &target, follow)
    }

    fn eventai_add_aura(&mut self, guid: u64, caster: u64, aura: super::ScriptAura) -> bool {
        let Some(actor) = self.ctx.db.game_world_entity().guid().find(caster) else {
            return false;
        };
        crate::spell::cast::resolve::apply_script_aura_flags(
            self.ctx,
            aura.spell_id,
            guid,
            &actor,
            aura.flags,
        );
        true
    }

    fn eventai_remove_aura(&mut self, target_guid: u64, spell_id: u32) -> bool {
        if self
            .ctx
            .db
            .game_world_entity()
            .guid()
            .find(target_guid)
            .is_none()
        {
            return false;
        }
        let rows = self
            .ctx
            .db
            .game_aura()
            .by_target()
            .filter(&target_guid)
            .filter(|aura| spell_id == 0 || aura.spell_id == spell_id)
            .collect::<Vec<_>>();
        crate::spell::shed_auras(self.ctx, rows);
        true
    }

    fn eventai_send_script_event(
        &mut self,
        source: u64,
        target: Option<u64>,
        event: super::model::ScriptEventCondition,
    ) -> bool {
        if self.eventai_unit(source).is_none_or(|unit| unit.is_player) {
            return false;
        }
        let invoker = target.filter(|&id| self.eventai_unit(id).is_some());
        super::edges::send_script_event(self.ctx, source, event.id, event.data, invoker);
        true
    }

    fn eventai_send_nearby(&mut self, source: u64, send: super::NearbyEvent) -> bool {
        let Some(actor) = self.ctx.db.game_world_entity().guid().find(source) else {
            return false;
        };
        let Some(receiver) = super::relay::creatures_in_range(
            self.ctx,
            actor.map_id,
            actor.instance_id,
            super::relay::SearchCenter::unit(self.ctx, &actor),
            send.search,
        )
        .into_iter()
        .next() else {
            return false;
        };
        super::edges::send_script_event(
            self.ctx,
            receiver,
            send.event.id,
            send.event.data,
            Some(source),
        );
        true
    }
    fn eventai_subject(
        &self,
        actor: u64,
        selected: u64,
        subject: super::relay::RelaySubject,
        choice: u64,
    ) -> Option<u64> {
        super::relay::direct_subject(self.ctx, actor, selected, subject, choice)
    }

    fn eventai_group(
        &mut self,
        source: u64,
        selected: u64,
        action: super::relay::DirectGroup,
        condition: u32,
    ) -> bool {
        action.apply(self.ctx, source, selected, condition).is_ok()
    }

    fn eventai_respawn(&mut self, source: u64, spawn: u64, even_alive: bool) -> bool {
        let Some(actor) = self.ctx.db.game_world_entity().guid().find(source) else {
            return false;
        };
        super::mobility::respawn(
            self.ctx,
            actor.map_id,
            actor.instance_id,
            if spawn == 0 { source } else { spawn },
            even_alive,
        )
        .is_ok()
    }

    fn eventai_force_despawn(
        &mut self,
        creature_guid: u64,
        delay_ms: u32,
        respawn_secs: u32,
    ) -> bool {
        super::mobility::schedule_despawn(self.ctx, creature_guid, delay_ms, respawn_secs).is_ok()
    }

    fn eventai_throw_ai_event(
        &mut self,
        source_guid: u64,
        invoker_guid: u64,
        kind: super::AiEventKind,
        radius_yd: u32,
    ) -> bool {
        super::edges::send_relay_ai_event(self.ctx, source_guid, invoker_guid, kind, radius_yd)
            .is_ok()
    }

    fn eventai_set_spell_list(&mut self, creature_guid: u64, list: u32) -> bool {
        crate::creatures::spell_list::set_list(self.ctx, creature_guid, list)
    }
    fn eventai_set_auto_attack(&mut self, creature_guid: u64, enabled: bool) -> bool {
        super::mobility::set_auto_attack(self.ctx, creature_guid, enabled)
    }

    fn eventai_set_sheath(&mut self, creature_guid: u64, state: u8) -> bool {
        self.ctx
            .db
            .game_world_entity()
            .guid()
            .find(creature_guid)
            .filter(|entity| !entity.is_player())
            .is_some_and(|entity| crate::world::apply_set_sheathed(self.ctx, entity, state).is_ok())
    }

    fn eventai_zone_players(&self, creature_guid: u64) -> Vec<(EventAiUnit, Option<u64>)> {
        let entities = self.ctx.db.game_world_entity();
        let Some(creature) = entities.guid().find(creature_guid) else {
            return Vec::new();
        };
        entities
            .by_entry()
            .filter(&0u32)
            .filter(|target| {
                target.is_player()
                    && !target.dead
                    && !target.godmode
                    && target.map_id == creature.map_id
                    && target.instance_id == creature.instance_id
                    && crate::combat::may_harm(self.ctx, &creature, target)
            })
            .map(|target| {
                let pet = crate::creatures::pet_of(self.ctx, target.guid)
                    .filter(|pet| {
                        !pet.dead
                            && !pet.godmode
                            && pet.map_id == creature.map_id
                            && pet.instance_id == creature.instance_id
                            && crate::combat::may_harm(self.ctx, &creature, pet)
                    })
                    .map(|pet| pet.guid);
                (unit_of(self.ctx, &target), pet)
            })
            .collect()
    }

    fn eventai_engage_without_threat(&mut self, creature_guid: u64, target_guid: u64) {
        crate::threat::engage_without_threat(self.ctx, creature_guid, target_guid);
    }

    fn eventai_update_entry(&mut self, creature_guid: u64, entry: u32) -> bool {
        super::mobility::script_update_entry(self.ctx, creature_guid, entry).is_ok()
    }

    fn eventai_set_stand_state(&mut self, creature_guid: u64, stand_state: u8) -> bool {
        crate::creatures::presentation::apply_relay_stand_state(
            self.ctx,
            creature_guid,
            stand_state,
        )
        .is_ok()
    }

    fn eventai_set_react_state(
        &mut self,
        creature_guid: u64,
        state: super::CreatureReactState,
    ) -> bool {
        super::mobility::set_react_state(self.ctx, creature_guid, state).is_ok()
    }

    fn eventai_set_command_state(
        &mut self,
        guid: u64,
        state: crate::creatures::pet::ScriptPetCommand,
        target: u64,
    ) -> bool {
        crate::creatures::pet::script_command(self.ctx, guid, state, target)
    }

    fn eventai_remove_guardians(&mut self, summoner_guid: u64, creature_entry: u32) -> bool {
        super::mobility::remove_guardians(self.ctx, summoner_guid, creature_entry).is_ok()
    }

    fn eventai_set_lethal_damage_floor(
        &mut self,
        creature_guid: u64,
        revision: DefinitionRevision,
        threshold: u32,
    ) -> bool {
        crate::combat::damage::set_damage_threshold(
            self.ctx,
            creature_guid,
            revision.value,
            threshold,
        )
    }

    fn eventai_lethal_self_damage(&mut self, guid: u64) -> bool {
        let Some(mut unit) = self.ctx.db.game_world_entity().guid().find(guid) else {
            return false;
        };
        if unit.is_player() || unit.dead {
            return false;
        }
        // The authored 100% hit is direct damage, so an invincibility floor
        // still applies. Ordinary hostile spell admission rejects self hits.
        let damage = crate::combat::final_damage(self.ctx, guid, unit.max_health);
        if damage.amount >= unit.health {
            return self.eventai_force_death(guid);
        }
        unit.health -= damage.amount;
        unit.update(self.ctx);
        crate::combat::commit_death_prevention(self.ctx, guid, guid);
        true
    }

    fn eventai_force_death(&mut self, creature_guid: u64) -> bool {
        crate::combat::force_creature_death(self.ctx, creature_guid)
    }

    fn eventai_notify_encounter(
        &mut self,
        source_guid: u64,
        notification: super::NotifyEncounterInstruction,
    ) -> bool {
        crate::encounter::notify_from_eventai(
            self.ctx,
            source_guid,
            notification.binding,
            notification.signal,
        )
        .is_ok()
    }

    fn eventai_set_variable(&mut self, variable: crate::saved_variable::SavedVariable) {
        variable.save(self.ctx);
    }
    fn eventai_summon_object(
        &mut self,
        source: u64,
        summon: crate::gameobject::script::ObjectSummon,
    ) -> bool {
        summon.place(self.ctx, source).is_ok()
    }

    fn eventai_custom_animation(
        &mut self,
        source: u64,
        anim: crate::gameobject::script::SpawnAnimation,
    ) -> bool {
        anim.execute(self.ctx, source)
    }
    fn eventai_object(
        &mut self,
        source: u64,
        selected: u64,
        command: super::ObjectCommand,
    ) -> bool {
        super::relay::direct_object_command(self.ctx, source, selected, command).is_ok()
    }

    fn eventai_map_event(
        &mut self,
        source: u64,
        target: u64,
        command: super::MapEventCommand,
    ) -> bool {
        command.execute(self.ctx, source, target)
    }

    fn eventai_start_for_all(
        &mut self,
        source: u64,
        target: u64,
        command: super::relay::StartForAll,
        catalogue_version: u64,
    ) -> bool {
        let Some(actor) = self.ctx.db.game_world_entity().guid().find(source) else {
            return false;
        };
        command
            .queue(
                self.ctx,
                (actor.map_id, actor.instance_id),
                source,
                super::relay::SearchCenter::unit(self.ctx, &actor),
                target,
                catalogue_version,
            )
            .is_ok()
    }

    fn eventai_object_target(&self, actor: u64, spawn: u64) -> Option<u64> {
        use crate::game_gameobject;
        let unit = self.eventai_unit(actor)?;
        let guid = crate::gameobject::spawn_in(self.ctx, spawn, unit.instance_id);
        self.ctx
            .db
            .game_gameobject()
            .guid()
            .find(guid)
            .filter(|go| {
                !go.despawned && (go.map_id, go.instance_id) == (unit.map_id, unit.instance_id)
            })
            .map(|go| go.guid)
    }

    fn eventai_instance_write(
        &mut self,
        actor: u64,
        source: u64,
        write: crate::encounter::script::InstanceWrite,
    ) -> bool {
        self.eventai_unit(actor).is_some_and(|unit| {
            write
                .apply(self.ctx, unit.map_id, unit.instance_id, source)
                .is_ok()
        })
    }

    fn eventai_start_relay(
        &mut self,
        relay_id: u32,
        source_guid: u64,
        selected_guid: u64,
        random_state: u64,
        catalogue_version: u64,
    ) -> bool {
        match super::relay::start_imported_relay(
            self.ctx,
            relay_id,
            source_guid,
            selected_guid,
            random_state,
            catalogue_version,
        ) {
            Ok(_) => true,
            Err(error) => {
                spacetimedb::log::error!(
                    "eventai: relay {relay_id} failed to start for creature {source_guid} \
                     (catalogue {catalogue_version}): {error}"
                );
                false
            }
        }
    }
}

fn action_outcome(applied: bool) -> ActionResult {
    if applied {
        ActionResult::Applied
    } else {
        ActionResult::Refused
    }
}
