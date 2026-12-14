use super::*;
use crate::creatures::eventai::*;
use crate::encounter::{EncounterBinding, EncounterSignal};

const CREATURE: u64 = 8_701;
const ENTRY: u32 = 4_832;

fn definition(instruction: CreatureInstruction) -> EventAiDefinition {
    let subject = EventAiSubject::Entry(ENTRY);
    let rules = vec![EventAiRule {
        source_rule_id: 870_001,
        event: EventCondition::OnDeath(DeathCondition {
            predicate: EventPredicate::Always,
        }),
        chance_pct: 100,
        allowed_phases: PhaseSet { bits: u32::MAX },
        recurrence: RecurrencePolicy::Once,
        selection: InstructionSelection::All,
        execution: ExecutionPolicy::Ordinary,
        posture: PostureAdmission::Any,
        instructions: vec![instruction],
    }];
    EventAiDefinition {
        subject,
        revision: normalized_revision(subject, &rules),
        rules,
    }
}

fn fire(world: &mut Scenario) {
    evaluate(
        world,
        EventAiRequest::Edge(EventContext::empty(EventKind::OnDeath, CREATURE, 1_000)),
    );
}

#[test]
fn named_encounter_notification_crosses_the_world_seam_only_on_its_bound_map() {
    let instruction = CreatureInstruction::NotifyEncounter(NotifyEncounterInstruction {
        binding: EncounterBinding::BlackfathomDeepsKelris,
        signal: EncounterSignal::Complete,
    });
    let mut world = Scenario::new(1_000_000)
        .creature(
            CREATURE,
            Point {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
        )
        .entry(CREATURE, ENTRY)
        .in_instance(CREATURE, 9)
        .tweak(CREATURE, |creature| creature.map_id = 48)
        .eventai_native_definition(definition(instruction.clone()));

    fire(&mut world);

    assert_eq!(
        world.eventai_encounter_notifications.borrow().as_slice(),
        &[(
            CREATURE,
            NotifyEncounterInstruction {
                binding: EncounterBinding::BlackfathomDeepsKelris,
                signal: EncounterSignal::Complete,
            },
        )]
    );

    let mut wrong_map = Scenario::new(1_000_000)
        .creature(
            CREATURE,
            Point {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
        )
        .entry(CREATURE, ENTRY)
        .in_instance(CREATURE, 9)
        .tweak(CREATURE, |creature| creature.map_id = 33)
        .eventai_native_definition(definition(instruction));
    fire(&mut wrong_map);
    assert!(wrong_map
        .eventai_encounter_notifications
        .borrow()
        .is_empty());
}

#[test]
fn a_wipe_notifies_each_wailing_caverns_lord_to_reset_for_the_next_attempt() {
    for binding in [
        EncounterBinding::WailingCavernsPythas,
        EncounterBinding::WailingCavernsAnacondra,
        EncounterBinding::WailingCavernsSerpentis,
    ] {
        let notification = NotifyEncounterInstruction {
            binding,
            signal: EncounterSignal::Reset,
        };
        let mut definition = definition(CreatureInstruction::NotifyEncounter(notification));
        definition.rules[0].event = EventCondition::OnEvade;
        let mut world = Scenario::new(1_000_000)
            .creature(
                CREATURE,
                Point {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
            )
            .entry(CREATURE, ENTRY)
            .in_instance(CREATURE, 9)
            .tweak(CREATURE, |creature| creature.map_id = 43)
            .eventai_native_definition(definition);
        evaluate(
            &mut world,
            EventAiRequest::Edge(EventContext::empty(EventKind::OnEvade, CREATURE, 1_000)),
        );
        assert_eq!(
            world.eventai_encounter_notifications.borrow().as_slice(),
            &[(CREATURE, notification)]
        );
    }
}

#[test]
fn rajaxx_combat_and_death_notify_only_his_ahnqiraj_instance() {
    for (map, instance, expected) in [(509, 9, 1), (1, 0, 0)] {
        for (condition, event, signal) in [
            (
                EventCondition::OnAggro,
                EventKind::OnAggro,
                EncounterSignal::Begin,
            ),
            (
                EventCondition::OnDeath(DeathCondition {
                    predicate: EventPredicate::Always,
                }),
                EventKind::OnDeath,
                EncounterSignal::Complete,
            ),
        ] {
            let notification = NotifyEncounterInstruction {
                binding: EncounterBinding::RuinsOfAhnQirajRajaxx,
                signal,
            };
            let mut definition = definition(CreatureInstruction::NotifyEncounter(notification));
            definition.rules[0].event = condition;
            let mut world = Scenario::new(1_000_000)
                .creature(
                    CREATURE,
                    Point {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                    },
                )
                .entry(CREATURE, ENTRY)
                .in_instance(CREATURE, instance)
                .tweak(CREATURE, |creature| creature.map_id = map)
                .eventai_native_definition(definition);
            evaluate(
                &mut world,
                EventAiRequest::Edge(EventContext::empty(event, CREATURE, 1_000)),
            );
            assert_eq!(
                world.eventai_encounter_notifications.borrow().len(),
                expected
            );
        }
    }
}

#[test]
fn area_starts_keep_the_final_target_even_without_an_invoker() {
    let command = relay::StartForAll::parse("690902", "3", "0", "15").unwrap();
    for (target, expected) in [
        (InstructionTarget::SelfActor, CREATURE),
        (InstructionTarget::ProvidedTarget, 0),
    ] {
        let instruction = CreatureInstruction::StartForAll(DirectStartForAll {
            command,
            target,
            catalogue_version: 17,
        });
        let mut world = Scenario::new(1_000_000)
            .creature(
                CREATURE,
                Point {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
            )
            .entry(CREATURE, ENTRY)
            .eventai_native_definition(definition(instruction));
        fire(&mut world);
        assert_eq!(
            world.eventai_area_starts.borrow().as_slice(),
            &[(CREATURE, expected, command, 17)]
        );
    }
}

#[test]
fn random_relay_selection_keeps_the_invocations_linked_random_state() {
    let instruction = CreatureInstruction::StartRelay(StartRelayInstruction {
        relay_ids: vec![9_989, 9_990, 9_991],
        target: InstructionTarget::SelfActor,
        catalogue_version: 1,
    });
    let mut world = Scenario::new(1_000_000)
        .creature(
            CREATURE,
            Point {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
        )
        .entry(CREATURE, ENTRY)
        .eventai_native_definition(definition(instruction))
        .rolls([4]);

    fire(&mut world);

    let starts = world.eventai_relay_starts.borrow();
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].0, 9_990);
    assert_eq!(starts[0].1, CREATURE);
    assert_eq!(starts[0].2, CREATURE);
    assert_eq!(starts[0].3 % 3, 1);
}

#[test]
fn windreaver_death_sets_the_saved_variable_without_an_invoker() {
    let variable = crate::saved_variable::SavedVariable {
        variable_id: 30011,
        value: 6,
    };
    let mut world = Scenario::new(1_000_000)
        .creature(
            CREATURE,
            Point {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
        )
        .entry(CREATURE, ENTRY)
        .eventai_native_definition(definition(CreatureInstruction::SetVariable(variable)));
    fire(&mut world);
    assert_eq!(world.eventai_variables, [variable]);
}

#[test]
fn map_event_keeps_signed_edit_operands_and_an_absent_invoker() {
    let command = MapEventCommand {
        command: 69,
        event_id: 590,
        datalong2: 0,
        datalong3: 0,
        datalong4: 0,
        success_condition: 0,
        success_script: -1,
        failure_condition: 0,
        failure_script: 0,
    };
    let instruction = CreatureInstruction::MapEvent(MapEventInstruction {
        command,
        target: InstructionTarget::ProvidedTarget,
    });
    let mut world = Scenario::new(1_000_000)
        .creature(
            CREATURE,
            Point {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
        )
        .entry(CREATURE, ENTRY)
        .eventai_native_definition(definition(instruction));
    fire(&mut world);
    assert_eq!(world.eventai_map_events, [(CREATURE, 0, command)]);
}

#[test]
fn object_commands_run_from_the_creature_without_an_invoker() {
    use crate::gameobject::script::{ObjectSummon, SpawnAnimation};
    for instruction in [
        CreatureInstruction::SummonObject(
            ObjectSummon::parse(&["141980", "300", "0", "0", "0", "0"]).unwrap(),
        ),
        CreatureInstruction::CustomAnimation(SpawnAnimation {
            spawn: crate::gameobject::gameobject_guid(88),
            id: 1,
        }),
    ] {
        let mut world = Scenario::new(1_000_000)
            .creature(
                CREATURE,
                Point {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
            )
            .entry(CREATURE, ENTRY)
            .eventai_native_definition(definition(instruction.clone()));
        fire(&mut world);
        assert_eq!(world.eventai_objects, [(CREATURE, instruction)]);
    }
}
#[test]
fn death_dispatches_the_map_spawn_load_without_an_invoker() {
    let action = relay::DirectGroup {
        participants: relay::RelayParticipants {
            source: relay::RelaySubject::Source,
            target: relay::RelaySubject::OptionalSelected,
        },
        command: relay::GroupCommand::Load(relay::GroupLoad {
            guid: 55,
            with_group: true,
        }),
    };
    let mut world = Scenario::new(1_000_000)
        .creature(
            CREATURE,
            Point {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
        )
        .entry(CREATURE, ENTRY)
        .eventai_native_definition(definition(CreatureInstruction::CreatureGroup(action)));
    fire(&mut world);
    assert_eq!(world.eventai_group_commands, [(CREATURE, 0, action, 0)]);
}

#[test]
fn object_commands_keep_the_creature_as_the_user_without_an_invoker() {
    let command = ObjectCommand::Activate(relay::RelaySubject::GameObjectGuid(55));
    let mut world = Scenario::new(1_000_000)
        .creature(
            CREATURE,
            Point {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
        )
        .entry(CREATURE, ENTRY)
        .eventai_native_definition(definition(CreatureInstruction::Object(command)));
    fire(&mut world);
    assert_eq!(world.eventai_door_commands, [(CREATURE, 0, command)]);
}

#[test]
fn inherited_object_uses_the_event_target_before_the_invoker() {
    let command = ObjectCommand::Activate(relay::RelaySubject::Selected);
    let mut world = Scenario::new(1_000_000)
        .creature(
            CREATURE,
            Point {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
        )
        .entry(CREATURE, ENTRY)
        .eventai_native_definition(definition(CreatureInstruction::Object(command)));
    let object = crate::gameobject::gameobject_guid(55);
    let mut context = EventContext::empty(EventKind::OnDeath, CREATURE, 1_000);
    context.event_target_guid = Some(object);
    context.invoker_guid = Some(CREATURE);
    evaluate(&mut world, EventAiRequest::Edge(context));
    assert_eq!(world.eventai_door_commands, [(CREATURE, object, command)]);
}

#[test]
fn a_reveler_starts_the_relay_from_another_living_reveler_in_its_instance() {
    let instruction = CreatureInstruction::StartRelay(StartRelayInstruction {
        relay_ids: vec![1569406],
        target: InstructionTarget::NearbyRelaySource(
            crate::creatures::eventai::relay::RelayNearby {
                entry: ENTRY,
                radius_yd: 25,
            },
        ),
        catalogue_version: 1,
    });
    let point = |z| Point { x: 0.0, y: 0.0, z };
    for include_partner in [false, true] {
        let mut world = Scenario::new(1_000_000)
            .creature(CREATURE, point(0.0))
            .entry(CREATURE, ENTRY)
            .creature(8702, point(1.0))
            .entry(8702, ENTRY + 1)
            .creature(8703, point(26.0))
            .entry(8703, ENTRY)
            .creature(8704, point(1.0))
            .entry(8704, ENTRY)
            .in_instance(8704, 5)
            .eventai_native_definition(definition(instruction.clone()))
            .rolls([4]);
        if include_partner {
            world = world.creature(8705, point(10.0)).entry(8705, ENTRY);
        }
        fire(&mut world);
        let starts = world.eventai_relay_starts.borrow();
        if include_partner {
            assert_eq!(starts.len(), 1);
            assert_eq!(
                (starts[0].0, starts[0].1, starts[0].2),
                (1569406, 8705, CREATURE)
            );
        } else {
            assert!(starts.is_empty());
        }
    }
}

#[test]
fn guarded_map_event_activation_uses_the_local_object_after_the_final_swap() {
    let spawn = crate::gameobject::gameobject_guid(397215);
    let local = crate::gameobject::gameobject_guid(crate::gameobject::GO_COPY_BAND | 11);
    let rule = parse_rule(&format!(
        "870001,death:always,100,4294967295,once,lists:0:2::0.3756,script:0:0:always,pair:0:gameobject-guid:{spawn}/map-event:61:44:30:0:0:0:0:0:0:provided+pair:2:map-event-target:44/activate-object:use:selected"
    )).unwrap();
    let subject = EventAiSubject::Entry(ENTRY);
    let rules = vec![rule];
    let script = EventAiDefinition {
        subject,
        revision: normalized_revision(subject, &rules),
        rules,
    };
    let mut world = Scenario::new(1_000_000)
        .creature(
            CREATURE,
            Point {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
        )
        .entry(CREATURE, ENTRY)
        .in_instance(CREATURE, 6)
        .eventai_native_definition(script)
        .eventai_condition_held(3756, Some(CREATURE));
    world.eventai_object_copies.insert((6, spawn), local);
    fire(&mut world);
    assert_eq!(
        world.eventai_door_commands,
        [(
            local,
            CREATURE,
            ObjectCommand::Activate(relay::RelaySubject::Selected)
        )]
    );
}

#[test]
fn resolved_stand_state_checks_the_final_pair_and_aborts_on_lookup_failure() {
    let point = Point {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };
    for (flags, instance, allowed, expected) in [
        (2, 0, CREATURE, true),
        (2, 0, 8702, false),
        (6, 0, 8702, true),
        (4, 5, CREATURE, false),
    ] {
        let rule = parse_rule(&format!(
            "870001,death:always,100,4294967295,once,lists:0:2:0:3756.0,script:0:0:always,pair:{flags}:creature-guid:8702/set-stand-state:8+set-stand-state:3"
        )).unwrap();
        let subject = EventAiSubject::Entry(ENTRY);
        let rules = vec![rule];
        let script = EventAiDefinition {
            subject,
            revision: normalized_revision(subject, &rules),
            rules,
        };
        let mut world = Scenario::new(1_000_000)
            .creature(CREATURE, point)
            .entry(CREATURE, ENTRY)
            .creature(8702, point)
            .entry(8702, ENTRY + 1)
            .in_instance(8702, instance)
            .eventai_native_definition(script)
            .eventai_condition_held(3756, Some(allowed));
        fire(&mut world);
        let states = world.eventai_stand_states.borrow();
        assert_eq!(states.get(&8702).copied(), expected.then_some(8));
        assert_eq!(states.get(&CREATURE).copied(), expected.then_some(3));
    }
}

#[test]
fn named_speaker_checks_the_final_target_and_never_falls_back_to_the_caller() {
    let point = Point {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };
    for (instance, allowed, expected) in
        [(0, CREATURE, true), (5, CREATURE, false), (0, 8702, false)]
    {
        let mut script = definition(CreatureInstruction::Speak(SpeakInstruction {
            mode: SpeechMode::Say,
            target: InstructionTarget::CreatureSource(relay::RelaySubject::CreatureGuid(8702)),
            broadcast_ids: vec![6436],
            legacy_text: String::new(),
        }));
        script.rules[0].selection = InstructionSelection::GuardedLists(GuardedLists {
            lists: CommandLists {
                ends: vec![1],
                abort_on_failure: vec![],
                random: false,
            },
            conditions: vec![3756],
        });
        script.revision = normalized_revision(script.subject, &script.rules);
        let mut world = Scenario::new(1_000_000)
            .creature(CREATURE, point)
            .entry(CREATURE, ENTRY)
            .creature(8702, point)
            .entry(8702, ENTRY + 1)
            .in_instance(8702, instance)
            .eventai_native_definition(script)
            .eventai_broadcast(6436, "Speak!", 0)
            .eventai_condition_held(3756, Some(allowed));
        fire(&mut world);
        let pairs = world.eventai_speech_targets.borrow();
        if expected {
            assert_eq!(pairs.as_slice(), &[(8702, CREATURE)]);
        } else {
            assert!(pairs.is_empty());
        }
    }
}

#[test]
fn nearest_creature_becomes_both_relay_participants_after_swap_and_self() {
    let point = |z| Point { x: 0.0, y: 0.0, z };
    let search = relay::RelaySubject::NearbyCreature(relay::RelayNearby {
        entry: 14871,
        radius_yd: 30,
    });
    let instruction = CreatureInstruction::StartRelay(StartRelayInstruction {
        relay_ids: vec![10002],
        target: InstructionTarget::CreatureSelf(search),
        catalogue_version: 1,
    });
    let mut world = Scenario::new(1_000_000)
        .creature(CREATURE, point(0.0))
        .entry(CREATURE, ENTRY)
        .creature(8702, point(30.8))
        .entry(8702, 14871)
        .creature(8703, point(30.5))
        .entry(8703, 14871)
        .creature(8704, point(1.0))
        .entry(8704, 14871)
        .in_instance(8704, 5)
        .rolls([4])
        .eventai_native_definition(definition(instruction));
    fire(&mut world);
    let starts = world.eventai_relay_starts.borrow();
    assert_eq!(starts.len(), 1);
    assert_eq!((starts[0].0, starts[0].1, starts[0].2), (10002, 8703, 8703));
}

#[test]
fn emberseer_passes_the_local_rune_and_never_a_missing_copy() {
    let spawn = crate::gameobject::gameobject_guid(397215);
    let local = crate::gameobject::gameobject_guid(crate::gameobject::GO_COPY_BAND | 11);
    let instruction = CreatureInstruction::StartRelay(StartRelayInstruction {
        relay_ids: vec![175266],
        target: InstructionTarget::GameObjectTarget(spawn),
        catalogue_version: 1,
    });
    for instance in [6, 7] {
        let mut world = Scenario::new(1_000_000)
            .creature(
                CREATURE,
                Point {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
            )
            .entry(CREATURE, ENTRY)
            .in_instance(CREATURE, instance)
            .eventai_native_definition(definition(instruction.clone()))
            .rolls([4]);
        world.eventai_object_copies.insert((6, spawn), local);
        fire(&mut world);
        let starts = world.eventai_relay_starts.borrow();
        if instance == 6 {
            assert_eq!(starts.len(), 1);
            assert_eq!(
                (starts[0].0, starts[0].1, starts[0].2),
                (175266, CREATURE, local)
            );
        } else {
            assert!(starts.is_empty());
        }
    }
}

#[test]
fn set_data64_keeps_the_instance_owner_and_uses_the_final_object_source() {
    let spawn = crate::gameobject::gameobject_guid(397215);
    let local = crate::gameobject::gameobject_guid(crate::gameobject::GO_COPY_BAND | 11);
    let write =
        crate::encounter::script::InstanceWrite::parse(&["instance-guid", "42", "source"]).unwrap();
    let instruction = CreatureInstruction::InstanceWrite(DirectInstanceWrite {
        target: InstructionTarget::GameObjectTarget(spawn),
        flags: 2,
        write,
    });
    let mut world = Scenario::new(1_000_000)
        .creature(
            CREATURE,
            Point {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
        )
        .entry(CREATURE, ENTRY)
        .in_instance(CREATURE, 6)
        .eventai_native_definition(definition(instruction));
    world.eventai_object_copies.insert((6, spawn), local);
    fire(&mut world);
    assert_eq!(world.eventai_instance_writes, [(CREATURE, local, write)]);
}
