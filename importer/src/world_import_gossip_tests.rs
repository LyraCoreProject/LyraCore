use super::*;
use crate::world_source::{sqlite_fixture, FixtureTable, WorldSource};
use lyracore_shared::condition::{
    self, ConditionFacts, ConditionKind, QuestState, Subject, SubjectFacts, Unavailable,
};
use rusqlite::types::Value::{self, Integer as N, Text};

/// The script ids a fixture gives its rows, each keyed by the row's two key columns.
type Scripts<'a> = &'a [([i64; 2], i64)];

fn script_of(scripts: Scripts<'_>, key: [i64; 2]) -> i64 {
    scripts
        .iter()
        .find(|(row, _)| *row == key)
        .map_or(0, |(_, script)| *script)
}

fn greeting(entry: i64, text: i64, condition: i64, script: i64) -> [(&'static str, Value); 4] {
    [
        ("entry", N(entry)),
        ("text_id", N(text)),
        ("condition_id", N(condition)),
        ("script_id", N(script)),
    ]
}

fn option(
    columns: &[(&'static str, &str)],
    [menu, id, action, reference, condition, flags, coded, script, point]: [i64; 9],
) -> Vec<(&'static str, Value)> {
    let mut row = columns
        .iter()
        .map(|(name, kind)| (*name, if *kind == "TEXT" { Value::Null } else { N(0) }))
        .collect::<Vec<_>>();
    for (name, value) in [
        ("menu_id", menu),
        ("id", id),
        ("option_id", action),
        ("action_menu_id", if menu == 0 { -1 } else { 0 }),
        ("option_broadcast_text", reference),
        ("condition_id", condition),
        ("npc_option_npcflag", flags),
        ("box_coded", coded),
        ("action_script_id", script),
        ("action_poi_id", point),
    ] {
        row.iter_mut()
            .find(|(column, _)| *column == name)
            .unwrap()
            .1 = N(value);
    }
    row.iter_mut()
        .find(|(column, _)| *column == "option_text")
        .unwrap()
        .1 = Text(if action == i64::from(gossip_option::QUESTGIVER) {
        "GOSSIP_OPTION_QUESTGIVER".into()
    } else {
        "123".into()
    });
    row
}

const BROADCAST_COLUMNS: &[(&str, &str)] = &[
    ("entry", "INTEGER"),
    ("chat_type", "INTEGER"),
    ("sound_id", "INTEGER"),
    ("language_id", "INTEGER"),
    ("emote_id1", "INTEGER"),
    ("emote_id2", "INTEGER"),
    ("emote_id3", "INTEGER"),
    ("emote_delay1", "INTEGER"),
    ("emote_delay2", "INTEGER"),
    ("emote_delay3", "INTEGER"),
    ("female_text", "TEXT"),
    ("male_text", "TEXT"),
];

fn broadcast_row() -> Vec<(&'static str, Value)> {
    let mut broadcast = BROADCAST_COLUMNS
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
        ("entry", N(50)),
        ("language_id", N(7)),
        ("emote_delay2", N(400)),
        ("emote_id2", N(5)),
        ("male_text", Text("雪's greeting".into())),
        ("female_text", Text("NULL".into())),
    ] {
        broadcast
            .iter_mut()
            .find(|(column, _)| *column == name)
            .unwrap()
            .1 = value;
    }
    broadcast
}

const POINT_COLUMNS: &[(&str, &str)] = &[
    ("entry", "INTEGER"),
    ("x", "REAL"),
    ("y", "REAL"),
    ("icon", "INTEGER"),
    ("flags", "INTEGER"),
    ("data", "INTEGER"),
    ("icon_name", "TEXT"),
];

fn point_row() -> Vec<(&'static str, Value)> {
    vec![
        ("entry", N(600)),
        ("x", Value::Real(-8885.5)),
        ("y", Value::Real(640.0)),
        ("icon", N(6)),
        ("flags", N(99)),
        ("data", N(0)),
        ("icon_name", Text("Stormwind Bank".into())),
    ]
}

fn template_row(entry: i64, menu: i64, patch: i64) -> Vec<(&'static str, Value)> {
    vec![
        ("entry", N(entry)),
        ("gossip_menu_id", N(menu)),
        ("patch", N(patch)),
        ("npc_flags", N(1)),
    ]
}

fn source() -> WorldSource {
    source_with_scripts(&[], &[])
}

fn edit_source(source: &WorldSource, sql: &str) {
    let connection = source.fixture_connection();
    connection.pragma_update(None, "query_only", false).unwrap();
    connection.execute_batch(sql).unwrap();
    connection.pragma_update(None, "query_only", true).unwrap();
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep the related fixture tables together in a single source snapshot"
)]
fn source_with_scripts(option_scripts: Scripts<'_>, greeting_scripts: Scripts<'_>) -> WorldSource {
    let broadcast = broadcast_row();
    let mut npc_names = vec!["ID".to_string()];
    for index in 0..8 {
        npc_names.extend([
            format!("Probability{index}"),
            format!("BroadcastTextID{index}"),
        ]);
    }
    let npc_columns = npc_names
        .iter()
        .map(|name| {
            (
                name.as_str(),
                if name.starts_with("Probability") {
                    "REAL"
                } else {
                    "INTEGER"
                },
            )
        })
        .collect::<Vec<_>>();
    let mut npc = npc_columns
        .iter()
        .map(|(name, kind)| {
            (
                *name,
                if *kind == "REAL" {
                    Value::Real(0.0)
                } else {
                    N(0)
                },
            )
        })
        .collect::<Vec<_>>();
    for (name, value) in [
        ("ID", N(70)),
        ("BroadcastTextID3", N(50)),
        ("Probability3", Value::Real(0.75)),
    ] {
        npc.iter_mut()
            .find(|(column, _)| *column == name)
            .unwrap()
            .1 = value;
    }
    let mut spawn_text = npc.clone();
    spawn_text
        .iter_mut()
        .find(|(name, _)| *name == "ID")
        .unwrap()
        .1 = N(68);
    let mut option_columns = [
        "menu_id",
        "id",
        "option_icon",
        "option_broadcast_text",
        "option_id",
        "npc_option_npcflag",
        "action_menu_id",
        "action_poi_id",
        "action_script_id",
        "box_coded",
        "condition_id",
    ]
    .map(|name| (name, "INTEGER"))
    .to_vec();
    option_columns.push(("option_text", "TEXT"));
    option_columns.reverse();
    let option = |menu, id, action, reference, condition, flags, coded, point| {
        let script = script_of(option_scripts, [menu, id]);
        option(
            &option_columns,
            [
                menu, id, action, reference, condition, flags, coded, script, point,
            ],
        )
    };
    let greeting = |entry, text, condition| {
        greeting(
            entry,
            text,
            condition,
            script_of(greeting_scripts, [entry, text]),
        )
    };
    let condition_columns = [
        "condition_entry",
        "type",
        "value1",
        "value2",
        "value3",
        "value4",
        "flags",
    ]
    .map(|name| (name, "INTEGER"));
    let condition = |id, kind, a, b, flags| {
        condition_columns
            .iter()
            .zip([id, kind, a, b, 0, 0, flags])
            .map(|((name, _), value)| (*name, N(value)))
            .collect::<Vec<_>>()
    };
    let source = sqlite_fixture(&[
        FixtureTable {
            name: "npc_gossip",
            columns: &[("npc_guid", "INTEGER"), ("textid", "INTEGER")],
            key: &["npc_guid"],
            rows: &[
                &[("npc_guid", N(10)), ("textid", N(70))],
                &[("npc_guid", N(11)), ("textid", N(68))],
                &[("npc_guid", N(12)), ("textid", N(99))],
                &[("npc_guid", N(13)), ("textid", N(70))],
            ],
        },
        FixtureTable {
            name: "creature",
            columns: &[
                ("guid", "INTEGER"),
                ("id", "INTEGER"),
                ("patch_min", "INTEGER"),
                ("patch_max", "INTEGER"),
            ],
            key: &["guid"],
            rows: &[
                &[
                    ("guid", N(10)),
                    ("id", N(100)),
                    ("patch_min", N(0)),
                    ("patch_max", N(10)),
                ],
                &[
                    ("guid", N(11)),
                    ("id", N(101)),
                    ("patch_min", N(0)),
                    ("patch_max", N(10)),
                ],
                &[
                    ("guid", N(12)),
                    ("id", N(101)),
                    ("patch_min", N(0)),
                    ("patch_max", N(10)),
                ],
            ],
        },
        FixtureTable {
            name: "broadcast_text",
            columns: BROADCAST_COLUMNS,
            key: &["entry"],
            rows: &[&broadcast],
        },
        FixtureTable {
            name: "npc_text",
            columns: &npc_columns,
            key: &["ID"],
            rows: &[&npc, &spawn_text],
        },
        FixtureTable {
            name: "conditions",
            columns: &condition_columns,
            key: &["condition_entry"],
            rows: &[
                &condition(1, 24, 10, 0, 0),
                &condition(2, 24, 9, 2, 0),
                &condition(3, 24, 9, 2, 1),
                &condition(4, 999, -100, 0, 0),
                &condition(5, -3, 4, 0, 0),
                &condition(6, -2, 1, 5, 0),
                &condition(7, 9, 800, 2, 0),
                &condition(8, 12, 12, 0, 1),
                // MapEventTargets needs a nested condition in value2.
                &condition(9, 47, -100, 0, 0),
            ],
        },
        FixtureTable {
            name: "gossip_menu",
            columns: &[
                ("text_id", "INTEGER"),
                ("entry", "INTEGER"),
                ("condition_id", "INTEGER"),
                ("script_id", "INTEGER"),
            ],
            key: &["entry", "text_id"],
            rows: &[
                &greeting(899, 73, 99),
                &greeting(900, 70, 0),
                &greeting(900, 69, 0),
                &greeting(900, 71, 1),
                &greeting(900, 72, 4),
                &greeting(901, 70, 7),
            ],
        },
        FixtureTable {
            name: "gossip_menu_option",
            columns: &option_columns,
            key: &["menu_id", "id"],
            rows: &[
                &option(900, 7, 3, 50, 1, 4, 0, 0),
                &option(900, 2, 1, 0, 2, 1, 0, 600),
                &option(900, 4, 2, 0, 0, 2, 0, 0),
                &option(900, 9, 1, 0, 0, 1, 1, 601),
                &option(0, 0, 1, 0, 0, 1, 0, 0),
                &option(901, 1, 2, 0, 7, 2, 0, 0),
                &option(901, 2, 7, 0, 1, 64, 0, 0),
                &option(901, 3, 12, 0, 1, 2048, 0, 0),
                &option(901, 4, 13, 0, 1, 4096, 0, 0),
                &option(901, 5, 14, 0, 1, 8192, 0, 0),
                &option(901, 6, 15, 0, 1, 16384, 0, 0),
                &option(901, 7, 1, 0, 0, 0, 0, 0),
            ],
        },
        FixtureTable {
            name: "points_of_interest",
            columns: POINT_COLUMNS,
            key: &["entry"],
            rows: &[&point_row()],
        },
        FixtureTable {
            name: "gameobject_template",
            columns: &[
                ("entry", "INTEGER"),
                ("patch", "INTEGER"),
                ("type", "INTEGER"),
                ("data3", "INTEGER"),
                ("data7", "INTEGER"),
                ("data19", "INTEGER"),
            ],
            key: &["entry", "patch"],
            rows: &[],
        },
        FixtureTable {
            name: "creature_template",
            columns: &[
                ("entry", "INTEGER"),
                ("gossip_menu_id", "INTEGER"),
                ("patch", "INTEGER"),
                ("npc_flags", "INTEGER"),
            ],
            key: &["entry", "patch"],
            rows: &[
                &template_row(100, 901, 0),
                &template_row(100, 900, 10),
                &template_row(101, 0, 10),
            ],
        },
    ])
    .unwrap();
    for table in std::iter::once("creature_ai_scripts")
        .chain(ScriptTable::ALL.map(ScriptTable::source_table))
    {
        edit_source(
            &source,
            &format!(
                "CREATE TABLE {table} (id INTEGER PRIMARY KEY, command INTEGER, datalong INTEGER)"
            ),
        );
    }
    source
}

#[test]
fn scripted_speakers_keep_options_before_their_ai_enables_gossip() {
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "gossip",
        "--world-profile",
        "full-world",
    ]);
    for (entry, script) in [(9022, 2209), (9679, 2210), (10162, 604500)] {
        let source = source_with_scripts(&[([900, 2], script)], &[]);
        edit_source(
            &source,
            &format!(
                "UPDATE creature_template SET entry = {entry}, npc_flags = 0 WHERE entry = 100"
            ),
        );
        let accepted = BTreeSet::from([(ScriptTable::Gossip, script as u32)]);
        let plan = plan_with_scripts(&source, &args, &accepted).unwrap();
        let options = crate::load::loaded_text(&plan.loads, "game_gossip_option");
        assert!(options
            .iter()
            .any(|row| row.contains(&format!("entry={entry},"))));
        let scripts = crate::load::loaded_text(&plan.loads, "game_gossip_script");
        assert!(scripts.iter().any(|row| row
            .contains(&format!("scope={},", gossip_script_scope::ENTRY_OPTION))
            && row.ends_with(&format!("script_id={script}"))));
    }
}

