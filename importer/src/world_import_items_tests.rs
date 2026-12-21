use super::*;
use crate::world_source::{sqlite_fixture, FixtureTable};

fn loaded<'a>(plan: &'a DumpPlan, table: &str) -> &'a [Row] {
    &plan
        .loads
        .iter()
        .find(|load| load.table == table)
        .unwrap_or_else(|| panic!("the plan loads no {table}"))
        .rows
}

fn int(row: &Row, column: &str) -> i128 {
    match row.get(column) {
        Some(Value::Int(n)) => *n,
        other => panic!("{column} is {other:?}"),
    }
}

fn named<'a>(items: &'a [Row], name: &str) -> &'a Row {
    items
        .iter()
        .find(|row| row.get("name") == Some(&Value::from(name)))
        .unwrap_or_else(|| panic!("no item named {name}"))
}

fn offers(rows: &[Row]) -> Vec<[i128; 7]> {
    rows.iter()
        .map(|row| {
            [
                "id",
                "creature_entry",
                "item_entry",
                "slot",
                "max_count",
                "restock_seconds",
                "stock_flags",
            ]
            .map(|column| int(row, column))
        })
        .collect()
}
use rusqlite::types::Value::{Integer as N, Real as F, Text};
use std::collections::HashSet;

/// Pages 1 to 3 loop back on themselves, 7 points at a page the source lacks, 9 ends a chain.
fn page_text_rows() -> [[(&'static str, rusqlite::types::Value); 3]; 5] {
    let page = |entry, text: &str, next_page| {
        [
            ("entry", N(entry)),
            ("text", Text(text.into())),
            ("next_page", N(next_page)),
        ]
    };
    [
        page(1, "One", 2),
        page(2, "Two", 3),
        page(3, "Three", 1),
        page(7, "Seven", 8),
        page(9, "Nine", 0),
    ]
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep the related fixture tables together in a single source snapshot"
)]
fn item_source() -> WorldSource {
    let numeric = "entry patch class subclass display_id quality flags buy_count buy_price sell_price inventory_type allowable_class allowable_race item_level required_level required_skill required_skill_rank required_reputation_faction required_reputation_rank max_count stackable container_slots dmg_min1 dmg_max1 dmg_type1 armor holy_res fire_res nature_res frost_res shadow_res arcane_res delay spellid_1 spelltrigger_1 spellid_2 spelltrigger_2 spellid_3 spelltrigger_3 spellid_4 spelltrigger_4 spellid_5 spelltrigger_5 bonding page_text start_quest sheath random_property block max_durability bag_family food_type spellppmrate_1 spellppmrate_2 spellppmrate_3 spellppmrate_4 spellppmrate_5 spellcategory_1 spellcategory_2 spellcategory_3 spellcategory_4 spellcategory_5 lock_id min_money_loot max_money_loot spellcharges_1 spellcharges_2 spellcharges_3 spellcharges_4 spellcharges_5 required_spell required_honor_rank wrapped_gift set_id duration page_language page_material material required_city_rank ammo_type range_mod area_bound map_bound extra_flags";
    let mut names = numeric
        .split_whitespace()
        .map(str::to_string)
        .collect::<Vec<_>>();
    for n in 1..=10 {
        names.extend([format!("stat_type{n}"), format!("stat_value{n}")]);
    }
    for n in 1..=5 {
        names.extend([
            format!("spellcooldown_{n}"),
            format!("spellcategorycooldown_{n}"),
        ]);
        if n > 1 {
            names.extend([
                format!("dmg_min{n}"),
                format!("dmg_max{n}"),
                format!("dmg_type{n}"),
            ]);
        }
    }
    names.reverse();
    let mut columns = names
        .iter()
        .map(|name| (name.as_str(), "INTEGER"))
        .collect::<Vec<_>>();
    columns.extend([("name", "TEXT"), ("description", "TEXT")]);
    let item = |entry, patch, name: &str, spell| {
        let mut row = columns
            .iter()
            .map(|(column, _)| (*column, N(0)))
            .collect::<Vec<_>>();
        for (column, value) in [
            ("entry", N(entry)),
            ("patch", N(patch)),
            ("name", Text(name.into())),
            ("description", Text(String::new())),
            ("class", N(0)),
            ("spellid_1", N(spell)),
            ("stackable", N(20)),
            ("allowable_class", N(-1)),
            ("allowable_race", N(-1)),
        ] {
            row.iter_mut().find(|(name, _)| *name == column).unwrap().1 = value;
        }
        row
    };
    let old = item(1000, 9, "Old drink", 0);
    let current = item(1000, 10, "Fixture broth", 500);
    let ordinary = item(1001, 10, "Ordinary Water", 0);
    let vendor_columns = &[
        ("entry", "INTEGER"),
        ("slot", "INTEGER"),
        ("item", "INTEGER"),
        ("maxcount", "INTEGER"),
        ("incrtime", "INTEGER"),
        ("condition_id", "INTEGER"),
        ("itemflags", "INTEGER"),
    ];
    let offer = |entry, item, slot| {
        [
            ("entry", N(entry)),
            ("item", N(item)),
            ("slot", N(slot)),
            ("maxcount", N(0)),
            ("incrtime", N(0)),
            ("condition_id", N(0)),
            ("itemflags", N(0)),
        ]
    };
    let pages = page_text_rows();
    let direct = offer(100, 1001, 1);
    let shared = offer(7, 1000, 2);
    let forbidden = offer(7, 1002, 3);
    let loot_columns = &[
        ("entry", "INTEGER"),
        ("item", "INTEGER"),
        ("ChanceOrQuestChance", "REAL"),
        ("groupid", "INTEGER"),
        ("mincountOrRef", "INTEGER"),
        ("maxcount", "INTEGER"),
        ("condition_id", "INTEGER DEFAULT 0"),
        ("patch_min", "INTEGER"),
        ("patch_max", "INTEGER"),
    ];
    sqlite_fixture(&[
        FixtureTable {
            name: "spell_template",
            columns: &[
                ("entry", "INTEGER"),
                ("build", "INTEGER"),
                ("effect1", "INTEGER"),
                ("effect2", "INTEGER"),
                ("effect3", "INTEGER"),
                ("effectApplyAuraName1", "INTEGER"),
                ("effectMiscValue1", "INTEGER"),
                ("effectApplyAuraName2", "INTEGER"),
                ("effectApplyAuraName3", "INTEGER"),
                ("effectMiscValue2", "INTEGER"),
                ("effectMiscValue3", "INTEGER"),
            ],
            key: &["entry", "build"],
            rows: &[&[
                ("entry", N(500)),
                ("build", N(5875)),
                ("effect1", N(6)),
                ("effect2", N(0)),
                ("effect3", N(0)),
                ("effectApplyAuraName1", N(85)),
                ("effectMiscValue1", N(0)),
            ]],
        },
        FixtureTable {
            name: "item_required_target",
            columns: &[
                ("entry", "INTEGER"),
                ("type", "INTEGER"),
                ("target_entry", "INTEGER"),
            ],
            key: &["entry", "type", "target_entry"],
            rows: &[],
        },
        FixtureTable {
            name: "item_template",
            columns: &columns,
            key: &["entry", "patch"],
            rows: &[&old, &current, &ordinary],
        },
        FixtureTable {
            name: "creature_template",
            columns: &[
                ("entry", "INTEGER"),
                ("patch", "INTEGER"),
                ("vendor_id", "INTEGER"),
                ("loot_id", "INTEGER"),
            ],
            key: &["entry", "patch"],
            rows: &[&[
                ("entry", N(100)),
                ("patch", N(10)),
                ("vendor_id", N(7)),
                ("loot_id", N(3)),
            ]],
        },
        FixtureTable {
            name: "npc_vendor",
            columns: vendor_columns,
            key: &["entry", "item"],
            rows: &[&direct],
        },
        FixtureTable {
            name: "npc_vendor_template",
            columns: vendor_columns,
            key: &["entry", "item"],
            rows: &[&shared, &forbidden],
        },
        FixtureTable {
            name: "forbidden_items",
            columns: &[
                ("entry", "INTEGER"),
                ("patch", "INTEGER"),
                ("after_or_before", "INTEGER"),
            ],
            key: &["entry"],
            rows: &[&[
                ("entry", N(1002)),
                ("patch", N(10)),
                ("after_or_before", N(0)),
            ]],
        },
        FixtureTable {
            name: "item_enchantment_template",
            columns: &[
                ("entry", "INTEGER"),
                ("ench", "INTEGER"),
                ("chance", "REAL"),
                ("condition_id", "INTEGER"),
                ("patch_min", "INTEGER"),
                ("patch_max", "INTEGER"),
            ],
            key: &["entry", "ench"],
            rows: &[],
        },
        FixtureTable {
            name: "reference_loot_template",
            columns: loot_columns,
            key: &["entry", "item"],
            rows: &[],
        },
        FixtureTable {
            name: "creature_loot_template",
            columns: loot_columns,
            key: &["entry", "item"],
            rows: &[&[
                ("entry", N(3)),
                ("item", N(1002)),
                ("ChanceOrQuestChance", F(100.0)),
                ("groupid", N(0)),
                ("mincountOrRef", N(1)),
                ("maxcount", N(1)),
                ("condition_id", N(0)),
                ("patch_min", N(0)),
                ("patch_max", N(10)),
            ]],
        },
        FixtureTable {
            name: "page_text",
            columns: &[
                ("entry", "INTEGER"),
                ("text", "TEXT"),
                ("next_page", "INTEGER"),
            ],
            key: &["entry"],
            rows: &pages.each_ref().map(|row| row.as_slice()),
        },
    ])
    .unwrap()
}

#[test]
fn vmangos_items_select_versions_join_vendor_templates_and_exclude_forbidden_offers() {
    let source = item_source();
    edit_source(
        &source,
        "UPDATE item_template SET duration = 90, extra_flags = 2 WHERE patch = 10 AND entry = 1000",
    );
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "items",
        "--world-profile",
        "full-world",
    ]);
    let plan = build_vmangos_plan(&source, &args).unwrap();
    assert_eq!(plan.stamps, [("items", 9)]);
    let items = loaded(&plan, "game_item_template");
    assert_eq!(items.len(), 2);
    assert_eq!(int(named(items, "Fixture broth"), "spellid_1"), 500);
    assert_eq!(int(named(items, "Fixture broth"), "duration_secs"), 90);
    assert_eq!(int(named(items, "Fixture broth"), "extra_flags"), 2);
    assert_eq!(int(named(items, "Ordinary Water"), "duration_secs"), 0);
    let stock = loaded(&plan, "game_npc_vendor");
    assert_eq!(stock[0].get("from_template"), Some(&Value::Bool(false)));
    assert_eq!(stock[1].get("from_template"), Some(&Value::Bool(true)));
    assert_eq!(
        offers(stock),
        [[1, 100, 1001, 1, 0, 0, 0], [2, 100, 1000, 2, 0, 0, 0]]
    );
    assert!(loaded(&plan, "game_creature_loot").is_empty());
    assert!(plan.steps(&args).unwrap().is_empty());
}

