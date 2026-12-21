use super::*;
use crate::creatures::eventai::*;

const CREATURE: u64 = 8_401;
const ALLY: u64 = 8_402;
const TARGET: u64 = 8_403;
const ENTRY: u32 = 940;
const GUARDIAN_ENTRY: u32 = 941;
const OTHER_GUARDIAN_ENTRY: u32 = 942;

fn point(x: f32) -> Point {
    Point { x, y: 0.0, z: 0.0 }
}

fn world() -> Scenario {
    Scenario::new(1_000_000)
        .creature(CREATURE, point(0.0))
        .entry(CREATURE, ENTRY)
        .player(TARGET, point(2.0))
        .at_war(BEASTS, ALLIANCE)
}

fn definition(
    subject: EventAiSubject,
    source_rule_id: u64,
    selection: InstructionSelection,
    instructions: Vec<CreatureInstruction>,
) -> EventAiDefinition {
    let rule = EventAiRule {
        source_rule_id,
        event: EventCondition::OnAggro,
        chance_pct: 100,
        allowed_phases: PhaseSet { bits: u32::MAX },
        recurrence: RecurrencePolicy::Once,
        selection,
        execution: ExecutionPolicy::Ordinary,
        posture: PostureAdmission::Any,
        instructions,
    };
    EventAiDefinition {
        subject,
        revision: normalized_revision(subject, std::slice::from_ref(&rule)),
        rules: vec![rule],
    }
}

fn dispatch(scenario: &mut Scenario, creature_guid: u64) {
    evaluate(
        scenario,
        EventAiRequest::Edge(EventContext {
            current_target_guid: Some(TARGET),
            invoker_guid: Some(TARGET),
            engaged: true,
            ..EventContext::empty(EventKind::OnAggro, creature_guid, 1_000)
        }),
    );
}

#[test]
fn summon_limit_counts_only_temporary_neighbors_and_the_child_runs_its_own_route() {
    use crate::creatures::eventai::mobility::SummonDespawn;
    let summon = RuledSummonInstruction {
        creature_entry: GUARDIAN_ENTRY,
        summon_location_id: 7,
        target: InstructionTarget::SelfActor,
        despawn: SummonDespawn::TimedOrDead,
    };
    let limited = CreatureInstruction::LimitedSummon(LimitedSummon {
        summon,
        count: 1,
        radius: 100,
    });
    let rules = definition(
        EventAiSubject::Entry(ENTRY),
        1,
        InstructionSelection::All,
        vec![
            limited.clone(),
            limited,
            CreatureInstruction::RunningSummon(RunningSummon {
                summon: RuledSummonInstruction {
                    creature_entry: OTHER_GUARDIAN_ENTRY,
                    despawn: SummonDespawn::TimedCombatOrCorpse,
                    ..summon
                },
                relay_id: 915701,
                catalogue_version: 42,
            }),
        ],
    );
    let mut scenario = world()
        .creature(ALLY, point(1.))
        .entry(ALLY, GUARDIAN_ENTRY)
        .eventai_template(GUARDIAN_ENTRY)
        .eventai_template(OTHER_GUARDIAN_ENTRY)
        .eventai_summon(7, point(2.), 0., 150_000)
        .rolls([0])
        .eventai_native_definition(rules);
    dispatch(&mut scenario, CREATURE);
    let summoned = scenario.eventai_summoned_guids();
    assert_eq!(summoned.len(), 2);
    let starts = scenario.eventai_relay_starts.borrow();
    assert_eq!(starts.len(), 1);
    let (id, actor, _, _) = starts[0];
    assert_eq!(id, 915701);
    assert!(summoned.contains(&actor));
    assert_eq!(
        scenario.creatures.borrow()[&actor].entry,
        OTHER_GUARDIAN_ENTRY
    );
}

#[test]
fn script_events_match_both_fields_before_spending_once_or_repeat_rules() {
    let mut ai = definition(
        EventAiSubject::Entry(ENTRY),
        183602,
        InstructionSelection::All,
        vec![CreatureInstruction::CheckedIncrementPhase(
            IncrementPhaseInstruction { amount: 1 },
        )],
    );
    ai.rules[0].event = EventCondition::OnScriptEvent(ScriptEventCondition { id: 5862, data: 1 });
    let mut guard = ai.rules[0].clone();
    guard.source_rule_id = 492201;
    guard.event = EventCondition::OnScriptEvent(ScriptEventCondition { id: 4400, data: 1 });
    guard.recurrence = RecurrencePolicy::RepeatOnEvent;
    ai.rules.push(guard);
    ai.revision = normalized_revision(ai.subject, &ai.rules);
    let mut scenario = world().eventai_native_definition(ai);
    for (id, data, expected) in [
        (5862, 0, 0),
        (0, 1, 0),
        (5862, 1, 1),
        (5862, 1, 1),
        (4400, 1, 2),
        (4400, 1, 3),
    ] {
        evaluate(
            &mut scenario,
            EventAiRequest::Edge(EventContext::empty(
                EventKind::OnScriptEvent(ScriptEventCondition { id, data }),
                CREATURE,
                1_000,
            )),
        );
        assert_eq!(scenario.eventai_creature_state(CREATURE).phase, expected);
    }
}

#[test]
fn nandos_counts_each_nonleader_death_and_filters_named_leaders() {
    let mut ai = definition(
        EventAiSubject::Entry(ENTRY),
        392707,
        InstructionSelection::All,
        vec![CreatureInstruction::CheckedIncrementPhase(
            IncrementPhaseInstruction { amount: 1 },
        )],
    );
    ai.rules[0].event = EventCondition::OnGroupMemberDied(GroupDeathCondition {
        creature_entry: 0,
        is_leader: false,
    });
    ai.rules[0].recurrence = RecurrencePolicy::RepeatOnEvent;
    let mut named = ai.rules[0].clone();
    named.source_rule_id = 392708;
    named.event = EventCondition::OnGroupMemberDied(GroupDeathCondition {
        creature_entry: 3927,
        is_leader: true,
    });
    ai.rules.push(named);
    ai.revision = normalized_revision(ai.subject, &ai.rules);
    let mut scenario = world().eventai_native_definition(ai);
    for (index, (entry, leader, expected)) in [
        (10, false, 1),
        (11, false, 2),
        (12, false, 3),
        (13, false, 4),
        (14, true, 4),
        (3927, true, 5),
    ]
    .into_iter()
    .enumerate()
    {
        evaluate(
            &mut scenario,
            EventAiRequest::Edge(EventContext {
                invoker_guid: Some(9000 + index as u64),
                creature_entry: Some(entry),
                ..EventContext::empty(EventKind::OnGroupMemberDied(leader), CREATURE, 1_000)
            }),
        );
        assert_eq!(scenario.eventai_creature_state(CREATURE).phase, expected);
    }
}

#[test]
fn combat_stop_fires_leave_before_reset_and_only_clears_the_sources_threat() {
    let mut rules = definition(
        EventAiSubject::Entry(ENTRY),
        1,
        InstructionSelection::All,
        vec![
            CreatureInstruction::SetPhase(SetPhaseInstruction { phase: 1 }),
            CreatureInstruction::CombatStop(InstructionTarget::SelfActor),
            CreatureInstruction::CheckedIncrementPhase(IncrementPhaseInstruction { amount: 1 }),
        ],
    );
    let mut leave = rules.rules[0].clone();
    leave.source_rule_id = 2;
    leave.event = EventCondition::OnLeaveCombat;
    leave.allowed_phases.bits = 1 << 1;
    leave.instructions = vec![CreatureInstruction::ForceDespawn(ForceDespawnInstruction {
        delay_ms: 1,
    })];
    rules.rules.push(leave);
    rules.revision = normalized_revision(rules.subject, &rules.rules);
    let mut scenario = world()
        .creature(ALLY, point(3.0))
        .attacking(CREATURE, TARGET)
        .attacking(ALLY, CREATURE)
        .threat(CREATURE, TARGET, 10)
        .threat(ALLY, CREATURE, 20)
        .eventai_native_definition(rules);
    scenario.casting.borrow_mut().insert(CREATURE, 20815);
    scenario.channeling.borrow_mut().insert(CREATURE, 22313);
    dispatch(&mut scenario, CREATURE);
    assert_eq!(
        scenario.eventai_forced_despawns.borrow().as_slice(),
        [(CREATURE, 1)]
    );
    assert_eq!(scenario.eventai_creature_state(CREATURE).phase, 2);
    assert!(scenario.fights.borrow().is_empty());
    assert!(!scenario.eventai_is_casting(CREATURE));
    assert!(!scenario.eventai_is_evading(CREATURE));
    assert_eq!(scenario.threat_value(CREATURE, TARGET), None);
    assert_eq!(scenario.threat_value(ALLY, CREATURE), Some(20));
}