#[test]
fn disciple_imports_the_ready_menu_script_only_with_his_template() {
    let source = source_with_scripts(&[([900, 2], 202)], &[]);
    edit_source(
        &source,
        "UPDATE creature_template SET entry = 3678, gossip_menu_id = 201 WHERE entry = 100;
         UPDATE gossip_menu_option SET menu_id = 202, action_menu_id = -1 WHERE menu_id = 900 AND id = 2;",
    );
    let roots = |entry| {
        script_roots(&source, &std::collections::HashSet::from([entry]))
            .unwrap()
            .roots()
    };
    assert!(roots(101).is_empty());
    assert_eq!(roots(3678), BTreeSet::from([(ScriptTable::Gossip, 202)]));
}

#[test]
fn disciple_ready_option_stays_on_the_replacement_menu_in_both_snapshots() {
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "gossip",
        "--world-profile",
        "full-world",
    ]);
    for (menu, condition, script) in [(202, 0, 0), (201, 3678, 201)] {
        let source = source_with_scripts(&[([900, 2], 202)], &[]);
        edit_source(
            &source,
            &format!(
                "UPDATE creature_template SET entry=3678, gossip_menu_id=201 WHERE entry=100;
             INSERT INTO conditions VALUES (3678,34,4,4,0,0,0);
             INSERT INTO gossip_menu (entry,text_id,condition_id,script_id)
                 VALUES (201,68,0,201), ({menu},70,{condition},{script});
             UPDATE gossip_menu_option SET menu_id={menu}, action_menu_id=-1, condition_id=3678
                 WHERE menu_id=900 AND id=2;"
            ),
        );
        let accepted = BTreeSet::from([(ScriptTable::Gossip, 201), (ScriptTable::Gossip, 202)]);
        let plan = plan_with_scripts(&source, &args, &accepted).unwrap();
        let rows = |table| crate::load::loaded_text(&plan.loads, table);
        assert!(rows("game_gossip_menu_profile").contains(&"menu_id=202,text_id=70".to_string()));
        assert!(rows("game_gossip_menu_profile_option")
            .iter()
            .any(|r| r.contains("menu_id=202,")));
        assert!(!rows("game_gossip_option")
            .iter()
            .any(|r| r.contains("entry=3678,") && r.contains("cond_value_1=3678,")));
        assert!(rows("game_gossip_script").iter().any(|r| r
            .contains(&format!("scope={},", gossip_script_scope::PROFILE_OPTION))
            && r.ends_with("script_id=202")));
    }
}

