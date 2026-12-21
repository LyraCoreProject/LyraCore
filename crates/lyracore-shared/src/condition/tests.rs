use super::*;
use std::collections::HashMap;

/// A level 20 Human Warrior targeted by a creature of entry 500 placed as spawn 9001.
struct Facts {
    target: Option<SubjectFacts>,
    source: Option<SubjectFacts>,
    quest: QuestState,
    event_running: bool,
    items: u32,
    skill: Option<u16>,
    nearby: Option<(Subject, Nearby, u32)>,
}

impl Default for Facts {
    fn default() -> Self {
        Self {
            target: Some(SubjectFacts {
                level: 20,
                race: 1,
                class: 1,
                alive: true,
                health_percent: 50.0,
                player_owned: true,
                ..SubjectFacts::default()
            }),
            source: Some(SubjectFacts {
                kind: ObjectKind::Creature,
                entry: 500,
                spawn_guid: 9001,
                ..SubjectFacts::default()
            }),
            quest: QuestState::Absent,
            event_running: false,
            items: 0,
            skill: None,
            nearby: None,
        }
    }
}

impl ConditionFacts for Facts {
    fn subject(&mut self, who: Subject) -> Option<SubjectFacts> {
        match who {
            Subject::Target => self.target,
            Subject::Source => self.source,
        }
    }

    fn creature_group_leader(&mut self, who: Subject) -> Option<u32> {
        Some(if self.subject(who)?.spawn_guid == 9001 {
            54054
        } else {
            0
        })
    }

    fn creature_group_dead(&mut self, who: Subject) -> Option<bool> {
        Some(self.subject(who)?.spawn_guid == 9001)
    }

    fn object_spawned(&mut self, who: Subject) -> Option<bool> {
        Some(self.subject(who)?.spawn_guid == 40135)
    }

    fn object_state(&mut self, _: Subject) -> Option<u8> {
        Some(2)
    }
    fn object_loot_state(&mut self, _: Subject) -> Option<u8> {
        Some(1)
    }

    fn saved_variable(&mut self, index: u32) -> Option<u32> {
        Some(match index {
            30050 => 7,
            1 => u32::MAX,
            _ => 0,
        })
    }

    fn instance_data(&mut self, _: Subject, field: u32) -> Option<u32> {
        (field == 6).then_some(3)
    }
    fn instance_criteria(&mut self, _: Subject, map: u32, criterion: u32) -> Option<bool> {
        (map == 309).then_some(criterion == 1)
    }
    fn map_event_active(&mut self, _: Subject, event: u32) -> Option<bool> {
        Some(event == 4021)
    }
    fn map_event_data(&mut self, _: Subject, _: u32, index: u32) -> Option<u32> {
        Some(if index == 0 { 10 } else { 0 })
    }
    fn map_event_targets(&mut self, _: Subject, event: u32) -> Option<Vec<u64>> {
        Some(if event == 4021 { vec![1, 2, 3] } else { vec![] })
    }
    fn with_event_target(&mut self, source: Subject, guid: u64) -> Option<Box<Self>> {
        if guid == 2 {
            return None;
        }
        let mut child = Self {
            source: self.subject(source),
            ..Self::default()
        };
        child.target.as_mut()?.level = if guid == 1 { 20 } else { 10 };
        Some(Box::new(child))
    }
    fn with_object(
        &mut self,
        source: Subject,
        spawn: u32,
    ) -> Result<Option<Box<Self>>, Unavailable> {
        Ok((spawn == 40135).then(|| {
            Box::new(Self {
                target: Some(SubjectFacts {
                    kind: ObjectKind::GameObject,
                    spawn_guid: spawn,
                    ..SubjectFacts::default()
                }),
                source: self.subject(source),
                ..Self::default()
            })
        }))
    }

    fn line_of_sight(&mut self, source: Subject, target: Subject) -> Option<bool> {
        Some(source != target)
    }

    fn moving(&mut self, who: Subject) -> Option<bool> {
        Some(who == Subject::Target)
    }

    fn position(&mut self, who: Subject) -> Option<[f32; 3]> {
        Some(match who {
            Subject::Target => [0.0, 0.0, 9.75],
            Subject::Source => [0.0; 3],
        })
    }

    fn bounding_radius(&mut self, _: Subject) -> Option<f32> {
        Some(0.5)
    }