#[test]
fn item_target_rows_keep_alternatives_and_skip_unknown_templates_and_types() {
    let source = item_source();
    edit_source(
        &source,
        "INSERT INTO item_required_target VALUES
        (1000,1,100),(1000,2,100),(1000,3,100),(1000,1,999),(999,1,100)",
    );
    let targets = item_required_targets(&source, &HashSet::from([1000])).unwrap();
    assert_eq!(targets.rows.len(), 2);
    for (row, dead) in targets.rows.iter().zip([false, true]) {
        assert_eq!(int(row, "item_entry"), 1000);
        assert_eq!(int(row, "creature_entry"), 100);
        assert_eq!(row.get("dead"), Some(&Value::Bool(dead)));
    }
}

#[test]
fn page_text_keeps_every_page_and_cuts_the_link_that_closes_a_loop() {
    let source = item_source();
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "items",
        "--world-profile",
        "full-world",
    ]);
    let plan = build_vmangos_plan(&source, &args).unwrap();
    // Page 3 pointed back at page 1; page 7's next page 8 is not in the source and stays.
    assert_eq!(
        crate::load::loaded_text(&plan.loads, "game_page_text"),
        [
            "page_id=1,text='One',next_page=2",
            "page_id=2,text='Two',next_page=3",
            "page_id=3,text='Three',next_page=0",
            "page_id=7,text='Seven',next_page=8",
            "page_id=9,text='Nine',next_page=0",
        ]
    );
}