#[test]
fn replacement_menus_retain_their_scripts_and_follow_only_gossip_links() {
    let source = source_with_scripts(&[([900, 2], 40)], &[([899, 73], 43)]);
    edit_source(&source, "
        UPDATE creature_template SET entry = 68, gossip_menu_id = 0 WHERE entry = 100;
        UPDATE gossip_menu_option SET menu_id = 6958, action_menu_id = 900 WHERE menu_id = 900 AND id = 9;
        UPDATE gossip_menu_option SET action_menu_id = 899 WHERE option_id = 3;
    ");
    let entries = std::collections::HashSet::from([68]);
    assert_eq!(
        creature_menus(&source, &entries).unwrap(),
        BTreeSet::from([0, 6957, 6958, 900])
    );
    assert_eq!(
        script_roots(&source, &entries).unwrap().roots(),
        BTreeSet::from([(ScriptTable::Gossip, 40)])
    );
    edit_source(
        &source,
        "INSERT INTO creature_movement_scripts VALUES (1, 84, 899)",
    );
    assert_eq!(
        script_roots(&source, &entries).unwrap().roots(),
        BTreeSet::from([(ScriptTable::Gossip, 40), (ScriptTable::Gossip, 43)])
    );
}

#[test]
fn a_collector_imports_its_scripted_text_without_a_menu_reference() {
    let source = source();
    edit_source(&source, "
        INSERT INTO creature_template (entry, gossip_menu_id, patch, npc_flags) VALUES (15383, 0, 10, 3);
        UPDATE npc_text SET ID = 7824 WHERE ID = 68;
    ");
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "gossip",
        "--world-profile",
        "full-world",
    ]);
    let plan = plan_with_scripts(&source, &args, &BTreeSet::new()).unwrap();
    let slots = crate::load::loaded_text(&plan.loads, "game_npc_text_slot");
    assert!(slots
        .iter()
        .any(|row| row.contains("text_id=7824,slot_index=3,")));
}

