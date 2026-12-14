use super::*;
use crate::creatures::eventai::{
    ImmobilizationInstruction, MovementSwitch, PatrolIntent, PatrolPause, RandomMovementIntent,
    RangedModeInstruction,
};

fn apply(world: &mut Scenario, guid: u64, operation: MovementOperation) -> bool {
    EventAiWorld::apply_eventai_movement(world, guid, operation)
}

#[test]
fn saved_home_uses_the_rendered_position_and_reset_keeps_the_new_default() {
    let spawn = p(-12.0, 0.0, 10.0);
    let mut world = wolf_mid_flight(HALF_WAY).home(WOLF, spawn, false);
    let drawn = world.drawn(WOLF);
    assert_ne!(drawn, world.at(WOLF).at);
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::SetHome(eventai::HomePosition::Current)
    ));
    assert_eq!(world.return_home_of(WOLF).unwrap().at, drawn);
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::SetDefault(eventai::DefaultMovement {
            always_replace: true,
            idle: IdleMovementIntent::RandomAroundHomePosition(RandomMovementIntent {
                radius_yd: 5
            }),
        })
    ));
    let home = world.home_of(WOLF).unwrap();
    assert_eq!(home.at, drawn);
    assert_eq!(home.wander_yd, 5.0);
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::SetHome(eventai::HomePosition::Reset)
    ));
    let reset = world.home_of(WOLF).unwrap();
    assert_eq!(reset.at, spawn);
    assert_eq!(reset.wander_yd, 5.0);
}

#[test]
fn patrol_replacement_pause_and_resume_keep_the_route_cursor() {
    let mut world = Scenario::new(SETTLED)
        .creature(WOLF, p(2.0, 0.0, 10.0))
        .awake([WOLF])
        .home(WOLF, p(0.0, 0.0, 10.0), false)
        .route(WOLF, &[(1, p(0.0, 0.0, 10.0)), (2, p(10.0, 0.0, 10.0))]);
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::ReplaceIdle(IdleMovementIntent::Patrol(PatrolIntent { path_id: 0 }))
    ));

    let tick = world.tick(false, catch_all());
    run_cycle(&mut world, tick);
    assert_eq!(world.at(WOLF).wp_target, 1);
    let first_effects = world.effects().len();

    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::SetPatrolPaused(PatrolPause { paused: true })
    ));
    world.advance_clock(2_000_000);
    let tick = world.tick(false, catch_all());
    run_cycle(&mut world, tick);
    assert_eq!(world.at(WOLF).wp_target, 1, "pause changed the cursor");
    assert_eq!(world.effects().len(), first_effects);

    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::SetPatrolPaused(PatrolPause { paused: false })
    ));
    world.advance_clock(1_000_000);
    let tick = world.tick(false, catch_all());
    run_cycle(&mut world, tick);
    assert_eq!(world.at(WOLF).wp_target, 2, "resume restarted the route");
    assert_eq!(world.effects().len(), first_effects + 1);
}

#[test]
fn explicit_paths_match_the_live_subject_and_path_zero_uses_the_spawn_route() {
    let mut world = Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .route(WOLF, &[(1, p(0.0, 0.0, 10.0)), (2, p(10.0, 0.0, 10.0))]);
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::ReplaceIdle(IdleMovementIntent::Patrol(PatrolIntent { path_id: 0 }))
    ));
    assert!(!apply(
        &mut world,
        WOLF,
        MovementOperation::ReplaceIdle(IdleMovementIntent::Patrol(PatrolIntent { path_id: 7 }))
    ));

    world.eventai_paths.borrow_mut().insert(
        (WOLF as u32, MAP + 1, 7),
        vec![Waypoint::passing(1, p(40.0, 40.0, 10.0))],
    );
    assert!(!apply(
        &mut world,
        WOLF,
        MovementOperation::ReplaceIdle(IdleMovementIntent::Patrol(PatrolIntent { path_id: 7 }))
    ));

    world.eventai_paths.borrow_mut().insert(
        (WOLF as u32, MAP, 7),
        vec![
            Waypoint::passing(1, p(0.0, 0.0, 10.0)),
            Waypoint::passing(2, p(0.0, 8.0, 10.0)),
        ],
    );
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::ReplaceIdle(IdleMovementIntent::Patrol(PatrolIntent { path_id: 7 }))
    ));
    assert_eq!(IdleSink::route_of(&world, WOLF)[1].at.y, 8.0);

    world
        .creatures
        .borrow_mut()
        .get_mut(&WOLF)
        .unwrap()
        .instance_id = 42;
    assert_eq!(
        IdleSink::route_of(&world, WOLF)[1].at.y,
        0.0,
        "an intent captured in another instance remained active"
    );
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::ReplaceIdle(IdleMovementIntent::Patrol(PatrolIntent { path_id: 7 }))
    ));
    assert_eq!(IdleSink::route_of(&world, WOLF)[1].at.y, 8.0);
}