fn edit_source(source: &WorldSource, sql: &str) {
    let connection = source.fixture_connection();
    connection.pragma_update(None, "query_only", false).unwrap();
    connection.execute_batch(sql).unwrap();
    connection.pragma_update(None, "query_only", true).unwrap();
}

const WRAPPING_PAPER: &str = "UPDATE item_template SET wrapped_gift = 1000 WHERE entry = 1001";
const SET_ITEM: &str = "UPDATE item_template SET set_id = 528 WHERE entry = 1001";

#[test]
fn an_item_of_an_item_set_imports_its_set() {
    let source = item_source();
    edit_source(&source, SET_ITEM);
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "items",
        "--world-profile",
        "full-world",
    ]);
    let plan = build_vmangos_plan(&source, &args).unwrap();
    assert_eq!(
        crate::load::loaded_text(&plan.loads, "game_item_set_item"),
        ["entry=1001,set_id=528"]
    );
    assert_eq!(plan.stamps, [("items", 10)]);
}

#[test]
fn a_wrapping_paper_imports_the_gift_it_makes() {
    let source = item_source();
    edit_source(&source, WRAPPING_PAPER);
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "items",
        "--world-profile",
        "full-world",
    ]);
    let plan = build_vmangos_plan(&source, &args).unwrap();
    assert_eq!(
        crate::load::loaded_text(&plan.loads, "game_item_wrapper"),
        ["entry=1001,gift_entry=1000"]
    );
    assert_eq!(plan.stamps, [("items", 10)]);
}

