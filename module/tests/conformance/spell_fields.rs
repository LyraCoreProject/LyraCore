//! vmangos d9173eca SpellAuras.cpp field writes, checked on the native connection.
use super::buy_in_slot::{delivered_while, stage};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::*;
use lyracore_test_support::{poll_until, ReducerConnection, Standalone, POLL_TIMEOUT};

const SPELL: u32 = 5_091_711;

fn seed(shard: &Standalone, effects: &[(u8, u8, i32, i32)]) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &SPELL),
            ("name", &"Field check"),
            ("school_mask", &16),
            ("spell_level", &1),
            ("duration_ms", &600_000),
            ("visual_id", &1),
        ],
    );
    for (i, &(kind, parameter, value, source)) in effects.iter().enumerate() {
        let index = i as u8;
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(SPELL, index)),
                ("spell_id", &SPELL),
                ("effect_index", &index),
                ("kind", &kind),
                ("target", &T_SELF),
                ("base_points", &25),
                ("p_0_kind", &parameter),
                ("p_0", &value),
                ("p_1", &source),
            ],
        );
    }
}

fn expect(connection: &mut ReducerConnection, guid: u64, create: bool, fields: &[(u16, u32, u32)]) {
    let matches = |packets: &[(u16, Vec<u8>)]| {
        let mut seen = std::collections::BTreeMap::new();
        for (op, body) in packets {
            for update in super::properties::updates(*op, body).unwrap() {
                if update.guid == guid && matches!(update.kind, 2 | 3) == create {
                    seen.extend(update.fields);
                }
            }
        }
        fields
            .iter()
            .all(|&(key, mask, value)| seen.get(&key).is_some_and(|word| word & mask == value))
    };
    let initial = super::buy_in_slot::delivered(connection);
    let packets = delivered_while(connection, initial, |packets| !matches(packets));
    assert!(
        matches(&packets),
        "missing fields {fields:?} for {guid} (create={create})"
    );
}

