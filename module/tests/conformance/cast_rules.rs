use super::buy_in_slot::{request, stage};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{A_FLAG, P_FLAG, T_SELF};

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn preparation_strength_and_location_refusals_precede_launch_and_leave_the_first_cast_intact() {
    let (shard, mut connection, guid, _) = stage("native-prepare-rules");
    let [weak, strong, area, bg, timed] =
        [5_414_001u32, 5_414_002, 5_414_003, 5_414_004, 5_414_005];
    for id in [weak, strong, area, bg, timed] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &format!("Cast rule {id}")),
                ("spell_level", &1),
                ("attributes_ex_3", &if id == bg { 0x800u32 } else { 0 }),
                ("cast_time_ms", &if id == timed { 5000u32 } else { 0 }),
                ("duration_ms", &60000u32),
                ("visual_id", &1),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(id, 0)),
                ("spell_id", &id),
                ("kind", &A_FLAG),
                ("target", &T_SELF),
                ("p_0_kind", &P_FLAG),
                ("p_1", &17),
            ],
        );
        shard.assert_call("debug_learn_spell", &[&guid.to_string(), &id.to_string()]);
    }
    shard.insert_row(
        "game_spell_area",
        &[("id", &5414001u64), ("spell_id", &area), ("area_id", &3358)],
    );
    shard.insert_row(
        "game_spell_group_rule",
        &[("group_id", &weak), ("rule", &3)],
    );
    for (id, power) in [(weak, 1), (strong, 2)] {
        shard.insert_row(
            "game_spell_group",
            &[
                ("group_id", &weak),
                ("spell_id", &id),
                ("power_rank", &power),
            ],
        );
    }
    let mut cast = |id: u32| {
        let mut body = id.to_le_bytes().to_vec();
        body.extend([0, 0]);
        request(&mut connection, 0x12e, body)
    };
    let refused = |id, reason| {
        [(
            0x130,
            lyracore_protocol::codec::build_cast_result_failed(id, reason),
        )]
    };
    assert!(cast(strong).iter().any(|p| p.0 == 0x132));
    assert_eq!(cast(weak), refused(weak, 7));
    assert_eq!(
        cast(area),
        [(
            0x130,
            lyracore_protocol::codec::build_cast_requires_area(area, 3358)
        )]
    );
    assert_eq!(cast(bg), refused(bg, 135));
    assert!(cast(timed).iter().any(|p| p.0 == 0x131));
    assert_eq!(cast(weak), refused(weak, 97));
    let pending = shard.query_rows(&format!(
        "SELECT spell_id FROM game_pending_cast WHERE caster_guid = {guid}"
    ));
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0]["spell_id"], timed.to_string());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_rooted_charge_is_refused_before_start_and_never_moves_the_player() {
    use lyracore_shared::spell::taxonomy::{A_CONTROL, E_CHARGE, M_ROOT, T_TARGET_ANY};
    let (shard, mut connection, guid, vendor) = stage("charge-rooted");
    let id = 5414010u32;
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &id),
            ("name", &"Charge fixture"),
            ("range_yd", &30),
            ("cast_time_ms", &1000),
            ("visual_id", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(id, 0)),
            ("spell_id", &id),
            ("kind", &E_CHARGE),
            ("target", &T_TARGET_ANY),
        ],
    );
    shard.assert_call("debug_learn_spell", &[&guid.to_string(), &id.to_string()]);
    shard.assert_call(
        "debug_fill_aura_slots",
        &[&guid.to_string(), &guid.to_string(), "false", "1"],
    );
    shard.assert_sql(&format!("UPDATE game_aura SET eff_kind = {A_CONTROL}, eff_p0 = {M_ROOT} WHERE target_guid = {guid} AND spell_id = 9000000"));
    let location = || {
        shard.query_rows(&format!(
            "SELECT x,y,z,power FROM game_world_entity WHERE guid = {guid}"
        ))
    };
    let before = location();
    let mut body = id.to_le_bytes().to_vec();
    body.extend(2u16.to_le_bytes());
    lyracore_protocol::codec::values::write_packed_guid_u64(&mut body, vendor);
    let packets = request(&mut connection, 0x12e, body);
    assert_eq!(
        packets,
        [(
            0x130,
            lyracore_protocol::codec::build_cast_result_failed(id, 95)
        )]
    );
    assert_eq!(location(), before);
    assert!(shard
        .query_rows(&format!(
            "SELECT spell_id FROM game_pending_cast WHERE caster_guid = {guid}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn target_masks_and_focus_report_the_first_missing_requirement() {
    let (shard, mut connection, guid, _) = stage("focus-target");
    let id = 5414020u32;
    let focus = 8123u32;
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &id),
            ("name", &"Focus fixture"),
            ("allowed_targets", &2u32),
            ("required_targets", &2u32),
            ("spell_focus", &focus),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(id, 0)),
            ("spell_id", &id),
            ("kind", &A_FLAG),
            ("target", &T_SELF),
            ("p_0_kind", &P_FLAG),
            ("p_1", &17),
        ],
    );
    shard.assert_call("debug_learn_spell", &[&guid.to_string(), &id.to_string()]);
    let mut body = id.to_le_bytes().to_vec();
    body.extend(0u16.to_le_bytes());
    assert_eq!(
        request(&mut connection, 0x12e, body),
        [(
            0x130,
            lyracore_protocol::codec::build_cast_result_failed(id, 10)
        )]
    );
    let mut body = id.to_le_bytes().to_vec();
    body.extend(2u16.to_le_bytes());
    lyracore_protocol::codec::values::write_packed_guid_u64(&mut body, guid);
    let mut expected = lyracore_protocol::codec::build_cast_result_failed(id, 94);
    expected.extend(focus.to_le_bytes());
    assert_eq!(request(&mut connection, 0x12e, body), [(0x130, expected)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn family_and_aura_target_refusals_leave_no_launch_or_aura() {
    use lyracore_shared::spell::taxonomy::admission::*;
    let (shard, mut connection, guid, _) = stage("admission-family");
    for (id, flags, reason) in [
        (5414030u32, FIRE_SHIELD, 10u8),
        (5414031, ARCANE_MISSILES, 10),
        (5414032, NEEDS_UNIT | RANGED_BONUS, 0x6b),
        (5414033, MANA_LEECH | NEEDS_UNIT, 10),
        (20271, 0, 18), // Judgement without a seal
    ] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &"Admission fixture"),
                ("admission_flags", &flags),
                ("caster_aura_state", &if id == 20271 { 5u32 } else { 0 }),
                ("duration_ms", &60000u32),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(id, 0)),
                ("spell_id", &id),
                ("kind", &A_FLAG),
                ("target", &T_SELF),
                ("p_0_kind", &P_FLAG),
                ("p_1", &17),
            ],
        );
        shard.assert_call("debug_learn_spell", &[&guid.to_string(), &id.to_string()]);
        let mut body = id.to_le_bytes().to_vec();
        body.extend(2u16.to_le_bytes());
        lyracore_protocol::codec::write_packed_guid_u64(&mut body, guid);
        assert_eq!(
            request(&mut connection, 0x12e, body),
            [(
                304,
                lyracore_protocol::codec::build_cast_result_failed(id, reason)
            )]
        );
        assert!(shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = {id}"
            ))
            .is_empty());
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_expired_channel_resets_after_one_second_unless_recast() {
    use super::buy_in_slot::delivered;
    use lyracore_shared::spell::taxonomy::{A_MOD_HEALTH_REGEN_PCT, CAST_FLAG_CHANNELED};
    let (shard, mut connection, guid, _) = stage("channel-reset");
    let spell = 5414040u32;
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &"Channel reset"),
            ("duration_ms", &2000u32),
            ("cast_flags", &CAST_FLAG_CHANNELED),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell, 0)),
            ("spell_id", &spell),
            ("kind", &A_MOD_HEALTH_REGEN_PCT),
            ("target", &T_SELF),
            ("period_ms", &1000),
        ],
    );
    let cast = || shard.assert_call("debug_force_cast", &[&guid.to_string(), &spell.to_string()]);
    let advance = |connection: &mut lyracore_test_support::ReducerConnection, ms: u32| {
        assert_eq!(ms % 50, 0);
        for _ in 0..ms / 50 {
            connection
                .call("debug_advance_virtual_clock", serde_json::json!([50_000]))
                .unwrap();
        }
    };
    let zero = (0x13a, vec![0; 4]);
    cast();
    advance(&mut connection, 2900);
    assert!(!delivered(&mut connection).contains(&zero));
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT spell_id FROM game_native_channel_reset WHERE character_guid = {guid}"
            ))
            .len(),
        1
    );
    cast();
    advance(&mut connection, 100);
    assert!(!delivered(&mut connection).contains(&zero));
    advance(&mut connection, 2800);
    assert!(!delivered(&mut connection).contains(&zero));
    advance(&mut connection, 100);
    let packets = super::buy_in_slot::delivered_until(&mut connection, &zero);
    assert_eq!(packets.iter().filter(|p| **p == zero).count(), 1);
}