    fn map_id(&mut self) -> Option<u32> {
        Some(0)
    }

    fn quest(&mut self, _who: Subject, _quest: u32) -> Option<QuestState> {
        Some(self.quest)
    }

    fn quest_available(&mut self, who: Subject, quest: u32) -> Result<bool, Unavailable> {
        if self.quest == QuestState::Missing {
            return Err(Unavailable::MissingQuest(quest));
        }
        Ok(who == Subject::Source && quest == 777)
    }

    fn nearby(&mut self, who: Subject, candidate: Nearby, radius: u32) -> Option<bool> {
        Some(self.nearby? == (who, candidate, radius))
    }

    fn same_map_instance(&mut self) -> Option<bool> {
        Some(true)
    }
    fn cant_path_to_victim(&mut self, who: Subject) -> Option<bool> {
        Some(who == Subject::Source)
    }
    fn last_waypoint(&mut self, who: Subject) -> Option<u32> {
        (who == Subject::Source).then_some(7)
    }
    fn flag_field(&mut self, who: Subject, field: u32) -> Option<u32> {
        match field {
            147 => Some(if who == Subject::Source { 2 } else { 0 }),
            0x20 => Some(0x21),
            0x501 => Some(0x80),
            _ => None,
        }
    }

    fn reaction_to(&mut self, from: Subject, to: Subject) -> Option<u8> {
        match (from, to) {
            (Subject::Target, Subject::Source) => Some(4),
            (Subject::Source, Subject::Target) => Some(3),
            _ => None,
        }
    }

    fn holiday_running(&mut self, id: u32) -> Option<bool> {
        Some(id == 283 && self.event_running)
    }
    fn game_event_running(&mut self, _event: u32) -> Option<bool> {
        Some(self.event_running)
    }

    fn item_count(&mut self, _who: Subject, _item: u32, _with_bank: bool) -> Option<u32> {
        Some(self.items)
    }

    fn skill(&mut self, _who: Subject, _skill: u32) -> Option<Option<u16>> {
        Some(self.skill)
    }
}

fn row(kind: ConditionKind, a: u32, b: u32) -> Condition {
    Condition {
        kind,
        values: [a, b, 0, 0],
        flags: 0,
    }
}

fn eval(id: u32, facts: &mut Facts, rows: &HashMap<u32, Condition>) -> Result<bool, Unavailable> {
    evaluate(id, facts, |id| rows.get(&id).copied())
}

fn option(kind: u32, a: u32, b: u32, facts: &mut Facts) -> Result<bool, Unavailable> {
    evaluate_option(kind, a, b, facts, |_| None)
}

#[test]
fn stored_codes_keep_existing_realm_meanings() {
    for (code, kind) in [
        (-3, ConditionKind::Not),
        (-2, ConditionKind::Any),
        (-1, ConditionKind::All),
        (0, ConditionKind::Always),
        (6, ConditionKind::Team),
        (8, ConditionKind::QuestRewarded),
        (9, ConditionKind::QuestTaken),
        (11, ConditionKind::SavedVariable),
        (12, ConditionKind::ActiveGameEvent),
        (14, ConditionKind::RaceClass),
        (15, ConditionKind::Level),
        (19, ConditionKind::QuestAvailable),
        (22, ConditionKind::QuestAbsent),
        (59, ConditionKind::AreaExplored),
        (24, ConditionKind::Unsupported(24)),
        (99, ConditionKind::Unsupported(99)),
        (i32::MIN, ConditionKind::Unsupported(i32::MIN)),
    ] {
        assert_eq!(ConditionKind::from_code(code), kind);
        assert_eq!(kind.code(), code);
    }
}