#[test]
fn follow_facing_walking_and_immobilization_share_the_cycle_writer() {
    let mut world = Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .creature(HUNTER, p(12.0, 0.0, 10.0))
        .awake([WOLF])
        .home(WOLF, p(0.0, 0.0, 10.0), false);
    world.eventai_summon_expiry.borrow_mut().insert(
        WOLF,
        ScenarioSummonExpiry {
            lifetime_ms: 10_000,
            remaining_ms: 10_000,
            last_checked_ms: SETTLED_MS,
            summoner_guid: HUNTER,
        },
    );
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::SetFollowMovement(MovementSwitch { enabled: true })
    ));
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::SetWalking(WalkingMode::RunByDefault)
    ));
    let tick = world.tick(false, catch_all());
    run_cycle(&mut world, tick);
    assert_eq!(world.effects().len(), 1);
    assert!(
        world.effects()[0].run,
        "the authored default gait was ignored"
    );

    world.advance_clock(2_000_000);
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::SetFollowMovement(MovementSwitch { enabled: false })
    ));
    assert!(apply(&mut world, WOLF, MovementOperation::Face(HUNTER)));
    let tick = world.tick(false, catch_all());
    run_cycle(&mut world, tick);
    assert_eq!(world.effects().len(), 2);
    assert!(world.effects()[1].facing);

    world.advance_clock(1_000_000);
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::SetImmobilized(ImmobilizationInstruction {
            enabled: true,
            combat_only: false,
        })
    ));
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::ReplaceIdle(IdleMovementIntent::RandomAroundCurrentPosition(
            RandomMovementIntent { radius_yd: 15 }
        ))
    ));
    world.rolls.borrow_mut().extend([0, 0, 0]);
    let tick = world.tick(true, catch_all());
    run_cycle(&mut world, tick);
    assert!(
        world.effects()[2..].iter().all(|e| e.start == e.dest),
        "immobilization emitted translation"
    );
}

#[test]
fn combat_movement_suppresses_chase_without_deleting_the_idle_intent() {
    let mut world = Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .awake([WOLF])
        .home(WOLF, p(0.0, 0.0, 10.0), false)
        .player(HUNTER, p(15.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER);
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::ReplaceIdle(IdleMovementIntent::Stationary)
    ));
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::SetCombatMovement(MovementSwitch { enabled: false })
    ));
    let tick = world.tick(false, catch_all());
    run_cycle(&mut world, tick);
    assert!(world.effects().is_empty());
    assert_eq!(
        world.eventai_movement.borrow()[&WOLF].idle,
        Some(IdleMovementIntent::Stationary)
    );

    let mut casting = Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .channeling(WOLF);
    assert!(!apply(
        &mut casting,
        WOLF,
        MovementOperation::SetCombatMovement(MovementSwitch { enabled: false })
    ));
}

#[test]
fn chase_walk_mode_uses_the_pursuit_seam() {
    let mut world = Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .awake([WOLF])
        .home(WOLF, p(0.0, 0.0, 10.0), false)
        .player(HUNTER, p(15.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER);
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::SetWalking(WalkingMode::WalkWhileChasing)
    ));

    let tick = world.tick(false, catch_all());
    run_cycle(&mut world, tick);

    assert_eq!(world.effects().len(), 1);
    assert!(!world.effects()[0].run);
}