#[test]
fn combat_stop_uses_the_original_target_and_leaves_an_idle_source_alone() {
    let mut scenario = world()
        .attacking(CREATURE, TARGET)
        .eventai_native_definition(definition(
            EventAiSubject::Entry(ENTRY),
            1,
            InstructionSelection::All,
            vec![
                CreatureInstruction::CombatStop(InstructionTarget::SelfActor),
                CreatureInstruction::CombatStop(InstructionTarget::ProvidedTarget),
            ],
        ));
    scenario.enter_combat(TARGET);
    scenario.casting.borrow_mut().insert(TARGET, 20815);
    dispatch(&mut scenario, CREATURE);
    assert!(!scenario.in_combat(TARGET));
    assert!(!scenario.eventai_is_casting(TARGET));

    scenario.casting.borrow_mut().insert(CREATURE, 20815);
    dispatch(&mut scenario, CREATURE);
    assert!(scenario.eventai_is_casting(CREATURE));
    assert_eq!(scenario.unflagged(), [CREATURE, TARGET]);
}

#[test]
fn hendel_respawns_only_the_named_sentry_and_respects_even_alive() {
    for (dead, even_alive) in [(true, false), (false, false), (false, true)] {
        let rule = definition(
            EventAiSubject::Entry(ENTRY),
            496603,
            InstructionSelection::All,
            vec![CreatureInstruction::RespawnCreature(RespawnInstruction {
                spawn_guid: ALLY,
                even_alive,
            })],
        );
        let mut scenario = world()
            .creature(ALLY, point(1.0))
            .hurt(ALLY, 1)
            .hurt(CREATURE, 50)
            .eventai_native_definition(rule);
        if dead {
            scenario.corpses.borrow_mut().insert(ALLY);
        }
        let actor = scenario.eventai_unit(CREATURE).unwrap();
        dispatch(&mut scenario, CREATURE);
        let sentry = scenario.eventai_unit(ALLY).unwrap();
        assert!(!sentry.dead);
        assert_eq!(
            sentry.health,
            if dead || even_alive {
                sentry.max_health
            } else {
                1
            }
        );
        assert_eq!(
            scenario.eventai_unit(CREATURE).unwrap().health,
            actor.health
        );
    }
}

#[test]
fn mograines_first_fall_strips_only_his_own_auras() {
    let rule = definition(
        EventAiSubject::Entry(ENTRY),
        397605,
        InstructionSelection::All,
        vec![CreatureInstruction::RemoveAura(RemoveAuraInstruction {
            spell_id: 0,
            target: InstructionTarget::SelfActor,
        })],
    );
    let mut scenario = world().eventai_native_definition(rule);
    scenario
        .auras
        .borrow_mut()
        .extend([(CREATURE, 8990), (CREATURE, 42), (TARGET, 42)]);
    dispatch(&mut scenario, CREATURE);
    assert!(!scenario.eventai_has_aura(CREATURE, 8990));
    assert!(!scenario.eventai_has_aura(CREATURE, 42));
    assert!(scenario.eventai_has_aura(TARGET, 42));
}

#[test]
fn lumbering_horror_gains_aura_of_fear_without_interrupting_or_casting_at_its_victim() {
    let rule = definition(
        EventAiSubject::Entry(ENTRY),
        1469704,
        InstructionSelection::All,
        vec![CreatureInstruction::AddAura(ScriptAura {
            spell_id: 28313,
            flags: 8,
            target: InstructionTarget::SelfActor,
        })],
    );
    let mut scenario = world().eventai_native_definition(rule);
    scenario.casting.borrow_mut().insert(CREATURE, 20815);
    dispatch(&mut scenario, CREATURE);
    assert!(scenario.eventai_has_aura(CREATURE, 28313));
    assert!(!scenario.eventai_has_aura(TARGET, 28313));
    assert_eq!(scenario.casting.borrow().get(&CREATURE), Some(&20815));
}

#[test]
fn interrupt_casts_filters_each_source_slot_and_continues_even_without_a_match() {
    for (spell, casting, channeling) in [
        (0, false, false),
        (20815, false, true),
        (22313, true, false),
        (42, true, true),
    ] {
        let rule = definition(
            EventAiSubject::Entry(ENTRY),
            1,
            InstructionSelection::All,
            vec![
                CreatureInstruction::InterruptCasts(spell),
                CreatureInstruction::SetPhase(SetPhaseInstruction { phase: 1 }),
            ],
        );
        let mut scenario = world().eventai_native_definition(rule);
        scenario.casting.borrow_mut().insert(CREATURE, 20815);
        scenario.channeling.borrow_mut().insert(CREATURE, 22313);
        scenario.casting.borrow_mut().insert(TARGET, 20815);
        dispatch(&mut scenario, CREATURE);
        assert_eq!(scenario.casting.borrow().contains_key(&CREATURE), casting);
        assert_eq!(
            scenario.channeling.borrow().contains_key(&CREATURE),
            channeling
        );
        assert!(scenario.casting.borrow().contains_key(&TARGET));
        assert_eq!(scenario.eventai_creature_state(CREATURE).phase, 1);
    }
}

#[test]
fn a_delayed_interruption_still_ends_the_channel_and_continues() {
    let rule = definition(
        EventAiSubject::Entry(ENTRY),
        1,
        InstructionSelection::All,
        vec![
            CreatureInstruction::InterruptDelayedCasts(0),
            CreatureInstruction::SetPhase(SetPhaseInstruction { phase: 1 }),
        ],
    );
    let mut scenario = world().eventai_native_definition(rule);
    scenario.channeling.borrow_mut().insert(CREATURE, 13236);
    dispatch(&mut scenario, CREATURE);
    assert!(!scenario.channeling.borrow().contains_key(&CREATURE));
    assert_eq!(scenario.eventai_creature_state(CREATURE).phase, 1);
}

#[test]
fn a_follow_command_follows_the_provided_target() {
    let follow = FollowInstruction {
        offset_bits: 5.0f32.to_bits(),
        angle_bits: 0,
        random_angle: true,
    };
    let rule = definition(
        EventAiSubject::Entry(ENTRY),
        1,
        InstructionSelection::All,
        vec![CreatureInstruction::Follow(follow)],
    );
    let mut scenario = world().eventai_native_definition(rule);
    dispatch(&mut scenario, CREATURE);
    assert_eq!(
        scenario.followed.borrow().get(&CREATURE),
        Some(&(TARGET, follow))
    );
}

#[test]
fn update_entry_keeps_the_original_ai_and_its_phase() {
    let original = definition(
        EventAiSubject::Entry(ENTRY),
        1,
        InstructionSelection::All,
        vec![
            CreatureInstruction::UpdateCreatureTemplate(GUARDIAN_ENTRY),
            CreatureInstruction::SetPhase(SetPhaseInstruction { phase: 1 }),
        ],
    );
    let mut scenario = world()
        .eventai_template(GUARDIAN_ENTRY)
        .eventai_native_definition(original);
    let before = scenario.eventai_definition(CREATURE);
    dispatch(&mut scenario, CREATURE);
    assert_eq!(
        scenario.eventai_unit(CREATURE).unwrap().entry,
        GUARDIAN_ENTRY
    );
    assert_eq!(
        scenario.eventai_definition(CREATURE).revision,
        before.revision
    );
    assert_eq!(scenario.eventai_creature_state(CREATURE).phase, 1);
}