#[test]
fn saved_variables_compare_unsigned_values_to_signed_operands_without_subjects() {
    let mut facts = Facts {
        source: None,
        target: None,
        ..Facts::default()
    };
    let mut check = row(ConditionKind::SavedVariable, 0, 0);
    assert!(usable_without_character(1, |_| Some(check)));
    for (index, operand, comparison, expected) in [
        (0, 0, 0, true),
        (30050, 7, 1, true),
        (30050, 7, 2, true),
        (30050, 8, 1, false),
        (30050, 6, 2, false),
        (1, u32::MAX, 0, false),
        (1, i32::MAX as u32, 1, true),
        (30056, u32::MAX, 2, false),
    ] {
        check.values = [index, operand, comparison, 0];
        assert_eq!(evaluate(1, &mut facts, |_| Some(check)), Ok(expected));
    }
    check.flags = flag::REVERSE_RESULT;
    for values in [[30050, 13, 0, 0], [30050, u32::MAX, 1, 0], [1, 0, 3, 0]] {
        check.values = values;
        assert_eq!(validate(1, |_| Some(check)), Err(Unavailable::Operands(11)));
    }
    check.values = [30050, 12, 0, 0];
    assert_eq!(evaluate(1, &mut facts, |_| Some(check)), Ok(true));
    assert!(evaluate(1, &mut NoFacts, |_| Some(check)).is_err());
}

#[test]
fn quest_available_reads_takeability_for_the_effective_character() {
    let mut facts = Facts::default();
    let mut available = row(ConditionKind::QuestAvailable, 777, 99);
    assert_eq!(validate(1, |_| Some(available)), Ok(()));
    assert!(!usable_without_character(1, |_| Some(available)));
    assert_eq!(evaluate(1, &mut facts, |_| Some(available)), Ok(false));
    available.flags = flag::SWAP_TARGETS | flag::REVERSE_RESULT;
    assert_eq!(evaluate(1, &mut facts, |_| Some(available)), Ok(false));
    facts.source = facts.target;
    available.flags = flag::SWAP_TARGETS;
    assert_eq!(evaluate(1, &mut facts, |_| Some(available)), Ok(true));
    available.values[0] = 0;
    assert_eq!(
        validate(1, |_| Some(available)),
        Err(Unavailable::Operands(19))
    );
}

#[test]
fn quest_taken_distinguishes_incomplete_complete_failed_and_rewarded() {
    for (state, expected) in [
        (QuestState::Absent, [false, false, false, false]),
        (QuestState::Incomplete, [true, true, false, true]),
        (QuestState::Complete, [true, false, true, true]),
        (QuestState::Failed, [false, false, false, false]),
        (QuestState::Rewarded, [false, false, false, false]),
    ] {
        let mut facts = Facts {
            quest: state,
            ..Facts::default()
        };
        for (operand, expected) in expected.into_iter().enumerate() {
            assert_eq!(
                option(encoded::QUEST_TAKEN, 777, operand as u32, &mut facts),
                Ok(expected)
            );
        }
        assert_eq!(
            option(encoded::QUEST_REWARDED, 777, 0, &mut facts),
            Ok(state == QuestState::Rewarded)
        );
        assert_eq!(
            option(encoded::QUEST_NONE, 777, 0, &mut facts),
            Ok(matches!(state, QuestState::Absent | QuestState::Failed))
        );
    }
}

#[test]
fn level_team_and_race_class_read_both_operands() {
    for (kind, a, b, expected) in [
        (encoded::LEVEL, 20, 0, true),
        (encoded::LEVEL, 21, 0, false),
        (encoded::LEVEL, 19, 1, true),
        (encoded::LEVEL, 21, 1, false),
        (encoded::LEVEL, 21, 2, true),
        (encoded::LEVEL, 19, 2, false),
        (encoded::TEAM, 469, 0, true),
        (encoded::TEAM, 67, 0, false),
        (encoded::RACE_CLASS, 1, 1, true),
        (encoded::RACE_CLASS, 2, 1, false),
        (encoded::RACE_CLASS, 1, 2, false),
        (encoded::RACE_CLASS, 0, 1, true),
        (encoded::RACE_CLASS, 1, 0, true),
        (encoded::RACE_CLASS, 0x101, 0x21, true),
    ] {
        assert_eq!(option(kind, a, b, &mut Facts::default()), Ok(expected));
    }
}

#[test]
fn compound_references_and_reverse_flags_preserve_boolean_semantics() {
    let mut rows = HashMap::from([
        (1, row(ConditionKind::Level, 20, 0)),
        (2, row(ConditionKind::QuestRewarded, 777, 0)),
        (3, row(ConditionKind::Not, 2, 0)),
        (4, row(ConditionKind::All, 1, 3)),
        (5, row(ConditionKind::Any, 1, 2)),
    ]);
    let mut facts = Facts::default();
    assert_eq!(eval(2, &mut facts, &rows), Ok(false));
    assert_eq!(eval(3, &mut facts, &rows), Ok(true));
    assert_eq!(eval(4, &mut facts, &rows), Ok(true));
    assert_eq!(eval(5, &mut facts, &rows), Ok(true));
    rows.get_mut(&4).unwrap().flags = flag::REVERSE_RESULT;
    assert_eq!(eval(4, &mut facts, &rows), Ok(false));
}

