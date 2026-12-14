use super::*;
use crate::creatures::eventai::*;

const CREATURE: u64 = 8_001;
const TARGET: u64 = 8_002;
const ENTRY: u32 = 901;

fn point(x: f32) -> Point {
    Point { x, y: 0.0, z: 0.0 }
}

fn scope() -> TickScope {
    TickScope::CatchAll {
        dedicated: HashSet::new(),
        slice: crate::creatures::TickSlice::WHOLE,
    }
}

fn fire(scenario: &mut Scenario) -> CycleOutcome {
    let tick = scenario.tick(false, scope());
    run_cycle(scenario, tick)
}

#[expect(
    clippy::too_many_arguments,
    reason = "test rows keep every authored rule value visible at the call site"
)]
fn native_row(
    row_id: u64,
    rule_id: u64,
    order: u8,
    event: u8,
    action: u8,
    chance: u8,
    phases: u32,
    repeat: u8,
    event_params: [u32; 6],
    action_params: [u32; 3],
) -> CreatureAiEvent {
    CreatureAiEvent {
        id: row_id,
        creature_entry: ENTRY,
        event_type: event,
        action_type: action,
        text: String::new(),
        spell_id: 0,
        initial_min_ms: 0,
        initial_max_ms: 0,
        repeat_min_ms: 0,
        repeat_max_ms: 0,
        source_rule_id: rule_id,
        action_order: order,
        creature_guid: 0,
        chance_pct: chance,
        allowed_phase_mask: phases,
        source_flags: 0,
        repeat_policy: repeat,
        event_param_1: event_params[0],
        event_param_2: event_params[1],
        event_param_3: event_params[2],
        event_param_4: event_params[3],
        event_param_5: event_params[4],
        event_param_6: event_params[5],
        action_param_1: action_params[0],
        action_param_2: action_params[1],
        action_param_3: action_params[2],
        target_policy: TARGET_CURRENT,
        cast_options: 0,
    }
}

fn world(now_micros: u64) -> Scenario {
    Scenario::new(now_micros)
        .creature(CREATURE, point(0.0))
        .entry(CREATURE, ENTRY)
        .player(TARGET, point(2.0))
        .at_war(BEASTS, ALLIANCE)
}

fn native_definition(subject: EventAiSubject, mut rules: Vec<EventAiRule>) -> EventAiDefinition {
    rules.sort_by_key(|rule| rule.source_rule_id);
    EventAiDefinition {
        subject,
        revision: normalized_revision(subject, &rules),
        rules,
    }
}

fn aggro_rule(source_rule_id: u64, instructions: Vec<CreatureInstruction>) -> EventAiRule {
    EventAiRule {
        source_rule_id,
        event: EventCondition::OnAggro,
        chance_pct: 100,
        allowed_phases: PhaseSet { bits: u32::MAX },
        recurrence: RecurrencePolicy::Once,
        selection: InstructionSelection::All,
        execution: ExecutionPolicy::Ordinary,
        posture: PostureAdmission::Any,
        instructions,
    }
}

fn say(broadcast_id: u32) -> CreatureInstruction {
    CreatureInstruction::Speak(SpeakInstruction {
        mode: SpeechMode::Say,
        broadcast_ids: vec![broadcast_id],
        legacy_text: String::new(),
        target: InstructionTarget::SelfActor,
    })
}

fn native_rule(
    source_rule_id: u64,
    event: EventCondition,
    recurrence: RecurrencePolicy,
    allowed_phases: u32,
    instructions: Vec<CreatureInstruction>,
) -> EventAiRule {
    EventAiRule {
        source_rule_id,
        event,
        chance_pct: 100,
        allowed_phases: PhaseSet {
            bits: allowed_phases,
        },
        recurrence,
        selection: InstructionSelection::All,
        execution: ExecutionPolicy::Ordinary,
        posture: PostureAdmission::Any,
        instructions,
    }
}

#[test]
fn native_rule_runs_more_than_three_instructions_in_order() {
    let definition = native_definition(
        EventAiSubject::Entry(ENTRY),
        vec![aggro_rule(10, vec![say(1), say(2), say(3), say(4)])],
    );
    let mut scenario = world(0)
        .eventai_native_definition(definition)
        .eventai_broadcast(1, "one", 0)
        .eventai_broadcast(2, "two", 0)
        .eventai_broadcast(3, "three", 0)
        .eventai_broadcast(4, "four", 0);

    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);

    assert_eq!(
        scenario.eventai_speech(),
        vec![
            (CREATURE, 0, "one".to_string()),
            (CREATURE, 0, "two".to_string()),
            (CREATURE, 0, "three".to_string()),
            (CREATURE, 0, "four".to_string()),
        ]
    );
}