#[test]
fn emissary_reports_are_imported_only_with_the_emissary() {
    let source = source();
    edit_source(
        &source,
        "
        UPDATE npc_text SET ID = 8481 WHERE ID = 68;
        UPDATE npc_text SET ID = 8594 WHERE ID = 70;
    ",
    );
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "gossip",
        "--world-profile",
        "full-world",
    ]);
    let check = |present| {
        let plan = plan_with_scripts(&source, &args, &BTreeSet::new()).unwrap();
        let slots = crate::load::loaded_text(&plan.loads, "game_npc_text_slot");
        for text in [8481, 8594] {
            assert_eq!(
                slots
                    .iter()
                    .any(|row| row.contains(&format!("text_id={text},slot_index=3,"))),
                present
            );
        }
    };
    check(false);
    edit_source(&source, "INSERT INTO creature_template (entry, gossip_menu_id, patch, npc_flags) VALUES (16285, 0, 10, 1);");
    check(true);
}

fn scripted_greeting(entry: u32, text: u32) {
    let source = source();
    edit_source(&source, &format!("
        INSERT INTO creature_template (entry, gossip_menu_id, patch, npc_flags) VALUES ({entry}, 0, 10, 1);
        UPDATE npc_text SET ID = {text} WHERE ID = 68;
    "));
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "gossip",
        "--world-profile",
        "full-world",
    ]);
    let plan = plan_with_scripts(&source, &args, &BTreeSet::new()).unwrap();
    assert!(crate::load::loaded_text(&plan.loads, "game_npc_text_slot")
        .iter()
        .any(|row| row.contains(&format!("text_id={text},slot_index=3,"))));
}