#[test]
fn a_game_event_condition_follows_its_event_alone_and_reversed_or_combined() {
    const FESTIVAL: u32 = 12;
    let mut reversed = row(ConditionKind::ActiveGameEvent, FESTIVAL, 0);
    reversed.flags = flag::REVERSE_RESULT;
    let rows = HashMap::from([
        (1, row(ConditionKind::ActiveGameEvent, FESTIVAL, 0)),
        (2, reversed),
        (3, row(ConditionKind::Level, 20, 0)),
        (4, row(ConditionKind::All, 1, 3)),
        (5, row(ConditionKind::Any, 2, 6)),
        (6, row(ConditionKind::ActiveGameEvent, 0, 0)),
    ]);
    let mut on = Facts {
        event_running: true,
        ..Facts::default()
    };
    let mut off = Facts::default();
    assert_eq!(
        [eval(1, &mut on, &rows), eval(1, &mut off, &rows)],
        [Ok(true), Ok(false)]
    );
    assert_eq!(
        [eval(2, &mut on, &rows), eval(2, &mut off, &rows)],
        [Ok(false), Ok(true)]
    );
    assert_eq!(
        [eval(4, &mut on, &rows), eval(4, &mut off, &rows)],
        [Ok(true), Ok(false)]
    );
    assert_eq!(eval(5, &mut off, &rows), Err(Unavailable::Operands(12)));
}

#[test]
fn unsupported_missing_cyclic_and_invalid_conditions_stay_unavailable_under_negation() {
    for bad in [
        row(ConditionKind::LastWaypoint, 7, 3),
        row(ConditionKind::Reaction, 8, 0),
        row(ConditionKind::Reaction, 4, 3),
        row(ConditionKind::HasFlag, 0x502, 2),
        row(ConditionKind::HasFlag, 3, 2),
        row(ConditionKind::Unsupported(99), 0, 0),
        row(ConditionKind::Not, 99, 0),
        row(ConditionKind::Not, 2, 0),
        row(ConditionKind::Level, 0, 0),
        row(ConditionKind::NearbyCreature, 0, 5),
        row(ConditionKind::NearbyGameObject, 1, u32::MAX),
        row(ConditionKind::NearbyPlayer, 3, 5),
        row(ConditionKind::NearbyPlayer, 0, 0),
    ] {
        let rows = HashMap::from([
            (1, row(ConditionKind::Not, 2, 0)),
            (2, bad),
            (3, row(ConditionKind::Always, 0, 0)),
            (4, row(ConditionKind::Any, 3, 1)),
        ]);
        for id in [1, 4] {
            assert!(eval(id, &mut Facts::default(), &rows).is_err());
            assert!(validate(id, |id| rows.get(&id).copied()).is_err());
        }
        let mut reverse = bad;
        reverse.flags = flag::REVERSE_RESULT;
        let rows = HashMap::from([(2, reverse)]);
        assert!(eval(2, &mut Facts::default(), &rows).is_err());
    }
}

#[test]
fn work_is_bounded_even_when_an_acyclic_graph_reuses_subtrees() {
    let result = evaluate(1, &mut Facts::default(), |id| {
        Some(if id < 20 {
            row(ConditionKind::All, id + 1, id + 1)
        } else {
            row(ConditionKind::Always, 0, 0)
        })
    });
    assert_eq!(result, Err(Unavailable::Limit));
}

#[test]
fn invalid_race_class_masks_stay_unavailable_under_reverse_and_not() {
    for (race, class) in [(0, 0), (0x100, 0), (0, 0x20)] {
        for flags in [0, flag::REVERSE_RESULT] {
            let mut invalid = row(ConditionKind::RaceClass, race, class);
            invalid.flags = flags;
            let rows = HashMap::from([(1, invalid), (2, row(ConditionKind::Not, 1, 0))]);
            for id in [1, 2] {
                assert_eq!(
                    eval(id, &mut Facts::default(), &rows),
                    Err(Unavailable::Operands(14))
                );
            }
        }
    }
}

