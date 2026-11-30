mod support;

use std::collections::BTreeMap;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::packing::power_type::MANA;
use lyracore_shared::spell::taxonomy::{A_MOD_HEALTH_REGEN_PCT, E_SUMMON_PET, P_ENTRY, T_SELF};
use lyracore_test_support::{NativeAudience, NativePacket};
use serde_json::json;
use support::{number, ReducerConnection, Standalone};
use wire_client::decode::{self, Field};

const MAX_MANA: u32 = 300;
const COST: u32 = 10;
const CREATURE_SPELL: u32 = 5_142_202;
const SUMMON_PET: u32 = 5_142_203;
// A Character's pet keeps its owner's low guid under the unit high part.
const PET: u64 = lyracore_shared::guid::compose(lyracore_shared::guid::UNIT, 1);
const SMSG_UPDATE_OBJECT: u16 = 0x00a9;
const SMSG_COMPRESSED_UPDATE_OBJECT: u16 = 0x01f6;
// Build 5875 UNIT_FIELD_POWER1 and UNIT_FIELD_MAXPOWER1.
const POWER1: &str = "field_23";
const MAXPOWER1: &str = "field_29";
// UPDATETYPE_VALUES; 2 and 3 are the CREATE kinds.
const VALUES: u64 = 0;

fn fixture(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET mana = {MAX_MANA}, max_level_mana = {MAX_MANA}, \
         unit_class = 8 WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    shard
}

/// Enters the world as a new human on its own Account; an Account holds one World Session.
fn enter_viewer(shard: &Standalone, name: &str) -> (u64, ReducerConnection) {
    let username = name.to_uppercase();
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &[&format!("\"{username}\""), &credentials, &credentials],
    );
    let account = shard.query_rows(&format!(
        "SELECT id FROM game_account WHERE username = '{username}'"
    ))[0]["id"]
        .clone();
    shard.assert_call(
        "create_character",
        &[
            &account,
            &format!("\"{name}\""),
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
    let guid: u64 = number(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_character WHERE name = '{name}'"
        ))[0],
        "guid",
    );
    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
    (guid, connection)
}

fn wolf(shard: &Standalone) -> u64 {
    shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .filter_map(|row| row["guid"].parse::<u64>().ok())
        .max()
        .expect("the spawned creature must exist")
}

fn mana(shard: &Standalone, creature: u64) -> (u32, u32) {
    let row = &shard.query_rows(&format!(
        "SELECT power, max_power FROM game_world_entity WHERE guid = {creature}"
    ))[0];
    (number(row, "power"), number(row, "max_power"))
}