#[test]
fn ranged_mode_requires_a_main_spell_before_it_changes_posture() {
    let operation = MovementOperation::SetRangedMode(RangedModeInstruction {
        mode: RangedMode::Proximity,
        distance_yd: 25,
    });
    let mut missing = Scenario::new(SETTLED).creature(WOLF, p(0.0, 0.0, 10.0));
    assert!(!apply(&mut missing, WOLF, operation));
    assert!(missing.authored_ranged_posture(WOLF).is_none());

    let cast = CreatureInstruction::Cast(CastInstruction {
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
    });
    let definition = EventAiDefinition {
        subject: EventAiSubject::Guid(WOLF),
        revision: DefinitionRevision { value: 1 },
        rules: vec![EventAiRule {
            source_rule_id: 1,
            event: EventCondition::TimedInCombat(TimeWindow {
                min_ms: 0,
                max_ms: 0,
            }),
            chance_pct: 100,
            allowed_phases: PhaseSet { bits: u32::MAX },
            recurrence: RecurrencePolicy::Once,
            selection: InstructionSelection::All,
            execution: ExecutionPolicy::Ordinary,
            posture: PostureAdmission::Any,
            instructions: vec![cast],
        }],
    };
    let mut ready = Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .eventai_native_definition(definition);
    assert!(apply(&mut ready, WOLF, operation));
    assert_eq!(ready.authored_ranged_posture(WOLF), Some((25.0, 0.0)));
}

#[test]
fn stationary_movement_prevents_the_next_patrol_leg() {
    let mut world =
        patroller_at_its_first_point(Waypoint::passing(1, p(0.0, 0.0, 10.0))).walking_to(WOLF, 2);
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::ReplaceIdle(IdleMovementIntent::Stationary),
    ));
    fire(&mut world, 5_000_000);
    assert!(world.effects().is_empty());
}

#[test]
fn a_zero_script_radius_uses_the_spawn_distance_even_when_it_is_zero() {
    for radius in [0.0, 12.0] {
        let mut world = idle_wolf(p(0.0, 0.0, 10.0), true).wander_distance(WOLF, radius);
        assert!(apply(
            &mut world,
            WOLF,
            MovementOperation::ReplaceIdle(IdleMovementIntent::RandomAroundHomePosition(
                RandomMovementIntent { radius_yd: 0 },
            )),
        ));
        assert_eq!(IdleSink::home_of(&world, WOLF).unwrap().wander_yd, radius);
    }
}

#[test]
fn scripted_random_movement_overrides_the_spawn_radius_and_widens_the_leash() {
    let mut world = idle_wolf(p(0.0, 20.0, 10.0), true)
        .wander_distance(WOLF, 3.0)
        .rolls([99]);
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::ReplaceIdle(IdleMovementIntent::RandomAroundHomePosition(
            RandomMovementIntent { radius_yd: 45 },
        )),
    ));
    fire(&mut world, 0);
    assert!(
        world.effects().is_empty(),
        "still inside the scripted radius"
    );
}

#[test]
fn higher_priority_movers_suspend_and_preserve_random_idle() {
    let random = MovementOperation::ReplaceIdle(IdleMovementIntent::RandomAroundCurrentPosition(
        RandomMovementIntent { radius_yd: 15 },
    ));

    let mut returning = Scenario::new(SETTLED)
        .creature(WOLF, p(20.0, 0.0, 10.0))
        .awake([WOLF])
        .home(WOLF, p(0.0, 0.0, 10.0), true);
    assert!(apply(&mut returning, WOLF, random));
    returning.eventai_returning_home.borrow_mut().insert(WOLF);
    let tick = returning.tick(true, catch_all());
    run_cycle(&mut returning, tick);
    assert_eq!(returning.effects().len(), 1);
    assert!(returning.effects()[0].dest.x < 20.0);
    assert!(matches!(
        returning.eventai_movement.borrow()[&WOLF].idle,
        Some(IdleMovementIntent::RandomAroundCurrentPosition(_))
    ));

    let mut feared = Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .player(HUNTER, p(5.0, 0.0, 10.0))
        .awake([WOLF])
        .home(WOLF, p(0.0, 0.0, 10.0), true)
        .feared_by(WOLF, HUNTER);
    assert!(apply(&mut feared, WOLF, random));
    feared.rolls.borrow_mut().extend([0, 0, 0, 0]);
    let tick = feared.tick(true, catch_all());
    run_cycle(&mut feared, tick);
    assert_eq!(feared.effects().len(), 1);
    assert!(matches!(
        feared.eventai_movement.borrow()[&WOLF].idle,
        Some(IdleMovementIntent::RandomAroundCurrentPosition(_))
    ));

    let mut retreating = Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .player(HUNTER, p(5.0, 0.0, 10.0))
        .awake([WOLF])
        .home(WOLF, p(0.0, 0.0, 10.0), true)
        .attacking(WOLF, HUNTER)
        .routing(WOLF);
    assert!(apply(&mut retreating, WOLF, random));
    let tick = retreating.tick(false, catch_all());
    run_cycle(&mut retreating, tick);
    assert_eq!(retreating.effects().len(), 1);
    assert!(matches!(
        retreating.eventai_movement.borrow()[&WOLF].idle,
        Some(IdleMovementIntent::RandomAroundCurrentPosition(_))
    ));
}

