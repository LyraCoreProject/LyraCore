use super::vmangos_loot::LootDrop;
use super::*;
use crate::world_source::{sqlite_fixture, FixtureTable};
use rusqlite::types::Value::{Integer as N, Real as F};

fn fixed(item: u64, chance_bp: u32, group_id: u32, quest_only: bool) -> LootDrop {
    LootDrop {
        item,
        chance_bp,
        min_count: 1,
        max_count: 1,
        group_id,
        quest_only,
        equal_chance: false,
        condition: 0,
    }
}

fn patched_loot_source() -> WorldSource {
    let columns = &[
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
    let drop = |entry, item, chance, reference, maximum_patch| {
        [
            ("entry", N(entry)),
            ("item", N(item)),
            ("ChanceOrQuestChance", F(chance)),
            ("groupid", N(0)),
            ("mincountOrRef", N(reference)),
            ("maxcount", N(1)),
            ("condition_id", N(0)),
            ("patch_min", N(0)),
            ("patch_max", N(maximum_patch)),
        ]
    };
    let leaf = drop(20, 100, 100.0, 1, 10);
    let forbidden_leaf = drop(20, 101, 100.0, 1, 10);
    let nested = drop(30, 0, 100.0, -20, 10);
    let referenced = drop(10, 0, 40.0, -30, 10);
    let quest = drop(10, 103, -5.0, 1, 10);
    let old = drop(10, 102, 100.0, 1, 9);
    let direct_forbidden = drop(10, 101, 100.0, 1, 10);
    let drop_rows = [&referenced[..], &quest[..], &old[..], &direct_forbidden[..]];
    let ref_rows = [&leaf[..], &forbidden_leaf[..], &nested[..]];
    let mut shard = drop(48, 14344, 100.0, 1, 10);
    shard[3].1 = N(1);
    let disenchant_rows = [&shard[..], &old[..]];
    let mut tables = vec![
        FixtureTable {
            name: "item_template",
            columns: &[
                ("entry", "INTEGER"),
                ("patch", "INTEGER"),
                ("disenchant_id", "INTEGER"),
            ],
            key: &["entry", "patch"],
            rows: &[
                &[
                    ("entry", N(10829)),
                    ("patch", N(0)),
                    ("disenchant_id", N(48)),
                ],
                &[
                    ("entry", N(10829)),
                    ("patch", N(11)),
                    ("disenchant_id", N(49)),
                ],
                &[
                    ("entry", N(10830)),
                    ("patch", N(0)),
                    ("disenchant_id", N(0)),
                ],
            ],
        },
        FixtureTable {
            name: "disenchant_loot_template",
            columns,
            key: &[],
            rows: &disenchant_rows,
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
                ("entry", N(101)),
                ("patch", N(10)),
                ("after_or_before", N(0)),
            ]],
        },
        FixtureTable {
            name: "reference_loot_template",
            columns,
            key: &[],
            rows: &ref_rows,
        },
    ];
    for name in [
        "creature_loot_template",
        "pickpocketing_loot_template",
        "skinning_loot_template",
        "gameobject_loot_template",
        "fishing_loot_template",
        "item_loot_template",
    ] {
        tables.push(FixtureTable {
            name,
            columns,
            key: &[],
            rows: &drop_rows,
        });
    }
    sqlite_fixture(&tables).unwrap()
}

#[test]
fn dragons_eye_selects_the_patch_ten_disenchant_group() {
    let source = patched_loot_source();
    let loot = build_loot_family_rows(&source, &HashMap::new(), &HashMap::new(), &[]).unwrap();
    assert_eq!(
        crate::load::texts(&loot.item_disenchant),
        ["entry=10829,disenchant_id=48"]
    );
    assert_eq!(crate::load::texts(&loot.disenchant_loot), [
        "id=1,disenchant_id=48,item_entry=14344,chance_bp=10000,count=1,group_id=1000001,quest_only=false,min_count=1,condition_id=0,equal_chance=false",
    ]);
}

