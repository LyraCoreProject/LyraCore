mod engine;
mod fixtures;
mod friendly;
mod loader;
mod model;
mod presentation;
pub(crate) mod relay;
mod relay_control;
pub(crate) mod stored;
pub(crate) mod tables;

mod combat;
mod death;
pub(crate) mod edges;
pub(crate) mod mobility;
pub(crate) mod movement;
mod quest_credit;
pub(super) mod saurfang;
pub(crate) mod scourge;
mod spell_hit;
pub(crate) mod targeted_emote;
mod threat;

pub use self::relay::{RelayFlagChange, RelayFlagOperation, RelayForcedMovement, RelayMovement};

pub(crate) fn has_encounter_notification(
    ctx: &spacetimedb::ReducerContext,
    guid: u64,
    binding: crate::encounter::EncounterBinding,
) -> bool {
    combat::definition_for(ctx, guid).rules.iter().any(|rule| {
        rule.instructions.iter().any(|instruction| {
            matches!(instruction, CreatureInstruction::NotifyEncounter(notification) if notification.binding == binding)
        })
    })
}

pub(crate) use combat::{authored_combat, current_definition_revision};
#[cfg(test)]
pub(crate) use combat::{beneficiary_guid, condition, AuthoredCombat};
#[cfg(test)]
pub(crate) use edges::evaluate_spawn;
pub(crate) use edges::reset_creature_lifecycle;
pub(crate) use edges::{
    begin_death_dispatch, creature_ai_on_aggro, creature_ai_on_creature_death,
    creature_ai_on_creature_spawn, creature_ai_on_unit_death, finish_death_dispatch,
    reset_engagement, runs_eventai,
};
pub(crate) use edges::{
    eventai_arrived_home, eventai_on_evade, eventai_on_left_combat, eventai_on_reached_home,
    eventai_on_receive_emote, eventai_on_script_event, eventai_on_spell_hit,
    eventai_on_target_not_reachable,
};
#[cfg(test)]
pub(crate) use engine::{evaluate, quiet_until, EventAiWorld};
pub(crate) use fixtures::seed_on_aggro_fixtures;
#[cfg(feature = "debug_reducers")]
pub(crate) use loader::replace_definition_for_debug;
#[cfg(test)]
pub(crate) use loader::{parse_instruction, parse_rule};
#[cfg(test)]
pub(crate) use mobility::summon_lifetime_after;
#[cfg(feature = "debug_reducers")]
pub(crate) use mobility::verify_summon_expiry_boundaries_for_debug;
pub(crate) use mobility::{drop_summon_expiry, melee_enabled, ranged_posture, react_state};

