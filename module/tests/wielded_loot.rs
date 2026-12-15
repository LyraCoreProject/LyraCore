mod support;

use lyracore_package_delta::fixture_ids::{FIXTURE_JERKY, TEST_WOLF_ELDER_ENTRY, TEST_WOLF_ENTRY};
use lyracore_package_delta::{packed_creature_spawn_guid, packed_spell_effect_id};
use lyracore_shared::constants::creature_traits::WIELDS_LOOT;
use lyracore_shared::spell::taxonomy::{E_PICKPOCKET, T_TARGET_ANY};
use support::{load_spawns, number, wolves_beside, world_spawn, Standalone};

const CHARACTER: u64 = 1;
const VIRTUAL_START_SECS: i64 = 1_800_000_000;
const PICKPOCKET: u32 = 5_301_100;
const RESPAWNING_WOLF: u32 = 3_001_001;
const DRESSED_WOLF: u32 = 3_001_002;
const FESTIVAL: u32 = 5_301_300;

const AXE: u32 = 5_301_001;
const SHIELD: u32 = 5_301_002;
const BOW: u32 = 5_301_003;
const STAFF: u32 = 5_301_004;
const AXE_DISPLAY: u32 = 8_478;
const SHIELD_DISPLAY: u32 = 18_730;
const BOW_DISPLAY: u32 = 8_106;
const STAFF_DISPLAY: u32 = 5_150;

// Item classes and inventory types of build 5875: weapon 2, armor 4; one-hand 13, shield 14,
// ranged 15, two-hand 17.
const WEAPONS: [(u32, u8, u8, u32); 4] = [
    (AXE, 2, 13, AXE_DISPLAY),
    (SHIELD, 4, 14, SHIELD_DISPLAY),
    (BOW, 2, 15, BOW_DISPLAY),
    (STAFF, 2, 17, STAFF_DISPLAY),
];

fn realm(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    shard.assert_call(
        "debug_start_virtual_clock",
        &[&(VIRTUAL_START_SECS * 1_000_000).to_string()],
    );
    for (entry, class, inventory_type, display) in WEAPONS {
        shard.insert_row(
            "game_item_template",
            &[
                ("entry", &entry),
                ("name", &format!("Wielded loot fixture {entry}")),
                ("class", &class),
                ("display_id", &display),
                ("inventory_type", &inventory_type),
            ],
        );
    }
    shard
}

/// The wolf template drops each of `items` every time; `wields` gives it CAN_WIELD_LOOT.
fn wolf_loot(shard: &Standalone, items: &[u32], wields: bool) {
    template_loot(shard, TEST_WOLF_ENTRY, items, wields);
}

fn template_loot(shard: &Standalone, entry: u32, items: &[u32], wields: bool) {
    let traits = if wields { WIELDS_LOOT } else { 0 };
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET traits = {traits} WHERE entry = {entry}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_loot WHERE creature_entry = {entry}"
    ));
    for (id, item) in ((u64::from(entry) << 8)..).zip(items) {
        shard.insert_row(
            "game_creature_loot",
            &[
                ("id", &id),
                ("creature_entry", &entry),
                ("item_entry", item),
                ("chance_bp", &10_000),
                ("count", &1),
                ("group_id", &0),
            ],
        );
    }
}

/// The item entries and displays a creature shows in main hand, off hand and ranged.
fn shown(shard: &Standalone, guid: u64) -> [(u32, u32); 3] {
    shard
        .query_rows(&format!(
            "SELECT * FROM game_encounter_equip WHERE creature_guid = {guid}"
        ))
        .first()
        .map_or([(0, 0); 3], |row| {
            [
                (number(row, "main_hand_item"), number(row, "main_hand")),
                (number(row, "off_hand_item"), number(row, "off_hand")),
                (number(row, "ranged_item"), number(row, "ranged")),
            ]
        })
}

fn kill(shard: &Standalone, wolf: u64) {
    shard.assert_call("debug_apply_damage", &[&wolf.to_string(), "1", "1"]);
    shard.assert_call("debug_kill_creature", &["1", &wolf.to_string()]);
}

fn corpse_items(shard: &Standalone, wolf: u64) -> Vec<u32> {
    let mut items: Vec<u32> = shard
        .query_rows(&format!(
            "SELECT item_entry FROM game_corpse_loot WHERE corpse_guid = {wolf}"
        ))
        .iter()
        .map(|row| number(row, "item_entry"))
        .collect();
    items.sort_unstable();
    items
}

