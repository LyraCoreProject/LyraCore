use std::collections::BTreeMap;

use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{A_MOD_SKILL, P_SKILL_LINE};
use lyracore_test_support::{ReducerConnection, Standalone};
use wire_client::decode::Field;

use super::{decoded_taxi_entry_packets, enter, fixture};

fn import_spell_plan(shard: &Standalone, mut connection: Option<&mut ReducerConnection>) -> bool {
    let Some(path) = std::env::var_os("LYRACORE_SKILL_SPELL_PLAN") else {
        return false;
    };
    let statements: Vec<String> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    for statement in statements {
        shard.assert_sql(&statement);
        if let Some(connection) = connection.as_mut() {
            connection
                .call(
                    "native_world_receive",
                    serde_json::json!([0x1dcu32, vec![0u8; 8]]),
                )
                .unwrap();
        }
    }
    true
}

fn human_warrior_stats(
    shard: &Standalone,
    level: u32,
    [strength, agility, stamina, intellect, spirit]: [u32; 5],
) {
    let race_class_level = (1 << 16) | (1 << 8) | level;
    shard.assert_sql(&format!(
        "DELETE FROM game_level_stats WHERE race_class_level = {race_class_level}"
    ));
    shard.insert_row(
        "game_level_stats",
        &[
            ("race_class_level", &race_class_level),
            ("race", &1),
            ("class", &1),
            ("level", &level),
            ("strength", &strength),
            ("agility", &agility),
            ("stamina", &stamina),
            ("intellect", &intellect),
            ("spirit", &spirit),
        ],
    );
}

fn warrior_crit_per_agility(shard: &Standalone, level: u32, rate: f32) {
    let class_level = (1 << 8) | level;
    shard.assert_sql(&format!(
        "DELETE FROM game_crit_per_agility WHERE class_level = {class_level}"
    ));
    shard.insert_row(
        "game_crit_per_agility",
        &[
            ("class_level", &class_level),
            ("class", &1),
            ("level", &level),
            ("rate", &rate),
        ],
    );
}

fn starting_spell(shard: &Standalone, id: u32, spell: u32) {
    shard.insert_row(
        "game_createinfo_spell",
        &[
            ("id", &id),
            ("race", &1),
            ("class", &1),
            ("spell_id", &spell),
        ],
    );
}

fn skill_effect(
    shard: &Standalone,
    spell: u32,
    index: u8,
    line: u32,
    points: i32,
    permanent: bool,
) {
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell, index)),
            ("spell_id", &spell),
            ("effect_index", &index),
            ("kind", &A_MOD_SKILL),
            ("base_points", &points),
            ("die_sides", &1),
            ("p_0", &line),
            ("p_0_kind", &P_SKILL_LINE),
            ("p_1", &u8::from(permanent)),
        ],
    );
}

fn racial_spells(shard: &Standalone) {
    human_warrior_stats(shard, 1, [23, 20, 22, 20, 20]);
    warrior_crit_per_agility(shard, 1, 4.0);
    if import_spell_plan(shard, None) {
        return;
    }
    seed_weapon_racials(shard);
}

pub(super) fn seed_weapon_racials(shard: &Standalone) {
    for (spell, name, lines) in [
        (20597, "Sword Specialization", [43, 55]),
        (20864, "Mace Specialization", [54, 160]),
    ] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &name),
                ("school_mask", &1),
                ("attributes", &80),
                ("spell_level", &1),
            ],
        );
        for (index, line) in (0u8..).zip(lines) {
            skill_effect(shard, spell, index, line, 5, true);
        }
        starting_spell(shard, spell, spell);
    }
}

fn fields(connection: &mut ReducerConnection, guid: u64) -> BTreeMap<String, Field> {
    connection
        .call(
            "native_world_receive",
            serde_json::json!([0x1dcu32, vec![0u8; 8]]),
        )
        .unwrap();
    let mut result = BTreeMap::new();
    for packet in decoded_taxi_entry_packets(&connection.drain_packets()) {
        let Some(Field::List(objects)) = packet.fields.get("objects") else {
            continue;
        };
        for object in objects {
            let Field::Object(object) = object else {
                continue;
            };
            if object.get("guid") != Some(&Field::Guid(guid)) {
                continue;
            }
            if let Some(Field::Object(values)) = object.get("values") {
                result.extend(values.clone());
            }
        }
    }
    result
}