#[cfg(feature = "debug_reducers")]
pub(crate) use mobility::{mark_summon_origin_for_debug, remove_guardians};
pub(crate) use mobility::{place_guardian, place_temporary_summon, summon_life_seq};
pub(crate) use model::{
    normalized_revision, ActionResult, AiEventKind, AuraStackCondition, BroadcastLine,
    CallForHelpInstruction, CastInstruction, CommandLists, CreatureEntryCondition,
    CreatureHealthCondition, CreatureInstruction, CreatureReactState, CreatureState, CycleActor,
    DeathCondition, DefinitionRevision, DistancingInstruction, EmoteInstruction, EngagedFight,
    EvadeInstruction, EventAiDefinition, EventAiRequest, EventAiRule, EventAiSubject, EventAiUnit,
    EventCondition, EventContext, EventKind, EventPredicate, ExecutionPolicy, FacingCondition,
    FacingInstruction, FollowInstruction, ForceDespawnInstruction, FriendlyAuraSelection,
    FriendlyCrowdControlCondition, FriendlyHealthDeficitCondition, FriendlyMissingAuraCondition,
    GroupDeathCondition, IdleMovementIntent, ImmobilizationInstruction, IncrementPhaseInstruction,
    InstructionSelection, InstructionTarget, KillCondition, MissingTextTemplateNoEffect,
    MovementOperation, MovementSwitch, NotifyEncounterInstruction, OutOfCombatSightCondition,
    PatrolIntent, PatrolPause, PercentageCondition, PhaseSet, PostureAdmission,
    QuestTakenPredicate, RandomEmoteInstruction, RandomMovementIntent, RandomPhaseInstruction,
    RandomPhaseRangeInstruction, RangedMode, RangedModeInstruction, RangedPostureInstruction,
    ReceiveAiEventCondition, ReceiveEmoteCondition, RecurrencePolicy, RemoveAuraInstruction,
    RemoveGuardiansInstruction, RuleState, RuledSpawnAtActorInstruction, RuledSummonInstruction,
    ScaleAllThreatInstruction, ScaleSelectedThreatInstruction, ScriptAura, ScriptEventPolicy,
    SetLethalDamageFloorInstruction, SetPhaseInstruction, SetReactStateInstruction,
    SetStandStateInstruction, SpawnAtActorInstruction, SpawnCondition, SpawnMapCondition,
    SpawnZoneOrAreaCondition, SpeakInstruction, SpeechMode, SpellCastTarget, SpellCasterAdmission,
    SpellCasterRole, SpellEventCondition, SpellStartMode, SpellTargetRole, StartRelayInstruction,
    SummonInstruction, SummonLocation, TargetRangeCondition, ThrowAiEventInstruction, TimeWindow,
    TurnTo, WalkingMode,
};
pub(crate) use model::{
    CreateItemInstruction, MapEventCommand, MapEventInstruction, MeetingStoneInstruction,
    NearbyEvent, ObjectCommand, PlaySoundInstruction, ScriptSound, SoundPlayback,
};
pub(crate) use model::{DefaultMovement, HomePose, HomePosition, MovementInform, StartWaypoints};
#[cfg(test)]
pub(crate) use model::{
    DirectInstanceWrite, DirectStartForAll, ExtraCreatureAction, ExtraCreatureInstruction,
    GuardedLists, PointMove, RespawnInstruction, ScriptChangeInstruction, ScriptEventCondition,
    SelectedCreatureInstruction, TerminateCondition,
};
#[cfg(test)]
pub(crate) use model::{LimitedSummon, RunningSummon};
pub(crate) use presentation::{
    CreaturePresentationInstruction, CreaturePresentationMount, FlagOverride, ScriptDisplay,
    ScriptDisplayAction,
};

pub(crate) use relay::{
    cancel_relay_arrivals, cancel_relay_runs_for_instance, cancel_relay_runs_for_source,
    script_unit, start_script,
};
#[cfg(feature = "debug_reducers")]
pub(crate) use relay::{
    run_relay_arrival, stage_script_failure_policies_for_debug, start_imported_relay,
};

#[cfg(feature = "debug_reducers")]
pub(crate) use relay::{
    replace_relay_catalogue_for_debug, replace_relays_for_debug, replace_scripts_for_debug,
    replace_single_relay_for_debug, verify_catalogue_reap_for_debug,
};

use spacetimedb::ReducerContext;

pub(crate) fn evaluate_context(ctx: &ReducerContext, request: EventAiRequest) -> u64 {
    engine::evaluate(&mut engine::DatabaseWorld::new(ctx), request)
}

/// `melee_rows` must be the current `game_melee_attack` rows.
pub(crate) fn evaluate_with_melee_rows(
    ctx: &ReducerContext,
    request: EventAiRequest,
    melee_rows: std::rc::Rc<[crate::MeleeAttack]>,
) -> u64 {
    engine::evaluate(
        &mut engine::DatabaseWorld::with_melee_rows(ctx, melee_rows),
        request,
    )
}

pub(crate) fn flee_with_emote(ctx: &ReducerContext, guid: u64) {
    let context = EventContext::empty(EventKind::CreatureHp, guid, crate::time::now_ms(ctx));
    engine::execute_instruction(
        &mut engine::DatabaseWorld::new(ctx),
        &context,
        &CreatureInstruction::FleeWithText(1150),
        0,
    );
}

pub(crate) fn start_zone_combat(ctx: &ReducerContext, guid: u64) {
    combat::zone_combat(&mut engine::DatabaseWorld::new(ctx), guid, true);
}