#[test]
fn vmangos_loot_selects_patch_rows_expands_nested_references_and_excludes_forbidden_items() {
    let source = patched_loot_source();
    let creatures = HashMap::from([(7, 10)]);
    let loot = build_loot_family_rows(&source, &creatures, &creatures, &[10]).unwrap();
    assert_eq!(
        crate::load::texts(&loot.pickpocket_rows),
        [
            "id=1,creature_entry=7,item_entry=100,chance_bp=4000,count=1,group_id=0,quest_only=false,min_count=1,condition_id=0,equal_chance=false",
            "id=2,creature_entry=7,item_entry=103,chance_bp=500,count=1,group_id=0,quest_only=true,min_count=1,condition_id=0,equal_chance=false",
        ]
    );
    assert_eq!(
        crate::load::texts(&loot.skinning_rows),
        [
            "id=1,skin_loot_id=10,item_entry=100,chance_bp=4000,count=1,group_id=0,quest_only=false,min_count=1,condition_id=0,equal_chance=false",
            "id=2,skin_loot_id=10,item_entry=103,chance_bp=500,count=1,group_id=0,quest_only=true,min_count=1,condition_id=0,equal_chance=false",
        ]
    );
    assert_eq!(
        crate::load::texts(&loot.gameobject_loot_rows),
        [
            "id=1,loot_id=10,item_entry=100,chance_bp=4000,count=1,group_id=0,quest_only=false,min_count=1,condition_id=0,equal_chance=false",
            "id=2,loot_id=10,item_entry=103,chance_bp=500,count=1,group_id=0,quest_only=true,min_count=1,condition_id=0,equal_chance=false",
        ]
    );
    assert_eq!(
        crate::load::texts(&loot.fishing_rows),
        [
            "id=1,zone_id=10,item_entry=100,chance_bp=4000,count=1,group_id=0,quest_only=false,min_count=1,condition_id=0,equal_chance=false",
            "id=2,zone_id=10,item_entry=103,chance_bp=500,count=1,group_id=0,quest_only=true,min_count=1,condition_id=0,equal_chance=false",
        ]
    );
    assert_eq!(
        crate::load::texts(&loot.item_loot_rows),
        [
            "id=1,lootable_entry=10,item_entry=100,chance_bp=4000,count=1,group_id=0,quest_only=false,min_count=1,condition_id=0,equal_chance=false",
            "id=2,lootable_entry=10,item_entry=103,chance_bp=500,count=1,group_id=0,quest_only=true,min_count=1,condition_id=0,equal_chance=false",
        ]
    );
    let creature_loot = parse_creature_drops(&source).unwrap();
    assert_eq!(
        creature_loot[&10],
        [fixed(100, 4000, 0, false), fixed(103, 500, 0, true)]
    );
}

