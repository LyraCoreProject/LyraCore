use super::buy_in_slot::{buy, grant, inventory, request, stage};
use super::enter;
use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, FIXTURE_JERKY};
use lyracore_test_support::{actor, poll_until, ReducerConnection, Standalone, POLL_TIMEOUT};
use wow_world_messages::vanilla::{
    ClientMessage, SpellCastTargets, SpellCastTargets_SpellCastTargetFlags, CMSG_USE_ITEM,
};

const ITEM: u32 = FIXTURE_BLADE;
const EQUIP: u32 = 5090900;
const USE: u32 = 5090901;
const FORM: u32 = 5090902;

fn fixture(name: &str) -> (Standalone, ReducerConnection, u64, u64) {
    let (shard, connection, guid, vendor) = stage(name);
    configure(&shard);
    (shard, connection, guid, vendor)
}

pub(super) fn configure(shard: &Standalone) {
    for (spell, kind, points, attributes) in
        [(EQUIP, 0xa0, 7, 64), (USE, 0xa2, 50, 0), (FORM, 0xd5, 0, 0)]
    {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &format!("Equip fixture {spell}")),
                ("duration_ms", &1000),
                ("school_mask", &1),
                ("dispel_type", &1),
                ("max_stacks", &5),
                ("attributes", &attributes),
                ("spell_level", &1),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &(u64::from(spell) * 4)),
                ("spell_id", &spell),
                ("kind", &kind),
                ("base_points", &points),
                ("p_0", &2),
                ("p_0_kind", &1),
            ],
        );
    }
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET equip_supported = true WHERE spell_id = {EQUIP}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 4, subclass = 1, inventory_type = 11, required_level = 1, max_stack = 1, bonding = 0, stat_stamina = 0, spellid_1 = {EQUIP}, spelltrigger_1 = 1, spellid_2 = 0, spellid_3 = 0, spellid_4 = 0, spellid_5 = {USE}, spelltrigger_5 = 0 WHERE entry = {ITEM}"
    ));
}

fn advance(shard: &Standalone, milliseconds: u32) {
    let ticks = milliseconds / 50;
    if ticks != 0 {
        shard.assert_call("debug_advance_roll_batch", &[&ticks.to_string()]);
    }
    let remainder = milliseconds % 50;
    if remainder != 0 {
        shard.assert_call(
            "debug_advance_virtual_clock",
            &[&(remainder * 1000).to_string()],
        );
    }
}

fn auras(shard: &Standalone, guid: u64) -> Vec<std::collections::BTreeMap<String, String>> {
    shard.query_rows(&format!(
        "SELECT id,spell_id,slot,amount,stacks,applied_at FROM game_aura WHERE target_guid = {guid} AND spell_id = {EQUIP}"
    ))
}

#[track_caller]
pub(super) fn assert_effect(shard: &Standalone, guid: u64, count: usize) {
    let rows = auras(shard, guid);
    assert_eq!(rows.len(), count, "{rows:?}");
    for row in rows {
        assert_eq!(row["amount"], "7");
        assert_eq!(row["stacks"], "1");
        assert_eq!(row["slot"], "255");
    }
    let sheet = shard.query_rows(&format!(
        "SELECT sheet_sta_bonus FROM game_world_entity WHERE guid = {guid}"
    ));
    assert_eq!(sheet[0]["sheet_sta_bonus"], (count * 7).to_string());
}

fn move_item(connection: &mut ReducerConnection, from: u8, to: u8) -> Vec<(u16, Vec<u8>)> {
    request(connection, 0x10c, vec![255, to, 255, from])
}

fn equip(connection: &mut ReducerConnection, from: u8) -> Vec<(u16, Vec<u8>)> {
    request(connection, 0x10a, vec![255, from])
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn equip_moves_swaps_and_shared_spells_keep_each_items_effect_once() {
    let (shard, mut connection, guid, _) = fixture("equip-shared-spell");
    let first = grant(&shard, guid, ITEM, 1, 23);
    let second = grant(&shard, guid, ITEM, 1, 24);
    let third = grant(&shard, guid, ITEM, 1, 25);
    equip(&mut connection, 23);
    assert_effect(&shard, guid, 1);
    equip(&mut connection, 24);
    assert_effect(&shard, guid, 2);
    move_item(&mut connection, 25, 10);
    assert_effect(&shard, guid, 2);
    let sources = shard.query_rows("SELECT item_guid FROM game_item_aura");
    assert!(sources
        .iter()
        .any(|row| row["item_guid"] == third.to_string()));
    assert!(sources
        .iter()
        .any(|row| row["item_guid"] == second.to_string()));
    assert!(!sources
        .iter()
        .any(|row| row["item_guid"] == first.to_string()));
    move_item(&mut connection, 10, 11);
    assert_effect(&shard, guid, 2);
    move_item(&mut connection, 11, 26);
    assert_effect(&shard, guid, 1);
    move_item(&mut connection, 10, 27);
    assert_effect(&shard, guid, 0);
    assert!(shard.query_rows("SELECT * FROM game_item_aura").is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn self_casts_keep_passive_item_sources_and_replace_active_equip_effects() {
    let (shard, mut connection, guid, _) = fixture("equip-and-self-passive");
    grant(&shard, guid, ITEM, 1, 23);
    equip(&mut connection, 23);
    shard.assert_call(
        "debug_begin_cast",
        &[&guid.to_string(), &EQUIP.to_string(), &guid.to_string()],
    );
    assert_effect(&shard, guid, 2);
    move_item(&mut connection, 10, 23);
    assert_effect(&shard, guid, 1);
    assert!(shard.query_rows("SELECT * FROM game_item_aura").is_empty());
    shard.assert_sql(&format!(
        "DELETE FROM game_aura WHERE target_guid = {guid} AND spell_id = {EQUIP}"
    ));
    shard.assert_sql(&format!("UPDATE game_spell SET attributes = 0, max_stacks = 0, visual_id = 3580, duration_index = 1, duration_ms = 5000 WHERE spell_id = {EQUIP}"));
    equip(&mut connection, 23);
    assert_eq!(auras(&shard, guid).len(), 1);
    shard.assert_call(
        "debug_begin_cast",
        &[&guid.to_string(), &EQUIP.to_string(), &guid.to_string()],
    );
    assert_eq!(auras(&shard, guid).len(), 1);
    assert!(shard.query_rows("SELECT * FROM game_item_aura").is_empty());
    move_item(&mut connection, 10, 23);
    assert_eq!(auras(&shard, guid).len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn equip_passive_visibility_keeps_visual_and_hidden_auras_on_reconnect() {
    for visual in [0, 3580] {
        let (shard, mut connection, guid, _) = fixture("equip-passive-visibility");
        shard.assert_sql(&format!(
            "UPDATE game_spell SET visual_id = {visual} WHERE spell_id = {EQUIP}"
        ));
        grant(&shard, guid, ITEM, 1, 23);
        equip(&mut connection, 23);
        let assert_visibility = || {
            let rows = auras(&shard, guid);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["slot"].parse::<u8>().unwrap() < 32, visual != 0);
            assert_eq!(rows[0]["amount"], "7");
            assert_eq!(
                shard
                    .query_rows("SELECT item_guid FROM game_item_aura")
                    .len(),
                1
            );
        };
        assert_visibility();
        shard.assert_call("debug_repair_after_publish", &[]);
        assert_visibility();
        drop(connection);
        assert!(poll_until(POLL_TIMEOUT, || shard
            .query_rows("SELECT * FROM game_native_player")
            .is_empty()));
        let _connection = enter(&shard, guid);
        assert_visibility();
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn equip_cooldown_packets_gate_zero_cooldown_use_and_preserve_longer_delays() {
    let (shard, mut connection, guid, vendor) = fixture("equip-cooldown");
    let item = grant(&shard, guid, ITEM, 1, 23);
    let packets = equip(&mut connection, 23);
    let mut expected = item.to_le_bytes().to_vec();
    expected.extend(USE.to_le_bytes());
    assert_eq!(
        packets
            .iter()
            .filter(|(opcode, _)| *opcode == 0xb0)
            .collect::<Vec<_>>(),
        vec![&(0xb0, expected)]
    );
    let before = inventory(&shard, guid);
    let frame = use_item_frame(10, 4);
    let packets = request(&mut connection, 0xab, frame.clone());
    assert_eq!(
        packets,
        vec![(
            0x130,
            lyracore_protocol::codec::build_cast_result_failed(USE, 0x3c)
        )]
    );
    assert_eq!(inventory(&shard, guid), before);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = 33554432 WHERE spell_id = {USE}"
    ));
    assert_eq!(
        request(&mut connection, 0xab, frame.clone()),
        vec![(
            0x130,
            lyracore_protocol::codec::build_cast_result_failed(USE, 0x17)
        )]
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = 0 WHERE spell_id = {USE}"
    ));
    let actor = format!(r#"{{"guid":{guid},"ownership":null}}"#);
    let refused = shard.call("gw_use_item", &[&actor, "10"]);
    assert!(
        !refused.status.success(),
        "use during equip cooldown succeeded"
    );
    assert_eq!(inventory(&shard, guid), before);
    advance(&shard, 29999);
    assert!(!shard.call("gw_use_item", &[&actor, "10"]).status.success());
    advance(&shard, 1);
    shard.assert_call("gw_use_item", &[&actor, "10"]);
    assert!(
        inventory(&shard, guid)
            .iter()
            .any(|row| row["guid"] == item.to_string()),
        "a Use effect without charges keeps the ring"
    );
    shard.assert_call("gw_destroy_item", &[&actor, "10", "1"]);

    shard.assert_sql(&format!(
        "DELETE FROM game_spell_cd WHERE caster_guid = {guid}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET item_flags = 128 WHERE entry = {ITEM}"
    ));
    let packets = buy(&mut connection, vendor, ITEM, guid, 10, 1);
    assert!(!packets.iter().any(|(opcode, _)| *opcode == 0xb0));
    assert!(shard
        .query_rows(&format!(
            "SELECT * FROM game_spell_cd WHERE caster_guid = {guid}"
        ))
        .is_empty());
    move_item(&mut connection, 10, 23);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET item_flags = 0 WHERE entry = {ITEM}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cooldown_ms = 120000 WHERE spell_id = {USE}"
    ));
    shard.assert_call(
        "debug_begin_cast",
        &[&guid.to_string(), &USE.to_string(), &guid.to_string()],
    );
    let before = shard.query_rows(&format!(
        "SELECT * FROM game_spell_cd WHERE caster_guid = {guid}"
    ));
    equip(&mut connection, 23);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT * FROM game_spell_cd WHERE caster_guid = {guid}"
        )),
        before
    );
}

fn assert_removal_order(packets: &[(u16, Vec<u8>)], owner: u64, item: u64) {
    let clear = lyracore_protocol::codec::build_inv_slot_values(owner, 23, 0).unwrap();
    let destroy = packets
        .iter()
        .position(|(op, b)| *op == 170 && b.starts_with(&item.to_le_bytes()));
    let cleared = packets.iter().position(|p| p == &clear);
    assert!(
        destroy.zip(cleared).is_some_and(|(d, c)| d < c),
        "{packets:?}"
    );
}

