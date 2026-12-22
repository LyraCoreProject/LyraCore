mod support;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use lyracore_package_delta::fixture_ids::{
    FLIGHT_MASTER_ENTRY, TEST_WOLF_ELDER_ENTRY, TEST_WOLF_ENTRY,
};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::creature_traits::{
    IGNORES_SIGHT, KEEPS_POSITIVE_AURAS, NO_REGENERATION, RESTS,
};
use lyracore_shared::constants::type_mask;
use lyracore_shared::constants::unit_flags::IN_COMBAT;
use lyracore_shared::guid;
use lyracore_shared::spell::taxonomy::{
    A_MOD_HEALTH_REGEN_PCT, A_PERIODIC_DAMAGE, A_TRANSFORM, CAST_FLAG_AREA_AURA,
    CAST_FLAG_IGNORE_RESISTANCES, E_DAMAGE, E_TRIGGER, P_ENTRY, T_AREA_ENEMY, T_SELF,
};
use spacetimedb::Timestamp;
use support::{
    enter_viewer, event_rows, fence_subscription, load_spawns, number, object_updates, poll_until,
    subscribe_with_fence, world_spawn, ReducerConnection, Row, Standalone, POLL_TIMEOUT,
};

const TEMPLATE_AURA: u32 = 5_150_301;
const SPAWN_AURA: u32 = 5_150_302;
// World Source Fire Shield: a periodic trigger on an unchanneled spell, and the spell it triggers.
const FIRE_SHIELD: u32 = 11_966;
const FIRE_SHIELD_PULSE: u32 = 11_968;
const MOUNT_DISPLAY: u32 = 2_404;
// vmangos UNIT_STAND_STATE_SLEEP and Emotes.dbc EMOTE_STATE_WORK.
const SLEEPING: u8 = 3;
const WORKING: u32 = 233;
const SHEATH_MELEE: u32 = 1;
// Build 5875 UNIT_FIELD_BOUNDINGRADIUS, UNIT_FIELD_COMBATREACH, UNIT_FIELD_MOUNTDISPLAYID,
// UNIT_FIELD_BYTES_1 and UNIT_NPC_EMOTESTATE.
const BOUNDING_RADIUS: &str = "field_129";
const COMBAT_REACH: &str = "field_130";
const MOUNT: &str = "field_133";
const BYTES_1: &str = "field_138";
const EMOTE_STATE: &str = "field_148";
// UPDATETYPE_VALUES; 2 and 3 are the CREATE kinds.
const VALUES: u64 = 0;
const CORPSE_DECAY_MICROS: i64 = 300_000_000;

fn publish(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    for spell_id in [TEMPLATE_AURA, SPAWN_AURA] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell_id),
                ("name", &"Rest Aura fixture"),
                ("gcd_ms", &0),
                ("duration_ms", &u32::MAX),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell_id, 0)),
                ("spell_id", &spell_id),
                ("effect_index", &0),
                ("kind", &A_MOD_HEALTH_REGEN_PCT),
                ("target", &T_SELF),
            ],
        );
    }
    shard
}

/// A Shard on the virtual clock with Character 1 in the world and unharmed by anything.
fn stage(name: &str) -> Standalone {
    let shard = publish(name);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_sql("UPDATE game_world_entity SET godmode = true WHERE guid = 1");
    shard
}

fn mounted_template_with_an_aura(shard: &Standalone) {
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET mount_display_id = {MOUNT_DISPLAY}, \
         aura_1 = {TEMPLATE_AURA} WHERE entry = {TEST_WOLF_ENTRY}"
    ));
}

/// Spawns a wolf beside Character 1 that reacts to the world as `react_state` says.
fn wolf_beside(shard: &Standalone, react_state: u8) -> u64 {
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "2"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .map(|row| number::<u64>(row, "guid"))
        .max()
        .expect("the spawned wolf must exist");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = true, health = 1000, \
         max_health = 1000 WHERE guid = {wolf}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_ai_state WHERE creature_guid = {wolf}"
    ));
    shard.insert_row(
        "game_creature_ai_state",
        &[
            ("creature_guid", &wolf),
            ("engagement_id", &1),
            ("react_state", &react_state),
        ],
    );
    wolf
}

fn entity(shard: &Standalone, guid: u64) -> Row {
    shard
        .query_rows(&format!(
            "SELECT * FROM game_world_entity WHERE guid = {guid}"
        ))
        .pop()
        .unwrap_or_else(|| panic!("creature {guid} must be in the world"))
}

/// The stand state, sheath state, emote state and mount a creature shows.
fn pose(shard: &Standalone, guid: u64) -> (u32, u32, u32, u32) {
    let row = entity(shard, guid);
    (
        number::<u32>(&row, "unit_bytes_1") & 0xFF,
        number::<u32>(&row, "unit_bytes_2") & 0xFF,
        number(&row, "emote_state"),
        number(&row, "mount_display_id"),
    )
}

