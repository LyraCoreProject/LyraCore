use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, FIXTURE_JERKY, TEST_WOLF_ENTRY};
use lyracore_shared::guid;
use lyracore_test_support::{ReducerConnection, Standalone};

use super::buy_in_slot::{delivered_until, request};
use super::group_loot::{exchange, removed_from};
use super::skinning::{give_wolf_skinning_loot, LIGHT_LEATHER, SKIN_LOOT_ID};
use super::{enter, fixture};

const CMSG_LOOT: u32 = 0x15d;
const CMSG_LOOT_MONEY: u32 = 0x15e;
const CMSG_LOOT_RELEASE: u32 = 0x15f;
const CMSG_AUTOSTORE_LOOT_ITEM: u32 = 0x108;
const SMSG_LOOT_RESPONSE: u16 = 0x160;
const SMSG_LOOT_RELEASE_RESPONSE: u16 = 0x161;
const SMSG_LOOT_REMOVED: u16 = 0x162;
const SMSG_INVENTORY_CHANGE_FAILURE: u16 = 0x112;

const INVENTORY_FULL: u8 = 0x32;
const CANT_CARRY_MORE_OF_THIS: u8 = 0x11;
const ALREADY_LOOTED: u8 = 0x31;
pub(super) const LOOT_ERROR_DIDNT_KILL: u8 = 0;
const LOOT_ERROR_TOO_FAR: u8 = 4;

pub(super) struct Stage {
    pub(super) shard: Standalone,
    pub(super) connection: ReducerConnection,
    pub(super) character: u64,
    pub(super) corpse: u64,
}

fn spawn_wolf(name: &str) -> (Standalone, u64, u64) {
    let (shard, character, _) = fixture(name);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&character.to_string()]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&character.to_string(), &TEST_WOLF_ENTRY.to_string(), "2.0"],
    );
    // The seeded demo wolf shares the entry; the one spawned here has the largest guid.
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .filter_map(|row| row["guid"].parse::<u64>().ok())
        .max()
        .expect("the spawned wolf must exist");
    (shard, character, wolf)
}

pub(super) fn stage(name: &str) -> Stage {
    stage_with_skin(name, false)
}
pub(super) fn stage_with_skin(name: &str, skin: bool) -> Stage {
    let (shard, character, corpse) = spawn_wolf(name);
    if skin {
        give_wolf_skinning_loot(&shard, 10000);
        // Damage establishes the loot recipient at death. Adding eligibility
        // after the kill cannot retroactively set UNIT_FLAG_SKINNABLE.
        shard.assert_call(
            "debug_apply_damage",
            &[&corpse.to_string(), "1", &character.to_string()],
        );
    }
    shard.assert_call(
        "debug_kill_creature",
        &[&character.to_string(), &corpse.to_string()],
    );
    shard.assert_sql(&format!(
        "DELETE FROM game_corpse_loot WHERE corpse_guid = {corpse}"
    ));
    if !skin {
        shard.insert_row(
            "game_corpse_loot_eligible",
            &[
                ("id", &900_002),
                ("corpse_guid", &corpse),
                ("eligible_guid", &character),
            ],
        );
    }
    shard.insert_row(
        "game_corpse_loot",
        &[
            ("id", &900_001),
            ("corpse_guid", &corpse),
            ("slot", &0),
            ("item_entry", &FIXTURE_JERKY),
            ("count", &1),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 1 WHERE entry = {FIXTURE_BLADE} OR entry = {FIXTURE_JERKY}"
    ));
    let mut connection = enter(&shard, character);
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {character}"
    ));
    connection.drain_packets();
    Stage {
        shard,
        connection,
        character,
        corpse,
    }
}

/// Opens a Loot Window on `corpse` and returns the slots it lists.
pub(super) fn open_corpse_on(connection: &mut ReducerConnection, corpse: u64) -> Vec<u8> {
    let opened = request(connection, CMSG_LOOT, corpse.to_le_bytes().into());
    // A loot error shares the opcode; a real window has a nonzero loot type after the guid.
    let (_, body) = opened
        .iter()
        .find(|(opcode, body)| *opcode == SMSG_LOOT_RESPONSE && body[8] != 0)
        .expect("a Loot Window opens");
    // Guid, loot type and money take 13 bytes, then the item count and 22 bytes per item.
    (0..usize::from(body[13]))
        .map(|item| body[14 + item * 22])
        .collect()
}

impl Stage {
    pub(super) fn open_corpse(&mut self) -> Vec<u8> {
        let listed = open_corpse_on(&mut self.connection, self.corpse);
        assert_eq!(self.open_loot(), self.corpse.to_string());
        listed
    }

    pub(super) fn second_looter(&self) -> (u64, ReducerConnection) {
        let second = provision_second(&self.shard);
        self.shard.insert_row(
            "game_corpse_loot_eligible",
            &[
                ("id", &900_003),
                ("corpse_guid", &self.corpse),
                ("eligible_guid", &second),
            ],
        );
        let mut connection = enter(&self.shard, second);
        connection.drain_packets();
        (second, connection)
    }

    fn removed_recipients_of_take(&mut self, slot: u8) -> Vec<u128> {
        let delivered = exchange(&mut self.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![slot]);
        removed_from(&delivered, slot)
    }

    fn corpse_money(&self) -> String {
        self.shard.query_rows(&format!(
            "SELECT money FROM game_world_entity WHERE guid = {}",
            self.corpse
        ))[0]["money"]
            .clone()
    }

    fn take(&mut self, slot: u8) -> Vec<(u16, Vec<u8>)> {
        loot_replies(request(
            &mut self.connection,
            CMSG_AUTOSTORE_LOOT_ITEM,
            vec![slot],
        ))
    }

    pub(super) fn release(&mut self, named: u64) -> Vec<(u16, Vec<u8>)> {
        loot_replies(request(
            &mut self.connection,
            CMSG_LOOT_RELEASE,
            named.to_le_bytes().into(),
        ))
    }

    fn open_loot(&self) -> String {
        self.shard.query_rows(&format!(
            "SELECT open_loot FROM game_native_player WHERE character_guid = {}",
            self.character
        ))[0]["open_loot"]
            .clone()
    }

    pub(super) fn fill_backpack(&self) {
        for _ in 0..16 {
            self.shard.assert_call(
                "debug_grant_item",
                &[&self.character.to_string(), &FIXTURE_BLADE.to_string(), "1"],
            );
        }
        assert_eq!(self.carried(FIXTURE_BLADE), 16);
    }