#[test]
fn friendly_cycle_events_wait_their_authored_initial_window() {
    let friend = CREATURE + 20;
    let definition = native_definition(
        EventAiSubject::Entry(ENTRY),
        vec![native_rule(
            11,
            EventCondition::FriendlyHealthDeficit(FriendlyHealthDeficitCondition {
                missing_health: 10,
                radius_yd: 8,
                percent: false,
            }),
            RecurrencePolicy::Repeat(TimeWindow {
                min_ms: 1_000,
                max_ms: 1_000,
            }),
            u32::MAX,
            vec![say(11)],
        )],
    );
    let mut scenario = world(0)
        .attacking(CREATURE, TARGET)
        .creature(friend, point(3.0))
        .entry(friend, ENTRY + 1)
        .hurt(friend, 50)
        .attacking(friend, TARGET)
        .eventai_broadcast(11, "ready", 0)
        .eventai_native_definition(definition);

    fire(&mut scenario);
    scenario.advance_clock(999_000);
    fire(&mut scenario);
    assert!(scenario.eventai_speech().is_empty());

    scenario.advance_clock(1_000);
    fire(&mut scenario);

    assert_eq!(
        scenario.eventai_speech(),
        vec![(CREATURE, 0, "ready".to_string())]
    );
}

#[test]
fn phase_denial_pauses_an_authored_timer() {
    let definition = native_definition(
        EventAiSubject::Entry(ENTRY),
        vec![native_rule(
            12,
            EventCondition::TimedGeneric(TimeWindow {
                min_ms: 1_000,
                max_ms: 1_000,
            }),
            RecurrencePolicy::Repeat(TimeWindow {
                min_ms: 1_000,
                max_ms: 1_000,
            }),
            1 << 1,
            vec![say(12)],
        )],
    );
    let mut scenario = world(0)
        .awake([CREATURE])
        .eventai_broadcast(12, "resumed", 0)
        .eventai_native_definition(definition);

    fire(&mut scenario);
    for _ in 0..4 {
        scenario.advance_clock(500_000);
        fire(&mut scenario);
    }
    EventAiWorld::set_eventai_phase(&mut scenario, CREATURE, 1);
    fire(&mut scenario);
    scenario.advance_clock(999_000);
    fire(&mut scenario);
    assert!(scenario.eventai_speech().is_empty());

    scenario.advance_clock(1_000);
    fire(&mut scenario);

    assert_eq!(
        scenario.eventai_speech(),
        vec![(CREATURE, 0, "resumed".to_string())]
    );
}

fn repeating_script(event: EventCondition, phases: u32) -> EventAiDefinition {
    let mut rule = native_rule(
        12,
        event,
        RecurrencePolicy::Repeat(TimeWindow {
            min_ms: 1_000,
            max_ms: 1_000,
        }),
        phases,
        vec![say(12)],
    );
    rule.selection = InstructionSelection::CommandLists(CommandLists {
        ends: vec![1],
        abort_on_failure: vec![],
        random: false,
    });
    rule.execution = ExecutionPolicy::ScriptEvent(ScriptEventPolicy {
        not_casting: false,
        check_result: false,
        predicate: EventPredicate::Always,
    });
    native_definition(EventAiSubject::Entry(ENTRY), vec![rule])
}

#[test]
fn an_excluded_phase_allows_the_last_update_to_expire_a_repeat_timer() {
    let timer = EventCondition::TimedOutOfCombat(TimeWindow {
        min_ms: 0,
        max_ms: 0,
    });
    let mut scenario = world(0)
        .awake([CREATURE])
        .eventai_broadcast(12, "tick", 0)
        .eventai_native_definition(repeating_script(timer, 1));

    fire(&mut scenario);
    assert_eq!(scenario.eventai_speech().len(), 1);
    scenario.advance_clock(750_000);
    fire(&mut scenario);

    EventAiWorld::set_eventai_phase(&mut scenario, CREATURE, 1);
    scenario.advance_clock(249_000);
    fire(&mut scenario);
    assert_eq!(
        scenario
            .eventai_state(CREATURE, 12)
            .unwrap()
            .next_eligible_ms,
        1_249
    );
    scenario.advance_clock(250_000);
    fire(&mut scenario);
    assert_eq!(scenario.eventai_speech().len(), 1);

    EventAiWorld::set_eventai_phase(&mut scenario, CREATURE, 0);
    fire(&mut scenario);
    assert_eq!(scenario.eventai_speech().len(), 2);
}