// Spell.cpp:4511,4545 at d9173eca writes the cast item, then the unit caster.
fn assert_item_launch(packets: &[(u16, Vec<u8>)], item: u64, caster: u64, spell: u32) {
    use lyracore_protocol::codec::write_packed_guid_u64;
    let mut prefix = Vec::new();
    write_packed_guid_u64(&mut prefix, item);
    write_packed_guid_u64(&mut prefix, caster);
    prefix.extend(spell.to_le_bytes());
    for opcode in [0x131, 0x132] {
        assert!(
            packets
                .iter()
                .any(|(op, body)| *op == opcode && body.starts_with(&prefix)),
            "opcode {opcode} missing item, caster or spell: {packets:?}"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_timed_recipe_names_the_consumed_book_before_its_reader_on_start_and_go() {
    use super::buy_in_slot::delivered_while;
    use lyracore_shared::spell::taxonomy::{E_LEARN_SPELL, T_TARGET_ALLY};
    let (shard, mut connection, guid, _) = fixture("item-recipe-launch");
    shard.assert_sql(&format!("UPDATE game_item_template SET class = 9, subclass = 0, max_stack = 1, spellid_1 = {USE}, spelltrigger_1 = 0, spellcharges_1 = -1, spellcategory_1 = 0 WHERE entry = {FIXTURE_JERKY}"));
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_time_ms = 100, duration_ms = 0 WHERE spell_id = {USE}"
    ));
    shard.assert_sql(&format!("UPDATE game_spell_effect SET kind = {E_LEARN_SPELL}, target = {T_TARGET_ALLY}, trigger_spell = {FORM}, p0_kind = 0, p0 = 0 WHERE spell_id = {USE}"));
    let book = grant(&shard, guid, FIXTURE_JERKY, 1, 23);
    let start = request(&mut connection, 0xab, use_item_frame(23, 0));
    assert!(start.iter().any(|(op, _)| *op == 0x131), "{start:?}");
    assert!(!start.iter().any(|(op, _)| *op == 0x132));
    advance(&shard, 100);
    let packets = delivered_while(&mut connection, start, |p| {
        !p.iter().any(|(op, _)| *op == 0x132)
    });
    assert_item_launch(&packets, book, guid, USE);
    assert_removal_order(&packets, guid, book);
    assert!(shard
        .query_rows(&format!(
            "SELECT guid FROM game_item_instance WHERE guid = {book}"
        ))
        .is_empty());
    assert_eq!(shard.query_rows(&format!("SELECT id FROM game_player_spell WHERE character_guid = {guid} AND spell_id = {FORM}")).len(),1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_item_cast_sends_its_spell_go_before_it_destroys_the_used_up_item() {
    let (shard, mut connection, guid, _) = fixture("item-cast-go-order");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET spellid_1 = {USE}, spelltrigger_1 = 0, spellcharges_1 = -1, spellcategory_1 = 0 WHERE entry = {FIXTURE_JERKY}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cooldown_ms = 60000 WHERE spell_id = {USE}"
    ));
    let jerky = grant(&shard, guid, FIXTURE_JERKY, 1, 23);
    let packets = request(&mut connection, 0xab, use_item_frame(23, 0));
    let rows = shard.query_rows(&format!(
        "SELECT item_id FROM game_spell_cd WHERE caster_guid = {guid} AND spell_id = {USE}"
    ));
    assert_eq!(rows[0]["item_id"], FIXTURE_JERKY.to_string());
    assert_item_launch(&packets, jerky, guid, USE);
    assert_removal_order(&packets, guid, jerky);
    let spell_go = packets.iter().position(|(opcode, _)| *opcode == 0x132);
    let destroy = packets
        .iter()
        .position(|(opcode, body)| *opcode == 0xaa && body.starts_with(&jerky.to_le_bytes()));
    assert!(
        spell_go
            .zip(destroy)
            .is_some_and(|(go, destroy)| go < destroy),
        "{packets:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn equip_retains_source_category_cooldowns_and_item_category_overrides() {
    let (shard, mut connection, guid, _) = fixture("equip-category-cooldown");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET category = 30, category_cooldown_ms = 60000 WHERE spell_id = {USE}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell SET category = 30, cast_time_ms = 100 WHERE spell_id = {FORM}"
    ));
    grant(&shard, guid, ITEM, 1, 23);
    equip(&mut connection, 23);
    shard.assert_sql(&format!("UPDATE game_item_template SET class = 4, subclass = 1, inventory_type = 11, required_level = 1, max_stack = 1, bonding = 0, spellid_1 = {FORM}, spelltrigger_1 = 0, spellcategory_1 = 0 WHERE entry = {FIXTURE_JERKY}"));
    grant(&shard, guid, FIXTURE_JERKY, 1, 23);
    equip(&mut connection, 23);
    advance(&shard, 30000);
    assert!(!shard
        .call(
            "debug_begin_cast",
            &[&guid.to_string(), &FORM.to_string(), &guid.to_string()]
        )
        .status
        .success());
    shard.assert_call("gw_use_item", &[&actor(guid), "11"]);
    advance(&shard, 100);
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = {FORM}"
            ))
            .len(),
        1,
        "the item's spell lands after its cast time"
    );
    assert!(!shard
        .call("gw_use_item", &[&actor(guid), "10"])
        .status
        .success());
    advance(&shard, 29900);
    shard.assert_call("gw_use_item", &[&actor(guid), "10"]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn passive_equip_auras_are_hidden_permanent_and_not_cancellable_or_dispellable() {
    let (shard, mut connection, guid, _) = fixture("equip-passive");
    shard.assert_call(
        "debug_fill_aura_slots",
        &[&guid.to_string(), &guid.to_string(), "false", "32"],
    );
    grant(&shard, guid, ITEM, 1, 23);
    let packets = equip(&mut connection, 23);
    assert_effect(&shard, guid, 1);
    assert!(packets
        .iter()
        .flat_map(|(opcode, body)| super::properties::updates(*opcode, body).unwrap())
        .filter(|update| update.guid == guid)
        .flat_map(|update| update.fields)
        .all(|(_, value)| value != EQUIP));
    assert!(!packets.iter().any(|(opcode, _)| *opcode == 0x137));
    let original = auras(&shard, guid);
    let actor = format!(r#"{{"guid":{guid},"ownership":null}}"#);
    let packets = request(&mut connection, 0x136, EQUIP.to_le_bytes().to_vec());
    assert!(!packets.iter().any(|(opcode, _)| *opcode == 0x137));
    assert_eq!(auras(&shard, guid), original);
    advance(&shard, 120000);
    assert_eq!(auras(&shard, guid), original);
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET kind = 4, p0 = 1 WHERE spell_id = {USE}"
    ));
    shard.assert_call("debug_learn_spell", &[&guid.to_string(), &USE.to_string()]);
    let dispel = shard.call(
        "debug_cast_spell",
        &[&guid.to_string(), &USE.to_string(), &guid.to_string()],
    );
    assert!(
        !dispel.status.success()
            && String::from_utf8_lossy(&dispel.stderr)
                .contains(&format!("spell {USE} cannot dispel on {guid}")),
        "vmangos Spell::CheckCast refuses a dispel that finds no Aura it removes"
    );
    assert_effect(&shard, guid, 1);
    assert!(!shard
        .call("gw_cancel_aura", &[&actor, &EQUIP.to_string()])
        .status
        .success());
    move_item(&mut connection, 10, 23);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = 128, duration_index = 21 WHERE spell_id = {EQUIP}"
    ));
    equip(&mut connection, 23);
    assert_effect(&shard, guid, 1);
    advance(&shard, 120000);
    assert_effect(&shard, guid, 1);
    assert!(!shard
        .call("gw_cancel_aura", &[&actor, &EQUIP.to_string()])
        .status
        .success());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn sale_buyback_destroy_and_equipment_purchase_share_equip_effects() {
    let (shard, mut connection, guid, vendor) = fixture("equip-economy");
    let packets = buy(&mut connection, vendor, ITEM, guid, 10, 1);
    assert!(packets.iter().any(|(opcode, _)| *opcode == 0xb0));
    assert_effect(&shard, guid, 1);
    let item: u64 = inventory(&shard, guid)[0]["guid"].parse().unwrap();
    let mut sale = vendor.to_le_bytes().to_vec();
    sale.extend(item.to_le_bytes());
    sale.push(1);
    request(&mut connection, 0x1a0, sale);
    assert_effect(&shard, guid, 0);
    let mut restore = vendor.to_le_bytes().to_vec();
    restore.extend(69u32.to_le_bytes());
    request(&mut connection, 0x290, restore);
    assert_effect(&shard, guid, 0);
    let slot = inventory(&shard, guid)
        .iter()
        .find(|row| row["guid"] == item.to_string())
        .unwrap()["slot"]
        .parse()
        .unwrap();
    equip(&mut connection, slot);
    assert_effect(&shard, guid, 1);
    request(&mut connection, 0x111, vec![255, 10, 1, 0, 0, 0]);
    assert_effect(&shard, guid, 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn broken_equipment_loses_auras_and_repair_restores_them_without_a_cooldown() {
    let (shard, mut connection, guid, _) = fixture("equip-durability");
    let item = grant(&shard, guid, ITEM, 1, 23);
    shard.assert_sql(&format!(
        "UPDATE game_item_instance SET durability = 1 WHERE guid = {item}"
    ));
    equip(&mut connection, 23);
    assert_effect(&shard, guid, 1);
    shard.assert_sql(&format!(
        "DELETE FROM game_spell_cd WHERE caster_guid = {guid}"
    ));
    shard.assert_call("debug_set_health", &[&guid.to_string(), "0"]);
    assert_effect(&shard, guid, 0);
    shard.assert_call("debug_set_health", &[&guid.to_string(), "1"]);
    shard.assert_call("debug_repair_item", &[&guid.to_string(), "10"]);
    assert_effect(&shard, guid, 1);
    assert!(shard
        .query_rows(&format!(
            "SELECT * FROM game_spell_cd WHERE caster_guid = {guid}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn login_reconnect_and_resurrection_rebuild_equip_auras_once_without_a_new_cooldown() {
    let (shard, mut connection, guid, _) = fixture("equip-lifecycle");
    grant(&shard, guid, ITEM, 1, 23);
    equip(&mut connection, 23);
    assert_effect(&shard, guid, 1);
    let original = auras(&shard, guid);
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(auras(&shard, guid), original);
    shard.assert_call(
        "native_set_world_settings",
        &[r#""Welcome to LyraCore.""#, "false", "1", "false"],
    );
    drop(connection);
    assert!(poll_until(POLL_TIMEOUT, || shard
        .query_rows(&format!(
            "SELECT character_guid FROM game_native_player WHERE character_guid = {guid}"
        ))
        .is_empty()));
    assert!(auras(&shard, guid).is_empty());
    let mut connection = enter(&shard, guid);
    assert_effect(&shard, guid, 1);
    connection.drain_packets();
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    assert_effect(&shard, guid, 1);
    shard.assert_sql(&format!(
        "DELETE FROM game_spell_cd WHERE caster_guid = {guid}"
    ));
    shard.assert_call("debug_set_health", &[&guid.to_string(), "0"]);
    shard.assert_call("debug_set_health", &[&guid.to_string(), "1"]);
    assert_effect(&shard, guid, 1);
    assert!(shard
        .query_rows(&format!(
            "SELECT * FROM game_spell_cd WHERE caster_guid = {guid}"
        ))
        .is_empty());
    shard.assert_call("debug_set_health", &[&guid.to_string(), "0"]);
    shard.assert_call("debug_repop", &[&guid.to_string()]);
    drop(connection);
    assert!(poll_until(POLL_TIMEOUT, || shard
        .query_rows(&format!(
            "SELECT character_guid FROM game_native_player WHERE character_guid = {guid}"
        ))
        .is_empty()));
    let _connection = enter(&shard, guid);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT dead FROM game_world_entity WHERE guid = {guid}"
        ))[0]["dead"],
        "true"
    );
    assert_effect(&shard, guid, 1);
}

fn enter_fixture_form(shard: &Standalone, guid: u64, form: u32) {
    shard.assert_call(
        "debug_shed_spell_auras",
        &[&guid.to_string(), &FORM.to_string()],
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET p0 = {form}, p0_kind = 19 WHERE spell_id = {FORM}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_global_cooldown WHERE caster_guid = {guid}"
    ));
    shard.assert_call(
        "debug_cast_spell",
        &[&guid.to_string(), &FORM.to_string(), &guid.to_string()],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn equip_spells_follow_form_exclusions_requirements_and_unshifted_exemption() {
    let (shard, mut connection, guid, _) = fixture("equip-forms");
    shard.assert_call("debug_seed_druid_forms", &[]);
    shard.assert_call("debug_seed_warrior_forms", &[]);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET duration_ms = 4294967295 WHERE spell_id = {FORM}"
    ));
    let enter_form = |form| enter_fixture_form(&shard, guid, form);
    let leave_form = || {
        shard.assert_call(
            "debug_shed_spell_auras",
            &[&guid.to_string(), &FORM.to_string()],
        );
    };
    shard.assert_call("debug_learn_spell", &[&guid.to_string(), &FORM.to_string()]);
    shard.assert_call(
        "debug_set_spell_form_masks",
        &[&EQUIP.to_string(), "1", "0"],
    );
    grant(&shard, guid, ITEM, 1, 23);
    equip(&mut connection, 23);
    assert_effect(&shard, guid, 0);
    enter_form(1);
    assert_effect(&shard, guid, 1);
    move_item(&mut connection, 10, 11);
    assert_effect(&shard, guid, 1);
    leave_form();
    assert_effect(&shard, guid, 0);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes_ex_2 = 524288 WHERE spell_id = {EQUIP}"
    ));
    move_item(&mut connection, 11, 10);
    assert_effect(&shard, guid, 1);
    shard.assert_call(
        "debug_set_spell_form_masks",
        &[&EQUIP.to_string(), "1", "1"],
    );
    enter_form(1);
    assert_effect(&shard, guid, 0);
    shard.assert_call(
        "debug_set_spell_form_masks",
        &[&EQUIP.to_string(), "0", "0"],
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = 65600 WHERE spell_id = {EQUIP}"
    ));
    move_item(&mut connection, 10, 11);
    assert_effect(&shard, guid, 0);
    enter_form(19);
    assert_effect(&shard, guid, 1);
    let original = auras(&shard, guid);
    for stance in [17, 18] {
        enter_form(stance);
        assert_effect(&shard, guid, 1);
        assert_eq!(auras(&shard, guid), original);
    }
}