#[test]
fn a_missing_quest_subject_stays_unavailable_under_reverse_not_and_or() {
    for kind in [
        ConditionKind::QuestRewarded,
        ConditionKind::QuestTaken,
        ConditionKind::QuestAvailable,
        ConditionKind::QuestAbsent,
    ] {
        for flags in [0, flag::REVERSE_RESULT] {
            let mut missing_quest = row(kind, 777, 0);
            missing_quest.flags = flags;
            let rows = HashMap::from([
                (1, missing_quest),
                (2, row(ConditionKind::Not, 1, 0)),
                (3, row(ConditionKind::Always, 0, 0)),
                (4, row(ConditionKind::Any, 3, 1)),
            ]);
            let mut facts = Facts {
                quest: QuestState::Missing,
                ..Facts::default()
            };
            for id in [1, 2, 4] {
                assert_eq!(
                    eval(id, &mut facts, &rows),
                    Err(Unavailable::MissingQuest(777))
                );
            }
        }
    }
}

#[test]
fn a_missing_subject_fails_before_the_reverse_flag_and_a_swap_reads_the_other_subject() {
    let mut reversed_team = row(ConditionKind::Team, 469, 0);
    reversed_team.flags = flag::REVERSE_RESULT;
    let mut swapped_entry = row(ConditionKind::SourceEntry, 500, 0);
    swapped_entry.flags = flag::SWAP_TARGETS;
    let rows = HashMap::from([
        (1, reversed_team),
        (2, row(ConditionKind::SourceEntry, 500, 0)),
        (3, swapped_entry),
        (4, row(ConditionKind::SpawnGuid, 1, 9001)),
    ]);
    let mut no_target = Facts {
        target: None,
        ..Facts::default()
    };
    // vmangos `Meets` returns false for a missing Character before it applies REVERSE_RESULT.
    assert_eq!(eval(1, &mut no_target, &rows), Ok(false));
    assert_eq!(eval(2, &mut no_target, &rows), Ok(true));
    assert_eq!(eval(4, &mut no_target, &rows), Ok(true));
    // Swapped, the creature source is read as the target and the Character as the source.
    assert_eq!(eval(3, &mut Facts::default(), &rows), Ok(false));
    assert_eq!(eval(3, &mut no_target, &rows), Ok(false));
}

#[test]
fn items_skills_and_health_compare_as_vmangos_does() {
    let rows = HashMap::from([
        (1, row(ConditionKind::Item, 2589, 3)),
        (2, row(ConditionKind::Skill, 129, 150)),
        (3, row(ConditionKind::SkillBelow, 129, 1)),
        (4, row(ConditionKind::SkillBelow, 129, 150)),
        (5, row(ConditionKind::HealthPercent, 50, 2)),
        (6, row(ConditionKind::HealthPercent, 51, 1)),
    ]);
    let mut facts = Facts {
        items: 3,
        skill: Some(149),
        ..Facts::default()
    };
    assert_eq!(eval(1, &mut facts, &rows), Ok(true));
    assert_eq!(eval(2, &mut facts, &rows), Ok(false));
    assert_eq!(eval(3, &mut facts, &rows), Ok(false));
    assert_eq!(eval(4, &mut facts, &rows), Ok(true));
    assert_eq!(eval(5, &mut facts, &rows), Ok(true));
    assert_eq!(eval(6, &mut facts, &rows), Ok(false));
    facts.skill = None;
    assert_eq!(eval(3, &mut facts, &rows), Ok(true));
    assert_eq!(eval(4, &mut facts, &rows), Ok(false));
}

#[test]
fn a_fact_the_check_cannot_read_leaves_the_condition_unavailable() {
    let rows = HashMap::from([
        (1, row(ConditionKind::ReputationRankMin, 529, 4)),
        (2, row(ConditionKind::Not, 1, 0)),
    ]);
    for id in [1, 2] {
        assert_eq!(
            eval(id, &mut Facts::default(), &rows),
            Err(Unavailable::Fact(5))
        );
    }
    assert_eq!(validate(2, |id| rows.get(&id).copied()), Ok(()));
}