/// The update kind and unsigned values of each object update for `guid` that `connection` sees.
fn object_updates(
    packets: &[NativePacket],
    connection: u128,
    guid: u64,
) -> Vec<(u64, BTreeMap<String, u64>)> {
    let mut packets = packets.to_vec();
    packets.sort_by_key(|packet| packet.id);
    packets
        .into_iter()
        .filter(|packet| match packet.audience {
            NativeAudience::Grant(recipient) => recipient.connection == connection,
            NativeAudience::Aoi { entity_guid, .. } => entity_guid == guid,
            NativeAudience::Connection(recipient) => recipient == connection,
            _ => false,
        })
        .filter(|packet| {
            matches!(
                packet.opcode,
                Some(SMSG_UPDATE_OBJECT | SMSG_COMPRESSED_UPDATE_OBJECT)
            )
        })
        .flat_map(|packet| {
            let decoded = decode::decode(packet.opcode.unwrap(), &packet.body).unwrap();
            let Some(Field::List(objects)) = decoded.fields.get("objects") else {
                panic!("an object update carries objects: {decoded:?}");
            };
            objects.clone()
        })
        .filter_map(|object| {
            let Field::Object(object) = object else {
                return None;
            };
            let unsigned = |field: Option<&Field>| match field {
                Some(Field::Unsigned(value) | Field::Guid(value)) => Some(*value),
                _ => None,
            };
            if unsigned(object.get("guid")) != Some(guid) {
                return None;
            }
            let Some(Field::Object(values)) = object.get("values") else {
                return None;
            };
            let values = values
                .iter()
                .filter_map(|(name, field)| {
                    unsigned(Some(field)).map(|value| (name.clone(), value))
                })
                .collect();
            Some((unsigned(object.get("kind"))?, values))
        })
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spawned_caster_creature_shows_its_mana_in_its_create() {
    let shard = fixture("creature-mana-create");
    let (viewer_guid, mut viewer) = enter_viewer(&shard, "Watcher");
    let spawned = viewer
        .call(
            "debug_spawn_at_feet",
            json!([viewer_guid, TEST_WOLF_ENTRY, 2.0]),
        )
        .unwrap();
    let creature = wolf(&shard);
    assert_eq!(mana(&shard, creature), (MAX_MANA, MAX_MANA));
    let updates = object_updates(spawned.packets(), viewer.connection_id(), creature);
    let creates: Vec<_> = updates.iter().filter(|(kind, _)| *kind != VALUES).collect();
    let [(_, values)] = creates.as_slice() else {
        panic!("one creature CREATE for the viewer, got {updates:?}");
    };
    assert_eq!(
        (values.get(POWER1), values.get(MAXPOWER1)),
        (Some(&u64::from(MAX_MANA)), Some(&u64::from(MAX_MANA)))
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_viewer_sees_a_caster_creatures_mana_fall_when_it_casts() {
    let shard = fixture("creature-mana-cast");
    let (viewer_guid, mut viewer) = enter_viewer(&shard, "Watcher");
    viewer
        .call(
            "debug_spawn_at_feet",
            json!([viewer_guid, TEST_WOLF_ENTRY, 2.0]),
        )
        .unwrap();
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    let creature = wolf(&shard);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &CREATURE_SPELL),
            ("name", &"Creature mana fixture"),
            ("power_type", &MANA),
            ("cost", &COST),
            ("duration_ms", &10_000),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(CREATURE_SPELL, 0)),
            ("spell_id", &CREATURE_SPELL),
            ("effect_index", &0),
            ("kind", &A_MOD_HEALTH_REGEN_PCT),
            ("target", &T_SELF),
        ],
    );
    let cast = viewer
        .call(
            "debug_force_cast_at",
            json!([creature, CREATURE_SPELL, creature]),
        )
        .unwrap();
    assert_eq!(mana(&shard, creature), (MAX_MANA - COST, MAX_MANA));
    let seen: Vec<_> = object_updates(cast.packets(), viewer.connection_id(), creature)
        .into_iter()
        .filter_map(|(kind, values)| (kind == VALUES).then(|| values.get(POWER1).copied()))
        .flatten()
        .collect();
    assert_eq!(seen, [u64::from(MAX_MANA - COST)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_resting_creature_regains_a_third_of_its_max_mana_each_regeneration() {
    let shard = fixture("creature-mana-rest");
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_sql("UPDATE game_world_entity SET godmode = true WHERE guid = 1");
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "2"],
    );
    let creature = wolf(&shard);
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_ai_state WHERE creature_guid = {creature}"
    ));
    shard.insert_row(
        "game_creature_ai_state",
        &[
            ("creature_guid", &creature),
            ("engagement_id", &1),
            ("react_state", &0),
        ],
    );
    shard.assert_call("debug_set_power", &[&creature.to_string(), "0"]);
    let mut gains = Vec::new();
    let mut last = 0;
    for _ in 0..20 {
        shard.assert_call("debug_advance_roll_batch", &["20"]);
        let (power, _) = mana(&shard, creature);
        if power != last {
            gains.push(power - last);
            last = power;
        }
        if gains.len() == 2 {
            break;
        }
    }
    assert_eq!(
        gains,
        [MAX_MANA / 3, MAX_MANA / 3],
        "vmangos Creature::RegenerateMana gives maxValue / 3 every 5 s"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_summoned_pet_holds_its_templates_mana_or_the_pet_stats_of_its_owners_level() {
    let shard = fixture("creature-mana-pet");
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_set_level", &["1", "20"]);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &SUMMON_PET),
            ("name", &"Summon pet fixture"),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SUMMON_PET, 0)),
            ("spell_id", &SUMMON_PET),
            ("effect_index", &0),
            ("kind", &E_SUMMON_PET),
            ("target", &T_SELF),
            ("p_0", &TEST_WOLF_ENTRY),
            ("p_0_kind", &P_ENTRY),
        ],
    );
    shard.assert_call("debug_force_cast_at", &["1", &SUMMON_PET.to_string(), "1"]);
    assert_eq!(
        mana(&shard, PET),
        (MAX_MANA, MAX_MANA),
        "vmangos Pet::InitStatsForLevel falls back to the template's class-level mana"
    );

    // vmangos `pet_levelstats`: the demon's health, mana and armor at its owner's level.
    shard.insert_row(
        "game_pet_level_stats",
        &[
            ("id", &((u64::from(TEST_WOLF_ENTRY) << 8) | 20)),
            ("entry", &TEST_WOLF_ENTRY),
            ("level", &20),
            ("health", &457),
            ("mana", &643),
            ("armor", &910),
            ("intellect", &70),
            ("spirit", &84),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET gcd_ms = 0, cooldown_ms = 0 WHERE spell_id = {SUMMON_PET}"
    ));
    shard.assert_call("debug_force_cast_at", &["1", &SUMMON_PET.to_string(), "1"]);
    let pet = &shard.query_rows(&format!(
        "SELECT level, health, max_health, power, max_power, armor FROM game_world_entity \
         WHERE guid = {PET}"
    ))[0];
    let stat = |column| number::<u32>(pet, column);
    assert_eq!(
        (
            stat("level"),
            stat("health"),
            stat("max_health"),
            stat("power"),
            stat("max_power"),
            stat("armor")
        ),
        (20, 457, 457, 643, 643, 910)
    );
}