fn partner(shard: &Standalone) -> u64 {
    let account = shard.query_rows("SELECT id FROM game_account WHERE username = 'CONFORMANCE'")[0]
        ["id"]
        .clone();
    shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Equipfriend\"",
            "1",
            "1",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    let guid: u64 = shard.query_rows("SELECT guid FROM game_character WHERE name = 'Equipfriend'")
        [0]["guid"]
        .parse()
        .unwrap();
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    shard.assert_call("debug_set_money", &[&guid.to_string(), "1000"]);
    guid
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn trade_and_mail_keep_effects_with_equipment_and_not_with_carried_items() {
    let (shard, mut connection, guid, _) = fixture("equip-trade-mail");
    let other = partner(&shard);
    let ring = grant(&shard, guid, ITEM, 1, 23);
    equip(&mut connection, 23);
    request(&mut connection, 0x4b, Vec::new());
    assert_eq!(
        shard.query_rows("SELECT id FROM game_native_logout").len(),
        1
    );
    let refused = shard.call(
        "realm_mail_send",
        &[
            &actor(guid),
            &other.to_string(),
            "\"During logout\"",
            "\"\"",
            "0",
            "0",
            &ring.to_string(),
            "true",
        ],
    );
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr)
        .contains(lyracore_shared::mail::ITEM_CANNOT_BE_UNEQUIPPED));
    assert_effect(&shard, guid, 1);
    request(&mut connection, 0x4e, Vec::new());
    shard.assert_call("gw_initiate_trade", &[&actor(guid), &other.to_string()]);
    shard.assert_call("gw_begin_trade", &[&actor(other)]);
    shard.assert_call("gw_set_trade_item", &[&actor(guid), "0", "10"]);
    assert_eq!(
        shard.query_rows("SELECT * FROM game_trade_slot").len(),
        1,
        "the equipped item is offered"
    );
    assert_effect(&shard, guid, 1);
    shard.assert_call("gw_clear_trade_item", &[&actor(guid), "0"]);
    move_item(&mut connection, 10, 23);
    assert_effect(&shard, guid, 0);
    shard.assert_call("gw_set_trade_item", &[&actor(guid), "0", "23"]);
    advance(&shard, 1000);
    shard.assert_call("gw_accept_trade", &[&actor(guid)]);
    shard.assert_call("gw_accept_trade", &[&actor(other)]);
    assert_effect(&shard, guid, 0);
    assert_effect(&shard, other, 0);
    let received = &shard.query_rows(&format!(
        "SELECT guid,slot FROM game_item_instance WHERE owner_guid = {other} AND entry = {ITEM}"
    ))[0];
    let slot = received["slot"].clone();
    let item = received["guid"].clone();
    shard.assert_call("debug_equip_item", &[&other.to_string(), &slot]);
    assert_effect(&shard, other, 1);
    shard.assert_call(
        "realm_mail_send",
        &[
            &actor(other),
            &guid.to_string(),
            "\"Equip return\"",
            "\"\"",
            "0",
            "0",
            &item,
            "true",
        ],
    );
    assert_effect(&shard, other, 0);
    let mail = shard.query_rows(&format!(
        "SELECT id FROM game_mail WHERE recipient_guid = {guid} AND subject = 'Equip return'"
    ))[0]["id"]
        .clone();
    shard.assert_sql(&format!(
        "UPDATE game_mail SET deliver_micros = 0 WHERE id = {mail}"
    ));
    shard.assert_call("realm_mail_take_item", &[&actor(guid), &mail]);
    assert_effect(&shard, guid, 0);
    let slot = shard.query_rows(&format!(
        "SELECT slot FROM game_item_instance WHERE owner_guid = {guid} AND entry = {ITEM}"
    ))[0]["slot"]
        .clone();
    shard.assert_call("debug_equip_item", &[&guid.to_string(), &slot]);
    assert_effect(&shard, guid, 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn visible_equip_effects_keep_the_sources_duration_and_reapply_after_resurrection() {
    let (shard, mut connection, guid, _) = fixture("equip-visible-duration");
    shard.assert_sql(&format!("UPDATE game_spell SET attributes = 0, visual_id = 3580, duration_index = 1, duration_ms = 5000 WHERE spell_id = {EQUIP}"));
    grant(&shard, guid, ITEM, 1, 23);
    let packets = equip(&mut connection, 23);
    let rows = auras(&shard, guid);
    assert_eq!(rows.len(), 1);
    assert!(rows[0]["slot"].parse::<u8>().unwrap() < 32);
    assert!(packets.iter().any(|(opcode, _)| *opcode == 0x137));
    advance(&shard, 3000);
    move_item(&mut connection, 10, 11);
    advance(&shard, 2000);
    assert_eq!(auras(&shard, guid).len(), 1);
    move_item(&mut connection, 11, 10);
    for attributes in [128u32, 0x80000000] {
        shard.assert_sql(&format!(
            "UPDATE game_spell SET attributes = {attributes} WHERE spell_id = {EQUIP}"
        ));
        assert!(request(&mut connection, 0x136, EQUIP.to_le_bytes().to_vec()).is_empty());
        assert_eq!(auras(&shard, guid).len(), 1);
        assert!(!shard
            .call("gw_cancel_aura", &[&actor(guid), &EQUIP.to_string()])
            .status
            .success());
    }
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = 0 WHERE spell_id = {EQUIP}"
    ));
    shard.assert_call("debug_set_health", &[&guid.to_string(), "0"]);
    assert!(auras(&shard, guid).is_empty());
    shard.assert_call("debug_set_health", &[&guid.to_string(), "1"]);
    assert_eq!(auras(&shard, guid).len(), 1);
    advance(&shard, 5000);
    assert!(auras(&shard, guid).is_empty());
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT sheet_sta_bonus FROM game_world_entity WHERE guid = {guid}"
        ))[0]["sheet_sta_bonus"],
        "0"
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = 64, duration_ms = 50 WHERE spell_id = {EQUIP}"
    ));
    move_item(&mut connection, 10, 23);
    let packets = equip(&mut connection, 23);
    assert!(packets.iter().any(|(opcode, _)| *opcode == 0x137));
    advance(&shard, 299);
    assert_eq!(auras(&shard, guid).len(), 1);
    advance(&shard, 1);
    assert!(auras(&shard, guid).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn equip_review_repair_discards_guardian_after_reimport_marks_it_inert() {
    let (shard, mut connection, guid, _) = fixture("equip-review-guardian-reimport");
    review_spell(&shard, 4070, &[(0xab, 1, 0, 255)], true);
    shard.assert_sql(
        "UPDATE game_spell SET attributes = 448, duration_index = 0 WHERE spell_id = 4070",
    );
    review_equip(&shard, &mut connection, guid, 4070);
    let old = shard.query_rows(&format!(
        "SELECT slot,amount FROM game_aura WHERE target_guid = {guid} AND spell_id = 4070"
    ));
    assert_eq!(
        (old[0]["slot"].as_str(), old[0]["amount"].as_str()),
        ("255", "1")
    );
    shard.assert_sql(
        "UPDATE game_spell SET visual_id = 83, duration_index = 21 WHERE spell_id = 4070",
    );
    shard.assert_sql("UPDATE game_spell_effect SET equip_supported = false WHERE spell_id = 4070");
    shard.assert_call("debug_repair_after_publish", &[]);
    assert!(shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = 4070"
        ))
        .is_empty());
}

fn review_spell(shard: &Standalone, spell: u32, effects: &[(u8, i32, i32, u8)], supported: bool) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &format!("Source shape {spell}")),
            ("duration_ms", &1000),
            ("school_mask", &1),
            ("attributes", &192),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET duration_index = 21 WHERE spell_id = {spell}"
    ));
    for (index, &(kind, points, parameter, tag)) in effects.iter().enumerate() {
        let id = u64::from(spell) * 4 + index as u64;
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &id),
                ("spell_id", &spell),
                ("effect_index", &index),
                ("kind", &kind),
                ("base_points", &points),
                ("die_sides", &1),
                ("p_0", &parameter),
                ("p_0_kind", &tag),
                ("equip_supported", &supported),
            ],
        );
    }
}

fn review_equip(
    shard: &Standalone,
    connection: &mut ReducerConnection,
    guid: u64,
    spell: u32,
) -> Vec<(u16, Vec<u8>)> {
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET spellid_1 = {spell}, spellid_5 = 0 WHERE entry = {ITEM}"
    ));
    grant(shard, guid, ITEM, 1, 23);
    equip(connection, 23)
}