#[test]
fn only_conditions_that_read_no_character_are_usable_without_one() {
    let rows = HashMap::from([
        (1, row(ConditionKind::Team, 469, 0)),
        (2, row(ConditionKind::ActiveGameEvent, 12, 0)),
        (3, row(ConditionKind::Not, 1, 0)),
        (4, row(ConditionKind::All, 2, 2)),
        (5, row(ConditionKind::Any, 2, 1)),
        (6, row(ConditionKind::Level, 10, 1)),
    ]);
    let usable = |id| usable_without_character(id, |id| rows.get(&id).copied());
    assert_eq!(
        [1, 2, 3, 4, 5, 6].map(usable),
        [false, true, false, true, false, true]
    );
    assert_eq!(team(1, |id| rows.get(&id).copied()), Some(469));
    assert_eq!(team(2, |id| rows.get(&id).copied()), None);
}

#[test]
fn target_distance_subtracts_both_radii_before_truncating_yards() {
    let mut facts = Facts::default();
    for (value, op, expected) in [(8, 2, true), (8, 0, true), (9, 1, false), (7, 2, false)] {
        let rows = HashMap::from([(2428, row(ConditionKind::from_code(38), value, op))]);
        assert_eq!(eval(2428, &mut facts, &rows), Ok(expected));
    }
}

#[test]
fn nearby_searches_follow_the_swapped_target_and_reverse_only_known_results() {
    for (code, values, candidate) in [
        (
            20,
            [500, 0, 0, 0],
            Nearby::Creature {
                entry: 500,
                corpse: false,
                exclude_self: false,
            },
        ),
        (
            20,
            [500, 10, 1, 2],
            Nearby::Creature {
                entry: 500,
                corpse: true,
                exclude_self: true,
            },
        ),
        (21, [600, 12, 0, 0], Nearby::GameObject(600)),
        (56, [0, 25, 0, 0], Nearby::AlivePlayer),
        (56, [1, 25, 0, 0], Nearby::HostilePlayer),
        (56, [2, 25, 0, 0], Nearby::FriendlyPlayer),
    ] {
        let mut facts = Facts::default();
        let mut condition = Condition {
            kind: ConditionKind::from_code(code),
            values,
            flags: flag::REVERSE_RESULT,
        };
        assert_eq!(
            evaluate(1, &mut facts, |_| Some(condition)),
            Err(Unavailable::Fact(code))
        );
        facts.nearby = Some((Subject::Source, candidate, values[1]));
        assert_eq!(evaluate(1, &mut facts, |_| Some(condition)), Ok(true));
        condition.flags |= flag::SWAP_TARGETS;
        assert_eq!(evaluate(1, &mut facts, |_| Some(condition)), Ok(false));
        condition.flags = flag::SWAP_TARGETS;
        assert_eq!(evaluate(1, &mut facts, |_| Some(condition)), Ok(true));
        facts.source = None;
        condition.flags |= flag::REVERSE_RESULT;
        assert_eq!(evaluate(1, &mut facts, |_| Some(condition)), Ok(false));
    }
}

#[test]
fn sight_requires_both_objects_and_movement_follows_the_swapped_target() {
    let mut facts = Facts::default();
    let mut sight = row(ConditionKind::from_code(37), 0, 0);
    sight.flags = flag::REVERSE_RESULT;
    let moving = row(ConditionKind::from_code(39), 0, 0);
    let mut idle_source = moving;
    idle_source.flags = flag::REVERSE_RESULT | flag::SWAP_TARGETS;
    let rows = HashMap::from([(2319, sight), (981, moving), (268, idle_source)]);
    assert_eq!(eval(2319, &mut facts, &rows), Ok(false));
    assert_eq!(eval(981, &mut facts, &rows), Ok(true));
    assert_eq!(eval(268, &mut facts, &rows), Ok(true));
    facts.source = None;
    assert_eq!(eval(2319, &mut facts, &rows), Ok(false));
    assert_eq!(eval(268, &mut facts, &rows), Ok(false));
}