    pub(super) fn carried(&self, entry: u32) -> usize {
        carried_by(&self.shard, self.character, entry)
    }

    fn corpse_flag_lootable(&self) -> bool {
        let flags: u32 = self.shard.query_rows(&format!(
            "SELECT dynamic_flags FROM game_world_entity WHERE guid = {}",
            self.corpse
        ))[0]["dynamic_flags"]
            .parse()
            .unwrap();
        flags & 1 != 0
    }

    pub(super) fn loot_rows(&self) -> usize {
        self.shard
            .query_rows(&format!(
                "SELECT id FROM game_corpse_loot WHERE corpse_guid = {}",
                self.corpse
            ))
            .len()
    }
}

// A native player row is unique per Account, so the second looter needs its own.
pub(super) fn provision_second(shard: &Standalone) -> u64 {
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"SECOND\"", &credentials, &credentials],
    );
    let account =
        shard.query_rows("SELECT id FROM game_account WHERE username = 'SECOND'")[0]["id"].clone();
    shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Second\"",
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
    let second: u64 = shard.query_rows("SELECT guid FROM game_character WHERE name = 'Second'")[0]
        ["guid"]
        .parse()
        .unwrap();
    shard.assert_call("debug_spawn_player_entity", &[&second.to_string()]);
    second
}

pub(super) fn carried_by(shard: &Standalone, character: u64, entry: u32) -> usize {
    shard
        .query_rows(&format!(
            "SELECT guid FROM game_item_instance WHERE owner_guid = {character} AND entry = {entry}"
        ))
        .len()
}

const JERKY_QUEST: u32 = 9_141_001;

fn give_jerky_quest(shard: &Standalone, characters: &[u64]) {
    insert_jerky_quest(shard);
    grant_jerky_quest(shard, characters);
}

fn insert_jerky_quest(shard: &Standalone) {
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &JERKY_QUEST),
            ("quest_level", &1),
            ("title", &"Jerky for two"),
        ],
    );
    shard.insert_row(
        "game_quest_objective",
        &[
            ("id", &9_141_002),
            ("quest_entry", &JERKY_QUEST),
            ("kind", &1),
            ("target_entry", &FIXTURE_JERKY),
            ("required_count", &1),
        ],
    );
}

fn grant_jerky_quest(shard: &Standalone, characters: &[u64]) {
    for character in characters {
        shard.assert_call(
            "debug_grant_quest",
            &[&character.to_string(), &JERKY_QUEST.to_string()],
        );
    }
}

const ITEM_FLAG_PARTY_LOOT: u32 = 0x800;
const PARTY: u64 = 9_141_010;

// The two group members share the Loot Tag, so the wolf fills loot for both.
fn party_loot_stage(name: &str, quest_only: bool) -> (Stage, u64, ReducerConnection) {
    party_drops(name, |shard, character, second| {
        if quest_only {
            give_jerky_quest(shard, &[character, second]);
        }
        shard.assert_sql(&format!(
            "UPDATE game_item_template SET item_flags = {ITEM_FLAG_PARTY_LOOT} WHERE entry = {FIXTURE_JERKY}"
        ));
        guaranteed_drop(shard, 9_141_020, FIXTURE_JERKY, quest_only);
    })
}

fn guaranteed_drop(shard: &Standalone, id: u64, item: u32, quest_only: bool) {
    shard.insert_row(
        "game_creature_loot",
        &[
            ("id", &id),
            ("creature_entry", &TEST_WOLF_ENTRY),
            ("item_entry", &item),
            ("chance_bp", &10_000),
            ("group_id", &(id as u32)),
            ("count", &1),
            ("quest_only", &quest_only),
        ],
    );
}

fn party_drops(
    name: &str,
    setup: impl FnOnce(&Standalone, u64, u64),
) -> (Stage, u64, ReducerConnection) {
    let (shard, character, corpse) = spawn_wolf(name);
    let second = provision_second(&shard);
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_loot WHERE creature_entry = {TEST_WOLF_ENTRY}"
    ));
    shard.insert_row(
        "game_group",
        &[
            ("group_id", &PARTY),
            ("leader_guid", &character),
            ("loot_method", &0),
        ],
    );
    setup(&shard, character, second);
    let no_identity = format!("0x{}", "00".repeat(32));
    for (id, member) in [(9_141_011u64, character), (9_141_012, second)] {
        shard.insert_row(
            "game_group_member",
            &[
                ("id", &id),
                ("group_id", &PARTY),
                ("character_guid", &member),
                ("owner_identity", &no_identity),
            ],
        );
        shard.insert_row(
            "game_creature_quest_tap_member",
            &[
                ("id", &id),
                ("creature_guid", &corpse),
                ("character_guid", &member),
            ],
        );
    }
    shard.insert_row(
        "game_creature_quest_tap",
        &[("creature_guid", &corpse), ("character_guid", &character)],
    );
    shard.insert_row(
        "game_creature_loot_tag_group",
        &[("creature_guid", &corpse), ("group_id", &PARTY)],
    );
    shard.assert_call(
        "debug_kill_creature",
        &[&character.to_string(), &corpse.to_string()],
    );
    let mut connection = enter(&shard, character);
    connection.drain_packets();
    let mut second_connection = enter(&shard, second);
    second_connection.drain_packets();
    let stage = Stage {
        shard,
        connection,
        character,
        corpse,
    };
    (stage, second, second_connection)
}

pub(super) fn cast_skin(connection: &mut ReducerConnection, corpse: u64) -> Vec<(u16, Vec<u8>)> {
    request(
        connection,
        0x12e,
        super::strike_collector::cast_request(8613, corpse),
    )
}

pub(super) fn teach_skinning(shard: &Standalone, character: u64) {
    use lyracore_shared::spell::taxonomy::{E_SCRIPTED, T_TARGET_ANY};
    let spell = 8613u32;
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &"Skinning"),
            ("range_yd", &5),
            ("gcd_ms", &0),
            ("interrupt_flags", &31),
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
            ("kind", &E_SCRIPTED),
            ("target", &T_TARGET_ANY),
            ("p_1", &95),
        ],
    );
    shard.assert_call(
        "debug_learn_spell",
        &[&character.to_string(), &spell.to_string()],
    );
    const SKINNING_SKILL_LINE: u32 = 393;
    shard.insert_row(
        "game_player_skill",
        &[
            ("id", &9_164_002),
            ("character_guid", &character),
            ("owner_identity", &format!("0x{}", "00".repeat(32))),
            ("skill_line", &SKINNING_SKILL_LINE),
            ("current", &300),
            ("max_rank", &300),
        ],
    );
}

