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