#[test]
fn a_spell_hit_cooldown_pauses_on_cycles_without_a_hit() {
    let hit = EventCondition::OnSpellHit(SpellEventCondition {
        spell_id: 0,
        school_mask: 0,
    });
    let mut scenario = world(0)
        .awake([CREATURE])
        .eventai_broadcast(12, "hit", 0)
        .eventai_native_definition(repeating_script(hit, 1));
    let dispatch = |scenario: &mut Scenario| {
        let context =
            EventContext::empty(EventKind::OnSpellHit, CREATURE, scenario.eventai_now_ms());
        evaluate(scenario, EventAiRequest::Edge(context));
    };
    dispatch(&mut scenario);
    EventAiWorld::set_eventai_phase(&mut scenario, CREATURE, 1);
    for _ in 0..2 {
        scenario.advance_clock(500_000);
        fire(&mut scenario);
    }
    EventAiWorld::set_eventai_phase(&mut scenario, CREATURE, 0);
    dispatch(&mut scenario);
    assert_eq!(scenario.eventai_speech().len(), 1);
    scenario.advance_clock(1_000_000);
    fire(&mut scenario);
    dispatch(&mut scenario);
    assert_eq!(scenario.eventai_speech().len(), 2);
}

#[test]
fn a_friendly_script_checks_immediately_then_waits_for_its_repeat_delay() {
    let friend = CREATURE + 20;
    let event = EventCondition::FriendlyHealthDeficit(FriendlyHealthDeficitCondition {
        missing_health: 10,
        radius_yd: 8,
        percent: false,
    });
    let mut scenario = world(0)
        .attacking(CREATURE, TARGET)
        .creature(friend, point(3.0))
        .entry(friend, ENTRY + 1)
        .hurt(friend, 50)
        .attacking(friend, TARGET)
        .eventai_broadcast(12, "heal", 0)
        .eventai_native_definition(repeating_script(event, u32::MAX));

    fire(&mut scenario);
    assert_eq!(scenario.eventai_speech().len(), 1);
    scenario.advance_clock(999_000);
    fire(&mut scenario);
    assert_eq!(scenario.eventai_speech().len(), 1);
    scenario.advance_clock(1_000);
    fire(&mut scenario);
    assert_eq!(scenario.eventai_speech().len(), 2);
}

#[test]
fn generic_timer_state_survives_an_engagement_reset() {
    let definition = native_definition(
        EventAiSubject::Entry(ENTRY),
        vec![native_rule(
            13,
            EventCondition::TimedGeneric(TimeWindow {
                min_ms: 1_000,
                max_ms: 1_000,
            }),
            RecurrencePolicy::Repeat(TimeWindow {
                min_ms: 1_000,
                max_ms: 1_000,
            }),
            u32::MAX,
            vec![say(13)],
        )],
    );
    let mut scenario = world(0)
        .awake([CREATURE])
        .eventai_broadcast(13, "generic", 0)
        .eventai_native_definition(definition);

    fire(&mut scenario);
    let before = scenario.eventai_state(CREATURE, 13).unwrap();
    EngageSink::leave_combat(&mut scenario, CREATURE);
    let after = scenario.eventai_state(CREATURE, 13).unwrap();

    assert_eq!(after.next_eligible_ms, before.next_eligible_ms);
    assert_eq!(after.engagement_id, before.engagement_id + 1);
    scenario.advance_clock(1_000_000);
    fire(&mut scenario);
    assert_eq!(
        scenario.eventai_speech(),
        vec![(CREATURE, 0, "generic".to_string())]
    );
}

#[test]
fn repeat_on_event_rearms_target_not_reachable_without_a_timer() {
    let definition = native_definition(
        EventAiSubject::Entry(ENTRY),
        vec![native_rule(
            14,
            EventCondition::TargetNotReachable,
            RecurrencePolicy::RepeatOnEvent,
            u32::MAX,
            vec![say(14)],
        )],
    );
    let mut scenario = world(0)
        .eventai_broadcast(14, "blocked", 0)
        .eventai_native_definition(definition);
    let context = EventContext {
        current_target_guid: Some(TARGET),
        engaged: true,
        ..EventContext::empty(EventKind::TargetNotReachable, CREATURE, 0)
    };

    evaluate(&mut scenario, EventAiRequest::Edge(context));
    evaluate(&mut scenario, EventAiRequest::Edge(context));

    assert_eq!(
        scenario.eventai_speech(),
        vec![
            (CREATURE, 0, "blocked".to_string()),
            (CREATURE, 0, "blocked".to_string()),
        ]
    );
}

