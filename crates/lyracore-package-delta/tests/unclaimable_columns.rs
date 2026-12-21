mod common;

use common::{
    artifact, creature_spawn_claim, effect_claim, gameobject_spawn_claim, spell_claim,
    spell_learn_claim, spell_proc_event_claim, REAL_CREATURE, REAL_CREATURE_SPAWN,
    REAL_GAMEOBJECT_SPAWN, REAL_MAP, REAL_SPELL, REAL_SPELL_LEARN,
};
use lyracore_package_delta::{DeltaError, PackageDelta, Table};

// Written out rather than read from `Table::unclaimable_columns`, so dropping an entry there fails.
const UNCLAIMABLE: &[(Table, &str)] = &[
    (Table::Spell, "max_duration_ms"),
    (Table::SpellEffect, "points_per_combo"),
    (Table::SpellLearn, "inactive"),
    (Table::SpellProcEvent, "effect_masks"),
    (Table::SpellProcEvent, "mask_0"),
    (Table::SpellProcEvent, "mask_1"),
    (Table::SpellProcEvent, "mask_2"),
    (Table::CreatureSpawn, "respawn_at"),
    (Table::CreatureSpawn, "despawn_at"),
    (Table::CreatureSpawn, "life_seq"),
    (Table::CreatureSpawn, "instance_id"),
    (Table::CreatureSpawn, "source_guid"),
    (Table::GameobjectSpawn, "created_at"),
    (Table::GameobjectSpawn, "respawn_at_micros"),
    (Table::GameobjectSpawn, "instance_id"),
    (Table::GameobjectSpawn, "grid_x"),
    (Table::GameobjectSpawn, "grid_y"),
    (Table::GameobjectSpawn, "cell"),
    (Table::GameobjectSpawn, "despawned"),
    (Table::GameobjectSpawn, "spawn_flags"),
];

fn update_claiming(table: Table, column: &str) -> String {
    let fields = format!(r#"{{"{column}":{{"type":"u32","value":1}}}}"#);
    let claim = match table {
        Table::Spell => spell_claim(REAL_SPELL, "update", &fields),
        Table::SpellEffect => effect_claim(REAL_SPELL, 0, "update", &fields),
        Table::SpellLearn => spell_learn_claim(REAL_SPELL_LEARN, "update", &fields),
        Table::SpellProcEvent => spell_proc_event_claim(REAL_SPELL, "update", &fields),
        Table::CreatureSpawn => creature_spawn_claim(
            REAL_MAP,
            REAL_CREATURE,
            REAL_CREATURE_SPAWN,
            "update",
            &fields,
        ),
        Table::GameobjectSpawn => {
            gameobject_spawn_claim(REAL_MAP, REAL_GAMEOBJECT_SPAWN, "update", &fields)
        }
        other => panic!("this test builds no claim on `{other}`"),
    };
    artifact("example.pkg", &claim)
}

#[test]
fn a_package_may_not_claim_a_column_its_table_excludes() {
    for &(table, column) in UNCLAIMABLE {
        let refusal = PackageDelta::parse(&update_claiming(table, column))
            .expect_err("an excluded column is refused");

        assert_eq!(
            refusal,
            DeltaError::UnknownField {
                table,
                field: column.to_owned()
            },
            "`{table}.{column}`"
        );
    }
}

#[test]
fn the_exclusion_lists_name_no_column_this_test_does_not() {
    for &table in Table::ALL {
        for column in table.unclaimable_columns() {
            assert!(
                UNCLAIMABLE.contains(&(table, column)),
                "`{table}.{column}` is excluded; add it to this test's list"
            );
        }
    }
}