#[test]
fn lifecycle_cleanup_and_revision_adoption_drop_old_movement_intent() {
    let mut world = Scenario::new(SETTLED).creature(WOLF, p(0.0, 0.0, 10.0));
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::ReplaceIdle(IdleMovementIntent::Stationary)
    ));
    EventAiWorld::adopt_eventai_revision(&mut world, WOLF, DefinitionRevision { value: 9 });
    assert!(!world.eventai_movement.borrow().contains_key(&WOLF));

    let mut despawned = Scenario::new(SETTLED).creature(WOLF, p(0.0, 0.0, 10.0));
    assert!(apply(
        &mut despawned,
        WOLF,
        MovementOperation::ReplaceIdle(IdleMovementIntent::Stationary)
    ));
    despawned.clear_eventai_summon(WOLF);
    assert!(!despawned.eventai_movement.borrow().contains_key(&WOLF));
}

#[test]
fn refused_chase_navigation_produces_target_not_reachable() {
    let definition = EventAiDefinition {
        subject: EventAiSubject::Guid(WOLF),
        revision: DefinitionRevision { value: 1 },
        rules: vec![EventAiRule {
            source_rule_id: 36,
            event: EventCondition::TargetNotReachable,
            chance_pct: 100,
            allowed_phases: PhaseSet { bits: u32::MAX },
            recurrence: RecurrencePolicy::RepeatOnEvent,
            selection: InstructionSelection::All,
            execution: ExecutionPolicy::Ordinary,
            posture: PostureAdmission::Any,
            instructions: vec![CreatureInstruction::Speak(SpeakInstruction {
                mode: SpeechMode::Say,
                broadcast_ids: vec![900],
                legacy_text: String::new(),
                target: InstructionTarget::SelfActor,
            })],
        }],
    };
    let mut world = Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .awake([WOLF])
        .home(WOLF, p(0.0, 0.0, 10.0), false)
        .player(HUNTER, p(15.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .detour(WOLF, (0.0, 0.0))
        .eventai_native_definition(definition)
        .eventai_broadcast(900, "Blocked", crate::chat::CHAT_SAY);
    world.rolls.borrow_mut().extend([0, 0]);

    let tick = world.tick(false, catch_all());
    run_cycle(&mut world, tick);

    assert_eq!(
        world.eventai_speech(),
        vec![(WOLF, crate::chat::CHAT_SAY, "Blocked".into())]
    );
    assert!(world.effects().is_empty());
}

fn arrival_rule(arrival: MovementInform) -> EventAiDefinition {
    EventAiDefinition {
        subject: EventAiSubject::Guid(WOLF),
        revision: DefinitionRevision { value: 1 },
        rules: vec![EventAiRule {
            source_rule_id: 29,
            event: EventCondition::OnMovementInform(arrival),
            chance_pct: 100,
            allowed_phases: PhaseSet { bits: u32::MAX },
            recurrence: RecurrencePolicy::Repeat(TimeWindow {
                min_ms: 5000,
                max_ms: 5000,
            }),
            selection: InstructionSelection::All,
            execution: ExecutionPolicy::Ordinary,
            posture: PostureAdmission::Any,
            instructions: vec![CreatureInstruction::Speak(SpeakInstruction {
                mode: SpeechMode::Say,
                broadcast_ids: vec![900],
                legacy_text: String::new(),
                target: InstructionTarget::SelfActor,
            })],
        }],
    }
}

#[test]
fn only_a_landed_move_point_reports_its_exact_id_and_respects_cooldown() {
    let start = p(0.0, 0.0, 10.0);
    let mut world = Scenario::new(500_000)
        .creature(WOLF, start)
        .flying(WOLF, start, p(5.0, 0.0, 10.0), 0, 1000)
        .eventai_native_definition(arrival_rule(MovementInform::Point(1)))
        .eventai_broadcast(900, "Arrived", crate::chat::CHAT_SAY);
    world.legs.borrow_mut()[0].inform_point = Some(1);
    world.movement_inform(WOLF, MovementInform::Waypoint(1));
    world.movement_inform(WOLF, MovementInform::Point(0));
    let tick = world.tick(false, catch_all());
    advance_legs(&mut world, &tick);
    assert!(world.eventai_speech().is_empty());
    world.advance_clock(500_000);
    let tick = world.tick(false, catch_all());
    advance_legs(&mut world, &tick);
    assert_eq!(world.eventai_speech().len(), 1);
    world.movement_inform(WOLF, MovementInform::Point(1));
    assert_eq!(world.eventai_speech().len(), 1);
    world.advance_clock(5_000_000);
    world.movement_inform(WOLF, MovementInform::Point(1));
    assert_eq!(world.eventai_speech().len(), 2);
}

#[test]
fn a_halted_move_point_has_no_arrival() {
    let start = p(0.0, 0.0, 10.0);
    let mut world = Scenario::new(500_000)
        .creature(WOLF, start)
        .flying(WOLF, start, p(5.0, 0.0, 10.0), 0, 1000)
        .rooted(WOLF)
        .eventai_native_definition(arrival_rule(MovementInform::Point(1)))
        .eventai_broadcast(900, "Arrived", crate::chat::CHAT_SAY);
    world.legs.borrow_mut()[0].inform_point = Some(1);
    for _ in 0..2 {
        let tick = world.tick(false, catch_all());
        advance_legs(&mut world, &tick);
        world.advance_clock(1_000_000);
    }
    assert!(world.eventai_speech().is_empty());
}

#[test]
fn waypoint_arrival_uses_the_source_point_once_before_the_wait() {
    let mut world = patroller_at_its_first_point(Waypoint {
        source_point: 37,
        wait_ms: 10_000,
        ..Waypoint::passing(1, p(0.0, 0.0, 10.0))
    })
    .eventai_native_definition(arrival_rule(MovementInform::Waypoint(37)))
    .eventai_broadcast(900, "Arrived", crate::chat::CHAT_SAY);
    fire(&mut world, 0);
    assert_eq!(world.eventai_speech().len(), 1);
    fire(&mut world, 6_000_000);
    assert_eq!(world.eventai_speech().len(), 1);
}

#[test]
fn scripted_home_faces_the_saved_heading_on_the_final_spline() {
    let mut world = returning_wolf(p(13.0, 0.0, 10.0), p(0.0, 0.0, 10.0));
    let pose = eventai::HomePose {
        x: 10f32.to_bits(),
        y: 0,
        z: 10f32.to_bits(),
        facing: 1.25f32.to_bits(),
    };
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::SetHome(eventai::HomePosition::Provided(pose))
    ));
    run_once(&mut world);
    assert_eq!(world.effects()[0].dest, pose.point());
    assert!(world.effects()[0].facing);
    assert_eq!(world.effects()[0].facing_angle, 1.25);
}