#[test]
fn profile_actions_reach_their_named_world_owners() {
    let instructions = vec![
        CreatureInstruction::RandomEmote(RandomEmoteInstruction {
            emote_ids: vec![11, 18, 0],
        }),
        CreatureInstruction::SpawnAtActor(SpawnAtActorInstruction {
            creature_entry: GUARDIAN_ENTRY,
            target: InstructionTarget::CurrentOpponent,
            lifetime_ms: 10_000,
        }),
        CreatureInstruction::RemoveAura(RemoveAuraInstruction {
            spell_id: 8_909,
            target: InstructionTarget::SelfActor,
        }),
        CreatureInstruction::ThrowAiEvent(ThrowAiEventInstruction {
            kind: AiEventKind::CustomA,
            radius_yd: 50,
            target: InstructionTarget::SelfActor,
        }),
        CreatureInstruction::SetStandState(SetStandStateInstruction { stand_state: 7 }),
        CreatureInstruction::SetReactState(SetReactStateInstruction {
            state: CreatureReactState::Defensive,
        }),
        CreatureInstruction::MissingTextTemplateNoEffect(MissingTextTemplateNoEffect {
            template_id: 99_999,
        }),
        CreatureInstruction::ForceDespawn(ForceDespawnInstruction { delay_ms: 3_000 }),
    ];
    let mut scenario = world()
        .eventai_template(GUARDIAN_ENTRY)
        .rolls([1])
        .eventai_native_definition(definition(
            EventAiSubject::Entry(ENTRY),
            1,
            InstructionSelection::All,
            instructions,
        ));
    scenario.auras.borrow_mut().insert((CREATURE, 8_909));

    dispatch(&mut scenario, CREATURE);

    assert_eq!(scenario.eventai_emotes(), vec![(CREATURE, 0, 18, 0)]);
    assert!(!scenario.auras.borrow().contains(&(CREATURE, 8_909)));
    assert_eq!(
        scenario.eventai_ai_events.borrow().as_slice(),
        [(CREATURE, CREATURE, AiEventKind::CustomA, 50)]
    );
    assert_eq!(
        scenario.eventai_stand_states.borrow().get(&CREATURE),
        Some(&7)
    );
    assert_eq!(
        scenario.eventai_react_states.borrow().get(&CREATURE),
        Some(&CreatureReactState::Defensive)
    );
    assert_eq!(
        scenario.eventai_forced_despawns.borrow().as_slice(),
        [(CREATURE, 3_000)]
    );
    assert!(scenario.creatures.borrow().contains_key(&CREATURE));

    let summoned = scenario.eventai_summoned_guids();
    let [summon] = summoned.as_slice() else {
        panic!("expected one owned spawn");
    };
    assert_eq!(scenario.creatures.borrow()[summon].entry, GUARDIAN_ENTRY);
    assert_eq!(scenario.creatures.borrow()[summon].at, point(0.0));
    assert!(scenario
        .fights
        .borrow()
        .iter()
        .any(|fight| fight.attacker == *summon && fight.victim == TARGET));
}

#[test]
fn a_script_orders_only_its_own_guardian_to_stay_then_follow() {
    use crate::creatures::pet::ScriptPetCommand;
    let mut scenario = Scenario::new(1_000_000)
        .player(TARGET, point(0.0))
        .pet(CREATURE, TARGET, point(20.0))
        .entry(CREATURE, ENTRY)
        .pet(ALLY, TARGET, point(20.0));
    for (id, state, expected) in [
        (1, ScriptPetCommand::Stay, PetOrder::Stay(point(20.0))),
        (2, ScriptPetCommand::Follow, PetOrder::Follow),
    ] {
        scenario.replace_eventai_definition(definition(
            EventAiSubject::Entry(ENTRY),
            id,
            InstructionSelection::All,
            vec![CreatureInstruction::SetCommandState(state)],
        ));
        dispatch(&mut scenario, CREATURE);
        let pets = scenario.pets(&catch_all(), &[CREATURE, ALLY]);
        assert_eq!(pets[0].command, expected);
        assert_eq!(pets[1].command, PetOrder::Follow);
        let tick = scenario.tick(true, catch_all());
        pet_behavior(&mut scenario, &tick, &[CREATURE]);
        assert_eq!(
            scenario.effects().len(),
            usize::from(expected == PetOrder::Follow)
        );
    }
}

#[test]
fn guardian_removal_reaps_a_spell_pet_and_leaves_an_eventai_summon() {
    const GUARDIAN_GUID: u64 = 8_404;
    let spawn = |entry| {
        CreatureInstruction::SpawnAtActor(SpawnAtActorInstruction {
            creature_entry: entry,
            target: InstructionTarget::SelfActor,
            lifetime_ms: 10_000,
        })
    };
    let mut scenario = world()
        .eventai_template(GUARDIAN_ENTRY)
        .eventai_template(OTHER_GUARDIAN_ENTRY)
        .pet(GUARDIAN_GUID, CREATURE, point(0.0))
        .entry(GUARDIAN_GUID, GUARDIAN_ENTRY)
        .eventai_native_definition(definition(
            EventAiSubject::Entry(ENTRY),
            2,
            InstructionSelection::All,
            vec![
                spawn(OTHER_GUARDIAN_ENTRY),
                CreatureInstruction::RemoveGuardians(RemoveGuardiansInstruction {
                    creature_entry: 0,
                }),
            ],
        ));

    dispatch(&mut scenario, CREATURE);

    let remaining = scenario.eventai_summoned_guids();
    assert_eq!(remaining.len(), 1);
    assert_eq!(
        scenario.creatures.borrow()[&remaining[0]].entry,
        OTHER_GUARDIAN_ENTRY
    );
    assert!(!scenario.creatures.borrow().contains_key(&GUARDIAN_GUID));
}

#[test]
fn immediate_forced_despawn_leaves_no_rule_or_summon_lifetime_state() {
    let mut scenario = world().eventai_native_definition(definition(
        EventAiSubject::Entry(ENTRY),
        3,
        InstructionSelection::All,
        vec![CreatureInstruction::ForceDespawn(ForceDespawnInstruction {
            delay_ms: 0,
        })],
    ));

    dispatch(&mut scenario, CREATURE);

    assert!(!scenario.creatures.borrow().contains_key(&CREATURE));
    assert!(!scenario.eventai_rule_state.borrow().contains_key(&CREATURE));
    assert!(!scenario
        .eventai_summon_expiry
        .borrow()
        .contains_key(&CREATURE));
    assert_eq!(
        scenario.eventai_forced_despawns.borrow().as_slice(),
        [(CREATURE, 0)]
    );
}

#[test]
fn missing_text_no_effect_keeps_random_branch_probability_and_success() {
    let rule = |roll| {
        world()
            .eventai_broadcast(7, "selected", crate::chat::CHAT_SAY)
            .rolls([roll])
            .eventai_native_definition(definition(
                EventAiSubject::Entry(ENTRY),
                4,
                InstructionSelection::RandomOne,
                vec![
                    CreatureInstruction::MissingTextTemplateNoEffect(MissingTextTemplateNoEffect {
                        template_id: 88_888,
                    }),
                    CreatureInstruction::Speak(SpeakInstruction {
                        mode: SpeechMode::Say,
                        broadcast_ids: vec![7],
                        legacy_text: String::new(),
                        target: InstructionTarget::SelfActor,
                    }),
                ],
            ))
    };
    let mut empty = rule(0);
    dispatch(&mut empty, CREATURE);
    assert!(empty.eventai_speech().is_empty());
    assert!(empty
        .eventai_state(CREATURE, 4)
        .is_some_and(|state| state.consumed));

    let mut spoken = rule(1);
    dispatch(&mut spoken, CREATURE);
    assert_eq!(
        spoken.eventai_speech(),
        vec![(CREATURE, crate::chat::CHAT_SAY, "selected".to_string())]
    );
}

#[test]
fn broadcast_text_emote_keeps_its_own_chat_type() {
    let mut scenario = world()
        .eventai_broadcast(7_133, "gestures", crate::chat::CHAT_TEXT_EMOTE)
        .eventai_native_definition(definition(
            EventAiSubject::Entry(ENTRY),
            5,
            InstructionSelection::All,
            vec![CreatureInstruction::Speak(SpeakInstruction {
                mode: SpeechMode::Say,
                broadcast_ids: vec![7_133],
                legacy_text: String::new(),
                target: InstructionTarget::SelfActor,
            })],
        ));

    dispatch(&mut scenario, CREATURE);

    assert_eq!(
        scenario.eventai_speech(),
        vec![(
            CREATURE,
            crate::chat::CHAT_TEXT_EMOTE,
            "gestures".to_string()
        )]
    );
}

#[test]
fn random_home_and_random_current_keep_distinct_anchors() {
    let mut scenario = world().home(CREATURE, point(-8.0), false);
    assert!(EventAiWorld::apply_eventai_movement(
        &mut scenario,
        CREATURE,
        MovementOperation::ReplaceIdle(IdleMovementIntent::RandomAroundHomePosition(
            RandomMovementIntent { radius_yd: 20 },
        )),
    ));
    assert_eq!(
        IdleSink::home_of(&scenario, CREATURE),
        Some(Home {
            at: point(-8.0),
            wanders: true,
            wander_yd: 20.0,
        })
    );

    assert!(EventAiWorld::apply_eventai_movement(
        &mut scenario,
        CREATURE,
        MovementOperation::ReplaceIdle(IdleMovementIntent::RandomAroundCurrentPosition(
            RandomMovementIntent { radius_yd: 7 },
        )),
    ));
    assert_eq!(
        IdleSink::home_of(&scenario, CREATURE),
        Some(Home {
            at: point(0.0),
            wanders: true,
            wander_yd: 7.0,
        })
    );
}