fn wolf_beside(shard: &Standalone) -> u64 {
    wolves_beside(shard, "1", &[3.0])[0].parse().unwrap()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_wielder_shows_the_weapon_shield_and_bow_it_rolled_and_its_corpse_holds_that_roll() {
    let shard = realm("wielded-loot-spawn");
    wolf_loot(&shard, &[AXE, SHIELD, BOW, FIXTURE_JERKY], true);
    let wolf = wolf_beside(&shard);

    assert_eq!(
        shown(&shard, wolf),
        [
            (AXE, AXE_DISPLAY),
            (SHIELD, SHIELD_DISPLAY),
            (BOW, BOW_DISPLAY)
        ]
    );

    wolf_loot(&shard, &[], true);
    kill(&shard, wolf);
    let mut rolled = vec![AXE, SHIELD, BOW, FIXTURE_JERKY];
    rolled.sort_unstable();
    assert_eq!(
        corpse_items(&shard, wolf),
        rolled,
        "the corpse holds what the wolf rolled at spawn, not a roll of its emptied loot"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_that_does_not_wield_its_loot_shows_none_of_it_and_rolls_at_death() {
    let shard = realm("wielded-loot-none");
    wolf_loot(&shard, &[AXE], false);
    let wolf = wolf_beside(&shard);

    assert_eq!(shown(&shard, wolf), [(0, 0); 3]);

    wolf_loot(&shard, &[STAFF], false);
    kill(&shard, wolf);
    assert_eq!(corpse_items(&shard, wolf), [STAFF]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pickpocketed_wielder_keeps_its_weapons_and_rolls_its_body_loot_at_death() {
    let shard = realm("wielded-loot-pickpocket");
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET pickpocket_loot_id = {TEST_WOLF_ENTRY} WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &PICKPOCKET),
            ("name", &"Pickpocket fixture"),
            ("gcd_ms", &0),
            ("cooldown_ms", &0),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(PICKPOCKET, 0)),
            ("spell_id", &PICKPOCKET),
            ("kind", &E_PICKPOCKET),
            ("target", &T_TARGET_ANY),
        ],
    );
    wolf_loot(&shard, &[AXE], true);
    let wolf = wolf_beside(&shard);

    shard.assert_call(
        "debug_force_cast_at",
        &["1", &PICKPOCKET.to_string(), &wolf.to_string()],
    );
    wolf_loot(&shard, &[STAFF], true);
    kill(&shard, wolf);

    assert_eq!(shown(&shard, wolf)[0], (AXE, AXE_DISPLAY));
    assert_eq!(corpse_items(&shard, wolf), [STAFF]);
}

/// Imports a wolf spawn far enough from the Character that it engages nothing, and lets it spawn.
fn world_wolf(shard: &Standalone, low: u32) -> u64 {
    let at = shard.query_rows(&format!(
        "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {CHARACTER}"
    ))[0]
        .clone();
    let wolf = packed_creature_spawn_guid(TEST_WOLF_ENTRY, low);
    let position = [
        number::<f32>(&at, "x") + 300.0,
        number(&at, "y"),
        number(&at, "z"),
    ];
    load_spawns(
        shard,
        "insert",
        &[world_spawn(
            wolf,
            TEST_WOLF_ENTRY,
            number(&at, "map_id"),
            position,
            0,
            60,
        )],
    );
    shard.assert_call("debug_advance_roll_batch", &["200"]);
    wolf
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_wielder_that_takes_another_template_rolls_that_templates_loot() {
    let shard = realm("wielded-loot-template-change");
    wolf_loot(&shard, &[AXE], true);
    template_loot(&shard, TEST_WOLF_ELDER_ENTRY, &[STAFF], true);
    shard.insert_row(
        "game_event",
        &[
            ("event_entry", &FESTIVAL),
            ("start_secs", &(VIRTUAL_START_SECS + 86_400)),
            ("end_secs", &(VIRTUAL_START_SECS + 100_000_000)),
            ("occurrence_mins", &525_600u32),
            ("length_mins", &1u32),
            ("scripted", &false),
            ("disabled", &false),
            ("description", &"Fixture festival"),
        ],
    );
    let wolf = packed_creature_spawn_guid(TEST_WOLF_ENTRY, DRESSED_WOLF);
    shard.insert_row(
        "game_event_creature_data",
        &[
            ("data_id", &1u64),
            ("spawn_guid", &wolf),
            ("event_entry", &FESTIVAL),
            ("creature_entry", &TEST_WOLF_ELDER_ENTRY),
            ("main_hand", &0u32),
            ("off_hand", &0u32),
            ("ranged", &0u32),
            ("start_spell", &0u32),
            ("end_spell", &0u32),
        ],
    );
    world_wolf(&shard, DRESSED_WOLF);
    assert_eq!(shown(&shard, wolf)[0], (AXE, AXE_DISPLAY));

    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    assert_eq!(
        shown(&shard, wolf),
        [(STAFF, STAFF_DISPLAY), (0, 0), (0, 0)],
        "as the Elder, the wolf rolls the Elder's loot"
    );

    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert_eq!(
        shown(&shard, wolf),
        [(AXE, AXE_DISPLAY), (0, 0), (0, 0)],
        "its own template back, it rolls its own loot again"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_respawned_wielder_rolls_its_loot_again() {
    let shard = realm("wielded-loot-respawn");
    wolf_loot(&shard, &[AXE], true);
    let wolf = world_wolf(&shard, RESPAWNING_WOLF);
    assert_eq!(shown(&shard, wolf)[0], (AXE, AXE_DISPLAY));

    wolf_loot(&shard, &[STAFF], true);
    shard.assert_call("debug_kill_creature", &["1", &wolf.to_string()]);
    // Two virtual minutes: the corpse decays after one and the 60-second respawn is then due.
    shard.assert_call("debug_advance_roll_batch", &["2400"]);

    let spawn = shard.query_rows(&format!(
        "SELECT life_seq FROM game_creature_spawn WHERE guid = {wolf}"
    ));
    assert_eq!(spawn[0]["life_seq"], "2", "the wolf lived a second life");
    assert_eq!(
        shown(&shard, wolf),
        [(STAFF, STAFF_DISPLAY), (0, 0), (0, 0)],
        "the new life rolls its loot again"
    );
}