#[test]
fn a_coincident_point_still_reports_its_arrival_once() {
    let at = p(8.0, 3.0, 10.0);
    let mut world = Scenario::new(1000)
        .creature(WOLF, at)
        .flying(WOLF, at, at, 0, 1)
        .eventai_native_definition(arrival_rule(MovementInform::Point(1)))
        .eventai_broadcast(900, "Arrived", crate::chat::CHAT_SAY);
    world.legs.borrow_mut()[0].inform_point = Some(1);
    for _ in 0..2 {
        let tick = world.tick(false, catch_all());
        advance_legs(&mut world, &tick);
        world.advance_clock(6_000_000);
    }
    assert_eq!(world.eventai_speech().len(), 1);
}

#[test]
fn a_one_shot_route_saves_its_final_pose_after_the_wait_and_restarts_the_default() {
    let at = p(12.0, 0.0, 10.0);
    let mut world = Scenario::new(SETTLED)
        .creature(WOLF, at)
        .awake([WOLF])
        .home(WOLF, p(20.0, 0.0, 10.0), false)
        .rolls([99; 4])
        .detailed_route(
            WOLF,
            &[Waypoint {
                wait_ms: 500,
                script_id: 7,
                facing: Some(1.5),
                ..Waypoint::passing(1, at)
            }],
        );
    let idle = IdleMovementIntent::RandomAroundHomePosition(RandomMovementIntent { radius_yd: 8 });
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::StartWaypoints(eventai::StartWaypoints {
            origin: 0,
            point: 1,
            delay_ms: 0,
            repeat: false,
            guid: 0,
            entry: 0,
        })
    ));
    fire(&mut world, 0);
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::SetDefault(eventai::DefaultMovement {
            idle,
            always_replace: true
        })
    ));
    fire(&mut world, 499_000);
    assert_eq!(world.script_repeat(WOLF), Some(false));
    assert_eq!(world.patrol_progress(WOLF).reached, 1);
    fire(&mut world, 1_000);
    assert_eq!(world.script_repeat(WOLF), None);
    assert_eq!(world.movement_intent(WOLF).unwrap().idle, Some(idle));
    assert_eq!(world.return_home_of(WOLF).unwrap().at, at);
    assert_eq!(world.home_facing(WOLF), Some(1.5));
    assert_eq!(*world.movement_scripts.borrow(), [(WOLF, 7)]);
}

