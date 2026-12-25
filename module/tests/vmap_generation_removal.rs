mod support;

use lyracore_shared::terrain::cell_key;
use lyracore_shared::vmap::{encode, encode_shared_corners, TriClass, VmapTri};
use support::{refused, Standalone};

const MAP: u32 = 0;
const WALL_CELL: u16 = 511;
const FIRST: u64 = 7_001;
const SECOND: u64 = 7_002;
const STAGING: u64 = 7_003;

const ROW_TABLES: [&str; 5] = [
    "game_vmap_generation_chunk",
    "game_vmap_generation_receipt",
    "game_vmap_indoor_cell",
    "game_vmap_nav_coverage",
    "game_vmap_nav_coverage_manifest",
];

struct Chunk {
    cell_x: u16,
    cell_y: u16,
    blob: Vec<u8>,
}

fn indoor_wall_at(x: f32, encode: fn(&[VmapTri]) -> Vec<u8>) -> Chunk {
    Chunk {
        cell_x: WALL_CELL,
        cell_y: WALL_CELL,
        blob: encode(&[VmapTri {
            verts: [[x, -10.0, -5.0], [x, 15.0, -5.0], [x, 10.0, 10.0]],
            class: TriClass::Wmo {
                group_id: 1,
                mogp_flags: 0,
            },
        }]),
    }
}