#[test]
fn an_empty_text_action_does_not_cancel_sibling_actions() {
    let mut scenario = world().eventai_native_definition(definition(
        EventAiSubject::Entry(ENTRY),
        700,
        InstructionSelection::All,
        vec![
            CreatureInstruction::EmptyTextNoEffect,
            CreatureInstruction::SetPhase(SetPhaseInstruction { phase: 3 }),
        ],
    ));
    dispatch(&mut scenario, CREATURE);
    assert_eq!(scenario.eventai_creature_state(CREATURE).phase, 3);
}

#[test]
fn a_spell_list_action_changes_only_the_acting_creature() {
    // Necro Knight and Necro Knight Guardian share creature_ai_scripts 1616501.
    let choices = [vec![161650; 33], vec![161651; 33], vec![161652; 34]].concat();
    for (roll, list) in [
        (0, 161650),
        (32, 161650),
        (33, 161651),
        (65, 161651),
        (66, 161652),
        (99, 161652),
    ] {
        let mut rule = definition(
            EventAiSubject::Entry(ENTRY),
            701,
            InstructionSelection::CommandLists(CommandLists {
                ends: vec![1],
                abort_on_failure: Vec::new(),
                random: false,
            }),
            vec![CreatureInstruction::SetSpellList(choices.clone())],
        );
        rule.rules[0].execution = ExecutionPolicy::ScriptEvent(ScriptEventPolicy {
            not_casting: false,
            check_result: false,
            predicate: EventPredicate::Always,
        });
        let mut scenario = world().rolls([roll]).eventai_native_definition(rule);
        dispatch(&mut scenario, CREATURE);
        assert_eq!(
            scenario.eventai_spell_lists,
            HashMap::from([(CREATURE, list)])
        );
    }
}

#[test]
fn archer_actions_disable_melee_and_draw_the_ranged_weapon() {
    let mut scenario = world().eventai_native_definition(definition(
        EventAiSubject::Entry(ENTRY),
        701,
        InstructionSelection::All,
        vec![
            CreatureInstruction::SetAutoAttack(false),
            CreatureInstruction::SetSheath(2),
        ],
    ));
    dispatch(&mut scenario, CREATURE);
    assert_eq!(
        scenario.eventai_auto_attacks.borrow().get(&CREATURE),
        Some(&false)
    );
    assert_eq!(scenario.eventai_sheaths.borrow().get(&CREATURE), Some(&2));
}

#[test]
fn an_initial_pulse_picks_a_nearby_player_only_if_the_creature_has_no_victim() {
    let far = TARGET + 1;
    for (nearby, engaged, expected) in [
        (false, false, None),
        (true, false, Some(TARGET)),
        (true, true, Some(far)),
    ] {
        let mut scenario = world()
            .player(far, point(2_000.0))
            .tweak(CREATURE, |unit| unit.map_id = 36)
            .tweak_player(far, |unit| unit.map_id = 36)
            .tweak_player(TARGET, |unit| {
                unit.map_id = 36;
                if !nearby {
                    unit.at = point(1500.0);
                }
            })
            .eventai_native_definition(definition(
                EventAiSubject::Entry(ENTRY),
                705,
                InstructionSelection::All,
                vec![CreatureInstruction::ZoneCombat],
            ));
        if engaged {
            scenario = scenario.attacking(CREATURE, far);
        }
        dispatch(&mut scenario, CREATURE);
        assert_eq!(scenario.eventai_victim(CREATURE), expected);
        assert_eq!(scenario.threat.borrow().get(&(CREATURE, far)), Some(&0));
    }
}

#[test]
fn a_zone_refresh_skips_engaged_players_and_never_picks_a_victim() {
    let idle = TARGET + 1;
    let pet = TARGET + 2;
    let mut scenario = world()
        .creature(ALLY, point(5.0))
        .attacking(ALLY, TARGET)
        .player(idle, point(1.0))
        .pet(pet, idle, point(2.0))
        .tweak(pet, |unit| unit.map_id = 36)
        .tweak(CREATURE, |unit| unit.map_id = 36)
        .tweak(ALLY, |unit| unit.map_id = 36)
        .tweak_player(TARGET, |unit| unit.map_id = 36)
        .tweak_player(idle, |unit| unit.map_id = 36)
        .eventai_native_definition(definition(
            EventAiSubject::Entry(ENTRY),
            703,
            InstructionSelection::All,
            vec![CreatureInstruction::ZoneCombatRefresh],
        ));
    dispatch(&mut scenario, CREATURE);
    assert_eq!(scenario.threat.borrow().get(&(CREATURE, idle)), Some(&0));
    assert_eq!(scenario.threat.borrow().get(&(CREATURE, pet)), Some(&0));
    assert!(!scenario.threat.borrow().contains_key(&(CREATURE, TARGET)));
    assert_eq!(scenario.eventai_victim(CREATURE), None);
}

#[test]
fn a_script_calls_for_help_against_its_victim_even_when_the_invoker_differs() {
    let victim = TARGET + 1;
    for fighting in [false, true] {
        let mut scenario = world()
            .creature(ALLY, point(3.0))
            .entry(ALLY, ENTRY + 1)
            .player(victim, point(4.0))
            .eventai_native_definition(definition(
                EventAiSubject::Entry(ENTRY),
                704,
                InstructionSelection::All,
                vec![CreatureInstruction::CallForHelp(CallForHelpInstruction {
                    radius_yd: 5,
                })],
            ));
        if fighting {
            scenario = scenario.attacking(CREATURE, victim);
        }
        dispatch(&mut scenario, CREATURE);
        assert_eq!(scenario.eventai_victim(ALLY), fighting.then_some(victim));
    }
}

#[test]
fn a_zone_combat_pulse_keeps_distant_instance_members_in_combat() {
    let far = TARGET + 1;
    let other_instance = TARGET + 2;
    let mut scenario = world()
        .tweak(CREATURE, |unit| {
            unit.map_id = 36;
            unit.instance_id = 91;
        })
        .tweak_player(TARGET, |unit| {
            unit.map_id = 36;
            unit.instance_id = 91;
        })
        .player(far, point(2_000.0))
        .tweak_player(far, |unit| {
            unit.map_id = 36;
            unit.instance_id = 91;
        })
        .player(other_instance, point(1.0))
        .tweak_player(other_instance, |unit| {
            unit.map_id = 36;
            unit.instance_id = 92;
        })
        .eventai_native_definition(definition(
            EventAiSubject::Entry(ENTRY),
            702,
            InstructionSelection::All,
            vec![CreatureInstruction::ZoneCombat],
        ));
    EngageSink::engage(&mut scenario, CREATURE, TARGET, Pull::Noticed);
    assert_eq!(scenario.threat.borrow().get(&(CREATURE, far)), Some(&0));
    assert!(!scenario
        .threat
        .borrow()
        .contains_key(&(CREATURE, other_instance)));
    scenario.now_micros.set(20_000_000);
    let scope = TickScope::CatchAll {
        dedicated: HashSet::new(),
        slice: crate::creatures::TickSlice::WHOLE,
    };
    super::super::combat_entry(&mut scenario, &scope);
    assert_eq!(scenario.combat_flags.borrow().get(&far), Some(&26_000));
}

#[test]
fn a_speech_override_changes_only_that_delivery_of_a_shared_line() {
    let speak = |mode| {
        CreatureInstruction::Speak(SpeakInstruction {
            mode,
            broadcast_ids: vec![7979],
            legacy_text: String::new(),
            target: InstructionTarget::ProvidedTarget,
        })
    };
    let mut scenario = world()
        .eventai_broadcast(7979, "Help!", crate::chat::CHAT_YELL)
        .eventai_native_definition(definition(
            EventAiSubject::Entry(ENTRY),
            1102202,
            InstructionSelection::All,
            vec![speak(SpeechMode::Emote), speak(SpeechMode::Say)],
        ));
    dispatch(&mut scenario, CREATURE);
    assert_eq!(
        scenario.eventai_speech(),
        [
            (CREATURE, crate::chat::CHAT_TEXT_EMOTE, "Help!".into()),
            (CREATURE, crate::chat::CHAT_YELL, "Help!".into()),
        ]
    );
}

