use super::*;
use crate::world_source::{sqlite_fixture, FixtureTable, WorldSource};
use rusqlite::types::Value::{Integer as N, Text};

fn quest<'a>(
    columns: &[(&'a str, &str)],
    entry: i64,
    patch: i64,
    title: &str,
) -> Vec<(&'a str, rusqlite::types::Value)> {
    let mut row = columns
        .iter()
        .map(|(name, kind)| {
            (
                *name,
                if *kind == "TEXT" {
                    Text(String::new())
                } else {
                    N(0)
                },
            )
        })
        .collect::<Vec<_>>();
    for (name, value) in [
        ("entry", N(entry)),
        ("patch", N(patch)),
        ("Title", Text(title.into())),
        ("Details", rusqlite::types::Value::Null),
        ("OfferRewardText", Text("NULL".into())),
        ("MinLevel", N(5)),
        ("QuestLevel", N(8)),
        ("RewXP", N(123)),
        ("QuestFlags", N(8)),
        ("IncompleteEmote", N(6)),
        ("CompleteEmote", N(1)),
        ("OfferRewardEmote1", N(2)),
        ("OfferRewardEmoteDelay1", N(500)),
        ("OfferRewardEmote2", N(5)),
        ("RewMailTemplateId", N(5)),
        ("RewMailDelaySecs", N(12)),
        ("RewMailMoney", N(34)),
        ("RewSpellCast", N(500)),
        ("ReqCreatureOrGOId1", N(200)),
        ("ReqCreatureOrGOCount1", N(2)),
        ("ReqSpellCast1", N(700)),
        ("ReqCreatureOrGOId2", N(-300)),
        ("ReqCreatureOrGOCount2", N(1)),
        ("ReqItemId1", N(900)),
        ("ReqItemCount1", N(3)),
        ("RewItemId1", N(901)),
        ("RewItemCount1", N(1)),
        ("RewChoiceItemId1", N(902)),
        ("RewChoiceItemCount1", N(1)),
        ("ExclusiveGroup", N(-7)),
        ("MaxLevel", N(20)),
        ("RequiredSkill", N(185)),
        ("RequiredSkillValue", N(50)),
        ("RequiredMinRepFaction", N(72)),
        ("RequiredMinRepValue", N(3000)),
        ("RequiredMaxRepFaction", N(76)),
        ("RequiredMaxRepValue", N(-3000)),
        ("RewOrReqMoney", N(-250)),
        ("RewRepFaction3", N(21)),
        ("RewRepValue3", N(10)),
        ("RewRepFaction4", N(47)),
        ("RewRepValue4", N(-5)),
        ("RewRepFaction5", N(69)),
        ("RewRepValue5", N(75)),
    ] {
        row.iter_mut().find(|(key, _)| *key == name).unwrap().1 = value;
    }
    row
}

fn source() -> WorldSource {
    let mut names = "entry patch ZoneOrSort MinLevel QuestLevel Type RequiredClasses RequiredRaces LimitTime QuestFlags SpecialFlags PrevQuestId NextQuestInChain SrcItemId SrcItemCount RewRepFaction1 RewRepValue1 RewRepFaction2 RewRepValue2 RewOrReqMoney RewSpell RewSpellCast RewMoneyMaxLevel RewMailTemplateId RewMailDelaySecs RewMailMoney RewXP IncompleteEmote CompleteEmote NextQuestId ExclusiveGroup MaxLevel BreadcrumbForQuestId RequiredSkill RequiredSkillValue RequiredMinRepFaction RequiredMinRepValue RequiredMaxRepFaction RequiredMaxRepValue RewRepFaction3 RewRepValue3 RewRepFaction4 RewRepValue4 RewRepFaction5 RewRepValue5".split_whitespace().map(str::to_string).collect::<Vec<_>>();
    for slot in 1..=4 {
        for prefix in [
            "ReqCreatureOrGOId",
            "ReqCreatureOrGOCount",
            "ReqSpellCast",
            "ReqItemId",
            "ReqItemCount",
            "RewItemId",
            "RewItemCount",
        ] {
            names.push(format!("{prefix}{slot}"));
        }
    }
    for slot in 1..=4 {
        names.extend([
            format!("OfferRewardEmote{slot}"),
            format!("OfferRewardEmoteDelay{slot}"),
        ]);
    }
    for slot in 1..=6 {
        names.extend([
            format!("RewChoiceItemId{slot}"),
            format!("RewChoiceItemCount{slot}"),
        ]);
    }
    names.reverse();
    let mut columns = names
        .iter()
        .map(|name| (name.as_str(), "INTEGER"))
        .collect::<Vec<_>>();
    for text in [
        "Title",
        "Details",
        "Objectives",
        "OfferRewardText",
        "RequestItemsText",
    ] {
        columns.push((text, "TEXT"));
    }
    let relation_columns = &[
        ("quest", "INTEGER"),
        ("id", "INTEGER"),
        ("patch_min", "INTEGER"),
        ("patch_max", "INTEGER"),
    ];
    let relation = |entry, quest, last| {
        [
            ("id", N(entry)),
            ("quest", N(quest)),
            ("patch_min", N(10)),
            ("patch_max", N(last)),
        ]
    };
    let loot_columns = &[
        ("entry", "INTEGER"),
        ("item", "INTEGER"),
        ("ChanceOrQuestChance", "REAL"),
        ("groupid", "INTEGER"),
        ("mincountOrRef", "INTEGER"),
        ("maxcount", "INTEGER"),
        ("condition_id", "INTEGER"),
        ("patch_min", "INTEGER"),
        ("patch_max", "INTEGER"),
    ];
    let loot = |entry, item| {
        [
            ("entry", N(entry)),
            ("item", N(item)),
            ("ChanceOrQuestChance", N(100)),
            ("groupid", N(0)),
            ("mincountOrRef", N(1)),
            ("maxcount", N(1)),
            ("condition_id", N(0)),
            ("patch_min", N(0)),
            ("patch_max", N(10)),
        ]
    };
    sqlite_fixture(&[
        FixtureTable {
            name: "quest_template",
            columns: &columns,
            key: &["entry", "patch"],
            rows: &[
                &quest(&columns, 100, 9, "Old"),
                &quest(&columns, 100, 10, "Snow 雪"),
                &quest(&columns, 100, 11, "Future"),
                &quest(&columns, 101, 10, "No selected relation"),
            ],
        },
        FixtureTable {
            name: "creature_questrelation",
            columns: relation_columns,
            key: &["id", "quest"],
            rows: &[&relation(200, 100, 10)],
        },
        FixtureTable {
            name: "creature_involvedrelation",
            columns: relation_columns,
            key: &["id", "quest"],
            rows: &[&relation(200, 100, 10)],
        },
        FixtureTable {
            name: "gameobject_questrelation",
            columns: relation_columns,
            key: &["id", "quest"],
            rows: &[&[
                ("id", N(300)),
                ("quest", N(101)),
                ("patch_min", N(0)),
                ("patch_max", N(9)),
            ]],
        },
        FixtureTable {
            name: "gameobject_involvedrelation",
            columns: relation_columns,
            key: &["id", "quest"],
            rows: &[],
        },
        FixtureTable {
            name: "areatrigger_involvedrelation",
            columns: &[("id", "INTEGER"), ("quest", "INTEGER")],
            key: &["id"],
            rows: &[&[("id", N(400)), ("quest", N(100))]],
        },
        FixtureTable {
            name: "mail_loot_template",
            columns: loot_columns,
            key: &["entry", "item"],
            rows: &[&loot(5, 903), &loot(6, 904)],
        },
        FixtureTable {
            name: "forbidden_items",
            columns: &[
                ("entry", "INTEGER"),
                ("patch", "INTEGER"),
                ("after_or_before", "INTEGER"),
            ],
            key: &["entry", "patch"],
            rows: &[&[
                ("entry", N(904)),
                ("patch", N(10)),
                ("after_or_before", N(0)),
            ]],
        },
    ])
    .unwrap()
}

#[test]
fn named_quests_select_revisions_relations_mail_money_xp_flags_and_reward_spells() {
    let source = source();
    let quests = build_quests(
        &source,
        &HashSet::from([200]),
        &HashSet::from([300]),
        &HashSet::from([300]),
        &HashSet::from([900]),
        None,
    )
    .unwrap();
    assert_eq!(quests.entries, HashSet::from([100]));
    assert!(quests.templates[0].starts_with("(100,5,8,'Snow 雪',0,123,"));
    assert!(quests.templates[0].ends_with(",185,50,72,3000,76,-3000,250,21,10,47,-5,69,75,0,500)"));
    assert_eq!(quests.texts, ["(100,'','','NULL','')"]);
    let mut statements = Vec::new();
    push_quest_statements(&mut statements, &quests, &[]);
    assert!(statements.iter().any(|statement| {
        statement.contains("game_quest_flags") && statement.contains("(100,8)")
    }));
    assert_eq!(quests.emotes, ["(100,6,1,2,5,0,0,500,0,0,0)"]);
    assert!(statements.iter().any(|statement| {
        statement.contains("game_quest_emote") && statement.contains("(100,6,1,2,5,0,0,500,0,0,0)")
    }));
    assert_eq!(quests.reward_mail, ["(100,5,12,0,34)"]);
    assert_eq!(
        quests.objectives,
        [
            "(1,100,0,0,200,2)",
            "(2,100,1,2,300,1)",
            "(3,100,2,1,900,3)",
            "(4,100,3,3,400,1)"
        ]
    );
    assert_eq!(quests.cast_objectives, ["(1,100,0,700)"]);
    assert_eq!(quests.relations, ["(1,200,100,0)", "(2,200,100,1)"]);
    assert_eq!(quests.availability, ["(100,-7,20)"]);
    assert!(statements.iter().any(|statement| {
        statement.contains("game_quest_availability") && statement.contains("(100,-7,20)")
    }));
    let (mail, items) = build_mail_loot(&source, &HashSet::from([5, 6])).unwrap();
    assert_eq!(mail, ["(5,903,1)"]);
    assert_eq!(items, HashSet::from([903]));
}

#[test]
fn local_givers_do_not_change_the_selected_quest_catalogue() {
    let source = source();
    let quests = build_quests(
        &source,
        &HashSet::from([200]),
        &HashSet::from([300]),
        &HashSet::from([300]),
        &HashSet::from([900]),
        Some((&HashSet::new(), &HashSet::new())),
    )
    .unwrap();
    assert_eq!(quests.entries, HashSet::from([100]));
    assert!(quests.relations.is_empty());
    assert_eq!(quests.reward_mail, ["(100,5,12,0,34)"]);
}

#[test]
fn local_givers_use_selected_enabled_spawn_choices_inside_the_profile() {
    let columns = &[
        ("guid", "INTEGER"),
        ("id", "INTEGER"),
        ("id2", "INTEGER"),
        ("id3", "INTEGER"),
        ("id4", "INTEGER"),
        ("id5", "INTEGER"),
        ("map", "INTEGER"),
        ("position_x", "REAL"),
        ("position_y", "REAL"),
        ("position_z", "REAL"),
        ("spawn_flags", "INTEGER"),
        ("patch_min", "INTEGER"),
        ("patch_max", "INTEGER"),
    ];
    let row = |guid, x, flags, last| {
        [
            ("guid", N(guid)),
            ("id", N(guid * 100)),
            ("id2", N(guid * 100 + 1)),
            ("id3", N(0)),
            ("id4", N(guid * 100 + 4)),
            ("id5", N(0)),
            ("map", N(0)),
            ("position_x", N(x)),
            ("position_y", N(-132)),
            ("position_z", N(83)),
            ("spawn_flags", N(flags)),
            ("patch_min", N(0)),
            ("patch_max", N(last)),
        ]
    };
    let source = sqlite_fixture(&[FixtureTable {
        name: "creature",
        columns,
        key: &["guid"],
        rows: &[
            &row(1, -8949, 0, 10),
            &row(2, 0, 0, 10),
            &row(3, -8949, 2, 10),
            &row(4, -8949, 0, 9),
        ],
    }])
    .unwrap();
    let scope = WorldImportScope::canonical(WorldImportProfile::parse("starting-eastern").unwrap())
        .unwrap();
    assert_eq!(
        placed_creatures(&source, &scope).unwrap(),
        HashSet::from([100, 101])
    );
}

#[test]
fn emitted_credit_and_classic_script_gates_determine_event_requirements() {
    let quest = |entry, flags| {
        [
            ("entry", N(entry)),
            ("patch", N(10)),
            ("SpecialFlags", N(flags)),
        ]
    };
    let source = sqlite_fixture(&[
        FixtureTable {
            name: "quest_template",
            columns: &[
                ("entry", "INTEGER"),
                ("patch", "INTEGER"),
                ("SpecialFlags", "INTEGER"),
            ],
            key: &["entry", "patch"],
            rows: &[
                &quest(100, 2),
                &quest(101, 3),
                &quest(102, 1),
                &quest(103, 2),
                &quest(2460, 2),
                &quest(2608, 2),
            ],
        },
        FixtureTable {
            name: "areatrigger_involvedrelation",
            columns: &[("id", "INTEGER"), ("quest", "INTEGER")],
            key: &["id"],
            rows: &[&[("id", N(400)), ("quest", N(100))]],
        },
    ])
    .unwrap();
    assert_eq!(
        event_requirements(
            &source,
            &HashSet::from([100, 101, 102, 103]),
            &BTreeSet::from([100, 101])
        )
        .unwrap(),
        (vec!["(1,101)".into()], vec![103])
    );
    assert_eq!(
        event_requirements(&source, &HashSet::from([100, 101, 102]), &BTreeSet::new()).unwrap(),
        (vec![], vec![101])
    );
    assert_eq!(
        event_requirements(&source, &HashSet::from([2460, 2608]), &BTreeSet::new()).unwrap(),
        (vec!["(1,2460)".into(), "(2,2608)".into()], vec![2460, 2608])
    );
    assert_eq!(
        event_requirements(
            &source,
            &HashSet::from([2460, 2608]),
            &BTreeSet::from([2460])
        )
        .unwrap(),
        (vec!["(1,2460)".into(), "(2,2608)".into()], vec![2608])
    );
}

#[test]
fn invalid_reward_numbers_cannot_silently_remove_a_spell_or_item() {
    for (sql, column) in [
        (
            "UPDATE quest_template SET RewSpellCast = 4294967296",
            "RewSpellCast",
        ),
        (
            "UPDATE quest_template SET RewItemCount1 = -1",
            "RewItemCount1",
        ),
    ] {
        let source = source();
        let connection = source.fixture_connection();
        connection.pragma_update(None, "query_only", false).unwrap();
        connection.execute_batch(sql).unwrap();
        connection.pragma_update(None, "query_only", true).unwrap();
        let error = build_quests(
            &source,
            &HashSet::from([200]),
            &HashSet::from([300]),
            &HashSet::from([300]),
            &HashSet::from([900]),
            None,
        )
        .err()
        .expect("invalid reward must stop the import");
        assert!(error.to_string().contains(column), "{error:#}");
    }
}

#[test]
fn prerequisites_follow_vmangos_prev_quests_from_prev_and_next_quest_ids() {
    let quest = |entry, prev, next, breadcrumb| {
        [
            ("entry", N(entry)),
            ("patch", N(10)),
            ("PrevQuestId", N(prev)),
            ("NextQuestId", N(next)),
            ("BreadcrumbForQuestId", N(breadcrumb)),
        ]
    };
    let source = sqlite_fixture(&[FixtureTable {
        name: "quest_template",
        columns: &[
            ("entry", "INTEGER"),
            ("patch", "INTEGER"),
            ("PrevQuestId", "INTEGER"),
            ("NextQuestId", "INTEGER"),
            ("BreadcrumbForQuestId", "INTEGER"),
        ],
        key: &["entry", "patch"],
        rows: &[
            &quest(10, 0, 12, 0),
            &quest(11, 0, -12, 0),
            &quest(12, 10, 0, 0),
            &quest(13, -11, 0, 0),
            &quest(14, 15, 0, 0),
            &quest(15, 0, 0, 14),
            &quest(16, 99, 0, 0),
        ],
    }])
    .unwrap();
    let links = QuestLinks::read(&source.rows("quest_template").unwrap()).unwrap();
    assert_eq!(links.rewarded_prerequisite(12), 10);
    assert_eq!(links.rewarded_prerequisite(13), 0);
    assert_eq!(
        links.rewarded_prerequisite(14),
        0,
        "a breadcrumb unlocks nothing"
    );
    assert_eq!(
        links.rewarded_prerequisite(16),
        0,
        "a missing quest unlocks nothing"
    );
    assert_eq!(
        links.prerequisite_rows(&HashSet::from([12, 13, 14, 16])),
        ["(1,12,11,true)", "(2,13,11,true)"]
    );
}

fn scripted(entry: i64, start: i64, complete: i64) -> [(&'static str, rusqlite::types::Value); 4] {
    [
        ("entry", N(entry)),
        ("patch", N(10)),
        ("StartScript", N(start)),
        ("CompleteScript", N(complete)),
    ]
}

#[test]
fn a_quest_keeps_the_scripts_a_creature_starts_and_the_import_accepted() {
    let source = sqlite_fixture(&[FixtureTable {
        name: "quest_template",
        columns: &["entry", "patch", "StartScript", "CompleteScript"].map(|name| (name, "INTEGER")),
        key: &["entry", "patch"],
        rows: &[
            &scripted(1, 11, 12),
            &scripted(2, 21, 0),
            &scripted(3, 0, 31),
            &scripted(4, 41, 0),
        ],
    }])
    .unwrap();
    let givers = Givers {
        creature: [HashSet::from([1, 4]), HashSet::from([1, 3])],
        gameobject: [HashSet::from([2]), HashSet::from([3])],
    };
    assert_eq!(
        script_roots_of(&source, &givers).unwrap(),
        BTreeSet::from([
            (ScriptTable::QuestStart, 11),
            (ScriptTable::QuestStart, 41),
            (ScriptTable::QuestEnd, 12),
            (ScriptTable::QuestEnd, 31),
        ])
    );
    let creature_ai = crate::eventai::EventAiPlan {
        scripts: BTreeSet::from([
            (ScriptTable::QuestStart, 11),
            (ScriptTable::QuestStart, 21),
            (ScriptTable::QuestStart, 41),
            (ScriptTable::QuestEnd, 31),
        ]),
        script_credit: BTreeSet::from([
            (ScriptTable::QuestStart, 11, 1),
            (ScriptTable::QuestEnd, 31, 3),
        ]),
        ..Default::default()
    };
    let (rows, findings) =
        script_rows(&source, &givers, &HashSet::from([1, 2, 3]), &creature_ai).unwrap();
    let kept = rows
        .iter()
        .map(|row| {
            [
                "quest_entry",
                "start_script",
                "complete_script",
                "start_script_credits",
            ]
            .map(|column| row.get(column).cloned())
        })
        .collect::<Vec<_>>();
    let int = |value| Some(crate::load::Value::Int(value));
    let flag = |value| Some(crate::load::Value::Bool(value));
    assert_eq!(
        kept,
        [
            [int(1), int(11), int(0), flag(true)],
            [int(3), int(0), int(31), flag(false)],
        ]
    );
    assert_eq!(
        findings,
        BTreeMap::from([
            ("quests.complete-script", 1),
            ("quests.start-script", 1),
            ("quests.start-script-gameobject-giver", 1),
            ("quests.complete-script-gameobject-giver", 1),
        ])
    );
}