#[test]
fn patch_conditions_remove_unavailable_vendor_offers_and_creature_drops() {
    let source = item_source();
    edit_source(
        &source,
        "
        CREATE TABLE conditions (condition_entry INTEGER PRIMARY KEY, type INTEGER,
            value1 INTEGER, value2 INTEGER, flags INTEGER,
            value3 INTEGER DEFAULT 0, value4 INTEGER DEFAULT 0);
        INSERT INTO conditions (condition_entry,type,value1,value2,flags) VALUES
            (1,24,9,2,0), (2,24,10,0,0), (3,-3,1,0,0),
            (4,-1,2,3,0), (5,-2,1,2,0), (6,0,0,0,1),
            (7,-1,1,6,0), (8,11,-42,0,0), (9,-2,2,8,0),
            (10,-3,10,0,0), (11,24,10,0,1), (12,-1,2,3,0), (13,-2,1,6,0),
            (14,999,0,0,0), (15,-2,2,14,0);
        UPDATE conditions SET value4 = 1 WHERE condition_entry = 12;
        UPDATE conditions SET value3 = 2 WHERE condition_entry = 13;
        DELETE FROM npc_vendor;
        DELETE FROM npc_vendor_template;
        DELETE FROM creature_loot_template;
        DELETE FROM forbidden_items;
    ",
    );
    for condition in 1..=15 {
        edit_source(&source, &format!("
            INSERT INTO npc_vendor VALUES (100,{condition},{},0,0,{condition},0);
            INSERT INTO creature_loot_template
                (entry,item,ChanceOrQuestChance,groupid,mincountOrRef,maxcount,condition_id,patch_min,patch_max)
                VALUES (3,{},100,0,1,1,{condition},0,10);
        ", 1000 + condition, 1000 + condition));
    }
    let ItemRows { loot, vendors, .. } = build_items_and_loot(
        &source,
        &HashMap::from([(100, 3)]),
        &HashSet::from([100]),
        &HashSet::new(),
        &HashSet::new(),
    )
    .unwrap();
    let items = |rows: &[Row]| {
        rows.iter()
            .map(|row| int(row, "item_entry"))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        items(&vendors),
        [1002, 1003, 1004, 1005, 1008, 1009, 1010, 1013, 1014, 1015]
    );
    assert_eq!(items(&loot), items(&vendors));
    for row in source.rows("npc_vendor").unwrap().iter() {
        let item: u32 = row.number("item").unwrap();
        assert_eq!(
            row.number::<u32>("condition_id").unwrap(),
            if item <= 1005 || item == 1013 {
                0
            } else {
                item - 1000
            }
        );
    }
    let findings = items_findings(&source, &HashSet::from([100])).unwrap();
    // SavedVariable (8) and its parent (9) are answerable at runtime. Only the
    // cycle (10), unknown predicate (14) and its parent (15) are unavailable.
    assert_eq!(
        findings["findings"],
        serde_json::json!([
            {
                "code": "items.vendor-condition",
                "classification": "unsupported",
                "occurrences": 3,
                "source_keys": [[100, 1010], [100, 1014], [100, 1015]]
            },
            {
                "code": "loot.condition",
                "classification": "unsupported",
                "table": "creature_loot_template",
                "occurrences": 3
            }
        ])
    );
}

#[test]
fn malformed_item_and_vendor_numbers_stop_before_emitting_an_offer() {
    for (sql, column) in [
        (
            "UPDATE item_template SET required_level = 'invalid'",
            "required_level",
        ),
        (
            "UPDATE item_template SET spelltrigger_1 = 999",
            "spelltrigger_1",
        ),
        ("UPDATE npc_vendor SET maxcount = -1", "maxcount"),
        ("UPDATE creature_loot_template SET groupid = -1", "groupid"),
    ] {
        let source = item_source();
        edit_source(&source, sql);
        let error = build_items_and_loot(
            &source,
            &HashMap::from([(100, 3)]),
            &HashSet::from([100]),
            &HashSet::new(),
            &HashSet::new(),
        )
        .unwrap_err();
        assert!(error.to_string().contains(column), "{error}");
    }
}

#[test]
fn item_queries_keep_ordered_slots_and_signed_fields() {
    let source = item_source();
    edit_source(
        &source,
        "UPDATE item_template SET description = 'Inscribed', page_language = 1, material = -1,
        stat_type1 = 1, stat_value1 = 15, stat_type10 = 3, stat_value10 = -3,
        dmg_min5 = 1.5, dmg_max5 = 4.5, dmg_type5 = 2,
        spellcooldown_1 = 300000, spellcategorycooldown_1 = -1 WHERE entry = 1001",
    );
    let rows = build_items_and_loot(
        &source,
        &HashMap::from([(100, 3)]),
        &HashSet::from([100]),
        &HashSet::new(),
        &HashSet::new(),
    )
    .unwrap();
    assert_eq!(rows.queries.len(), 2);
    let row = rows
        .queries
        .iter()
        .find(|row| int(row, "entry") == 1001)
        .unwrap();
    assert_eq!(row.get("description"), Some(&Value::from("Inscribed")));
    assert_eq!(int(row, "page_language"), 1);
    assert_eq!(int(row, "material"), -1);
    assert_eq!(
        row.get("stat_types"),
        Some(&Value::Bytes(vec![1, 0, 0, 0, 0, 0, 0, 0, 0, 3]))
    );
    assert_eq!(
        row.get("stat_values"),
        Some(&Value::I32s(vec![15, 0, 0, 0, 0, 0, 0, 0, 0, -3]))
    );
    assert_eq!(
        row.get("damage_min"),
        Some(&Value::F32s(vec![0., 0., 0., 0., 1.5]))
    );
    assert_eq!(
        row.get("damage_max"),
        Some(&Value::F32s(vec![0., 0., 0., 0., 4.5]))
    );
    assert_eq!(
        row.get("damage_school"),
        Some(&Value::Bytes(vec![0, 0, 0, 0, 2]))
    );
    assert_eq!(
        row.get("cooldowns"),
        Some(&Value::I32s(vec![300000, 0, 0, 0, 0]))
    );
    assert_eq!(
        row.get("category_cooldowns"),
        Some(&Value::I32s(vec![-1, 0, 0, 0, 0]))
    );
}

#[test]
fn item_queries_keep_unrestricted_and_explicit_playable_masks_distinct() {
    let source = item_source();
    edit_source(
        &source,
        "UPDATE item_template SET allowable_class = 1503, allowable_race = 255 WHERE entry = 1001",
    );
    let rows = build_items_and_loot(
        &source,
        &HashMap::from([(100, 3)]),
        &HashSet::from([100]),
        &HashSet::new(),
        &HashSet::new(),
    )
    .unwrap();
    let masks = |name| {
        let item = named(&rows.templates, name);
        ["allowed_class", "allowed_race"].map(|column| int(item, column))
    };
    assert_eq!(masks("Fixture broth"), [i128::from(u32::MAX); 2]);
    assert_eq!(masks("Ordinary Water"), [1503, 255]);
    assert_eq!(normalize_item_mask(0).unwrap(), 0);
    assert!(normalize_item_mask(-2).is_err());
}

#[test]
fn an_imported_item_keeps_the_procs_per_minute_of_each_spell_slot() {
    let source = item_source();
    edit_source(
        &source,
        "UPDATE item_template SET spellppmrate_1 = 9.5, spellppmrate_5 = 0.8, spellcategory_1 = 30, spellcategory_5 = 1160 WHERE entry = 1001",
    );
    let ItemRows {
        templates: items, ..
    } = build_items_and_loot(
        &source,
        &HashMap::from([(100, 3)]),
        &HashSet::from([100]),
        &HashSet::new(),
        &HashSet::new(),
    )
    .unwrap();
    let water = named(&items, "Ordinary Water");
    assert_eq!(water.get("spellppmrate_1"), Some(&Value::Float(9.5)));
    assert_eq!(water.get("spellppmrate_2"), Some(&Value::Float(0.0)));
    assert_eq!(water.get("spellppmrate_5"), Some(&Value::from(0.8f32)));
    assert_eq!(
        ["spellcategory_1", "spellcategory_2", "spellcategory_5"].map(|column| int(water, column)),
        [30, 0, 1160]
    );
}

#[test]
fn an_imported_item_keeps_its_lock_and_money_range() {
    let source = item_source();
    edit_source(
        &source,
        "UPDATE item_template SET lock_id = 5, min_money_loot = 12, max_money_loot = 34 WHERE entry = 1001",
    );
    let ItemRows {
        templates: items, ..
    } = build_items_and_loot(
        &source,
        &HashMap::from([(100, 3)]),
        &HashSet::from([100]),
        &HashSet::new(),
        &HashSet::new(),
    )
    .unwrap();
    let water = named(&items, "Ordinary Water");
    assert_eq!(
        ["lock_id", "money_min", "money_max"].map(|column| int(water, column)),
        [5, 12, 34]
    );
}

#[test]
fn an_imported_item_keeps_the_charges_of_each_spell_slot() {
    let source = item_source();
    edit_source(
        &source,
        "UPDATE item_template SET spellcharges_1 = -1, spellcharges_5 = 3 WHERE entry = 1001",
    );
    let ItemRows {
        templates: items, ..
    } = build_items_and_loot(
        &source,
        &HashMap::from([(100, 3)]),
        &HashSet::from([100]),
        &HashSet::new(),
        &HashSet::new(),
    )
    .unwrap();
    let water = named(&items, "Ordinary Water");
    assert_eq!(
        (1..=5)
            .map(|slot| int(water, &format!("spellcharges_{slot}")))
            .collect::<Vec<_>>(),
        [-1, 0, 0, 0, 3]
    );
}

#[test]
fn an_imported_item_keeps_its_required_spell_and_honor_rank() {
    let source = item_source();
    edit_source(
        &source,
        "UPDATE item_template SET required_spell = 7, required_honor_rank = 4 WHERE entry = 1001",
    );
    let ItemRows {
        templates: items, ..
    } = build_items_and_loot(
        &source,
        &HashMap::from([(100, 3)]),
        &HashSet::from([100]),
        &HashSet::new(),
        &HashSet::new(),
    )
    .unwrap();
    let water = named(&items, "Ordinary Water");
    assert_eq!(
        ["required_spell", "required_honor_rank"].map(|column| int(water, column)),
        [7, 4]
    );
}

#[test]
fn imported_items_cannot_use_the_operator_template_range() {
    let source = item_source();
    edit_source(
        &source,
        "UPDATE item_template SET entry = 5200500 WHERE entry = 1001",
    );
    let refusal = build_items_and_loot(
        &source,
        &HashMap::from([(100, 3)]),
        &HashSet::from([100]),
        &HashSet::new(),
        &HashSet::new(),
    )
    .unwrap_err();
    assert!(
        refusal.to_string().contains("Operator Template Range"),
        "{refusal}"
    );
}

#[test]
fn loot_and_vendor_rows_that_name_an_operator_template_refuse_the_plan() {
    for (sql, table) in [
        (
            "UPDATE creature_loot_template SET item = 5200500",
            "creature_loot_template: creature 100 item 5200500",
        ),
        (
            "UPDATE npc_vendor SET item = 7000000 WHERE item = 1001",
            "npc_vendor: creature 100 item 7000000",
        ),
    ] {
        let source = item_source();
        edit_source(&source, sql);
        let refusal = build_items_and_loot(
            &source,
            &HashMap::from([(100, 3)]),
            &HashSet::from([100]),
            &HashSet::new(),
            &HashSet::new(),
        )
        .unwrap_err();
        assert!(refusal.to_string().starts_with(table), "{refusal}");
    }
}

#[test]
fn imported_items_cannot_use_entries_above_the_source_range() {
    let source = item_source();
    edit_source(
        &source,
        "UPDATE item_template SET entry = 7000000 WHERE entry = 1001",
    );
    let refusal = build_items_and_loot(
        &source,
        &HashMap::from([(100, 3)]),
        &HashSet::from([100]),
        &HashSet::new(),
        &HashSet::new(),
    )
    .unwrap_err();
    assert!(
        refusal
            .to_string()
            .contains("outside the source item range"),
        "{refusal}"
    );
}

#[test]
fn starting_stacks_keep_their_createinfo_amount() {
    let row = |item, amount| {
        [
            ("race", N(1)),
            ("class", N(4)),
            ("itemid", N(item)),
            ("amount", N(amount)),
        ]
    };
    let (knives, bread, dagger) = (row(2947, 100), row(2070, 4), row(2092, 1));
    let source = sqlite_fixture(&[FixtureTable {
        name: "playercreateinfo_item",
        columns: &[
            ("race", "INTEGER"),
            ("class", "INTEGER"),
            ("itemid", "INTEGER"),
            ("amount", "INTEGER"),
        ],
        key: &["race", "class", "itemid"],
        rows: &[&knives, &bread, &dagger],
    }])
    .unwrap();
    let race_class = packed_race_class_id(1, 4);
    let load = build_createinfo_item(&source).unwrap();
    assert_eq!((load.family, load.table), ("globals", "game_start_item"));
    assert_eq!(
        load.text(),
        [
            format!("id=1000000,race_class={race_class},item_entry=2947,count=100"),
            format!("id=1000001,race_class={race_class},item_entry=2070,count=4"),
            format!("id=1000002,race_class={race_class},item_entry=2092,count=1"),
        ]
    );
}

#[test]
fn vendor_stock_import_retains_direct_and_shared_restock_policies() {
    let source = item_source();
    edit_source(&source, "UPDATE npc_vendor SET maxcount = 4, incrtime = 600, itemflags = 3; UPDATE npc_vendor_template SET maxcount = 8, incrtime = 1200;");
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "items",
        "--world-profile",
        "full-world",
    ]);
    let plan = build_vmangos_plan(&source, &args).unwrap();
    assert_eq!(
        offers(loaded(&plan, "game_npc_vendor")),
        [[1, 100, 1001, 1, 4, 600, 3], [2, 100, 1000, 2, 8, 1200, 0]]
    );
    let findings = items_findings(&source, &HashSet::from([100]))
        .unwrap()
        .to_string();
    assert!(!findings.contains("items.vendor-restock"));
    assert!(!findings.contains("items.vendor-item-flags"));
}