fn quest_drop_stage(name: &str, needs_jerky: bool) -> Stage {
    quest_drop_stage_with_skin(name, needs_jerky, None)
}

fn quest_drop_stage_with_skin(name: &str, needs_jerky: bool, skin_chance: Option<u32>) -> Stage {
    staged_drop(name, needs_jerky, skin_chance, false)
}

fn staged_drop(name: &str, needs_jerky: bool, skin_chance: Option<u32>, timed: bool) -> Stage {
    let (shard, character, corpse) = spawn_wolf(name);
    if timed {
        // Anchor the corpse and respawn deadlines to the same clock as the cast.
        shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    }
    if let Some(chance) = skin_chance {
        give_wolf_skinning_loot(&shard, chance);
    }
    insert_jerky_quest(&shard);
    if needs_jerky {
        grant_jerky_quest(&shard, &[character]);
    }
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET money_min = 0, money_max = 0 WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_loot WHERE creature_entry = {TEST_WOLF_ENTRY}"
    ));
    shard.insert_row(
        "game_creature_loot",
        &[
            ("id", &9_164_001),
            ("creature_entry", &TEST_WOLF_ENTRY),
            ("item_entry", &FIXTURE_JERKY),
            ("chance_bp", &10_000),
            ("count", &1),
            ("quest_only", &true),
        ],
    );
    shard.assert_call(
        "debug_apply_damage",
        &[&corpse.to_string(), "1", &character.to_string()],
    );
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT character_guid FROM game_creature_quest_tap WHERE creature_guid = {corpse}"
            ))
            .len(),
        1,
        "damage must acquire the Loot Tag"
    );
    shard.assert_call(
        "debug_kill_creature",
        &[&character.to_string(), &corpse.to_string()],
    );
    let mut connection = enter(&shard, character);
    connection.drain_packets();
    Stage {
        shard,
        connection,
        character,
        corpse,
    }
}

fn inventory_failure(reason: u8) -> (u16, Vec<u8>) {
    let mut body = vec![reason];
    body.extend([0; 17]);
    (SMSG_INVENTORY_CHANGE_FAILURE, body)
}

/// Keeps the loot and inventory replies. The other Character's movement, power and visibility
/// broadcasts reach a second connection at any moment, so a whole-reply compare drops them.
pub(super) fn loot_replies(packets: Vec<(u16, Vec<u8>)>) -> Vec<(u16, Vec<u8>)> {
    packets
        .into_iter()
        .filter(|(opcode, _)| {
            [
                SMSG_LOOT_RESPONSE,
                SMSG_LOOT_RELEASE_RESPONSE,
                SMSG_LOOT_REMOVED,
                SMSG_INVENTORY_CHANGE_FAILURE,
            ]
            .contains(opcode)
        })
        .collect()
}

fn loot_error(target: u64, error: u8) -> (u16, Vec<u8>) {
    let mut body = target.to_le_bytes().to_vec();
    body.extend([0, error]);
    (SMSG_LOOT_RESPONSE, body)
}

pub(super) fn assert_loot_error(packets: &[(u16, Vec<u8>)], target: u64, error: u8) {
    assert_eq!(packets, [loot_error(target, error)]);
}