#[test]
fn creature_whispers_require_and_keep_a_character_recipient() {
    use lyracore_shared::chat::broadcast_chat::{CREATURE_BOSS_WHISPER, CREATURE_WHISPER};
    for (speech, mode) in [
        (SpeechMode::Whisper, CREATURE_WHISPER),
        (SpeechMode::Say, CREATURE_BOSS_WHISPER),
    ] {
        for (target, delivered) in [
            (InstructionTarget::CurrentOpponent, true),
            (InstructionTarget::SelfActor, false),
        ] {
            let mut scenario = world()
                .eventai_broadcast(11929, "Use the console", mode)
                .eventai_native_definition(definition(
                    EventAiSubject::Entry(ENTRY),
                    703,
                    InstructionSelection::All,
                    vec![CreatureInstruction::Speak(SpeakInstruction {
                        mode: speech,
                        broadcast_ids: vec![11929],
                        legacy_text: String::new(),
                        target,
                    })],
                ));
            dispatch(&mut scenario, CREATURE);
            assert_eq!(!scenario.eventai_speech().is_empty(), delivered);
            if delivered {
                assert_eq!(scenario.eventai_speech()[0].1, mode);
                assert_eq!(scenario.eventai_speech_targets(), vec![(CREATURE, TARGET)]);
            }
        }
    }
}

fn command_list_definition(random: bool, abort_on_failure: Vec<u32>) -> EventAiDefinition {
    let mut result = definition(
        EventAiSubject::Entry(ENTRY),
        90,
        InstructionSelection::CommandLists(CommandLists {
            ends: vec![2, 4],
            abort_on_failure,
            random,
        }),
        vec![
            CreatureInstruction::Emote(EmoteInstruction {
                emote_id: 1,
                target: InstructionTarget::SelfActor,
            }),
            CreatureInstruction::SetPhase(SetPhaseInstruction { phase: 1 }),
            CreatureInstruction::Emote(EmoteInstruction {
                emote_id: 2,
                target: InstructionTarget::SelfActor,
            }),
            CreatureInstruction::SetPhase(SetPhaseInstruction { phase: 2 }),
        ],
    );
    result.rules[0].execution = ExecutionPolicy::ScriptEvent(ScriptEventPolicy {
        not_casting: false,
        check_result: false,
        predicate: EventPredicate::Always,
    });
    result
}

#[test]
fn random_command_list_runs_every_command_in_one_group() {
    let mut scenario = world()
        .rolls([1])
        .eventai_native_definition(command_list_definition(true, vec![]));
    dispatch(&mut scenario, CREATURE);
    assert_eq!(scenario.eventai_emotes(), vec![(CREATURE, 0, 2, CREATURE)]);
    assert_eq!(scenario.eventai_creature_state(CREATURE).phase, 2);
}

#[test]
fn failed_command_aborts_its_list_and_retry_leaves_the_other_list_effects() {
    let mut definition = command_list_definition(false, vec![0]);
    definition.rules[0].instructions[0] =
        CreatureInstruction::AttackStart(InstructionTarget::Spawner);
    definition.rules[0].execution = ExecutionPolicy::ScriptEvent(ScriptEventPolicy {
        not_casting: false,
        check_result: true,
        predicate: EventPredicate::Always,
    });
    let mut scenario = world().eventai_native_definition(definition);
    dispatch(&mut scenario, CREATURE);
    assert_eq!(scenario.eventai_creature_state(CREATURE).phase, 2);
    assert_eq!(scenario.eventai_emotes().len(), 1);
    let state = scenario.eventai_rule_state(CREATURE, 90).unwrap();
    assert!(!state.consumed);
    assert!(!state.executing);
    assert!(!state.invocation_started);
    dispatch(&mut scenario, CREATURE);
    assert_eq!(scenario.eventai_emotes().len(), 2);
}

fn start_map_event() -> MapEventCommand {
    MapEventCommand {
        command: 61,
        event_id: 5944,
        datalong2: 60,
        datalong3: 0,
        datalong4: 0,
        success_condition: 0,
        success_script: 0,
        failure_condition: 0,
        failure_script: 0,
    }
}

#[test]
fn attack_start_uses_the_map_event_source_instead_of_the_aggro_target() {
    let ai = definition(
        EventAiSubject::Entry(ENTRY),
        26,
        InstructionSelection::All,
        vec![CreatureInstruction::AttackStart(
            InstructionTarget::MapEventSource(5944),
        )],
    );
    let mut scenario = world()
        .player(ALLY, point(3.0))
        .attacking(CREATURE, TARGET)
        .eventai_native_definition(ai);
    assert!(scenario.eventai_map_event(ALLY, TARGET, start_map_event()));
    dispatch(&mut scenario, CREATURE);
    assert_eq!(scenario.eventai_victim(CREATURE), Some(ALLY));
}

#[test]
fn a_direct_move_only_overrides_a_root_when_forced() {
    let step = PointMove {
        coordinates: eventai::relay::MoveCoordinates::Fixed,
        target: eventai::relay::RelaySubject::Selected,
        movement: RelayForcedMovement::Run,
        x: 1.0_f32.to_bits(),
        y: 2.0_f32.to_bits(),
        z: 3.0_f32.to_bits(),
        facing: None,
        travel_ms: 500,
        pathfinding: true,
        route_options: 0,
        inform_point: Some(7),
        forced: false,
    };
    let forced = PointMove {
        forced: true,
        ..step
    };
    let ai = definition(
        EventAiSubject::Entry(ENTRY),
        444402,
        InstructionSelection::All,
        vec![
            CreatureInstruction::MoveTo(step),
            CreatureInstruction::MoveTo(forced),
        ],
    );
    let mut scenario = world().rooted(CREATURE).eventai_native_definition(ai);
    dispatch(&mut scenario, CREATURE);
    assert_eq!(scenario.eventai_moves, [(CREATURE, forced)]);
}

#[test]
fn a_swapped_spell_list_requires_a_creature_and_keeps_the_caller_unchanged() {
    let ai = definition(
        EventAiSubject::Entry(ENTRY),
        397606,
        InstructionSelection::All,
        vec![CreatureInstruction::AsSelectedCreature(
            SelectedCreatureInstruction {
                source: InstructionTarget::ProvidedTarget,
                action: ExtraCreatureAction::SpellList(vec![39770; 100]),
            },
        )],
    );
    for invoker in [ALLY, TARGET] {
        let mut scenario = world()
            .creature(ALLY, point(3.0))
            .rolls([0])
            .eventai_native_definition(ai.clone());
        evaluate(
            &mut scenario,
            EventAiRequest::Edge(EventContext {
                current_target_guid: Some(TARGET),
                invoker_guid: Some(invoker),
                engaged: true,
                ..EventContext::empty(EventKind::OnAggro, CREATURE, 1_000)
            }),
        );
        assert_eq!(
            scenario.eventai_spell_lists.get(&ALLY).copied(),
            (invoker == ALLY).then_some(39770)
        );
        assert!(!scenario.eventai_spell_lists.contains_key(&CREATURE));
        assert!(!scenario.eventai_spell_lists.contains_key(&TARGET));
    }
}

#[test]
fn extra_creature_actions_use_the_first_matching_participant_and_never_the_caller() {
    let extra = relay::MapEventExtraCreature {
        event: 5944,
        entry: 1840,
    };
    let action = |action| {
        CreatureInstruction::AsExtraCreature(ExtraCreatureInstruction {
            source: extra,
            action,
        })
    };
    let change = RelayFlagChange {
        flags: 131584,
        operation: RelayFlagOperation::Add,
    };
    let ai = definition(
        EventAiSubject::Entry(ENTRY),
        184204,
        InstructionSelection::All,
        vec![
            action(ExtraCreatureAction::Phase(SetPhaseInstruction { phase: 1 })),
            action(ExtraCreatureAction::AutoAttack(false)),
            action(ExtraCreatureAction::UnitFlags(change)),
            action(ExtraCreatureAction::SpellList(vec![0; 100])),
        ],
    );
    let other = ALLY + 10;
    for registered in [false, true] {
        let mut scenario = world()
            .creature(ALLY, point(30.0))
            .entry(ALLY, 1840)
            .creature(other, point(1.0))
            .entry(other, 1840)
            .rolls([0])
            .eventai_native_definition(ai.clone());
        let start = start_map_event();
        assert!(scenario.eventai_map_event(CREATURE, TARGET, start));
        if registered {
            for guid in [ALLY, other] {
                assert!(scenario.eventai_map_event(
                    guid,
                    CREATURE,
                    MapEventCommand {
                        command: 63,
                        ..start
                    }
                ));
            }
        }
        dispatch(&mut scenario, CREATURE);
        assert_eq!(
            scenario.eventai_creature_state(ALLY).phase,
            u8::from(registered)
        );
        assert_eq!(
            scenario.eventai_auto_attacks.borrow().get(&ALLY).copied(),
            registered.then_some(false)
        );
        assert_eq!(
            scenario.eventai_spell_lists.get(&ALLY).copied(),
            registered.then_some(0)
        );
        let changes = scenario.eventai_presentation.borrow();
        assert_eq!(changes.len(), usize::from(registered));
        if registered {
            assert_eq!(changes[0].0, ALLY);
            assert_eq!(
                changes[0].3,
                CreaturePresentationInstruction::ModifyUnitFlags(change)
            );
        }
        for guid in [CREATURE, other] {
            assert_eq!(scenario.eventai_creature_state(guid).phase, 0);
            assert!(!scenario.eventai_auto_attacks.borrow().contains_key(&guid));
            assert!(!scenario.eventai_spell_lists.contains_key(&guid));
        }
    }
}