/// The Aura row id and spell of each Aura a unit holds, by spell.
fn auras(shard: &Standalone, guid: u64) -> Vec<(u32, u64)> {
    let mut held: Vec<(u32, u64)> = shard
        .query_rows(&format!(
            "SELECT id, spell_id FROM game_aura WHERE target_guid = {guid}"
        ))
        .iter()
        .map(|row| (number(row, "spell_id"), number(row, "id")))
        .collect();
    held.sort_unstable();
    held
}

fn spells(auras: &[(u32, u64)]) -> Vec<u32> {
    auras.iter().map(|(spell_id, _)| *spell_id).collect()
}

fn micros(row: &Row, column: &str) -> i64 {
    Timestamp::parse_from_rfc3339(&row[column])
        .unwrap_or_else(|error| panic!("invalid {column} {:?}: {error}", row[column]))
        .to_micros_since_unix_epoch()
}

/// The fields of the one CREATE the viewer receives for each of `guids`.
fn creates(viewer: &mut ReducerConnection, guids: &[u64]) -> Vec<BTreeMap<String, u64>> {
    let connection = viewer.connection_id();
    let deadline = Instant::now() + POLL_TIMEOUT;
    let mut packets = viewer.drain_packets();
    loop {
        let found: Vec<Vec<_>> = guids
            .iter()
            .map(|&guid| {
                object_updates(&packets, connection, guid)
                    .into_iter()
                    .filter(|(kind, _)| *kind != VALUES)
                    .map(|(_, values)| values)
                    .collect()
            })
            .collect();
        if found.iter().all(|creates| creates.len() == 1) {
            return found.into_iter().flatten().collect();
        }
        assert!(
            Instant::now() < deadline,
            "the viewer must receive one CREATE for each creature, got {found:?}"
        );
        packets.extend(viewer.wait_for_packets(Duration::from_secs(1)).unwrap());
    }
}

fn leave_grid(shard: &Standalone) {
    let character = entity(shard, 1);
    shard.assert_call(
        "debug_teleport",
        &[
            "1",
            &character["map_id"],
            &(number::<f32>(&character, "x") + 1_000.0).to_string(),
            &character["y"],
            &character["z"],
            "0",
        ],
    );
    shard.assert_call("debug_advance_roll_batch", &["700"]);
    shard.assert_call("debug_advance_roll_batch", &["40"]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_without_an_addon_drops_its_scripted_pose_on_evade() {
    let shard = stage("creature-rest-no-addon");
    let wolf = wolf_beside(&shard, 0);
    assert_eq!(number::<u32>(&entity(&shard, wolf), "traits") & RESTS, 0);
    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &["1", &wolf.to_string(), "10", "50000"],
    );
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    assert_ne!(
        number::<u32>(&entity(&shard, wolf), "unit_flags") & IN_COMBAT,
        0
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_1 = {SLEEPING}, unit_bytes_2 = 2, emote_state = {WORKING} WHERE guid = {wolf}"
    ));
    leave_grid(&shard);
    assert_eq!(pose(&shard, wolf), (0, SHEATH_MELEE, 0, 0));
}