#[test]
fn vendor_stock_import_omits_inconsistent_stock_limits() {
    for change in [
        "UPDATE npc_vendor SET maxcount = 4, incrtime = 0",
        "UPDATE npc_vendor SET maxcount = 0, incrtime = 600",
        "UPDATE npc_vendor_template SET maxcount = 4, incrtime = 0",
        "UPDATE npc_vendor_template SET maxcount = 0, incrtime = 600",
    ] {
        let source = item_source();
        edit_source(&source, change);
        let args = crate::cli::world_import_args([
            "--dump",
            "fixture.sqlite",
            "--family",
            "items",
            "--world-profile",
            "full-world",
        ]);
        let plan = build_vmangos_plan(&source, &args).unwrap();
        let expected = if change.contains("npc_vendor_template") {
            [1, 100, 1001, 1, 0, 0, 0]
        } else {
            [1, 100, 1000, 2, 0, 0, 0]
        };
        assert_eq!(
            offers(loaded(&plan, "game_npc_vendor")),
            [expected],
            "{change}"
        );
    }
}

#[test]
fn an_imported_item_drops_a_required_spell_that_was_not_imported() {
    let source = item_source();
    edit_source(
        &source,
        "UPDATE item_template SET required_spell = 7 WHERE entry = 1001",
    );
    let water_with = |spells: &[u64]| {
        let ItemRows {
            templates: items, ..
        } = build_items_and_loot_with_spells(
            &source,
            &HashMap::from([(100, 3)]),
            &HashSet::from([100]),
            &HashSet::new(),
            &HashSet::new(),
            Some(&spells.iter().copied().collect()),
        )
        .unwrap();
        int(named(&items, "Ordinary Water"), "required_spell")
    };
    assert_eq!(water_with(&[7]), 7);
    assert_eq!(water_with(&[8]), 0);
}