#[test]
fn end_event_guard_uses_the_map_target_even_when_the_invoker_differs() {
    for allowed in [ALLY, TARGET] {
        let mut ai = command_list_definition(false, vec![]);
        let rule = &mut ai.rules[0];
        rule.selection = InstructionSelection::GuardedLists(GuardedLists {
            lists: CommandLists {
                ends: vec![1],
                abort_on_failure: vec![],
                random: false,
            },
            conditions: vec![45203],
        });
        let start = start_map_event();
        let end = MapEventCommand {
            command: 62,
            datalong2: 1,
            ..start
        };
        rule.instructions = vec![CreatureInstruction::MapEvent(MapEventInstruction {
            command: end,
            target: InstructionTarget::MapEventTarget(5944),
        })];
        ai.revision = normalized_revision(ai.subject, &ai.rules);
        let mut scenario = world()
            .player(ALLY, point(3.0))
            .eventai_condition_held(45203, Some(allowed))
            .eventai_native_definition(ai);
        assert!(scenario.eventai_map_event(CREATURE, ALLY, start));
        dispatch(&mut scenario, CREATURE);
        assert_eq!(
            scenario.eventai_map_events.contains(&(CREATURE, ALLY, end)),
            allowed == ALLY
        );
    }
}

#[test]
fn missing_map_events_and_duplicate_starts_respect_the_list_abort_flag() {
    let start = start_map_event();
    for (started, command, abort, expected_emotes) in [
        (false, 62, true, 1),
        (false, 62, false, 2),
        (true, 61, true, 1),
        (false, 61, true, 2),
        (true, 62, true, 2),
    ] {
        let mut definition = command_list_definition(false, if abort { vec![0] } else { vec![] });
        definition.rules[0].instructions.swap(0, 1);
        definition.rules[0].instructions[0] = CreatureInstruction::MapEvent(MapEventInstruction {
            command: MapEventCommand {
                command,
                datalong2: 0,
                ..start
            },
            target: InstructionTarget::ProvidedTarget,
        });
        let mut scenario = world().eventai_native_definition(definition);
        if started {
            assert!(scenario.eventai_map_event(CREATURE, TARGET, start));
        }
        dispatch(&mut scenario, CREATURE);
        assert_eq!(scenario.eventai_emotes().len(), expected_emotes);
        assert_eq!(scenario.eventai_creature_state(CREATURE).phase, 2);
    }
}

#[test]
fn assisting_prefers_the_units_victim_then_its_attacker_within_forty_yards() {
    let ai = definition(
        EventAiSubject::Entry(ENTRY),
        72,
        InstructionSelection::All,
        vec![CreatureInstruction::AssistUnit(
            InstructionTarget::MapEventTarget(5944),
        )],
    );
    let other = CREATURE + 10;
    for (distance, attacking, busy, expected) in [
        (3.0, true, false, Some(TARGET)),
        (41.0, true, false, None),
        (3.0, false, false, Some(TARGET)),
        (3.0, true, true, Some(other)),
    ] {
        let mut scenario = Scenario::new(1_000_000)
            .creature(CREATURE, point(0.0))
            .entry(CREATURE, ENTRY)
            .creature(ALLY, point(1.0))
            .player(TARGET, point(distance))
            .player(other, point(2.0))
            .at_war(BEASTS, ALLIANCE)
            .eventai_native_definition(ai.clone());
        scenario = if attacking {
            scenario.attacking(ALLY, TARGET).attacking(other, ALLY)
        } else {
            scenario.attacking(TARGET, ALLY)
        };
        if busy {
            scenario = scenario.attacking(CREATURE, other);
        }
        assert!(scenario.eventai_map_event(CREATURE, ALLY, start_map_event()));
        dispatch(&mut scenario, CREATURE);
        assert_eq!(scenario.eventai_victim(CREATURE), expected);
        assert_eq!(scenario.threat_value(CREATURE, TARGET), expected.map(|_| 0));
    }
}

#[test]
fn add_threat_only_lists_an_enemy_in_combat_and_preserves_existing_threat() {
    let ai = definition(
        EventAiSubject::Entry(ENTRY),
        75,
        InstructionSelection::All,
        vec![CreatureInstruction::AddThreat(
            InstructionTarget::ProvidedTarget,
        )],
    );
    for (engaged, initial, expected) in [
        (false, None, None),
        (true, None, Some(0)),
        (true, Some(17), Some(17)),
    ] {
        let mut scenario = world()
            .player(ALLY, point(4.0))
            .eventai_native_definition(ai.clone());
        if engaged {
            scenario = scenario.attacking(CREATURE, ALLY);
        }
        if let Some(amount) = initial {
            scenario = scenario.threat(CREATURE, TARGET, amount);
        }
        dispatch(&mut scenario, CREATURE);
        assert_eq!(scenario.eventai_victim(CREATURE), engaged.then_some(ALLY));
        assert_eq!(scenario.threat_value(CREATURE, TARGET), expected);
    }
}

#[test]
fn a_scripted_attack_start_ends_the_return_home() {
    let definition = definition(
        EventAiSubject::Entry(ENTRY),
        91,
        InstructionSelection::All,
        vec![CreatureInstruction::AttackStart(
            InstructionTarget::ProvidedTarget,
        )],
    );
    let mut scenario = world().eventai_native_definition(definition);
    scenario
        .eventai_returning_home
        .borrow_mut()
        .insert(CREATURE);
    dispatch(&mut scenario, CREATURE);

    assert!(scenario.eventai_returning_home.borrow().is_empty());
    assert_eq!(scenario.victims(), [(CREATURE, TARGET)]);
}

#[test]
fn command_failure_without_abort_continues_and_spends_the_opportunity() {
    let mut definition = command_list_definition(false, vec![]);
    definition.rules[0].instructions[0] =
        CreatureInstruction::AttackStart(InstructionTarget::Spawner);
    let mut scenario = world().eventai_native_definition(definition);
    dispatch(&mut scenario, CREATURE);
    assert_eq!(scenario.eventai_creature_state(CREATURE).phase, 2);
    assert!(scenario.eventai_rule_state(CREATURE, 90).unwrap().consumed);
}

#[test]
fn script_event_waits_for_cast_to_finish_before_spending_the_opportunity() {
    let mut definition = command_list_definition(false, vec![]);
    definition.rules[0].execution = ExecutionPolicy::ScriptEvent(ScriptEventPolicy {
        not_casting: true,
        check_result: false,
        predicate: EventPredicate::Always,
    });
    let mut scenario = world().eventai_native_definition(definition);
    scenario.casting.borrow_mut().insert(CREATURE, 1);
    dispatch(&mut scenario, CREATURE);
    assert!(scenario.eventai_emotes().is_empty());
    scenario.casting.borrow_mut().remove(&CREATURE);
    dispatch(&mut scenario, CREATURE);
    assert_eq!(scenario.eventai_emotes().len(), 2);
}

#[test]
fn a_salute_schedules_a_response_to_the_invoker_without_playing_it_immediately() {
    let mut response = definition(
        EventAiSubject::Entry(ENTRY),
        46602,
        InstructionSelection::All,
        vec![CreatureInstruction::TargetedEmote(EmoteInstruction {
            emote_id: 66,
            target: InstructionTarget::ProvidedTarget,
        })],
    );
    response.rules[0].event = EventCondition::OnReceiveEmote(ReceiveEmoteCondition {
        emote_id: 78,
        predicate: EventPredicate::Always,
    });
    response.revision = normalized_revision(response.subject, &response.rules);
    let mut scenario = world().eventai_native_definition(response);
    evaluate(
        &mut scenario,
        EventAiRequest::Edge(EventContext {
            invoker_guid: Some(TARGET),
            beneficiary_guid: Some(TARGET),
            emote_id: Some(78),
            ..EventContext::empty(EventKind::OnReceiveEmote, CREATURE, 1_000)
        }),
    );
    assert_eq!(scenario.targeted_emotes, [(CREATURE, 66, TARGET)]);
    assert!(scenario.eventai_emotes().is_empty());
}