#[test]
fn changed_definition_cleans_only_the_next_visited_creature_without_edge_replay() {
    let other = CREATURE + 10;
    let old = native_definition(
        EventAiSubject::Entry(ENTRY),
        vec![aggro_rule(
            20,
            vec![
                say(5),
                CreatureInstruction::SetPhase(SetPhaseInstruction { phase: 3 }),
                CreatureInstruction::SetRangedPosture(RangedPostureInstruction {
                    distance_yd: 18,
                    angle_degrees: 0,
                }),
            ],
        )],
    );
    let mut scenario = world(0)
        .creature(other, point(1.0))
        .entry(other, ENTRY)
        .eventai_broadcast(5, "committed", 0)
        .eventai_broadcast(6, "new edge", 0)
        .eventai_native_definition(old.clone());
    let old_effective_revision = scenario.eventai_definition(CREATURE).revision;
    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);
    EngageSink::engage(&mut scenario, other, TARGET, Pull::Noticed);
    scenario
        .fights
        .borrow_mut()
        .retain(|fight| fight.attacker == CREATURE);
    let unchanged_rule_state = scenario.eventai_state(other, 20).unwrap();
    let unchanged_creature_state = scenario.eventai_creature_state(other);
    let stable_rule_state = scenario.eventai_state(CREATURE, 20).unwrap();

    fire(&mut scenario);
    assert_eq!(
        scenario.eventai_state(CREATURE, 20),
        Some(stable_rule_state)
    );
    assert_eq!(
        scenario
            .eventai_creature_state(CREATURE)
            .definition_revision,
        old_effective_revision
    );

    let changed = native_definition(
        EventAiSubject::Entry(ENTRY),
        vec![aggro_rule(20, vec![say(6)])],
    );
    assert_ne!(old.revision, changed.revision);
    scenario.replace_eventai_definition(changed.clone());
    let changed_effective_revision = scenario.eventai_definition(CREATURE).revision;
    let speech_before_visit = scenario.eventai_speech();

    fire(&mut scenario);

    let visited = scenario.eventai_creature_state(CREATURE);
    assert_eq!(visited.definition_revision, changed_effective_revision);
    assert_eq!(visited.phase, 0);
    assert!(!visited.ranged_posture_active);
    assert!(scenario.eventai_state(CREATURE, 20).is_none());
    assert_eq!(scenario.eventai_speech(), speech_before_visit);
    assert_eq!(
        scenario.eventai_state(other, 20),
        Some(unchanged_rule_state)
    );
    assert_eq!(
        scenario.eventai_creature_state(other),
        unchanged_creature_state
    );
}

#[test]
fn first_native_visit_cleans_reversible_legacy_state_without_a_definition() {
    let mut scenario = world(0);
    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);
    scenario.eventai_creature_state.borrow_mut().insert(
        CREATURE,
        CreatureState {
            phase: 4,
            ranged_distance: 18.0,
            ranged_angle: 1.0,
            ranged_posture_active: true,
            ..CreatureState::default()
        },
    );
    scenario.eventai_rule_state.borrow_mut().insert(
        CREATURE,
        HashMap::from([(
            99,
            RuleState {
                next_eligible_ms: 5_000,
                consumed: true,
                lifecycle_id: 1,
                engagement_id: 1,
                invocation_seed: 0,
                invocation_started: false,
                executing: false,
                invocation_branch: 0,
                paused_at_ms: 0,
            },
        )]),
    );

    fire(&mut scenario);

    let state = scenario.eventai_creature_state(CREATURE);
    assert_eq!(state.phase, 0);
    assert!(!state.ranged_posture_active);
    assert_eq!(state.ranged_distance, 0.0);
    assert_eq!(state.ranged_angle, 0.0);
    assert!(scenario.eventai_state(CREATURE, 99).is_none());
}

#[test]
fn entry_and_guid_definitions_compose_in_source_order() {
    let entry = native_definition(
        EventAiSubject::Entry(ENTRY),
        vec![aggro_rule(40, vec![say(8)])],
    );
    let guid = native_definition(
        EventAiSubject::Guid(CREATURE),
        vec![aggro_rule(30, vec![say(7)])],
    );
    let mut scenario = world(0)
        .eventai_broadcast(7, "guid", 0)
        .eventai_broadcast(8, "entry", 0)
        .eventai_native_definition(entry)
        .eventai_native_definition(guid);

    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);

    assert_eq!(
        scenario.eventai_speech(),
        vec![
            (CREATURE, 0, "guid".to_string()),
            (CREATURE, 0, "entry".to_string()),
        ]
    );
}

#[test]
fn zero_source_rule_uses_the_row_id() {
    let mut legacy = native_row(
        71,
        0,
        0,
        EVENT_ON_AGGRO,
        ACTION_SAY,
        0,
        0,
        REPEAT_ONCE,
        [0; 6],
        [0; 3],
    );
    legacy.text = "legacy".to_string();
    let mut scenario = world(1_000_000).eventai_row(legacy);

    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);

    assert_eq!(
        scenario.eventai_speech(),
        vec![(CREATURE, 0, "legacy".to_string())]
    );
    assert!(scenario.eventai_state(CREATURE, 71).unwrap().consumed);
}

#[test]
fn a_guid_subject_does_not_run_for_another_creature_of_the_same_entry() {
    let other = CREATURE + 10;
    let mut row = native_row(
        81,
        80,
        0,
        EVENT_ON_AGGRO,
        ACTION_SAY,
        100,
        1,
        REPEAT_ONCE,
        [0; 6],
        [8, 0, 0],
    );
    row.creature_entry = 0;
    row.creature_guid = CREATURE;
    let mut scenario = world(1_000_000)
        .creature(other, point(1.0))
        .entry(other, ENTRY)
        .eventai_broadcast(8, "guid only", 0)
        .eventai_row(row);

    EngageSink::engage(&mut scenario, other, TARGET, Pull::Noticed);
    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);

    assert_eq!(
        scenario.eventai_speech(),
        vec![(CREATURE, 0, "guid only".to_string())]
    );
}