#[test]
fn messenger_alone_imports_the_invasion_greeting_and_zone_reports() {
    for text in [8434, 8573, 8481, 8594] {
        scripted_greeting(16359, text);
    }
}

#[test]
fn alterac_collectors_import_their_stock_reports_without_a_menu_reference() {
    for (entry, reply) in [(13176, 6784), (12096, 6732), (13236, 6099), (13442, 6177)] {
        scripted_greeting(entry, reply);
    }
}

#[test]
fn either_res_fixer_imports_the_repair_greeting() {
    for entry in [13856, 13857] {
        scripted_greeting(entry, 6440);
    }
}

#[test]
fn plucky_imports_both_phrase_texts_without_a_menu_or_npc_flags() {
    let source = source();
    edit_source(&source, "
        INSERT INTO creature_template (entry, gossip_menu_id, patch, npc_flags) VALUES (6626, 0, 10, 0);
        UPDATE npc_text SET ID = 720 WHERE ID = 68;
        UPDATE npc_text SET ID = 738 WHERE ID = 70;
    ");
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "gossip",
        "--world-profile",
        "full-world",
    ]);
    let plan = plan_with_scripts(&source, &args, &BTreeSet::new()).unwrap();
    let slots = crate::load::loaded_text(&plan.loads, "game_npc_text_slot");
    for text in [720, 738] {
        assert!(slots
            .iter()
            .any(|row| row.contains(&format!("text_id={text},slot_index=3,"))));
    }
}

/// A Character whose quests are all complete while Game Event 12 runs.
struct CompleteQuests;

impl ConditionFacts for CompleteQuests {
    fn subject(&mut self, _who: Subject) -> Option<SubjectFacts> {
        Some(SubjectFacts::default())
    }

    fn map_id(&mut self) -> Option<u32> {
        Some(0)
    }

    fn quest(&mut self, _who: Subject, _quest: u32) -> Option<QuestState> {
        Some(QuestState::Complete)
    }

    fn game_event_running(&mut self, event: u32) -> Option<bool> {
        Some(event == 12)
    }
}

#[test]
fn patch_constants_and_unsupported_predicates_keep_boolean_gates() {
    let conditions = conditions::read(&source()).unwrap();
    let evaluate =
        |id| condition::evaluate(id, &mut CompleteQuests, |id| conditions.get(&id).copied());
    assert_eq!(evaluate(1), Ok(true));
    assert_eq!(evaluate(2), Ok(false));
    assert_eq!(evaluate(3), Ok(true));
    for id in [4, 5, 6] {
        assert_eq!(evaluate(id), Err(Unavailable::Unsupported(999)));
    }
    assert_eq!(conditions[&7].kind, ConditionKind::QuestTaken);
    assert_eq!(evaluate(7), Ok(true));
    assert_eq!(conditions[&8].kind, ConditionKind::ActiveGameEvent);
    assert_eq!(evaluate(8), Ok(false));
    assert_eq!(conditions[&9].kind, ConditionKind::MapEventTargets);
    assert_eq!(evaluate(9), Err(Unavailable::Operands(47)));
}