#[test]
fn provided_target_prefers_event_invoker_to_current_opponent() {
    let mut definition = command_list_definition(false, vec![]);
    definition.rules[0].instructions[0] = CreatureInstruction::Emote(EmoteInstruction {
        emote_id: 5,
        target: InstructionTarget::ProvidedTarget,
    });
    let mut scenario = world()
        .player(ALLY, point(3.0))
        .eventai_native_definition(definition);
    evaluate(
        &mut scenario,
        EventAiRequest::Edge(EventContext {
            current_target_guid: Some(TARGET),
            invoker_guid: Some(ALLY),
            engaged: true,
            ..EventContext::empty(EventKind::OnAggro, CREATURE, 1_000)
        }),
    );
    assert_eq!(scenario.eventai_emotes()[0], (CREATURE, 0, 5, ALLY));
}

#[test]
fn provided_speech_without_a_target_still_reaches_nearby_players() {
    let mut definition = command_list_definition(false, vec![]);
    definition.rules[0].instructions[0] = CreatureInstruction::Speak(SpeakInstruction {
        mode: SpeechMode::Say,
        broadcast_ids: vec![8],
        legacy_text: String::new(),
        target: InstructionTarget::ProvidedTarget,
    });
    let mut scenario = world()
        .eventai_broadcast(8, "Hello", crate::chat::CHAT_SAY)
        .eventai_native_definition(definition);
    evaluate(
        &mut scenario,
        EventAiRequest::Edge(EventContext::empty(EventKind::OnAggro, CREATURE, 1_000)),
    );
    assert_eq!(
        scenario.eventai_speech(),
        vec![(CREATURE, crate::chat::CHAT_SAY, "Hello".into())]
    );
}

#[test]
fn a_fleeing_creature_delivers_its_emote_to_the_player() {
    let mut scenario = world()
        .player(ALLY, point(3.0))
        .attacking(CREATURE, ALLY)
        .eventai_broadcast(1150, "%s attempts to run away in fear!", 2)
        .eventai_native_definition(definition(
            EventAiSubject::Entry(ENTRY),
            1,
            InstructionSelection::All,
            vec![CreatureInstruction::FleeWithText(1150)],
        ));
    dispatch(&mut scenario, CREATURE);
    assert_eq!(scenario.eventai_speech().len(), 1);
    assert_eq!(scenario.eventai_speech_targets(), [(CREATURE, ALLY)]);
    let deadline = scenario.rout_ends_ms(CREATURE);
    assert_eq!(deadline, 8_000);
    assert!(rout_window_open(7_999, deadline));
    assert!(!rout_window_open(8_000, deadline));
}

#[test]
fn a_refused_flee_does_not_tell_the_player_it_ran_away() {
    let mut scenario = world()
        .eventai_broadcast(1150, "%s attempts to run away in fear!", 2)
        .eventai_native_definition(definition(
            EventAiSubject::Entry(ENTRY),
            1,
            InstructionSelection::All,
            vec![CreatureInstruction::FleeWithText(1150)],
        ));
    dispatch(&mut scenario, CREATURE);
    assert!(scenario.eventai_speech().is_empty());
    assert_eq!(scenario.rout_ends_ms(CREATURE), 0);
}

#[test]
fn every_random_emote_choice_reaches_the_player() {
    for choices in [vec![18, 20], vec![4, 21, 22, 11]] {
        for (roll, expected) in choices.iter().enumerate() {
            let mut scenario = world()
                .rolls([roll as u32])
                .eventai_native_definition(definition(
                    EventAiSubject::Entry(ENTRY),
                    1,
                    InstructionSelection::All,
                    vec![CreatureInstruction::RandomEmote(RandomEmoteInstruction {
                        emote_ids: choices.clone(),
                    })],
                ));
            dispatch(&mut scenario, CREATURE);
            assert_eq!(
                scenario.eventai_emotes(),
                [(CREATURE, 0, *expected as u32, 0)]
            );
        }
    }
}

#[test]
fn a_summon_removed_on_spawn_neither_notifies_its_owner_nor_starts_its_relay() {
    let child = CreatureInstruction::ScriptedSummon(RunningSummon {
        summon: RuledSummonInstruction {
            creature_entry: GUARDIAN_ENTRY,
            summon_location_id: 7,
            target: InstructionTarget::SelfActor,
            despawn: crate::creatures::eventai::mobility::SummonDespawn::TimedOrDead,
        },
        relay_id: 45205,
        catalogue_version: 42,
    });
    let despawn = CreatureInstruction::ForceDespawn(ForceDespawnInstruction { delay_ms: 0 });
    let mut actor = definition(
        EventAiSubject::Entry(ENTRY),
        1,
        InstructionSelection::All,
        vec![child],
    );
    let mut on_summoned = actor.rules[0].clone();
    on_summoned.source_rule_id = 2;
    on_summoned.event = EventCondition::OnSummoned(CreatureEntryCondition {
        creature_entry: GUARDIAN_ENTRY,
    });
    on_summoned.instructions = vec![despawn.clone()];
    actor.rules.push(on_summoned);
    actor.revision = normalized_revision(actor.subject, &actor.rules);

    let mut spawn = definition(
        EventAiSubject::Entry(GUARDIAN_ENTRY),
        3,
        InstructionSelection::All,
        vec![despawn],
    );
    spawn.rules[0].event = EventCondition::OnSpawn(SpawnCondition::Always);
    spawn.revision = normalized_revision(spawn.subject, &spawn.rules);
    let mut scenario = world()
        .eventai_template(GUARDIAN_ENTRY)
        .eventai_summon(7, point(2.), 0., 240_000)
        .rolls([0, 0, 0])
        .eventai_native_definition(actor)
        .eventai_native_definition(spawn);
    dispatch(&mut scenario, CREATURE);
    assert_eq!(scenario.eventai_forced_despawns.borrow().len(), 1);
    assert!(scenario.creatures.borrow().contains_key(&CREATURE));
    assert!(scenario.eventai_summoned_guids().is_empty());
    assert!(scenario.eventai_relay_starts.borrow().is_empty());
}

#[test]
fn a_councilman_starts_the_map_event_script_without_forcing_a_run() {
    let child = CreatureInstruction::ScriptedSummon(RunningSummon {
        summon: RuledSummonInstruction {
            creature_entry: GUARDIAN_ENTRY,
            summon_location_id: 7,
            target: InstructionTarget::SelfActor,
            despawn: crate::creatures::eventai::mobility::SummonDespawn::TimedOrDead,
        },
        relay_id: 45205,
        catalogue_version: 42,
    });
    let mut scenario = world()
        .eventai_template(GUARDIAN_ENTRY)
        .eventai_summon(7, point(2.), 0., 240_000)
        .rolls([0])
        .eventai_native_definition(definition(
            EventAiSubject::Entry(ENTRY),
            1,
            InstructionSelection::All,
            vec![child],
        ));
    dispatch(&mut scenario, CREATURE);
    let guid = scenario.eventai_summoned_guids()[0];
    let starts = scenario.eventai_relay_starts.borrow();
    assert_eq!(starts.len(), 1);
    let (id, source, target, _) = starts[0];
    assert_eq!((id, source, target), (45205, guid, TARGET));
    assert!(scenario
        .movement_intent(guid)
        .and_then(|intent| intent.walking)
        .is_none());
    assert!(scenario.fights.borrow().is_empty());
}

#[test]
fn spectral_betrayer_requires_and_attacks_the_selected_defender() {
    use crate::creatures::eventai::relay::{RelayNearby, RelaySubject};
    for (entry, expected) in [(ENTRY, 1), (OTHER_GUARDIAN_ENTRY, 0)] {
        let mut scenario = world()
            .eventai_template(GUARDIAN_ENTRY)
            .eventai_native_definition(definition(
                EventAiSubject::Entry(ENTRY),
                1,
                InstructionSelection::All,
                vec![CreatureInstruction::SpawnAtActor(SpawnAtActorInstruction {
                    creature_entry: GUARDIAN_ENTRY,
                    target: InstructionTarget::CreatureTarget(RelaySubject::NearbyCreature(
                        RelayNearby {
                            entry,
                            radius_yd: 20,
                        },
                    )),
                    lifetime_ms: 40_000,
                })],
            ));
        dispatch(&mut scenario, CREATURE);
        let summons = scenario.eventai_summoned_guids();
        assert_eq!(summons.len(), expected);
        assert_eq!(scenario.fights.borrow().len(), expected);
        if expected == 1 {
            let fights = scenario.fights.borrow();
            assert_eq!(
                (fights[0].attacker, fights[0].victim),
                (summons[0], CREATURE)
            );
        }
    }
}