#[test]
fn one_rule_rolls_once_and_runs_actions_in_authored_order() {
    let mut scenario = world(1_000_000)
        .eventai_broadcast(11, "first", 0)
        .eventai_broadcast(12, "second", 1)
        .eventai_row(native_row(
            102,
            100,
            2,
            EVENT_ON_AGGRO,
            ACTION_YELL,
            50,
            1,
            REPEAT_ONCE,
            [0; 6],
            [12, 0, 0],
        ))
        .eventai_row(native_row(
            101,
            100,
            1,
            EVENT_ON_AGGRO,
            ACTION_SAY,
            50,
            1,
            REPEAT_ONCE,
            [0; 6],
            [11, 0, 0],
        ))
        .rolls([49]);

    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);

    assert_eq!(
        scenario.eventai_speech(),
        vec![
            (CREATURE, 0, "first".to_string()),
            (CREATURE, 1, "second".to_string()),
        ]
    );
}

#[test]
fn a_phase_change_gates_the_next_rule_in_the_same_dispatch() {
    let mut scenario = world(1_000_000)
        .eventai_broadcast(20, "phase one", 0)
        .eventai_row(native_row(
            201,
            200,
            0,
            EVENT_ON_AGGRO,
            ACTION_SET_PHASE,
            100,
            1,
            REPEAT_ONCE,
            [0; 6],
            [1, 0, 0],
        ))
        .eventai_row(native_row(
            211,
            210,
            0,
            EVENT_ON_AGGRO,
            ACTION_SAY,
            100,
            1 << 1,
            REPEAT_ONCE,
            [0; 6],
            [20, 0, 0],
        ));

    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);

    assert_eq!(scenario.eventai_speech().len(), 1);
    assert_eq!(scenario.eventai_creature_state(CREATURE).phase, 1);
}

#[test]
fn a_chance_miss_consumes_the_timed_opportunity() {
    let rule_id = 300;
    let mut scenario = world(0)
        .attacking(CREATURE, TARGET)
        .eventai_broadcast(30, "tick", 0)
        .eventai_row(native_row(
            301,
            rule_id,
            0,
            EVENT_TIMED_IN_COMBAT,
            ACTION_SAY,
            50,
            1,
            REPEAT,
            [0, 0, 1_000, 1_000, 0, 0],
            [30, 0, 0],
        ))
        .rolls([50]);

    fire(&mut scenario);
    fire(&mut scenario);
    scenario.advance_clock(500_000);
    fire(&mut scenario);

    assert!(scenario.eventai_speech().is_empty());
    assert_eq!(
        scenario
            .eventai_state(CREATURE, rule_id)
            .unwrap()
            .next_eligible_ms,
        1_000
    );
}

#[test]
fn timing_windows_include_the_fixed_minimum_and_maximum() {
    let mut scenario = world(1_000_000)
        .attacking(CREATURE, TARGET)
        .eventai_row(native_row(
            401,
            400,
            0,
            EVENT_TIMED_IN_COMBAT,
            ACTION_CAST,
            100,
            1,
            REPEAT,
            [250, 250, 1_000, 1_000, 0, 0],
            [40, 0, 0],
        ))
        .eventai_row(native_row(
            411,
            410,
            0,
            EVENT_TIMED_IN_COMBAT,
            ACTION_CAST,
            100,
            1,
            REPEAT,
            [100, 101, 1_000, 1_000, 0, 0],
            [41, 0, 0],
        ))
        .eventai_row(native_row(
            421,
            420,
            0,
            EVENT_TIMED_IN_COMBAT,
            ACTION_CAST,
            100,
            1,
            REPEAT,
            [100, 101, 1_000, 1_000, 0, 0],
            [42, 0, 0],
        ))
        .rolls([0, 1]);

    fire(&mut scenario);

    assert_eq!(
        scenario
            .eventai_state(CREATURE, 400)
            .unwrap()
            .next_eligible_ms,
        1_250
    );
    assert_eq!(
        scenario
            .eventai_state(CREATURE, 410)
            .unwrap()
            .next_eligible_ms,
        1_100
    );
    assert_eq!(
        scenario
            .eventai_state(CREATURE, 420)
            .unwrap()
            .next_eligible_ms,
        1_101
    );
}

#[test]
fn direct_aggro_text_runs_once() {
    let mut scenario = world(1_000_000)
        .eventai_broadcast(50, "only once", 0)
        .eventai_row(native_row(
            501,
            500,
            0,
            EVENT_ON_AGGRO,
            ACTION_SAY,
            100,
            1,
            REPEAT_ONCE,
            [0; 6],
            [50, 0, 0],
        ));

    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);
    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);

    assert_eq!(scenario.eventai_speech().len(), 1);
}