#[track_caller]
fn skill(values: &BTreeMap<String, Field>, line: u32) -> (u16, u16, i16, i16) {
    let word = |field| match values.get(&format!("field_{field}")) {
        Some(Field::Unsigned(value)) => *value as u32,
        None => 0,
        other => panic!("unexpected skill field: {other:?}"),
    };
    let index = (718..1102)
        .step_by(3)
        .find(|&index| word(index) & 0xffff == line)
        .unwrap_or_else(|| panic!("skill {line} is absent"));
    let ranks = word(index + 1);
    let bonuses = word(index + 2);
    (
        ranks as u16,
        (ranks >> 16) as u16,
        bonuses as i16,
        (bonuses >> 16) as i16,
    )
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn starting_skills_and_crit_survive_login_reconnect_and_publish_repair() {
    let (shard, guid, _) = fixture("starting-skills");
    racial_spells(&shard);
    let mut connection = enter(&shard, guid);
    let values = fields(&mut connection, guid);
    assert_eq!(skill(&values, 43), (1, 5, 0, 5));
    assert_eq!(skill(&values, 54), (1, 5, 0, 5));
    assert_eq!(skill(&values, 162), (1, 5, 0, 0));
    assert_eq!(skill(&values, 95), (1, 5, 0, 0));
    assert_eq!(values.get("field_1109"), Some(&Field::Unsigned(1084311470)));
    assert_eq!(values.get("field_1110"), Some(&Field::Unsigned(1083808154)));

    shard.assert_sql(&format!("UPDATE game_player_skill SET current = 4 WHERE character_guid = {guid} AND skill_line = 43"));
    shard.assert_call("debug_repair_after_publish", &[]);
    shard.assert_call("debug_repair_after_publish", &[]);
    let mut reconnect = enter(&shard, guid);
    let values = fields(&mut reconnect, guid);
    assert_eq!(skill(&values, 43), (4, 5, 0, 5));
    assert_eq!(
        values.get("field_1109"),
        Some(&Field::Unsigned(5.16f32.to_bits().into()))
    );
    assert_eq!(values.get("field_1110"), Some(&Field::Unsigned(1083808154)));
}

fn skill_spell(
    shard: &Standalone,
    spell: u32,
    name: &str,
    line: u32,
    points: i32,
    attributes: u32,
    permanent: bool,
) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &name),
            ("duration_ms", &900_000),
            ("school_mask", &1),
            ("attributes", &attributes),
            ("spell_level", &1),
            ("max_duration_ms", &900_000),
        ],
    );
    skill_effect(shard, spell, 0, line, points, permanent);
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET equip_supported = true WHERE spell_id = {spell}"
    ));
}

fn cast(shard: &Standalone, connection: &mut ReducerConnection, spell: u32) {
    let mut body = spell.to_le_bytes().to_vec();
    body.extend(0u16.to_le_bytes());
    if let Err(reason) =
        connection.call("native_world_receive", serde_json::json!([0x12eu32, body]))
    {
        let replies: Vec<(u16, Vec<u8>)> =
            serde_json::from_str(reason.strip_prefix("native_reply:").expect(&reason)).unwrap();
        assert!(
            !replies
                .iter()
                .any(|(opcode, body)| *opcode == 0x130 && body.get(4) == Some(&2)),
            "cast {spell} failed: {reason}"
        );
        connection
            .call("native_world_reply", serde_json::json!([replies]))
            .unwrap();
    }
    let header = shard
        .query_rows(&format!(
            "SELECT cast_time_ms,gcd_ms FROM game_spell WHERE spell_id = {spell}"
        ))
        .pop()
        .unwrap();
    let cast_ms = header["cast_time_ms"].parse::<u32>().unwrap();
    let gcd_ms = header["gcd_ms"].parse::<u32>().unwrap();
    shard.assert_call(
        "debug_advance_roll_batch",
        &[&cast_ms.max(gcd_ms).div_ceil(50).max(1).to_string()],
    );
}