#[test]
fn object_checks_require_a_gameobject_and_restore_the_parent_target() {
    let mut facts = Facts::default();
    let mut rows = HashMap::from([
        (122, row(ConditionKind::from_code(48), 0, 0)),
        (123, row(ConditionKind::from_code(49), 1, 0)),
        (192, row(ConditionKind::from_code(55), 2, 0)),
        (500, row(ConditionKind::ObjectFits, 40135, 122)),
        (501, row(ConditionKind::ObjectFits, 40134, 122)),
        (502, row(ConditionKind::ObjectFits, 40135, 123)),
        (503, row(ConditionKind::ObjectFits, 40135, 192)),
        (504, row(ConditionKind::ObjectFits, 40135, 504)),
        (505, row(ConditionKind::IsPlayer, 0, 0)),
        (506, row(ConditionKind::All, 500, 505)),
    ]);
    for id in [500, 502, 503, 506] {
        assert_eq!(eval(id, &mut facts, &rows), Ok(true));
    }
    for id in [122, 123, 192, 501] {
        assert_eq!(eval(id, &mut facts, &rows), Ok(false));
    }
    assert_eq!(eval(504, &mut facts, &rows), Err(Unavailable::Cycle(504)));
    assert_eq!(
        validate(504, |id| rows.get(&id).copied()),
        Err(Unavailable::Cycle(504))
    );
    rows.get_mut(&122).unwrap().flags = flag::REVERSE_RESULT;
    assert_eq!(eval(500, &mut facts, &rows), Ok(false));
    assert_eq!(eval(122, &mut facts, &rows), Ok(false));
}

#[test]
fn map_event_data_requires_an_active_event_and_all_live_targets_must_pass() {
    let mut facts = Facts::default();
    let mut threshold = row(ConditionKind::from_code(35), 4021, 0);
    threshold.values = [4021, 0, 10, 1];
    let rows = HashMap::from([
        (1, row(ConditionKind::from_code(36), 4021, 0)),
        (2, threshold),
        (3, row(ConditionKind::MapEventData, 8502, 0)),
        (4, row(ConditionKind::Level, 20, 1)),
        (5, row(ConditionKind::from_code(47), 4021, 4)),
        (6, row(ConditionKind::MapEventTargets, 8502, 4)),
        (7, row(ConditionKind::MapEventTargets, 4021, 7)),
        (8, row(ConditionKind::MapEventTargets, 4021, 9)),
        (9, row(ConditionKind::Level, 10, 1)),
    ]);
    for id in [1, 2, 6, 8] {
        assert_eq!(eval(id, &mut facts, &rows), Ok(true));
    }
    for id in [3, 5] {
        assert_eq!(eval(id, &mut facts, &rows), Ok(false));
    }
    assert_eq!(eval(4, &mut facts, &rows), Ok(true));
    assert_eq!(eval(7, &mut facts, &rows), Err(Unavailable::Cycle(7)));
    assert_eq!(
        validate(7, |id| rows.get(&id).copied()),
        Err(Unavailable::Cycle(7))
    );
}

#[test]
fn creature_groups_require_a_creature_source_after_swapping() {
    let mut facts = Facts::default();
    for (kind, leader, expected) in [
        (57, 0, true),
        (57, 54054, true),
        (57, 54055, false),
        (58, 0, true),
    ] {
        let mut condition = row(ConditionKind::from_code(kind), leader, 0);
        assert!(usable_without_character(1, |_| Some(condition)));
        assert_eq!(evaluate(1, &mut facts, |_| Some(condition)), Ok(expected));
        condition.flags = flag::SWAP_TARGETS | flag::REVERSE_RESULT;
        assert_eq!(evaluate(1, &mut facts, |_| Some(condition)), Ok(false));
        std::mem::swap(&mut facts.source, &mut facts.target);
        assert_eq!(evaluate(1, &mut facts, |_| Some(condition)), Ok(!expected));
        std::mem::swap(&mut facts.source, &mut facts.target);
    }
}

#[test]
fn instance_conditions_keep_unknown_fields_unavailable_under_negation() {
    let mut facts = Facts::default();
    let mut unknown = row(ConditionKind::InstanceData, 7, 0);
    unknown.flags = flag::REVERSE_RESULT;
    let mut threshold = row(ConditionKind::from_code(34), 6, 2);
    threshold.values[2] = 1;
    let rows = HashMap::from([
        (1, row(ConditionKind::from_code(18), 309, 1)),
        (2, row(ConditionKind::InstanceScript, 309, 2)),
        (3, threshold),
        (4, unknown),
        (5, row(ConditionKind::InstanceData, 6, 3)),
    ]);
    for id in [1, 3, 5] {
        assert_eq!(eval(id, &mut facts, &rows), Ok(true));
    }
    assert_eq!(eval(2, &mut facts, &rows), Ok(false));
    assert_eq!(eval(4, &mut facts, &rows), Err(Unavailable::Fact(34)));
}