#[test]
fn targeted_home_retains_only_the_bottom_generator_when_clear_is_unset() {
    let at = p(12.0, 0.0, 10.0);
    let mut world = Scenario::new(SETTLED)
        .creature(WOLF, at)
        .home(WOLF, at, false);
    let random =
        IdleMovementIntent::RandomAroundCurrentPosition(RandomMovementIntent { radius_yd: 7 });
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::ReplaceIdle(random)
    ));
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::PushIdle(IdleMovementIntent::Stationary)
    ));
    assert!(world.idle_stationary(WOLF));
    assert!(world.eventai_move_home(WOLF));
    assert_eq!(world.movement_intent(WOLF).unwrap().idle, Some(random));
    assert_eq!(world.home_of(WOLF).unwrap().at, at);
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::ReplaceIdle(IdleMovementIntent::Stationary)
    ));
    assert!(world.eventai_move_home(WOLF));
    assert!(world.idle_stationary(WOLF));
}

#[test]
fn a_missing_default_path_can_be_installed_without_interrupting_a_return() {
    let mut world = returning_wolf(p(13.0, 0.0, 10.0), p(10.0, 0.0, 10.0));
    let idle = IdleMovementIntent::Patrol(PatrolIntent { path_id: 0 });
    assert!(apply(
        &mut world,
        WOLF,
        MovementOperation::SetDefault(eventai::DefaultMovement {
            idle,
            always_replace: true
        })
    ));
    assert!(world.returning_home(WOLF));
    assert_eq!(
        world.movement_intent(WOLF).unwrap().default_idle,
        Some(idle)
    );
    assert!(world.route_of(WOLF).is_empty());
    run_once(&mut world);
    assert_eq!(world.effects()[0].dest, p(10.0, 0.0, 10.0));
}

#[test]
fn scripted_chase_keeps_the_victim_and_uses_the_authored_gap_and_angle() {
    let mut world = wolf_fighting(p(12.0, 0.0, 10.0)).attacking(WOLF, HUNTER);
    let motion = eventai::FollowInstruction {
        offset_bits: 3f32.to_bits(),
        angle_bits: std::f32::consts::PI.to_bits(),
        random_angle: false,
    };
    assert!(world.eventai_chase(WOLF, HUNTER, motion));
    let tick = world.tick(false, catch_all());
    run_cycle(&mut world, tick);
    assert_eq!(world.eventai_victim(WOLF), Some(HUNTER));
    // A three-yard gap between models with half-yard radii.
    assert!(near(world.effects()[0].dest, p(8.0, 0.0, 10.0), 0.001));
}
