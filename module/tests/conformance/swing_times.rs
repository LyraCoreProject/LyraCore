use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, TEST_WOLF_ENTRY};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_protocol::codec::values_mask::parse_values_updates;
use lyracore_shared::spell::taxonomy::{A_MOD_SPEED, P_SPEED_KIND, SPEED_SWING, T_SELF};
use lyracore_test_support::{NativeAudience, ReducerConnection, Standalone};

use super::{enter, fixture};

const BASE_ATTACK_TIME: u16 = 126;
const OFF_HAND_ATTACK_TIME: u16 = 127;
const HASTE: u32 = 5_090_440;
const SLOW: u32 = 5_090_441;
const BLADE_DELAY_MS: u32 = 3700;
const UNARMED_OFF_HAND_MS: u32 = 2000;

fn stage(name: &str) -> (Standalone, u64, ReducerConnection) {
    let (shard, subject, _) = fixture(name);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_sql(&format!(
        "UPDATE game_character SET x = 0, y = 0, z = 0 WHERE guid = {subject}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET delay_ms = {BLADE_DELAY_MS} WHERE entry = {FIXTURE_BLADE}"
    ));
    let connection = enter(&shard, subject);
    (shard, subject, connection)
}

fn swing_spell(shard: &Standalone, spell_id: u32, percent: i32) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &format!("Swing speed fixture {spell_id}")),
            ("school_mask", &1),
            ("range_yd", &30),
            ("duration_ms", &600_000),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell_id, 0)),
            ("spell_id", &spell_id),
            ("kind", &A_MOD_SPEED),
            ("base_points", &percent),
            ("target", &T_SELF),
            ("p_0", &SPEED_SWING),
            ("p_0_kind", &P_SPEED_KIND),
        ],
    );
}

/// The attack time fields of the VALUES `action` sends to viewers of `unit`, by field index.
fn swing_fields_after(
    connection: &mut ReducerConnection,
    unit: u64,
    action: impl FnOnce(),
) -> BTreeMap<u16, u32> {
    connection.drain_packets();
    action();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let mut sent = BTreeMap::new();
        for packet in connection.wait_for_packets(Duration::from_secs(1)).unwrap() {
            if !matches!(packet.audience, NativeAudience::Aoi { .. }) || packet.opcode != Some(169)
            {
                continue;
            }
            for update in parse_values_updates(&packet.body) {
                if update.guid == unit {
                    sent.extend(update.fields.into_iter().filter(|(index, _)| {
                        matches!(*index, BASE_ATTACK_TIME | OFF_HAND_ATTACK_TIME)
                    }));
                }
            }
        }
        if !sent.is_empty() {
            return sent;
        }
    }
    panic!("no attack time VALUES reached the viewers of {unit}");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_weapon_swap_sends_the_new_attack_times_to_viewers() {
    let (shard, subject, mut own) = stage("swing-time-weapon-swap");
    let subject_arg = subject.to_string();
    let blade = FIXTURE_BLADE.to_string();

    // vmangos Player::_ApplyItemBonuses sets the hand's attack time to the weapon's delay.
    let main_hand = swing_fields_after(&mut own, subject, || {
        shard.assert_call("debug_equip_weapon", &[&subject_arg, &blade]);
    });
    assert_eq!(
        main_hand,
        BTreeMap::from([(BASE_ATTACK_TIME, BLADE_DELAY_MS)])
    );

    let off_hand = swing_fields_after(&mut own, subject, || {
        shard.assert_call("debug_equip_offhand", &[&subject_arg, &blade]);
    });
    assert_eq!(
        off_hand,
        BTreeMap::from([(OFF_HAND_ATTACK_TIME, BLADE_DELAY_MS)])
    );

    // The removed weapon's hand returns to BASE_ATTACK_TIME.
    let unarmed = swing_fields_after(&mut own, subject, || {
        shard.assert_call("debug_unequip_item", &[&subject_arg, "16"]);
    });
    assert_eq!(
        unarmed,
        BTreeMap::from([(OFF_HAND_ATTACK_TIME, UNARMED_OFF_HAND_MS)])
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_haste_aura_changes_the_attack_times_viewers_see_and_its_end_restores_them() {
    let (shard, subject, mut own) = stage("swing-time-haste");
    let subject_arg = subject.to_string();
    let armed = swing_fields_after(&mut own, subject, || {
        shard.assert_call(
            "debug_equip_weapon",
            &[&subject_arg, &FIXTURE_BLADE.to_string()],
        );
    });
    assert_eq!(armed, BTreeMap::from([(BASE_ATTACK_TIME, BLADE_DELAY_MS)]));
    swing_spell(&shard, HASTE, 30);

    // vmangos Unit::ApplyAttackTimePercentMod divides the field by 1.30: 3700 -> 2846, 2000 -> 1538.
    let hasted = swing_fields_after(&mut own, subject, || {
        shard.assert_call("debug_force_cast", &[&subject_arg, &HASTE.to_string()]);
    });
    assert_eq!(
        hasted,
        BTreeMap::from([(BASE_ATTACK_TIME, 2846), (OFF_HAND_ATTACK_TIME, 1538)])
    );

    let restored = swing_fields_after(&mut own, subject, || {
        shard.assert_call(
            "debug_shed_spell_auras",
            &[&subject_arg, &HASTE.to_string()],
        );
    });
    assert_eq!(
        restored,
        BTreeMap::from([
            (BASE_ATTACK_TIME, BLADE_DELAY_MS),
            (OFF_HAND_ATTACK_TIME, UNARMED_OFF_HAND_MS)
        ])
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creatures_attack_speed_slow_reaches_viewers_and_its_end_restores_it() {
    let (shard, subject, mut own) = stage("swing-time-creature-slow");
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&subject.to_string(), &TEST_WOLF_ENTRY.to_string(), "3"],
    );
    let wolf: u64 = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND x = 3"
    ))[0]["guid"]
        .parse()
        .unwrap();
    swing_spell(&shard, SLOW, -10);

    // vmangos Unit::ApplyAttackTimePercentMod: a 10% slow multiplies 2000 by 1.10 to 2200 on both hands.
    let slowed = swing_fields_after(&mut own, wolf, || {
        shard.assert_call("debug_force_cast", &[&wolf.to_string(), &SLOW.to_string()]);
    });
    assert_eq!(
        slowed,
        BTreeMap::from([(BASE_ATTACK_TIME, 2200), (OFF_HAND_ATTACK_TIME, 2200)])
    );

    let restored = swing_fields_after(&mut own, wolf, || {
        shard.assert_call(
            "debug_shed_spell_auras",
            &[&wolf.to_string(), &SLOW.to_string()],
        );
    });
    assert_eq!(
        restored,
        BTreeMap::from([(BASE_ATTACK_TIME, 2000), (OFF_HAND_ATTACK_TIME, 2000)])
    );
}