#[test]
fn assisted_aggro_suppresses_text_but_keeps_non_text_actions() {
    let mut scenario = world(1_000_000)
        .eventai_broadcast(60, "quiet", 0)
        .eventai_row(native_row(
            601,
            600,
            0,
            EVENT_ON_AGGRO,
            ACTION_SAY,
            100,
            1,
            REPEAT_ONCE,
            [0; 6],
            [60, 0, 0],
        ))
        .eventai_row(native_row(
            602,
            600,
            1,
            EVENT_ON_AGGRO,
            ACTION_CAST,
            100,
            1,
            REPEAT_ONCE,
            [0; 6],
            [61, 0, 0],
        ));

    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Assisted);

    assert!(scenario.eventai_speech().is_empty());
    assert_eq!(scenario.casts(), vec![(CREATURE, 61, TARGET)]);
}

#[test]
fn a_combat_action_retries_only_when_its_first_cast_is_refused() {
    let mut cast = native_row(
        611,
        610,
        0,
        EVENT_ON_AGGRO,
        ACTION_CAST,
        100,
        1,
        REPEAT_ONCE,
        [0; 6],
        [62, 0, 0],
    );
    cast.source_flags = SOURCE_FLAG_COMBAT_ACTION;
    let mut say = native_row(
        612,
        610,
        1,
        EVENT_ON_AGGRO,
        ACTION_SAY,
        100,
        1,
        REPEAT_ONCE,
        [0; 6],
        [63, 0, 0],
    );
    say.source_flags = SOURCE_FLAG_COMBAT_ACTION;
    let mut scenario = world(1_000_000)
        .eventai_broadcast(63, "after cast", 0)
        .eventai_row(cast)
        .eventai_row(say)
        .not_ready(62);

    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);
    assert!(scenario.casts().is_empty());
    assert!(scenario.eventai_speech().is_empty());
    assert!(scenario
        .eventai_state(CREATURE, 610)
        .is_some_and(|state| state.invocation_started && !state.consumed));

    scenario.not_ready.borrow_mut().remove(&62);
    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);

    assert_eq!(scenario.casts(), vec![(CREATURE, 62, TARGET)]);
    assert_eq!(scenario.eventai_speech().len(), 1);
    assert!(scenario.eventai_state(CREATURE, 610).unwrap().consumed);
}

#[test]
fn a_later_refused_cast_does_not_hold_a_combat_action_open() {
    let mut say = native_row(
        621,
        620,
        0,
        EVENT_ON_AGGRO,
        ACTION_SAY,
        100,
        1,
        REPEAT_ONCE,
        [0; 6],
        [64, 0, 0],
    );
    say.source_flags = SOURCE_FLAG_COMBAT_ACTION;
    let mut cast = native_row(
        622,
        620,
        1,
        EVENT_ON_AGGRO,
        ACTION_CAST,
        100,
        1,
        REPEAT_ONCE,
        [0; 6],
        [65, 0, 0],
    );
    cast.source_flags = SOURCE_FLAG_COMBAT_ACTION;
    let mut scenario = world(1_000_000)
        .eventai_broadcast(64, "first action", 0)
        .eventai_row(say)
        .eventai_row(cast)
        .not_ready(65);

    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);

    assert_eq!(scenario.eventai_speech().len(), 1);
    assert!(scenario.casts().is_empty());
    assert!(scenario.eventai_state(CREATURE, 620).unwrap().consumed);
}

#[test]
fn timed_casts_rearm_from_the_fire_time() {
    let rule_id = 700;
    let mut scenario = world(0).attacking(CREATURE, TARGET).eventai_row(native_row(
        701,
        rule_id,
        0,
        EVENT_TIMED_IN_COMBAT,
        ACTION_CAST,
        100,
        1,
        REPEAT,
        [500, 500, 1_000, 1_000, 0, 0],
        [70, 0, 0],
    ));

    fire(&mut scenario);
    scenario.advance_clock(500_000);
    fire(&mut scenario);
    scenario.advance_clock(500_000);
    fire(&mut scenario);
    scenario.advance_clock(500_000);
    fire(&mut scenario);

    assert_eq!(
        scenario.casts(),
        vec![(CREATURE, 70, TARGET), (CREATURE, 70, TARGET)]
    );
    assert_eq!(
        scenario
            .eventai_state(CREATURE, rule_id)
            .unwrap()
            .next_eligible_ms,
        2_500
    );
}

