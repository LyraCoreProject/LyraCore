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
        ("DetailsEmote1", N(5)),
        ("DetailsEmoteDelay1", N(2000)),
        ("PointX", rusqlite::types::Value::Real(-8859.75)),
        ("PointOpt", N(1)),
        ("EndText", Text("Return".into())),
        ("ObjectiveText4", Text("Fourth".into())),
        ("ReqItemId1", N(900)),
        ("ReqSourceId4", N(3467)),
        ("ReqSourceCount4", N(1)),
        ("ReqItemCount1", N(3)),
        ("RewItemId1", N(901)),
        ("RewItemCount1", N(1)),
        ("RewChoiceItemId1", N(902)),
        ("RewChoiceItemCount1", N(1)),
        ("ExclusiveGroup", N(-7)),
        ("MaxLevel", N(20)),
        ("SrcSpell", N(2791)),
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
        ("RewRepSpilloverMask", N(5)),
    ] {
        row.iter_mut().find(|(key, _)| *key == name).unwrap().1 = value;
    }
    row
}

fn source() -> WorldSource {
    source_with_method(0)
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep the related fixture tables together in a single source snapshot"
)]
fn source_with_method(method: i64) -> WorldSource {
    let mut names = "entry patch ZoneOrSort MinLevel QuestLevel Type RequiredClasses RequiredRaces LimitTime QuestFlags SpecialFlags PrevQuestId NextQuestInChain SrcItemId SrcItemCount RewRepFaction1 RewRepValue1 RewRepFaction2 RewRepValue2 RewOrReqMoney RewSpell RewSpellCast RewMoneyMaxLevel RewMailTemplateId RewMailDelaySecs RewMailMoney RewXP IncompleteEmote CompleteEmote NextQuestId ExclusiveGroup MaxLevel BreadcrumbForQuestId RewRepSpilloverMask Method SrcSpell RequiredSkill RequiredSkillValue RepObjectiveFaction RepObjectiveValue RequiredMinRepFaction RequiredMinRepValue RequiredMaxRepFaction RequiredMaxRepValue RewRepFaction3 RewRepValue3 RewRepFaction4 RewRepValue4 RewRepFaction5 RewRepValue5 RequiredCondition".split_whitespace().map(str::to_string).collect::<Vec<_>>();
    for slot in 1..=4 {
        for prefix in [
            "ReqCreatureOrGOId",
            "ReqCreatureOrGOCount",
            "ReqSpellCast",
            "ReqSourceId",
            "ReqSourceCount",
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
            format!("DetailsEmote{slot}"),
            format!("DetailsEmoteDelay{slot}"),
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
    names.extend(["PointMapId", "PointOpt"].map(str::to_owned));
    names.reverse();
    let mut columns = names
        .iter()
        .map(|name| (name.as_str(), "INTEGER"))
        .collect::<Vec<_>>();
    columns.extend([("PointX", "REAL"), ("PointY", "REAL")]);
    for text in [
        "EndText",
        "ObjectiveText1",
        "ObjectiveText2",
        "ObjectiveText3",
        "ObjectiveText4",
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
    let mut quests = [
        quest(&columns, 100, 9, "Old"),
        quest(&columns, 100, 10, "Snow 雪"),
        quest(&columns, 100, 11, "Future"),
        quest(&columns, 101, 10, "No selected relation"),
    ];
    for row in &mut quests {
        row.iter_mut().find(|(key, _)| *key == "Method").unwrap().1 = N(method);
    }
    sqlite_fixture(&[
        FixtureTable {
            name: "item_template",
            columns: &[
                ("entry", "INTEGER"),
                ("patch", "INTEGER"),
                ("start_quest", "INTEGER"),
            ],
            key: &["entry", "patch"],
            rows: &[],
        },
        FixtureTable {
            name: "quest_greeting",
            columns: &[
                ("entry", "INTEGER"),
                ("type", "INTEGER"),
                ("content_default", "TEXT"),
                ("emote_delay", "INTEGER"),
                ("emote_id", "INTEGER"),
            ],
            key: &["entry", "type"],
            rows: &[
                &[
                    ("entry", N(200)),
                    ("type", N(0)),
                    ("content_default", Text("Hello $c".into())),
                    ("emote_delay", N(250)),
                    ("emote_id", N(1)),
                ],
                &[
                    ("entry", N(200)),
                    ("type", N(1)),
                    ("content_default", Text("Notice".into())),
                    ("emote_delay", N(0)),
                    ("emote_id", N(0)),
                ],
            ],
        },
        FixtureTable {
            name: "quest_template",
            columns: &columns,
            key: &["entry", "patch"],
            rows: &[&quests[0], &quests[1], &quests[2], &quests[3]],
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
            name: "reference_loot_template",
            columns: loot_columns,
            key: &["entry", "item"],
            rows: &[],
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
fn quest_import_keeps_map_text_and_details_emotes_in_source_slots() {
    let quests = build_quests(
        &source(),
        &HashSet::from([200]),
        &HashSet::from([300]),
        &HashSet::from([300]),
        &HashSet::from([900]),
        false,
        None,
    )
    .unwrap();
    let rows = crate::load::texts(&quests.presentation);
    let row = &rows[0];
    assert!(row.contains("point_x=-8859.75"));
    assert!(row.contains("point_opt=1,end_text='Return'"));
    assert!(row.contains("objective_text_4='Fourth',emote_1=5,emote_delay_1=2000"));
}

#[test]
fn source_items_do_not_consume_delivery_slots() {
    let source = source_with_method(2);
    let quests = build_quests(
        &source,
        &HashSet::from([200]),
        &HashSet::from([300]),
        &HashSet::from([300]),
        &HashSet::from([900, 3467]),
        false,
        None,
    )
    .unwrap();
    assert!(crate::load::texts(&quests.source_requirements)
        .iter()
        .any(|row| row == "id=403,quest_entry=100,item_entry=3467,required_count=1"));
    assert!(!crate::load::texts(&quests.objectives)
        .iter()
        .any(|row| row.contains("target_entry=3467")));
}

#[test]
fn reputation_objectives_follow_existing_counters_and_keep_signed_standing() {
    let source = source_with_method(2);
    let connection = source.fixture_connection();
    connection.pragma_update(None, "query_only", false).unwrap();
    connection
        .execute_batch(
            "UPDATE quest_template SET RepObjectiveFaction = 47, RepObjectiveValue = -3000",
        )
        .unwrap();
    connection.pragma_update(None, "query_only", true).unwrap();
    let quests = build_quests(
        &source,
        &HashSet::from([200]),
        &HashSet::from([300]),
        &HashSet::from([300]),
        &HashSet::from([900]),
        false,
        None,
    )
    .unwrap();
    let objectives = crate::load::texts(&quests.objectives);
    assert_eq!(
        objectives[4],
        "id=5,quest_entry=100,obj_index=4,kind=4,target_entry=47,required_count=4294964296"
    );
}

#[test]
fn delivery_keeps_items_without_local_drops_but_skips_missing_templates() {
    let source = source();
    let connection = source.fixture_connection();
    connection.pragma_update(None, "query_only", false).unwrap();
    connection
        .execute_batch(
            "INSERT INTO item_template VALUES (900,10,0),(999,11,0);
         UPDATE quest_template SET ReqItemId2 = 999, ReqItemCount2 = 1;",
        )
        .unwrap();
    connection.pragma_update(None, "query_only", true).unwrap();
    let templates = delivery_item_templates(&source).unwrap();
    assert_eq!(templates, HashSet::from([900]));
    let quests = build_quests(
        &source,
        &HashSet::from([200]),
        &HashSet::from([300]),
        &HashSet::from([300]),
        &templates,
        false,
        None,
    )
    .unwrap();
    let deliveries = crate::load::texts(&quests.objectives)
        .into_iter()
        .filter(|row| row.contains("kind=1,"))
        .collect::<Vec<_>>();
    assert_eq!(
        deliveries,
        ["id=3,quest_entry=100,obj_index=2,kind=1,target_entry=900,required_count=3"]
    );
}

#[test]
fn spell_objectives_on_chests_keep_the_target_and_spell() {
    let source = source();
    let connection = source.fixture_connection();
    connection.pragma_update(None, "query_only", false).unwrap();
    connection
        .execute_batch("UPDATE quest_template SET ReqSpellCast2 = 701")
        .unwrap();
    connection.pragma_update(None, "query_only", true).unwrap();
    let quests = build_quests(
        &source,
        &HashSet::from([200]),
        &HashSet::from([300]),
        &HashSet::new(),
        &HashSet::from([900]),
        false,
        None,
    )
    .unwrap();
    assert_eq!(
        crate::load::texts(&quests.objectives)[1],
        "id=2,quest_entry=100,obj_index=1,kind=2,target_entry=300,required_count=1"
    );
    assert_eq!(
        crate::load::texts(&quests.cast_objectives)[1],
        "id=2,quest_entry=100,obj_index=1,spell_id=701"
    );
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
        false,
        None,
    )
    .unwrap();
    assert_eq!(quests.entries, HashSet::from([100]));
    let template = quests.templates[0].text();
    assert!(
        template.starts_with(
            "entry=100,min_level=5,quest_level=8,title='Snow 雪',reward_money=0,reward_xp=123,"
        ),
        "{template}"
    );
    assert!(
        template.ends_with(",required_skill=185,required_skill_value=50,required_min_rep_faction=72,required_min_rep_value=3000,required_max_rep_faction=76,required_max_rep_value=-3000,required_money=250,rew_rep_faction_3=21,rew_rep_value_3=10,rew_rep_faction_4=47,rew_rep_value_4=-5,rew_rep_faction_5=69,rew_rep_value_5=75,reward_spell=0,reward_spell_cast=500,condition_id=0"),
        "{template}"
    );
    assert_eq!(
        crate::load::texts(&quests.texts),
        [
        "quest_entry=100,details='',objectives='',offer_reward_text='NULL',request_items_text=''",
    ]
    );
    assert_eq!(
        crate::load::texts(&quests.flags),
        ["quest_entry=100,flags=8"]
    );
    assert_eq!(
        crate::load::texts(&quests.emotes),
        [
        "quest_entry=100,incomplete_emote=6,complete_emote=1,offer_reward_emote_1=2,offer_reward_emote_2=5,offer_reward_emote_3=0,offer_reward_emote_4=0,offer_reward_delay_1=500,offer_reward_delay_2=0,offer_reward_delay_3=0,offer_reward_delay_4=0",
    ]
    );
    assert_eq!(
        crate::load::texts(&quests.reward_mail),
        ["quest_entry=100,mail_template_id=5,delay_secs=12,sender_creature_entry=0,money=34",]
    );
    assert_eq!(
        crate::load::texts(&quests.objectives),
        [
            "id=1,quest_entry=100,obj_index=0,kind=0,target_entry=200,required_count=2",
            "id=2,quest_entry=100,obj_index=1,kind=2,target_entry=300,required_count=1",
            "id=3,quest_entry=100,obj_index=2,kind=1,target_entry=900,required_count=3",
            "id=4,quest_entry=100,obj_index=3,kind=3,target_entry=400,required_count=1",
        ]
    );
    assert_eq!(
        crate::load::texts(&quests.cast_objectives),
        ["id=1,quest_entry=100,obj_index=0,spell_id=700"]
    );
    assert_eq!(
        crate::load::texts(&quests.relations),
        [
            "id=1,creature_entry=200,quest_entry=100,role=0",
            "id=2,creature_entry=200,quest_entry=100,role=1",
        ]
    );
    assert_eq!(
        crate::load::texts(&quests.availability),
        ["quest_entry=100,exclusive_group=-7,max_level=20"]
    );
    assert_eq!(
        crate::load::texts(&quests.acceptance),
        ["quest_entry=100,auto_complete=true,start_spell=2791,breadcrumb_for=0,disabled=false"]
    );
    assert_eq!(
        crate::load::texts(&quests.no_spillover),
        ["quest_entry=100,reward_mask=5"]
    );
    let (mail, items) = build_mail_loot(&source, &HashSet::from([5, 6])).unwrap();
    assert_eq!(
        crate::load::texts(&mail),
        ["id=1,mail_template_id=5,item_entry=903,chance_bp=10000,count=1,group_id=0,quest_only=false,min_count=1,condition_id=0,equal_chance=false"]
    );
    assert_eq!(items, HashSet::from([903]));
}

#[test]
fn quest_greetings_distinguish_local_creatures_and_objects_with_the_same_entry() {
    let source = source();
    let local = HashSet::from([200]);
    let greetings = greeting_rows(&source, (&local, &local)).unwrap();
    assert_eq!(
        crate::load::texts(&greetings),
        [
            "id=400,title='Hello $c',emote_delay=250,emote=1",
            "id=401,title='Notice',emote_delay=0,emote=0",
        ]
    );
    let objects = greeting_rows(&source, (&HashSet::new(), &local)).unwrap();
    assert_eq!(
        crate::load::texts(&objects),
        &crate::load::texts(&greetings)[1..]
    );
}

#[test]
fn disabled_quests_keep_details_only_for_selected_item_starters() {
    for method in [1, 3] {
        let source = source_with_method(method);
        let connection = source.fixture_connection();
        connection.pragma_update(None, "query_only", false).unwrap();
        connection
            .execute_batch(
                "INSERT INTO item_template VALUES (6075,10,101),(6075,11,100);
                 UPDATE quest_template SET SrcSpell = 0;",
            )
            .unwrap();
        connection.pragma_update(None, "query_only", true).unwrap();
        let quests = build_quests(
            &source,
            &HashSet::from([200]),
            &HashSet::from([300]),
            &HashSet::from([300]),
            &HashSet::from([900]),
            false,
            None,
        )
        .unwrap();
        assert_eq!(quests.entries, HashSet::from([101]), "Method {method}");
        assert!(quests.templates[0].text().contains("No selected relation"));
        assert_eq!(quests.texts.len(), 1);
        assert!(quests.relations.is_empty());
        assert_eq!(
            crate::load::texts(&quests.acceptance),
            ["quest_entry=101,auto_complete=false,start_spell=0,breadcrumb_for=0,disabled=true"]
        );
    }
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
        false,
        Some((&HashSet::new(), &HashSet::new())),
    )
    .unwrap();
    assert_eq!(quests.entries, HashSet::from([100]));
    assert!(quests.relations.is_empty());
    assert_eq!(
        crate::load::texts(&quests.reward_mail),
        ["quest_entry=100,mail_template_id=5,delay_secs=12,sender_creature_entry=0,money=34"]
    );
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
fn event_flags_gate_completion_even_when_the_dispatcher_is_missing() {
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
    let quests = event_quests(&source, &HashSet::from([100, 101, 102, 103, 2460, 2608])).unwrap();
    assert_eq!(
        crate::load::texts(&event_requirements(&quests)),
        [
            "id=1,quest_entry=101",
            "id=2,quest_entry=103",
            "id=3,quest_entry=2460",
            "id=4,quest_entry=2608",
        ]
    );
    assert_eq!(
        event_quests(&source, &HashSet::from([100, 101, 102])).unwrap(),
        [101]
    );
}

#[test]
fn a_quest_complete_spell_a_rod_or_an_item_casts_and_arathi_basin_are_event_sources() {
    // Tame Ice Claw Bear 19597 ends a rod channel; Shrine Bauble 15877 uses 19719 in its second
    // slot; Alterac Valley casts 23658 and Moonlight triggers 26394; the Voodoo Charm's
    // Release Rageclaw 10617 and the two race-specific tribute families credit their users.
    let source = crate::world_source::fixture_sql(
        "CREATE TABLE spell_template (entry INTEGER, build INTEGER, effect1 INTEGER,
            effect2 INTEGER, effect3 INTEGER, effectMiscValue1 INTEGER, effectMiscValue2 INTEGER,
            effectMiscValue3 INTEGER, PRIMARY KEY(entry,build));
         INSERT INTO spell_template VALUES (19597,5875,6,16,6,0,6085,0),
            (19719,5875,61,16,16,2,28,29),(19677,5875,6,6,6,0,6064,0),
            (23658,5875,16,16,0,7142,7141,0),(26394,5875,16,0,0,8868,0,0),(5000,5875,16,0,0,900,0,0),
            (10617,5875,3,16,0,0,2561,0),(24107,4695,76,16,0,180214,8149,0),
            (24101,4695,76,16,0,180206,8150,0);
         CREATE TABLE item_template (entry INTEGER, patch INTEGER,
            spellid_1 INTEGER, spelltrigger_1 INTEGER, spellid_2 INTEGER, spelltrigger_2 INTEGER,
            spellid_3 INTEGER, spelltrigger_3 INTEGER, spellid_4 INTEGER, spelltrigger_4 INTEGER,
            spellid_5 INTEGER, spelltrigger_5 INTEGER, PRIMARY KEY(entry,patch));
         INSERT INTO item_template VALUES (15877,10,7,1,19719,0,0,0,0,0,0,0),
            (9,10,5000,1,0,0,0,0,0,0,0,0),(8149,10,10617,0,0,0,0,0,0,0,0,0),
            (19850,10,24194,0,0,0,0,0,0,0,0,0),(19851,10,24195,0,0,0,0,0,0,0,0,0);",
    );
    assert_eq!(
        with_module_credit_quests(&source, &BTreeSet::from([41])).unwrap(),
        BTreeSet::from([
            28, 29, 41, 273, 309, 435, 660, 665, 667, 731, 863, 898, 910, 911, 945, 976, 994, 995,
            1090, 1144, 1222, 1249, 1265, 1270, 1393, 1440, 1447, 1479, 1558, 1560, 1640, 1651,
            1687, 1800, 1950, 2561, 2742, 2845, 2904, 2936, 3525, 4121, 4245, 4261, 4322, 4770,
            4904, 5203, 5321, 5821, 5943, 6085, 6132, 6403, 6482, 6544, 6622, 6624, 7046, 7141,
            7142, 8114, 8115, 8121, 8122, 8149, 8150, 8447, 8519, 8736, 8868
        ])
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
            false,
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
            ("Method", N(2)),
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
            ("Method", "INTEGER"),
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
        crate::load::texts(&links.prerequisite_rows(&HashSet::from([12, 13, 14, 16]))),
        [
            "id=1,quest_entry=12,prev_quest_entry=11,must_be_active=true",
            "id=2,quest_entry=13,prev_quest_entry=11,must_be_active=true",
        ]
    );
}

#[test]
fn breadcrumbs_import_target_rules_without_a_giver_and_clear_unknown_targets() {
    let source = source_with_method(2);
    let connection = source.fixture_connection();
    connection.pragma_update(None, "query_only", false).unwrap();
    connection
        .execute_batch(
            "UPDATE quest_template SET BreadcrumbForQuestId = 101 WHERE entry = 100;
             UPDATE quest_template SET BreadcrumbForQuestId = 999, SrcSpell = 0, MinLevel = 30 WHERE entry = 101;",
        )
        .unwrap();
    connection.pragma_update(None, "query_only", true).unwrap();
    let quests = build_quests(
        &source,
        &HashSet::from([200]),
        &HashSet::new(),
        &HashSet::new(),
        &HashSet::from([900]),
        false,
        None,
    )
    .unwrap();
    assert_eq!(quests.entries, HashSet::from([100, 101]));
    assert!(quests.templates[1]
        .text()
        .starts_with("entry=101,min_level=30,"));
    assert_eq!(
        crate::load::texts(&quests.acceptance),
        ["quest_entry=100,auto_complete=false,start_spell=2791,breadcrumb_for=101,disabled=false"]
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

fn script_source() -> WorldSource {
    sqlite_fixture(&[FixtureTable {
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
    .unwrap()
}

/// Quest 1's start script reaches its creature giver, and creature 3 ends quest 3.
fn script_creature_ai() -> crate::eventai::EventAiPlan {
    crate::eventai::EventAiPlan {
        scripts: BTreeSet::from([
            (ScriptTable::QuestStart, 11),
            (ScriptTable::QuestStart, 41),
            (ScriptTable::QuestEnd, 31),
        ]),
        script_credit: BTreeSet::from([
            (ScriptTable::QuestStart, 11, 1),
            (ScriptTable::QuestEnd, 31, 3),
        ]),
        ..Default::default()
    }
}

#[test]
fn a_quest_keeps_the_scripts_a_creature_starts_and_the_import_accepted() {
    let source = script_source();
    let givers = Givers {
        creature: [HashSet::from([1, 4]), HashSet::from([1, 3])],
        gameobject: [HashSet::from([2]), HashSet::from([3])],
    };
    assert_eq!(
        script_roots_of(&source, &givers).unwrap().creature,
        BTreeSet::from([
            (ScriptTable::QuestStart, 11),
            (ScriptTable::QuestStart, 41),
            (ScriptTable::QuestEnd, 12),
            (ScriptTable::QuestEnd, 31),
        ])
    );
    let (rows, findings) = script_rows(
        &source,
        &givers,
        &HashSet::from([1, 2, 3]),
        &script_creature_ai(),
    )
    .unwrap();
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
        ])
    );
}

#[test]
fn gameobject_quest_scripts_keep_summons_and_refuse_unsupported_steps() {
    let source = crate::world_source::fixture_sql(
        "CREATE TABLE quest_template (entry INTEGER, patch INTEGER, StartScript INTEGER, CompleteScript INTEGER, PRIMARY KEY(entry,patch));
         INSERT INTO quest_template VALUES (74,10,74,0),(4265,10,42650,0),(2278,10,2278,2278),(5218,10,0,5218),(410,10,0,410);",
    );
    let givers = Givers {
        creature: Default::default(),
        gameobject: [
            HashSet::from([74, 2278, 4265]),
            HashSet::from([2278, 5218, 410]),
        ],
    };
    let mut roots = script_roots_of(&source, &givers).unwrap().gameobject;
    assert_eq!(
        roots,
        BTreeSet::from([
            (ScriptTable::QuestStart, 74),
            (ScriptTable::QuestStart, 42650),
            (ScriptTable::QuestEnd, 5218),
            (ScriptTable::QuestStart, 2278),
            (ScriptTable::QuestEnd, 410),
            (ScriptTable::QuestEnd, 2278),
        ])
    );
    // Only complete definitions accepted by the compiler may start.
    roots.remove(&(ScriptTable::QuestStart, 42650));
    roots.remove(&(ScriptTable::QuestEnd, 5218));
    let ai = crate::eventai::EventAiPlan {
        scripts: roots,
        ..Default::default()
    };
    let (rows, findings) = script_rows(
        &source,
        &givers,
        &HashSet::from([74, 2278, 4265, 5218, 410]),
        &ai,
    )
    .unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(
        findings,
        BTreeMap::from([
            ("quests.complete-script", 1),
            ("quests.complete-script-gameobject-giver", 1),
            ("quests.start-script", 1),
            ("quests.start-script-gameobject-giver", 1),
        ])
    );
}

/// One load of every table the `quests` family builds, and the creature-ai family's event
/// requirements, from the fixtures above.
pub(crate) fn sample_loads() -> Vec<TableLoad> {
    let source = source();
    let connection = source.fixture_connection();
    connection.pragma_update(None, "query_only", false).unwrap();
    connection
        .execute_batch(
            "INSERT INTO gameobject_involvedrelation (id,quest,patch_min,patch_max) VALUES (300,100,0,10)",
        )
        .unwrap();
    let quests = build_quests(
        &source,
        &HashSet::from([200]),
        &HashSet::from([300]),
        &HashSet::from([300]),
        &HashSet::from([900]),
        false,
        None,
    )
    .unwrap();
    let (mail, _) = build_mail_loot(&source, &HashSet::from([5, 6])).unwrap();
    let chained = crate::world_source::fixture_sql(
        "CREATE TABLE quest_template (entry INTEGER, patch INTEGER, PrevQuestId INTEGER,
            NextQuestId INTEGER, BreadcrumbForQuestId INTEGER, Method INTEGER, PRIMARY KEY(entry,patch));
         INSERT INTO quest_template VALUES (11,10,0,0,0,2),(12,10,-11,0,0,2);",
    );
    let mut quests = quests;
    quests.prerequisites = QuestLinks::read(&chained.rows("quest_template").unwrap())
        .unwrap()
        .prerequisite_rows(&HashSet::from([11, 12]));
    let gated = crate::world_source::fixture_sql(
        "CREATE TABLE quest_template (entry INTEGER, patch INTEGER, SpecialFlags INTEGER,
            PRIMARY KEY(entry,patch));
         INSERT INTO quest_template VALUES (2460,10,2);
         CREATE TABLE areatrigger_involvedrelation (id INTEGER PRIMARY KEY, quest INTEGER);",
    );
    let requirements = event_requirements(&event_quests(&gated, &HashSet::from([2460])).unwrap());
    let givers = Givers {
        creature: [HashSet::from([1, 4]), HashSet::from([1, 3])],
        gameobject: [HashSet::from([2]), HashSet::from([3])],
    };
    let (scripts, _) = script_rows(
        &script_source(),
        &givers,
        &HashSet::from([1, 2, 3]),
        &script_creature_ai(),
    )
    .unwrap();
    let mut loads = quest_loads(quests, mail);
    loads.push(TableLoad::new(
        lyracore_package_delta::QUEST_FAMILY,
        "game_quest_script",
        scripts,
    ));
    loads.push(TableLoad::new(
        lyracore_package_delta::CREATURE_AI_FAMILY,
        "game_quest_event_requirement",
        requirements,
    ));
    loads
}

#[test]
fn summoned_creatures_start_quests_and_the_lockbox_accepts_the_turn_in() {
    let mut sql = String::new();
    for table in ScriptTable::ALL
        .map(ScriptTable::source_table)
        .into_iter()
        .chain(["creature_ai_scripts"])
    {
        sql.push_str(&format!(
            "CREATE TABLE {table} (id INTEGER PRIMARY KEY, command INTEGER, datalong INTEGER);"
        ));
    }
    for table in [
        "creature_questrelation",
        "creature_involvedrelation",
        "gameobject_questrelation",
        "gameobject_involvedrelation",
    ] {
        sql.push_str(&format!("CREATE TABLE {table} (id INTEGER,quest INTEGER,patch_min INTEGER,patch_max INTEGER,PRIMARY KEY(id,quest));"));
    }
    sql.push_str("CREATE TABLE creature_template (entry INTEGER, patch INTEGER, PRIMARY KEY(entry,patch));
        INSERT INTO creature_template VALUES (5895,0),(7750,0);
        CREATE TABLE gameobject_template (entry INTEGER, patch INTEGER, PRIMARY KEY(entry,patch));
        INSERT INTO gameobject_template VALUES (141980,0);
        INSERT INTO generic_scripts VALUES (1,10,5895);
        INSERT INTO gossip_scripts VALUES (2,10,7750);
        INSERT INTO quest_start_scripts VALUES (2701,76,141980);
        INSERT INTO creature_questrelation VALUES (5895,96,0,10),(7750,2701,0,10);
        INSERT INTO gameobject_involvedrelation VALUES (141980,2701,0,10);
        CREATE TABLE quest_template (entry INTEGER,patch INTEGER,StartScript INTEGER,CompleteScript INTEGER,PRIMARY KEY(entry,patch));
        INSERT INTO quest_template VALUES (96,0,96,0),(2701,0,2701,0);");
    let source = crate::world_source::fixture_sql(&sql);
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "quests",
        "--world-profile",
        "full-world",
    ]);
    let mut creatures = HashSet::new();
    let mut objects = HashSet::new();
    include_summoned_givers(&source, &args, &mut creatures, &mut objects).unwrap();
    let givers = Givers::from_owners(&source, &creatures, &objects).unwrap();
    assert_eq!(givers.gameobject[1], HashSet::from([2701]));
    assert_eq!(
        script_roots_of(&source, &givers).unwrap().creature,
        BTreeSet::from([
            (ScriptTable::QuestStart, 96),
            (ScriptTable::QuestStart, 2701)
        ])
    );
}

#[test]
fn the_selected_hive_start_and_object_reward_scripts_keep_their_bindings() {
    let source = crate::world_source::fixture_sql(
        "CREATE TABLE quest_template (entry INTEGER, patch INTEGER, StartScript INTEGER, CompleteScript INTEGER, PRIMARY KEY(entry,patch));
        INSERT INTO quest_template VALUES (4265,0,42650,0),(4265,5,42651,0),(100,0,100,0),
        (584,0,0,584),(5218,0,0,5218),(5221,0,0,5221),(5224,0,0,5224),(5227,0,0,5227);"
    );
    let givers = Givers {
        creature: Default::default(),
        gameobject: [
            HashSet::from([100, 4265]),
            HashSet::from([584, 5218, 5221, 5224, 5227]),
        ],
    };
    let scripts = script_roots_of(&source, &givers).unwrap().gameobject;
    assert!(scripts.contains(&(ScriptTable::QuestStart, 42651)));
    assert!(!scripts.contains(&(ScriptTable::QuestStart, 42650)));
    let ai = crate::eventai::EventAiPlan {
        scripts,
        script_credit: BTreeSet::from([(ScriptTable::QuestStart, 42651, 4265)]),
        ..Default::default()
    };
    let entries = givers.gameobject.iter().flatten().copied().collect();
    let (rows, missing) = script_rows(&source, &givers, &entries, &ai).unwrap();
    assert!(missing.is_empty());
    assert_eq!(rows.len(), 7);
    assert!(rows.iter().any(|row| row.text()
        == "quest_entry=4265,start_script=42651,complete_script=0,start_script_credits=true"));
}

#[test]
fn a_reward_that_its_spell_can_keep_back_is_reported() {
    let source = crate::world_source::fixture_sql(
        "CREATE TABLE spell_template (entry INTEGER, build INTEGER, speed REAL,
            effect1 INTEGER, effect2 INTEGER, effect3 INTEGER, effectTriggerSpell1 INTEGER,
            effectTriggerSpell2 INTEGER, effectTriggerSpell3 INTEGER, PRIMARY KEY(entry,build));
        INSERT INTO spell_template VALUES
            (1,5875,0,36,44,0,900,0,0),(2,5875,40,6,0,0,0,0,0),(3,5875,0,24,0,0,0,0,0),
            (4,5875,0,6,6,0,0,900,0),(900,5875,0,5,0,0,0,0,0),
            (5,5875,40,45,0,0,0,0,0),(6,5875,0,24,6,0,0,0,0),(7,5875,0,6,0,0,8,0,0),
            (8,5875,0,64,0,0,9,0,0),(9,5875,0,103,64,0,0,8,0),(10,5875,0,77,0,0,0,0,0),
            (11,5875,0,77,0,0,0,0,0),(12,5875,0,6,0,0,11,0,0);
        CREATE TABLE spell_scripts (id INTEGER, delay INTEGER, command INTEGER,
            condition_id INTEGER);
        INSERT INTO spell_scripts VALUES (11,0,17,0);
        CREATE TABLE quest_template (entry INTEGER, patch INTEGER, RewSpell INTEGER,
            RewSpellCast INTEGER, PRIMARY KEY(entry,patch));
        INSERT INTO quest_template VALUES (1,0,1,0),(2,0,2,0),(3,0,3,0),(4,0,4,0),(10,0,5,1),
            (5,0,5,0),(6,0,0,6),(7,0,1,7),(8,0,10,0),(9,0,11,0),(11,0,5,0),(12,0,0,0),
            (13,0,12,0);",
    );
    let imported = HashSet::from([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 13]);
    assert_eq!(
        rewards_that_pay_late(&source, &imported).unwrap(),
        [5, 6, 7, 9, 13]
    );
}

#[test]
fn preserved_quest_flags_are_not_unsupported_special_flags() {
    for (flags, missing) in [(3, false), (4, true)] {
        let source = source();
        let connection = source.fixture_connection();
        connection.pragma_update(None, "query_only", false).unwrap();
        connection
            .execute(
                "UPDATE quest_template SET SpecialFlags=?1 WHERE entry=100",
                [flags],
            )
            .unwrap();
        let creatures = HashSet::from([200]);
        let objects = HashSet::from([300]);
        let items = HashSet::from([900]);
        let quests =
            build_quests(&source, &creatures, &objects, &objects, &items, false, None).unwrap();
        assert_eq!(
            crate::load::texts(&quests.flags),
            ["quest_entry=100,flags=8"]
        );
        let report = findings(
            &source,
            &quests,
            &items,
            &objects,
            &[],
            &[],
            BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(
            report["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["code"] == "quests.flags"),
            missing
        );
    }
}

#[test]
fn reward_mail_rolls_references_groups_conditions_and_stack_ranges() {
    let source = crate::world_source::fixture_sql(
        "CREATE TABLE forbidden_items (entry INTEGER, patch INTEGER, after_or_before INTEGER, PRIMARY KEY(entry,patch));
         CREATE TABLE conditions (condition_entry INTEGER PRIMARY KEY,type INTEGER,value1 INTEGER,value2 INTEGER,value3 INTEGER,value4 INTEGER,flags INTEGER);
         INSERT INTO conditions VALUES (32,2,200,1,0,0,0);
         CREATE TABLE mail_loot_template (entry INTEGER, item INTEGER, ChanceOrQuestChance REAL, groupid INTEGER, mincountOrRef INTEGER, maxcount INTEGER, condition_id INTEGER, patch_min INTEGER, patch_max INTEGER, PRIMARY KEY(entry,item));
         CREATE TABLE reference_loot_template AS SELECT * FROM mail_loot_template;
         INSERT INTO mail_loot_template VALUES (5,0,100,0,-12,1,0,0,10),(5,999,25,0,2,4,32,0,10),(6,100,100,0,1,1,0,0,10);
         INSERT INTO reference_loot_template VALUES (12,101,50,1,1,1,0,0,10),(12,102,0,1,1,1,0,0,10);",
    );
    let (rows, items) = build_mail_loot(&source, &HashSet::from([5])).unwrap();
    assert_eq!(items, HashSet::from([101, 102, 999]));
    let rows = crate::load::texts(&rows);
    assert_eq!(
        rows.iter()
            .filter(|s| s.contains("group_id=1000001"))
            .count(),
        2
    );
    assert!(
        rows.iter()
            .any(|s| s.contains("chance_bp=2500,count=4")
                && s.contains("min_count=2,condition_id=32"))
    );
}