fn weights(property_ids: &[u32]) -> TableLoad {
    TableLoad::new(
        "items",
        "game_item_property_weight",
        property_ids
            .iter()
            .map(|&id| Row::new().with("id", id).with("property_id", id))
            .collect(),
    )
}

#[test]
fn pool_weights_refuse_random_properties_the_shard_does_not_hold() {
    let stored = || Ok(std::collections::BTreeSet::from([7, 8]));

    assert!(require_weighted_properties(&[weights(&[7, 8])], stored).is_ok());
    let refusal = require_weighted_properties(&[weights(&[7, 9])], stored).unwrap_err();

    assert!(
        refusal
            .to_string()
            .starts_with("Property Pool weights name Random Properties the Shard does not hold ([9]): run the standalone DBC pass"),
        "{refusal}"
    );
}

#[test]
fn pool_weights_check_the_catalogue_the_same_plan_loads_instead_of_the_shard() {
    let catalogue = TableLoad::new(
        "dbc",
        "game_item_random_property",
        vec![Row::new().with("property_id", 9u32)],
    );
    let unread = || -> Result<std::collections::BTreeSet<u32>> { panic!("the Shard is not read") };

    assert!(require_weighted_properties(&[catalogue.clone(), weights(&[9])], unread).is_ok());
    assert!(require_weighted_properties(&[catalogue, weights(&[7])], unread).is_err());
}