fn swing_hit_info(
    shard: &Standalone,
    connection: &mut ReducerConnection,
    guid: u64,
    target: u64,
) -> u64 {
    use super::buy_in_slot::request;
    shard.assert_sql(&format!(
        "DELETE FROM game_conformance_swing_random WHERE character_guid = {guid}"
    ));
    shard.insert_row(
        "game_conformance_swing_random",
        &[("character_guid", &guid), ("state", &7875)],
    );
    request(connection, 0x141, target.to_le_bytes().to_vec());
    connection
        .call("debug_advance_roll_batch", serde_json::json!([4]))
        .unwrap();
    connection
        .call(
            "native_world_receive",
            serde_json::json!([0x1dcu32, vec![0u8; 8]]),
        )
        .unwrap();
    let packets = connection.drain_packets();
    let hits: Vec<_> = packets
        .into_iter()
        .filter_map(|native| {
            if native.opcode != Some(0x14a) {
                return None;
            }
            let packet = wire_client::decode::decode(0x14a, &native.body).unwrap();
            if packet.fields.get("attacker") != Some(&Field::Guid(guid)) {
                return None;
            }
            match packet.fields.get("hit_info") {
                Some(Field::Unsigned(info)) => Some(*info),
                other => panic!("swing flags missing: {other:?}"),
            }
        })
        .collect();
    request(connection, 0x142, vec![]);
    assert_eq!(hits.len(), 1, "expected one native white swing: {hits:?}");
    // The stop keeps the swing's timer, as vmangos does; wait it out so the next attack swings.
    shard.assert_call(
        "debug_compute_swing",
        &[&guid.to_string(), &target.to_string()],
    );
    let attack_time_ms: u32 = shard
        .query_rows("SELECT attack_time_ms FROM game_debug_readout WHERE key = 'swing'")[0]
        ["attack_time_ms"]
        .parse()
        .unwrap();
    connection
        .call(
            "debug_advance_roll_batch",
            serde_json::json!([attack_time_ms.div_ceil(50)]),
        )
        .unwrap();
    hits[0]
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn equipped_and_cast_skill_bonuses_stack_expire_and_repair_without_changing_progress() {
    use super::buy_in_slot::{grant, request, stage};
    let (shard, mut connection, guid, _) = stage("skill-equipment-and-casts");
    human_warrior_stats(&shard, 20, [47, 35, 43, 22, 27]);
    warrior_crit_per_agility(&shard, 20, 7.80031);
    shard.assert_sql(&format!(
        "UPDATE game_character SET level = 20 WHERE guid = {guid}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 20, agility = 35 WHERE guid = {guid}"
    ));
    shard.assert_call("debug_repair_after_publish", &[]);
    let imported = import_spell_plan(&shard, Some(&mut connection));
    if !imported {
        skill_spell(&shard, 7515, "Increased Defense", 95, 3, 192, false);
        skill_spell(&shard, 27720, "Buttermilk Delight", 95, 13, 0, false);
        skill_spell(
            &shard,
            7038,
            "Forsaken Skill: Swords",
            43,
            -100,
            201326608,
            false,
        );
    }
    warrior_crit_per_agility(&shard, 1, 4.0);
    for spell in [27720, 7038] {
        shard.assert_call(
            "debug_learn_spell",
            &[&guid.to_string(), &spell.to_string()],
        );
    }
    shard.assert_sql("UPDATE game_item_template SET class = 4, subclass = 1, inventory_type = 11, required_level = 1, max_stack = 1, bonding = 0, stat_stamina = 0, spellid_1 = 7515, spelltrigger_1 = 1, spellid_2 = 0, spellid_3 = 0, spellid_4 = 0, spellid_5 = 0 WHERE entry = 5090050");
    grant(&shard, guid, 5090050, 1, 23);
    grant(&shard, guid, 5090050, 1, 24);
    for slot in [23, 24] {
        request(&mut connection, 0x10a, vec![255, slot]);
    }
    cast(&shard, &mut connection, 27720);
    let values = fields(&mut connection, guid);
    assert_eq!(skill(&values, 95), (1, 100, 19, 0));
    let mut reconnect = enter(&shard, guid);
    assert_eq!(skill(&fields(&mut reconnect, guid), 95), (1, 100, 19, 0));

    shard.assert_sql(&format!("UPDATE game_aura SET eff_kind = 185, eff_p0 = 0, eff_p0_kind = 0 WHERE target_guid = {guid} AND spell_id = 27720"));
    shard.assert_call("debug_repair_after_publish", &[]);
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(skill(&fields(&mut reconnect, guid), 95), (1, 100, 19, 0));
    shard.assert_sql(
        "UPDATE game_spell_effect SET kind = 185, equip_supported = false WHERE spell_id = 7515",
    );
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(skill(&fields(&mut reconnect, guid), 95), (1, 100, 13, 0));
    if imported {
        import_spell_plan(&shard, Some(&mut reconnect));
    } else {
        shard.assert_sql(
            "UPDATE game_spell_effect SET kind = 189, equip_supported = true WHERE spell_id = 7515",
        );
    }
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(skill(&fields(&mut reconnect, guid), 95), (1, 100, 19, 0));
    // Player::CanUnequipItem refuses rings in combat. Check the equipment bonus
    // before starting the sword swings, while the cast bonus is still active.
    for (ring, backpack) in [(10, 23), (11, 24)] {
        let packets = request(&mut reconnect, 0x10c, vec![255, backpack, 255, ring]);
        if let Some((_, failure)) = packets.iter().find(|(opcode, _)| *opcode == 0x112) {
            panic!("could not unequip ring from slot {ring}: {failure:?}");
        }
    }
    let mut reconnect = enter(&shard, guid);
    assert_eq!(skill(&fields(&mut reconnect, guid), 95), (1, 100, 13, 0));

    grant(&shard, guid, 25, 1, 25);
    request(&mut reconnect, 0x10a, vec![255, 25]);
    let before_crit = shard.query_rows(&format!(
        "SELECT sheet_crit_bp FROM game_world_entity WHERE guid = {guid}"
    ))[0]["sheet_crit_bp"]
        .parse::<u32>()
        .unwrap();
    // An unscripted wolf can spawn without an AI state row to update.
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET traits = {} WHERE entry = 51000",
        lyracore_shared::constants::creature_traits::NO_MELEE
    ));
    shard.assert_call("debug_spawn_at_feet", &[&guid.to_string(), "51000", "2"]);
    let target = shard
        .query_rows("SELECT guid FROM game_world_entity WHERE entry = 51000")
        .into_iter()
        .map(|row| row["guid"].parse::<u64>().unwrap())
        .max()
        .unwrap();
    shard.assert_sql(&format!("UPDATE game_world_entity SET level = 20,health = 100000,max_health = 100000 WHERE guid = {target}"));
    // Seed 7875 draws 2490: above the 2380/2480 miss bands, below the reduced-skill band 2500.
    assert_eq!(
        swing_hit_info(&shard, &mut reconnect, guid, target) & 0x10,
        0
    );
    cast(&shard, &mut reconnect, 7038);
    let reduction = shard.query_rows(&format!("SELECT eff_kind,eff_p0,amount FROM game_aura WHERE target_guid = {guid} AND spell_id = 7038"));
    assert_eq!(
        reduction.len(),
        1,
        "skill reduction did not apply: {reduction:?}"
    );
    assert_eq!(
        (
            reduction[0]["eff_kind"].as_str(),
            reduction[0]["eff_p0"].as_str(),
            reduction[0]["amount"].as_str()
        ),
        ("189", "43", "-100")
    );
    // Both swings grant guaranteed sword practice at this rank, including the miss.
    // The reduction changes the effective skill without consuming that progress.
    assert_eq!(
        skill(&fields(&mut reconnect, guid), 43),
        (2, 100, -100, if imported { 5 } else { 0 })
    );
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT sheet_crit_bp FROM game_world_entity WHERE guid = {guid}"
        ))[0]["sheet_crit_bp"],
        (before_crit - if imported { 24 } else { 4 }).to_string()
    );
    assert_eq!(
        swing_hit_info(&shard, &mut reconnect, guid, target) & 0x10,
        0x10
    );
    shard.assert_call("debug_clear_creatures", &["0"]);
    let defense_current = shard.query_rows(&format!(
        "SELECT current FROM game_player_skill WHERE character_guid = {guid} AND skill_line = 95"
    ))[0]["current"]
        .parse::<u16>()
        .unwrap();
    let mut reconnect = enter(&shard, guid);
    assert_eq!(
        skill(&fields(&mut reconnect, guid), 95),
        (defense_current, 100, 13, 0)
    );
    let duration_ms = [27720, 7038]
        .into_iter()
        .map(|spell| {
            shard.query_rows(&format!(
                "SELECT duration_ms FROM game_spell WHERE spell_id = {spell}"
            ))[0]["duration_ms"]
                .parse::<u32>()
                .unwrap()
        })
        .max()
        .unwrap();
    let mut ticks = duration_ms.div_ceil(50) + 20;
    while ticks > 0 {
        let batch = ticks.min(4000);
        shard.assert_call("debug_advance_roll_batch", &[&batch.to_string()]);
        ticks -= batch;
    }
    let mut reconnect = enter(&shard, guid);
    let values = fields(&mut reconnect, guid);
    assert_eq!(skill(&values, 95), (defense_current, 100, 0, 0));
    assert_eq!(
        skill(&values, 43),
        (3, 100, 0, if imported { 5 } else { 0 })
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn ranged_skill_caps_and_empty_slots_survive_repair_and_reconnect() {
    use super::buy_in_slot::{grant, request};
    let (shard, guid, _) = fixture("ranged-skill-caps");
    racial_spells(&shard);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.insert_row(
        "game_skill_ability",
        &[
            ("id", &999_990),
            ("spell_id", &264),
            ("skill_line", &45),
            ("class_mask", &13),
            ("min_skill", &1),
            ("acquire_method", &2),
        ],
    );
    starting_spell(&shard, 999_990, 264);
    let mut connection = enter(&shard, guid);
    let values = fields(&mut connection, guid);
    assert_eq!(skill(&values, 45), (1, 5, 0, 0));
    assert_eq!(values.get("field_1110"), Some(&Field::Unsigned(1083808154)));
    shard.assert_sql(&format!("UPDATE game_player_skill SET current = 4 WHERE character_guid = {guid} AND skill_line = 45"));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 2 WHERE guid = {guid}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_character SET level = 2 WHERE guid = {guid}"
    ));
    human_warrior_stats(&shard, 2, [24, 21, 23, 20, 20]);
    warrior_crit_per_agility(&shard, 2, 4.0);
    shard.assert_call("debug_repair_after_publish", &[]);
    let mut connection = enter(&shard, guid);
    assert_eq!(skill(&fields(&mut connection, guid), 45), (4, 10, 0, 0));
    shard.assert_sql("UPDATE game_item_template SET class = 2, subclass = 2, inventory_type = 15, required_skill = 0, required_level = 1, spellid_1 = 0, spellid_2 = 0, spellid_3 = 0, spellid_4 = 0, spellid_5 = 0 WHERE entry = 5090050");
    grant(&shard, guid, 5090050, 1, 30);
    request(&mut connection, 0x10a, vec![255, 30]);
    let mut connection = enter(&shard, guid);
    let with_bow = fields(&mut connection, guid);
    request(&mut connection, 0x10c, vec![255, 30, 255, 17]);
    let mut connection = enter(&shard, guid);
    let without_bow = fields(&mut connection, guid);
    let crit = |values: &BTreeMap<String, Field>| match values.get("field_1110") {
        Some(Field::Unsigned(value)) => f32::from_bits(*value as u32),
        other => panic!("ranged crit missing: {other:?}"),
    };
    assert!((crit(&with_bow) - crit(&without_bow) - 0.16).abs() < 0.00001);
    assert_eq!(skill(&without_bow, 45), (4, 10, 0, 0));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_skill_aura_does_not_grant_a_profession_but_applies_when_the_skill_is_learned() {
    use super::buy_in_slot::{grant, request, stage};
    let (shard, mut connection, guid, _) = stage("skill-profession-requirement");
    if !import_spell_plan(&shard, Some(&mut connection)) {
        skill_spell(&shard, 7824, "Blacksmithing Skill +10", 164, 10, 128, false);
    }
    shard.assert_call("debug_learn_spell", &[&guid.to_string(), "7824"]);
    shard.assert_sql("UPDATE game_item_template SET class = 4, subclass = 1, inventory_type = 11, required_level = 1, required_skill = 164, required_skill_rank = 10, max_stack = 1, bonding = 0, spellid_1 = 0, spellid_2 = 0, spellid_3 = 0, spellid_4 = 0, spellid_5 = 0 WHERE entry = 5090050");
    let item = grant(&shard, guid, 5090050, 1, 23);
    cast(&shard, &mut connection, 7824);
    assert!(shard.query_rows(&format!("SELECT current FROM game_player_skill WHERE character_guid = {guid} AND skill_line = 164")).is_empty());
    let packets = request(&mut connection, 0x10a, vec![255, 23]);
    assert!(packets.iter().any(|(opcode, _)| *opcode == 0x112));
    shard.assert_call("debug_learn_profession", &[&guid.to_string(), "164", "75"]);
    assert_eq!(skill(&fields(&mut connection, guid), 164), (1, 75, 10, 0));
    request(&mut connection, 0x10a, vec![255, 23]);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT slot FROM game_item_instance WHERE guid = {item}"
        ))[0]["slot"],
        "10"
    );
    assert_eq!(shard.query_rows(&format!("SELECT current FROM game_player_skill WHERE character_guid = {guid} AND skill_line = 164"))[0]["current"], "1");
}

