use super::*;
use crate::creatures::eventai::*;

const CREATURE: u64 = 8_101;
const TARGET: u64 = 8_102;
const FRIEND: u64 = 8_103;
const SECOND_TARGET: u64 = 8_104;
const ENTRY: u32 = 902;

fn point(x: f32) -> Point {
    Point { x, y: 0.0, z: 0.0 }
}

fn scope() -> TickScope {
    TickScope::CatchAll {
        dedicated: HashSet::new(),
        slice: crate::creatures::TickSlice::WHOLE,
    }
}

fn fire(scenario: &mut Scenario) {
    let tick = scenario.tick(true, scope());
    run_cycle(scenario, tick);
}

#[expect(
    clippy::too_many_arguments,
    reason = "test rows keep each authored value at the call site"
)]
fn row(
    id: u64,
    rule_id: u64,
    order: u8,
    event_type: u8,
    action_type: u8,
    repeat_policy: u8,
    event_params: [u32; 6],
    action_params: [u32; 3],
) -> CreatureAiEvent {
    CreatureAiEvent {
        id,
        creature_entry: ENTRY,
        event_type,
        action_type,
        text: String::new(),
        spell_id: 0,
        initial_min_ms: 0,
        initial_max_ms: 0,
        repeat_min_ms: 0,
        repeat_max_ms: 0,
        source_rule_id: rule_id,
        action_order: order,
        creature_guid: 0,
        chance_pct: 100,
        allowed_phase_mask: 1,
        source_flags: 0,
        repeat_policy,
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

fn world() -> Scenario {
    Scenario::new(0)
        .creature(CREATURE, point(0.0))
        .entry(CREATURE, ENTRY)
        .player(TARGET, point(3.0))
        .at_war(BEASTS, ALLIANCE)
        .attacking(CREATURE, TARGET)
}

fn condition_rule(source_rule_id: u64, event: EventCondition) -> EventAiRule {
    EventAiRule {
        source_rule_id,
        event,
        chance_pct: 100,
        allowed_phases: PhaseSet { bits: u32::MAX },
        recurrence: RecurrencePolicy::Once,
        selection: InstructionSelection::All,
        execution: ExecutionPolicy::Ordinary,
        posture: PostureAdmission::Any,
        instructions: Vec::new(),
    }
}

fn aggro_threat_definition(instructions: Vec<CreatureInstruction>) -> EventAiDefinition {
    let rule = EventAiRule {
        source_rule_id: 509_0000,
        event: EventCondition::OnAggro,
        chance_pct: 100,
        allowed_phases: PhaseSet { bits: u32::MAX },
        recurrence: RecurrencePolicy::Once,
        selection: InstructionSelection::All,
        execution: ExecutionPolicy::Ordinary,
        posture: PostureAdmission::Any,
        instructions,
    };
    let subject = EventAiSubject::Entry(ENTRY);
    EventAiDefinition {
        subject,
        revision: normalized_revision(subject, std::slice::from_ref(&rule)),
        rules: vec![rule],
    }
}

fn dispatch_aggro(scenario: &mut Scenario, current_target_guid: Option<u64>) {
    evaluate(
        scenario,
        EventAiRequest::Edge(EventContext {
            current_target_guid,
            engaged: true,
            ..EventContext::empty(EventKind::OnAggro, CREATURE, 0)
        }),
    );
}

fn turning_world(turn: TurnTo) -> Scenario {
    world().eventai_native_definition(aggro_threat_definition(vec![CreatureInstruction::TurnTo(
        turn,
    )]))
}

#[test]
fn a_turn_faces_the_invoker_once_or_finds_the_nearest_living_player() {
    let mut scenario =
        turning_world(TurnTo::ProvidedTarget).player(SECOND_TARGET, p(0.0, -5.0, 0.0));
    evaluate(
        &mut scenario,
        EventAiRequest::Edge(EventContext {
            invoker_guid: Some(SECOND_TARGET),
            current_target_guid: Some(TARGET),
            engaged: true,
            ..EventContext::empty(EventKind::OnAggro, CREATURE, 0)
        }),
    );
    assert_eq!(
        scenario.at(CREATURE).orientation,
        3.0 * std::f32::consts::FRAC_PI_2
    );
    assert!(scenario.effects()[0].facing);
    assert!(scenario.movement_intent(CREATURE).is_none());

    let mut scenario = turning_world(TurnTo::NearestPlayer(20))
        .player(SECOND_TARGET, point(-2.0))
        .player(FRIEND, point(1.0))
        .corpse(FRIEND);
    dispatch_aggro(&mut scenario, None);
    assert_eq!(scenario.at(CREATURE).orientation, std::f32::consts::PI);

    let mut scenario = turning_world(TurnTo::NearestPlayer(1));
    dispatch_aggro(&mut scenario, None);
    assert!(scenario.effects().is_empty());
}

#[test]
fn only_an_explicit_orientation_interrupts_a_moving_creature() {
    let moving = |turn| turning_world(turn).flying(CREATURE, point(0.0), point(6.0), 0, 1000);
    let mut scenario = moving(TurnTo::ProvidedTarget);
    dispatch_aggro(&mut scenario, Some(TARGET));
    assert!(scenario.effects().is_empty());
    assert_eq!(scenario.legs.borrow()[0].dur_ms, 1000);

    let mut scenario = moving(TurnTo::OrientationBits(4.12791_f32.to_bits()));
    dispatch_aggro(&mut scenario, None);
    assert_eq!(scenario.at(CREATURE).orientation, 4.12791);
    assert!(scenario.effects()[0].facing);
    assert_eq!(scenario.legs.borrow()[0].dur_ms, 0);
}

#[test]
fn threat_scaling_distinguishes_the_supplied_unit_from_the_live_victim() {
    let definition = aggro_threat_definition(vec![
        CreatureInstruction::ScaleSelectedThreat(ScaleSelectedThreatInstruction {
            percent: -100,
            target: InstructionTarget::ProvidedTarget,
        }),
        CreatureInstruction::ScaleSelectedThreat(ScaleSelectedThreatInstruction {
            percent: -30,
            target: InstructionTarget::CurrentOpponent,
        }),
    ]);
    let mut scenario = world()
        .player(SECOND_TARGET, point(6.0))
        .threat(CREATURE, TARGET, 100)
        .threat(CREATURE, SECOND_TARGET, 200)
        .eventai_native_definition(definition);

    dispatch_aggro(&mut scenario, Some(SECOND_TARGET));

    assert_eq!(scenario.threat_value(CREATURE, TARGET), Some(70));
    assert_eq!(scenario.threat_value(CREATURE, SECOND_TARGET), Some(0));
}

#[test]
fn percent_threat_instructions_apply_in_source_order_and_keep_zero_rows() {
    let definition = aggro_threat_definition(vec![
        CreatureInstruction::ScaleSelectedThreat(ScaleSelectedThreatInstruction {
            percent: -50,
            target: InstructionTarget::CurrentOpponent,
        }),
        CreatureInstruction::ScaleSelectedThreat(ScaleSelectedThreatInstruction {
            percent: 50,
            target: InstructionTarget::CurrentOpponent,
        }),
    ]);
    let mut scenario = world()
        .threat(CREATURE, TARGET, 100)
        .eventai_native_definition(definition);

    dispatch_aggro(&mut scenario, Some(TARGET));

    assert_eq!(scenario.threat_value(CREATURE, TARGET), Some(75));

    let definition = aggro_threat_definition(vec![CreatureInstruction::ScaleAllThreat(
        ScaleAllThreatInstruction { percent: -100 },
    )]);
    let mut scenario = world()
        .threat(CREATURE, TARGET, 5)
        .threat(CREATURE, SECOND_TARGET, 100)
        .threat(FRIEND, TARGET, 20)
        .eventai_native_definition(definition);

    dispatch_aggro(&mut scenario, Some(TARGET));

    assert_eq!(scenario.threat_value(CREATURE, TARGET), Some(0));
    assert_eq!(scenario.threat_value(CREATURE, SECOND_TARGET), Some(0));
    assert_eq!(scenario.threat_value(FRIEND, TARGET), Some(20));
}

#[test]
fn script_event_delivers_both_fields_to_the_actor_with_the_supplied_invoker() {
    let definition =
        aggro_threat_definition(vec![
            parse_instruction("send-script-event:0:7166:provided").unwrap()
        ]);
    let mut scenario = world()
        .player(SECOND_TARGET, point(6.0))
        .eventai_native_definition(definition);
    dispatch_aggro(&mut scenario, Some(SECOND_TARGET));
    assert_eq!(
        scenario.script_events,
        [(
            CREATURE,
            Some(SECOND_TARGET),
            ScriptEventCondition { id: 0, data: 7166 }
        )]
    );
}

#[test]
fn aura_command_distinguishes_the_recipient_from_the_selected_caster() {
    let definition = aggro_threat_definition(vec![
        parse_instruction("add-aura:42:flags.14:provided").unwrap(),
        parse_instruction("add-aura:43:0:source.provided").unwrap(),
    ]);
    let mut scenario = world()
        .player(SECOND_TARGET, point(6.0))
        .eventai_native_definition(definition);
    dispatch_aggro(&mut scenario, Some(SECOND_TARGET));
    assert_eq!(
        scenario.script_auras,
        [(CREATURE, SECOND_TARGET, 14), (SECOND_TARGET, CREATURE, 0)]
    );
    assert!(scenario.eventai_has_aura(SECOND_TARGET, 43));
    assert!(scenario.eventai_has_aura(CREATURE, 42));
    assert!(!scenario.eventai_has_aura(SECOND_TARGET, 42));
}

#[test]
fn threat_below_minus_one_hundred_removes_only_the_selected_reference() {
    let definition = aggro_threat_definition(vec![
        CreatureInstruction::ScaleSelectedThreat(ScaleSelectedThreatInstruction {
            percent: -101,
            target: InstructionTarget::SecondThreat,
        }),
        CreatureInstruction::ScaleAllThreat(ScaleAllThreatInstruction { percent: 150 }),
    ]);
    let mut scenario = world()
        .player(SECOND_TARGET, point(6.0))
        .threat(CREATURE, TARGET, 100)
        .threat(CREATURE, SECOND_TARGET, 50)
        .eventai_native_definition(definition);
    dispatch_aggro(&mut scenario, Some(TARGET));
    assert_eq!(scenario.threat_value(CREATURE, SECOND_TARGET), None);
    assert_eq!(scenario.threat_value(CREATURE, TARGET), Some(250));
}

#[test]
fn absent_selected_threat_target_refuses_without_fallback() {
    let definition = aggro_threat_definition(vec![CreatureInstruction::ScaleSelectedThreat(
        ScaleSelectedThreatInstruction {
            percent: -50,
            target: InstructionTarget::Invoker,
        },
    )]);
    let mut scenario = world()
        .threat(CREATURE, TARGET, 100)
        .eventai_native_definition(definition);

    dispatch_aggro(&mut scenario, Some(TARGET));

    assert_eq!(scenario.threat_value(CREATURE, TARGET), Some(100));
}

#[test]
fn threat_scale_retargets_by_lowest_guid_but_preserves_a_taunt_lock() {
    let definition = aggro_threat_definition(vec![CreatureInstruction::ScaleSelectedThreat(
        ScaleSelectedThreatInstruction {
            percent: -50,
            target: InstructionTarget::CurrentOpponent,
        },
    )]);
    let higher_guid = SECOND_TARGET + 1;
    let mut scenario = world()
        .player(SECOND_TARGET, point(6.0))
        .player(higher_guid, point(9.0))
        .threat(CREATURE, TARGET, 100)
        .threat(CREATURE, SECOND_TARGET, 100)
        .threat(CREATURE, higher_guid, 100)
        .eventai_native_definition(definition);

    dispatch_aggro(&mut scenario, Some(TARGET));
    fire(&mut scenario);

    assert_eq!(scenario.threat_value(CREATURE, TARGET), Some(50));
    assert_eq!(scenario.victims(), vec![(CREATURE, SECOND_TARGET)]);

    let definition = aggro_threat_definition(vec![CreatureInstruction::ScaleSelectedThreat(
        ScaleSelectedThreatInstruction {
            percent: -50,
            target: InstructionTarget::CurrentOpponent,
        },
    )]);
    let mut scenario = world()
        .player(SECOND_TARGET, point(6.0))
        .threat(CREATURE, TARGET, 100)
        .threat(CREATURE, SECOND_TARGET, 100)
        .taunted(CREATURE, TARGET)
        .eventai_native_definition(definition);

    dispatch_aggro(&mut scenario, Some(TARGET));
    fire(&mut scenario);

    assert_eq!(scenario.victims(), vec![(CREATURE, TARGET)]);
}

#[test]
fn main_spell_metadata_reaches_the_authored_posture_seam() {
    let mut rule = condition_rule(
        509_0001,
        EventCondition::TimedGeneric(TimeWindow {
            min_ms: 0,
            max_ms: 0,
        }),
    );
    rule.instructions = vec![CreatureInstruction::Cast(CastInstruction {
        spell_id: 501,
        target: InstructionTarget::CurrentOpponent,
        interrupt_previous: false,
        start_mode: SpellStartMode::Direct,
        caster_role: SpellCasterRole::Actor,
        target_role: SpellTargetRole::Selected,
        aura_absent: false,
        character_only: false,
        target_must_be_casting: false,
        main_spell: true,
        distance_after_start: false,
    })];
    let subject = EventAiSubject::Entry(ENTRY);
    let definition = EventAiDefinition {
        subject,
        revision: normalized_revision(subject, std::slice::from_ref(&rule)),
        rules: vec![rule],
    };
    let scenario = world().eventai_native_definition(definition);

    assert_eq!(
        scenario.authored_combat(CREATURE),
        AuthoredCombat {
            casting: true,
            main_spell_posture: true,
        }
    );
}

#[test]
fn a_false_hp_condition_does_not_consume_a_roll_or_create_rule_state() {
    let mut scenario = world().eventai_row(row(
        509_0100,
        509_0100,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT,
        [0, 10, 1_000, 1_000, 0, 0],
        [100, 0, 0],
    ));

    fire(&mut scenario);

    assert!(scenario.casts().is_empty());
    assert!(scenario.eventai_state(CREATURE, 509_0100).is_none());
}

#[test]
fn out_of_combat_health_rules_still_run() {
    let health = |id, allow_out_of_combat, emote_id| {
        let mut rule = condition_rule(
            id,
            EventCondition::CreatureHealth(CreatureHealthCondition {
                min_pct: 0,
                max_pct: 50,
                allow_out_of_combat,
            }),
        );
        rule.instructions
            .push(CreatureInstruction::Emote(EmoteInstruction {
                emote_id,
                target: InstructionTarget::SelfActor,
            }));
        rule
    };
    let subject = EventAiSubject::Entry(ENTRY);
    let rules = vec![health(1, false, 7), health(2, true, 8)];
    let mut scenario = Scenario::new(0)
        .creature(CREATURE, point(0.0))
        .entry(CREATURE, ENTRY)
        .hurt(CREATURE, 50)
        .eventai_native_definition(EventAiDefinition {
            subject,
            revision: normalized_revision(subject, &rules),
            rules,
        });
    evaluate(
        &mut scenario,
        EventAiRequest::Cycle {
            scope: &scope(),
            active: &Awake::from_iter([CREATURE]),
        },
    );
    assert!(scenario.eventai_state(CREATURE, 1).is_none());
    assert!(scenario.eventai_state(CREATURE, 2).unwrap().consumed);
    assert_eq!(scenario.eventai_emotes(), vec![(CREATURE, 0, 8, CREATURE)]);
}

#[test]
fn an_idle_creature_is_quiet_until_its_first_timer() {
    let quiet_ms = |rules: Vec<EventAiRule>| {
        let subject = EventAiSubject::Entry(ENTRY);
        let revision = normalized_revision(subject, &rules);
        let definition = EventAiDefinition {
            subject,
            revision,
            rules,
        };
        let mut scenario = Scenario::new(0)
            .creature(CREATURE, point(0.0))
            .entry(CREATURE, ENTRY)
            .eventai_native_definition(definition);
        let request = EventAiRequest::Cycle {
            scope: &scope(),
            active: &Awake::from_iter([CREATURE]),
        };
        evaluate(&mut scenario, request);
        let (definition, state) = scenario.eventai_definition_and_state(CREATURE);
        let until = quiet_until(&scenario, CREATURE, &definition, state);
        until.saturating_sub(scenario.eventai_now_ms())
    };
    let timer = |id, ms| {
        let window = TimeWindow {
            min_ms: ms,
            max_ms: ms,
        };
        let mut rule = condition_rule(id, EventCondition::TimedOutOfCombat(window));
        rule.recurrence = RecurrencePolicy::Repeat(window);
        rule
    };
    let in_fights = condition_rule(3, EventCondition::TargetCasting);
    let healthy = EventCondition::CreatureHealth(CreatureHealthCondition {
        min_pct: 0,
        max_pct: 100,
        allow_out_of_combat: true,
    });
    let mut in_one_phase = timer(5, 9_000);
    in_one_phase.allowed_phases.bits = 1;

    let timers = vec![timer(1, 5_000), timer(2, 3_000), in_fights];
    assert_eq!(quiet_ms(timers), 3_000);
    let forever = quiet_ms(vec![condition_rule(4, healthy)]);
    assert!(forever > u64::from(u32::MAX), "a rule that ran once waits");
    assert_eq!(quiet_ms(vec![timer(1, 5_000), in_one_phase]), 0);
    let sight = condition_rule(6, EventCondition::OutOfCombatSightAny(20));
    assert_eq!(quiet_ms(vec![timer(1, 5_000), sight]), 0);
}

#[test]
fn inclusive_hp_endpoints_rearm_a_continuously_true_rule_after_its_cooldown() {
    let mut scenario = world()
        .hurt(CREATURE, 50)
        .eventai_broadcast(1, "at half", 0)
        .eventai_row(row(
            509_0101,
            509_0101,
            0,
            EVENT_CREATURE_HP,
            ACTION_SAY,
            REPEAT,
            [50, 50, 1_000, 1_000, 0, 0],
            [1, 0, 0],
        ));

    fire(&mut scenario);
    fire(&mut scenario);
    scenario.advance_clock(1_000_000);
    fire(&mut scenario);

    assert_eq!(scenario.eventai_speech().len(), 2);
}

#[test]
fn percentage_windows_compare_the_source_integer_percentage() {
    let mut scenario = world()
        .tweak(CREATURE, |creature| {
            creature.health = 50;
            creature.max_health = 99;
        })
        .eventai_row(row(
            509_01011,
            509_01011,
            0,
            EVENT_CREATURE_HP,
            ACTION_CAST,
            REPEAT_ONCE,
            [50, 50, 0, 0, 0, 0],
            [111, 0, 0],
        ));

    fire(&mut scenario);

    assert_eq!(scenario.casts(), vec![(CREATURE, 111, TARGET)]);
}

#[test]
fn range_adds_both_radii_and_excludes_the_outer_boundary() {
    // At three yards between centres the models are two yards apart.
    for (min, max, casts) in [(2, 3, true), (0, 2, false), (3, 4, false)] {
        let mut scenario = world().eventai_row(row(
            509_0102,
            509_0102,
            0,
            EVENT_TARGET_RANGE,
            ACTION_CAST,
            REPEAT_ONCE,
            [min, max, 0, 0, 0, 0],
            [102, 0, 0],
        ));

        fire(&mut scenario);

        assert_eq!(!scenario.casts().is_empty(), casts, "{min}..{max}");
    }
}

#[test]
fn the_cycle_polls_target_health_and_own_mana_but_skips_target_mana() {
    assert!(EventKind::TargetHp.runs_in_cycle());
    assert!(EventKind::CreaturePower.runs_in_cycle());
    assert!(!EventKind::TargetPower.runs_in_cycle());
}

#[test]
fn missing_imported_text_stays_silent_and_multiple_texts_roll_deterministically() {
    let mut scenario = world()
        .eventai_broadcast(7, "first", 0)
        .eventai_broadcast(8, "second", 0)
        .eventai_row(row(
            509_0125,
            509_0125,
            0,
            EVENT_CREATURE_HP,
            ACTION_SAY,
            REPEAT_ONCE,
            [0, 100, 0, 0, 0, 0],
            [999, 0, 0],
        ))
        .eventai_row(row(
            509_0126,
            509_0126,
            0,
            EVENT_CREATURE_HP,
            ACTION_SAY,
            REPEAT_ONCE,
            [0, 100, 0, 0, 0, 0],
            [7, 8, 0],
        ))
        .rolls([1]);

    fire(&mut scenario);

    assert_eq!(
        scenario.eventai_speech(),
        vec![(CREATURE, 0, "second".to_string())]
    );
}

#[test]
fn broadcast_text_emits_its_first_animation_emote_immediately() {
    let mut scenario = world()
        .eventai_broadcast_emote(9, "move", 0, 17)
        .eventai_row(row(
            509_0127,
            509_0127,
            0,
            EVENT_CREATURE_HP,
            ACTION_SAY,
            REPEAT_ONCE,
            [0, 100, 0, 0, 0, 0],
            [9, 0, 0],
        ));

    fire(&mut scenario);

    assert_eq!(scenario.eventai_emotes(), vec![(CREATURE, 0, 17, 0)]);
}

#[test]
fn wounded_friendly_is_selected_as_the_event_target() {
    let mut action = row(
        509_0103,
        509_0103,
        0,
        EVENT_FRIENDLY_HP_DEFICIT,
        ACTION_CAST,
        REPEAT_ONCE,
        [40, 8, 0, 0, 0, 0],
        [103, 0, 0],
    );
    action.target_policy = TARGET_EVENT;
    let mut scenario = world()
        .creature(FRIEND, point(4.0))
        .entry(FRIEND, ENTRY + 1)
        .hurt(FRIEND, 50)
        .attacking(FRIEND, TARGET)
        .eventai_row(action);

    fire(&mut scenario);

    assert!(scenario.eventai_diagnostics().is_empty());
    assert_eq!(scenario.casts(), vec![(CREATURE, 103, FRIEND)]);
}

#[test]
fn friendly_health_requires_a_strict_deficit_and_honors_exclude_caster() {
    let mut equal = row(
        509_01031,
        509_01031,
        0,
        EVENT_FRIENDLY_HP_DEFICIT,
        ACTION_CAST,
        REPEAT_ONCE,
        [50, 8, 0, 0, 0, 0],
        [131, 0, 0],
    );
    equal.target_policy = TARGET_EVENT;
    let mut at_threshold = world()
        .creature(FRIEND, point(4.0))
        .entry(FRIEND, ENTRY + 1)
        .hurt(FRIEND, 50)
        .attacking(FRIEND, TARGET)
        .eventai_row(equal);

    fire(&mut at_threshold);

    assert!(at_threshold.casts().is_empty());

    let mut exclude = row(
        509_01032,
        509_01032,
        0,
        EVENT_FRIENDLY_HP_DEFICIT,
        ACTION_CAST,
        REPEAT_ONCE,
        [10, 8, 0, 0, 0, 0],
        [132, 0, 0],
    );
    exclude.target_policy = TARGET_EVENT;
    let mut excluded = world()
        .hurt(CREATURE, 10)
        .creature(FRIEND, point(4.0))
        .entry(FRIEND, ENTRY + 1)
        .hurt(FRIEND, 50)
        .attacking(FRIEND, TARGET)
        .eventai_exclude_caster_spell(132)
        .eventai_row(exclude);

    fire(&mut excluded);

    assert_eq!(excluded.casts(), vec![(CREATURE, 132, FRIEND)]);
}

#[test]
fn friendly_health_takes_the_newest_qualifying_reference_on_the_same_victim() {
    let larger_absolute_deficit = SECOND_TARGET;
    let scenario = world()
        .creature(FRIEND, point(4.0))
        .entry(FRIEND, ENTRY + 1)
        .tweak(FRIEND, |friend| {
            friend.health = 20;
            friend.max_health = 100;
        })
        .attacking(FRIEND, TARGET)
        .creature(larger_absolute_deficit, point(8.5))
        .entry(larger_absolute_deficit, ENTRY + 2)
        .tweak(larger_absolute_deficit, |friend| {
            friend.health = 500;
            friend.max_health = 1_000;
        })
        .attacking(larger_absolute_deficit, TARGET)
        .creature(8_105, point(1.0))
        .hurt(8_105, 1)
        .attacking(8_105, 8_106)
        .creature(8_107, point(9.0))
        .hurt(8_107, 1)
        .attacking(8_107, TARGET);
    let rule = condition_rule(
        509_01033,
        EventCondition::FriendlyHealthDeficit(FriendlyHealthDeficitCondition {
            missing_health: 10,
            radius_yd: 8,
            percent: true,
        }),
    );
    let context = EventContext {
        engaged: true,
        current_target_guid: Some(TARGET),
        ..EventContext::empty(EventKind::FriendlyHpDeficit, CREATURE, 0)
    };

    let selected = condition(&scenario, &context, &rule, 0);

    assert_eq!(
        selected.and_then(|context| context.event_target_guid),
        Some(larger_absolute_deficit)
    );
}

#[test]
fn friendly_health_ignores_wounded_characters_and_owned_pets() {
    let pet = CREATURE - 1;
    let scenario = world()
        .tweak_player(TARGET, |player| player.faction_template = BEASTS)
        .player_health(TARGET, 10, 100)
        .pet(pet, TARGET, point(2.0))
        .hurt(pet, 10)
        .attacking(pet, TARGET);
    let rule = condition_rule(
        509_010331,
        EventCondition::FriendlyHealthDeficit(FriendlyHealthDeficitCondition {
            missing_health: 10,
            radius_yd: 8,
            percent: false,
        }),
    );
    let context = EventContext {
        engaged: true,
        current_target_guid: Some(TARGET),
        ..EventContext::empty(EventKind::FriendlyHpDeficit, CREATURE, 0)
    };

    assert!(condition(&scenario, &context, &rule, 0).is_none());
}

fn friendly_cast(
    scenario: Scenario,
    selector: &str,
    victim: Option<u64>,
    provided: Option<u64>,
) -> Vec<CastEffect> {
    let action = parse_instruction(&format!(
        "cast:42:friendly.{selector}:0:direct:actor:selected:0:0:0:0:0:0"
    ))
    .unwrap();
    let mut scenario = scenario
        .rolls([0])
        .eventai_native_definition(aggro_threat_definition(vec![action]));
    evaluate(
        &mut scenario,
        EventAiRequest::Edge(EventContext {
            current_target_guid: victim,
            event_target_guid: provided,
            engaged: true,
            ..EventContext::empty(EventKind::OnAggro, CREATURE, 0)
        }),
    );
    scenario.casts()
}

#[test]
fn friendly_cast_guard_sees_the_actor_after_the_final_swap() {
    let action =
        parse_instruction("cast:42:friendly.21.30.0:0:direct:selected:actor:0:0:0:0:0:0").unwrap();
    let mut definition = aggro_threat_definition(vec![action]);
    definition.rules[0].selection = InstructionSelection::GuardedLists(GuardedLists {
        lists: CommandLists {
            ends: vec![1],
            abort_on_failure: vec![],
            random: false,
        },
        conditions: vec![500],
    });
    definition.revision = normalized_revision(definition.subject, &definition.rules);
    let mut scenario = world()
        .creature(FRIEND, point(4.0))
        .attacking(FRIEND, TARGET)
        .crowd_controlled(FRIEND)
        .eventai_condition_held(500, Some(CREATURE))
        .eventai_native_definition(definition);
    dispatch_aggro(&mut scenario, Some(TARGET));
    assert_eq!(scenario.casts(), vec![(FRIEND, 42, CREATURE)]);
}

#[test]
fn initial_swap_searches_from_the_provided_caster_and_excludes_the_original_actor() {
    let scenario = world()
        .creature(FRIEND, point(4.0))
        .attacking(FRIEND, TARGET);
    assert_eq!(
        friendly_cast(scenario, "swap.20.30.700", Some(TARGET), Some(FRIEND)),
        vec![(FRIEND, 42, FRIEND)]
    );
}

#[test]
fn friendly_events_visit_the_standing_cell_before_lower_guids() {
    let scenario = world()
        .carrying(CREATURE, 700)
        .creature(FRIEND, point(-1.0))
        .attacking(FRIEND, TARGET)
        .crowd_controlled(FRIEND)
        .creature(SECOND_TARGET, point(5.0))
        .attacking(SECOND_TARGET, TARGET)
        .crowd_controlled(SECOND_TARGET);
    for (kind, event) in [
        (
            EventKind::FriendlyCrowdControlled,
            EventCondition::FriendlyCrowdControlled(FriendlyCrowdControlCondition { radius_yd: 8 }),
        ),
        (
            EventKind::FriendlyMissingAura,
            EventCondition::FriendlyMissingAura(FriendlyMissingAuraCondition {
                spell_id: 700,
                radius_yd: 8,
                selection: FriendlyAuraSelection::NearbyWhileEngaged,
            }),
        ),
    ] {
        let context = EventContext {
            engaged: true,
            current_target_guid: Some(TARGET),
            ..EventContext::empty(kind, CREATURE, 0)
        };
        assert_eq!(
            condition(&scenario, &context, &condition_rule(509_01036, event), 0)
                .and_then(|selected| selected.event_target_guid),
            Some(SECOND_TARGET)
        );
    }
}

#[test]
fn random_friendly_cast_excludes_the_supplied_unit_and_requires_combat_and_sight() {
    let action =
        parse_instruction("cast:42:friendly.16.30.0:0:direct:actor:selected:0:0:0:0:0:0").unwrap();
    for (roll, expected) in [(0, FRIEND), (1, CREATURE)] {
        let mut scenario = world()
            .creature(FRIEND, point(3.0))
            .attacking(FRIEND, TARGET)
            .rolls([roll])
            .eventai_native_definition(aggro_threat_definition(vec![action.clone()]));
        dispatch_aggro(&mut scenario, Some(TARGET));
        assert_eq!(scenario.casts(), vec![(CREATURE, 42, expected)]);
    }
    let scenario = world()
        .creature(FRIEND, point(4.0))
        .attacking(FRIEND, TARGET)
        .creature(SECOND_TARGET, point(2.0))
        .creature(8105, point(3.0))
        .attacking(8105, TARGET)
        .wall_between(CREATURE, 8105);
    assert_eq!(
        friendly_cast(scenario, "16.30.1", Some(TARGET), Some(CREATURE)),
        vec![(CREATURE, 42, FRIEND)]
    );
    assert_eq!(
        friendly_cast(world(), "16.30.0", Some(TARGET), Some(CREATURE)),
        vec![(CREATURE, 42, CREATURE)]
    );
}

#[test]
fn injured_cast_takes_the_first_reference_strictly_over_the_default_threshold() {
    let scenario = world()
        .hurt(CREATURE, 1)
        .creature(FRIEND, point(3.0))
        .hurt(FRIEND, 49)
        .attacking(FRIEND, TARGET)
        .creature(SECOND_TARGET, point(4.0))
        .hurt(SECOND_TARGET, 50)
        .attacking(SECOND_TARGET, TARGET);
    assert_eq!(
        friendly_cast(scenario, "17.30.0", Some(TARGET), Some(FRIEND)),
        vec![(CREATURE, 42, FRIEND)]
    );
}

#[test]
fn injured_except_skips_the_supplied_ally_and_searches_the_grid_without_a_victim() {
    for victim in [Some(TARGET), None] {
        let scenario = if victim.is_some() {
            world()
        } else {
            Scenario::new(0)
                .creature(CREATURE, point(0.0))
                .entry(CREATURE, ENTRY)
                .player(TARGET, point(3.0))
                .attacking(TARGET, CREATURE)
        };
        let scenario = scenario
            .hurt(CREATURE, 60)
            .creature(FRIEND, point(3.0))
            .hurt(FRIEND, 10)
            .attacking(FRIEND, TARGET);
        assert_eq!(
            friendly_cast(scenario, "18.30.35", victim, Some(FRIEND)),
            vec![(CREATURE, 42, CREATURE)]
        );
    }
}

#[test]
fn missing_buff_cast_checks_the_requested_aura_and_spell_range() {
    let scenario = || {
        world()
            .carrying(CREATURE, 700)
            .creature(FRIEND, point(9.0))
            .attacking(FRIEND, TARGET)
    };
    assert_eq!(
        friendly_cast(
            scenario().spell_range(42, 10),
            "19.0.700",
            Some(TARGET),
            Some(FRIEND)
        ),
        vec![(CREATURE, 42, FRIEND)]
    );
    assert!(friendly_cast(
        scenario().spell_range(42, 8),
        "19.0.700",
        Some(TARGET),
        None
    )
    .is_empty());
}

#[test]
fn missing_buff_except_skips_the_provided_ally_and_idle_units() {
    let scenario = world()
        .creature(FRIEND, point(3.0))
        .attacking(FRIEND, TARGET)
        .creature(SECOND_TARGET, point(2.0));
    assert_eq!(
        friendly_cast(scenario, "20.30.700", Some(TARGET), Some(FRIEND)),
        vec![(CREATURE, 42, CREATURE)]
    );
}

#[test]
fn controlled_friend_cast_requires_an_engaged_grid_creature() {
    let scenario = world()
        .creature(FRIEND, point(3.0))
        .attacking(FRIEND, TARGET)
        .crowd_controlled(FRIEND)
        .creature(SECOND_TARGET, point(2.0))
        .crowd_controlled(SECOND_TARGET)
        .pet(8105, TARGET, point(1.0))
        .attacking(8105, TARGET)
        .crowd_controlled(8105);
    assert_eq!(
        friendly_cast(scenario, "21.30.0", Some(TARGET), None),
        vec![(CREATURE, 42, FRIEND)]
    );
}

#[test]
fn nearest_friendly_player_cast_ignores_closer_enemies_and_creatures() {
    let scenario = || {
        world()
            .creature(FRIEND, point(1.0))
            .player(SECOND_TARGET, point(6.0))
            .tweak_player(SECOND_TARGET, |player| player.faction_template = BEASTS)
            .player(8105, point(10.0))
            .tweak_player(8105, |player| player.faction_template = BEASTS)
    };
    assert_eq!(
        friendly_cast(scenario(), "27.30.0", Some(TARGET), None),
        vec![(CREATURE, 42, SECOND_TARGET)]
    );
    assert!(friendly_cast(scenario(), "27.5.0", Some(TARGET), None).is_empty());
    // Selection happens before cast admission. A dead nearest player blocks a reroll.
    let dead = scenario().tweak_player(SECOND_TARGET, |player| player.dead = true);
    assert!(friendly_cast(dead, "27.30.0", Some(TARGET), None).is_empty());
}

#[test]
fn friendly_crowd_control_selects_an_engaged_creature_not_a_character() {
    let pet = CREATURE - 1;
    let scenario = world()
        .tweak_player(TARGET, |player| player.faction_template = BEASTS)
        .pet(pet, TARGET, point(2.0))
        .attacking(pet, TARGET)
        .crowd_controlled(pet)
        .creature(FRIEND, point(4.0))
        .entry(FRIEND, ENTRY + 1)
        .attacking(FRIEND, TARGET)
        .crowd_controlled(FRIEND);
    scenario.frozen.borrow_mut().insert(TARGET);
    let rule = condition_rule(
        509_01034,
        EventCondition::FriendlyCrowdControlled(FriendlyCrowdControlCondition { radius_yd: 8 }),
    );
    let context = EventContext {
        engaged: true,
        current_target_guid: Some(TARGET),
        ..EventContext::empty(EventKind::FriendlyCrowdControlled, CREATURE, 0)
    };

    let selected = condition(&scenario, &context, &rule, 0);

    assert_eq!(
        selected.and_then(|context| context.event_target_guid),
        Some(FRIEND)
    );
}

#[test]
fn friendly_crowd_control_accepts_a_slowed_creature() {
    let scenario = world()
        .creature(FRIEND, point(4.0))
        .entry(FRIEND, ENTRY + 1)
        .attacking(FRIEND, TARGET)
        .slowed(FRIEND);
    let rule = condition_rule(
        509_010341,
        EventCondition::FriendlyCrowdControlled(FriendlyCrowdControlCondition { radius_yd: 8 }),
    );
    let context = EventContext {
        engaged: true,
        current_target_guid: Some(TARGET),
        ..EventContext::empty(EventKind::FriendlyCrowdControlled, CREATURE, 0)
    };

    assert_eq!(
        condition(&scenario, &context, &rule, 0).and_then(|context| context.event_target_guid),
        Some(FRIEND)
    );
}

#[test]
fn friendly_missing_aura_modes_match_actor_and_candidate_combat_state() {
    let spell_id = 700;
    let pet = CREATURE - 1;
    let engaged_actor = world()
        .carrying(CREATURE, spell_id)
        .pet(pet, TARGET, point(2.0))
        .attacking(pet, TARGET)
        .creature(FRIEND, point(4.0))
        .entry(FRIEND, ENTRY + 1);
    let engaged_context = EventContext {
        engaged: true,
        current_target_guid: Some(TARGET),
        ..EventContext::empty(EventKind::FriendlyMissingAura, CREATURE, 0)
    };
    let nearby = condition_rule(
        509_01035,
        EventCondition::FriendlyMissingAura(FriendlyMissingAuraCondition {
            spell_id,
            radius_yd: 8,
            selection: FriendlyAuraSelection::NearbyWhileEngaged,
        }),
    );
    assert!(condition(&engaged_actor, &engaged_context, &nearby, 0).is_none());
    engaged_actor.fights.borrow_mut().push(Engagement {
        attacker: FRIEND,
        victim: TARGET,
        instance_id: INSTANCE,
        player_never_swung: false,
    });
    assert_eq!(
        condition(&engaged_actor, &engaged_context, &nearby, 0)
            .and_then(|context| context.event_target_guid),
        Some(FRIEND)
    );

    let disengaged_actor = Scenario::new(0)
        .creature(CREATURE, point(0.0))
        .entry(CREATURE, ENTRY)
        .carrying(CREATURE, spell_id)
        .creature(FRIEND, point(4.0))
        .entry(FRIEND, ENTRY + 1);
    let disengaged_context = EventContext::empty(EventKind::FriendlyMissingAura, CREATURE, 0);
    let follows_actor = condition_rule(
        509_01036,
        EventCondition::FriendlyMissingAura(FriendlyMissingAuraCondition {
            spell_id,
            radius_yd: 8,
            selection: FriendlyAuraSelection::MatchActorCombatState,
        }),
    );
    assert_eq!(
        condition(&disengaged_actor, &disengaged_context, &follows_actor, 0)
            .and_then(|context| context.event_target_guid),
        Some(FRIEND)
    );

    let while_disengaged = condition_rule(
        509_01037,
        EventCondition::FriendlyMissingAura(FriendlyMissingAuraCondition {
            spell_id,
            radius_yd: 8,
            selection: FriendlyAuraSelection::AnyWhileDisengaged,
        }),
    );
    assert!(condition(&engaged_actor, &engaged_context, &while_disengaged, 0).is_none());
    assert_eq!(
        condition(&disengaged_actor, &disengaged_context, &while_disengaged, 0,)
            .and_then(|context| context.event_target_guid),
        Some(FRIEND)
    );
}

#[test]
fn ordered_text_emote_cast_and_phase_actions_share_one_rule() {
    let mut emote = row(
        509_0105,
        509_0104,
        1,
        EVENT_CREATURE_HP,
        ACTION_EMOTE,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [7, 8, 0],
    );
    emote.target_policy = TARGET_CURRENT;
    let mut scenario = world()
        .eventai_broadcast(4, "first", 0)
        .eventai_row(row(
            509_0104,
            509_0104,
            0,
            EVENT_CREATURE_HP,
            ACTION_SAY,
            REPEAT_ONCE,
            [0, 100, 0, 0, 0, 0],
            [4, 0, 0],
        ))
        .eventai_row(emote)
        .eventai_row(row(
            509_0106,
            509_0104,
            2,
            EVENT_CREATURE_HP,
            ACTION_CAST,
            REPEAT_ONCE,
            [0, 100, 0, 0, 0, 0],
            [106, 0, 0],
        ))
        .eventai_row(row(
            509_0107,
            509_0104,
            3,
            EVENT_CREATURE_HP,
            ACTION_SET_PHASE,
            REPEAT_ONCE,
            [0, 100, 0, 0, 0, 0],
            [1, 0, 0],
        ));

    fire(&mut scenario);

    assert_eq!(scenario.eventai_speech().len(), 1);
    assert_eq!(scenario.eventai_emotes(), vec![(CREATURE, 0, 7, TARGET)]);
    assert_eq!(scenario.casts(), vec![(CREATURE, 106, TARGET)]);
    assert_eq!(scenario.eventai_creature_state(CREATURE).phase, 1);
}

#[test]
fn a_combat_action_cast_refusal_leaves_its_rule_ready_to_retry() {
    let mut cast = row(
        509_0108,
        509_0108,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [108, 0, 0],
    );
    cast.source_flags = SOURCE_FLAG_COMBAT_ACTION;
    let mut scenario = world().eventai_row(cast).not_ready(108);

    fire(&mut scenario);
    assert!(scenario
        .eventai_state(CREATURE, 509_0108)
        .is_some_and(|state| state.invocation_started && !state.consumed));

    scenario.not_ready.borrow_mut().remove(&108);
    fire(&mut scenario);
    assert_eq!(scenario.casts(), vec![(CREATURE, 108, TARGET)]);
}

#[test]
fn random_action_runs_one_stably_selected_action() {
    let mut first = row(
        509_0110,
        509_0109,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [110, 0, 0],
    );
    first.source_flags = SOURCE_FLAG_RANDOM_ACTION;
    let mut second = row(
        509_0111,
        509_0109,
        1,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [111, 0, 0],
    );
    second.source_flags = SOURCE_FLAG_RANDOM_ACTION;
    let mut scenario = world().eventai_row(first).eventai_row(second).rolls([1]);

    fire(&mut scenario);

    assert_eq!(scenario.casts(), vec![(CREATURE, 111, TARGET)]);
}

#[test]
fn a_random_combat_action_keeps_its_selected_branch_across_a_retry() {
    let mut first = row(
        509_01101,
        509_01100,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [110, 0, 0],
    );
    first.source_flags = SOURCE_FLAG_RANDOM_ACTION | SOURCE_FLAG_COMBAT_ACTION;
    let mut second = row(
        509_01102,
        509_01100,
        1,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [111, 0, 0],
    );
    second.source_flags = SOURCE_FLAG_RANDOM_ACTION | SOURCE_FLAG_COMBAT_ACTION;
    let mut scenario = world()
        .eventai_row(first)
        .eventai_row(second)
        .not_ready(111)
        .rolls([1]);

    fire(&mut scenario);
    scenario.not_ready.borrow_mut().remove(&111);
    fire(&mut scenario);

    assert_eq!(scenario.casts(), vec![(CREATURE, 111, TARGET)]);
}

#[test]
fn target_policies_choose_the_expected_actor() {
    let policies = [
        (TARGET_CURRENT, TARGET),
        (TARGET_SELF, CREATURE),
        (TARGET_TOP_THREAT, TARGET),
        (TARGET_SECOND_THREAT, SECOND_TARGET),
        (TARGET_RANDOM_THREAT, SECOND_TARGET),
        (TARGET_INVOKER, TARGET),
        (TARGET_EVENT, TARGET),
        (TARGET_TOP_THREAT_PLAYER, TARGET),
        (TARGET_RANDOM_THREAT_PLAYER, SECOND_TARGET),
        (TARGET_NEAREST_AREA, TARGET),
        (TARGET_FARTHEST_HOSTILE, SECOND_TARGET),
    ];
    let mut scenario = world()
        .player(SECOND_TARGET, point(6.0))
        .at_war(BEASTS, ALLIANCE)
        .threat(CREATURE, TARGET, 100)
        .threat(CREATURE, SECOND_TARGET, 90)
        .rolls([1, 1]);
    for (order, (policy, _)) in policies.iter().enumerate() {
        let mut action = row(
            509_0200 + order as u64,
            509_0200,
            order as u8,
            EVENT_CREATURE_HP,
            ACTION_CAST,
            REPEAT_ONCE,
            [0, 100, 0, 0, 0, 0],
            [200 + order as u32, 0, 0],
        );
        action.target_policy = *policy;
        scenario = scenario.eventai_row(action);
    }

    fire(&mut scenario);

    assert_eq!(
        scenario.casts(),
        vec![
            (CREATURE, 200, TARGET),
            (CREATURE, 201, CREATURE),
            (CREATURE, 202, TARGET),
            (CREATURE, 203, SECOND_TARGET),
            (CREATURE, 204, SECOND_TARGET),
            (CREATURE, 207, TARGET),
            (CREATURE, 208, SECOND_TARGET),
            (CREATURE, 209, 0),
            (CREATURE, 210, SECOND_TARGET),
        ],
        "cycle conditions provide neither invoker nor event subject, and caster-area keeps no direct target"
    );
}

#[test]
fn ranked_threat_orders_by_threat_and_breaks_a_tie_on_the_lower_guid() {
    let third_target = SECOND_TARGET + 1;
    let mut top = row(
        509_0230,
        509_0230,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [230, 0, 0],
    );
    top.target_policy = TARGET_TOP_THREAT;
    let mut second = row(
        509_0231,
        509_0230,
        1,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [231, 0, 0],
    );
    second.target_policy = TARGET_SECOND_THREAT;
    let mut scenario = world()
        .player(SECOND_TARGET, point(6.0))
        .player(third_target, point(9.0))
        .threat(CREATURE, TARGET, 50)
        .threat(CREATURE, SECOND_TARGET, 90)
        .threat(CREATURE, third_target, 90)
        .eventai_row(top)
        .eventai_row(second);

    fire(&mut scenario);

    assert_eq!(
        scenario.casts(),
        vec![
            (CREATURE, 230, SECOND_TARGET),
            (CREATURE, 231, third_target)
        ],
        "the list runs highest threat first, and a tied pair keeps the lower guid ahead"
    );
}

#[test]
fn a_taunt_keeps_current_opponent_distinct_from_highest_threat() {
    let mut current = row(
        509_02301,
        509_0230,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [234, 0, 0],
    );
    current.target_policy = TARGET_CURRENT;
    let mut highest = row(
        509_02302,
        509_0230,
        1,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [235, 0, 0],
    );
    highest.target_policy = TARGET_TOP_THREAT;
    let mut scenario = world()
        .player(SECOND_TARGET, point(6.0))
        .threat(CREATURE, TARGET, 10)
        .threat(CREATURE, SECOND_TARGET, 100)
        .taunted(CREATURE, TARGET)
        .eventai_row(current)
        .eventai_row(highest);

    fire(&mut scenario);

    assert_eq!(
        scenario.casts(),
        vec![(CREATURE, 234, TARGET), (CREATURE, 235, SECOND_TARGET)]
    );
}

#[test]
fn no_explicit_target_checks_the_caster_without_inventing_a_unit_target() {
    let mut action = row(
        509_02321,
        509_02321,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [521, 0, 0],
    );
    action.target_policy = TARGET_NO_EXPLICIT;
    action.cast_options = CAST_AURA_ABSENT;
    let mut blocked = world().carrying(CREATURE, 521).eventai_row(action.clone());
    fire(&mut blocked);
    assert!(blocked.casts().is_empty());

    let mut ready = world().eventai_row(action);
    fire(&mut ready);

    assert_eq!(ready.casts(), vec![(CREATURE, 521, 0)]);
    assert_eq!(
        ready.eventai_spell_starts.borrow().as_slice(),
        &[(
            SpellStartMode::Direct,
            SpellCastTarget::None,
            false,
            SpellCasterAdmission::Living,
        )]
    );
}

#[test]
fn caster_area_requires_an_eligible_candidate_but_keeps_the_area_target() {
    let creature_candidate = CREATURE + 40;
    let mut action = row(
        509_02322,
        509_02322,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [522, 0, 0],
    );
    action.target_policy = TARGET_NEAREST_AREA;
    action.cast_options = CAST_PLAYER_ONLY;
    let mut blocked = Scenario::new(0)
        .creature(CREATURE, point(0.0))
        .entry(CREATURE, ENTRY)
        .creature(creature_candidate, point(3.0))
        .entry(creature_candidate, ENTRY + 1)
        .at_war(BEASTS, BEASTS + 1)
        .faction(creature_candidate, BEASTS + 1)
        .attacking(CREATURE, creature_candidate)
        .threat(CREATURE, creature_candidate, 100)
        .eventai_row(action.clone());
    fire(&mut blocked);
    assert!(blocked.casts().is_empty());

    let mut ready = world().threat(CREATURE, TARGET, 100).eventai_row(action);
    fire(&mut ready);

    assert_eq!(ready.casts(), vec![(CREATURE, 522, 0)]);
    assert_eq!(
        ready.eventai_spell_starts.borrow().as_slice(),
        &[(
            SpellStartMode::Direct,
            SpellCastTarget::CasterArea,
            false,
            SpellCasterAdmission::Living,
        )]
    );
}

#[test]
fn triggered_force_target_self_does_not_reroll_after_the_selected_caster_refuses() {
    let spell_id = 523;
    let mut rule = condition_rule(
        509_02323,
        EventCondition::CreatureHealth(CreatureHealthCondition {
            min_pct: 0,
            max_pct: 100,
            allow_out_of_combat: false,
        }),
    );
    rule.instructions = vec![CreatureInstruction::Cast(CastInstruction {
        spell_id,
        target: InstructionTarget::RandomThreat,
        interrupt_previous: false,
        start_mode: SpellStartMode::Triggered,
        caster_role: SpellCasterRole::Selected,
        target_role: SpellTargetRole::Caster,
        aura_absent: true,
        character_only: false,
        target_must_be_casting: false,
        main_spell: false,
        distance_after_start: false,
    })];
    let subject = EventAiSubject::Entry(ENTRY);
    let definition = EventAiDefinition {
        subject,
        revision: normalized_revision(subject, std::slice::from_ref(&rule)),
        rules: vec![rule],
    };
    let mut scenario = world()
        .player(SECOND_TARGET, point(30.0))
        .threat(CREATURE, TARGET, 10)
        .threat(CREATURE, SECOND_TARGET, 100)
        .carrying(SECOND_TARGET, spell_id)
        .rolls([0])
        .eventai_native_definition(definition);

    fire(&mut scenario);

    assert!(scenario.casts().is_empty());
}

#[test]
fn switched_cast_filters_both_the_selected_unit_and_the_final_actor_target() {
    let spell_id = 524;
    let mut rule = condition_rule(
        509_02324,
        EventCondition::CreatureHealth(CreatureHealthCondition {
            min_pct: 0,
            max_pct: 100,
            allow_out_of_combat: false,
        }),
    );
    rule.instructions = vec![CreatureInstruction::Cast(CastInstruction {
        spell_id,
        target: InstructionTarget::HighestThreat,
        interrupt_previous: false,
        start_mode: SpellStartMode::Direct,
        caster_role: SpellCasterRole::Selected,
        target_role: SpellTargetRole::Actor,
        aura_absent: true,
        character_only: false,
        target_must_be_casting: false,
        main_spell: false,
        distance_after_start: false,
    })];
    let subject = EventAiSubject::Entry(ENTRY);
    let definition = EventAiDefinition {
        subject,
        revision: normalized_revision(subject, std::slice::from_ref(&rule)),
        rules: vec![rule],
    };
    let blocked_definition = definition.clone();
    let mut blocked = world()
        .player(SECOND_TARGET, point(3.0))
        .threat(CREATURE, TARGET, 10)
        .threat(CREATURE, SECOND_TARGET, 100)
        .carrying(CREATURE, spell_id)
        .eventai_native_definition(blocked_definition);

    fire(&mut blocked);
    assert!(blocked.casts().is_empty());

    let mut scenario = world()
        .player(SECOND_TARGET, point(3.0))
        .threat(CREATURE, TARGET, 10)
        .threat(CREATURE, SECOND_TARGET, 100)
        .eventai_native_definition(definition);

    fire(&mut scenario);

    assert_eq!(scenario.casts(), vec![(SECOND_TARGET, spell_id, CREATURE)]);
}

fn direct_cast_targets(scenario: Scenario, spell: u32, selector: &str) -> Vec<CastEffect> {
    let instruction = parse_instruction(&format!(
        "cast:{spell}:{selector}:0:direct:actor:selected:0:0:0:0:0:0"
    ))
    .unwrap();
    let mut scenario = scenario
        .rolls([0])
        .eventai_native_definition(aggro_threat_definition(vec![instruction]));
    dispatch_aggro(&mut scenario, Some(TARGET));
    scenario.casts()
}

#[test]
fn second_threat_skips_the_raw_top_before_filtering() {
    let scenario = world()
        .player(SECOND_TARGET, point(50.0))
        .spell_range(42, 30)
        .threat(CREATURE, SECOND_TARGET, 100)
        .threat(CREATURE, TARGET, 80);
    assert_eq!(
        direct_cast_targets(scenario, 42, "second-threat"),
        vec![(CREATURE, 42, TARGET)]
    );
}

#[test]
fn last_threat_scans_backwards_past_an_ineligible_attacker() {
    let scenario = world()
        .player(SECOND_TARGET, point(10.0))
        .creature(FRIEND, point(6.0))
        .threat(CREATURE, TARGET, 100)
        .threat(CREATURE, SECOND_TARGET, 80)
        .threat(CREATURE, FRIEND, 20);
    assert_eq!(
        direct_cast_targets(scenario, 42, "last-threat"),
        vec![(CREATURE, 42, SECOND_TARGET)]
    );
}

#[test]
fn explicit_threat_flags_replace_the_default_totem_exclusion() {
    for (selector, expected) in [("nearest-threat", TARGET), ("nearest-threat.1", FRIEND)] {
        let mut scenario = world()
            .creature(FRIEND, point(1.0))
            .faction(FRIEND, ALLIANCE)
            .threat(CREATURE, FRIEND, 100)
            .threat(CREATURE, TARGET, 80);
        scenario.eventai_totems.insert(FRIEND);
        assert_eq!(
            direct_cast_targets(scenario, 42, selector),
            vec![(CREATURE, 42, expected)]
        );
    }
}

#[test]
fn jammalan_hex_selects_a_visible_non_gm_player() {
    let gm = SECOND_TARGET + 1;
    let scenario = world()
        .player(SECOND_TARGET, point(8.0))
        .player(gm, point(4.0))
        .godmoded(gm)
        .creature(FRIEND, point(5.0))
        .faction(FRIEND, ALLIANCE)
        .wall_between(CREATURE, TARGET)
        .threat(CREATURE, FRIEND, 100)
        .threat(CREATURE, gm, 90)
        .threat(CREATURE, TARGET, 80)
        .threat(CREATURE, SECOND_TARGET, 70);
    assert_eq!(
        direct_cast_targets(scenario, 12479, "random-threat.771"),
        vec![(CREATURE, 12479, SECOND_TARGET)]
    );
}

#[test]
fn flagged_random_threat_rolls_among_all_eligible_players() {
    let cast =
        parse_instruction("cast:12479:random-threat.771:0:direct:actor:selected:0:0:0:0:0:0")
            .unwrap();
    for (roll, expected) in [(0, TARGET), (1, SECOND_TARGET)] {
        let mut scenario = world()
            .player(SECOND_TARGET, point(8.0))
            .threat(CREATURE, TARGET, 100)
            .threat(CREATURE, SECOND_TARGET, 80)
            .rolls([roll])
            .eventai_native_definition(aggro_threat_definition(vec![cast.clone()]));
        dispatch_aggro(&mut scenario, Some(TARGET));
        assert_eq!(scenario.casts(), vec![(CREATURE, 12479, expected)]);
    }
}

#[test]
fn gandling_shadow_portal_skips_rank_one_even_when_it_cannot_see_it() {
    for visible in [false, true] {
        let scenario = world()
            .player(SECOND_TARGET, point(8.0))
            .threat(CREATURE, TARGET, 100)
            .threat(CREATURE, SECOND_TARGET, 80);
        let scenario = if visible {
            scenario
        } else {
            scenario.wall_between(CREATURE, TARGET)
        };
        assert_eq!(
            direct_cast_targets(scenario, 17950, "random-threat-except-highest.259"),
            vec![(CREATURE, 17950, SECOND_TARGET)]
        );
    }
}

#[test]
fn nearest_threat_uses_center_distance_and_ignores_bystanders() {
    let scenario = world()
        .player(SECOND_TARGET, point(9.0))
        .player(FRIEND, point(1.0))
        .combat_reach(SECOND_TARGET, 10.0)
        .threat(CREATURE, SECOND_TARGET, 100)
        .threat(CREATURE, TARGET, 80);
    assert_eq!(
        direct_cast_targets(scenario, 42, "nearest-threat"),
        vec![(CREATURE, 42, TARGET)]
    );
}

#[test]
fn farthest_hostile_accepts_melee_and_keeps_threat_order_on_a_tie() {
    let scenario = world()
        .player(SECOND_TARGET, point(2.0))
        .threat(CREATURE, SECOND_TARGET, 100)
        .threat(CREATURE, TARGET, 80);
    assert_eq!(
        direct_cast_targets(scenario, 28431, "farthest-hostile.1"),
        vec![(CREATURE, 28431, SECOND_TARGET)]
    );
}

#[test]
fn an_uncontrolled_emberseer_falls_back_to_itself() {
    assert_eq!(
        direct_cast_targets(world(), 16048, "owner-or-self"),
        vec![(CREATURE, 16048, CREATURE)]
    );
    let scenario = world();
    scenario.pet_owners.borrow_mut().insert(CREATURE, TARGET);
    assert_eq!(
        direct_cast_targets(scenario, 16047, "owner-or-self"),
        vec![(CREATURE, 16047, TARGET)]
    );
}

#[test]
fn owner_or_self_prefers_the_charmer_while_owner_does_not() {
    for (selector, expected) in [
        ("owner-or-self", vec![(CREATURE, 42, SECOND_TARGET)]),
        ("owner", vec![]),
    ] {
        let mut scenario = world().player(SECOND_TARGET, point(9.0));
        scenario.eventai_charmers.insert(CREATURE, SECOND_TARGET);
        assert_eq!(direct_cast_targets(scenario, 42, selector), expected);
    }
}

#[test]
fn timbermaw_ancestor_healing_wave_requires_an_owner() {
    let scenario = world().player(SECOND_TARGET, point(8.0));
    scenario
        .pet_owners
        .borrow_mut()
        .insert(CREATURE, SECOND_TARGET);
    assert_eq!(
        direct_cast_targets(scenario, 26097, "owner"),
        vec![(CREATURE, 26097, SECOND_TARGET)]
    );
    assert!(direct_cast_targets(world(), 26097, "owner").is_empty());
}

#[test]
fn nearest_hostile_player_searches_beyond_threat_within_the_authored_or_spell_radius() {
    for selector in ["nearest-hostile-player.30", "nearest-hostile-player.0"] {
        let scenario = world()
            .spell_range(42, 30)
            .player(SECOND_TARGET, point(2.0))
            .player(FRIEND, point(1.0))
            .tweak_player(FRIEND, |player| player.faction_template = BEASTS)
            .threat(CREATURE, TARGET, 100);
        assert_eq!(
            direct_cast_targets(scenario, 42, selector),
            vec![(CREATURE, 42, SECOND_TARGET)]
        );
    }
    assert!(direct_cast_targets(world(), 42, "nearest-hostile-player.2").is_empty());
}

#[test]
fn call_for_help_recruits_only_inside_its_authored_radius() {
    let near_friend = CREATURE + 30;
    let far_friend = CREATURE + 31;
    let mut scenario = world()
        .creature(near_friend, point(6.0))
        .entry(near_friend, ENTRY + 30)
        .creature(far_friend, point(20.0))
        .entry(far_friend, ENTRY + 31)
        .eventai_row(row(
            509_0234,
            509_0234,
            0,
            EVENT_CREATURE_HP,
            ACTION_CALL_FOR_HELP,
            REPEAT_ONCE,
            [0, 100, 0, 0, 0, 0],
            [8, 0, 0],
        ));

    fire(&mut scenario);

    let pulls = scenario.pulls.borrow().clone();
    assert!(pulls.contains(&(near_friend, TARGET, Pull::Assisted)));
    assert!(
        !pulls.iter().any(|(helper, _, _)| *helper == far_friend),
        "a friend beyond the authored radius hears nothing"
    );
}

#[test]
fn ranked_random_casts_filter_ineligible_targets_before_selection() {
    let mut action = row(
        509_0220,
        509_0220,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [220, 0, 0],
    );
    action.target_policy = TARGET_RANDOM_THREAT;
    action.cast_options = CAST_AURA_ABSENT;
    let mut scenario = world()
        .player(SECOND_TARGET, point(6.0))
        .threat(CREATURE, TARGET, 100)
        .threat(CREATURE, SECOND_TARGET, 90)
        .spell_range(220, 10)
        .eventai_row(action)
        .rolls([0]);
    scenario.auras.borrow_mut().insert((TARGET, 220));

    fire(&mut scenario);

    assert_eq!(scenario.casts(), vec![(CREATURE, 220, SECOND_TARGET)]);
}

#[test]
fn source_rule_order_wins_across_engaged_event_kinds() {
    let phase = row(
        509_0300,
        300,
        0,
        EVENT_FRIENDLY_HP_DEFICIT,
        ACTION_SET_PHASE,
        REPEAT_ONCE,
        [1, 8, 0, 0, 0, 0],
        [1, 0, 0],
    );
    let say = row(
        509_0301,
        301,
        0,
        EVENT_CREATURE_HP,
        ACTION_SAY,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [10, 0, 0],
    );
    let mut scenario = world()
        .hurt(CREATURE, 1)
        .eventai_broadcast(10, "too late", 0)
        .eventai_row(phase)
        .eventai_row(say);

    fire(&mut scenario);

    assert!(scenario.eventai_speech().is_empty());
    assert_eq!(scenario.eventai_creature_state(CREATURE).phase, 1);
}

#[test]
fn triggered_cast_starts_during_a_pending_direct_cast() {
    let mut triggered = row(
        509_0302,
        302,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [300, 0, 0],
    );
    triggered.cast_options = CAST_TRIGGERED;
    let pending = row(
        509_0303,
        303,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [301, 0, 0],
    );
    let mut scenario = world().eventai_row(triggered).eventai_row(pending);
    scenario.casting.borrow_mut().insert(CREATURE, 1);

    fire(&mut scenario);

    assert_eq!(scenario.casts(), vec![(CREATURE, 300, TARGET)]);
    assert_eq!(
        scenario.eventai_spell_starts.borrow().as_slice(),
        &[(
            SpellStartMode::Triggered,
            SpellCastTarget::Unit(TARGET),
            false,
            SpellCasterAdmission::Living,
        )]
    );
}

#[test]
fn direct_cast_refuses_without_interrupt_and_preserves_an_active_channel() {
    let direct = row(
        509_03031,
        509_03031,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [306, 0, 0],
    );
    let mut scenario = world().channeling(CREATURE).eventai_row(direct);

    fire(&mut scenario);

    assert!(scenario.casts().is_empty());
    assert!(scenario.channeling.borrow().contains_key(&CREATURE));
}

#[test]
fn triggered_cast_starts_during_an_active_channel() {
    let mut triggered = row(
        509_03032,
        509_03032,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [307, 0, 0],
    );
    triggered.cast_options = CAST_TRIGGERED;
    let mut scenario = world().channeling(CREATURE).eventai_row(triggered);

    fire(&mut scenario);

    assert_eq!(scenario.casts(), vec![(CREATURE, 307, TARGET)]);
    assert!(scenario.channeling.borrow().contains_key(&CREATURE));
}

#[test]
fn interrupting_triggered_cast_breaks_an_active_channel() {
    let mut triggered = row(
        509_030321,
        509_030321,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [309, 0, 0],
    );
    triggered.cast_options = CAST_TRIGGERED | CAST_INTERRUPT_PREVIOUS;
    let mut scenario = world().channeling(CREATURE).eventai_row(triggered);

    fire(&mut scenario);

    assert_eq!(scenario.casts(), vec![(CREATURE, 309, TARGET)]);
    assert!(!scenario.channeling.borrow().contains_key(&CREATURE));
}

fn distancing_world(mana: u32, minimum: u8) -> Scenario {
    let mut rule = condition_rule(59901, EventCondition::TargetRooted);
    rule.instructions
        .push(CreatureInstruction::DistanceFromTarget(
            DistancingInstruction {
                distance_yd: 12,
                min_mana_pct: minimum,
            },
        ));
    let subject = EventAiSubject::Entry(ENTRY);
    world()
        .rooted(TARGET)
        .power(CREATURE, mana, 100)
        .eventai_native_definition(EventAiDefinition {
            subject,
            revision: normalized_revision(subject, std::slice::from_ref(&rule)),
            rules: vec![rule],
        })
}

#[test]
fn distancing_runs_to_the_victims_radius_once_then_resumes_chase() {
    let mut scenario = distancing_world(20, 20);
    fire(&mut scenario);
    let leg = scenario.legs.borrow()[0].clone();
    assert!(leg.run);
    assert_eq!(leg.back_off_from, TARGET);
    assert!(near(leg.dest, point(3.0 - 12.0 - 0.389), 0.001));
    scenario.advance_clock(500_000);
    fire(&mut scenario);
    assert_eq!(scenario.legs.borrow()[0], leg);
    scenario.advance_clock(1_000_000);
    fire(&mut scenario);
    let legs = scenario.legs.borrow();
    assert_eq!(legs[0].back_off_from, 0);
    assert!(legs[0].dest.x > leg.dest.x);
}

#[test]
fn distancing_requires_mobile_actor_and_honours_optional_mana_floor() {
    for mut scenario in [
        distancing_world(19, 20),
        distancing_world(100, 5).rooted(CREATURE),
    ] {
        fire(&mut scenario);
        assert!(scenario
            .legs
            .borrow()
            .iter()
            .all(|leg| leg.back_off_from == 0));
    }
    for mut scenario in [
        distancing_world(0, 0),
        distancing_world(0, 20).power(CREATURE, 0, 0),
    ] {
        fire(&mut scenario);
        assert_eq!(scenario.legs.borrow()[0].back_off_from, TARGET);
    }
}

#[test]
fn target_rooted_checks_the_victim_and_rearms_while_the_root_holds() {
    let mut rule = condition_rule(509_03035, EventCondition::TargetRooted);
    rule.recurrence = RecurrencePolicy::Repeat(TimeWindow {
        min_ms: 1_000,
        max_ms: 1_000,
    });
    rule.instructions
        .push(CreatureInstruction::Emote(EmoteInstruction {
            emote_id: 7,
            target: InstructionTarget::CurrentOpponent,
        }));
    let subject = EventAiSubject::Entry(ENTRY);
    let definition = EventAiDefinition {
        subject,
        revision: normalized_revision(subject, std::slice::from_ref(&rule)),
        rules: vec![rule],
    };
    let mut scenario = world()
        .rooted(CREATURE)
        .eventai_native_definition(definition);
    fire(&mut scenario);
    assert!(scenario.eventai_state(CREATURE, 509_03035).is_none());

    let mut scenario = scenario.rooted(TARGET);
    fire(&mut scenario);
    fire(&mut scenario);
    assert_eq!(scenario.eventai_emotes(), vec![(CREATURE, 0, 7, TARGET)]);
    scenario.advance_clock(1_000_000);
    fire(&mut scenario);
    assert_eq!(scenario.eventai_emotes().len(), 2);
}

#[test]
fn incoming_spell_aura_filters_share_the_hit_and_its_invoker_in_rule_order() {
    let subject = EventAiSubject::Entry(ENTRY);
    let rules = [(1, 12), (2, 26), (3, 0)]
        .into_iter()
        .map(|(id, aura)| {
            let mut rule = condition_rule(id, EventCondition::OnHitByAura(aura));
            rule.instructions
                .push(CreatureInstruction::Emote(EmoteInstruction {
                    emote_id: id as u32,
                    target: InstructionTarget::Invoker,
                }));
            rule
        })
        .collect::<Vec<_>>();
    let mut scenario = world().eventai_native_definition(EventAiDefinition {
        subject,
        revision: normalized_revision(subject, &rules),
        rules,
    });
    scenario.eventai_spell_auras.insert(42, [0, 0, 26]);
    evaluate(
        &mut scenario,
        EventAiRequest::Edge(EventContext {
            invoker_guid: Some(TARGET),
            spell_id: Some(42),
            ..EventContext::empty(EventKind::OnSpellHit, CREATURE, 1_000)
        }),
    );
    assert_eq!(
        scenario.eventai_emotes(),
        vec![(CREATURE, 0, 2, TARGET), (CREATURE, 0, 3, TARGET)]
    );
}

#[test]
fn target_casting_conditions_and_cast_filters_recognize_an_active_channel() {
    let mut target_casting_rule = condition_rule(509_03033, EventCondition::TargetCasting);
    target_casting_rule.instructions = vec![CreatureInstruction::Emote(EmoteInstruction {
        emote_id: 7,
        target: InstructionTarget::CurrentOpponent,
    })];
    let mut cast_rule = condition_rule(
        509_03034,
        EventCondition::CreatureHealth(CreatureHealthCondition {
            min_pct: 0,
            max_pct: 100,
            allow_out_of_combat: false,
        }),
    );
    cast_rule.instructions = vec![CreatureInstruction::Cast(CastInstruction {
        spell_id: 308,
        target: InstructionTarget::CurrentOpponent,
        interrupt_previous: false,
        start_mode: SpellStartMode::Direct,
        caster_role: SpellCasterRole::Actor,
        target_role: SpellTargetRole::Selected,
        aura_absent: false,
        character_only: false,
        target_must_be_casting: true,
        main_spell: false,
        distance_after_start: false,
    })];
    let subject = EventAiSubject::Entry(ENTRY);
    let rules = vec![target_casting_rule, cast_rule];
    let definition = EventAiDefinition {
        subject,
        revision: normalized_revision(subject, &rules),
        rules,
    };
    let mut scenario = world()
        .channeling(TARGET)
        .eventai_native_definition(definition);

    fire(&mut scenario);

    assert_eq!(scenario.eventai_emotes(), vec![(CREATURE, 0, 7, TARGET)]);
    assert_eq!(scenario.casts(), vec![(CREATURE, 308, TARGET)]);
}

#[test]
fn encage_emberseer_skips_dead_and_nonlocal_creatures() {
    let cast = CastInstruction {
        spell_id: 15281,
        target: InstructionTarget::CreatureTarget(relay::RelaySubject::NearbyCreature(
            relay::RelayNearby {
                entry: 9816,
                radius_yd: 30,
            },
        )),
        interrupt_previous: false,
        start_mode: SpellStartMode::Direct,
        caster_role: SpellCasterRole::Actor,
        target_role: SpellTargetRole::Selected,
        aura_absent: false,
        character_only: false,
        target_must_be_casting: false,
        main_spell: false,
        distance_after_start: false,
    };
    let mut scenario = world()
        .creature(FRIEND, point(10.0))
        .entry(FRIEND, 9816)
        .creature(8200, point(1.0))
        .entry(8200, 9816)
        .slain(8200)
        .creature(8201, point(2.0))
        .entry(8201, 9816)
        .in_instance(8201, 5)
        .creature(8202, point(12.0))
        .entry(8202, 9816)
        .eventai_native_definition(aggro_threat_definition(vec![CreatureInstruction::Cast(
            cast,
        )]));
    dispatch_aggro(&mut scenario, Some(TARGET));
    assert_eq!(scenario.casts(), [(CREATURE, 15281, FRIEND)]);
}

#[test]
fn only_a_forced_cast_starts_a_spell_the_creature_judges_pointless() {
    let cast = CastInstruction {
        spell_id: 309,
        target: InstructionTarget::CurrentOpponent,
        interrupt_previous: false,
        start_mode: SpellStartMode::Direct,
        caster_role: SpellCasterRole::Actor,
        target_role: SpellTargetRole::Selected,
        aura_absent: false,
        character_only: false,
        target_must_be_casting: false,
        main_spell: false,
        distance_after_start: false,
    };
    for (instruction, casts) in [
        (CreatureInstruction::Cast(cast), vec![]),
        (
            CreatureInstruction::ForcedCast(cast),
            vec![(CREATURE, 309, TARGET)],
        ),
    ] {
        let mut scenario = world()
            .threat(CREATURE, TARGET, 100)
            .unforced_refused(309)
            .eventai_native_definition(aggro_threat_definition(vec![instruction]));

        dispatch_aggro(&mut scenario, Some(TARGET));

        assert_eq!(scenario.casts(), casts);
    }
}

#[test]
fn a_combat_action_waits_while_the_actor_channels() {
    let mut rule = condition_rule(
        509_03035,
        EventCondition::CreatureHealth(CreatureHealthCondition {
            min_pct: 0,
            max_pct: 100,
            allow_out_of_combat: false,
        }),
    );
    rule.execution = ExecutionPolicy::CombatAction;
    rule.instructions = vec![CreatureInstruction::Emote(EmoteInstruction {
        emote_id: 8,
        target: InstructionTarget::SelfActor,
    })];
    let subject = EventAiSubject::Entry(ENTRY);
    let definition = EventAiDefinition {
        subject,
        revision: normalized_revision(subject, std::slice::from_ref(&rule)),
        rules: vec![rule],
    };
    let mut scenario = world()
        .channeling(CREATURE)
        .eventai_native_definition(definition);

    fire(&mut scenario);

    assert!(scenario.eventai_emotes().is_empty());
    assert!(scenario.eventai_state(CREATURE, 509_03035).is_none());
}

#[test]
fn interrupt_previous_replaces_a_pending_cast() {
    let mut action = row(
        509_0304,
        304,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [304, 0, 0],
    );
    action.cast_options = CAST_INTERRUPT_PREVIOUS;
    let mut scenario = world().eventai_row(action);
    scenario.casting.borrow_mut().insert(CREATURE, 1);

    fire(&mut scenario);

    assert_eq!(scenario.casts(), vec![(CREATURE, 304, TARGET)]);
    assert!(!scenario.casting.borrow().contains_key(&CREATURE));
}

#[test]
fn a_refused_interrupting_start_preserves_the_pending_cast() {
    let mut action = row(
        509_03041,
        509_03041,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [305, 0, 0],
    );
    action.cast_options = CAST_INTERRUPT_PREVIOUS;
    let mut scenario = world()
        .eventai_row(action)
        .mid_cast(CREATURE)
        .not_ready(305);

    fire(&mut scenario);

    assert!(scenario.casts().is_empty());
    assert!(scenario.casting.borrow().contains_key(&CREATURE));
}

#[test]
fn an_authored_flee_runs_a_creature_at_the_scripted_health_threshold() {
    let mut scenario = world().hurt(CREATURE, 30).eventai_row(row(
        509_0211,
        509_0211,
        0,
        EVENT_CREATURE_HP,
        ACTION_FLEE_FOR_ASSIST,
        REPEAT_ONCE,
        [0, 30, 0, 0, 0, 0],
        [0; 3],
    ));

    fire(&mut scenario);
    assert!(
        scenario.rout_ends_ms(CREATURE) > 0,
        "the authored action is the only thing that can open this creature's rout window"
    );

    fire(&mut scenario);

    let legs = scenario.effects();
    assert_eq!(
        legs.len(),
        1,
        "an authored flee moves the creature out of melee"
    );
    assert!(
        legs[0].dest.x < 0.0,
        "the leg must run AWAY from the victim it is breaking off from"
    );
}

#[test]
fn a_repeat_authored_flee_runs_the_creature_again_later_in_the_fight() {
    let mut scenario = world().hurt(CREATURE, 30).eventai_row(row(
        509_0214,
        509_0214,
        0,
        EVENT_CREATURE_HP,
        ACTION_FLEE_FOR_ASSIST,
        REPEAT,
        [0, 30, 15_000, 15_000, 0, 0],
        [0; 3],
    ));

    fire(&mut scenario);
    fire(&mut scenario);

    scenario.advance_clock(15_000_000);
    fire(&mut scenario);
    scenario.advance_clock(5_000_000);
    fire(&mut scenario);

    let flee_legs: Vec<_> = scenario
        .effects()
        .into_iter()
        .filter(|leg| leg.dur_ms > 0 && leg.dest.x < leg.start.x)
        .collect();
    assert!(
        flee_legs.len() >= 2,
        "a later flee in the same fight must write another leg away from the victim"
    );
}

#[test]
fn an_engaged_cast_rule_suppresses_only_its_subject_even_when_the_condition_is_false() {
    let scripted = CREATURE + 10;
    let mut scenario = world()
        .creature(scripted, point(1.0))
        .entry(scripted, ENTRY + 2)
        .attacking(scripted, TARGET)
        .lone_spell(CREATURE, 120)
        .lone_spell(scripted, 121)
        .eventai_row(row(
            509_0112,
            509_0112,
            0,
            EVENT_CREATURE_HP,
            ACTION_CAST,
            REPEAT_ONCE,
            [0, 0, 0, 0, 0, 0],
            [112, 0, 0],
        ));

    fire(&mut scenario);

    assert_eq!(scenario.casts(), vec![(scripted, 121, TARGET)]);
}

#[test]
fn out_of_combat_cast_rules_do_not_suppress_flat_cast() {
    let mut rule = condition_rule(
        509_01121,
        EventCondition::TimedOutOfCombat(TimeWindow {
            min_ms: 0,
            max_ms: 0,
        }),
    );
    rule.instructions = vec![CreatureInstruction::Cast(CastInstruction {
        spell_id: 112,
        target: InstructionTarget::CurrentOpponent,
        interrupt_previous: false,
        start_mode: SpellStartMode::Direct,
        caster_role: SpellCasterRole::Actor,
        target_role: SpellTargetRole::Selected,
        aura_absent: false,
        character_only: false,
        target_must_be_casting: false,
        main_spell: false,
        distance_after_start: false,
    })];
    let subject = EventAiSubject::Entry(ENTRY);
    let definition = EventAiDefinition {
        subject,
        revision: normalized_revision(subject, std::slice::from_ref(&rule)),
        rules: vec![rule],
    };
    let mut scenario = world()
        .lone_spell(CREATURE, 120)
        .eventai_native_definition(definition);

    fire(&mut scenario);

    assert_eq!(scenario.casts(), vec![(CREATURE, 120, TARGET)]);
}

#[test]
fn sight_visits_the_standing_cell_before_a_nearer_player_across_the_boundary() {
    let mut rule = condition_rule(509_01123, EventCondition::OutOfCombatSightAny(20));
    rule.instructions = vec![CreatureInstruction::Emote(EmoteInstruction {
        emote_id: 7,
        target: InstructionTarget::Invoker,
    })];
    let subject = EventAiSubject::Entry(ENTRY);
    let definition = EventAiDefinition {
        subject,
        revision: normalized_revision(subject, std::slice::from_ref(&rule)),
        rules: vec![rule],
    };
    let mut scenario = Scenario::new(0)
        .creature(CREATURE, point(1.0))
        .entry(CREATURE, ENTRY)
        .player(TARGET, point(-1.0))
        .player(SECOND_TARGET, point(10.0))
        .eventai_native_definition(definition);
    evaluate(
        &mut scenario,
        EventAiRequest::Cycle {
            scope: &scope(),
            active: &Awake::from_iter([CREATURE]),
        },
    );
    assert_eq!(
        scenario.eventai_emotes(),
        vec![(CREATURE, 0, 7, SECOND_TARGET)]
    );
}

#[test]
fn out_of_combat_sight_filters_conditions_before_choosing_an_invoker() {
    let nearer = TARGET;
    let farther = SECOND_TARGET;
    let quest_entry = 772;
    let mut rule = condition_rule(
        509_01122,
        EventCondition::OutOfCombatSight(OutOfCombatSightCondition {
            require_non_hostile: false,
            max_range_yd: 20,
            character_only: true,
            predicate: EventPredicate::QuestTaken(QuestTakenPredicate { quest_entry }),
        }),
    );
    rule.instructions = vec![CreatureInstruction::Emote(EmoteInstruction {
        emote_id: 7,
        target: InstructionTarget::Invoker,
    })];
    let subject = EventAiSubject::Entry(ENTRY);
    let definition = EventAiDefinition {
        subject,
        revision: normalized_revision(subject, std::slice::from_ref(&rule)),
        rules: vec![rule],
    };
    let mut scenario = Scenario::new(0)
        .creature(CREATURE, point(0.0))
        .entry(CREATURE, ENTRY)
        .player(nearer, point(2.0))
        .player(farther, point(4.0))
        .at_war(BEASTS, ALLIANCE)
        .eventai_quest_taken(farther, quest_entry)
        .eventai_native_definition(definition);

    let active = Awake::from_iter([CREATURE]);
    let scope = scope();
    evaluate(
        &mut scenario,
        EventAiRequest::Cycle {
            scope: &scope,
            active: &active,
        },
    );

    assert_eq!(scenario.eventai_emotes(), vec![(CREATURE, 0, 7, farther)]);
}

#[test]
fn stealth_alert_addresses_the_moving_player_and_rearms_without_aggro() {
    let mut rule = condition_rule(705301, EventCondition::OnStealthAlert);
    rule.execution = ExecutionPolicy::ScriptEvent(ScriptEventPolicy {
        not_casting: false,
        check_result: false,
        predicate: EventPredicate::Always,
    });
    rule.selection = InstructionSelection::CommandLists(CommandLists {
        ends: vec![1],
        abort_on_failure: vec![],
        random: false,
    });
    rule.recurrence = RecurrencePolicy::Repeat(TimeWindow {
        min_ms: 10_000,
        max_ms: 10_000,
    });
    rule.instructions
        .push(CreatureInstruction::Speak(SpeakInstruction {
            mode: SpeechMode::Say,
            broadcast_ids: vec![3092],
            legacy_text: String::new(),
            target: InstructionTarget::ProvidedTarget,
        }));
    let subject = EventAiSubject::Entry(7053);
    let mut scenario = wolf_and_player(p(4.0, 0.0, 10.0))
        .entry(WOLF, 7053)
        .stealthed(HUNTER)
        .eventai_broadcast(
            3092,
            "You cannot hide from me, rogue. I can smell your fear.",
            0,
        )
        .eventai_native_definition(EventAiDefinition {
            subject,
            revision: normalized_revision(subject, std::slice::from_ref(&rule)),
            rules: vec![rule],
        });

    fire(&mut scenario);
    assert!(scenario.eventai_speech_targets().is_empty());
    let mut scenario = scenario.tweak_player(HUNTER, |player| player.moving = true);
    fire(&mut scenario);
    assert_eq!(scenario.eventai_speech_targets(), [(WOLF, HUNTER)]);
    scenario.advance_clock(9_999_000);
    fire(&mut scenario);
    assert_eq!(scenario.eventai_speech_targets(), [(WOLF, HUNTER)]);
    scenario.advance_clock(1_000);
    fire(&mut scenario);
    assert_eq!(scenario.eventai_speech_targets(), [(WOLF, HUNTER); 2]);
    assert!(scenario.pulls().is_empty());
}

#[test]
fn a_once_only_movement_event_rearms_on_aggro_instead_of_combat_exit() {
    let subject = EventAiSubject::Entry(ENTRY);
    let arrival = MovementInform::Point(1);
    let mut rule = condition_rule(29, EventCondition::OnMovementInform(arrival));
    rule.execution = ExecutionPolicy::ScriptEvent(ScriptEventPolicy {
        not_casting: false,
        check_result: false,
        predicate: EventPredicate::Always,
    });
    rule.selection = InstructionSelection::CommandLists(CommandLists {
        ends: vec![2],
        abort_on_failure: vec![],
        random: false,
    });
    rule.instructions
        .push(CreatureInstruction::Emote(EmoteInstruction {
            emote_id: 7,
            target: InstructionTarget::SelfActor,
        }));
    rule.instructions.push(CreatureInstruction::CombatStop(
        InstructionTarget::SelfActor,
    ));
    let mut scenario = world().eventai_native_definition(EventAiDefinition {
        subject,
        revision: normalized_revision(subject, std::slice::from_ref(&rule)),
        rules: vec![rule],
    });

    scenario.movement_inform(CREATURE, arrival);
    assert_eq!(scenario.eventai_emotes().len(), 1);
    assert!(!scenario.eventai_is_engaged(CREATURE));
    scenario.movement_inform(CREATURE, arrival);
    assert_eq!(scenario.eventai_emotes().len(), 1);
    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);
    scenario.movement_inform(CREATURE, arrival);
    assert_eq!(scenario.eventai_emotes().len(), 2);
}

#[test]
fn any_reaction_sight_tests_the_visible_invoker_before_selecting_the_warning_target() {
    // The newest creature comes first, and its condition does not hold.
    const REFUSED: u64 = 8_105;
    for faction in [BEASTS, ALLIANCE] {
        let mut rule = condition_rule(143_202, EventCondition::OutOfCombatSightAny(50));
        rule.execution = ExecutionPolicy::ScriptEvent(ScriptEventPolicy {
            not_casting: false,
            check_result: false,
            predicate: EventPredicate::Condition(3322),
        });
        rule.selection = InstructionSelection::CommandLists(CommandLists {
            ends: vec![1],
            abort_on_failure: vec![],
            random: false,
        });
        rule.instructions = vec![CreatureInstruction::Speak(SpeakInstruction {
            mode: SpeechMode::Say,
            broadcast_ids: vec![12366],
            legacy_text: String::new(),
            target: InstructionTarget::ProvidedTarget,
        })];
        let subject = EventAiSubject::Entry(ENTRY);
        let definition = EventAiDefinition {
            subject,
            revision: normalized_revision(subject, std::slice::from_ref(&rule)),
            rules: vec![rule],
        };
        let mut scenario = Scenario::new(0)
            .creature(CREATURE, point(0.0))
            .entry(CREATURE, ENTRY)
            .player(TARGET, point(1.0))
            .creature(FRIEND, point(2.0))
            .wall_between(CREATURE, FRIEND)
            .creature(REFUSED, point(3.0))
            .creature(SECOND_TARGET, point(4.0))
            .entry(SECOND_TARGET, 16394)
            .faction(SECOND_TARGET, faction)
            .at_war(BEASTS, ALLIANCE)
            .eventai_condition_held(3322, Some(FRIEND))
            .eventai_condition_held(3322, Some(SECOND_TARGET))
            .eventai_broadcast(12366, "Scourge spotted nearby!", 0)
            .eventai_native_definition(definition);

        evaluate(
            &mut scenario,
            EventAiRequest::Cycle {
                scope: &scope(),
                active: &Awake::from_iter([CREATURE]),
            },
        );

        assert_eq!(
            scenario.eventai_speech_targets(),
            [(CREATURE, SECOND_TARGET)]
        );
        assert_eq!(
            scenario.eventai_rays(),
            [(CREATURE, SECOND_TARGET)],
            "a unit that fails the condition costs no ray"
        );
    }
}

#[test]
fn edge_cast_rows_do_not_suppress_the_default_rotation() {
    let edge = row(
        509_0310,
        310,
        0,
        EVENT_ON_DEATH,
        ACTION_CAST,
        REPEAT_ONCE,
        [0; 6],
        [310, 0, 0],
    );
    let mut scenario = world().lone_spell(CREATURE, 120).eventai_row(edge);

    fire(&mut scenario);

    assert_eq!(
        scenario.casts(),
        vec![(CREATURE, 120, TARGET)],
        "an on-death or on-spawn cast does not silence the rotation"
    );
}

#[test]
fn an_accepted_eventai_cast_replaces_template_casting_for_its_lifecycle() {
    let mut scenario = Scenario::new(0)
        .creature(CREATURE, point(0.0))
        .entry(CREATURE, ENTRY)
        .player(TARGET, point(20.0))
        .at_war(BEASTS, ALLIANCE)
        .attacking(CREATURE, TARGET)
        .caster(CREATURE, 30.0)
        .rotation_line(CREATURE, 120, CastWhen::Always, 1)
        .eventai_row(row(
            509_0113,
            509_0113,
            0,
            EVENT_CREATURE_HP,
            ACTION_CAST,
            REPEAT_ONCE,
            [100, 100, 0, 0, 0, 0],
            [113, 0, 0],
        ));

    fire(&mut scenario);

    assert_eq!(scenario.casts(), vec![(CREATURE, 113, TARGET)]);
    assert!(
        scenario.has_leg(CREATURE),
        "an accepted EventAI cast removes the template hold range for this lifecycle"
    );

    scenario.advance_clock(500_000);
    scenario.casts.borrow_mut().clear();
    fire(&mut scenario);

    assert!(scenario.casts().is_empty());

    scenario.advance_clock(500_000);
    scenario.eventai_rule_state.borrow_mut().remove(&CREATURE);
    scenario
        .eventai_creature_state
        .borrow_mut()
        .remove(&CREATURE);
    scenario.eventai_rows.borrow_mut().clear();
    fire(&mut scenario);

    assert_eq!(scenario.casts(), vec![(CREATURE, 120, TARGET)]);
}

#[test]
fn guid_cast_acceptance_does_not_suppress_an_entry_peer() {
    let peer = CREATURE + 30;
    let mut cast = row(
        509_0114,
        509_0114,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [100, 100, 0, 0, 0, 0],
        [114, 0, 0],
    );
    cast.creature_entry = 0;
    cast.creature_guid = CREATURE;
    let mut scenario = world()
        .creature(peer, point(1.0))
        .entry(peer, ENTRY)
        .attacking(peer, TARGET)
        .lone_spell(CREATURE, 120)
        .rotation_line(peer, 122, CastWhen::Always, 1)
        .eventai_row(cast);

    fire(&mut scenario);

    assert_eq!(
        scenario.casts(),
        vec![(CREATURE, 114, TARGET), (peer, 122, TARGET)]
    );
}

#[test]
fn an_unscripted_creature_keeps_the_same_cycle_state_and_effects() {
    let mut unrelated = row(
        509_0320,
        320,
        0,
        EVENT_CREATURE_HP,
        ACTION_CAST,
        REPEAT_ONCE,
        [0, 100, 0, 0, 0, 0],
        [320, 0, 0],
    );
    unrelated.creature_entry = ENTRY + 99;
    let mut baseline = world().lone_spell(CREATURE, 120);
    let mut with_catalogue = world().lone_spell(CREATURE, 120).eventai_row(unrelated);

    let baseline_tick = baseline.tick(true, scope());
    let catalogue_tick = with_catalogue.tick(true, scope());
    let baseline_outcome = run_cycle(&mut baseline, baseline_tick);
    let catalogue_outcome = run_cycle(&mut with_catalogue, catalogue_tick);

    assert_eq!(baseline_outcome.awake, catalogue_outcome.awake);
    assert_eq!(
        baseline_outcome.rows_visited,
        catalogue_outcome.rows_visited
    );
    assert_eq!(baseline.snapshot(), with_catalogue.snapshot());
    assert_eq!(baseline.victims(), with_catalogue.victims());
    assert_eq!(baseline.casts(), with_catalogue.casts());
    assert_eq!(baseline.effects(), with_catalogue.effects());
}

fn command_list_emotes(mut rule: EventAiRule, held: bool) -> Vec<u32> {
    rule.execution = ExecutionPolicy::ScriptEvent(ScriptEventPolicy {
        not_casting: false,
        check_result: false,
        predicate: EventPredicate::Always,
    });
    for emote_id in [7, 8] {
        rule.instructions
            .push(CreatureInstruction::Emote(EmoteInstruction {
                emote_id,
                target: InstructionTarget::CurrentOpponent,
            }));
    }
    let subject = EventAiSubject::Entry(ENTRY);
    let definition = EventAiDefinition {
        subject,
        revision: normalized_revision(subject, std::slice::from_ref(&rule)),
        rules: vec![rule],
    };
    let mut scenario = world().rooted(TARGET).eventai_native_definition(definition);
    if held {
        scenario = scenario.eventai_condition_held(2428, Some(TARGET));
    }
    fire(&mut scenario);
    scenario
        .eventai_emotes()
        .iter()
        .map(|event| event.2)
        .collect()
}

#[test]
fn termination_stops_only_the_current_action_list_without_an_abort_flag() {
    for (held, when_false, expected) in [
        (true, false, vec![8]),
        (false, false, vec![7, 8]),
        (true, true, vec![7, 8]),
        (false, true, vec![8]),
    ] {
        let mut rule = condition_rule(509_03037, EventCondition::TargetRooted);
        rule.selection = InstructionSelection::CommandLists(CommandLists {
            ends: vec![2, 3],
            abort_on_failure: vec![],
            random: false,
        });
        rule.instructions
            .push(CreatureInstruction::TerminateCondition(
                TerminateCondition {
                    condition_id: 2428,
                    fail_quest: 0,
                    when_false,
                },
            ));
        assert_eq!(command_list_emotes(rule, held), expected);
    }
}

#[test]
fn a_failed_command_condition_skips_only_its_step_unless_marked_to_abort() {
    for (held, abort, expected) in [
        (false, false, vec![8]),
        (false, true, vec![]),
        (true, true, vec![7, 8]),
    ] {
        let mut rule = condition_rule(509_03036, EventCondition::TargetRooted);
        rule.selection = InstructionSelection::GuardedLists(GuardedLists {
            lists: CommandLists {
                ends: vec![2],
                abort_on_failure: if abort { vec![0] } else { vec![] },
                random: false,
            },
            conditions: vec![2428, 0],
        });
        assert_eq!(command_list_emotes(rule, held), expected);
    }
}

#[test]
fn a_charge_condition_checks_the_selected_enemy_instead_of_the_current_victim() {
    for eligible in [TARGET, SECOND_TARGET] {
        let mut rule = condition_rule(
            1597601,
            EventCondition::CreatureHealth(CreatureHealthCondition {
                min_pct: 0,
                max_pct: 100,
                allow_out_of_combat: false,
            }),
        );
        rule.selection = InstructionSelection::GuardedLists(GuardedLists {
            lists: CommandLists {
                ends: vec![1],
                abort_on_failure: vec![],
                random: false,
            },
            conditions: vec![500],
        });
        rule.instructions
            .push(CreatureInstruction::Cast(CastInstruction {
                spell_id: 28431,
                target: InstructionTarget::FarthestHostile,
                interrupt_previous: false,
                start_mode: SpellStartMode::Direct,
                caster_role: SpellCasterRole::Actor,
                target_role: SpellTargetRole::Selected,
                aura_absent: false,
                character_only: false,
                target_must_be_casting: false,
                main_spell: false,
                distance_after_start: false,
            }));
        let subject = EventAiSubject::Entry(ENTRY);
        let definition = EventAiDefinition {
            subject,
            revision: normalized_revision(subject, std::slice::from_ref(&rule)),
            rules: vec![rule],
        };
        let mut scenario = world()
            .player(SECOND_TARGET, point(15.0))
            .threat(CREATURE, TARGET, 100)
            .threat(CREATURE, SECOND_TARGET, 10)
            .spell_range(28431, 30)
            .eventai_condition_held(500, Some(eligible))
            .eventai_native_definition(definition);
        fire(&mut scenario);
        if eligible == SECOND_TARGET {
            assert_eq!(scenario.casts(), vec![(CREATURE, 28431, SECOND_TARGET)]);
        } else {
            assert!(scenario.casts().is_empty());
        }
    }
}