const BOT_STOCK: &str =
    "CREATE TABLE auctionhousebot (item INTEGER, stack INTEGER, bid INTEGER, buyout INTEGER);
    INSERT INTO auctionhousebot VALUES (1000, 3, 100, 200), (1000, 1, 40, 90)";

#[test]
fn auction_bot_stock_keeps_separate_stack_and_price_choices_for_the_same_item() {
    let source = item_source();
    assert!(auction_bot_stock(&source).unwrap().rows.is_empty());
    edit_source(&source, BOT_STOCK);
    let stock = auction_bot_stock(&source).unwrap();
    assert_eq!(
        crate::load::loaded_text(&[stock], "game_auction_house_bot"),
        [
            "id=1,item=1000,stack=3,bid=100,buyout=200",
            "id=2,item=1000,stack=1,bid=40,buyout=90",
        ]
    );
}

/// One load of every table the `items` family builds, each with rows.
pub(crate) fn sample_loads() -> Vec<TableLoad> {
    let source = item_source();
    edit_source(&source, "UPDATE creature_loot_template SET item = 1001");
    edit_source(&source, WRAPPING_PAPER);
    edit_source(&source, SET_ITEM);
    let mut loads = item_loads(
        build_items_and_loot(
            &source,
            &HashMap::from([(100, 3)]),
            &HashSet::from([100]),
            &HashSet::new(),
            &HashSet::new(),
        )
        .unwrap(),
    );
    edit_source(
        &source,
        "INSERT INTO item_required_target VALUES (1000,1,100)",
    );
    loads.push(item_required_targets(&source, &HashSet::from([1000])).unwrap());
    edit_source(&source, BOT_STOCK);
    loads.push(auction_bot_stock(&source).unwrap());
    loads.push(page_text_load(&source).unwrap());
    loads
}