#[test]
fn escort_failure_checks_requested_deaths_and_distance() {
    let mut facts = Facts::default();
    for (flags, yards, failed) in [(1, 0, true), (2, 0, false), (0, 8, true), (0, 9, false)] {
        let rows = HashMap::from([(1, row(ConditionKind::from_code(25), flags, yards))]);
        assert_eq!(eval(1, &mut facts, &rows), Ok(failed));
    }
    facts.source = None;
    let rows = HashMap::from([
        (1, row(ConditionKind::Escort, 2, 0)),
        (2, row(ConditionKind::Escort, 0, 80)),
    ]);
    assert_eq!(eval(1, &mut facts, &rows), Ok(false));
    assert_eq!(eval(2, &mut facts, &rows), Ok(true));
}

#[test]
fn active_holiday_matches_the_event_holiday_id() {
    let mut facts = Facts::default();
    let rows = HashMap::from([
        (1, row(ConditionKind::from_code(26), 283, 0)),
        (2, row(ConditionKind::ActiveHoliday, 284, 0)),
    ]);
    assert_eq!(eval(1, &mut facts, &rows), Ok(false));
    facts.event_running = true;
    assert_eq!(eval(1, &mut facts, &rows), Ok(true));
    assert_eq!(eval(2, &mut facts, &rows), Ok(false));
}

#[test]
fn source_flags_match_any_bit_and_reactions_follow_the_viewer() {
    let mut facts = Facts::default();
    for (code, a, b, normal, swapped) in [
        (31, 147, 2, true, false),
        (31, 147, 3, true, false),
        (31, 147, 1, false, false),
        (44, 4, 1, true, false),
        (44, 4, 0, true, false),
        (44, 3, 2, false, true),
    ] {
        let mut condition = row(ConditionKind::from_code(code), a, b);
        assert_eq!(
            eval(1, &mut facts, &HashMap::from([(1, condition)])),
            Ok(normal)
        );
        condition.flags = flag::SWAP_TARGETS;
        assert_eq!(
            eval(1, &mut facts, &HashMap::from([(1, condition)])),
            Ok(swapped)
        );
    }
}

#[test]
fn movement_conditions_read_the_source_and_compare_the_authored_point_first() {
    let mut facts = Facts::default();
    let mut blocked = row(ConditionKind::from_code(13), 0, 0);
    assert_eq!(
        eval(1, &mut facts, &HashMap::from([(1, blocked)])),
        Ok(true)
    );
    blocked.flags = flag::SWAP_TARGETS;
    assert_eq!(
        eval(1, &mut facts, &HashMap::from([(1, blocked)])),
        Ok(false)
    );
    for (point, op, pass) in [
        (7, 0, true),
        (6, 0, false),
        (8, 1, true),
        (6, 1, false),
        (6, 2, true),
        (8, 2, false),
    ] {
        let rows = HashMap::from([(1, row(ConditionKind::from_code(32), point, op))]);
        assert_eq!(eval(1, &mut facts, &rows), Ok(pass));
    }
}

#[test]
fn has_flag_uses_the_selected_sources_descriptor_size_and_any_matching_bit() {
    let mut facts = Facts::default();
    for (field, mask, swap, expected) in [
        (0x20, 0x30, false, true),
        (0x20, 0x10, false, false),
        (0x501, 0x80, false, false),
        (0x501, 0x80, true, true),
    ] {
        let mut test = row(ConditionKind::HasFlag, field, mask);
        if swap {
            test.flags = flag::SWAP_TARGETS;
        }
        assert_eq!(evaluate(1, &mut facts, |_| Some(test)), Ok(expected));
    }
    facts.source.as_mut().unwrap().kind = ObjectKind::GameObject;
    assert_eq!(
        evaluate(1, &mut facts, |_| Some(row(
            ConditionKind::HasFlag,
            0x20,
            1
        ))),
        Ok(false)
    );
}