fn summon_wolf(shard: &Standalone, instruction: &str) -> u64 {
    let rule = |entry, action: &str| {
        lyracore_shared::eventai::encode_definition(
            &format!("entry:{entry}"),
            &format!("1,spawn,100,4294967295,once,all,ordinary,{action}"),
        )
    };
    let rules = [
        rule(
            FLIGHT_MASTER_ENTRY,
            &format!("spawn-at-actor:{TEST_WOLF_ENTRY}:self:0:with-corpse"),
        ),
        rule(TEST_WOLF_ENTRY, instruction),
    ]
    .join("\n");
    shard.assert_call(
        "import_creature_ai_definitions",
        &[&serde_json::to_string(&rules).unwrap()],
    );
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &FLIGHT_MASTER_ENTRY.to_string(), "2"],
    );
    let summons = shard.query_rows("SELECT creature_guid FROM game_creature_ai_summon_origin");
    assert_eq!(summons.len(), 1);
    number(&summons[0], "creature_guid")
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_script_summon_takes_back_its_mount_and_aura_on_evade() {
    let shard = stage("creature-rest-summon");
    mounted_template_with_an_aura(&shard);
    let wolf = summon_wolf(&shard, "set-react-state:passive");
    let at_spawn = auras(&shard, wolf);
    assert_eq!(spells(&at_spawn), [TEMPLATE_AURA]);
    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &["1", &wolf.to_string(), "10", "50000"],
    );
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    assert_eq!(pose(&shard, wolf).3, 0);
    leave_grid(&shard);
    assert_eq!(pose(&shard, wolf).3, MOUNT_DISPLAY);
    let home = auras(&shard, wolf);
    assert_eq!(spells(&home), [TEMPLATE_AURA]);
    assert_ne!(home, at_spawn);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_script_summon_changes_template_auras_but_keeps_its_original_mount() {
    let shard = stage("creature-rest-summon-template");
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    mounted_template_with_an_aura(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET mount_display_id = 239, aura_1 = {SPAWN_AURA} WHERE entry = {TEST_WOLF_ELDER_ENTRY}"
    ));
    let wolf = summon_wolf(
        &shard,
        &format!("update-creature-template:{TEST_WOLF_ELDER_ENTRY}"),
    );
    assert_eq!(
        number::<u32>(&entity(&shard, wolf), "entry"),
        TEST_WOLF_ELDER_ENTRY
    );
    assert_eq!(pose(&shard, wolf).3, MOUNT_DISPLAY);
    assert_eq!(spells(&auras(&shard, wolf)), [SPAWN_AURA]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_spawns_in_the_rest_state_of_its_spawn_else_of_its_template() {
    let shard = publish("creature-rest-spawn");
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    mounted_template_with_an_aura(&shard);
    let (viewer_guid, mut viewer) = enter_viewer(&shard, "Watcher");
    let at = entity(&shard, viewer_guid);
    let map_id: u32 = number(&at, "map_id");
    let beside = |dx: f32| {
        [
            number::<f32>(&at, "x") + dx,
            number(&at, "y"),
            number(&at, "z"),
        ]
    };
    let sleeper = guid::creature(TEST_WOLF_ENTRY, 900_001);
    let rider = guid::creature(TEST_WOLF_ENTRY, 900_002);
    viewer.drain_packets();
    load_spawns(
        &shard,
        "insert",
        &[
            lyracore_module::CreatureSpawn {
                stand_state: SLEEPING,
                emote_state: WORKING,
                mount_display_id: 0,
                aura_1: SPAWN_AURA,
                ..world_spawn(sleeper, TEST_WOLF_ENTRY, map_id, beside(5.0), 0, 0)
            },
            world_spawn(rider, TEST_WOLF_ENTRY, map_id, beside(-5.0), 0, 0),
        ],
    );
    assert!(
        poll_until(POLL_TIMEOUT, || {
            shard
                .query_rows(&format!(
                    "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
                ))
                .iter()
                .filter(|row| [sleeper, rider].contains(&number(row, "guid")))
                .count()
                == 2
        }),
        "both loaded spawns must enter the world"
    );

    assert_eq!(
        pose(&shard, sleeper),
        (u32::from(SLEEPING), SHEATH_MELEE, WORKING, 0),
        "a spawn's own state, and its mount 0 that rides nothing"
    );
    assert_eq!(spells(&auras(&shard, sleeper)), [SPAWN_AURA]);
    assert_eq!(
        pose(&shard, rider),
        (0, SHEATH_MELEE, 0, MOUNT_DISPLAY),
        "a spawn with no state of its own stands armed on its template's mount"
    );
    assert_eq!(spells(&auras(&shard, rider)), [TEMPLATE_AURA]);

    let [slept, rode] = <[_; 2]>::try_from(creates(&mut viewer, &[sleeper, rider])).unwrap();
    assert_eq!(
        (
            slept.get(BYTES_1).map(|bytes| bytes & 0xFF),
            slept.get(EMOTE_STATE),
            slept.get(MOUNT)
        ),
        (Some(u64::from(SLEEPING)), Some(&u64::from(WORKING)), None)
    );
    assert_eq!(
        (rode.get(EMOTE_STATE), rode.get(MOUNT)),
        (None, Some(&u64::from(MOUNT_DISPLAY)))
    );
    for create in [&slept, &rode] {
        for extent in [BOUNDING_RADIUS, COMBAT_REACH] {
            let yards = f32::from_bits(create[extent] as u32);
            assert!(yards > 0.0, "{extent} is {yards} yd in {create:?}");
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn combat_takes_a_creature_out_of_its_rest_state_and_home_gives_it_back() {
    let shard = stage("creature-rest-combat");
    mounted_template_with_an_aura(&shard);
    let wolf = wolf_beside(&shard, 0);
    assert_eq!(pose(&shard, wolf), (0, SHEATH_MELEE, 0, MOUNT_DISPLAY));
    let at_spawn = auras(&shard, wolf);
    assert_eq!(spells(&at_spawn), [TEMPLATE_AURA]);
    shard.assert_sql(&format!(
        "UPDATE game_creature_spawn SET stand_state = {SLEEPING}, emote_state = {WORKING} \
         WHERE guid = {wolf}"
    ));

    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &["1", &wolf.to_string(), "10", "50000"],
    );
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    assert_ne!(
        number::<u32>(&entity(&shard, wolf), "unit_flags") & IN_COMBAT,
        0
    );
    assert_eq!(
        pose(&shard, wolf),
        (0, SHEATH_MELEE, 0, 0),
        "vmangos Creature::OnEnterCombat stands a creature up and dismounts it"
    );
    assert_eq!(
        auras(&shard, wolf),
        at_spawn,
        "combat leaves a rest Aura on"
    );

    // Its only threat source leaves; the grid it fights in is checked every 30 s.
    leave_grid(&shard);
    assert_eq!(
        number::<u32>(&entity(&shard, wolf), "unit_flags") & IN_COMBAT,
        0,
        "the creature evades once nobody is near its grid"
    );
    assert_eq!(
        pose(&shard, wolf),
        (u32::from(SLEEPING), SHEATH_MELEE, WORKING, MOUNT_DISPLAY),
        "home again, the creature shows what its spawn row says now"
    );
    let home_again = auras(&shard, wolf);
    assert_eq!(spells(&home_again), [TEMPLATE_AURA]);
    assert_ne!(
        home_again, at_spawn,
        "the evade removes the Aura and home applies it again"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_template_that_keeps_its_positive_auras_holds_them_through_an_evade() {
    let shard = stage("creature-rest-keeps-auras");
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET aura_1 = {TEMPLATE_AURA}, \
         traits = {KEEPS_POSITIVE_AURAS} WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    let wolf = wolf_beside(&shard, 0);
    let at_spawn = auras(&shard, wolf);
    assert_eq!(spells(&at_spawn), [TEMPLATE_AURA]);

    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &["1", &wolf.to_string(), "10", "50000"],
    );
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    leave_grid(&shard);
    assert!(
        shard
            .query_rows(&format!(
                "SELECT id FROM game_threat WHERE creature_guid = {wolf}"
            ))
            .is_empty(),
        "the creature evades once nobody is near its grid"
    );
    assert_eq!(
        auras(&shard, wolf),
        at_spawn,
        "vmangos Creature::RemoveAurasAtReset leaves this template's positive Aura on"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_rest_area_aura_reaches_its_creatures_pet() {
    let shard = stage("creature-rest-area-aura");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_flags = {CAST_FLAG_AREA_AURA} WHERE spell_id = {TEMPLATE_AURA}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET radius_yd = 30.0 WHERE spell_id = {TEMPLATE_AURA}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET aura_1 = {TEMPLATE_AURA} \
         WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    let wolf = wolf_beside(&shard, 0);
    assert_eq!(spells(&auras(&shard, wolf)), [TEMPLATE_AURA]);

    let pet = guid::compose(guid::PET, guid::low(wolf));
    let at = entity(&shard, wolf);
    let no_identity = format!("0x{}", "00".repeat(32));
    shard.insert_row(
        "game_world_entity",
        &[
            ("guid", &pet),
            ("owner_identity", &no_identity),
            ("owner_guid", &wolf),
            ("map_id", &at["map_id"]),
            ("x", &at["x"]),
            ("y", &at["y"]),
            ("z", &at["z"]),
            ("type_mask", &type_mask::CREATURE),
            ("entry", &TEST_WOLF_ENTRY),
            ("health", &100),
            ("max_health", &100),
        ],
    );
    shard.assert_call("debug_advance_roll_batch", &["20"]);

    assert_eq!(
        spells(&auras(&shard, pet)),
        [TEMPLATE_AURA],
        "vmangos AreaAura::Update gives a creature's party Aura to its pet"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creatures_party_aura_reaches_the_units_of_its_faction_template() {
    const PACK_FACTION: u32 = 9_401;
    let shard = stage("creature-area-aura-faction");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_flags = {CAST_FLAG_AREA_AURA} WHERE spell_id = {TEMPLATE_AURA}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET radius_yd = 30.0 WHERE spell_id = {TEMPLATE_AURA}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET aura_1 = {TEMPLATE_AURA} \
         WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    let wolf = wolf_beside(&shard, 0);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET aura_1 = 0 WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    let packmate = wolf_beside(&shard, 0);
    assert!(spells(&auras(&shard, packmate)).is_empty());
    shard.insert_row(
        "game_faction_template",
        &[
            ("id", &PACK_FACTION),
            ("faction", &PACK_FACTION),
            ("faction_group", &2),
            ("friend_group", &2),
        ],
    );
    for unit in [wolf, packmate] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {PACK_FACTION} WHERE guid = {unit}"
        ));
    }
    shard.assert_call("debug_advance_roll_batch", &["20"]);

    assert_eq!(
        spells(&auras(&shard, packmate)),
        [TEMPLATE_AURA],
        "vmangos AREA_AURA_CREATURE_GROUP gives it to the units of the caster's faction template"
    );
    assert!(
        !spells(&auras(&shard, 1)).contains(&TEMPLATE_AURA),
        "a Character of another faction template gets none"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_periodic_rest_aura_ticks_on_a_creature_that_stays_asleep() {
    const MOVEMENT_RANDOM: u8 = 1;
    let shard = stage("creature-rest-periodic");
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET kind = {A_PERIODIC_DAMAGE}, period_ms = 1000, \
         base_points = 1 WHERE spell_id = {TEMPLATE_AURA}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET aura_1 = {TEMPLATE_AURA}, traits = {NO_REGENERATION}, \
         health = 1000, max_level_health = 1000 WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    let character = entity(&shard, 1);
    let map_id: u32 = number(&character, "map_id");
    let beside = |dx: f32| {
        [
            number::<f32>(&character, "x") + dx,
            number(&character, "y"),
            number(&character, "z"),
        ]
    };
    let near = guid::creature(TEST_WOLF_ENTRY, 900_011);
    let far = guid::creature(TEST_WOLF_ENTRY, 900_012);
    load_spawns(
        &shard,
        "insert",
        &[
            world_spawn(
                near,
                TEST_WOLF_ENTRY,
                map_id,
                beside(10.0),
                MOVEMENT_RANDOM,
                0,
            ),
            world_spawn(
                far,
                TEST_WOLF_ENTRY,
                map_id,
                beside(2_000.0),
                MOVEMENT_RANDOM,
                0,
            ),
        ],
    );
    // On the virtual clock a loaded spawn enters when the creature tick runs.
    shard.assert_call("debug_advance_roll_batch", &["20"]);
    let at_spawn: u32 = number(&entity(&shard, far), "health");
    let has_leg = |guid: u64| {
        !shard
            .query_rows(&format!(
                "SELECT guid FROM game_creature_spline WHERE guid = {guid}"
            ))
            .is_empty()
    };

    let mut near_wandered = false;
    for second in 0..240 {
        shard.assert_call("debug_advance_roll_batch", &["20"]);
        near_wandered |= has_leg(near);
        assert!(
            !has_leg(far),
            "a creature no player is near takes no leg while it holds a rest Aura"
        );
        if near_wandered && second >= 30 {
            break;
        }
    }

    assert!(near_wandered, "the same creature near a player wanders");
    let far_row = entity(&shard, far);
    assert_eq!(number::<u32>(&far_row, "unit_flags") & IN_COMBAT, 0);
    assert!(
        number::<u32>(&far_row, "health") < at_spawn,
        "the periodic rest Aura ticks on the sleeping creature"
    );
}

/// Makes faction template 14 hostile to Character 1's faction template 1.
fn hostile_factions(shard: &Standalone) {
    for (id, faction, group, friends, enemies) in [(1, 1, 3, 2, 12), (14, 16, 8, 0, 1)] {
        shard.assert_sql(&format!(
            "DELETE FROM game_faction_template WHERE id = {id}"
        ));
        shard.insert_row(
            "game_faction_template",
            &[
                ("id", &id),
                ("faction", &faction),
                ("faction_group", &group),
                ("friend_group", &friends),
                ("enemy_group", &enemies),
            ],
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_rest_spell_that_holds_no_aura_is_never_cast() {
    let shard = stage("creature-rest-unheld");
    hostile_factions(&shard);
    for (spell_id, name) in [
        (FIRE_SHIELD, "Fire Shield"),
        (FIRE_SHIELD_PULSE, "Fire Shield pulse"),
    ] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell_id),
                ("name", &name),
                ("gcd_ms", &0),
                ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
            ],
        );
    }
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(FIRE_SHIELD, 0)),
            ("spell_id", &FIRE_SHIELD),
            ("effect_index", &0),
            ("kind", &E_TRIGGER),
            ("period_ms", &5_000),
            ("target", &T_SELF),
            ("trigger_spell", &FIRE_SHIELD_PULSE),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(FIRE_SHIELD_PULSE, 0)),
            ("spell_id", &FIRE_SHIELD_PULSE),
            ("effect_index", &0),
            ("kind", &E_DAMAGE),
            ("base_points", &5),
            ("target", &T_AREA_ENEMY),
            ("radius_yd", &10.0),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET aura_1 = {FIRE_SHIELD}, faction_template = 14, \
         traits = {IGNORES_SIGHT} WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    shard.assert_sql("UPDATE game_world_entity SET godmode = false WHERE guid = 1");
    let before: u32 = number(&entity(&shard, 1), "health");
    let events = subscribe_with_fence(
        &shard,
        &["SELECT * FROM game_spell_cast_event_live WHERE kind = 2"],
    );
    let casts = || {
        fence_subscription(&shard, &events);
        event_rows(&events, "game_spell_cast_event_live")
            .iter()
            .filter(|go| {
                [FIRE_SHIELD, FIRE_SHIELD_PULSE]
                    .map(|spell| spell.to_string())
                    .contains(&go["spell_id"])
            })
            .count()
    };

    let wolf = wolf_beside(&shard, 0);

    assert_eq!(casts(), 0, "no SMSG_SPELL_GO");
    assert_eq!(number::<u32>(&entity(&shard, 1), "health"), before);
    assert_eq!(number::<u32>(&entity(&shard, wolf), "traits") & RESTS, 0);

    let (caster, spell) = (wolf.to_string(), FIRE_SHIELD.to_string());
    shard.assert_call("debug_cast_at", &[&caster, &spell, &caster]);
    assert!(
        number::<u32>(&entity(&shard, 1), "health") < before,
        "the same spell, cast, does hit the Character beside the creature"
    );
}

/// A wolf with a mounted, sleeping rest state that fights Character 1, about 30 yd from home.
fn resting_wolf_in_a_fight(shard: &Standalone) -> u64 {
    mounted_template_with_an_aura(shard);
    let wolf = wolf_beside(shard, 0);
    shard.assert_sql(&format!(
        "UPDATE game_creature_spawn SET stand_state = {SLEEPING} WHERE guid = {wolf}"
    ));
    shard.assert_call("debug_engage", &[&wolf.to_string(), "1"]);
    shard.assert_call("debug_advance_roll_batch", &["10"]);
    assert_eq!(
        pose(shard, wolf),
        (0, SHEATH_MELEE, 0, 0),
        "the creature stands up and dismounts to fight"
    );
    let home = shard
        .query_rows(&format!(
            "SELECT x FROM game_creature_spawn WHERE guid = {wolf}"
        ))
        .pop()
        .unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_creature_spawn SET x = {} WHERE guid = {wolf}",
        number::<f32>(&home, "x") + 30.0
    ));
    wolf
}

fn returning_home(shard: &Standalone, guid: u64) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT creature_guid FROM game_creature_ai_returning_home WHERE creature_guid = {guid}"
        ))
        .is_empty()
}