#[test]
fn a_removed_rule_is_reaped_for_the_creature_evaluated_next() {
    let mut scenario = world(0).attacking(CREATURE, TARGET).eventai_row(native_row(
        801,
        800,
        0,
        EVENT_TIMED_IN_COMBAT,
        ACTION_CAST,
        100,
        1,
        REPEAT,
        [500, 500, 500, 500, 0, 0],
        [80, 0, 0],
    ));
    fire(&mut scenario);
    assert!(scenario.eventai_state(CREATURE, 800).is_some());

    scenario.remove_eventai_rule(800);
    fire(&mut scenario);
    assert!(scenario.eventai_state(CREATURE, 800).is_none());
}

#[test]
fn rule_state_cleanup_does_not_scan_other_creatures() {
    let other = CREATURE + 10;
    let mut scenario = world(0)
        .creature(other, point(1.0))
        .entry(other, ENTRY)
        .attacking(CREATURE, TARGET)
        .attacking(other, TARGET)
        .eventai_row(native_row(
            811,
            810,
            0,
            EVENT_TIMED_IN_COMBAT,
            ACTION_CAST,
            100,
            1,
            REPEAT,
            [500, 500, 500, 500, 0, 0],
            [81, 0, 0],
        ));
    fire(&mut scenario);
    assert!(scenario.eventai_state(CREATURE, 810).is_some());
    assert!(scenario.eventai_state(other, 810).is_some());

    scenario.remove_eventai_rule(810);
    eventai::evaluate(
        &mut scenario,
        EventAiRequest::Edge(EventContext {
            invoker_guid: Some(TARGET),
            beneficiary_guid: Some(TARGET),
            current_target_guid: Some(TARGET),
            engaged: true,
            ..EventContext::empty(EventKind::OnAggro, CREATURE, 0)
        }),
    );

    assert!(scenario.eventai_state(CREATURE, 810).is_none());
    assert!(scenario.eventai_state(other, 810).is_some());
}

#[test]
fn inconsistent_group_metadata_fails_closed_with_a_diagnostic() {
    let mut second = native_row(
        902,
        900,
        1,
        EVENT_ON_AGGRO,
        ACTION_CAST,
        100,
        1,
        REPEAT_ONCE,
        [0; 6],
        [90, 0, 0],
    );
    second.chance_pct = 99;
    let mut scenario = world(0)
        .eventai_row(native_row(
            901,
            900,
            0,
            EVENT_ON_AGGRO,
            ACTION_CAST,
            100,
            1,
            REPEAT_ONCE,
            [0; 6],
            [90, 0, 0],
        ))
        .eventai_row(second);

    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);

    assert!(scenario.casts().is_empty());
    assert_eq!(
        scenario.eventai_diagnostics()[0].kind,
        DiagnosticKind::InconsistentRule
    );
}

#[test]
fn a_missing_summon_is_refused_without_an_unsupported_action_diagnostic() {
    let mut scenario = world(0).eventai_row(native_row(
        911,
        910,
        0,
        EVENT_ON_AGGRO,
        ACTION_SUMMON,
        100,
        1,
        REPEAT_ONCE,
        [0; 6],
        [1, 0, 0],
    ));

    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);

    assert!(scenario.eventai_state(CREATURE, 910).is_some());
    assert!(scenario.eventai_diagnostics().is_empty());
}

#[test]
fn an_ordinary_refused_cast_spends_its_repeat_opportunity() {
    let rule_id = 920;
    let mut scenario = world(0)
        .attacking(CREATURE, TARGET)
        .eventai_row(native_row(
            921,
            rule_id,
            0,
            EVENT_TIMED_IN_COMBAT,
            ACTION_CAST,
            100,
            1,
            REPEAT,
            [0, 0, 30_000, 30_000, 0, 0],
            [92, 0, 0],
        ))
        .not_ready(92);

    fire(&mut scenario);
    fire(&mut scenario);

    assert!(scenario.casts().is_empty());
    assert_eq!(
        scenario
            .eventai_state(CREATURE, rule_id)
            .unwrap()
            .next_eligible_ms,
        30_000
    );
}

#[test]
fn a_fresh_engagement_rearms_the_rules_the_last_fight_spent() {
    let aggro_rule = 930;
    let timed_rule = 940;
    let mut scenario = world(0)
        .attacking(CREATURE, TARGET)
        .eventai_broadcast(93, "again", 0)
        .eventai_row(native_row(
            931,
            aggro_rule,
            0,
            EVENT_ON_AGGRO,
            ACTION_SAY,
            100,
            1,
            REPEAT_ONCE,
            [0; 6],
            [93, 0, 0],
        ))
        .eventai_row(native_row(
            941,
            timed_rule,
            0,
            EVENT_TIMED_IN_COMBAT,
            ACTION_CAST,
            100,
            1,
            REPEAT,
            [2_000, 2_000, 5_000, 5_000, 0, 0],
            [94, 0, 0],
        ));

    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);
    fire(&mut scenario);
    assert_eq!(scenario.eventai_speech().len(), 1);
    assert_eq!(
        scenario
            .eventai_state(CREATURE, timed_rule)
            .unwrap()
            .next_eligible_ms,
        2_000
    );

    scenario.advance_clock(3_000_000);
    EngageSink::leave_combat(&mut scenario, CREATURE);
    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);
    fire(&mut scenario);

    assert_eq!(scenario.eventai_speech().len(), 2);
    assert_eq!(
        scenario
            .eventai_state(CREATURE, timed_rule)
            .unwrap()
            .next_eligible_ms,
        5_000
    );
}