// 250 rows of about 20 KB hold more than one 4 MB removal batch.
fn distant_bulk() -> Vec<Chunk> {
    let blob = encode(&vec![
        VmapTri {
            verts: [
                [-4000.0, -4000.0, 0.0],
                [-3999.0, -4000.0, 0.0],
                [-4000.0, -3999.0, 0.0]
            ],
            class: TriClass::M2,
        };
        440
    ]);
    (0..25)
        .flat_map(|cell| {
            let blob = blob.clone();
            (0..10).map(move |_| Chunk {
                cell_x: 600 + cell / 5,
                cell_y: 600 + cell % 5,
                blob: blob.clone(),
            })
        })
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn stage(shard: &Standalone, generation_id: u64, chunks: &[Chunk], expected_chunks: usize) {
    let mut rows: Vec<(u64, u32, &[u8])> = Vec::new();
    let mut ordinals = std::collections::BTreeMap::<u64, u32>::new();
    for chunk in chunks {
        let key = cell_key(MAP, chunk.cell_x, chunk.cell_y);
        let ordinal = ordinals.entry(key).or_default();
        rows.push((key, *ordinal, &chunk.blob));
        *ordinal += 1;
    }
    rows.sort_by_key(|(key, ordinal, _)| (*key, *ordinal));
    let mut manifest = blake3::Hasher::new();
    manifest.update(b"lyracore-vmap-manifest-v1");
    for (key, ordinal, blob) in &rows {
        manifest.update(&key.to_le_bytes());
        manifest.update(&ordinal.to_le_bytes());
        manifest.update(&(blob.len() as u32).to_le_bytes());
        manifest.update(blob);
    }
    let bytes: usize = rows.iter().map(|(_, _, blob)| blob.len()).sum();
    let id = generation_id.to_string();
    shard.assert_call(
        "stage_vmap_generation",
        &[
            &id,
            &MAP.to_string(),
            &expected_chunks.to_string(),
            &bytes.to_string(),
            &manifest.finalize().to_hex(),
            "fixture-client",
            &format!("fixture-selection-{generation_id}"),
        ],
    );
    for batch in rows.chunks(5) {
        let packed: Vec<String> = batch
            .iter()
            .map(|(key, ordinal, blob)| {
                let (x, y) = ((key >> 16) as u16, *key as u16);
                format!("{ordinal},{MAP},{x},{y},{}", hex(blob))
            })
            .collect();
        shard.assert_call("append_vmap_generation_chunks", &[&id, &packed.join(";")]);
    }
}

fn import_generation(shard: &Standalone, generation_id: u64, chunks: &[Chunk]) {
    stage(shard, generation_id, chunks, chunks.len());
    let id = generation_id.to_string();
    shard.assert_call("verify_vmap_generation", &[&id]);
    let around_wall: Vec<String> = (WALL_CELL - 1..=WALL_CELL + 1)
        .flat_map(|x| {
            (WALL_CELL - 1..=WALL_CELL + 1)
                .map(move |y| format!(r#"{{"cell_x":{x},"cell_y":{y}}}"#))
        })
        .collect();
    shard.assert_call(
        "prepare_vmap_nav_coverage",
        &[&id, &format!("[{}]", around_wall.join(","))],
    );
    shard.assert_call("finalize_vmap_nav_coverage", &[&id]);
    shard.assert_call("activate_vmap_generation", &[&id]);
}

fn rows_of(shard: &Standalone, generation_id: u64) -> Vec<(&'static str, usize)> {
    ROW_TABLES
        .iter()
        .map(|table| {
            let rows = shard.query_rows(&format!(
                "SELECT COUNT(*) AS n FROM {table} WHERE generation_id = {generation_id}"
            ));
            (*table, rows[0]["n"].parse().unwrap())
        })
        .collect()
}

fn no_rows() -> Vec<(&'static str, usize)> {
    ROW_TABLES.map(|table| (table, 0)).to_vec()
}

fn generation_state(shard: &Standalone, generation_id: u64) -> Option<String> {
    shard
        .query_rows(&format!(
            "SELECT state FROM game_vmap_generation WHERE id = {generation_id}"
        ))
        .first()
        .map(|row| row["state"].clone())
}

fn ray_hit(shard: &Standalone) -> String {
    shard.assert_call("debug_vmap_ray", &["0", "8", "10", "1", "16", "10", "1"]);
    let logs = shard.module_logs(200);
    let logs = String::from_utf8_lossy(&logs.stdout);
    logs.lines()
        .rfind(|line| line.contains("vmap ray (8.0,10.0,1.0)"))
        .expect("the ray probe logs its hits")
        .to_owned()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn superseded_and_abandoned_generations_are_removed_in_bounded_calls() {
    let mut shard = Standalone::start("vmap-generation-removal");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    let first: Vec<Chunk> = std::iter::once(indoor_wall_at(10.0, encode))
        .chain(distant_bulk())
        .collect();
    let first_id = FIRST.to_string();

    import_generation(&shard, FIRST, &first);
    let first_rows = rows_of(&shard, FIRST);
    assert!(
        first_rows.iter().all(|(_, rows)| *rows > 0)
            && first_rows[3].1 >= 2,
        "the first generation must hold rows in every table and coverage beside its wall: {first_rows:?}"
    );
    refused(&shard, "discard_vmap_generation", &[&first_id], "active");
    refused(
        &shard,
        "remove_discarded_vmap_generation",
        &[&first_id],
        "not discarded",
    );

    import_generation(
        &shard,
        SECOND,
        &[indoor_wall_at(12.0, encode_shared_corners)],
    );
    let second_rows = rows_of(&shard, SECOND);
    assert!(second_rows.iter().all(|(_, rows)| *rows > 0));
    assert_eq!(generation_state(&shard, FIRST).as_deref(), Some("3"));
    shard.assert_call("remove_discarded_vmap_generation", &[&first_id]);
    assert_eq!(generation_state(&shard, FIRST).as_deref(), Some("3"));
    let left = rows_of(&shard, FIRST);
    assert!(
        left[0].1 > 0 && left[0].1 < first_rows[0].1,
        "one call removes part of the generation: {left:?}"
    );
    shard.assert_call("discard_vmap_generation", &[&first_id]);
    assert_eq!(generation_state(&shard, FIRST), None);
    assert_eq!(rows_of(&shard, FIRST), no_rows());
    assert_eq!(rows_of(&shard, SECOND), second_rows);
    shard.assert_call("discard_vmap_generation", &[&first_id]);
    shard.assert_call("remove_discarded_vmap_generation", &[&first_id]);
    let ray = ray_hit(&shard);
    assert!(
        ray.contains("collision=Some([12.0, 10.0, 1.0])"),
        "the ray must stop at the second generation's wall: {ray}"
    );

    import_generation(&shard, FIRST, &first);
    assert_eq!(generation_state(&shard, FIRST).as_deref(), Some("2"));
    let ray = ray_hit(&shard);
    assert!(
        ray.contains("collision=Some([10.0, 10.0, 1.0])"),
        "the restaged first generation answers again: {ray}"
    );
    shard.assert_call("remove_discarded_vmap_generation", &[&SECOND.to_string()]);
    assert_eq!(generation_state(&shard, SECOND), None);
    assert_eq!(rows_of(&shard, SECOND), no_rows());

    stage(
        &shard,
        STAGING,
        &[indoor_wall_at(14.0, encode_shared_corners)],
        2,
    );
    let staging_id = STAGING.to_string();
    refused(
        &shard,
        "remove_discarded_vmap_generation",
        &[&staging_id],
        "not discarded",
    );
    assert_eq!(generation_state(&shard, STAGING).as_deref(), Some("0"));
    shard.assert_call("discard_vmap_generation", &[&staging_id]);
    assert_eq!(generation_state(&shard, STAGING), None);
    assert_eq!(rows_of(&shard, STAGING), no_rows());
    assert!(shard
        .query_rows(
            "SELECT id, map_id, state, expected_bytes FROM game_vmap_generation WHERE state <> 2"
        )
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn indoor_checks_strip_outdoor_auras_and_restore_only_eligible_passives() {
    use lyracore_package_delta::fixture_ids::{FIXTURE_MOUNT_SPELL, RECRUITS_TUNIC};
    use lyracore_shared::spell::taxonomy::{A_INERT, SPELL_ATTR_PASSIVE, T_SELF};

    const OUTDOORS: u32 = 0x8000;
    const KNOWN: u32 = 5090920;
    const BONUS: u32 = 5090921;
    const ACTIVE: u32 = 5090922;
    const LEARNED_INSIDE: u32 = 5090923;
    let shard = outdoor_fixture("outdoor-auras");
    let visit = |x| shard.assert_call("debug_teleport", &["1", "0", x, "5", "1", "0"]);
    visit("25");
    for spell in [KNOWN, BONUS, ACTIVE, LEARNED_INSIDE] {
        let attributes = if spell == ACTIVE {
            OUTDOORS
        } else {
            OUTDOORS | SPELL_ATTR_PASSIVE
        };
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &"Outdoor fixture"),
                ("duration_ms", &600000u32),
                ("school_mask", &1u8),
                ("attributes", &attributes),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &(u64::from(spell) << 2)),
                ("spell_id", &spell),
                ("kind", &A_INERT),
                ("base_points", &19),
                ("target", &T_SELF),
            ],
        );
    }
    shard.insert_row(
        "game_item_set_item",
        &[("entry", &RECRUITS_TUNIC), ("set_id", &528u32)],
    );
    shard.insert_row(
        "game_item_set_bonus",
        &[
            ("id", &4226u32),
            ("set_id", &528u32),
            ("spell_id", &BONUS),
            ("item_count", &1u8),
        ],
    );
    shard.assert_call("debug_grant_item", &["1", &RECRUITS_TUNIC.to_string(), "1"]);
    shard.assert_call("debug_equip_item", &["1", "23"]);
    shard.assert_call("debug_learn_spell", &["1", &KNOWN.to_string()]);
    shard.assert_call("debug_learn_spell", &["1", &ACTIVE.to_string()]);
    shard.assert_call("debug_force_cast", &["1", &ACTIVE.to_string()]);
    let held = || {
        let mut spells: Vec<u32> = shard
            .query_rows("SELECT spell_id FROM game_aura WHERE target_guid = 1")
            .iter()
            .map(|row| support::number(row, "spell_id"))
            .filter(|id| (KNOWN..=LEARNED_INSIDE).contains(id))
            .collect();
        spells.sort_unstable();
        spells
    };
    assert_eq!(held(), [KNOWN, BONUS, ACTIVE]);
    visit("5");
    assert!(held().is_empty());
    shard.assert_call("debug_learn_spell", &["1", &LEARNED_INSIDE.to_string()]);
    assert!(held().is_empty());
    visit("25");
    assert_eq!(held(), [KNOWN, BONUS, LEARNED_INSIDE]);
    visit("26");
    assert_eq!(held(), [KNOWN, BONUS, LEARNED_INSIDE]);
    shard.assert_sql("UPDATE game_account SET gm_level = 1 WHERE username = 'TEST'");
    visit("5");
    assert_eq!(held(), [KNOWN, BONUS, LEARNED_INSIDE]);
    let horse = FIXTURE_MOUNT_SPELL.to_string();
    shard.assert_call("debug_force_cast", &["1", &horse]);
    let mounted = || {
        let rows =
            shard.query_rows("SELECT mount_display_id FROM game_world_entity WHERE guid = 1");
        support::number::<u32>(&rows[0], "mount_display_id") != 0
    };
    assert!(mounted());
    shard.assert_sql("UPDATE game_account SET gm_level = 0 WHERE username = 'TEST'");
    visit("6");
    assert!(!mounted());
    assert!(!shard
        .call("debug_force_cast", &["1", &horse])
        .status
        .success());
    shard.assert_call("debug_unequip_item", &["1", "4"]);
    visit("25");
    assert_eq!(held(), [KNOWN, LEARNED_INSIDE]);
}

fn outdoor_fixture(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_sql("UPDATE game_account SET gm_level = 0 WHERE username = 'TEST'");
    shard.assert_sql("DELETE FROM game_item_instance WHERE owner_guid = 1");
    let floor = Chunk {
        cell_x: WALL_CELL,
        cell_y: WALL_CELL,
        blob: encode(&[VmapTri {
            verts: [[1.0, 1.0, 0.0], [20.0, 1.0, 0.0], [1.0, 20.0, 0.0]],
            class: TriClass::Wmo {
                group_id: 1,
                mogp_flags: 0,
            },
        }]),
    };
    import_generation(&shard, FIRST, &[floor]);
    refused(&shard, "set_vmap_enabled", &["true"], "approve the initial");
    refused(
        &shard,
        "approve_initial_vmap_import",
        &[&format!("[{SECOND}]")],
        "complete active",
    );
    shard.assert_call("approve_initial_vmap_import", &[&format!("[{FIRST}]")]);
    shard
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn moving_indoors_in_the_same_clock_bucket_dismounts_the_rider() {
    use lyracore_package_delta::fixture_ids::FIXTURE_MOUNT_SPELL;
    let shard = outdoor_fixture("quick-indoor-move");
    let heartbeat = lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT.to_string();
    let step = |x, time| {
        shard.assert_call(
            "gw_movement_update",
            &[&support::actor(1), &heartbeat, "[]", x, "5", "1", "0", time],
        )
    };
    step("25", "1000");
    shard.assert_call("debug_force_cast", &["1", &FIXTURE_MOUNT_SPELL.to_string()]);
    let display = || {
        support::number::<u32>(
            &shard.query_rows("SELECT mount_display_id FROM game_world_entity WHERE guid = 1")[0],
            "mount_display_id",
        )
    };
    assert_ne!(display(), 0);
    step("5", "1050");
    assert_eq!(display(), 0);
}