/// Advances until the creature is home, and checks it shows its rest state there.
fn rests_again(shard: &Standalone, wolf: u64) {
    for _ in 0..30 {
        if !returning_home(shard, wolf) {
            break;
        }
        shard.assert_call("debug_advance_roll_batch", &["20"]);
    }
    assert!(!returning_home(shard, wolf), "the creature arrives home");
    assert_eq!(
        pose(shard, wolf),
        (u32::from(SLEEPING), SHEATH_MELEE, 0, MOUNT_DISPLAY)
    );
    assert_eq!(spells(&auras(shard, wolf)), [TEMPLATE_AURA]);
}

fn kill_victim_on_next_swing(shard: &Standalone, wolf: u64) {
    shard.assert_call("debug_set_health", &["1", "1"]);
    shard.assert_call(
        "debug_script_swing_draws",
        &[&wolf.to_string(), "[9999,9999,9999,9999]"],
    );
    shard.force_melee_swing(wolf);
    shard.assert_call("debug_advance_roll_batch", &["4"]);
    assert_eq!(entity(shard, 1)["dead"], "true");
    assert!(
        returning_home(shard, wolf),
        "vmangos Creature::OnLeaveCombat evades a creature that has nobody left to fight"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_that_kills_its_victim_walks_home_and_rests_again() {
    let shard = stage("creature-rest-victim-dies");
    shard.assert_sql("UPDATE game_world_entity SET godmode = false WHERE guid = 1");
    let wolf = resting_wolf_in_a_fight(&shard);

    kill_victim_on_next_swing(&shard, wolf);
    rests_again(&shard, wolf);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_evading_creature_logs_the_incoming_spell_as_absorbed() {
    let shard = stage("creature-rest-evading-impact");
    shard.assert_sql("UPDATE game_world_entity SET godmode = false WHERE guid = 1");
    let wolf = resting_wolf_in_a_fight(&shard);
    let events = subscribe_with_fence(&shard, &["SELECT * FROM game_spell_impact_event_live"]);
    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &["1", &wolf.to_string(), "59", "500000"],
    );
    kill_victim_on_next_swing(&shard, wolf);
    shard.assert_call("debug_advance_roll_batch", &["6"]);
    fence_subscription(&shard, &events);
    let logs = event_rows(&events, "game_spell_impact_event_live");
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0]["damage"], "0");
    assert_eq!(logs[0]["absorbed"], "59");
    assert!(returning_home(&shard, wolf));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_whose_fight_lapses_walks_home_and_rests_again() {
    let shard = stage("creature-rest-combat-lapses");
    let wolf = resting_wolf_in_a_fight(&shard);

    // Nothing disengages it: the fight is gone and its combat time runs out.
    shard.assert_sql(&format!(
        "DELETE FROM game_melee_attack WHERE attacker_guid = {wolf}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_threat WHERE creature_guid = {wolf}"
    ));
    shard.assert_call("debug_advance_roll_batch", &["20"]);
    assert_eq!(
        pose(&shard, wolf),
        (0, SHEATH_MELEE, 0, 0),
        "its combat time has not run out"
    );
    // The return begins when combat lapses and ends when the wolf reaches its spawn.
    for _ in 0..15 {
        if pose(&shard, wolf).3 == MOUNT_DISPLAY {
            break;
        }
        shard.assert_call("debug_advance_roll_batch", &["20"]);
    }

    rests_again(&shard, wolf);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_killed_creature_respawns_inside_its_spawns_range() {
    const MIN_SECS: i64 = 600;
    const MAX_SECS: i64 = 3_000_000;
    let shard = stage("creature-rest-respawn-range");
    let wolf = wolf_beside(&shard, 0);
    shard.assert_sql(&format!(
        "UPDATE game_creature_spawn SET respawn_secs = {MIN_SECS}, respawn_max_secs = {MAX_SECS} \
         WHERE guid = {wolf}"
    ));
    shard.assert_call("debug_kill_creature", &["1", &wolf.to_string()]);
    let spawn_query = format!("SELECT * FROM game_creature_spawn WHERE guid = {wolf}");
    let dead = shard.query_rows(&spawn_query).remove(0);
    let died_micros = micros(&dead, "despawn_at") - CORPSE_DECAY_MICROS;
    let respawn_micros = micros(&dead, "respawn_at");
    let delay_secs = (respawn_micros - died_micros) / 1_000_000;
    assert!(
        (MIN_SECS..=MAX_SECS).contains(&delay_secs),
        "the respawn is {delay_secs} s after the death"
    );

    let body = format!("SELECT guid FROM game_world_entity WHERE guid = {wolf}");
    shard.assert_call("debug_advance_roll_batch", &["4000"]);
    assert_eq!(
        shard.query_rows(&body).len(),
        1,
        "still there at 200 seconds"
    );
    shard.assert_call("debug_advance_roll_batch", &["2050"]);
    assert!(
        shard.query_rows(&body).is_empty(),
        "gone after five minutes"
    );
    assert_eq!(
        micros(&shard.query_rows(&spawn_query)[0], "respawn_at"),
        respawn_micros,
        "the decay keeps the time rolled at death"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_whose_template_does_not_aggro_notices_no_character() {
    let shard = stage("creature-rest-no-aggro");
    hostile_factions(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET aggro_range = 20, traits = {IGNORES_SIGHT} \
         WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    let wolf = wolf_beside(&shard, 2);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = 14 WHERE guid = {wolf}"
    ));
    shard.assert_sql("UPDATE game_world_entity SET godmode = false WHERE guid = 1");
    let attacks = || {
        shard.query_rows(&format!(
            "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {wolf}"
        ))
    };

    shard.assert_call("debug_advance_roll_batch", &["60"]);
    assert!(
        attacks().is_empty(),
        "a hostile creature that ignores sight lets a Character stand beside it"
    );

    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET traits = 0 WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    shard.assert_call("debug_advance_roll_batch", &["60"]);
    assert_eq!(
        attacks().first().map(|row| row["target_guid"].as_str()),
        Some("1"),
        "without the trait the same creature attacks"
    );
}

/// One EventAI rule for every Test Wolf, run as it spawns.
fn on_spawn(shard: &Standalone, instruction: &str) {
    let rules = format!("1,spawn,100,4294967295,once,all,ordinary,{instruction}");
    shard.assert_call(
        "import_creature_ai_definitions",
        &[
            &serde_json::to_string(&lyracore_shared::eventai::encode_definition(
                &format!("entry:{TEST_WOLF_ENTRY}"),
                &rules,
            ))
            .unwrap(),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_scripts_faction_override_leaves_a_creature_on_its_mount() {
    let shard = publish("creature-rest-override-mount");
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    mounted_template_with_an_aura(&shard);
    on_spawn(&shard, "faction:35");

    let wolf = wolf_beside(&shard, 0);

    assert_eq!(entity(&shard, wolf)["faction_template"], "35");
    assert_eq!(
        pose(&shard, wolf).3,
        MOUNT_DISPLAY,
        "vmangos changes the faction alone"
    );
}

/// Waits until the viewer's latest VALUES update of `field` for `guid` reads `wanted`.
fn sees_value(viewer: &mut ReducerConnection, guid: u64, field: &str, wanted: u64) {
    let connection = viewer.connection_id();
    let deadline = Instant::now() + POLL_TIMEOUT;
    let mut packets = viewer.drain_packets();
    loop {
        let last = object_updates(&packets, connection, guid)
            .into_iter()
            .filter(|(kind, _)| *kind == VALUES)
            .filter_map(|(_, values)| values.get(field).copied())
            .next_back();
        if last == Some(wanted) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the viewer must see {field} of {guid} read {wanted}, last {last:?}"
        );
        packets.extend(viewer.wait_for_packets(Duration::from_secs(1)).unwrap());
    }
}

fn arm(shard: &Standalone, entry: u32, item: u32, display: u32) {
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &item),
            ("name", &format!("Fixture weapon {item}")),
            ("class", &2u8),
            ("display_id", &display),
            ("inventory_type", &13u8),
        ],
    );
    shard.insert_row(
        "game_creature_equipment",
        &[
            ("id", &(u64::from(entry) << 8)),
            ("entry", &entry),
            ("weight", &1u32),
            ("main_hand", &item),
            ("off_hand", &0u32),
            ("ranged", &0u32),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_transformed_creature_takes_the_templates_equipment_and_extents_until_the_aura_ends() {
    const TRANSFORM: u32 = 5_150_303;
    const TRANSFORM_DISPLAY: u32 = 5_150_500;
    const OWN_WEAPON_DISPLAY: u32 = 8_478;
    const FORM_WEAPON_DISPLAY: u32 = 7_555;
    const FORM_REACH_YD: f32 = 3.0;
    let shard = publish("creature-rest-transform");
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    arm(&shard, TEST_WOLF_ENTRY, 5_150_401, OWN_WEAPON_DISPLAY);
    arm(
        &shard,
        TEST_WOLF_ELDER_ENTRY,
        5_150_402,
        FORM_WEAPON_DISPLAY,
    );
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET display_id = {TRANSFORM_DISPLAY}, scale = 1.0 \
         WHERE entry = {TEST_WOLF_ELDER_ENTRY}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET scale = 1.0 WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    shard.insert_row(
        "game_display_combat_reach",
        &[
            ("display_id", &TRANSFORM_DISPLAY),
            ("combat_reach", &FORM_REACH_YD),
            ("display_scale", &1.0),
            ("bounding_radius", &0.389),
        ],
    );
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &TRANSFORM),
            ("name", &"Transform fixture"),
            ("gcd_ms", &0),
            ("duration_ms", &u32::MAX),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(TRANSFORM, 0)),
            ("spell_id", &TRANSFORM),
            ("effect_index", &0),
            ("kind", &A_TRANSFORM),
            ("target", &T_SELF),
            ("p_0", &TEST_WOLF_ELDER_ENTRY),
            ("p_0_kind", &P_ENTRY),
        ],
    );
    let (viewer_guid, mut viewer) = enter_viewer(&shard, "Watcher");
    let wolves = || {
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
            ))
            .iter()
            .map(|row| number::<u64>(row, "guid"))
            .collect::<Vec<_>>()
    };
    let before = wolves();
    viewer.drain_packets();
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&viewer_guid.to_string(), &TEST_WOLF_ENTRY.to_string(), "2"],
    );
    let wolf = wolves()
        .into_iter()
        .find(|guid| !before.contains(guid))
        .expect("the spawned wolf must exist");
    let [created] = <[_; 1]>::try_from(creates(&mut viewer, &[wolf])).unwrap();
    let weapon = || {
        shard
            .query_rows(&format!(
                "SELECT main_hand FROM game_encounter_equip WHERE creature_guid = {wolf}"
            ))
            .first()
            .map(|row| number::<u32>(row, "main_hand"))
    };
    assert_eq!(weapon(), Some(OWN_WEAPON_DISPLAY));
    let (caster, spell) = (wolf.to_string(), TRANSFORM.to_string());

    shard.assert_call("debug_cast_at", &[&caster, &spell, &caster]);
    assert_eq!(weapon(), Some(FORM_WEAPON_DISPLAY));
    sees_value(
        &mut viewer,
        wolf,
        COMBAT_REACH,
        u64::from(FORM_REACH_YD.to_bits()),
    );

    shard.assert_call("debug_shed_spell_auras", &[&caster, &spell]);
    assert_eq!(weapon(), Some(OWN_WEAPON_DISPLAY));
    sees_value(&mut viewer, wolf, COMBAT_REACH, created[COMBAT_REACH]);

    shard.assert_sql(&format!(
        "DELETE FROM game_creature_equipment WHERE entry = {TEST_WOLF_ELDER_ENTRY}"
    ));
    shard.assert_call("debug_cast_at", &[&caster, &spell, &caster]);
    assert_eq!(weapon(), None, "a template with no equipment hides it");
    shard.assert_call("debug_shed_spell_auras", &[&caster, &spell]);
    assert_eq!(weapon(), Some(OWN_WEAPON_DISPLAY));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_scripts_state_emote_stays_on_the_creature() {
    let shard = publish("creature-rest-state-emote");
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    on_spawn(&shard, &format!("emote:{WORKING}:self"));
    let wolf = wolf_beside(&shard, 0);
    assert_eq!(
        number::<u32>(&entity(&shard, wolf), "emote_state"),
        WORKING,
        "vmangos Unit::HandleEmote keeps a state emote in UNIT_NPC_EMOTESTATE"
    );
}