fn review_packets(connection: &mut ReducerConnection) -> Vec<(u16, Vec<u8>)> {
    connection
        .call(
            "native_world_receive",
            serde_json::json!([0x1dcu32, vec![0u8; 8]]),
        )
        .unwrap();
    connection
        .drain_packets()
        .into_iter()
        .filter_map(|packet| packet.opcode.map(|opcode| (opcode, packet.body)))
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn equip_review_9329_and_its_cast_keep_melee_and_ranged_attack_power_separate() {
    let (shard, mut connection, guid, _) = fixture("equip-review-attack-power");
    review_spell(&shard, 9329, &[(0xa3, 16, 0, 5), (0xa3, 16, 11, 5)], true);
    shard.assert_sql("UPDATE game_item_template SET class = 2, subclass = 2, inventory_type = 15, damage_min = 10.0, damage_max = 10.0, delay_ms = 14000, required_skill = 0 WHERE entry = 25");
    grant(&shard, guid, 25, 1, 17);
    shard.assert_call("debug_repair_after_publish", &[]);
    let sheet = || {
        shard.query_rows(&format!("SELECT sheet_ap_mods,sheet_ranged_ap,sheet_ranged_ap_modifiers,sheet_ranged_dmg_min FROM game_world_entity WHERE guid = {guid}"))[0].clone()
    };
    let base = sheet();
    review_equip(&shard, &mut connection, guid, 9329);
    let equipped = sheet();
    assert_eq!(equipped["sheet_ap_mods"], "16");
    assert_eq!(equipped["sheet_ranged_ap"], base["sheet_ranged_ap"]);
    assert_eq!(equipped["sheet_ranged_ap_modifiers"], "16");
    // The fixture's ranged base is level 1 + Agility 0 - 10 = -9, which vmangos adds the 16 AP
    // to before it clamps: 7 AP over the 14 s delay raises the damage by 7 / 14 * 14 = 7.
    let inputs = shard.query_rows(&format!(
        "SELECT level, agility FROM game_world_entity WHERE guid = {guid}"
    ));
    assert_eq!(
        (inputs[0]["level"].as_str(), inputs[0]["agility"].as_str()),
        ("1", "0")
    );
    assert_eq!(
        equipped["sheet_ranged_dmg_min"].parse::<u32>().unwrap()
            - base["sheet_ranged_dmg_min"].parse::<u32>().unwrap(),
        7
    );
    move_item(&mut connection, 10, 23);
    assert_eq!(sheet(), base);
    shard.assert_call(
        "debug_begin_cast",
        &[&guid.to_string(), "9329", &guid.to_string()],
    );
    assert_eq!(sheet(), equipped);
}

fn ranged_ap_base(shard: &Standalone, guid: u64) -> u32 {
    shard.query_rows(&format!(
        "SELECT sheet_ranged_ap FROM game_world_entity WHERE guid = {guid}"
    ))[0]["sheet_ranged_ap"]
        .parse()
        .unwrap()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn equip_review_9329_sends_ranged_ap_as_a_modifier_without_changing_its_base() {
    let (shard, mut connection, guid, _) = fixture("equip-review-ranged-wire");
    review_spell(&shard, 9329, &[(0xa3, 16, 0, 5), (0xa3, 16, 11, 5)], true);
    shard.assert_sql("UPDATE game_item_template SET class = 2, subclass = 2, inventory_type = 15, damage_min = 10.0, damage_max = 10.0, delay_ms = 14000, required_skill = 0 WHERE entry = 25");
    grant(&shard, guid, 25, 1, 17);
    shard.assert_call("debug_repair_after_publish", &[]);
    let base = ranged_ap_base(&shard, guid);
    let packets = review_equip(&shard, &mut connection, guid, 9329);
    let fields: std::collections::BTreeMap<_, _> = packets
        .iter()
        .flat_map(|(opcode, body)| super::properties::updates(*opcode, body).unwrap())
        .filter(|update| update.guid == guid)
        .flat_map(|update| update.fields)
        .collect();
    assert_eq!(fields[&166], 16);
    // vmangos only sends changed fields. The bonus belongs in the modifier alone.
    assert_eq!(ranged_ap_base(&shard, guid), base);
    assert!(!fields.contains_key(&168));
    assert_eq!(fields[&169], 16);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn equip_review_7598_and_15464_and_their_casts_use_basis_points_without_spell_crit() {
    let (shard, mut connection, guid, vendor) = fixture("equip-review-hit-crit");
    shard.assert_call("debug_set_level", &[&guid.to_string(), "10"]);
    shard.assert_call("debug_set_skill", &[&guid.to_string(), "162", "50"]);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 10 WHERE guid = {vendor}"
    ));
    review_spell(&shard, 7598, &[(0xa3, 2, 1, 17)], true);
    review_spell(&shard, 15464, &[(0xa3, 1, 2, 17)], true);
    let read = || {
        shard.assert_call(
            "debug_compute_swing",
            &[&guid.to_string(), &vendor.to_string()],
        );
        let swing = shard
            .query_rows("SELECT crit_bp,hit_miss_bp FROM game_debug_readout WHERE key = 'swing'")
            [0]
        .clone();
        shard.assert_call(
            "debug_compute_spell",
            &[&guid.to_string(), &vendor.to_string(), "133"],
        );
        let crit = shard
            .query_rows("SELECT spell_crit_bp FROM game_debug_readout WHERE key = 'spell'")[0]
            ["spell_crit_bp"]
            .clone();
        (
            swing["crit_bp"].parse::<i32>().unwrap(),
            swing["hit_miss_bp"].parse::<i32>().unwrap(),
            crit,
        )
    };
    let base = read();
    let packets = review_equip(&shard, &mut connection, guid, 7598);
    let crit_fields: std::collections::BTreeMap<_, _> = packets
        .iter()
        .flat_map(|(opcode, body)| super::properties::updates(*opcode, body).unwrap())
        .filter(|update| update.guid == guid)
        .flat_map(|update| update.fields)
        .collect();
    assert_eq!(crit_fields[&1110], crit_fields[&1109]);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET spellid_1 = 15464 WHERE entry = {ITEM}"
    ));
    grant(&shard, guid, ITEM, 1, 24);
    equip(&mut connection, 24);
    let after = read();
    assert_eq!(after, (base.0 + 200, base.1 - 100, base.2.clone()));
    move_item(&mut connection, 10, 23);
    move_item(&mut connection, 11, 24);
    shard.assert_call(
        "debug_begin_cast",
        &[&guid.to_string(), "7598", &guid.to_string()],
    );
    shard.assert_call(
        "debug_begin_cast",
        &[&guid.to_string(), "15464", &guid.to_string()],
    );
    assert_eq!(read(), after);
    review_spell(&shard, 23434, &[(0xa3, 50, 13, 17)], true);
    shard.assert_call(
        "debug_begin_cast",
        &[&guid.to_string(), "23434", &guid.to_string()],
    );
    let spell_crit = read();
    assert_eq!((spell_crit.0, spell_crit.1), (after.0, after.1));
    assert_eq!(
        spell_crit.2.parse::<u32>().unwrap(),
        after.2.parse::<u32>().unwrap() + 5000
    );
    shard.assert_sql(&format!(
        "DELETE FROM game_aura WHERE target_guid = {guid} AND spell_id = 23434"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET spellid_1 = 23434 WHERE entry = {ITEM}"
    ));
    equip(&mut connection, 23);
    assert_eq!(read(), spell_crit);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn equip_review_repair_refreshes_the_imported_7598_magnitude_without_stacking() {
    let (shard, mut connection, guid, _) = fixture("equip-review-refresh");
    review_spell(&shard, 7598, &[(0xa3, 2, 1, 5)], true);
    review_equip(&shard, &mut connection, guid, 7598);
    shard.assert_sql("UPDATE game_spell_effect SET p0_kind = 17 WHERE spell_id = 7598");
    shard.assert_call("debug_repair_after_publish", &[]);
    shard.assert_call("debug_repair_after_publish", &[]);
    let rows = shard.query_rows(&format!(
        "SELECT amount,stacks FROM game_aura WHERE target_guid = {guid} AND spell_id = 7598"
    ));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["amount"], "200");
    assert_eq!(rows[0]["stacks"], "1");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn equip_review_recasting_9329_refreshes_its_reimported_attack_power_fields() {
    let (shard, _connection, guid, _) = fixture("equip-review-cast-refresh");
    review_spell(&shard, 9329, &[(0xa3, 16, 0, 5), (0xa3, 16, 0, 5)], false);
    shard.assert_call(
        "debug_begin_cast",
        &[&guid.to_string(), "9329", &guid.to_string()],
    );
    shard.assert_sql("UPDATE game_spell_effect SET p0 = 11 WHERE id = 37317");
    shard.assert_call(
        "debug_begin_cast",
        &[&guid.to_string(), "9329", &guid.to_string()],
    );
    let rows = shard.query_rows(&format!(
        "SELECT eff_p0 FROM game_aura WHERE target_guid = {guid} AND spell_id = 9329"
    ));
    let mut fields: Vec<_> = rows
        .iter()
        .map(|row| row["eff_p0"].parse::<u32>().unwrap())
        .collect();
    fields.sort();
    assert_eq!(fields, [0, 11]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn equip_review_7678_healing_respects_its_magic_school_mask() {
    let (shard, mut connection, guid, _) = fixture("equip-review-healing-schools");
    review_spell(&shard, 7678, &[(0xb8, 9, 126, 2)], true);
    review_equip(&shard, &mut connection, guid, 7678);
    for (spell, school) in [(5090990, 2), (5090991, 1)] {
        review_spell(&shard, spell, &[(2, 1, 0, 0)], false);
        shard.assert_sql(&format!(
            "UPDATE game_spell SET attributes = 0, school_mask = {school} WHERE spell_id = {spell}"
        ));
        shard.assert_sql(&format!(
            "UPDATE game_spell_effect SET bonus_coefficient = 1.0 WHERE spell_id = {spell}"
        ));
    }
    for casting in [false, true] {
        if casting {
            move_item(&mut connection, 10, 23);
            shard.assert_call(
                "debug_begin_cast",
                &[&guid.to_string(), "7678", &guid.to_string()],
            );
        }
        for (spell, gain) in [(5090990, 10), (5090991, 1)] {
            shard.assert_sql(&format!("UPDATE game_world_entity SET health = 1, max_health = 1000, intellect = 0 WHERE guid = {guid}"));
            shard.assert_call(
                "debug_begin_cast",
                &[&guid.to_string(), &spell.to_string(), &guid.to_string()],
            );
            assert_eq!(
                shard.query_rows(&format!(
                    "SELECT health FROM game_world_entity WHERE guid = {guid}"
                ))[0]["health"],
                (1 + gain).to_string()
            );
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn equip_review_an_inert_cast_aura_keeps_its_visible_refreshable_dispellable_holder() {
    let (shard, mut connection, guid, vendor) = fixture("equip-review-inert-aura");
    // The opening cinematic protects the player from the vendor's hostile dispel.
    request(&mut connection, 0xfc, vec![]);
    review_spell(&shard, 467, &[(0xb9, 3, 0, 0)], false);
    shard.assert_sql("UPDATE game_spell SET name = 'Inert review aura', attributes = 65536, school_mask = 8, duration_ms = 600000, dispel_type = 1, cost = 35 WHERE spell_id = 467");
    let unit_bytes = shard.query_rows(&format!(
        "SELECT unit_bytes_0 FROM game_world_entity WHERE guid = {guid}"
    ))[0]["unit_bytes_0"]
        .parse::<u32>()
        .unwrap()
        & 0x00ff_ffff;
    shard.assert_sql(&format!("UPDATE game_world_entity SET power = 500, max_power = 500, unit_bytes_0 = {unit_bytes} WHERE guid = {guid}"));
    shard.assert_call(
        "debug_begin_cast",
        &[&guid.to_string(), "467", &guid.to_string()],
    );
    let read = || {
        shard.query_rows(&format!("SELECT id,slot,stacks,expires_at,eff_kind,amount_remaining FROM game_aura WHERE target_guid = {guid} AND spell_id = 467"))
    };
    let first = read();
    assert_eq!(
        first.len(),
        1,
        "an inert cast aura must keep its aura holder"
    );
    assert!(first[0]["slot"].parse::<u8>().unwrap() < 32);
    assert_eq!(first[0]["amount_remaining"], "0");
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT power FROM game_world_entity WHERE guid = {guid}"
        ))[0]["power"],
        "465"
    );
    let packets = review_packets(&mut connection);
    assert!(packets.iter().any(|(opcode, _)| *opcode == 0x137));
    advance(&shard, 1000);
    shard.assert_call(
        "debug_begin_cast",
        &[&guid.to_string(), "467", &guid.to_string()],
    );
    let refreshed = read();
    assert_eq!(refreshed.len(), 1);
    assert_eq!(refreshed[0]["id"], first[0]["id"]);
    assert_eq!(refreshed[0]["stacks"], "1");
    assert_ne!(refreshed[0]["expires_at"], first[0]["expires_at"]);
    shard.assert_sql(
        "UPDATE game_spell SET attributes = 0, cost = 0, gcd_ms = 0 WHERE spell_id = 527",
    );
    shard.assert_sql(
        "UPDATE game_spell_effect SET kind = 4, p0 = 1, target = 3 WHERE spell_id = 527",
    );
    let helpful = shard.call(
        "debug_begin_cast",
        &[&guid.to_string(), "527", &guid.to_string()],
    );
    assert!(
        !helpful.status.success()
            && String::from_utf8_lossy(&helpful.stderr)
                .contains(&format!("spell 527 cannot dispel on {guid}")),
        "a helpful dispel finds nothing to remove and is refused"
    );
    assert_eq!(read().len(), 1, "a helpful dispel must keep the inert aura");
    request(&mut connection, 0x136, 467u32.to_le_bytes().to_vec());
    assert!(read().is_empty());
    shard.assert_sql("UPDATE game_spell SET cost = 0 WHERE spell_id = 467");
    shard.assert_call(
        "debug_begin_cast",
        &[&guid.to_string(), "467", &guid.to_string()],
    );
    assert_eq!(read().len(), 1);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = 14 WHERE guid = {vendor}"
    ));
    shard.assert_call(
        "debug_begin_cast",
        &[&vendor.to_string(), "527", &guid.to_string()],
    );
    assert!(
        read().is_empty(),
        "an enemy dispel must remove the self-cast inert aura"
    );
    review_spell(&shard, 24659, &[(0xb9, 17, 0, 0)], false);
    shard.assert_sql("UPDATE game_spell SET attributes = 0, duration_ms = 20000, max_stacks = 12 WHERE spell_id = 24659");
    for _ in 0..14 {
        shard.assert_call(
            "debug_begin_cast",
            &[&guid.to_string(), "24659", &guid.to_string()],
        );
    }
    let stacked = shard.query_rows(&format!(
        "SELECT stacks FROM game_aura WHERE target_guid = {guid} AND spell_id = 24659"
    ));
    assert_eq!(stacked.len(), 1);
    assert_eq!(stacked[0]["stacks"], "12");
    advance(&shard, 19500);
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = 24659"
            ))
            .len(),
        1
    );
    advance(&shard, 1000);
    assert!(shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = 24659"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn equip_review_publish_repair_refreshes_stale_casts_and_permanent_passives_once() {
    let (shard, mut connection, guid, _) = fixture("equip-review-cast-migration");
    for (spell, effects) in [
        (18052, vec![(0xa3, 34, 3, 5)]),
        (21142, vec![(0xa2, 5, 0, 255)]),
        (9329, vec![(0xa3, 16, 0, 5), (0xa3, 16, 0, 5)]),
        (7598, vec![(0xa3, 2, 1, 5)]),
    ] {
        review_spell(&shard, spell, &effects, false);
        shard.assert_sql(&format!(
            "UPDATE game_spell SET duration_ms = 4294967295 WHERE spell_id = {spell}"
        ));
        shard.assert_call(
            "debug_begin_cast",
            &[&guid.to_string(), &spell.to_string(), &guid.to_string()],
        );
    }
    review_spell(&shard, 11390, &[(0xa3, 20, 3, 5)], false);
    shard.assert_sql("UPDATE game_spell SET attributes = 671088640, duration_ms = 1800000 WHERE spell_id = 11390");
    shard.assert_call(
        "debug_begin_cast",
        &[&guid.to_string(), "11390", &guid.to_string()],
    );
    let elixir_deadline = shard.query_rows(&format!(
        "SELECT expires_at FROM game_aura WHERE target_guid = {guid} AND spell_id = 11390"
    ));
    review_spell(
        &shard,
        604,
        &[(0xa6, -10, 126, 2), (0xb9, -20, 0, 0)],
        false,
    );
    shard.assert_sql(
        "UPDATE game_spell SET attributes = 65536, visual_id = 970, duration_index = 6, is_negative = true, duration_ms = 600000 WHERE spell_id = 604",
    );
    shard.assert_call(
        "debug_begin_cast",
        &[&guid.to_string(), "604", &guid.to_string()],
    );
    review_spell(&shard, 9138, &[(0xa3, 6, 0, 5), (0xa3, 6, 11, 5)], false);
    shard.assert_sql("UPDATE game_spell SET duration_ms = 4294967295 WHERE spell_id = 9138");
    shard.assert_call("debug_learn_spell", &[&guid.to_string(), "9138"]);
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = 9138"
            ))
            .len(),
        2
    );
    review_packets(&mut connection);
    shard.assert_sql(
        "UPDATE game_spell_effect SET kind = 185, p0 = 0, p0_kind = 0 WHERE spell_id = 18052",
    );
    shard.assert_sql(
        "UPDATE game_spell_effect SET kind = 185, p0 = 0, p0_kind = 0 WHERE spell_id = 21142",
    );
    shard.assert_sql(
        "UPDATE game_spell_effect SET kind = 185, p0 = 0, p0_kind = 0 WHERE spell_id = 11390",
    );
    shard.assert_sql(
        "UPDATE game_spell_effect SET kind = 185, p0 = 0, p0_kind = 0 WHERE spell_id = 604",
    );
    shard.assert_sql("UPDATE game_spell SET is_negative = false WHERE spell_id = 604");
    shard.assert_sql("UPDATE game_spell_effect SET p0 = 11 WHERE id = 37317");
    shard.assert_sql("UPDATE game_spell_effect SET p0_kind = 17 WHERE spell_id = 7598");
    shard.assert_call("debug_repair_after_publish", &[]);
    let rows = shard.query_rows(&format!("SELECT spell_id,effect_id,eff_kind,eff_p0,eff_p0_kind,amount,amount_remaining,stacks FROM game_aura WHERE target_guid = {guid}"));
    let ap = rows.iter().find(|row| row["effect_id"] == "37317").unwrap();
    assert_eq!(
        ap["eff_p0"], "11",
        "repair must replace the old combined AP field"
    );
    let crit = rows.iter().find(|row| row["spell_id"] == "7598").unwrap();
    assert_eq!(crit["amount"], "200");
    for spell in ["18052", "21142"] {
        let row = rows.iter().find(|row| row["spell_id"] == spell).unwrap();
        assert_eq!(row["eff_kind"], "185");
        assert_eq!(row["amount_remaining"], "0");
    }
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT expires_at FROM game_aura WHERE target_guid = {guid} AND spell_id = 11390"
        )),
        elixir_deadline
    );
    let dampen = shard.query_rows(&format!(
        "SELECT slot FROM game_aura WHERE target_guid = {guid} AND spell_id = 604"
    ));
    assert_eq!(dampen.len(), 2);
    assert!(dampen
        .iter()
        .all(|row| row["slot"].parse::<u8>().unwrap() < 32));
    assert_eq!(dampen[0]["slot"], dampen[1]["slot"]);
    let packets = review_packets(&mut connection);
    let mut dampen_duration = vec![dampen[0]["slot"].parse::<u8>().unwrap()];
    dampen_duration.extend(600000u32.to_le_bytes());
    assert!(
        packets.contains(&(0x137, dampen_duration)),
        "the repaired buff slot needs its remaining duration"
    );
    assert!(packets
        .iter()
        .flat_map(|(opcode, body)| super::properties::updates(*opcode, body).unwrap())
        .any(|update| update.guid == guid));
    let snapshot = shard.query_rows(&format!(
        "SELECT id,spell_id,slot,applied_at,eff_kind,eff_p0,eff_p0_kind,eff_p1,amount,amount_remaining,stacks,period_ms,next_tick_micros FROM game_aura WHERE target_guid = {guid}"
    ));
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT id,spell_id,slot,applied_at,eff_kind,eff_p0,eff_p0_kind,eff_p1,amount,amount_remaining,stacks,period_ms,next_tick_micros FROM game_aura WHERE target_guid = {guid}"
        )),
        snapshot
    );
    drop(connection);
    assert!(poll_until(POLL_TIMEOUT, || shard
        .query_rows(&format!(
            "SELECT character_guid FROM game_native_player WHERE character_guid = {guid}"
        ))
        .is_empty()));
    shard.assert_sql(&format!("UPDATE game_aura SET eff_p0_kind = 5, amount = 2 WHERE target_guid = {guid} AND spell_id = 7598"));
    shard.assert_call("debug_repair_after_publish", &[]);
    let _connection = enter(&shard, guid);
    shard.assert_call("debug_set_health", &[&guid.to_string(), "0"]);
    shard.assert_call("debug_set_health", &[&guid.to_string(), "1"]);
    let restored = shard.query_rows(&format!(
        "SELECT amount FROM game_aura WHERE target_guid = {guid} AND spell_id = 7598"
    ));
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0]["amount"], "200");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn equip_review_15327_and_9329_send_fractional_thrown_damage_for_real_rogue_agility() {
    let (shard, mut connection, guid, _) = fixture("equip-review-thrown-agility");
    let bytes = shard.query_rows(&format!(
        "SELECT unit_bytes_0 FROM game_world_entity WHERE guid = {guid}"
    ))[0]["unit_bytes_0"]
        .parse::<u32>()
        .unwrap();
    let bytes = (bytes & !0xff00) | (4 << 8);
    shard.assert_sql(&format!(
        "UPDATE game_character SET class = 4, level = 60 WHERE guid = {guid}"
    ));
    shard.assert_sql(&format!("UPDATE game_world_entity SET unit_bytes_0 = {bytes}, level = 60, agility = 130 WHERE guid = {guid}"));
    shard.assert_sql("UPDATE game_item_template SET class = 2, subclass = 16, inventory_type = 25, damage_min = 23.0, damage_max = 43.0, delay_ms = 1800, required_skill = 0 WHERE entry = 25");
    grant(&shard, guid, 25, 1, 17);
    shard.assert_call("debug_repair_after_publish", &[]);
    review_spell(&shard, 9329, &[(0xa3, 16, 0, 5), (0xa3, 16, 11, 5)], true);
    let packets = review_equip(&shard, &mut connection, guid, 9329);
    let fields: std::collections::BTreeMap<_, _> = packets
        .iter()
        .flat_map(|(opcode, body)| super::properties::updates(*opcode, body).unwrap())
        .filter(|update| update.guid == guid)
        .flat_map(|update| update.fields)
        .collect();
    assert_eq!(ranged_ap_base(&shard, guid), 180);
    assert!(!fields.contains_key(&168));
    assert_eq!(fields[&169], 16);
    assert!((f32::from_bits(fields[&171]) - 48.2).abs() < 0.0001);
    assert!((f32::from_bits(fields[&172]) - 68.2).abs() < 0.0001);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn equip_review_7598_ranged_crit_uses_the_ranged_weapon_skill() {
    let (shard, mut connection, guid, _) = fixture("equip-review-ranged-crit-skill");
    shard.assert_call("debug_set_level", &[&guid.to_string(), "60"]);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET agility = 100 WHERE guid = {guid}"
    ));
    shard.assert_sql("UPDATE game_item_template SET class = 2, subclass = 16, inventory_type = 25, damage_min = 23.0, damage_max = 43.0, delay_ms = 1800, required_skill = 0 WHERE entry = 25");
    grant(&shard, guid, 25, 1, 17);
    shard.assert_call("debug_set_skill", &[&guid.to_string(), "162", "300"]);
    shard.assert_call("debug_set_skill", &[&guid.to_string(), "176", "295"]);
    review_spell(&shard, 7598, &[(0xa3, 2, 1, 17)], true);
    let fields = |packets: Vec<(u16, Vec<u8>)>| -> std::collections::BTreeMap<_, _> {
        packets
            .iter()
            .flat_map(|(opcode, body)| super::properties::updates(*opcode, body).unwrap())
            .filter(|update| update.guid == guid)
            .flat_map(|update| update.fields)
            .collect()
    };
    let equipped = fields(review_equip(&shard, &mut connection, guid, 7598));
    assert_eq!(f32::from_bits(equipped[&1109]), 7.0);
    assert_eq!(
        f32::from_bits(equipped[&1110]),
        6.8,
        "ranged crit must use thrown skill 295, not unarmed skill 300"
    );
    shard.assert_call("debug_set_skill", &[&guid.to_string(), "176", "300"]);
    let trained = fields(review_packets(&mut connection));
    assert_eq!(f32::from_bits(trained[&1110]), 7.0);
}