fn release_response(target: u64) -> (u16, Vec<u8>) {
    let mut body = target.to_le_bytes().to_vec();
    body.push(1);
    (SMSG_LOOT_RELEASE_RESPONSE, body)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_portal_releases_loot_on_refusal_and_cancels_combat_only_on_transfer() {
    const TRIGGER: u32 = 2230;
    const RAGEFIRE: u32 = 389;
    const CMSG_AREATRIGGER: u32 = 0xb4;
    const SMSG_CANCEL_COMBAT: u16 = 0x14e;
    const SMSG_TRANSFER_PENDING: u16 = 0x3f;
    const SMSG_NEW_WORLD: u16 = 0x3e;
    const SMSG_TRANSFER_ABORTED: u16 = 0x40;

    let mut stage = stage("portal-loot-transfer");
    let shard = &stage.shard;
    let second = provision_second(shard);
    super::group_loot::group_with(&stage, &[second]);
    shard.insert_row(
        "game_map",
        &[
            ("id", &RAGEFIRE),
            ("internal_name", &"Ragefire"),
            ("name", &"Ragefire Chasm"),
            ("map_type", &1),
            ("player_limit", &1),
        ],
    );
    let at = &shard.query_rows(&format!(
        "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {}",
        stage.character
    ))[0];
    shard.insert_row(
        "game_area_trigger",
        &[
            ("id", &TRIGGER),
            ("map_id", &at["map_id"].parse::<u32>().unwrap()),
            ("x", &at["x"].parse::<f32>().unwrap()),
            ("y", &at["y"].parse::<f32>().unwrap()),
            ("z", &at["z"].parse::<f32>().unwrap()),
            ("radius", &5.0),
        ],
    );
    shard.insert_row(
        "game_areatrigger_teleport",
        &[
            ("trigger_id", &TRIGGER),
            ("target_map", &RAGEFIRE),
            ("x", &10.0),
            ("y", &20.0),
            ("z", &30.0),
            ("o", &0.0),
            ("name", &"Fixture entrance"),
        ],
    );
    shard.assert_call(
        "debug_enter_areatrigger",
        &[&second.to_string(), &TRIGGER.to_string()],
    );

    let enter = |stage: &mut Stage| {
        stage.open_corpse();
        let packets = request(
            &mut stage.connection,
            CMSG_AREATRIGGER,
            TRIGGER.to_le_bytes().into(),
        );
        assert_eq!(stage.open_loot(), "0");
        packets
            .into_iter()
            .filter(|(opcode, _)| {
                [
                    SMSG_LOOT_RELEASE_RESPONSE,
                    SMSG_CANCEL_COMBAT,
                    SMSG_TRANSFER_PENDING,
                    SMSG_NEW_WORLD,
                    SMSG_TRANSFER_ABORTED,
                ]
                .contains(opcode)
            })
            .collect::<Vec<_>>()
    };
    const TRANSFER_ABORT_MAX_PLAYERS: u8 = 1;
    assert_eq!(
        enter(&mut stage),
        [
            release_response(stage.corpse),
            (SMSG_TRANSFER_ABORTED, vec![TRANSFER_ABORT_MAX_PLAYERS]),
        ]
    );

    stage
        .shard
        .assert_sql("UPDATE game_map SET player_limit = 2 WHERE id = 389");
    let mut destination = RAGEFIRE.to_le_bytes().to_vec();
    for coordinate in [10.0f32, 20.0, 30.0, 0.0] {
        destination.extend(coordinate.to_le_bytes());
    }
    assert_eq!(
        enter(&mut stage),
        [
            release_response(stage.corpse),
            (SMSG_CANCEL_COMBAT, vec![]),
            (SMSG_TRANSFER_PENDING, RAGEFIRE.to_le_bytes().to_vec()),
            (SMSG_NEW_WORLD, destination),
        ]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_take_into_a_full_backpack_answers_inventory_full_and_keeps_the_window() {
    let mut stage = stage("loot-take-full-bag");
    stage.open_corpse();
    stage.fill_backpack();

    assert_eq!(stage.take(0), [inventory_failure(INVENTORY_FULL)]);

    assert_eq!(stage.loot_rows(), 1);
    assert_eq!(stage.carried(FIXTURE_JERKY), 0);
    assert_eq!(stage.open_loot(), stage.corpse.to_string());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_take_of_a_unique_item_already_held_answers_cant_carry_more_of_this() {
    let mut stage = stage("loot-take-unique-held");
    stage.shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_count = 1 WHERE entry = {FIXTURE_JERKY}"
    ));
    stage.shard.assert_call(
        "debug_grant_item",
        &[
            &stage.character.to_string(),
            &FIXTURE_JERKY.to_string(),
            "1",
        ],
    );
    stage.open_corpse();

    assert_eq!(stage.take(0), [inventory_failure(CANT_CARRY_MORE_OF_THIS)]);

    assert_eq!(stage.loot_rows(), 1);
    assert_eq!(stage.carried(FIXTURE_JERKY), 1);
    assert_eq!(stage.open_loot(), stage.corpse.to_string());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_take_from_an_empty_slot_answers_already_looted() {
    let mut stage = stage("loot-take-empty-slot");
    stage.open_corpse();

    assert_eq!(stage.take(7), [inventory_failure(ALREADY_LOOTED)]);

    assert_eq!(stage.loot_rows(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_take_from_a_vanished_creature_corpse_answers_a_loot_error() {
    let mut stage = stage("loot-take-vanished-corpse");
    stage.open_corpse();
    stage.shard.assert_sql(&format!(
        "DELETE FROM game_world_entity WHERE guid = {}",
        stage.corpse
    ));

    let packets = stage.take(0);

    assert_loot_error(&packets, stage.corpse, LOOT_ERROR_DIDNT_KILL);
    assert_eq!(stage.open_loot(), stage.corpse.to_string());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_take_from_a_creature_corpse_out_of_reach_answers_too_far() {
    let mut stage = stage("loot-take-out-of-reach");
    stage.open_corpse();
    stage.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = 500 WHERE guid = {}",
        stage.character
    ));

    let packets = stage.take(0);

    assert_loot_error(&packets, stage.corpse, LOOT_ERROR_TOO_FAR);
    assert_eq!(stage.loot_rows(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_take_from_a_vanished_gameobject_releases_the_window() {
    let mut stage = stage("loot-take-vanished-gameobject");
    let chest = guid::compose(guid::GAMEOBJECT, 99);
    stage.shard.assert_sql(&format!(
        "UPDATE game_native_player SET open_loot = {chest} WHERE character_guid = {}",
        stage.character
    ));

    assert_eq!(stage.take(0), [release_response(chest)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_take_without_an_open_window_is_silent() {
    let mut stage = stage("loot-take-no-window");

    assert!(stage.take(0).is_empty());

    assert_eq!(stage.loot_rows(), 1);
    assert_eq!(stage.carried(FIXTURE_JERKY), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_corrected_movement_releases_corpse_loot() {
    use lyracore_shared::movement_flags::{BACKWARD, FORWARD, ROOT, TURN_LEFT};
    let mut stage = stage("loot-movement");
    stage.open_corpse();
    let flags = ROOT | FORWARD | BACKWARD | TURN_LEFT;
    let packets = movement(
        &stage.shard,
        &mut stage.connection,
        stage.character,
        flags,
        1,
    );
    assert!(!packets.contains(&release_response(stage.corpse)));
    assert_eq!(stage.open_loot(), stage.corpse.to_string());
    let rows = stage.shard.query_rows(&format!(
        "SELECT movement_flags FROM game_world_entity WHERE guid = {}",
        stage.character
    ));
    assert_eq!(rows[0]["movement_flags"], TURN_LEFT.to_string());

    let packets = movement(
        &stage.shard,
        &mut stage.connection,
        stage.character,
        FORWARD,
        2,
    );
    assert!(packets.contains(&release_response(stage.corpse)));
    assert_eq!(stage.open_loot(), "0");
    assert_eq!(stage.loot_rows(), 1);
}

pub(super) fn movement(
    shard: &Standalone,
    connection: &mut ReducerConnection,
    character: u64,
    flags: u32,
    time: u32,
) -> Vec<(u16, Vec<u8>)> {
    let rows = shard.query_rows(&format!(
        "SELECT x, y, z, orientation FROM game_world_entity WHERE guid = {character}"
    ));
    let mut body = flags.to_le_bytes().to_vec();
    body.extend(time.to_le_bytes());
    for field in ["x", "y", "z", "orientation"] {
        body.extend(rows[0][field].parse::<f32>().unwrap().to_le_bytes());
    }
    body.extend(0u32.to_le_bytes());
    request(
        connection,
        lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT,
        body,
    )
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_release_closes_the_stored_window_whatever_guid_the_client_names() {
    let mut stage = stage("loot-release-stored-window");
    stage.open_corpse();

    assert_eq!(stage.release(0xdead), [release_response(stage.corpse)]);
    assert_eq!(stage.open_loot(), "0");
    assert!(stage.release(stage.corpse).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_that_dies_with_a_creature_corpse_open_has_the_window_closed() {
    let mut stage = stage("loot-death-corpse");
    stage.open_corpse();

    stage
        .shard
        .assert_call("debug_set_health", &[&stage.character.to_string(), "0"]);

    let release = release_response(stage.corpse);
    assert!(delivered_until(&mut stage.connection, &release).contains(&release));
    assert_eq!(stage.open_loot(), "0");
    assert_eq!(stage.loot_rows(), 1, "the loot stays on the corpse");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_take_tells_every_looter_with_the_window_open() {
    let mut stage = stage("loot-take-removed-for-all");
    let (_, mut second) = stage.second_looter();
    stage.open_corpse();
    open_corpse_on(&mut second, stage.corpse);

    let mut expected = vec![stage.connection.connection_id(), second.connection_id()];
    expected.sort_unstable();
    assert_eq!(stage.removed_recipients_of_take(0), expected);
    assert_eq!(stage.carried(FIXTURE_JERKY), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn money_out_of_reach_is_silent_and_stays_on_the_corpse() {
    let mut stage = stage("loot-money-out-of-reach");
    stage.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET money = 17 WHERE guid = {}",
        stage.corpse
    ));
    stage.open_corpse();
    stage.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = 500 WHERE guid = {}",
        stage.character
    ));

    assert!(request(&mut stage.connection, CMSG_LOOT_MONEY, Vec::new()).is_empty());
    assert_eq!(stage.corpse_money(), "17");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_item_taken_by_one_needer_is_gone_from_every_needers_window() {
    let mut stage = stage("loot-quest-item-shared");
    stage
        .shard
        .assert_sql("UPDATE game_corpse_loot SET quest_only = true WHERE id = 900001");
    let (second_guid, mut second) = stage.second_looter();
    give_jerky_quest(&stage.shard, &[stage.character, second_guid]);
    stage.open_corpse();
    open_corpse_on(&mut second, stage.corpse);

    let mut expected = vec![stage.connection.connection_id(), second.connection_id()];
    expected.sort_unstable();
    assert_eq!(stage.removed_recipients_of_take(0), expected);
    assert_eq!(stage.carried(FIXTURE_JERKY), 1);
    assert_eq!(stage.loot_rows(), 0);
    assert_eq!(
        loot_replies(request(&mut second, CMSG_AUTOSTORE_LOOT_ITEM, vec![0])),
        [inventory_failure(ALREADY_LOOTED)]
    );
    assert_eq!(carried_by(&stage.shard, second_guid, FIXTURE_JERKY), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn each_needer_takes_a_party_loot_quest_item_from_the_window_already_open() {
    assert_party_claims("loot-quest-item-party", true);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn each_member_takes_an_ordinary_party_drop_without_a_quest() {
    assert_party_claims("loot-ordinary-party", false);
}

fn assert_party_claims(name: &str, quest_only: bool) {
    let (mut stage, second_guid, mut second) = party_loot_stage(name, quest_only);
    assert_eq!(stage.loot_rows(), 2);
    assert_eq!(stage.open_corpse(), [0]);
    assert_eq!(open_corpse_on(&mut second, stage.corpse), [0]);

    assert_eq!(
        stage.removed_recipients_of_take(0),
        [stage.connection.connection_id()]
    );
    assert_eq!(stage.loot_rows(), 1);
    assert_eq!(stage.take(0), [inventory_failure(ALREADY_LOOTED)]);
    assert_eq!(stage.carried(FIXTURE_JERKY), 1);
    assert_eq!(stage.loot_rows(), 1);
    let taken = request(&mut second, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);

    assert!(taken.contains(&(SMSG_LOOT_REMOVED, vec![0])));
    assert_eq!(stage.carried(FIXTURE_JERKY), 1);
    assert_eq!(carried_by(&stage.shard, second_guid, FIXTURE_JERKY), 1);
    assert_eq!(stage.loot_rows(), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn round_robin_release_reveals_the_other_needers_saved_quest_slot() {
    let (mut stage, _, mut second) = party_drops("loot-quest-turn", |shard, first, second| {
        give_jerky_quest(shard, &[first, second]);
        guaranteed_drop(shard, 9_141_020, FIXTURE_JERKY, true);
        shard.assert_sql(&format!(
            "UPDATE game_group SET loot_method = 1 WHERE group_id = {PARTY}"
        ));
    });
    assert_eq!(stage.open_corpse(), [0]);
    assert!(open_corpse_on(&mut second, stage.corpse).is_empty());
    stage.release(stage.corpse);
    assert_eq!(open_corpse_on(&mut second, stage.corpse), [0]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_bank_bag_completes_only_its_owners_quest_drop_requirement() {
    let (mut stage, _, mut second) = party_drops("loot-quest-bank-bag", |shard, first, second| {
        super::buy_in_slot::grant_in_bank_bag(shard, first, FIXTURE_JERKY, 1);
        give_jerky_quest(shard, &[first, second]);
        guaranteed_drop(shard, 9_141_020, FIXTURE_JERKY, true);
    });
    assert!(stage.open_corpse().is_empty());
    assert_eq!(open_corpse_on(&mut second, stage.corpse), [0]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn shared_quest_collection_removes_the_saved_slot_in_each_window() {
    let (mut stage, other, mut second) = different_quest_lists("loot-quest-slots", 1);
    assert_eq!(stage.open_corpse(), [0, 1]);
    assert_eq!(open_corpse_on(&mut second, stage.corpse), [0]);

    // The second looter's slot zero is the first looter's slot one.
    let delivered = exchange(&mut second, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);
    assert_eq!(removed_from(&delivered, 0), [second.connection_id()]);
    assert_eq!(
        removed_from(&delivered, 1),
        [stage.connection.connection_id()]
    );
    assert_eq!(carried_by(&stage.shard, other, FIXTURE_JERKY), 1);
    assert_eq!(stage.take(1), [inventory_failure(ALREADY_LOOTED)]);
    assert!(stage.take(0).contains(&(SMSG_LOOT_REMOVED, vec![0])));
    assert!(stage
        .shard
        .query_rows("SELECT loot_id FROM game_loot_quest_slots")
        .is_empty());
}

fn different_quest_lists(name: &str, private_drops: u64) -> (Stage, u64, ReducerConnection) {
    party_drops(name, |shard, first, second| {
        give_jerky_quest(shard, &[first, second]);
        const QUEST: u32 = 9_141_030;
        const ITEM: u32 = 9_141_031;
        shard.insert_row(
            "game_item_template",
            &[
                ("entry", &ITEM),
                ("name", &"Wolf tooth"),
                ("max_stack", &20),
            ],
        );
        shard.insert_row(
            "game_quest_template",
            &[
                ("entry", &QUEST),
                ("quest_level", &1),
                ("title", &"Wolf teeth"),
            ],
        );
        shard.insert_row(
            "game_quest_objective",
            &[
                ("id", &9_141_032),
                ("quest_entry", &QUEST),
                ("kind", &1),
                ("target_entry", &ITEM),
                ("required_count", &16),
            ],
        );
        shard.assert_call(
            "debug_grant_quest",
            &[&first.to_string(), &QUEST.to_string()],
        );
        for i in 0..private_drops {
            guaranteed_drop(shard, 9_141_040 + i, ITEM, true);
        }
        guaranteed_drop(shard, 9_141_060, FIXTURE_JERKY, true);
    })
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_full_loot_window_hides_and_refuses_a_seventeenth_quest_candidate() {
    let (mut stage, other, mut second) = different_quest_lists("loot-full-window", 16);
    assert_eq!(stage.open_corpse(), (0u8..16).collect::<Vec<_>>());
    assert_eq!(open_corpse_on(&mut second, stage.corpse), [0]);
    assert_eq!(stage.take(16), [inventory_failure(ALREADY_LOOTED)]);
    assert_eq!(
        stage.removed_recipients_of_take(0),
        [stage.connection.connection_id()]
    );
    assert_eq!(stage.open_corpse(), (1u8..16).collect::<Vec<_>>());
    assert_eq!(stage.take(0), [inventory_failure(ALREADY_LOOTED)]);
    assert_eq!(stage.take(16), [inventory_failure(ALREADY_LOOTED)]);
    let delivered = exchange(&mut second, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);
    assert_eq!(removed_from(&delivered, 0), [second.connection_id()]);
    assert_eq!(carried_by(&stage.shard, other, FIXTURE_JERKY), 1);
    assert_eq!(stage.carried(FIXTURE_JERKY), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_carried_removal_restores_quest_loot_eligibility_despite_a_banked_copy() {
    let mut stage = stage("loot-quest-carried-loss");
    let guid = stage.character;
    super::buy_in_slot::grant(&stage.shard, guid, FIXTURE_JERKY, 1, 39);
    super::buy_in_slot::grant(&stage.shard, guid, FIXTURE_JERKY, 1, 23);
    give_jerky_quest(&stage.shard, &[guid]);
    stage.shard.assert_sql(&format!(
        "UPDATE game_item_template SET start_quest = {JERKY_QUEST} WHERE entry = {FIXTURE_JERKY}"
    ));
    // Player::SendLoot sets the loot GUID before filtering the viewer's items.
    assert!(stage.open_corpse().is_empty());
    stage.release(stage.corpse);
    assert_eq!(stage.open_loot(), "0");
    request(&mut stage.connection, 0x111, vec![255, 23, 0, 0, 0, 0]);
    assert_eq!(stage.open_corpse(), [0]);
    assert!(stage.take(0).contains(&(SMSG_LOOT_REMOVED, vec![0])));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_starter_rechecks_status_and_collect_need_on_view_and_take() {
    let mut stage = stage("loot-quest-starter");
    insert_jerky_quest(&stage.shard);
    stage.shard.assert_sql(&format!(
        "UPDATE game_item_template SET start_quest = {JERKY_QUEST} WHERE entry = {FIXTURE_JERKY}"
    ));
    assert_eq!(stage.open_corpse(), [0]);
    grant_jerky_quest(&stage.shard, &[stage.character]);
    assert_eq!(stage.open_corpse(), [0]);
    stage.shard.assert_call(
        "debug_grant_item",
        &[
            &stage.character.to_string(),
            &FIXTURE_JERKY.to_string(),
            "1",
        ],
    );
    let refused = stage.take(0);
    assert_loot_error(&refused, stage.corpse, LOOT_ERROR_DIDNT_KILL);
    assert!(stage.open_corpse().is_empty());
    stage.shard.assert_sql(&format!(
        "UPDATE game_quest_template SET repeatable = true WHERE entry = {JERKY_QUEST}"
    ));
    assert_eq!(stage.open_corpse(), [0]);
    stage.shard.assert_sql(&format!(
        "UPDATE game_quest_template SET repeatable = false WHERE entry = {JERKY_QUEST}"
    ));
    stage.shard.assert_sql(&format!(
        "UPDATE game_item_template SET extra_flags = 2 WHERE entry = {FIXTURE_JERKY}"
    ));
    assert_eq!(stage.open_corpse(), [0]);
    stage.take(0);
    assert_eq!(stage.carried(FIXTURE_JERKY), 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_needer_whose_objective_completes_cannot_take_their_party_loot_copy() {
    let (mut stage, _, _) = party_loot_stage("loot-quest-item-party-done", true);
    stage.open_corpse();
    stage.shard.assert_call(
        "debug_grant_item",
        &[
            &stage.character.to_string(),
            &FIXTURE_JERKY.to_string(),
            "1",
        ],
    );
    let slot: u8 = stage.shard.query_rows(&format!(
        "SELECT slot FROM game_corpse_loot WHERE corpse_guid = {} AND reserved_for = {}",
        stage.corpse, stage.character
    ))[0]["slot"]
        .parse()
        .unwrap();

    let packets = stage.take(slot);

    assert_loot_error(&packets, stage.corpse, LOOT_ERROR_DIDNT_KILL);
    assert_eq!(stage.carried(FIXTURE_JERKY), 1);
    assert_eq!(stage.loot_rows(), 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_corpse_whose_only_drop_is_an_unneeded_quest_item_is_not_lootable_and_can_be_skinned() {
    let stage = quest_drop_stage_with_skin("loot-quest-item-unneeded", false, Some(10_000));
    assert_eq!(stage.loot_rows(), 0);
    assert!(!stage.corpse_flag_lootable());

    teach_skinning(&stage.shard, stage.character);
    let skinnable = || {
        let flags = stage.shard.query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {}",
            stage.corpse
        ))[0]["unit_flags"]
            .parse::<u32>()
            .unwrap();
        flags & lyracore_shared::constants::unit_flags::SKINNABLE != 0
    };
    assert!(skinnable());
    // Dragonkin also use the template's skinning table.
    stage.shard.assert_sql(&format!(
        "UPDATE game_creature_template SET creature_type = 2 WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    stage
        .shard
        .assert_call("debug_skin_nearest", &[&stage.character.to_string()]);

    assert!(is_skinned(&stage));
    assert!(!skinnable());
    assert_eq!(stage.carried(LIGHT_LEATHER), 1);
}

fn is_skinned(stage: &Stage) -> bool {
    stage.shard.query_rows(&format!(
        "SELECT skinned FROM game_world_entity WHERE guid = {}",
        stage.corpse
    ))[0]["skinned"]
        == "true"
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn skinning_grants_a_quest_drop_only_to_a_needer() {
    for needs in [false, true] {
        let stage =
            quest_drop_stage_with_skin(&format!("loot-skin-quest-{needs}"), false, Some(10_000));
        teach_skinning(&stage.shard, stage.character);
        stage.shard.assert_sql(&format!(
            "UPDATE game_skinning_loot SET quest_only = true WHERE id = {SKIN_LOOT_ID}"
        ));
        if needs {
            stage.shard.assert_sql(&format!(
                "UPDATE game_quest_objective SET target_entry = {LIGHT_LEATHER} WHERE id = 9141002"
            ));
            grant_jerky_quest(&stage.shard, &[stage.character]);
        }
        stage
            .shard
            .assert_call("debug_skin_nearest", &[&stage.character.to_string()]);
        assert!(is_skinned(&stage));
        assert_eq!(stage.carried(LIGHT_LEATHER), usize::from(needs));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_beast_needs_a_populated_skinning_table_and_an_empty_roll_grants_nothing() {
    let mut stage = quest_drop_stage_with_skin("loot-skin-table", false, Some(0));
    teach_skinning(&stage.shard, stage.character);
    for id in [0, SKIN_LOOT_ID + 1, SKIN_LOOT_ID] {
        stage.shard.assert_sql(&format!(
            "UPDATE game_creature_template SET skin_loot_id = {id} WHERE entry = {TEST_WOLF_ENTRY}"
        ));
        let packets = cast_skin(&mut stage.connection, stage.corpse);
        if id != SKIN_LOOT_ID {
            assert!(
                packets.contains(&(
                    0x130,
                    lyracore_protocol::codec::build_cast_result_failed(8613, 116)
                )),
                "{packets:?}"
            );
        }
        assert_eq!(is_skinned(&stage), id == SKIN_LOOT_ID);
        assert_eq!(stage.carried(LIGHT_LEATHER), 0);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_accepted_after_the_kill_cannot_take_the_item_from_that_corpse() {
    let mut stage = quest_drop_stage("loot-quest-item-late", false);
    grant_jerky_quest(&stage.shard, &[stage.character]);

    let opened = request(
        &mut stage.connection,
        CMSG_LOOT,
        stage.corpse.to_le_bytes().into(),
    );

    // The refused skinning answers a window with no items; a window listing the item has count 1.
    let listed: Vec<u8> = opened
        .iter()
        .filter(|(opcode, body)| *opcode == SMSG_LOOT_RESPONSE && body[8] != 0)
        .flat_map(|(_, body)| (0..usize::from(body[13])).map(|item| body[14 + item * 22]))
        .collect();
    assert!(listed.is_empty());
    assert_eq!(stage.loot_rows(), 0);
    assert_eq!(stage.carried(FIXTURE_JERKY), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_item_its_killer_needs_at_the_kill_stays_on_the_corpse() {
    use lyracore_protocol::codec::{inventory_field, update_mask::quest_log_field};

    let mut stage = quest_drop_stage("loot-quest-item-needed", true);
    assert_eq!(stage.loot_rows(), 1);
    assert!(stage.corpse_flag_lootable());

    assert_eq!(stage.open_corpse().len(), 1);
    let packets = request(&mut stage.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);

    assert_eq!(stage.carried(FIXTURE_JERKY), 1);
    assert_eq!(stage.loot_rows(), 0);
    let owner = stage.character;
    let rows = stage.shard.query_rows(&format!(
        "SELECT guid, slot FROM game_item_instance WHERE owner_guid = {owner} AND entry = {FIXTURE_JERKY}"
    ));
    let item = rows[0]["guid"].parse::<u64>().unwrap();
    let slot = rows[0]["slot"].parse::<u8>().unwrap();
    let link = inventory_field(slot).unwrap();
    let progress = quest_log_field(0, 1);
    let mut order = Vec::new();
    for (opcode, body) in packets {
        match opcode {
            0x19a => {
                assert_eq!(
                    body,
                    [FIXTURE_JERKY.to_le_bytes(), 1u32.to_le_bytes()].concat()
                );
                order.push("credit");
            }
            SMSG_LOOT_REMOVED => {
                assert_eq!(body, [0]);
                order.push("removed");
            }
            0x166 => {
                assert_eq!(body[..8], owner.to_le_bytes());
                assert_eq!(body[21..25], u32::from(slot).to_le_bytes());
                assert_eq!(body[25..29], FIXTURE_JERKY.to_le_bytes());
                order.push("receipt");
            }
            _ => {}
        }
        for update in super::properties::updates(opcode, &body).unwrap() {
            if update.guid == item && matches!(update.kind, 2 | 3) {
                assert_eq!(update.fields[&3], FIXTURE_JERKY);
                order.push("create");
            }
            if update.guid == owner
                && [progress, link, link + 1]
                    .iter()
                    .any(|key| update.fields.contains_key(key))
            {
                assert_eq!(update.kind, 0);
                assert_eq!(update.fields[&progress], 0x0100_0001);
                assert_eq!(update.fields[&link], item as u32);
                assert_eq!(update.fields[&(link + 1)], (item >> 32) as u32);
                order.push("owner");
            }
        }
    }
    assert_eq!(order, ["credit", "create", "removed", "receipt", "owner"]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_solo_killers_saved_quest_drop_stays_listed_after_the_objective_fills() {
    let mut stage = quest_drop_stage("loot-solo-filled", true);
    stage.shard.assert_call(
        "debug_grant_item",
        &[
            &stage.character.to_string(),
            &FIXTURE_JERKY.to_string(),
            "1",
        ],
    );
    // Both kills in world_loot precede the first take. Opening the second
    // corpse retains the saved claim, but taking it rechecks the objective.
    assert_eq!(stage.open_corpse(), [0]);
    let packets = stage.take(0);
    assert_loot_error(&packets, stage.corpse, LOOT_ERROR_DIDNT_KILL);
    assert_eq!(stage.carried(FIXTURE_JERKY), 1);
    assert_eq!(stage.loot_rows(), 1);
}

fn corpse_deadline(stage: &Stage) -> i64 {
    let row = stage
        .shard
        .query_rows(&format!(
            "SELECT despawn_at FROM game_creature_spawn WHERE guid = {}",
            stage.corpse
        ))
        .remove(0);
    spacetimedb::Timestamp::parse_from_rfc3339(&row["despawn_at"])
        .unwrap()
        .to_micros_since_unix_epoch()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn release_shortens_an_empty_corpse_only_after_the_last_item_leaves() {
    let mut stage = stage("loot-release-decay");
    stage.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET money = 17 WHERE guid = {}",
        stage.corpse
    ));
    let original = corpse_deadline(&stage);
    stage.open_corpse();
    stage.release(stage.corpse);
    assert_eq!(corpse_deadline(&stage), original);
    stage.open_corpse();
    request(&mut stage.connection, CMSG_LOOT_MONEY, Vec::new());
    assert_eq!(stage.corpse_money(), "0");
    assert!(stage.corpse_flag_lootable());
    stage.take(0);
    assert_eq!(stage.loot_rows(), 0);
    assert_eq!(corpse_deadline(&stage), original);
    stage.release(stage.corpse);
    assert!(!stage.corpse_flag_lootable());
    // The fixture respawns after 60 seconds. Releasing it leaves 20 seconds from now.
    let saved = original - corpse_deadline(&stage);
    assert!((1..=40_000_000).contains(&saved), "saved {saved} us");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn release_preserves_a_skinnable_body_until_the_skinning_window_closes() {
    let mut stage = stage_with_skin("loot-release-skinned", true);
    teach_skinning(&stage.shard, stage.character);
    let original = corpse_deadline(&stage);
    let refused = cast_skin(&mut stage.connection, stage.corpse);
    assert!(
        refused.contains(&(
            0x130,
            lyracore_protocol::codec::build_cast_result_failed(8613, 112)
        )),
        "{refused:?}"
    );
    stage.open_corpse();
    request(&mut stage.connection, CMSG_LOOT_MONEY, Vec::new());
    assert_eq!(stage.corpse_money(), "0");
    stage.take(0);
    stage.release(stage.corpse);
    assert_eq!(corpse_deadline(&stage), original);
    let skin = cast_skin(&mut stage.connection, stage.corpse);
    assert!(
        skin.iter()
            .any(|p| p.0 == SMSG_LOOT_RESPONSE && p.1[8] == 2),
        "{skin:?}"
    );
    assert!(is_skinned(&stage));
    assert_eq!(stage.carried(LIGHT_LEATHER), 0);
    stage.release(stage.corpse);
    assert_eq!(stage.open_corpse(), [0]);
    stage.take(0);
    assert_eq!(stage.carried(LIGHT_LEATHER), 1);
    assert_eq!(corpse_deadline(&stage), original);
    stage.release(stage.corpse);
    // A maintenance firing can remove the corpse between the release and the query.
    assert!(
        corpse_deadline(&stage) < original
            || stage
                .shard
                .query_rows(&format!(
                    "SELECT guid FROM game_world_entity WHERE guid = {}",
                    stage.corpse
                ))
                .is_empty()
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn opening_a_corpse_interrupts_casts_and_removes_looting_auras() {
    let mut stage = stage("corpse-loot-interrupt");
    let guid = stage.character.to_string();
    stage.shard.assert_sql(
        "UPDATE game_spell SET aura_interrupt = 16384, gcd_ms = 0 WHERE spell_id = 168",
    );
    stage
        .shard
        .assert_call("debug_force_cast_at", &[&guid, "168", &guid]);
    stage
        .shard
        .assert_sql("UPDATE game_spell SET cast_time_ms = 60000 WHERE spell_id = 168");
    stage
        .shard
        .assert_call("debug_begin_cast", &[&guid, "168", &guid]);
    let aura = format!("SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = 168");
    let cast = format!("SELECT scheduled_id FROM game_pending_cast WHERE caster_guid = {guid}");
    assert!(!stage.shard.query_rows(&aura).is_empty());
    assert_eq!(stage.shard.query_rows(&cast).len(), 1);
    stage.connection.drain_packets();
    assert_eq!(stage.open_corpse(), [0]);
    assert!(stage.shard.query_rows(&aura).is_empty());
    assert!(stage.shard.query_rows(&cast).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn skinning_cast_opens_collectible_private_loot_on_an_empty_corpse() {
    let mut stage = staged_drop("skin-cast-window", false, Some(10000), true);
    teach_skinning(&stage.shard, stage.character);
    let spell = 8613u32;
    let _ = request(
        &mut stage.connection,
        CMSG_LOOT,
        stage.corpse.to_le_bytes().into(),
    );
    assert!(!is_skinned(&stage));
    stage.release(stage.corpse);
    stage
        .shard
        .assert_sql("UPDATE game_spell SET cast_time_ms = 2000 WHERE spell_id = 8613");
    let start = cast_skin(&mut stage.connection, stage.corpse);
    assert!(start.iter().any(|p| p.0 == 0x131), "{start:?}");
    assert!(!is_skinned(&stage));
    request(&mut stage.connection, 0x12f, spell.to_le_bytes().to_vec());
    stage.shard.assert_call("debug_advance_roll_batch", &["40"]);
    assert!(!is_skinned(&stage));
    let second = cast_skin(&mut stage.connection, stage.corpse);
    assert!(second.iter().any(|p| p.0 == 0x131), "{second:?}");
    stage.shard.assert_call("debug_advance_roll_batch", &["39"]);
    assert!(!is_skinned(&stage));
    stage.shard.assert_call("debug_advance_roll_batch", &["1"]);
    let packets = super::buy_in_slot::delivered_while(&mut stage.connection, vec![], |p| {
        !p.iter().any(|p| p.0 == SMSG_LOOT_RESPONSE)
    });
    let window = &packets
        .iter()
        .find(|(opcode, body)| *opcode == SMSG_LOOT_RESPONSE && body[8] == 2)
        .unwrap_or_else(|| panic!("no skinning window: {packets:?}"))
        .1;
    assert_eq!(window[13], 1);
    assert!(is_skinned(&stage));
    stage.take(window[14]);
    assert_eq!(stage.carried(LIGHT_LEATHER), 1);
}