#[test]
fn named_gossip_rows_preserve_slots_literal_text_flags_and_default_options() {
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "gossip",
        "--world-profile",
        "full-world",
    ]);
    let plan = plan_with_scripts(&source(), &args, &BTreeSet::new()).unwrap();
    let rows = |table| crate::load::loaded_text(&plan.loads, table);
    let tail = |table, count: usize| {
        let rows = rows(table);
        rows[rows.len() - count..].to_vec()
    };
    assert_eq!(tail("game_gossip_menu", 1), ["entry=100,text_id=70"]);
    assert_eq!(
        tail("game_gossip_menu_profile", 2),
        ["menu_id=900,text_id=70", "menu_id=901,text_id=16777215"]
    );
    assert_eq!(
        tail("game_npc_text_slot", 1),
        ["id=2,text_id=70,slot_index=3,text_male='雪''s greeting',text_female='NULL',probability=0.75,language_id=7,emote_delay_1=0,emote_id_1=0,emote_delay_2=400,emote_id_2=5,emote_delay_3=0,emote_id_3=0,broadcast_id=50"]
    );
    assert_eq!(
        tail("game_gossip_option", 3),
        ["row_id=1,entry=100,option_index=0,icon=0,text='123',action=1,action_menu_id=0,cond_type=7,cond_value_1=2,cond_value_2=0", "row_id=2,entry=100,option_index=1,icon=0,text='123',action=1,action_menu_id=0,cond_type=0,cond_value_1=0,cond_value_2=0", "row_id=3,entry=101,option_index=0,icon=0,text='123',action=1,action_menu_id=4294967295,cond_type=0,cond_value_1=0,cond_value_2=0"]
    );
    assert!(rows("game_gossip_menu_profile_option").iter().any(|row| {
        row.contains(
        "text='雪''s greeting',action=3,action_menu_id=0,cond_type=7,cond_value_1=1,cond_value_2=0"
    )
    }));
    let manifest = plan.world_source_manifest.unwrap();
    assert!(!manifest.contains("gossip.option-input"));
    assert!(!manifest.contains("gossip.broadcast-metadata"));
    for code in ["gossip.conditional-greeting", "gossip.condition-kind"] {
        assert!(manifest.contains(code), "missing {code} in {manifest}");
    }
}

#[test]
fn an_option_keeps_its_point_of_interest_and_female_label_beside_its_row() {
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "gossip",
        "--world-profile",
        "full-world",
    ]);
    let plan = plan_with_scripts(&source(), &args, &BTreeSet::new()).unwrap();
    let rows = |table| crate::load::loaded_text(&plan.loads, table);

    assert_eq!(
        rows("game_point_of_interest"),
        ["entry=600,x=-8885.5,y=640,icon=6,flags=99,data=0,name='Stormwind Bank'"]
    );
    use localized_text::{gossip_option, key, GOSSIP, MALE};
    let directions = key(GOSSIP, gossip_option(900, 2));
    let coded = key(GOSSIP, gossip_option(900, 9));
    let default_option = key(GOSSIP, gossip_option(0, 0));
    let greeting = key(MALE, 50);
    // Option 900:2 is entry 100's first row and menu 900's first; 900:7 has a female label.
    assert_eq!(
        &rows("game_gossip_option_detail")[..6],
        [
            format!("id=1,scope=0,owner=1,poi_id=600,male_text='123',female_text='',npc_flags=1,coded=false,label_key={directions}"),
            format!("id=2,scope=0,owner=2,poi_id=0,male_text='123',female_text='',npc_flags=1,coded=true,label_key={coded}"),
            format!("id=3,scope=0,owner=3,poi_id=0,male_text='123',female_text='',npc_flags=1,coded=false,label_key={default_option}"),
            format!("id=4,scope=1,owner=1,poi_id=600,male_text='123',female_text='',npc_flags=1,coded=false,label_key={directions}"),
            format!("id=5,scope=1,owner=2,poi_id=0,male_text='雪''s greeting',female_text='NULL',npc_flags=4,coded=false,label_key={greeting}"),
            format!("id=6,scope=1,owner=3,poi_id=0,male_text='123',female_text='',npc_flags=1,coded=true,label_key={coded}"),
        ]
    );
    let manifest: serde_json::Value =
        serde_json::from_str(&plan.world_source_manifest.unwrap()).unwrap();
    let finding = manifest["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|finding| finding["code"] == "gossip.missing-poi")
        .unwrap();
    assert_eq!(finding["occurrences"], 1);
}