fn stored_skill(shard: &Standalone, guid: u64, line: u32) -> Option<(u16, u16)> {
    shard
        .query_rows(&format!("SELECT current,max_rank FROM game_player_skill WHERE character_guid = {guid} AND skill_line = {line}"))
        .pop()
        .map(|row| (row["current"].parse().unwrap(), row["max_rank"].parse().unwrap()))
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_learned_proficiency_starts_at_one_and_a_missing_known_skill_backfills_at_cap() {
    let (shard, guid, _) = fixture("proficiency-skill-rows");
    racial_spells(&shard);
    // Acquire method 2 grants the line with the spell; the method-0 Wand row is made up.
    for (id, spell, line, acquire_method) in [(999_991, 1180, 173, 2), (999_992, 5009, 228, 0)] {
        shard.insert_row(
            "game_skill_ability",
            &[
                ("id", &id),
                ("spell_id", &spell),
                ("skill_line", &line),
                ("acquire_method", &acquire_method),
            ],
        );
        starting_spell(&shard, id, spell);
    }
    let _connection = enter(&shard, guid);
    assert_eq!(stored_skill(&shard, guid, 173), Some((1, 5)));
    assert_eq!(stored_skill(&shard, guid, 228), None);

    shard.assert_sql(&format!(
        "DELETE FROM game_player_skill WHERE character_guid = {guid} AND skill_line = 173"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 2 WHERE guid = {guid}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_character SET level = 2 WHERE guid = {guid}"
    ));
    human_warrior_stats(&shard, 2, [24, 21, 23, 20, 20]);
    warrior_crit_per_agility(&shard, 2, 4.0);
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(stored_skill(&shard, guid, 173), Some((10, 10)));
    assert_eq!(stored_skill(&shard, guid, 95), Some((1, 10)));

    shard.insert_row(
        "game_skill_ability",
        &[
            ("id", &999_993),
            ("spell_id", &202),
            ("skill_line", &55),
            ("acquire_method", &2),
        ],
    );
    shard.assert_call("debug_learn_spell", &[&guid.to_string(), "202"]);
    assert_eq!(stored_skill(&shard, guid, 55), Some((1, 10)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_existing_character_learns_a_new_starting_proficiency_at_its_level_cap() {
    let (shard, guid, _) = fixture("existing-character-starting-proficiency");
    racial_spells(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_character SET first_login = false WHERE guid = {guid}"
    ));
    shard.insert_row(
        "game_skill_ability",
        &[
            ("id", &999_994),
            ("spell_id", &264),
            ("skill_line", &45),
            ("acquire_method", &2),
        ],
    );
    starting_spell(&shard, 999_994, 264);

    let _connection = enter(&shard, guid);

    assert_eq!(stored_skill(&shard, guid, 45), Some((5, 5)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn fishing_equipment_can_turn_a_guaranteed_miss_into_a_catch() {
    use super::buy_in_slot::{grant, request, stage};
    const NODE: u32 = 5_152_108;
    let (shard, mut connection, guid, _) = stage("equipment-fishing-bonus");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = 0, x = 100, y = 100, z = 100 WHERE guid = {guid}"
    ));
    shard.assert_call("debug_set_skill", &[&guid.to_string(), "356", "1"]);
    let cell = lyracore_shared::terrain::cell_index(100.0).unwrap();
    let terrain = serde_json::json!([{
        "cell_x": cell, "cell_y": cell, "area_id": 10, "heights": vec![100.0; 145],
        "has_liquid": true, "liquid_level": 102.0, "deep_water_tiles": 0
    }]);
    shard.assert_call("debug_put_terrain_cells", &["0", &terrain.to_string()]);
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &NODE),
            ("type_id", &17u8),
            ("name", &"Fishing Bobber"),
        ],
    );
    let reel = |connection: &mut ReducerConnection| {
        // A transmitted bobber is a script summon. Its deletion ends the fishing channel.
        let bobber =
            lyracore_shared::guid::compose(lyracore_shared::guid::GAMEOBJECT, (1 << 40) | 1);
        let placement = lyracore_module::GameObject {
            guid: bobber,
            template_entry: NODE,
            map_id: 0,
            x: 100.0,
            y: 100.0,
            z: 102.0,
            orientation: 0.0,
            state: 1,
            created_at: spacetimedb::Timestamp::UNIX_EPOCH,
            respawn_at_micros: 0,
            instance_id: 0,
            grid_x: 0,
            grid_y: 0,
            cell: 0,
            rotation_0: 0.0,
            rotation_1: 0.0,
            rotation_2: 0.0,
            rotation_3: 0.0,
            animation_progress: 100,
            respawn_min_secs: 0,
            respawn_max_secs: 0,
            spawn_flags: 0,
            despawned: false,
        };
        shard.assert_load_rows(
            "gameobjects",
            "game_gameobject",
            "insert",
            &spacetimedb::sats::bsatn::to_vec(&vec![placement]).unwrap(),
        );
        shard.insert_row(
            "game_script_object",
            &[("id", &1u64), ("owner_guid", &guid), ("guid", &bobber)],
        );
        shard.insert_row(
            "game_fishing_channel",
            &[
                ("owner_guid", &guid),
                ("bobber", &bobber),
                ("spell_id", &7620u32),
                ("expires", &1_800_000_030_000_000u64),
            ],
        );
        request(connection, 0x0b1, bobber.to_le_bytes().to_vec());
        assert!(shard
            .query_rows(&format!(
                "SELECT bobber FROM game_fishing_channel WHERE owner_guid = {guid}"
            ))
            .is_empty());
        stored_skill(&shard, guid, 356).unwrap().0
    };
    // Area 10 needs 55. At 151 even a roll of 100 succeeds. A catch below 75
    // earned skill always grants a point, regardless of equipment.
    assert_eq!(reel(&mut connection), 1);
    skill_spell(&shard, 5_152_109, "Fishing bonus", 356, 150, 192, false);
    shard.assert_sql("UPDATE game_item_template SET class = 4, subclass = 1, inventory_type = 11, required_level = 1, max_stack = 1, bonding = 0, spellid_1 = 5152109, spelltrigger_1 = 1, spellid_2 = 0, spellid_3 = 0, spellid_4 = 0, spellid_5 = 0 WHERE entry = 5090050");
    grant(&shard, guid, 5090050, 1, 23);
    request(&mut connection, 0x10a, vec![255, 23]);
    assert_eq!(reel(&mut connection), 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn battle_shout_opens_only_the_fury_tab() {
    let (shard, guid, _) = fixture("warrior-fury-tab");
    for (id, line, spell) in [(6087u32, 256u32, 6673u32), (6101, 257, 71)] {
        shard.insert_row(
            "game_skill_ability",
            &[
                ("id", &id),
                ("spell_id", &spell),
                ("skill_line", &line),
                ("class_mask", &1),
                ("acquire_method", &0),
            ],
        );
        shard.insert_row(
            "game_skill_availability",
            &[
                ("id", &id),
                ("skill_line", &line),
                ("class_mask", &1),
                ("flags", &0x410),
            ],
        );
    }
    let mut connection = enter(&shard, guid);
    let _ = fields(&mut connection, guid);
    shard.assert_call("debug_set_level", &[&guid.to_string(), "4"]);
    assert_eq!(stored_skill(&shard, guid, 256), None);
    shard.assert_call("debug_learn_spell", &[&guid.to_string(), "6673"]);
    assert_eq!(skill(&fields(&mut connection, guid), 256), (20, 20, 0, 0));
    assert_eq!(stored_skill(&shard, guid, 256), Some((20, 20)));
    shard.assert_call("debug_set_level", &[&guid.to_string(), "5"]);
    shard.assert_call("debug_reseed_skills", &[&guid.to_string()]);
    assert_eq!(stored_skill(&shard, guid, 256), Some((25, 25)));
    assert_eq!(stored_skill(&shard, guid, 257), None);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn starting_class_general_and_racial_skills_follow_level_while_swords_need_practice() {
    let (shard, guid, _) = fixture("always-max-skills");
    racial_spells(&shard);
    starting_spell(&shard, 2382, 2382);
    starting_spell(&shard, 999_978, 78);
    for (id, line, spell, flags, race, class) in [
        (1401, 26, 78, 1040, 511, 1),
        (1441, 183, 2382, 1170, 511, 1535),
        (11730, 754, 20597, 1170, 1, 1503),
    ] {
        shard.insert_row(
            "game_skill_ability",
            &[
                ("id", &id),
                ("spell_id", &spell),
                ("skill_line", &line),
                ("acquire_method", &2),
            ],
        );
        shard.insert_row(
            "game_skill_availability",
            &[
                ("id", &id),
                ("skill_line", &line),
                ("race_mask", &race),
                ("class_mask", &class),
                ("flags", &flags),
            ],
        );
    }
    let mut connection = enter(&shard, guid);
    let values = fields(&mut connection, guid);
    for line in [26, 183, 754] {
        assert_eq!(skill(&values, line), (5, 5, 0, 0));
    }
    shard.assert_call("debug_set_level", &[&guid.to_string(), "60"]);
    shard.assert_call("debug_reseed_skills", &[&guid.to_string()]);
    for line in [26, 183, 754] {
        assert_eq!(stored_skill(&shard, guid, line), Some((300, 300)));
    }
    shard.assert_sql(&format!("UPDATE game_player_skill SET current = 1, max_rank = 1 WHERE character_guid = {guid} AND skill_line = 26"));
    shard.assert_sql(&format!(
        "DELETE FROM game_player_skill WHERE character_guid = {guid} AND skill_line = 754"
    ));
    let mut reconnect = enter(&shard, guid);
    let values = fields(&mut reconnect, guid);
    for line in [26, 183, 754] {
        assert_eq!(skill(&values, line), (300, 300, 0, 0));
    }
    assert_eq!(skill(&values, 43), (1, 300, 0, 5));
}

fn descriptors(values: &BTreeMap<String, Field>) -> Vec<(u32, u64)> {
    (0..128)
        .filter_map(
            |slot| match values.get(&format!("field_{}", 718 + slot * 3)) {
                Some(Field::Unsigned(line)) => Some((slot, *line)),
                _ => None,
            },
        )
        .collect()
}

pub(super) fn seed_starter_skills(
    shard: &Standalone,
    race: u8,
    class: u8,
    rows: &[(u32, u32, u32, i32)],
) {
    for &(line, spell, category, flags) in rows {
        shard.insert_row(
            "game_createinfo_spell",
            &[
                ("id", &(950_000 + line)),
                ("race", &race),
                ("class", &class),
                ("spell_id", &spell),
            ],
        );
        shard.insert_row(
            "game_skill_line",
            &[
                ("skill_line", &line),
                ("category", &category),
                ("name", &"Starter"),
            ],
        );
        shard.insert_row(
            "game_skill_ability",
            &[
                ("id", &line),
                ("spell_id", &spell),
                ("skill_line", &line),
                ("acquire_method", &2),
            ],
        );
        shard.insert_row(
            "game_skill_availability",
            &[
                ("id", &line),
                ("skill_line", &line),
                ("race_mask", &(1u32 << (race - 1))),
                ("class_mask", &(1u32 << (class - 1))),
                ("flags", &flags),
            ],
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn orc_creation_saves_the_starter_spell_lines_before_first_login() {
    let (shard, _, account) = fixture("orc-skill-creation");
    shard.assert_sql(super::battleground_world::ORC_WARRIOR_START);
    // One playercreateinfo_spell link per line for race 2, class 1, build 5875.
    seed_starter_skills(
        &shard,
        2,
        1,
        &[
            (26, 78, 7, 1040),
            (43, 201, 6, 128),
            (44, 196, 6, 128),
            (95, 81, 6, 128),
            (109, 669, 10, 128),
            (125, 20572, 9, 1170),
            (162, 203, 6, 128),
            (172, 197, 6, 128),
            (183, 2382, 12, 1170),
            (413, 8737, 8, 128),
            (414, 9077, 8, 128),
            (415, 9078, 8, 128),
            (433, 9116, 8, 128),
        ],
    );
    shard.assert_call(
        "create_character",
        &[
            &account,
            r#""Orcskills""#,
            "2",
            "1",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    let guid = shard.query_rows("SELECT guid FROM game_character WHERE name = 'Orcskills'")[0]
        ["guid"]
        .parse()
        .unwrap();
    // SaveNewPlayer has no saved skill rows yet. LearnDefaultSpells grants
    // these lines in creation spell order before the first save and reload.
    let lines = [
        26u64, 95, 44, 172, 43, 162, 109, 183, 413, 414, 415, 433, 125,
    ];
    let expected = lines
        .into_iter()
        .enumerate()
        .map(|(i, line)| (i as u32, line))
        .collect::<Vec<_>>();
    for line in lines {
        let ranks = match line {
            26 | 125 | 183 => (5, 5),
            109 => (300, 300),
            413 | 414 | 415 | 433 => (1, 1),
            _ => (1, 5),
        };
        assert_eq!(
            stored_skill(&shard, guid, line as u32),
            Some(ranks),
            "line {line}"
        );
    }
    let mut connection = enter(&shard, guid);
    let values = fields(&mut connection, guid);
    assert_eq!(descriptors(&values), expected);
    assert_eq!(skill(&values, 109), (300, 300, 0, 0));
    assert_eq!(stored_skill(&shard, guid, 54), None);
    assert_eq!(stored_skill(&shard, guid, 98), None);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn login_packs_saved_skills_and_reuses_only_the_vacant_descriptor_until_relogin() {
    let (shard, guid, _) = fixture("saved-skill-slots");
    shard.assert_sql(super::battleground_world::ORC_WARRIOR_START);
    shard.assert_sql(&format!(
        "UPDATE game_character SET race = 2, first_login = false WHERE guid = {guid}"
    ));
    shard.insert_row(
        "game_skill_line",
        &[("skill_line", &109), ("category", &10), ("name", &"Orcish")],
    );
    shard.insert_row(
        "game_skill_availability",
        &[("id", &171), ("skill_line", &171), ("flags", &32)],
    );
    for (line, rank, cap) in [(356, 21, 75), (171, 24, 75), (109, 1, 1), (43, 3, 15)] {
        shard.insert_row(
            "game_player_skill",
            &[
                ("id", &(1000 - line)),
                ("character_guid", &guid),
                ("owner_identity", &format!("0x{}", "00".repeat(32))),
                ("skill_line", &line),
                ("current", &rank),
                ("max_rank", &cap),
            ],
        );
    }
    let mut connection = enter(&shard, guid);
    let values = fields(&mut connection, guid);
    assert_eq!(
        descriptors(&values),
        [(0, 43), (1, 109), (2, 171), (3, 356)]
    );
    assert_eq!(skill(&values, 43), (3, 5, 0, 0));
    assert_eq!(skill(&values, 109), (300, 300, 0, 0));
    assert_eq!(skill(&values, 356), (21, 75, 0, 0));
    connection
        .call(
            "native_world_receive",
            serde_json::json!([0x202u32, 171u32.to_le_bytes().to_vec()]),
        )
        .unwrap();
    let removed = fields(&mut connection, guid);
    assert_eq!(descriptors(&removed), [(2, 0)]);
    assert_eq!(removed.get("field_725"), Some(&Field::Unsigned(0)));
    shard.assert_call("debug_learn_profession", &[&guid.to_string(), "129", "75"]);
    assert_eq!(descriptors(&fields(&mut connection, guid)), [(2, 129)]);
    shard.assert_call("debug_learn_profession", &[&guid.to_string(), "164", "75"]);
    assert_eq!(descriptors(&fields(&mut connection, guid)), [(4, 164)]);
    let mut reconnect = enter(&shard, guid);
    assert_eq!(
        descriptors(&fields(&mut reconnect, guid)),
        [(0, 43), (1, 109), (2, 129), (3, 164), (4, 356)]
    );
}