#[test]
fn speech_plays_the_chosen_broadcast_sound_and_keeps_silent_defaults() {
    let definition = native_definition(
        EventAiSubject::Entry(ENTRY),
        vec![aggro_rule(10, vec![say(1), say(2)])],
    );
    let mut scenario = world(0)
        .eventai_native_definition(definition)
        .eventai_broadcast(1, "First line", 1)
        .eventai_broadcast(2, "Second line", 1);
    scenario.eventai_text_sounds.borrow_mut().insert(1, 5780);

    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);

    assert_eq!(*scenario.eventai_sounds.borrow(), vec![(CREATURE, 5780, 1)]);
    assert_eq!(scenario.eventai_speech().len(), 2);
}

#[test]
fn meeting_stone_queues_the_provided_player_only() {
    let definition = native_definition(
        EventAiSubject::Entry(ENTRY),
        vec![aggro_rule(
            10,
            vec![
                CreatureInstruction::MeetingStone(MeetingStoneInstruction {
                    area: 1581,
                    target: InstructionTarget::ProvidedTarget,
                }),
                CreatureInstruction::MeetingStone(MeetingStoneInstruction {
                    area: 719,
                    target: InstructionTarget::SelfActor,
                }),
            ],
        )],
    );
    let mut scenario = world(0).eventai_native_definition(definition);
    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);
    assert_eq!(scenario.script_stones, [(TARGET, 1581)]);
}

#[test]
fn direct_script_changes_route_items_to_players_and_cooldowns_to_the_source() {
    use relay::{ScriptChange, ScriptItem};
    let remove = ScriptChange::RemoveItem(ScriptItem {
        entry: 7586,
        count: 2,
    });
    let add = ScriptChange::AddCooldown(relay::ScriptCooldown {
        spell: 42,
        duration_ms: 8000,
    });
    let clear = ScriptChange::RemoveCooldown(0);
    let event = ScriptChange::GameEvent(relay::ScriptGameEvent {
        entry: 7,
        start: true,
        overwrite: false,
    });
    let step =
        |change, target| CreatureInstruction::Change(ScriptChangeInstruction { change, target });
    let definition = native_definition(
        EventAiSubject::Entry(ENTRY),
        vec![aggro_rule(
            10,
            vec![
                step(remove, InstructionTarget::ProvidedTarget),
                step(add, InstructionTarget::SelfActor),
                step(clear, InstructionTarget::ProvidedTarget),
                step(event, InstructionTarget::SelfActor),
                step(remove, InstructionTarget::SelfActor),
            ],
        )],
    );
    let mut scenario = world(0).eventai_native_definition(definition);
    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);
    assert_eq!(
        scenario.script_changes,
        [
            (TARGET, remove),
            (CREATURE, add),
            (TARGET, clear),
            (CREATURE, event)
        ]
    );
    assert!(scenario.eventai_running_events.borrow().contains(&7));
}

#[test]
fn create_item_only_grants_to_a_player() {
    let item = relay::ScriptItem {
        entry: 7586,
        count: 2,
    };
    let create = |target| CreatureInstruction::CreateItem(CreateItemInstruction { item, target });
    let definition = native_definition(
        EventAiSubject::Entry(ENTRY),
        vec![aggro_rule(
            10,
            vec![
                create(InstructionTarget::ProvidedTarget),
                create(InstructionTarget::SelfActor),
            ],
        )],
    );
    let mut scenario = world(0).eventai_native_definition(definition);
    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);
    assert_eq!(scenario.script_items, [(TARGET, item)]);
}

#[test]
fn aggro_sound_uses_the_creature_as_source_and_only_targets_players() {
    let play = |flags, target| {
        CreatureInstruction::PlaySound(PlaySoundInstruction {
            sound: ScriptSound {
                sound_id: 5780,
                flags,
            },
            target,
        })
    };
    let definition = native_definition(
        EventAiSubject::Entry(ENTRY),
        vec![aggro_rule(
            10,
            vec![
                play(2, InstructionTarget::ProvidedTarget),
                play(3, InstructionTarget::ProvidedTarget),
                play(1, InstructionTarget::SelfActor),
            ],
        )],
    );
    let mut scenario = world(0).eventai_native_definition(definition);
    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);
    assert_eq!(
        *scenario.script_sounds.borrow(),
        vec![
            (CREATURE, 5780, SoundPlayback::Distance(None)),
            (CREATURE, 5780, SoundPlayback::Distance(Some(TARGET))),
        ]
    );
}