#[test]
fn a_conditional_greeting_row_is_imported_and_a_missing_or_unavailable_condition_is_a_finding() {
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "gossip",
        "--world-profile",
        "full-world",
    ]);
    let plan = plan_with_scripts(&source(), &args, &BTreeSet::new()).unwrap();
    let rows = |table| crate::load::loaded_text(&plan.loads, table);
    let tail = |table, count: usize| {
        let rows = rows(table);
        rows[rows.len() - count..].to_vec()
    };
    assert_eq!(
        tail("game_gossip_greeting", 2),
        [
            "row_id=1,entry=100,text_id=71,condition_id=1",
            "row_id=2,entry=100,text_id=72,condition_id=4"
        ]
    );
    assert_eq!(
        tail("game_gossip_menu_profile_greeting", 3),
        [
            "row_id=1,menu_id=900,text_id=71,condition_id=1",
            "row_id=2,menu_id=900,text_id=72,condition_id=4",
            "row_id=3,menu_id=901,text_id=70,condition_id=7"
        ]
    );
    assert_eq!(tail("game_gossip_menu", 1), ["entry=100,text_id=70"]);
    assert_eq!(
        rows("game_gossip_menu_profile")[0],
        "menu_id=899,text_id=73"
    );
    let manifest: serde_json::Value =
        serde_json::from_str(&plan.world_source_manifest.unwrap()).unwrap();
    let finding = manifest["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|finding| finding["code"] == "gossip.conditional-greeting")
        .unwrap();
    assert_eq!(finding["occurrences"], 2);
}

#[test]
fn a_kept_script_writes_its_row_and_a_script_that_cannot_start_is_a_finding() {
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "gossip",
        "--world-profile",
        "full-world",
    ]);
    let source = source_with_scripts(
        &[([900, 2], 40), ([900, 9], 41)],
        &[([900, 69], 42), ([899, 73], 43), ([900, 71], 44)],
    );
    let entries = std::collections::HashSet::from([100, 101]);
    assert_eq!(
        script_roots(&source, &entries).unwrap().roots(),
        BTreeSet::from([40, 41, 42, 44].map(|script| (ScriptTable::Gossip, script)))
    );
    // No creature opens menu 899, so its accepted script 43 cannot start.
    let accepted = BTreeSet::from([40, 42, 43].map(|script| (ScriptTable::Gossip, script)));
    let plan = plan_with_scripts(&source, &args, &accepted).unwrap();
    let load = plan
        .loads
        .iter()
        .find(|load| load.table == "game_gossip_script")
        .unwrap();
    assert_eq!(load.family, "gossip");
    let rows = load
        .rows
        .iter()
        .map(|row| {
            ["id", "scope", "owner", "text_id", "script_id"].map(|column| match row.get(column) {
                Some(crate::load::Value::Int(value)) => *value,
                other => panic!("{column} holds {other:?}"),
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rows,
        [
            [
                1,
                i128::from(gossip_script_scope::ENTRY_GREETING),
                100,
                69,
                42
            ],
            [2, i128::from(gossip_script_scope::ENTRY_OPTION), 1, 0, 40],
            [
                3,
                i128::from(gossip_script_scope::PROFILE_GREETING),
                900,
                69,
                42
            ],
            [4, i128::from(gossip_script_scope::PROFILE_OPTION), 1, 0, 40],
        ]
    );
    let manifest: serde_json::Value =
        serde_json::from_str(&plan.world_source_manifest.unwrap()).unwrap();
    for code in ["gossip.option-script", "gossip.menu-script"] {
        let finding = manifest["findings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|finding| finding["code"] == code)
            .unwrap();
        assert_eq!(finding["occurrences"], 1, "{code}");
    }
}

/// One load of every table the `gossip` family builds.
pub(crate) fn sample_loads() -> Vec<TableLoad> {
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "gossip",
        "--world-profile",
        "full-world",
    ]);
    let source = source_with_scripts(&[([900, 2], 40)], &[([900, 69], 42)]);
    let accepted = BTreeSet::from([40, 42].map(|script| (ScriptTable::Gossip, script)));
    plan_with_scripts(&source, &args, &accepted).unwrap().loads
}

#[test]
fn service_options_and_the_quest_list_keep_their_source_conditions() {
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "gossip",
        "--world-profile",
        "full-world",
    ]);
    let plan = plan_with_scripts(&source(), &args, &BTreeSet::new()).unwrap();
    assert!(!plan
        .world_source_manifest
        .as_deref()
        .unwrap()
        .contains("gossip.option-action"));
    let rows = crate::load::loaded_text(&plan.loads, "game_gossip_menu_profile_option");
    for (action, condition) in [(2, 7), (7, 1), (12, 1), (13, 1), (14, 1), (15, 1)] {
        assert!(
            rows.iter().any(|row| row.contains(&format!(
                "action={action},action_menu_id=0,cond_type=7,cond_value_1={condition},"
            ))),
            "{action} missing from {rows:?}"
        );
    }
}

#[test]
fn spawn_greetings_require_a_known_text_and_a_spawn_without_a_menu() {
    let loads = sample_loads();
    assert!(crate::load::loaded_text(&loads, "game_npc_text_slot")
        .iter()
        .any(|slot| slot.contains("text_id=68,slot_index=3,")));
    assert_eq!(
        crate::load::loaded_text(&loads, "game_gossip_spawn_greeting"),
        [format!("guid={},text_id=68", world_guid(101, 11))]
    );
}