#[test]
fn vmangos_equal_chance_group_shares_the_remainder_after_forbidden_items() {
    let columns = &[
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
    let member = |item, chance| {
        [
            ("entry", N(7)),
            ("item", N(item)),
            ("ChanceOrQuestChance", F(chance)),
            ("groupid", N(1)),
            ("mincountOrRef", N(1)),
            ("maxcount", N(1)),
            ("patch_min", N(0)),
            ("patch_max", N(10)),
        ]
    };
    let source = sqlite_fixture(&[
        FixtureTable {
            name: "forbidden_items",
            columns: &[
                ("entry", "INTEGER"),
                ("patch", "INTEGER"),
                ("after_or_before", "INTEGER"),
            ],
            key: &[],
            rows: &[&[
                ("entry", N(103)),
                ("patch", N(10)),
                ("after_or_before", N(0)),
            ]],
        },
        FixtureTable {
            name: "creature_loot_template",
            columns,
            key: &[],
            rows: &[
                &member(100, 25.0),
                &member(101, 0.0),
                &member(102, 0.0),
                &member(103, 0.0),
            ],
        },
        FixtureTable {
            name: "reference_loot_template",
            columns,
            key: &[],
            rows: &[],
        },
    ])
    .unwrap();
    let drops = parse_creature_drops(&source).unwrap();
    assert_eq!(
        drops[&7][1].row(1, "loot_id", 7).get("equal_chance"),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        drops[&7],
        [
            fixed(100, 2500, 1000001, false),
            LootDrop {
                equal_chance: true,
                ..fixed(101, 3750, 1000001, false)
            },
            LootDrop {
                equal_chance: true,
                ..fixed(102, 3750, 1000001, false)
            }
        ]
    );
}

fn loot_source(
    drops: &[(i64, i64, f64, i64, i64, i64)],
    refs: &[(i64, i64, f64, i64, i64, i64)],
) -> WorldSource {
    let row = |&(entry, item, chance, group, reference, count): &(i64, i64, f64, i64, i64, i64)| {
        vec![
            ("entry", N(entry)),
            ("item", N(item)),
            ("ChanceOrQuestChance", F(chance)),
            ("groupid", N(group)),
            ("mincountOrRef", N(reference)),
            ("maxcount", N(count)),
            ("condition_id", N(0)),
            ("patch_min", N(0)),
            ("patch_max", N(10)),
        ]
    };
    let drops = drops.iter().map(row).collect::<Vec<_>>();
    let refs = refs.iter().map(row).collect::<Vec<_>>();
    let columns = &[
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
    sqlite_fixture(&[
        FixtureTable {
            name: "forbidden_items",
            columns: &[
                ("entry", "INTEGER"),
                ("patch", "INTEGER"),
                ("after_or_before", "INTEGER"),
            ],
            key: &[],
            rows: &[],
        },
        FixtureTable {
            name: "creature_loot_template",
            columns,
            key: &[],
            rows: &drops.iter().map(Vec::as_slice).collect::<Vec<_>>(),
        },
        FixtureTable {
            name: "reference_loot_template",
            columns,
            key: &[],
            rows: &refs.iter().map(Vec::as_slice).collect::<Vec<_>>(),
        },
    ])
    .unwrap()
}

// The Module rolls group zero independently and selects one cumulative band per other group.
fn loot_probability(drops: &[LootDrop], item: u64) -> f64 {
    let mut groups = std::collections::BTreeMap::<u32, (u32, u32)>::new();
    let mut miss = 1.0;
    for &LootDrop {
        item: entry,
        chance_bp: chance,
        group_id: group,
        ..
    } in drops
    {
        if group == 0 {
            if entry == item {
                miss *= 1.0 - f64::from(chance) / 10000.0;
            }
        } else {
            let (used, hit) = groups.entry(group).or_default();
            let width = chance.min(10000 - *used);
            if entry == item {
                *hit += width;
            }
            *used += width;
        }
    }
    for (_, hit) in groups.values() {
        miss *= 1.0 - f64::from(*hit) / 10000.0;
    }
    1.0 - miss
}

#[test]
fn referenced_herbs_keep_the_guaranteed_herb_and_independent_bonus() {
    let source = loot_source(
        &[(1, 0, 100.0, 0, -20, 1), (2, 0, 50.0, 0, -20, 1)],
        &[(20, 100, 100.0, 0, 1, 1), (20, 101, 50.0, 0, 1, 1)],
    );
    let drops = parse_creature_drops(&source).unwrap();
    assert_eq!(loot_probability(&drops[&1], 100), 1.0);
    assert_eq!(loot_probability(&drops[&1], 101), 0.5);
    assert!(drops[&1].iter().all(|drop| drop.group_id == 0));
    assert_eq!(loot_probability(&drops[&2], 100), 0.5);
    assert_eq!(loot_probability(&drops[&2], 101), 0.25);
}

#[test]
fn repeated_references_offer_each_roll_including_nested_and_selected_groups() {
    let source = loot_source(
        &[(1, 0, 100.0, 0, -20, 2), (2, 0, 100.0, 2, -21, 3)],
        &[
            (20, 0, 100.0, 1, -21, 2),
            (21, 100, 50.0, 1, 1, 1),
            (21, 101, 50.0, 1, 1, 1),
            (21, 102, 100.0, 2, 1, 1),
        ],
    );
    let drops = parse_creature_drops(&source).unwrap();
    assert_eq!(loot_probability(&drops[&1], 100), 0.9375);
    assert_eq!(loot_probability(&drops[&1], 101), 0.9375);
    assert_eq!(loot_probability(&drops[&1], 102), 0.0);
    assert_eq!(
        drops[&2]
            .iter()
            .filter(|drop| drop.item == 102)
            .map(|drop| drop.max_count)
            .sum::<u32>(),
        3
    );
    assert_eq!(loot_probability(&drops[&2], 100), 0.0);
}

#[test]
fn every_member_of_a_large_equal_group_can_drop_and_the_group_always_drops() {
    let members = (1..=631)
        .map(|item| (1, item, 0.0, 1, 1, 1))
        .collect::<Vec<_>>();
    let source = loot_source(&members, &[]);
    let drops = parse_creature_drops(&source).unwrap();
    let chances = (1..=631)
        .map(|item| loot_probability(&drops[&1], item))
        .collect::<Vec<_>>();
    assert!(chances
        .iter()
        .all(|&chance| (0.00149..=0.00161).contains(&chance)));
    assert!((chances.iter().sum::<f64>() - 1.0).abs() < 1e-12);
    assert_eq!(
        drops[&1].iter().filter(|drop| drop.chance_bp == 16).count(),
        535
    );
    assert_eq!(
        drops[&1].iter().filter(|drop| drop.chance_bp == 15).count(),
        96
    );
}

#[test]
fn a_gated_reference_splits_its_exact_share_among_equal_members() {
    let source = loot_source(
        &[(1, 0, 37.0, 0, -20, 1)],
        &[
            (20, 100, 10.0, 1, 1, 1),
            (20, 101, 0.0, 1, 1, 1),
            (20, 102, 0.0, 1, 1, 1),
            (20, 103, 0.0, 1, 1, 1),
        ],
    );
    let drops = parse_creature_drops(&source).unwrap();
    assert_eq!(
        drops[&1].iter().map(|drop| drop.chance_bp).sum::<u32>(),
        3700
    );
    assert!((loot_probability(&drops[&1], 100) - 0.037).abs() < 1e-12);
    assert!((loot_probability(&drops[&1], 103) - 0.111).abs() < 1e-12);
}

#[test]
fn a_negative_chance_reference_keeps_its_children_available_to_everyone() {
    let source = loot_source(&[(1, 0, -100.0, 0, -20, 1)], &[(20, 100, 100.0, 0, 1, 1)]);
    let drops = parse_creature_drops(&source).unwrap();
    assert_eq!(loot_probability(&drops[&1], 100), 1.0);
    assert!(drops[&1].iter().all(|drop| !drop.quest_only));
}

#[test]
fn a_repeated_reference_below_full_chance_is_refused() {
    let source = loot_source(&[(1, 0, 50.0, 0, -20, 2)], &[(20, 100, 100.0, 0, 1, 1)]);
    let error = parse_creature_drops(&source).unwrap_err().to_string();
    assert!(error.contains("repeats 2 times at 50%"), "{error}");
}

#[test]
fn an_item_row_keeps_its_count_range_and_a_reference_repeats_its_children() {
    let source = loot_source(
        &[
            (1, 100, 100.0, 0, 1, 3),
            (1, 101, 100.0, 0, 2, 2),
            (1, 0, 100.0, 0, -20, 2),
            (1, 102, 100.0, 0, 0, 3),
            (1, 103, 100.0, 0, 4, 3),
        ],
        &[(20, 104, 100.0, 0, 2, 5)],
    );
    let drops = parse_creature_drops(&source).unwrap();
    let range = |item, min_count, max_count| LootDrop {
        item,
        chance_bp: 10000,
        min_count,
        max_count,
        group_id: 0,
        quest_only: false,
        equal_chance: false,
        condition: 0,
    };
    assert_eq!(
        drops[&1],
        [
            range(100, 1, 3),
            range(101, 2, 2),
            range(104, 2, 5),
            range(104, 2, 5)
        ]
    );
}

#[test]
fn a_condition_stays_on_its_row_and_a_reference_passes_its_own_to_its_items() {
    let columns = &[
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
    let row = |entry, item, reference, condition| {
        vec![
            ("entry", N(entry)),
            ("item", N(item)),
            ("ChanceOrQuestChance", F(100.0)),
            ("groupid", N(0)),
            ("mincountOrRef", N(reference)),
            ("maxcount", N(1)),
            ("condition_id", N(condition)),
            ("patch_min", N(0)),
            ("patch_max", N(10)),
        ]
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
    let condition = |id, kind, event, flags| {
        condition_columns
            .iter()
            .zip([id, kind, event, 0, 0, 0, flags])
            .map(|((name, _), value)| (*name, N(value)))
            .collect::<Vec<_>>()
    };
    // 108 asks for Hallow's End (12), 109 for it not to run, and 7 for the Alliance (6). A
    // reference under 7 reads a Character, so the import leaves it out as vmangos does.
    let drops = [
        row(1, 20400, 1, 108),
        row(1, 4500, 1, 109),
        row(1, 100, 1, 7),
        row(1, 0, -20, 108),
        row(1, 0, -21, 7),
    ];
    let refs = [row(20, 101, 1, 0), row(21, 102, 1, 0)];
    let conditions = [
        condition(108, 12, 12, 0),
        condition(109, 12, 12, 1),
        condition(7, 6, 469, 0),
    ];
    let source = sqlite_fixture(&[
        FixtureTable {
            name: "forbidden_items",
            columns: &[
                ("entry", "INTEGER"),
                ("patch", "INTEGER"),
                ("after_or_before", "INTEGER"),
            ],
            key: &[],
            rows: &[],
        },
        FixtureTable {
            name: "conditions",
            columns: &condition_columns,
            key: &["condition_entry"],
            rows: &conditions.iter().map(Vec::as_slice).collect::<Vec<_>>(),
        },
        FixtureTable {
            name: "creature_loot_template",
            columns,
            key: &[],
            rows: &drops.iter().map(Vec::as_slice).collect::<Vec<_>>(),
        },
        FixtureTable {
            name: "reference_loot_template",
            columns,
            key: &[],
            rows: &refs.iter().map(Vec::as_slice).collect::<Vec<_>>(),
        },
    ])
    .unwrap();
    let drops = parse_creature_drops(&source).unwrap();
    let condition_of = |item| {
        drops[&1]
            .iter()
            .find(|drop| drop.item == item)
            .map(|drop| drop.condition)
    };
    assert_eq!(condition_of(20400), Some(108));
    assert_eq!(condition_of(4500), Some(109));
    assert_eq!(condition_of(100), Some(7));
    assert_eq!(condition_of(101), Some(108));
    assert_eq!(condition_of(102), None);
    let creature = drops[&1].iter().find(|drop| drop.item == 4500).unwrap();
    let row = creature.row(5, "creature_entry", 1);
    assert_eq!(row.get("condition_id"), Some(&Value::Int(109)));
    assert_eq!(row.get("event_entry"), None);
    assert_eq!(row.get("equal_chance"), Some(&Value::Bool(false)));
}

/// One load of every table the `loot` family builds, each with rows.
pub(crate) fn sample_loads() -> Vec<TableLoad> {
    let creatures = HashMap::from([(7, 10)]);
    loot_loads(
        build_loot_family_rows(&patched_loot_source(), &creatures, &creatures, &[10]).unwrap(),
    )
}

fn pickpocket(rows: u64) -> TableLoad {
    TableLoad::new(
        "loot",
        "game_pickpocket_loot",
        (1..=rows).map(|id| Row::new().with("id", id)).collect(),
    )
}

#[test]
fn kept_operator_pickpocket_rows_must_lie_above_the_imported_ids() {
    assert!(require_kept_pickpocket_ids_clear(&[pickpocket(3)], || Ok(vec![4, 90])).is_ok());

    let refusal =
        require_kept_pickpocket_ids_clear(&[pickpocket(3)], || Ok(vec![2, 90])).unwrap_err();

    assert!(
        refusal
            .to_string()
            .starts_with("loot reimport: kept pickpocket rows [2] name an Operator template"),
        "{refusal}"
    );
}

#[test]
fn a_source_pickpocket_row_that_names_an_operator_template_refuses_the_plan() {
    let creatures = HashMap::from([(5_200_500, 10)]);

    let refusal = build_loot_family_rows(&patched_loot_source(), &creatures, &HashMap::new(), &[])
        .err()
        .unwrap();

    assert!(
        refusal
            .to_string()
            .starts_with("pickpocketing_loot_template: creature 5200500 item"),
        "{refusal}"
    );
}

#[test]
fn sub_basis_point_drops_use_the_full_draw() {
    use lyracore_shared::loot_roll::independent_drop;
    let source = loot_source(&[(1, 100, 0.001, 0, 1, 1), (2, 101, 0.01, 0, 1, 1)], &[]);
    let drops = parse_creature_drops(&source).unwrap();
    let chance = drops[&1][0].chance_bp;
    assert!(independent_drop(chance, 42949));
    assert!(!independent_drop(chance, 42950));
    assert_eq!(drops[&2][0].chance_bp, 1);
    assert!(independent_drop(1, 10000));
}