// Overlapping category while an event spell is on hold. The client knows
// category 71 under a different spell and needs both events in that order.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn releasing_a_held_spell_announces_the_original_category_owner_first() {
    use super::buy_in_slot::{delivered, delivered_while};
    let (shard, mut connection, guid, _) = stage("category-owner");
    let spell = 5414050u32;
    let owner = 5414051u32;
    for (id, attributes, category) in [(owner, 0u32, 72u32), (spell, 0x02000000, 71)] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &"Held spell"),
                ("visual_id", &1u32),
                ("duration_ms", &60000u32),
                ("attributes", &attributes),
                ("category", &category),
                ("category_cooldown_ms", &6000u32),
                ("cooldown_ms", &2000u32),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(id, 0)),
                ("spell_id", &id),
                ("kind", &A_FLAG),
                ("target", &T_SELF),
                ("p_0_kind", &P_FLAG),
                ("p_1", &17),
            ],
        );
        shard.assert_call("debug_learn_spell", &[&guid.to_string(), &id.to_string()]);
        let mut body = id.to_le_bytes().to_vec();
        body.extend([0, 0]);
        let packets = request(&mut connection, 0x12e, body);
        assert!(packets.iter().any(|p| p.0 == 306), "{packets:?}");
    }
    // Stage an overlapping category without bypassing the caster’s individual timers.
    shard.assert_sql(&format!("UPDATE game_spell_cd SET category = 0, category_ready_micros = 0 WHERE caster_guid = {guid} AND spell_id = {spell}"));
    shard.assert_sql(&format!(
        "UPDATE game_spell_cd SET category = 71 WHERE caster_guid = {guid} AND spell_id = {owner}"
    ));
    shard.assert_call(
        "debug_shed_spell_auras",
        &[&guid.to_string(), &spell.to_string()],
    );
    let packets = delivered(&mut connection);
    let packets = delivered_while(&mut connection, packets, |p| {
        p.iter().filter(|p| p.0 == 0x135).count() < 2
    });
    let events: Vec<_> = packets
        .iter()
        .filter(|p| p.0 == 0x135)
        .map(|p| u32::from_le_bytes(p.1[..4].try_into().unwrap()))
        .collect();
    assert_eq!(events, [owner, spell]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn stoneclaw_names_the_summon_point_and_pulses_on_the_first_update() {
    use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
    use lyracore_shared::spell::taxonomy::{
        A_MOD_STAT, E_SUMMON_TOTEM, E_TRIGGER, P_ENTRY, TOTEM_TYPE,
    };
    let (shard, mut connection, guid, _) = stage("stoneclaw-first-pulse");
    shard.assert_sql(&format!("UPDATE game_creature_template SET creature_type = {TOTEM_TYPE}, totem_spell_id = 6397 WHERE entry = {TEST_WOLF_ENTRY}"));
    // Use a visible marker for the pulse so no enemy hit roll can hide its timing.
    for (id, kind) in [
        (6390u32, E_SUMMON_TOTEM),
        (6397, E_TRIGGER),
        (6393, A_MOD_STAT),
    ] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &"Stoneclaw fixture"),
                ("school_mask", &8),
                ("duration_ms", &15000),
                ("max_duration_ms", &15000),
                ("first_unit_target", &if id == 6390 { 41 } else { 1 }),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(id, 0)),
                ("spell_id", &id),
                ("kind", &kind),
                ("target", &T_SELF),
                ("base_points", &5),
                ("die_sides", &1),
                ("p_0", &if id == 6390 { TEST_WOLF_ENTRY } else { 0 }),
                ("p_0_kind", &if id == 6390 { P_ENTRY } else { 0 }),
                ("period_ms", &if id == 6397 { 2000 } else { 0 }),
                ("trigger_spell", &if id == 6397 { 6393 } else { 0 }),
            ],
        );
    }
    shard.assert_call("debug_learn_spell", &[&guid.to_string(), "6390"]);
    let at = &shard.query_rows(&format!(
        "SELECT x,y,z FROM game_world_entity WHERE guid = {guid}"
    ))[0];
    let mut target = 64u16.to_le_bytes().to_vec();
    for axis in ["x", "y", "z"] {
        let value = at[axis].parse::<f32>().unwrap();
        // No map geometry or display metadata in this fixture. The collision path
        // ends one default collision height above the caster.
        target.extend((if axis == "z" { value + 2.0 } else { value }).to_le_bytes());
    }
    let mut body = 6390u32.to_le_bytes().to_vec();
    body.extend(0u16.to_le_bytes());
    let packets = request(&mut connection, 0x12e, body);
    assert!(
        packets
            .iter()
            .any(|(op, b)| *op == 306 && b.ends_with(&target)),
        "{packets:?}"
    );
    assert!(
        !packets.iter().any(|p| p.0 == 377),
        "totems have no charm bar: {packets:?}"
    );
    let spawn = packets.iter().position(|p| p.0 == 532).unwrap();
    let execute = packets.iter().position(|p| p.0 == 588).unwrap();
    assert!(spawn < execute, "{packets:?}");
    shard.assert_call("debug_advance_roll_batch", &["2"]);
    let totems=shard.query_rows(&format!("SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND owner_guid = {guid}"));
    assert_eq!(totems.len(), 1);
    let totem = &totems[0]["guid"];
    assert_eq!(shard.query_rows(&format!("SELECT id FROM game_aura WHERE spell_id = 6393 AND caster_guid = {totem} AND target_guid = {totem}")).len(),1);
    shard.assert_call("debug_kill_creature", &[&guid.to_string(), totem]);
    let death = super::buy_in_slot::delivered_while(&mut connection, Vec::new(), |p| {
        !p.iter().any(|p| p.0 == 533)
    });
    let animations: Vec<_> = death
        .iter()
        .filter(|p| p.0 == 533)
        .map(|p| p.1.as_slice())
        .collect();
    assert_eq!(
        animations,
        [totem.parse::<u64>().unwrap().to_le_bytes().as_slice()],
        "{death:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn missing_equipment_reports_the_class_and_subclass_for_each_hand() {
    let (shard, mut connection, guid, _) = stage("cast-equipment-arguments");
    let subclass = 1u32 << 18; // Crossbows
    for (flags, code) in [(0u32, 0x19u8), (0x400, 0x1a), (0x0100_0000, 0x1b)] {
        let id = 5_414_100u32 + u32::from(code);
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &"Required equipment"),
                ("attributes_ex_3", &flags),
                ("equipped_item_class", &2),
                ("equipped_item_subclass_mask", &subclass),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(id, 0)),
                ("spell_id", &id),
                ("kind", &A_FLAG),
                ("target", &T_SELF),
                ("p_0_kind", &P_FLAG),
                ("p_1", &17),
            ],
        );
        shard.assert_call("debug_learn_spell", &[&guid.to_string(), &id.to_string()]);
        let mut cast = id.to_le_bytes().to_vec();
        cast.extend(0u16.to_le_bytes());
        let mut expected = lyracore_protocol::codec::build_cast_result_failed(id, code);
        expected.extend(2u32.to_le_bytes());
        expected.extend(subclass.to_le_bytes());
        assert_eq!(request(&mut connection, 0x12e, cast), [(0x130, expected)]);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn egg_nog_plays_one_food_visual_per_holder_effect_each_heartbeat() {
    use lyracore_shared::spell::taxonomy::{A_MOD_REGEN, A_PERIODIC_TRIGGER};
    let (shard, mut connection, guid, _) = stage("egg-nog-heartbeat");
    let spell = 21149u32;
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &"Egg Nog"),
            ("duration_ms", &24000),
            ("max_duration_ms", &24000),
            ("aura_interrupt", &8192),
            ("school_mask", &1),
        ],
    );
    for (index, kind, period, child) in [
        (0u8, A_MOD_REGEN, 5000, 0),
        (1, A_PERIODIC_TRIGGER, 10000, 19705),
    ] {
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, index)),
                ("spell_id", &spell),
                ("effect_index", &index),
                ("kind", &kind),
                ("target", &T_SELF),
                ("base_points", &17),
                ("period_ms", &period),
                ("trigger_spell", &child),
            ],
        );
    }
    shard.assert_call("debug_learn_spell", &[&guid.to_string(), "21149"]);
    let mut body = spell.to_le_bytes().to_vec();
    body.extend(0u16.to_le_bytes());
    let packets = request(&mut connection, 0x12e, body);
    assert!(packets.iter().any(|p| p.0 == 306), "{packets:?}");
    let mut visual = guid.to_le_bytes().to_vec();
    visual.extend(406u32.to_le_bytes());
    for _ in 0..2 {
        shard.assert_call("debug_advance_roll_batch", &["104"]);
        let packets = super::buy_in_slot::delivered_while(&mut connection, Vec::new(), |p| {
            p.iter().filter(|p| p.0 == 499).count() < 2
        });
        let kits: Vec<_> = packets
            .iter()
            .filter(|p| p.0 == 499)
            .map(|p| &p.1)
            .collect();
        assert_eq!(kits, [&visual, &visual], "{packets:?}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn intimidating_shout_names_the_source_and_fears_the_primary_before_the_next_batch() {
    use super::strike_collector::cast_request;
    use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
    use lyracore_shared::spell::taxonomy::{
        A_CONTROL, CAST_FLAG_ALWAYS_HIT, E_TRIGGER, M_FEAR, P_MECHANIC, T_AREA_ENEMY_AT_CASTER,
        T_TARGET_ENEMY,
    };
    let (shard, mut connection, guid, _) = stage("intimidating-shout");
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&guid.to_string(), &TEST_WOLF_ENTRY.to_string(), "2.0"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .map(|r| r["guid"].parse::<u64>().unwrap())
        .max()
        .unwrap();
    for spell in [5246u32, 20511] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &"Intimidating Shout"),
                ("first_unit_target", &6u32),
                ("school_mask", &1),
                ("is_negative", &true),
                ("visual_id", &1),
                ("duration_ms", &8000),
                ("max_duration_ms", &8000),
                ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
            ],
        );
    }
    shard.insert_row(
        "game_creature_ai_spell_metadata",
        &[
            ("spell_id", &5246),
            ("exclude_caster", &false),
            ("aura_2", &7),
            ("later_source", &true),
            ("effect_delay", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(5246, 0)),
            ("spell_id", &5246),
            ("kind", &E_TRIGGER),
            ("target", &T_TARGET_ENEMY),
            ("trigger_spell", &20511),
        ],
    );
    for (spell, index, target) in [
        (5246u32, 1u8, T_AREA_ENEMY_AT_CASTER),
        (20511, 0, T_TARGET_ENEMY),
    ] {
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, index)),
                ("spell_id", &spell),
                ("effect_index", &index),
                ("kind", &A_CONTROL),
                ("target", &target),
                ("radius_yd", &8.0f32),
                ("p_0_kind", &P_MECHANIC),
                ("p_0", &M_FEAR),
                ("p_1", &7),
            ],
        );
    }
    shard.assert_call("debug_learn_spell", &[&guid.to_string(), "5246"]);
    let at = &shard.query_rows(&format!(
        "SELECT x,y,z FROM game_world_entity WHERE guid = {guid}"
    ))[0];
    let mut suffix = 34u16.to_le_bytes().to_vec();
    lyracore_protocol::codec::write_packed_guid_u64(&mut suffix, wolf);
    for axis in ["x", "y", "z"] {
        suffix.extend(at[axis].parse::<f32>().unwrap().to_le_bytes());
    }
    let packets = request(&mut connection, 0x12e, cast_request(5246, wolf));
    assert!(
        packets
            .iter()
            .any(|(op, body)| *op == 306 && body.ends_with(&suffix)),
        "{packets:?}"
    );
    // No clock advance. Only the trigger hits the primary target.
    assert_eq!(shard.query_rows(&format!("SELECT id FROM game_aura WHERE spell_id = 20511 AND caster_guid = {guid} AND target_guid = {wolf}")).len(),1,"{packets:?}");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_channel_starts_once_before_announcing_the_chain() {
    use lyracore_shared::spell::taxonomy::{
        A_MOD_HEALTH_REGEN_PCT, CAST_FLAG_CHANNELED, CAST_FLAG_CHANNEL_TARGETS, T_TARGET_ANY,
    };
    let (shard, mut connection, guid, target) = stage("channel-chain-order");
    let spell = 5414051u32;
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &"Channel chain"),
            ("range_yd", &30),
            ("visual_id", &1),
            ("duration_ms", &2000u32),
            (
                "cast_flags",
                &(CAST_FLAG_CHANNELED | CAST_FLAG_CHANNEL_TARGETS),
            ),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell, 0)),
            ("spell_id", &spell),
            ("kind", &A_MOD_HEALTH_REGEN_PCT),
            ("target", &T_TARGET_ANY),
            ("period_ms", &1000),
        ],
    );
    shard.assert_call(
        "debug_learn_spell",
        &[&guid.to_string(), &spell.to_string()],
    );
    let mut body = spell.to_le_bytes().to_vec();
    body.extend(2u16.to_le_bytes());
    lyracore_protocol::codec::write_packed_guid_u64(&mut body, target);
    let packets = request(&mut connection, 0x12e, body);
    assert_eq!(
        packets
            .iter()
            .map(|p| p.0)
            .filter(|op| matches!(*op, 306 | 313 | 816))
            .collect::<Vec<_>>(),
        [306, 313, 816],
        "{packets:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn ordinary_mount_auras_acknowledge_both_transitions_once() {
    use lyracore_shared::spell::taxonomy::{A_MOUNTED, P_DISPLAY_ID};
    let (shard, mut connection, guid, _) = stage("mount-result");
    let spell = 5414052u32;
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &"Mount result"),
            ("spell_level", &1),
            ("duration_ms", &60000u32),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell, 0)),
            ("spell_id", &spell),
            ("kind", &A_MOUNTED),
            ("target", &T_SELF),
            ("p_0", &2404),
            ("p_0_kind", &P_DISPLAY_ID),
        ],
    );
    shard.assert_call("debug_force_cast", &[&guid.to_string(), &spell.to_string()]);
    // The operator cast commits on a separate connection. Wait for its private
    // delivery before the cancellation request drains the receiver.
    let mounted = super::buy_in_slot::delivered_while(&mut connection, Vec::new(), |packets| {
        !packets.iter().any(|p| p.0 == 366)
    });
    let removed = request(&mut connection, 0x136, spell.to_le_bytes().to_vec());
    for (packets, expected) in [(mounted, 366), (removed, 367)] {
        assert_eq!(
            packets
                .iter()
                .map(|p| p.0)
                .filter(|op| matches!(*op, 366 | 367))
                .collect::<Vec<_>>(),
            [expected],
            "{packets:?}"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn food_installs_the_triggered_buff_before_its_own_seated_aura() {
    use lyracore_shared::spell::taxonomy::{A_MOD_HEALTH_REGEN_PCT, E_TRIGGER};
    let (shard, mut connection, guid, _) = stage("food-holder-order");
    let food = 5414060u32;
    let buff = 5414061u32;
    for (spell, duration) in [(food, 27000u32), (buff, 600000)] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &format!("Food {spell}")),
                ("duration_ms", &duration),
                ("aura_interrupt", &if spell == food { 0x2000u16 } else { 0 }),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, 0)),
                ("spell_id", &spell),
                ("kind", &A_MOD_HEALTH_REGEN_PCT),
                ("target", &T_SELF),
                ("base_points", &5),
            ],
        );
    }
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(food, 1)),
            ("spell_id", &food),
            ("effect_index", &1),
            ("kind", &E_TRIGGER),
            ("target", &T_SELF),
            ("trigger_spell", &buff),
        ],
    );
    shard.assert_call("debug_force_cast", &[&guid.to_string(), &food.to_string()]);
    let packets = super::buy_in_slot::delivered_while(&mut connection, Vec::new(), |packets| {
        packets.iter().filter(|p| p.0 == 311).count() < 2
    });
    let times = packets
        .iter()
        .filter(|p| p.0 == 311)
        .map(|(_, body)| (body[0], u32::from_le_bytes(body[1..5].try_into().unwrap())))
        .collect::<Vec<_>>();
    assert_eq!(times.len(), 2, "{packets:?}");
    assert_eq!((times[0].1, times[1].1), (600000, 27000));
    assert!(times[0].0 < times[1].0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_downranked_buff_reports_the_requested_rank_on_cancel_and_success() {
    use lyracore_protocol::codec::{
        build_cast_result_failed, build_cast_result_ok, write_packed_guid_u64,
    };
    use lyracore_shared::spell::taxonomy::T_TARGET_ALLY;
    let (shard, mut connection, guid, _) = stage("buff-result-rank");
    let target = super::loot_refusals::provision_second(&shard);
    let _recipient = super::enter(&shard, target);
    let [low, high] = [5414170u32, 5414171];
    for (id, level, prev, rank) in [(low, 1, 0, 1), (high, 30, low, 2)] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &"Ranked blessing"),
                ("spell_level", &level),
                ("duration_ms", &60000),
                ("cast_time_ms", &1000),
                ("range_yd", &40),
                ("visual_id", &1),
            ],
        );
        shard.insert_row(
            "game_spell_chain",
            &[
                ("spell_id", &id),
                ("first_spell", &low),
                ("prev_spell", &prev),
                ("rank", &rank),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(id, 0)),
                ("spell_id", &id),
                ("kind", &A_FLAG),
                ("target", &T_TARGET_ALLY),
                ("p_0_kind", &P_FLAG),
                ("p_1", &17),
            ],
        );
    }
    shard.assert_call("debug_learn_spell", &[&guid.to_string(), &high.to_string()]);
    let mut cast = high.to_le_bytes().to_vec();
    cast.extend(2u16.to_le_bytes());
    write_packed_guid_u64(&mut cast, target);
    let mut prefix = vec![];
    write_packed_guid_u64(&mut prefix, guid);
    write_packed_guid_u64(&mut prefix, guid);
    prefix.extend(low.to_le_bytes());
    let start = request(&mut connection, 0x12e, cast.clone());
    assert!(
        start
            .iter()
            .any(|(op, b)| *op == 305 && b.starts_with(&prefix)),
        "{start:?}"
    );
    let cancel = request(&mut connection, 0x12f, low.to_le_bytes().to_vec());
    assert!(
        cancel.contains(&(304, build_cast_result_failed(high, 0x23))),
        "{cancel:?}"
    );
    assert!(
        cancel
            .iter()
            .any(|(op, b)| *op == 0x2a6 && b.ends_with(&low.to_le_bytes())),
        "{cancel:?}"
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_time_ms = 0 WHERE spell_id = {low}"
    ));
    let launch = request(&mut connection, 0x12e, cast);
    assert!(
        launch.contains(&(304, build_cast_result_ok(high))),
        "{launch:?}"
    );
    assert!(
        launch
            .iter()
            .any(|(op, b)| *op == 306 && b.starts_with(&prefix)),
        "{launch:?}"
    );
}