fn use_item_frame(bag_slot: u8, spell_index: u8) -> Vec<u8> {
    targeted_use_frame(
        bag_slot,
        spell_index,
        SpellCastTargets_SpellCastTargetFlags::default(),
    )
}

fn targeted_use_frame(
    bag_slot: u8,
    spell_index: u8,
    target_flags: SpellCastTargets_SpellCastTargetFlags,
) -> Vec<u8> {
    let mut frame = Vec::new();
    CMSG_USE_ITEM {
        bag_index: 255,
        bag_slot,
        spell_index,
        targets: SpellCastTargets { target_flags },
    }
    .write_unencrypted_client(&mut std::io::Cursor::new(&mut frame))
    .unwrap();
    frame[6..].to_vec()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn bank_bag_use_requires_a_carried_copy_and_spends_the_selected_stack() {
    let (shard, mut connection, guid, _) = fixture("item-use-bank-bag");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET bonding = 3, spellid_1 = {USE}, spelltrigger_1 = 0, spellcharges_1 = -1, spellcategory_1 = 0 WHERE entry = {FIXTURE_JERKY}"
    ));
    let (_, banked) = super::buy_in_slot::grant_in_bank_bag(&shard, guid, FIXTURE_JERKY, 2);
    let mut frame = use_item_frame(35, 0);
    frame[0] = 63;
    let state = |item: u64| {
        shard.query_rows(&format!(
            "SELECT soulbound, stack_count FROM game_item_instance WHERE guid = {item}"
        ))
    };
    let mut invalid = frame.clone();
    invalid[2] = 5;
    let mut missing = vec![0x17]; // EQUIP_ERR_ITEM_NOT_FOUND names the selected stack.
    missing.extend(banked.to_le_bytes());
    missing.extend([0; 9]);
    assert_eq!(request(&mut connection, 0xab, invalid), [(0x112, missing)]);
    assert_eq!(state(banked)[0]["soulbound"], "false");

    let refused = request(&mut connection, 0xab, frame.clone());
    assert!(
        refused.contains(&(
            0x130,
            lyracore_protocol::codec::build_cast_result_failed(USE, 0x28)
        )),
        "{refused:?}"
    );
    assert_eq!(state(banked)[0]["soulbound"], "true");
    assert_eq!(state(banked)[0]["stack_count"], "2");

    let carried = grant(&shard, guid, FIXTURE_JERKY, 1, 23);
    let cast = request(&mut connection, 0xab, frame);
    assert!(cast.iter().any(|(opcode, _)| *opcode == 0x132), "{cast:?}");
    assert_eq!(state(banked)[0]["stack_count"], "1");
    assert_eq!(state(carried)[0]["stack_count"], "1");
    assert_eq!(state(carried)[0]["soulbound"], "false");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn item_use_checks_equipment_and_spell_slot_before_reporting_the_required_level() {
    let (shard, mut connection, guid, _) = fixture("item-use-eligibility");
    let ring = grant(&shard, guid, ITEM, 1, 23);
    let mut missing = vec![23]; // EQUIP_ERR_ITEM_NOT_FOUND
    missing.extend(ring.to_le_bytes());
    missing.extend([0; 9]);
    let missing = vec![(0x112, missing)];
    assert_eq!(
        request(&mut connection, 0xab, use_item_frame(23, 4)),
        missing
    );

    equip(&mut connection, 23);
    assert_effect(&shard, guid, 1);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET required_level = 60 WHERE entry = {ITEM}"
    ));
    let before = inventory(&shard, guid);
    // Slot zero is on-equip, one is empty, and five is past the last slot.
    for index in [0, 1, 5, u8::MAX] {
        assert_eq!(
            request(&mut connection, 0xab, use_item_frame(10, index)),
            missing
        );
    }
    let mut level = vec![1]; // EQUIP_ERR_CANT_EQUIP_LEVEL_I
    level.extend(60u32.to_le_bytes());
    level.extend(ring.to_le_bytes());
    level.extend([0; 9]);
    assert_eq!(
        request(&mut connection, 0xab, use_item_frame(10, 4)),
        vec![(0x112, level)]
    );
    // The warrior has not learned plate. Proficiency precedes binding and cooldown.
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET required_level = 1, subclass = 4, bonding = 3 WHERE entry = {ITEM}"
    ));
    let mut proficiency = vec![8]; // EQUIP_ERR_NO_REQUIRED_PROFICIENCY
    proficiency.extend(ring.to_le_bytes());
    proficiency.extend([0; 9]);
    assert_eq!(
        request(&mut connection, 0xab, use_item_frame(10, 4)),
        vec![(0x112, proficiency)]
    );
    assert_eq!(inventory(&shard, guid), before);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refused_cast_binds_the_item_without_spending_another_charge() {
    let (shard, mut connection, guid, _) = fixture("item-use-bind-refused");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET bonding = 3, max_stack = 1, spellid_1 = {USE}, spelltrigger_1 = 0, spellcharges_1 = 1 WHERE entry = {FIXTURE_JERKY}"
    ));
    let item = grant(&shard, guid, FIXTURE_JERKY, 1, 23);
    shard.insert_row(
        "game_item_spell_charges",
        &[("item_guid", &item), ("owner_guid", &guid), ("spent", &1)],
    );
    let state = || {
        shard.query_rows(&format!(
            "SELECT soulbound, stack_count FROM game_item_instance WHERE guid = {item}"
        ))
    };
    assert_eq!(state()[0]["soulbound"], "false");
    let packets = request(&mut connection, 0xab, use_item_frame(23, 0));
    assert!(
        packets.contains(&(
            0x130,
            lyracore_protocol::codec::build_cast_result_failed(USE, 0x44)
        )),
        "{packets:?}"
    );
    assert!(!packets.iter().any(|(opcode, _)| *opcode == 0x132));
    assert_eq!(state()[0]["soulbound"], "true");
    assert_eq!(state()[0]["stack_count"], "1");
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT spent FROM game_item_spell_charges WHERE item_guid = {item}"
        ))[0]["spent"],
        "1"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn sitting_refuses_the_paid_cast_and_first_item_slot_but_allows_the_trigger() {
    let (shard, mut connection, guid, _) = fixture("seated-spell-and-item");
    let item = two_spell_consumable(&shard, guid);
    shard.assert_call("debug_learn_spell", &[&guid.to_string(), &USE.to_string()]);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_time_ms = 1500, cost = 105 WHERE spell_id = {USE}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET power = 200, max_power = 200 WHERE guid = {guid}"
    ));
    request(&mut connection, 0x101, 1u32.to_le_bytes().to_vec());
    let mut cast = USE.to_le_bytes().to_vec();
    cast.extend([0, 0]);
    let refused = (
        0x130,
        lyracore_protocol::codec::build_cast_result_failed(USE, 62),
    );
    assert_eq!(
        request(&mut connection, 0x12e, cast),
        std::slice::from_ref(&refused)
    );
    let packets = request(&mut connection, 0xab, use_item_frame(23, 0));
    assert!(packets.contains(&refused), "{packets:?}");
    assert!(shard
        .query_rows(&format!(
            "SELECT spell_id FROM game_pending_cast WHERE caster_guid = {guid}"
        ))
        .is_empty());
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT power FROM game_world_entity WHERE guid = {guid}"
        ))[0]["power"],
        "200"
    );
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT stack_count FROM game_item_instance WHERE guid = {item}"
        ))[0]["stack_count"],
        "1"
    );
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = {EQUIP}"
            ))
            .len(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn two_on_use_spells_apply_both_auras_and_spend_one_item() {
    let (shard, mut connection, guid, _) = fixture("item-use-multiple");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = 0 WHERE spell_id = {EQUIP}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 5, spellid_1 = {USE}, spelltrigger_1 = 0, spellcharges_1 = -1, spellid_2 = {FORM}, spelltrigger_2 = 1, spellid_5 = {EQUIP}, spelltrigger_5 = 0 WHERE entry = {FIXTURE_JERKY}"
    ));
    let item = grant(&shard, guid, FIXTURE_JERKY, 2, 23);
    let packets = request(&mut connection, 0xab, use_item_frame(23, 4));
    for (spell, count) in [(USE, 1), (FORM, 0), (EQUIP, 1)] {
        assert_eq!(
            shard
                .query_rows(&format!(
                    "SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = {spell}"
                ))
                .len(),
            count,
            "spell {spell}: {packets:?}"
        );
    }
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT stack_count FROM game_item_instance WHERE guid = {item}"
        ))[0]["stack_count"],
        "1"
    );
}