#[test]
fn profile_masks_survive_even_without_a_point_or_female_label() {
    let loads = sample_loads();
    let options = crate::load::loaded_text(&loads, "game_gossip_menu_profile_option");
    assert!(options
        .last()
        .unwrap()
        .contains("action=1,action_menu_id=0,cond_type=9,"));
    let details = crate::load::loaded_text(&loads, "game_gossip_option_detail");
    assert!(details.iter().any(|detail| detail.contains(
        "scope=1,owner=5,poi_id=0,male_text='123',female_text='',npc_flags=64,coded=false,"
    )));
}

#[test]
fn object_menus_follow_submenus_and_skip_goobers_with_pages() {
    let source = source_with_scripts(&[([901, 7], 45)], &[([899, 73], 43), ([901, 70], 44)]);
    edit_source(
        &source,
        "
        INSERT INTO gameobject_template VALUES (11,10,10,0,1,901),(12,10,2,899,0,0);
        UPDATE gossip_menu_option SET action_menu_id=899 WHERE menu_id=901 AND id=7;
    ",
    );
    let entries = std::collections::HashSet::new();
    let scripts = script_roots(&source, &entries).unwrap();
    assert_eq!(scripts.object_greetings, BTreeSet::from([43]));
    assert!(scripts.object_options.is_empty());
    edit_source(
        &source,
        "
        DELETE FROM gameobject_template WHERE entry=12;
        UPDATE gameobject_template SET data7=0 WHERE entry=11;
    ",
    );
    let scripts = script_roots(&source, &entries).unwrap();
    assert_eq!(scripts.object_greetings, BTreeSet::from([43, 44]));
    assert_eq!(scripts.object_options, BTreeSet::from([45]));
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "gossip",
        "--world-profile",
        "full-world",
    ]);
    let plan = plan_with_scripts(&source, &args, &scripts.roots()).unwrap();
    let rows = crate::load::loaded_text(&plan.loads, "game_gossip_script");
    assert_eq!(rows.len(), 3);
    assert!(rows
        .iter()
        .any(|row| row.contains("scope=1,") && row.ends_with("script_id=45")));
}

#[test]
fn retired_flower_options_and_greetings_have_no_active_caller() {
    let source = source_with_scripts(&[([901, 7], 15342)], &[([901, 70], 43)]);
    edit_source(
        &source,
        "INSERT INTO gameobject_template VALUES
        (174621,0,2,901,0,0),(174621,7,10,0,0,0);",
    );
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "gossip",
        "--world-profile",
        "full-world",
    ]);
    let entries = std::collections::HashSet::from([100, 101]);
    assert!(script_roots(&source, &entries).unwrap().roots().is_empty());
    let plan = plan_with_scripts(&source, &args, &BTreeSet::new()).unwrap();
    assert!(crate::load::loaded_text(&plan.loads, "game_gossip_script").is_empty());
    let manifest = plan.world_source_manifest.unwrap();
    assert!(!manifest.contains("gossip.option-script"));
    assert!(!manifest.contains("gossip.menu-script"));
}

#[test]
fn conditional_greeting_script_stays_on_its_text_for_both_callers() {
    let source = source_with_scripts(&[], &[([900, 71], 42)]);
    edit_source(
        &source,
        "INSERT INTO gameobject_template VALUES (123311,0,2,900,0,0);",
    );
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "gossip",
        "--world-profile",
        "full-world",
    ]);
    let roots = script_roots(&source, &std::collections::HashSet::from([100])).unwrap();
    assert!(roots.creature.contains(&42));
    assert!(roots.object_greetings.contains(&42));
    let plan = plan_with_scripts(&source, &args, &roots.roots()).unwrap();
    let rows = crate::load::loaded_text(&plan.loads, "game_gossip_script");
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.ends_with("text_id=71,script_id=42")));
}

#[test]
fn shared_option_keeps_the_creature_and_object_starting_pairs() {
    let source = source_with_scripts(&[([900, 2], 52401), ([900, 9], 52402)], &[]);
    edit_source(
        &source,
        "INSERT INTO gameobject_template VALUES (123311,0,2,900,0,0);",
    );
    let roots = script_roots(&source, &std::collections::HashSet::from([100])).unwrap();
    assert_eq!(roots.creature, BTreeSet::from([52401, 52402]));
    assert_eq!(roots.object_options, roots.creature);
    assert!(roots.object_greetings.is_empty());
}