fn change(shard: &Standalone, guid: u64, apply: bool) {
    shard.assert_call(
        if apply {
            "debug_force_cast"
        } else {
            "debug_shed_spell_auras"
        },
        &[&guid.to_string(), &SPELL.to_string()],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn direct_heal_logs_the_whole_roll_on_partial_and_full_overheal() {
    use lyracore_protocol::codec::write_packed_guid_u64;
    let (shard, mut connection, guid, _) = stage("spell-fields-overheal");
    seed(&shard, &[(E_HEAL, P_RAW, 0, 0)]);
    shard.assert_sql(&format!("UPDATE game_spell SET gcd_ms = 0, cast_flags = {CAST_FLAG_CANNOT_CRIT} WHERE spell_id = {SPELL}"));
    shard.assert_call(
        "debug_learn_spell",
        &[&guid.to_string(), &SPELL.to_string()],
    );
    let mut expected = Vec::new();
    write_packed_guid_u64(&mut expected, guid);
    write_packed_guid_u64(&mut expected, guid);
    expected.extend(SPELL.to_le_bytes());
    expected.extend(25u32.to_le_bytes());
    expected.push(0);
    for health in [60, 95, 100] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET health = {health}, max_health = 100 WHERE guid = {guid}"
        ));
        let mut cast = SPELL.to_le_bytes().to_vec();
        cast.extend(0u16.to_le_bytes());
        let packets = super::buy_in_slot::request(&mut connection, 0x12e, cast);
        let logs: Vec<_> = packets
            .iter()
            .filter(|p| p.0 == 336)
            .map(|p| &p.1)
            .collect();
        assert_eq!(logs, [&expected], "health {health}, packets {packets:?}");
        assert_eq!(
            shard.query_rows(&format!(
                "SELECT health FROM game_world_entity WHERE guid = {guid}"
            ))[0]["health"],
            (health + 25).min(100).to_string()
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn frost_stun_sets_and_clears_unit_flags_and_frozen_state() {
    let (shard, mut connection, guid, _) = stage("spell-fields-stun");
    seed(&shard, &[(A_CONTROL, P_MECHANIC, M_STUN, 12)]);
    change(&shard, guid, true);
    shard.assert_call("debug_advance_roll_batch", &["8"]);
    expect(
        &mut connection,
        guid,
        false,
        &[(46, 0x40000, 0x40000), (125, 8, 8)],
    );
    change(&shard, guid, false);
    expect(
        &mut connection,
        guid,
        false,
        &[(46, 0x40000, 0), (125, 8, 0)],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn invisibility_glow_survives_owner_create_and_clears_on_removal() {
    let (shard, mut connection, guid, _) = stage("spell-fields-glow");
    seed(&shard, &[(A_FLAG, P_FLAG, 0, 18)]);
    change(&shard, guid, true);
    expect(&mut connection, guid, false, &[(1260, 0x4000, 0x4000)]);
    drop(connection);
    assert!(poll_until(POLL_TIMEOUT, || shard
        .query_rows("SELECT * FROM game_native_player")
        .is_empty()));
    let mut connection = super::enter(&shard, guid);
    expect(&mut connection, guid, true, &[(1260, 0x4000, 0x4000)]);
    change(&shard, guid, false);
    expect(&mut connection, guid, false, &[(1260, 0x4000, 0)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn empathy_sets_and_clears_the_dynamic_special_info_bit() {
    let (shard, mut connection, guid, vendor) = stage("spell-fields-empathy");
    seed(&shard, &[(A_FLAG, P_FLAG, 0, 121)]);
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET target = {T_TARGET_ANY} WHERE spell_id = {SPELL}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell SET range_yd = 30 WHERE spell_id = {SPELL}"
    ));
    shard.assert_call(
        "debug_force_cast_at",
        &[&guid.to_string(), &SPELL.to_string(), &vendor.to_string()],
    );
    expect(
        &mut connection,
        vendor,
        false,
        &[
            (143, 16, 16),
            (134, 0, 0),
            (137, 0, 0),
            (155, 0, 0),
            (161, 0, 0),
        ],
    );
    change(&shard, vendor, false);
    expect(&mut connection, vendor, false, &[(143, 16, 0)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn scale_and_cast_speed_restore_the_model_and_cast_multiplier() {
    let (shard, mut connection, guid, _) = stage("spell-fields-factors");
    seed(
        &shard,
        &[
            (A_FLAG, P_FLAG, 0, 61),
            (A_MOD_SPEED, P_SPEED_KIND, i32::from(SPEED_CAST), 0),
        ],
    );
    change(&shard, guid, true);
    expect(
        &mut connection,
        guid,
        false,
        &[
            (4, u32::MAX, 1.25f32.to_bits()),
            (145, u32::MAX, 0.8f32.to_bits()),
        ],
    );
    change(&shard, guid, false);
    expect(
        &mut connection,
        guid,
        false,
        &[
            (4, u32::MAX, 1f32.to_bits()),
            (145, u32::MAX, 1f32.to_bits()),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn detect_magic_and_untrackable_change_separate_public_words() {
    let (shard, mut connection, guid, _) = stage("spell-fields-tracking");
    seed(
        &shard,
        &[(A_FLAG, P_FLAG, 0, 100), (A_FLAG, P_FLAG, 0, 120)],
    );
    change(&shard, guid, true);
    expect(
        &mut connection,
        guid,
        false,
        &[(46, 0x08000000, 0x08000000), (138, 0x04000000, 0x04000000)],
    );
    change(&shard, guid, false);
    expect(
        &mut connection,
        guid,
        false,
        &[(46, 0x08000000, 0), (138, 0x04000000, 0)],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn summoned_trap_create_carries_caster_level_and_owner() {
    let (shard, mut connection, guid, _) = stage("spell-fields-trap");
    let entry = 512713;
    shard.insert_row(
        "game_gameobject_template",
        &[("entry", &entry), ("type_id", &6), ("name", &"Trap")],
    );
    shard.insert_row(
        "game_gameobject_trap",
        &[("entry", &entry), ("spell_id", &SPELL)],
    );
    let query = (entry as u32, String::new(), vec![0i32; 24], 35u32);
    shard.assert_load_rows(
        "gameobjects",
        "game_gameobject_query",
        "insert",
        &spacetimedb::sats::bsatn::to_vec(&vec![query]).unwrap(),
    );
    seed(&shard, &[(E_PLACE_TRAP, P_GAMEOBJECT_ENTRY, entry, 0)]);
    let level = shard.query_rows(&format!(
        "SELECT level FROM game_world_entity WHERE guid = {guid}"
    ))[0]["level"]
        .parse::<u32>()
        .unwrap();
    change(&shard, guid, true);
    let trap = shard.query_rows(&format!(
        "SELECT go_guid FROM game_hunter_trap WHERE owner_guid = {guid}"
    ))[0]["go_guid"]
        .parse::<u64>()
        .unwrap();
    expect(
        &mut connection,
        trap,
        true,
        &[
            (20, u32::MAX, 35),
            (22, u32::MAX, level),
            (6, u32::MAX, guid as u32),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn disarming_a_flagged_hunters_trap_flags_the_rogue_without_combat() {
    use lyracore_shared::constants::unit_flags::{IN_COMBAT, PVP};
    let (shard, mut connection, guid, _) = stage("spell-fields-disarm");
    let at = &shard.query_rows(&format!(
        "SELECT map_id,x,y,z FROM game_world_entity WHERE guid = {guid}"
    ))[0];
    let hunter = 5094211u64;
    shard.assert_call(
        "debug_stage_meeting_stone_character",
        &[
            &hunter.to_string(),
            &hunter.to_string(),
            "3",
            "3",
            "20",
            &at["map_id"],
            &at["x"],
            &at["y"],
            &at["z"],
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {PVP} WHERE guid = {hunter}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = 0 WHERE guid = {guid}"
    ));
    let entry = 512713;
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &entry),
            ("type_id", &6),
            ("lock_id", &12),
            ("name", &"Trap"),
        ],
    );
    shard.insert_row(
        "game_gameobject_trap",
        &[("entry", &entry), ("spell_id", &SPELL)],
    );
    seed(&shard, &[(E_PLACE_TRAP, P_GAMEOBJECT_ENTRY, entry, 0)]);
    change(&shard, hunter, true);
    let traps = || {
        shard.query_rows(&format!(
            "SELECT go_guid FROM game_hunter_trap WHERE owner_guid = {hunter}"
        ))
    };
    let trap = traps()[0]["go_guid"].parse().unwrap();
    super::item_loot::teach_opening(&shard, guid, 1842, 12, 4, 0);
    let packets = super::item_loot::cast_opening(&mut connection, trap, 1842);
    let success = (0x130, lyracore_protocol::codec::build_cast_result_ok(1842));
    let packets = delivered_while(&mut connection, packets, |batch| !batch.contains(&success));
    assert!(packets.contains(&success), "{packets:?}");
    assert!(traps().is_empty(), "{packets:?}");
    let flags = shard.query_rows(&format!(
        "SELECT unit_flags FROM game_world_entity WHERE guid = {guid}"
    ))[0]["unit_flags"]
        .parse::<u32>()
        .unwrap();
    assert_eq!(flags & (PVP | IN_COMBAT), PVP);
}