fn two_spell_consumable(shard: &Standalone, guid: u64) -> u64 {
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = 0, range_yd = 30 WHERE spell_id = {EQUIP}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET spellid_1 = {USE}, spelltrigger_1 = 0, spellcharges_1 = -1, spellid_2 = {EQUIP}, spelltrigger_2 = 0 WHERE entry = {FIXTURE_JERKY}"
    ));
    grant(shard, guid, FIXTURE_JERKY, 1, 23)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_later_script_sees_the_casting_item_after_its_last_charge() {
    use lyracore_shared::spell::taxonomy::{A_INERT, E_SCRIPTED, T_SELF};

    let (shard, mut connection, guid, _) = fixture("item-use-trigger-script");
    let item = two_spell_consumable(&shard, guid);
    // The mechanical summon script only casts 19804 when it has a casting item.
    // Give its child a visible marker instead of summoning a creature.
    for (id, kind) in [(23074u32, E_SCRIPTED), (19804, A_INERT)] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &"Mechanical summon fixture"),
                ("duration_ms", &1000),
                ("school_mask", &1),
                ("spell_level", &1),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &lyracore_package_delta::packed_spell_effect_id(id, 0)),
                ("spell_id", &id),
                ("kind", &kind),
                ("target", &T_SELF),
            ],
        );
    }
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET spellid_2 = 23074 WHERE entry = {FIXTURE_JERKY}"
    ));
    let packets = request(&mut connection, 0xab, use_item_frame(23, 0));
    assert!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_item_instance WHERE guid = {item}"
            ))
            .is_empty(),
        "{packets:?}"
    );
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = 19804"
            ))
            .len(),
        1,
        "{packets:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_later_opener_uses_the_selected_lockbox_and_the_consumed_key() {
    use lyracore_shared::spell::taxonomy::{E_OPEN_LOCK, T_SCRIPTED};
    use wow_world_messages::vanilla::SpellCastTargets_SpellCastTargetFlags_Item as Target;
    use wow_world_messages::Guid;

    let (shard, mut connection, guid, _) = fixture("item-use-trigger-key");
    let key = two_spell_consumable(&shard, guid);
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET kind = {E_OPEN_LOCK}, target = {T_SCRIPTED} WHERE spell_id = {EQUIP}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET lock_id = 900503 WHERE entry = {ITEM}"
    ));
    shard.insert_row(
        "game_lock",
        &[
            ("id", &900_503),
            ("lock_id", &900_503),
            ("index", &0),
            ("kind", &1),
            ("property", &FIXTURE_JERKY),
        ],
    );
    let lockbox = grant(&shard, guid, ITEM, 1, 24);
    let flags = SpellCastTargets_SpellCastTargetFlags::new_item(Target::Item {
        item: Guid::new(lockbox),
    });
    let packets = request(&mut connection, 0xab, targeted_use_frame(23, 0, flags));
    assert!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_item_instance WHERE guid = {key}"
            ))
            .is_empty(),
        "{packets:?}"
    );
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT unlocked FROM game_item_dynflags WHERE item_guid = {lockbox}"
        ))[0]["unlocked"],
        "true",
        "{packets:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_later_ground_area_uses_the_point_ignored_by_the_first_spell() {
    use lyracore_shared::spell::taxonomy::T_GROUND_AREA;
    use wow_world_messages::vanilla::{
        SpellCastTargets_SpellCastTargetFlags_DestLocation as Point, Vector3d,
    };

    let (shard, mut connection, guid, _) = fixture("item-use-trigger-ground");
    two_spell_consumable(&shard, guid);
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET target = {T_GROUND_AREA}, radius_yd = 3.0 WHERE spell_id = {EQUIP}"
    ));
    let at = &shard.query_rows(&format!(
        "SELECT x, y, z FROM game_world_entity WHERE guid = {guid}"
    ))[0];
    let x = at["x"].parse::<f32>().unwrap() + 4.0;
    let y = at["y"].parse::<f32>().unwrap() - 2.0;
    let z = at["z"].parse::<f32>().unwrap();
    let flags = SpellCastTargets_SpellCastTargetFlags::new_dest_location(Point {
        destination: Vector3d { x, y, z },
    });
    let packets = request(&mut connection, 0xab, targeted_use_frame(23, 0, flags));
    let areas = shard.query_rows(&format!(
        "SELECT x, y, z FROM game_ground_area WHERE caster_guid = {guid} AND spell_id = {EQUIP}"
    ));
    assert_eq!(areas.len(), 1, "{packets:?}");
    for (axis, expected) in [("x", x), ("y", y), ("z", z)] {
        assert_eq!(areas[0][axis].parse::<f32>().unwrap(), expected);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_item_places_its_transmitted_object_at_the_advertised_point() {
    use lyracore_shared::spell::taxonomy::E_SUMMON_OBJECT;
    use wow_world_messages::vanilla::{
        SpellCastTargets_SpellCastTargetFlags_DestLocation as Point, Vector3d,
    };

    let (shard, mut connection, guid, _) = fixture("item-transmitted-object");
    two_spell_consumable(&shard, guid);
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &19586),
            ("type_id", &5),
            ("name", &"Flying machine"),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET visual_id = 1, range_yd = 30 WHERE spell_id = {USE}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET kind = {E_SUMMON_OBJECT}, p_0 = 19586 WHERE spell_id = {USE}"
    ));
    let at = &shard.query_rows(&format!(
        "SELECT x, y, z FROM game_world_entity WHERE guid = {guid}"
    ))[0];
    let x = at["x"].parse::<f32>().unwrap() + 4.0;
    let y = at["y"].parse::<f32>().unwrap() - 2.0;
    let z = at["z"].parse::<f32>().unwrap();
    let flags = SpellCastTargets_SpellCastTargetFlags::new_dest_location(Point {
        destination: Vector3d { x, y, z },
    });
    let packets = request(&mut connection, 0xab, targeted_use_frame(23, 0, flags));
    let point = [x, y, z]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    assert!(
        packets
            .iter()
            .any(|(op, body)| *op == 306 && body.ends_with(&point)),
        "{packets:?}"
    );
    let areas =
        shard.query_rows("SELECT x, y, z FROM game_gameobject WHERE template_entry = 19586");
    assert_eq!(areas.len(), 1, "{packets:?}");
    for (axis, expected) in [("x", x), ("y", y), ("z", z)] {
        assert_eq!(areas[0][axis].parse::<f32>().unwrap(), expected);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_item_use_with_no_charges_left_answers_no_charges_remain_and_the_client_sees_each_charge() {
    let (shard, mut connection, guid, _) = fixture("item-use-no-charges");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 1, spellid_1 = {USE}, spelltrigger_1 = 0, spellcharges_1 = 1, spellcategory_1 = 0 WHERE entry = {FIXTURE_JERKY}"
    ));
    let jerky = grant(&shard, guid, FIXTURE_JERKY, 1, 23);

    // A full pool refuses the cast without consuming the only charge.
    use lyracore_shared::spell::taxonomy::{E_ENERGIZE, E_HEAL, P_POWER_TYPE};
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 100, max_health = 100, power = 1000, max_power = 1000 WHERE guid = {guid}"
    ));
    for (kind, failure) in [(E_HEAL, 0x01), (E_ENERGIZE, 0x02)] {
        shard.assert_sql(&format!(
            "UPDATE game_spell_effect SET kind = {kind}, p0 = 1, p0_kind = {P_POWER_TYPE} WHERE spell_id = {USE}"
        ));
        assert_eq!(
            request(&mut connection, 0xab, use_item_frame(23, 0)),
            vec![(
                0x130,
                lyracore_protocol::codec::build_cast_result_failed(USE, failure)
            )]
        );
    }
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET kind = 162, p0 = 2, p0_kind = 1 WHERE spell_id = {USE}"
    ));
    let packets = request(&mut connection, 0xab, use_item_frame(23, 0));
    let charge_words_after_use = packets
        .iter()
        .filter(|(opcode, _)| *opcode == 0xa9)
        .flat_map(|(_, body)| lyracore_protocol::codec::values_mask::parse_values_updates(body))
        .find(|update| update.guid == jerky)
        .map(|update| update.fields);
    assert_eq!(charge_words_after_use, Some(vec![(16, 0)]), "{packets:?}");

    advance(&shard, 2000);
    assert_eq!(
        request(&mut connection, 0xab, use_item_frame(23, 0)),
        vec![(
            0x130,
            lyracore_protocol::codec::build_cast_result_failed(USE, 0x44)
        )]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_level_one_warrior_drinks_one_elixir_and_gains_its_level_seven_buff() {
    let (shard, mut connection, guid, _) = stage("item-use-elixir");
    for statement in super::inventory_world::STATEMENTS {
        shard.assert_sql(statement);
    }
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT level FROM game_world_entity WHERE guid = {guid}"
        ))[0]["level"],
        "1"
    );
    let item = grant(&shard, guid, 2454, 2, 23);
    let packets = request(&mut connection, 0xab, use_item_frame(23, 0));
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT stack_count FROM game_item_instance WHERE guid = {item}"
        ))[0]["stack_count"],
        "1",
        "{packets:?}"
    );
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = 2367"
            ))
            .len(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_shapeshifted_user_binds_but_cannot_use_a_bag_item_and_can_use_an_equipped_ring() {
    let (shard, mut connection, guid, _) = fixture("item-use-form");
    shard.assert_call("debug_seed_druid_forms", &[]);
    shard.assert_call("debug_learn_spell", &[&guid.to_string(), &FORM.to_string()]);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET bonding = 3 WHERE entry = {ITEM}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET bonding = 3, spellid_1 = {USE}, spelltrigger_1 = 0, spellcharges_1 = -1, spellid_2 = {FORM}, spelltrigger_2 = 0 WHERE entry = {FIXTURE_JERKY}"
    ));
    let ring = grant(&shard, guid, ITEM, 1, 23);
    equip(&mut connection, 23);
    let jerky = grant(&shard, guid, FIXTURE_JERKY, 1, 23);
    let bound = |item: u64| {
        shard.query_rows(&format!(
            "SELECT soulbound FROM game_item_instance WHERE guid = {item}"
        ))[0]["soulbound"]
            == "true"
    };
    shard.assert_sql(&format!(
        "UPDATE game_spell SET duration_ms = 4294967295 WHERE spell_id = {FORM}"
    ));
    advance(&shard, 30000);
    enter_fixture_form(&shard, guid, 1);
    advance(&shard, 2000);
    assert!(!bound(ring));
    request(&mut connection, 0xab, use_item_frame(23, 5));
    assert!(
        !bound(jerky),
        "an invalid spell slot must not bind the item"
    );
    let packets = request(&mut connection, 0xab, use_item_frame(23, 1));
    let mut unchanged = vec![0x3b]; // EQUIP_ERR_NONE
    unchanged.extend(jerky.to_le_bytes());
    unchanged.extend([0; 9]);
    assert_eq!(
        packets
            .iter()
            .filter(|(opcode, _)| *opcode == 0x112 || *opcode == 0x130)
            .cloned()
            .collect::<Vec<_>>(),
        vec![
            (0x112, unchanged),
            (
                0x130,
                lyracore_protocol::codec::build_cast_result_failed(FORM, 0x4a)
            )
        ]
    );
    assert!(bound(jerky));
    assert!(!packets.iter().any(|(opcode, _)| *opcode == 0x132));
    let packets = request(&mut connection, 0xab, use_item_frame(10, 4));
    assert!(
        packets.iter().any(|(opcode, _)| *opcode == 0x132),
        "{packets:?}"
    );
    assert!(bound(ring));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_immediate_product_needs_its_own_slot_before_the_last_charge_disappears() {
    use lyracore_shared::spell::taxonomy::{E_CREATE_ITEM, T_SELF};
    let (shard, mut connection, guid, _) = fixture("create-before-last-charge");
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {guid}"
    ));
    shard.assert_sql(&format!("UPDATE game_item_template SET spellid_1 = {USE}, spelltrigger_1 = 0, spellcharges_1 = -1, spellcategory_1 = 0 WHERE entry = {FIXTURE_JERKY}"));
    shard.assert_sql(&format!("UPDATE game_spell_effect SET kind = {E_CREATE_ITEM}, target = {T_SELF}, base_points = 1, p0 = {ITEM} WHERE spell_id = {USE}"));
    let source = grant(&shard, guid, FIXTURE_JERKY, 1, 23);
    shard.assert_call(
        "debug_grant_item",
        &[&guid.to_string(), &ITEM.to_string(), "15"],
    );
    let refused = request(&mut connection, 0xab, use_item_frame(23, 0));
    assert!(refused.iter().any(|p| p.0 == 0x112), "{refused:?}");
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_item_instance WHERE guid = {source}"
            ))
            .len(),
        1
    );
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {guid} AND slot = 38"
    ));
    let packets = request(&mut connection, 0xab, use_item_frame(23, 0));
    let order: Vec<_> = packets
        .iter()
        .map(|p| p.0)
        .filter(|op| matches!(*op, 0x166 | 0xaa))
        .collect();
    assert_eq!(order, [0x166, 0xaa], "{packets:?}");
    let slots = shard.query_rows(&format!(
        "SELECT slot FROM game_item_instance WHERE owner_guid = {guid} AND entry = {ITEM}"
    ));
    assert_eq!(slots.len(), 15);
    assert!(slots.iter().any(|row| row["slot"] == "38"));
    assert!(shard
        .query_rows(&format!(
            "SELECT guid FROM game_item_instance WHERE guid = {source}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn market_row_key_opens_the_button_and_names_the_postbox_on_both_packets() {
    check_key_opening("market-row-key", 17432, 176346, 1079, 13302, 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn dead_tooths_key_names_the_strongbox_on_start_and_hits_it_after_five_seconds() {
    check_key_opening("strongbox-key", 8517, 85563, 239, 6783, 3);
}

fn check_key_opening(name: &str, spell: u32, entry: u32, lock: u32, key: u32, kind: u8) {
    use lyracore_protocol::codec::{build_cast_result_ok, write_packed_guid_u64};
    use lyracore_shared::spell::taxonomy::{E_OPEN_LOCK, T_GAMEOBJECT};
    use wow_world_messages::{
        vanilla::SpellCastTargets_SpellCastTargetFlags_Gameobject as Target, Guid,
    };
    let (shard, mut connection, guid, _) = fixture(name);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &"Opening"),
            ("cast_time_ms", &5000),
            ("required_targets", &0x4000u32),
            ("allowed_targets", &0x5810u32),
            ("range_yd", &5),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            (
                "id",
                &lyracore_package_delta::packed_spell_effect_id(spell, 0),
            ),
            ("spell_id", &spell),
            ("kind", &E_OPEN_LOCK),
            ("target", &T_GAMEOBJECT),
            ("p_1", &59),
        ],
    );
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &key),
            ("name", &"Fixture key"),
            ("max_stack", &1),
            ("spellid_1", &spell),
            ("spellcharges_1", &-1),
        ],
    );
    shard.insert_row(
        "game_lock",
        &[
            ("id", &lock),
            ("lock_id", &lock),
            ("kind", &1),
            ("property", &key),
        ],
    );
    // The Ancient Brazier rolls a quest drop invisible to this opener.
    let empty = entry == 20807;
    let money = u32::from(!empty);
    if empty {
        shard.insert_row(
            "game_gameobject_loot",
            &[
                ("id", &3315),
                ("loot_id", &3315),
                ("item_entry", &FIXTURE_JERKY),
                ("chance_bp", &10000),
                ("count", &1),
                ("quest_only", &true),
            ],
        );
    }
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &entry),
            ("type_id", &kind),
            ("name", &"Locked object"),
            ("flags", &if empty { 4u32 } else { 0 }),
            ("data_1", &if empty { 3315 } else { 0 }),
            ("money_min", &money),
            ("money_max", &money),
            ("lock_id", &lock),
        ],
    );
    shard.assert_call(
        "debug_spawn_gameobject_at_feet",
        &[&guid.to_string(), &entry.to_string(), "1.0"],
    );
    let object = lyracore_package_delta::packed_gameobject_spawn_guid(entry);
    let wire = object | (u64::from(entry) << 24);
    let item = grant(&shard, guid, key, 1, 23);
    let flags = SpellCastTargets_SpellCastTargetFlags::new_gameobject(Target::Gameobject {
        gameobject: Guid::new(wire),
    });
    let start = request(&mut connection, 0xab, targeted_use_frame(23, 0, flags));
    assert!(start.iter().any(|p| p.0 == 0x131), "{start:?}");
    assert!(!start.iter().any(|p| matches!(p.0, 304 | 306)));
    advance(&shard, 5000);
    let packets = super::buy_in_slot::delivered_while(&mut connection, start, |p| {
        !p.iter()
            .any(|p| p.0 == if kind == 3 { 0x160 } else { 0x132 })
            || (empty
                && !p
                    .iter()
                    .any(|p| p.0 == 170 && p.1.starts_with(&item.to_le_bytes())))
    });
    assert!(
        packets.contains(&(0x130, build_cast_result_ok(spell))),
        "{packets:?}"
    );
    assert_item_launch(&packets, item, guid, spell);
    let order: Vec<_> = packets
        .iter()
        .map(|p| p.0)
        .filter(|op| matches!(*op, 304..=306))
        .collect();
    assert_eq!(order, [305, 304, 306]);
    if kind == 3 {
        let loot = &packets
            .iter()
            .find(|p| p.0 == 0x160)
            .expect("strongbox loot")
            .1;
        assert_eq!(&loot[..8], &wire.to_le_bytes());
        assert_eq!(loot[8], 2);
    }
    let mut suffix = 0x800u16.to_le_bytes().to_vec();
    write_packed_guid_u64(&mut suffix, wire);
    let mut timer = 5000u32.to_le_bytes().to_vec();
    timer.extend(&suffix);
    assert!(
        packets.iter().any(|p| p.0 == 305 && p.1.ends_with(&timer)),
        "{packets:?}"
    );
    let mut hit = vec![1];
    hit.extend(wire.to_le_bytes());
    hit.push(0);
    hit.extend(suffix);
    assert!(
        packets.iter().any(|p| p.0 == 306 && p.1.ends_with(&hit)),
        "{packets:?}"
    );
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT go_guid FROM game_gameobject_unlocked WHERE go_guid = {object}"
            ))
            .len(),
        1
    );
    assert!(shard
        .query_rows(&format!(
            "SELECT guid FROM game_item_instance WHERE guid = {item}"
        ))
        .is_empty());
    if empty {
        let visible: Vec<_> = packets
            .into_iter()
            .filter(|p| matches!(p.0, 352 | 170))
            .collect();
        assert_eq!(
            visible,
            [
                lyracore_protocol::codec::build_loot_response_raw(wire, 2, 0, &[]),
                (170, item.to_le_bytes().to_vec()),
            ]
        );
        let released = request(&mut connection, 0x15f, wire.to_le_bytes().to_vec());
        assert!(
            released.contains(&(170, wire.to_le_bytes().to_vec())),
            "{released:?}"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn crimson_snake_adds_the_minion_point_at_launch_and_logs_the_spawned_pet() {
    use lyracore_protocol::codec::{build_execute_log, ExecuteLog};
    use lyracore_shared::spell::taxonomy::{E_SUMMON_CRITTER, P_ENTRY, T_SELF};
    let (shard, mut connection, guid, _) = fixture("item-crimson-snake");
    let spell = 10717u32;
    let entry = 7567u32;
    shard.insert_row(
        "game_creature_template",
        &[
            ("entry", &entry),
            ("name", &"Crimson Snake"),
            ("display_id", &1),
            ("level", &1),
            ("health", &10),
            ("faction_template", &35),
            ("creature_type", &8),
            ("scale", &1),
            ("base_attack_time_ms", &2000),
            ("max_level", &1),
            ("max_level_health", &10),
        ],
    );
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &"Summon Crimson Snake"),
            ("first_unit_target", &32u32),
            ("cast_time_ms", &100),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            (
                "id",
                &lyracore_package_delta::packed_spell_effect_id(spell, 0),
            ),
            ("spell_id", &spell),
            ("kind", &E_SUMMON_CRITTER),
            ("target", &T_SELF),
            ("p_0_kind", &P_ENTRY),
            ("p_0", &entry),
        ],
    );
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &10392),
            ("name", &"Crimson Snake"),
            ("max_stack", &1),
            ("spellid_1", &spell),
        ],
    );
    let item = grant(&shard, guid, 10392, 1, 23);
    let at = &shard.query_rows(&format!(
        "SELECT x,y,z FROM game_world_entity WHERE guid = {guid}"
    ))[0];
    let mut owner_position = Vec::new();
    let mut target = 64u16.to_le_bytes().to_vec();
    for axis in ["x", "y", "z"] {
        let value = at[axis].parse::<f32>().unwrap();
        owner_position.extend(value.to_le_bytes());
        // No map geometry or display metadata in this fixture. The collision path
        // ends one default collision height above the caster.
        target.extend((if axis == "z" { value + 2.0 } else { value }).to_le_bytes());
    }
    let start = request(&mut connection, 0xab, use_item_frame(23, 0));
    assert!(
        start
            .iter()
            .any(|(op, b)| *op == 305 && b.ends_with(&[0, 0])),
        "{start:?}"
    );
    advance(&shard, 100);
    let packets = super::buy_in_slot::delivered_while(&mut connection, start, |p| {
        // The pet turns at creation and follows after matching the owner's speed.
        !p.iter().skip_while(|p| p.0 != 766).any(|p| p.0 == 221)
    });
    assert_item_launch(&packets, item, guid, spell);
    assert!(
        packets
            .iter()
            .any(|(op, b)| *op == 306 && b.ends_with(&target)),
        "{packets:?}"
    );
    let pets = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE owner_guid = {guid} AND entry = {entry}"
    ));
    assert_eq!(pets.len(), 1);
    let pet = pets[0]["guid"].parse().unwrap();
    let position = &shard.query_rows(&format!(
        "SELECT x,y FROM game_world_entity WHERE guid = {pet}"
    ))[0];
    let offset =
        |key: &str| position[key].parse::<f32>().unwrap() - at[key].parse::<f32>().unwrap();
    assert!(offset("x").hypot(offset("y")) > 2.0);
    let order: Vec<_> = packets
        .iter()
        .filter(|p| matches!(p.0, 221 | 588 | 766))
        .map(|p| p.0)
        .collect();
    assert_eq!(order, [221, 588, 766, 221], "{packets:?}");
    let mut mover = Vec::new();
    lyracore_protocol::codec::write_packed_guid_u64(&mut mover, pet);
    let mut moves = packets.iter().filter(|p| p.0 == 221);
    assert!(moves.next().unwrap().1.starts_with(&mover));
    let follow = &moves.next().unwrap().1;
    assert!(follow.starts_with(&mover));
    // Without a walk mesh the follower uses the owner's safe position.
    assert!(follow.ends_with(&owner_position), "{follow:?}");
    let speed = &packets.iter().find(|p| p.0 == 766).unwrap().1;
    assert!(speed.ends_with(&7f32.to_le_bytes()));
    assert!(
        packets.contains(&(
            588,
            build_execute_log(
                guid,
                spell,
                &[(
                    0,
                    ExecuteLog::Target {
                        effect: 97,
                        guid: pet
                    }
                )]
            )
        )),
        "{packets:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_explicit_self_target_survives_a_timed_cast() {
    let (shard, mut connection, guid, _) = fixture("explicit-self");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_time_ms = 100 WHERE spell_id = {USE}"
    ));
    shard.assert_call("debug_learn_spell", &[&guid.to_string(), &USE.to_string()]);
    let mut target = 2u16.to_le_bytes().to_vec();
    lyracore_protocol::codec::write_packed_guid_u64(&mut target, guid);
    let mut body = USE.to_le_bytes().to_vec();
    body.extend_from_slice(&target);
    let start = request(&mut connection, 0x12e, body);
    assert!(
        start
            .iter()
            .any(|(op, b)| *op == 305 && b.ends_with(&target)),
        "{start:?}"
    );
    advance(&shard, 100);
    let packets = super::buy_in_slot::delivered_while(&mut connection, start, |p| {
        !p.iter().any(|(op, _)| *op == 306)
    });
    assert!(
        packets
            .iter()
            .any(|(op, b)| *op == 306 && b.ends_with(&target)),
        "{packets:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn agility_scroll_acknowledges_once_before_go_and_destroys_before_slot_clear() {
    use lyracore_shared::spell::taxonomy::{A_MOD_STAT, P_STAT_ID, T_TARGET_ALLY};
    let (shard, mut connection, guid, _) = fixture("scroll-ack");
    let spell = 8117u32;
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &"Agility"),
            ("duration_ms", &1800000u32),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            (
                "id",
                &lyracore_package_delta::packed_spell_effect_id(spell, 0),
            ),
            ("spell_id", &spell),
            ("kind", &A_MOD_STAT),
            ("target", &T_TARGET_ALLY),
            ("base_points", &13),
            ("p_0_kind", &P_STAT_ID),
            ("p_0", &1),
        ],
    );
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &4425),
            ("name", &"Scroll of Agility III"),
            ("max_stack", &5),
            ("spellid_1", &spell),
            ("spellcharges_1", &-1),
        ],
    );
    let item = grant(&shard, guid, 4425, 1, 23);
    let packets = request(&mut connection, 0xab, use_item_frame(23, 0));
    assert_item_launch(&packets, item, guid, spell);
    let sequence: Vec<_> = packets
        .iter()
        .map(|p| p.0)
        .filter(|op| matches!(op, 304..=306))
        .collect();
    assert_eq!(sequence, [305, 304, 306], "{packets:?}");
    assert!(packets.contains(&(304, lyracore_protocol::codec::build_cast_result_ok(spell))));
    assert_removal_order(&packets, guid, item);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_filled_etched_phial_douses_the_ancient_brazier() {
    check_key_opening("dousing-brazier", 6805, 20807, 98, 5868, 3);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_warrior_can_drink_great_rage_in_combat() {
    use lyracore_shared::spell::taxonomy::{E_ENERGIZE, P_POWER_TYPE, T_SELF};
    let (shard, mut connection, guid, _) = stage("great-rage");
    let spell = 6613u32;
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &"Great Rage"),
            ("attributes", &738197504u32),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            (
                "id",
                &lyracore_package_delta::packed_spell_effect_id(spell, 0),
            ),
            ("spell_id", &spell),
            ("kind", &E_ENERGIZE),
            ("target", &T_SELF),
            ("base_points", &300),
            ("die_sides", &301),
            ("p_0", &1),
            ("p_0_kind", &P_POWER_TYPE),
        ],
    );
    // World 46417908, item_template 5633. The importer preserves -1 as all race bits.
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &5633),
            ("name", &"Great Rage Potion"),
            ("class", &0),
            ("subclass", &0),
            ("display_id", &15791),
            ("quality", &1),
            ("inventory_type", &0),
            ("item_level", &35),
            ("buy_count", &1),
            ("buy_price", &600),
            ("sell_price", &150),
            ("max_stack", &5),
            ("required_level", &25),
            ("allowed_class", &1),
            ("allowed_race", &u32::MAX),
            ("required_skill", &0),
            ("required_skill_rank", &0),
            ("required_spell", &0),
            ("required_honor_rank", &0),
            ("required_reputation_faction", &0),
            ("required_reputation_rank", &0),
            ("spelltrigger_1", &0),
            ("spellid_1", &spell),
            ("spellcharges_1", &-1),
            ("spellcategory_1", &4),
        ],
    );
    let item = grant(&shard, guid, 5633, 1, 25);
    let combat = lyracore_shared::constants::unit_flags::IN_COMBAT;
    shard.assert_sql(&format!("UPDATE game_world_entity SET level = 60, unit_flags = {combat}, power = 0, max_power = 1000 WHERE guid = {guid}"));
    let packets = request(&mut connection, 0xab, use_item_frame(25, 0));
    assert!(!packets.iter().any(|p| p.0 == 274), "{packets:?}");
    assert_item_launch(&packets, item, guid, spell);
    let power = shard.query_rows(&format!(
        "SELECT power FROM game_world_entity WHERE guid = {guid}"
    ))[0]["power"]
        .parse::<u32>()
        .unwrap();
    assert!((300..=600).contains(&power), "{power}");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_equipped_minor_recombobulator_heals_the_user_after_equip_recovery() {
    use lyracore_shared::spell::taxonomy::{
        E_DISMOUNT, E_ENERGIZE, E_HEAL, P_POWER_TYPE, P_RAW, T_TARGET_ALLY,
    };
    let (shard, mut connection, guid, _) = fixture("minor-recombobulator");
    const SPELL: u32 = 18805;
    shard.assert_sql(&format!("UPDATE game_world_entity SET level = 60, health = 100, max_health = 100 WHERE guid = {guid}"));
    shard.assert_call("debug_set_skill", &[&guid.to_string(), "202", "300"]);
    shard.assert_sql(&format!("UPDATE game_item_template SET class = 7, subclass = 3, inventory_type = 12, required_skill = 202, required_skill_rank = 140, spellid_1 = {SPELL}, spelltrigger_1 = 0, spellcharges_1 = -10, spellcategory_1 = 1153, spellid_5 = 0 WHERE entry = {ITEM}"));
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &SPELL),
            ("name", &"Recombobulate"),
            ("range_yd", &30),
            ("gcd_ms", &0),
            ("school_mask", &64),
        ],
    );
    for (index, kind, points, param, param_kind) in [
        (0u8, E_DISMOUNT, 1, 17, P_RAW),
        (1, E_HEAL, 150, 0, 0),
        (2, E_ENERGIZE, 150, 0, P_POWER_TYPE),
    ] {
        shard.insert_row(
            "game_spell_effect",
            &[
                (
                    "id",
                    &lyracore_package_delta::packed_spell_effect_id(SPELL, index),
                ),
                ("effect_index", &index),
                ("spell_id", &SPELL),
                ("kind", &kind),
                ("target", &T_TARGET_ALLY),
                ("p_0", &param),
                ("p_0_kind", &param_kind),
                ("base_points", &points),
            ],
        );
    }
    let item = grant(&shard, guid, ITEM, 1, 25);
    let equipped = equip(&mut connection, 25);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT slot FROM game_item_instance WHERE guid = {item}"
        ))[0]["slot"],
        "12",
        "{equipped:?}"
    );
    advance(&shard, 30_050);
    let invalid = request(&mut connection, 0xab, use_item_frame(12, 4));
    assert!(
        invalid.iter().any(|(op, b)| *op == 274 && b[0] == 23),
        "{invalid:?}"
    );
    let packets = request(&mut connection, 0xab, use_item_frame(12, 0));
    assert_item_launch(&packets, item, guid, SPELL);
    assert_eq!(
        packets
            .iter()
            .map(|p| p.0)
            .filter(|op| matches!(op, 305 | 304 | 306 | 336))
            .collect::<Vec<_>>(),
        [305, 304, 306, 336],
        "{packets:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_consumable_rechecks_full_health_at_completion_and_keeps_its_last_charge() {
    use lyracore_shared::spell::taxonomy::{E_HEAL, T_SELF};
    let (shard, mut connection, guid, _) = fixture("item-full-at-completion");
    // Sprouted Frond casts Lesser Heal. Hold the target below full until START.
    shard.assert_sql(&format!("UPDATE game_item_template SET class = 0, max_stack = 1, spellid_1 = {USE}, spelltrigger_1 = 0, spellcharges_1 = -1, spellcategory_1 = 0 WHERE entry = {FIXTURE_JERKY}"));
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_time_ms = 500 WHERE spell_id = {USE}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET kind = {E_HEAL}, target = {T_SELF} WHERE spell_id = {USE}"
    ));
    let item = grant(&shard, guid, FIXTURE_JERKY, 1, 23);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 10, max_health = 100 WHERE guid = {guid}"
    ));
    let start = request(&mut connection, 0xab, use_item_frame(23, 0));
    assert!(start.iter().any(|(op, _)| *op == 305), "{start:?}");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 100 WHERE guid = {guid}"
    ));
    advance(&shard, 550);
    let expected = (
        304,
        lyracore_protocol::codec::build_cast_result_failed(USE, 1),
    );
    let packets =
        super::buy_in_slot::delivered_while(&mut connection, start, |p| !p.contains(&expected));
    assert!(packets.contains(&expected), "{packets:?}");
    assert!(!packets.iter().any(|(op, _)| *op == 306));
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT stack_count FROM game_item_instance WHERE guid = {item}"
        ))[0]["stack_count"],
        "1"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_casting_reagent_names_the_item_on_start_and_the_player_on_go() {
    use lyracore_protocol::codec::write_packed_guid_u64;
    use lyracore_shared::spell::taxonomy::{E_CREATE_ITEM, T_SELF};
    let (shard, mut connection, guid, _) = fixture("casting-reagent-launch");
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {guid}"
    ));
    shard.assert_sql(&format!("UPDATE game_item_template SET spellid_1 = {USE}, spelltrigger_1 = 0, spellcharges_1 = -1, spellcategory_1 = 0 WHERE entry = {FIXTURE_JERKY}"));
    shard.assert_sql(&format!("UPDATE game_spell_effect SET kind = {E_CREATE_ITEM}, target = {T_SELF}, base_points = 1, p0 = {ITEM} WHERE spell_id = {USE}"));
    shard.insert_row(
        "game_spell_reagent",
        &[
            ("id", &(u64::from(USE) << 3)),
            ("spell_id", &USE),
            ("item_entry", &FIXTURE_JERKY),
            ("count", &1),
        ],
    );
    let item = grant(&shard, guid, FIXTURE_JERKY, 1, 23);
    let packets = request(&mut connection, 0xab, use_item_frame(23, 0));
    let prefix = |source| {
        let mut bytes = Vec::new();
        write_packed_guid_u64(&mut bytes, source);
        write_packed_guid_u64(&mut bytes, guid);
        bytes.extend(USE.to_le_bytes());
        bytes
    };
    let sequence: Vec<_> = packets
        .iter()
        .filter(|p| matches!(p.0, 305 | 170 | 306))
        .collect();
    assert_eq!(
        sequence.iter().map(|p| p.0).collect::<Vec<_>>(),
        [305, 170, 306],
        "{packets:?}"
    );
    assert!(sequence[0].1.starts_with(&prefix(item)));
    assert_eq!(sequence[1].1, item.to_le_bytes());
    assert!(sequence[2].1.starts_with(&prefix(guid)));
}