#[test]
fn a_summon_without_a_current_opponent_still_appears_for_the_player() {
    let mut scenario = world()
        .eventai_template(GUARDIAN_ENTRY)
        .eventai_native_definition(definition(
            EventAiSubject::Entry(ENTRY),
            1,
            InstructionSelection::All,
            vec![CreatureInstruction::SpawnAtActor(SpawnAtActorInstruction {
                creature_entry: GUARDIAN_ENTRY,
                target: InstructionTarget::CurrentOpponent,
                lifetime_ms: 10_000,
            })],
        ));
    evaluate(
        &mut scenario,
        EventAiRequest::Edge(EventContext::empty(EventKind::OnAggro, CREATURE, 1_000)),
    );
    let summons = scenario.eventai_summoned_guids();
    assert_eq!(summons.len(), 1);
    assert_eq!(
        scenario.creatures.borrow()[&summons[0]].entry,
        GUARDIAN_ENTRY
    );
    assert!(scenario.fights.borrow().is_empty());
}

#[test]
fn script_start_can_keep_an_absent_provided_target_and_an_empty_weighted_choice() {
    for (ids, expected) in [(vec![7], 1), (vec![0], 0)] {
        let mut definition = definition(
            EventAiSubject::Entry(ENTRY),
            77,
            InstructionSelection::All,
            vec![CreatureInstruction::StartRelay(StartRelayInstruction {
                relay_ids: ids,
                target: InstructionTarget::ProvidedTarget,
                catalogue_version: 17,
            })],
        );
        definition.rules[0].event = EventCondition::OnSpawn(SpawnCondition::Always);
        let mut scenario = world().rolls([1]).eventai_native_definition(definition);
        evaluate(
            &mut scenario,
            EventAiRequest::Edge(EventContext::empty(EventKind::OnSpawn, CREATURE, 1000)),
        );
        let starts = scenario.eventai_relay_starts.borrow();
        assert_eq!(starts.len(), expected);
        if expected != 0 {
            assert_eq!(starts[0].2, 0);
        }
    }
}

#[test]
fn checked_phase_increments_refuse_overflow_and_clamp_only_at_zero() {
    for (amount, expected) in [(11, 31), (20, 20), (-30, 0)] {
        let mut scenario = world().eventai_native_definition(definition(
            EventAiSubject::Entry(ENTRY),
            78,
            InstructionSelection::All,
            vec![
                CreatureInstruction::SetPhase(SetPhaseInstruction { phase: 20 }),
                CreatureInstruction::CheckedIncrementPhase(IncrementPhaseInstruction { amount }),
            ],
        ));
        dispatch(&mut scenario, CREATURE);
        assert_eq!(scenario.eventai_creature_state(CREATURE).phase, expected);
    }
}

#[test]
fn script_map_condition_checks_the_creature_without_an_invoker() {
    for (map, expected) in [(509, true), (0, false)] {
        let mut definition = command_list_definition(false, vec![]);
        definition.rules[0].event = EventCondition::OnEvade;
        definition.rules[0].execution = ExecutionPolicy::ScriptEvent(ScriptEventPolicy {
            not_casting: false,
            check_result: false,
            predicate: EventPredicate::Map(509),
        });
        let mut scenario = world().eventai_native_definition(definition);
        scenario
            .creatures
            .borrow_mut()
            .get_mut(&CREATURE)
            .unwrap()
            .map_id = map;
        evaluate(
            &mut scenario,
            EventAiRequest::Edge(EventContext::empty(EventKind::OnEvade, CREATURE, 1_000)),
        );
        assert_eq!(!scenario.eventai_emotes().is_empty(), expected);
    }
}

#[test]
fn script_game_event_condition_checks_the_event_without_an_invoker() {
    const FESTIVAL: u32 = 2;
    for (predicate, running, expected) in [
        (EventPredicate::GameEventRunning(FESTIVAL), true, true),
        (EventPredicate::GameEventRunning(FESTIVAL), false, false),
        (EventPredicate::GameEventNotRunning(FESTIVAL), true, false),
        (EventPredicate::GameEventNotRunning(FESTIVAL), false, true),
    ] {
        let mut definition = command_list_definition(false, vec![]);
        definition.rules[0].event = EventCondition::OnEvade;
        definition.rules[0].execution = ExecutionPolicy::ScriptEvent(ScriptEventPolicy {
            not_casting: false,
            check_result: false,
            predicate,
        });
        let mut scenario = world().eventai_native_definition(definition);
        if running {
            scenario = scenario.eventai_game_event_running(FESTIVAL);
        }
        evaluate(
            &mut scenario,
            EventAiRequest::Edge(EventContext::empty(EventKind::OnEvade, CREATURE, 1_000)),
        );
        assert_eq!(!scenario.eventai_emotes().is_empty(), expected);
    }
}

#[test]
fn script_condition_reads_the_invoker_and_holds_without_one_when_it_needs_none() {
    const CONDITION: u32 = 9;
    const INVOKER: u64 = 77;
    for (held_for, invoker, expected) in [
        (Some(None), None, true),
        (None, None, false),
        (Some(Some(INVOKER)), Some(INVOKER), true),
        (Some(None), Some(INVOKER), false),
    ] {
        let mut definition = command_list_definition(false, vec![]);
        definition.rules[0].event = EventCondition::OnEvade;
        definition.rules[0].execution = ExecutionPolicy::ScriptEvent(ScriptEventPolicy {
            not_casting: false,
            check_result: false,
            predicate: EventPredicate::Condition(CONDITION),
        });
        let mut scenario = world().eventai_native_definition(definition);
        if let Some(target) = held_for {
            scenario = scenario.eventai_condition_held(CONDITION, target);
        }
        let mut context = EventContext::empty(EventKind::OnEvade, CREATURE, 1_000);
        context.invoker_guid = invoker;
        evaluate(&mut scenario, EventAiRequest::Edge(context));
        assert_eq!(!scenario.eventai_emotes().is_empty(), expected);
    }
}

// conformance/ai_breadth.py::wave_evidence identifies event 46603 by the
// invoker, text emote, speaker entry, chat kind, addressee and exact text.
#[test]
fn marcus_jonathan_wave_matches_the_recorded_monster_say_fields() {
    use lyracore_protocol::messages::vanilla::ServerMessage;
    let speaker = lyracore_shared::guid::creature(466, 1);
    let mut response = definition(
        EventAiSubject::Entry(466),
        46603,
        InstructionSelection::All,
        vec![CreatureInstruction::Speak(SpeakInstruction {
            mode: SpeechMode::Say,
            broadcast_ids: vec![11389],
            legacy_text: String::new(),
            target: InstructionTarget::ProvidedTarget,
        })],
    );
    response.rules[0].event = EventCondition::OnReceiveEmote(ReceiveEmoteCondition {
        emote_id: 101,
        predicate: EventPredicate::Alliance,
    });
    response.revision = normalized_revision(response.subject, &response.rules);
    let mut scenario = Scenario::new(1_000_000)
        .creature(speaker, point(0.))
        .entry(speaker, 466)
        .player(TARGET, point(2.))
        .eventai_broadcast(11389, "Greetings, citizen.", crate::chat::CHAT_SAY)
        .eventai_native_definition(response);
    for emote in [78, 101] {
        evaluate(
            &mut scenario,
            EventAiRequest::Edge(EventContext {
                invoker_guid: Some(TARGET),
                beneficiary_guid: Some(TARGET),
                emote_id: Some(emote),
                ..EventContext::empty(EventKind::OnReceiveEmote, speaker, 1000)
            }),
        );
        if emote == 78 {
            assert!(scenario.eventai_speech().is_empty());
        }
    }
    assert_eq!(scenario.eventai_speech_targets(), [(speaker, TARGET)]);
    let (sender, kind, text) = scenario.eventai_speech().pop().unwrap();
    let target = scenario.eventai_speech_targets()[0].1;
    let name = "General Marcus Jonathan";
    let message = lyracore_protocol::codec::build_chat_message_to(
        sender,
        Some(name.into()),
        target,
        kind,
        0,
        text,
        0,
    );
    let mut wire = Vec::new();
    message.write_unencrypted_server(&mut wire).unwrap();
    let mut expected = vec![0x96, 0, 11, 0, 0, 0, 0];
    expected.extend(speaker.to_le_bytes());
    expected.extend(((name.len() + 1) as u32).to_le_bytes());
    expected.extend(name.as_bytes());
    expected.push(0);
    expected.extend(TARGET.to_le_bytes());
    expected.extend(20u32.to_le_bytes());
    expected.extend(b"Greetings, citizen.\0\0");
    assert_eq!(&wire[2..], expected);
}
