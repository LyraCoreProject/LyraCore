mod support;

use std::io::Cursor;
use std::time::Duration;

use lyracore_package_delta::fixture_ids::FIXTURE_BLADE;
use serde_json::json;
use support::{module_bytes, number, poll_until, ReducerConnection, Standalone};
use wow_world_messages::vanilla::{ClientMessage, CMSG_AUTH_SESSION};

// SHA-1 for CONFORMANCE, client seed 0, server seed 42 and key [0x5a; 40].
const PROOF: [u8; 20] = [
    0, 219, 190, 39, 108, 63, 12, 6, 223, 186, 9, 97, 43, 173, 114, 133, 133, 42, 164, 178,
];
const GUILD_CHARTER: u32 = 5863;
const KALIMDOR: u32 = 1;
const VALLEY_OF_TRIALS: [f32; 3] = [-618.5, -4251.7, 38.7];
const DEEPRUN_TRAM: u32 = 369;
const TO_KALIMDOR: u32 = 900_001;
const TO_DEEPRUN_TRAM: u32 = 900_002;
const TO_EASTERN_KINGDOMS: u32 = 900_003;
const CMSG_AUTH_SESSION_OPCODE: u32 = 0x1ed;
const CMSG_PLAYER_LOGIN: u32 = 0x3d;
const CMSG_AREATRIGGER: u32 = 0xb4;
const CMSG_LOGOUT_REQUEST: u32 = 0x4b;
const CMSG_PETITION_BUY: u32 = 0x1bd;
const CMSG_MESSAGECHAT: u32 = 0x95;
const CMSG_GROUP_INVITE: u32 = 0x6e;
const CMSG_GROUP_ACCEPT: u32 = 0x72;
const CMSG_GROUP_RAID_CONVERT: u32 = 0x28e;
const CMSG_MEETINGSTONE_INFO: u32 = 0x296;
const CMSG_RESET_INSTANCES: u32 = 0x31d;
const SMSG_PARTY_COMMAND_RESULT: u16 = 0x7f;
const PARTNER: u64 = 7_700;
const CMSG_TURN_IN_PETITION: u32 = 0x1c4;
const MSG_SAVE_GUILD_EMBLEM: u32 = 0x1f1;
const SMSG_MESSAGECHAT: u16 = 0x96;
const SMSG_SELL_ITEM: u16 = 0x1a1;
const EMBLEM: [u32; 5] = [3, 4, 5, 6, 7];
const EMBLEM_COST: u32 = 100_000;
const CMSG_SELL_ITEM: u32 = 0x1a0;
const CHARTER_VENDOR: &str = "51004";
const VENDOR_PETITIONER_AND_TABARD_DESIGNER: u32 = 0x4 | 0x200 | 0x400;
const MSG_MOVE_WORLDPORT_ACK: u32 = 0xdc;
const SMSG_NEW_WORLD: u16 = 0x3e;
const SMSG_NOTIFICATION: u16 = 0x1cb;
const CMSG_PING: u32 = 0x1dc;
const SMSG_PONG: u16 = 0x1dd;

fn peer(byte: &str) -> String {
    format!(r#"{{"__identity__":"0x{}"}}"#, byte.repeat(32))
}

fn database_identity(shard: &Standalone, database: &str) -> String {
    let decimal = &shard.query_database_rows(database, "SELECT database_identity FROM st_module")
        [0]["database_identity"];
    let mut limbs = [0u64; 4];
    for digit in decimal.bytes() {
        let mut carry = u128::from(digit - b'0');
        for limb in limbs.iter_mut().rev() {
            let wide = u128::from(*limb) * 10 + carry;
            *limb = wide as u64;
            carry = wide >> 64;
        }
    }
    let hex: String = limbs.iter().map(|limb| format!("{limb:016x}")).collect();
    format!(r#"{{"__identity__":"0x{hex}"}}"#)
}

struct World {
    shard: Standalone,
    account: String,
    character: u64,
}

fn with_character(shard: Standalone) -> World {
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"CONFORMANCE\"", &credentials, &credentials],
    );
    let account = shard.query_rows("SELECT id FROM game_account WHERE username = 'CONFORMANCE'")[0]
        ["id"]
        .clone();
    shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Petitioner\"",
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
    let character = number(
        &shard.query_rows("SELECT guid FROM game_character WHERE name = 'Petitioner'")[0],
        "guid",
    );
    World {
        shard,
        account,
        character,
    }
}

/// A World Shard whose Realm Shard and other World Shard never answer.
fn world_shard(name: &str) -> World {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    let world = with_character(shard);
    let shard = &world.shard;
    let (realm, other_world) = (peer("11"), peer("22"));
    for world in [&realm, &other_world] {
        shard.assert_call("operator_add_peer_shard", &[world, "\"unreachable-peer\""]);
    }
    shard.assert_call(
        "operator_set_shard_role",
        &[&format!(r#"{{"some":{{"world":{realm}}}}}"#)],
    );
    let here = database_identity(shard, shard.shard_name());
    for map in ["0", "1"] {
        shard.assert_call("operator_set_map_owner", &[map, &here]);
    }
    shard.assert_call(
        "operator_set_map_owner",
        &[&DEEPRUN_TRAM.to_string(), &other_world],
    );
    world
}

struct Realm {
    world: World,
    database: String,
    world_identity: String,
}

/// A World Shard and its Realm Shard in one Host, both answering.
fn realm_and_world(name: &str) -> Realm {
    let mut shard = Standalone::start_persistent(name);
    shard.publish_module();
    let database = format!("{}-realm", shard.shard_name());
    shard.publish_named_module_bytes(&database, module_bytes());
    shard.assert_call_database(&database, "claim_operator", &[]);
    let world = with_character(shard);
    let shard = &world.shard;
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call_database(
        &database,
        "provision_account",
        &["\"CONFORMANCE\"", &credentials, &credentials],
    );
    // The two databases allocate IDs independently, but the session handoff uses one account ID.
    shard.assert_sql_database(
        &database,
        &format!(
            "UPDATE game_account SET id = {} WHERE username = 'CONFORMANCE'",
            world.account
        ),
    );
    assert_eq!(
        shard.query_database_rows(
            &database,
            "SELECT id FROM game_account WHERE username = 'CONFORMANCE'"
        )[0]["id"],
        world.account
    );
    let world_identity = database_identity(shard, shard.shard_name());
    let realm_identity = database_identity(shard, &database);
    shard.assert_call("operator_add_peer_shard", &[&realm_identity, "\"realm\""]);
    shard.assert_call_database(
        &database,
        "operator_add_peer_shard",
        &[&world_identity, "\"world\""],
    );
    let confirmed = |database: &str| {
        shard
            .query_database_rows(database, "SELECT confirmed FROM game_peer_shard")
            .iter()
            .all(|row| row["confirmed"] == "true")
    };
    assert!(
        poll_until(Duration::from_secs(30), || confirmed(shard.shard_name())
            && confirmed(&database)),
        "the Realm and World Shards did not confirm each other"
    );
    shard.assert_call_database(
        &database,
        "operator_set_shard_role",
        &[&format!(r#"{{"some":{{"realm":{world_identity}}}}}"#)],
    );
    shard.assert_call(
        "operator_set_shard_role",
        &[&format!(r#"{{"some":{{"world":{realm_identity}}}}}"#)],
    );
    for map in ["0", "1"] {
        shard.assert_call("operator_set_map_owner", &[map, &world_identity]);
    }
    let realm = Realm {
        world,
        database,
        world_identity,
    };
    let directory = format!(
        "SELECT guid FROM game_character_directory WHERE guid = {}",
        realm.world.character
    );
    assert!(
        poll_until(Duration::from_secs(30), || !realm
            .world
            .shard
            .query_database_rows(&realm.database, &directory)
            .is_empty()),
        "the Realm Shard did not record the Character"
    );
    realm
}

impl Realm {
    /// Logs in and records the World Session on the Realm, as a Realm login handoff does.
    fn log_in(&self) -> ReducerConnection {
        let wire = self.world.log_in();
        self.world.establish_session(&self.database);
        self.world.shard.assert_call_database(
            &self.database,
            "debug_native_away",
            &[
                &self.world.account,
                &wire.connection_id().to_string(),
                &self.world_identity,
                &self.world.character.to_string(),
            ],
        );
        wire
    }

    fn charter_vendor(&self) -> u64 {
        self.world.charter_vendor()
    }

    fn buy_charter(&self, wire: &mut ReducerConnection, vendor: u64, name: &str) {
        self.send_purchase(wire, vendor, name);
        self.settle();
    }

    fn send_purchase(&self, wire: &mut ReducerConnection, vendor: u64, name: &str) {
        self.world.send_purchase(wire, vendor, name);
    }

    fn settle(&self) {
        let shard = &self.world.shard;
        let pending = format!(
            "SELECT guid FROM game_guild_transaction WHERE guid = {}",
            self.world.character
        );
        assert!(
            poll_until(Duration::from_secs(30), || shard
                .query_rows(&pending)
                .is_empty()
                && shard
                    .query_rows("SELECT id FROM game_peer_call WHERE kind = 8")
                    .is_empty()
                && shard
                    .query_rows("SELECT id FROM game_peer_call_retry")
                    .is_empty()),
            "the guild transaction did not settle: {:?}",
            shard.query_rows("SELECT * FROM game_guild_transaction")
        );
    }

    fn petition_charter(&self) -> Option<u64> {
        self.world
            .shard
            .query_database_rows(
                &self.database,
                &format!(
                    "SELECT charter_item_guid FROM game_guild_petition WHERE owner_guid = {}",
                    self.world.character
                ),
            )
            .first()
            .map(|row| number(row, "charter_item_guid"))
    }

    fn money(&self) -> u32 {
        number(&self.world.entity(), "money")
    }

    fn outage(&self, outage: bool) {
        self.world.shard.assert_call_database(
            &self.database,
            "debug_set_peer_call_outage",
            &[&outage.to_string()],
        );
    }

    fn charters(&self) -> usize {
        self.world.charters()
    }

    fn realm_rows(&self, query: &str) -> Vec<support::Row> {
        self.world.shard.query_database_rows(&self.database, query)
    }

    fn realm_sql(&self, query: &str) {
        self.world.shard.assert_sql_database(&self.database, query);
    }

    // Makes the Character a Game Master on the Realm Shard and founds its own guild.
    fn found_guild(&self, wire: &mut ReducerConnection) {
        self.realm_sql("UPDATE game_account SET gm_level = 3 WHERE username = 'CONFORMANCE'");
        self.say(wire, ".guild create \"Emblem Guild\"");
        self.settled_everywhere();
        assert!(
            poll_until(Duration::from_secs(30), || !self
                .world
                .shard
                .query_rows(&format!(
                    "SELECT guild_id FROM game_guild_member WHERE character_guid = {}",
                    self.world.character
                ))
                .is_empty()),
            "the guild did not reach the World Shard"
        );
    }

    fn emblems(&self, database: &str) -> Vec<support::Row> {
        self.world.shard.query_database_rows(
            database,
            "SELECT emblem_style, emblem_color, border_style, border_color, background_color FROM game_guild",
        )
    }

    fn save_emblem(&self, wire: &mut ReducerConnection, vendor: u64) {
        let mut body = vendor.to_le_bytes().to_vec();
        for part in EMBLEM {
            body.extend(part.to_le_bytes());
        }
        send(wire, MSG_SAVE_GUILD_EMBLEM, body);
    }

    // Gives the Character's Petition the signatures a turn-in needs.
    fn sign_petition(&self) {
        let petition = number::<u32>(
            &self.realm_rows(&format!(
                "SELECT petition_id FROM game_guild_petition WHERE owner_guid = {}",
                self.world.character
            ))[0],
            "petition_id",
        );
        for signer in 1..=9u64 {
            self.world.shard.insert_row_database(
                &self.database,
                "game_guild_petition_signature",
                &[
                    ("signature_key", &(900_000 + signer)),
                    ("petition_id", &petition),
                    ("signer_guid", &(70_000 + signer)),
                    ("signer_name", &format!("Signer{signer}")),
                    ("signer_realm_account", &(80_000 + signer)),
                    ("signed_micros", &0i64),
                ],
            );
        }
    }

    fn turn_in(&self, wire: &mut ReducerConnection, charter: u64) {
        send(wire, CMSG_TURN_IN_PETITION, charter.to_le_bytes().to_vec());
    }

    fn guilds_led(&self, database: &str) -> usize {
        self.world
            .shard
            .query_database_rows(
                database,
                &format!(
                    "SELECT guild_id FROM game_guild WHERE leader_guid = {}",
                    self.world.character
                ),
            )
            .len()
    }

    // Neither Shard holds a guild transaction, guild call or retry of any kind.
    fn settled_everywhere(&self) {
        let shard = &self.world.shard;
        let quiet = |database: &str| {
            [
                "SELECT guid FROM game_guild_transaction",
                "SELECT id FROM game_guild_transaction_retry",
                "SELECT id FROM game_realm_guild_command",
                "SELECT id FROM game_peer_call WHERE kind = 8",
                "SELECT id FROM game_peer_call_retry",
            ]
            .iter()
            .all(|query| shard.query_database_rows(database, query).is_empty())
        };
        assert!(
            poll_until(Duration::from_secs(45), || quiet(shard.shard_name())
                && quiet(&self.database)),
            "guild work was left behind"
        );
    }

    fn guilds(&self) -> Vec<support::Row> {
        self.world
            .shard
            .query_database_rows(&self.database, "SELECT name, leader_guid FROM game_guild")
    }

    fn sell_and_log_out(&self, wire: &mut ReducerConnection, vendor: u64, charter: u64) {
        let mut body = vendor.to_le_bytes().to_vec();
        body.extend(charter.to_le_bytes());
        body.push(0);
        send(wire, CMSG_SELL_ITEM, body);
        self.log_out(wire);
    }

    fn log_out(&self, wire: &mut ReducerConnection) {
        // Resting, the logout is instant.
        self.world.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET player_flags = 32 WHERE guid = {}",
            self.world.character
        ));
        send(wire, CMSG_LOGOUT_REQUEST, Vec::new());
    }

    fn say(&self, wire: &mut ReducerConnection, text: &str) {
        let mut body = 0u32.to_le_bytes().to_vec();
        body.extend(7u32.to_le_bytes());
        body.extend(text.as_bytes());
        body.push(0);
        send(wire, CMSG_MESSAGECHAT, body);
    }
}

impl World {
    fn charter_vendor(&self) -> u64 {
        let shard = &self.shard;
        shard.assert_sql(&format!(
            "UPDATE game_item_template SET entry = {GUILD_CHARTER}, sell_price = 13 WHERE entry = {FIXTURE_BLADE}"
        ));
        shard.assert_call(
            "debug_spawn_at_feet",
            &[&self.character.to_string(), CHARTER_VENDOR, "1"],
        );
        let vendor = shard.query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {CHARTER_VENDOR}"
        ))[0]["guid"]
            .clone();
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET npc_flags = {VENDOR_PETITIONER_AND_TABARD_DESIGNER} WHERE guid = {vendor}"
        ));
        shard.assert_call("debug_set_money", &[&self.character.to_string(), "150000"]);
        vendor.parse().unwrap()
    }

    fn send_purchase(&self, wire: &mut ReducerConnection, vendor: u64, name: &str) {
        send(wire, CMSG_PETITION_BUY, charter_purchase_body(vendor, name));
    }

    fn charters(&self) -> usize {
        self.shard
            .query_rows(&format!(
                "SELECT guid FROM game_item_instance WHERE owner_guid = {} AND entry = {GUILD_CHARTER}",
                self.character
            ))
            .len()
    }

    fn entity(&self) -> support::Row {
        self.shard
            .query_rows(&format!(
                "SELECT * FROM game_world_entity WHERE guid = {}",
                self.character
            ))
            .remove(0)
    }

    fn portal(&self, trigger: u32, target_map: u32, [x, y, z]: [f32; 3]) {
        let at = self.entity();
        self.shard.insert_row(
            "game_area_trigger",
            &[
                ("id", &trigger),
                ("map_id", &number::<u32>(&at, "map_id")),
                ("x", &number::<f32>(&at, "x")),
                ("y", &number::<f32>(&at, "y")),
                ("z", &number::<f32>(&at, "z")),
                ("radius", &5.0f32),
                ("box_length", &0.0f32),
                ("box_width", &0.0f32),
                ("box_height", &0.0f32),
                ("box_yaw", &0.0f32),
            ],
        );
        self.shard.insert_row(
            "game_areatrigger_teleport",
            &[
                ("trigger_id", &trigger),
                ("target_map", &target_map),
                ("x", &x),
                ("y", &y),
                ("z", &z),
                ("o", &0.0f32),
                ("name", &"Fixture portal"),
            ],
        );
    }

    fn establish_session(&self, database: &str) {
        self.shard.assert_call_database(
            database,
            "establish_session",
            &[
                &self.account,
                &serde_json::to_string(&vec![0x5au8; 40]).unwrap(),
                r#"{"__identity__":"0x1234"}"#,
            ],
        );
    }

    /// Logs in with a world proof, which the Transfer handoff requires.
    fn log_in(&self) -> ReducerConnection {
        self.establish_session(self.shard.shard_name());
        let mut wire = self
            .shard
            .connect_reducers(&["SELECT * FROM game_native_packet"]);
        wire.call("native_world_open", json!([42])).unwrap();
        let mut frame = Vec::new();
        CMSG_AUTH_SESSION {
            build: 5875,
            server_id: 0,
            username: "CONFORMANCE".into(),
            client_seed: 0,
            client_proof: PROOF,
            addon_info: vec![],
        }
        .write_unencrypted_client(&mut Cursor::new(&mut frame))
        .unwrap();
        send(&mut wire, CMSG_AUTH_SESSION_OPCODE, frame[6..].to_vec());
        send(
            &mut wire,
            CMSG_PLAYER_LOGIN,
            self.character.to_le_bytes().to_vec(),
        );
        wire
    }

    /// Takes a portal to Kalimdor, a map this Shard owns, and arrives through a WorldPort entry.
    fn port_to_kalimdor(&self, wire: &mut ReducerConnection) {
        let [x, y, z] = VALLEY_OF_TRIALS;
        self.portal(TO_KALIMDOR, KALIMDOR, [x, y, z]);
        let replies = enter_trigger(wire, TO_KALIMDOR);
        assert!(
            replies.contains(&SMSG_NEW_WORLD),
            "the portal must not wait for the Realm: {replies:x?}"
        );
        send(wire, MSG_MOVE_WORLDPORT_ACK, Vec::new());
        assert_eq!(number::<u32>(&self.entity(), "map_id"), KALIMDOR);
        self.portal(TO_DEEPRUN_TRAM, DEEPRUN_TRAM, [0.0, 0.0, 0.0]);
    }

    fn transfers(&self) -> usize {
        self.shard
            .query_rows(&format!(
                "SELECT transfer_id FROM game_transfer_out WHERE character_guid = {}",
                self.character
            ))
            .len()
    }
}

fn send(wire: &mut ReducerConnection, opcode: u32, body: Vec<u8>) -> Vec<u16> {
    wire.call("native_world_receive", json!([opcode, body]))
        .unwrap();
    wire.drain_packets()
        .into_iter()
        .filter_map(|packet| packet.opcode)
        .collect()
}

/// Sends a packet the World Shard refuses, and returns the refusal's reducer error.
fn send_refused(wire: &mut ReducerConnection, opcode: u32, body: Vec<u8>) -> String {
    wire.call("native_world_receive", json!([opcode, body]))
        .expect_err("the packet was not refused")
}

/// Whether a refusal envelope replies with packet `opcode` whose body holds `text`.
fn replies_with(error: &str, opcode: u16, text: &[u8]) -> bool {
    let bytes: Vec<String> = text.iter().map(u8::to_string).collect();
    error.starts_with("native_reply:")
        && error.contains(&format!("[{opcode}, ["))
        && error.contains(&bytes.join(", "))
}

/// Whether a packet with `opcode` whose body holds `text` reaches `wire` within 20 s.
fn receives(wire: &mut ReducerConnection, opcode: u16, text: &[u8]) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        let packets = wire
            .wait_for_packets(Duration::from_secs(1))
            .unwrap_or_default();
        if packets.iter().any(|packet| {
            packet.opcode == Some(opcode)
                && packet.body.windows(text.len()).any(|window| window == text)
        }) {
            return true;
        }
    }
    false
}

fn enter_trigger(wire: &mut ReducerConnection, trigger: u32) -> Vec<u16> {
    send(wire, CMSG_AREATRIGGER, trigger.to_le_bytes().to_vec())
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_without_a_charter_zones_and_transfers_while_the_realm_is_unreachable() {
    let world = world_shard("reconcile-without-charter");
    let mut wire = world.log_in();
    world.port_to_kalimdor(&mut wire);
    let replies = enter_trigger(&mut wire, TO_DEEPRUN_TRAM);
    assert!(
        replies.contains(&SMSG_NEW_WORLD),
        "the portal to another World Shard must start at once: {replies:x?}"
    );
    send(&mut wire, MSG_MOVE_WORLDPORT_ACK, Vec::new());
    assert_eq!(world.transfers(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_charter_holder_zones_locally_but_keeps_its_shard_until_the_realm_reconciles() {
    let world = world_shard("reconcile-with-charter");
    world.shard.assert_sql(&format!(
        "UPDATE game_item_template SET entry = {GUILD_CHARTER} WHERE entry = {FIXTURE_BLADE}"
    ));
    let mut wire = world.log_in();
    world.shard.assert_call(
        "debug_grant_item",
        &[
            &world.character.to_string(),
            &GUILD_CHARTER.to_string(),
            "1",
        ],
    );
    let home = world.entity();
    world.port_to_kalimdor(&mut wire);
    let replies = enter_trigger(&mut wire, TO_DEEPRUN_TRAM);
    assert!(
        replies.contains(&SMSG_NOTIFICATION) && !replies.contains(&SMSG_NEW_WORLD),
        "the portal to another World Shard must be refused with a notice: {replies:x?}"
    );
    assert_eq!(world.transfers(), 0);
    world.portal(
        TO_EASTERN_KINGDOMS,
        0,
        ["x", "y", "z"].map(|axis| number(&home, axis)),
    );
    let replies = enter_trigger(&mut wire, TO_EASTERN_KINGDOMS);
    assert!(
        replies.contains(&SMSG_NEW_WORLD),
        "a pending reconciliation must not hold a portal within the Shard: {replies:x?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_flying_character_ignores_area_triggers() {
    let world = world_shard("reconcile-taxi-flight");
    let mut wire = world.log_in();
    world.shard.insert_row(
        "game_active_taxi_flight",
        &[
            ("character_guid", &world.character),
            ("path_id", &0),
            ("source_node_id", &0),
            ("destination_node_id", &0),
            ("mount_display_id", &1147),
        ],
    );
    let [x, y, z] = VALLEY_OF_TRIALS;
    world.portal(TO_KALIMDOR, KALIMDOR, [x, y, z]);
    world.shard.assert_call(
        "debug_enter_areatrigger",
        &[&world.character.to_string(), &TO_KALIMDOR.to_string()],
    );
    let replies = send(&mut wire, CMSG_PING, vec![0; 8]);
    assert!(
        replies.contains(&SMSG_PONG)
            && !replies.contains(&SMSG_NOTIFICATION)
            && !replies.contains(&SMSG_NEW_WORLD),
        "a flying Character's AreaTrigger must send nothing: {replies:x?}"
    );
    assert_eq!(number::<u32>(&world.entity(), "map_id"), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn logging_out_after_selling_a_charter_closes_its_petition() {
    let realm = realm_and_world("petition-sold-charter");
    let mut wire = realm.log_in();
    let vendor = realm.charter_vendor();
    realm.buy_charter(&mut wire, vendor, "Sold Founders");
    let charter = realm
        .petition_charter()
        .expect("the first charter purchase opens a Petition");
    let mut body = vendor.to_le_bytes().to_vec();
    body.extend(charter.to_le_bytes());
    body.push(0);
    send(&mut wire, CMSG_SELL_ITEM, body);
    realm.log_out(&mut wire);
    realm.settle();
    assert_eq!(realm.petition_charter(), None);
    drop(wire);
    let mut wire = realm.log_in();
    realm.buy_charter(&mut wire, vendor, "Second Founders");
    assert!(realm
        .petition_charter()
        .is_some_and(|second| second != charter));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_purchase_refused_for_an_orphaned_petition_closes_it_for_the_next_purchase() {
    let realm = realm_and_world("petition-orphan-recovery");
    let mut wire = realm.log_in();
    let vendor = realm.charter_vendor();
    realm.buy_charter(&mut wire, vendor, "Lost Founders");
    let charter = realm
        .petition_charter()
        .expect("the first charter purchase opens a Petition");
    realm.world.shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE guid = {charter}"
    ));
    let money = realm.money();
    realm.buy_charter(&mut wire, vendor, "Found Founders");
    assert_eq!(realm.petition_charter(), None);
    assert_eq!(realm.money(), money);
    realm.buy_charter(&mut wire, vendor, "Found Founders");
    assert!(realm
        .petition_charter()
        .is_some_and(|second| second != charter));
    assert!(realm.money() < money);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_charter_purchase_the_realm_shard_cannot_run_refunds_and_deletes_its_charter() {
    let realm = realm_and_world("guild-purchase-undelivered");
    let mut wire = realm.log_in();
    let vendor = realm.charter_vendor();
    let money = realm.money();
    realm.outage(true);
    realm.send_purchase(&mut wire, vendor, "Unheard Founders");
    // The refund comes at once; the Reconcile that follows it waits for the Realm Shard.
    assert!(
        poll_until(Duration::from_secs(30), || realm.money() == money
            && realm.charters() == 0),
        "the charter's price was not refunded or the unpaid charter was kept"
    );
    realm.outage(false);
    realm.settled_everywhere();
    assert_eq!(realm.money(), money);
    assert_eq!(realm.charters(), 0);
    assert_eq!(realm.petition_charter(), None);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_charter_close_resends_until_the_realm_shard_runs_it() {
    let realm = realm_and_world("guild-close-resent");
    let mut wire = realm.log_in();
    let vendor = realm.charter_vendor();
    realm.buy_charter(&mut wire, vendor, "Patient Founders");
    let charter = realm
        .petition_charter()
        .expect("the charter purchase opens a Petition");
    let money = realm.money();
    realm.outage(true);
    realm.sell_and_log_out(&mut wire, vendor, charter);
    let shard = &realm.world.shard;
    assert!(
        poll_until(Duration::from_secs(30), || !shard
            .query_rows("SELECT id FROM game_peer_call_retry")
            .is_empty()),
        "the charter's Close did not wait to resend"
    );
    let output = shard.call_database(
        shard.shard_name(),
        "operator_remove_peer_shard",
        &[&database_identity(shard, &realm.database)],
    );
    let text = String::from_utf8_lossy(&output.stderr).into_owned()
        + &String::from_utf8_lossy(&output.stdout);
    assert!(
        !output.status.success() && text.contains("guild transaction(s) or command(s)"),
        "removing the Realm Shard did not wait for the Close: {text}"
    );
    assert_eq!(realm.petition_charter(), Some(charter));
    realm.outage(false);
    realm.settled_everywhere();
    assert_eq!(realm.petition_charter(), None, "the Petition stayed open");
    assert_eq!(realm.charters(), 0);
    assert!(shard
        .query_rows(&format!(
            "SELECT item_guid FROM game_buyback_item WHERE item_guid = {charter}"
        ))
        .is_empty());
    let stored = format!(
        "SELECT money FROM game_character WHERE guid = {}",
        realm.world.character
    );
    assert!(
        poll_until(Duration::from_secs(45), || shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE guid = {}",
                realm.world.character
            ))
            .is_empty()),
        "the Character did not log out"
    );
    // The charter sold for 13 copper; nothing else moved.
    assert_eq!(
        number::<u32>(&shard.query_rows(&stored)[0], "money"),
        money + 13
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn charter_closes_from_before_peer_calls_still_settle() {
    let realm = realm_and_world("guild-close-before-calls");
    let mut wire = realm.log_in();
    let vendor = realm.charter_vendor();
    let character = realm.world.character.to_string();
    for (name, refused) in [("Old Founders", false), ("Refused Founders", true)] {
        let money = realm.money();
        realm.buy_charter(&mut wire, vendor, name);
        assert_eq!(
            realm.money(),
            money - 1000,
            "the charter cost other than 1000 copper"
        );
        let charter = realm
            .petition_charter()
            .expect("the charter purchase opens a Petition");
        realm.world.shard.assert_call(
            "debug_close_charter_before_calls",
            &[&character, &charter.to_string(), &refused.to_string()],
        );
        realm.settled_everywhere();
        assert_eq!(realm.petition_charter(), None, "the Petition stayed open");
        // The charter the Character still holds is verified absent and deleted.
        assert!(
            poll_until(Duration::from_secs(30), || realm.charters() == 0),
            "the charter of a closed Petition was kept"
        );
        realm.settled_everywhere();
        assert_eq!(
            realm.money(),
            money - 1000,
            "closing the Petition moved copper"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn guild_create_refuses_a_selection_that_is_not_a_character_or_a_named_character_offline() {
    let realm = realm_and_world("guild-create-selection");
    let mut wire = realm.log_in();
    let vendor = realm.charter_vendor();
    let shard = &realm.world.shard;
    realm.realm_sql("UPDATE game_account SET gm_level = 3 WHERE username = 'CONFORMANCE'");
    // The Realm Shard knows Absentee's profile but holds no World Session for it.
    shard.insert_row_database(
        &realm.database,
        "game_character_profile",
        &[
            ("guid", &424_242u64),
            ("account_id", &424_242u64),
            ("world", &format!("0x{}", "44".repeat(32))),
            ("revision", &1u64),
            ("name", &"Absentee"),
        ],
    );
    let select = |target: u64| {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET target_guid = {target} WHERE guid = {}",
            realm.world.character
        ));
    };
    select(vendor);
    wire.drain_packets();
    realm.say(&mut wire, ".guild create \"Vendor Guild\"");
    assert!(
        receives(&mut wire, SMSG_MESSAGECHAT, b"no player selected"),
        "the Game Master did not hear the refusal"
    );
    realm.settled_everywhere();
    assert!(
        realm.guilds().is_empty(),
        "the Game Master led a guild for a vendor"
    );
    select(0);
    realm.say(&mut wire, ".guild create Absentee \"Absent Guild\"");
    assert!(
        receives(&mut wire, SMSG_MESSAGECHAT, b"no player named Absentee"),
        "the Game Master did not hear that the leader is offline"
    );
    realm.settled_everywhere();
    assert!(
        realm.guilds().is_empty(),
        "an offline Character leads a guild"
    );
    realm.say(&mut wire, ".guild create \"Master Guild\"");
    realm.settled_everywhere();
    let guilds = realm.guilds();
    assert_eq!(guilds.len(), 1);
    assert_eq!(
        number::<u64>(&guilds[0], "leader_guid"),
        realm.world.character
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn guild_create_on_one_shard_refuses_a_named_character_offline() {
    let mut shard = Standalone::start("guild-create-one-shard");
    shard.publish_module();
    let world = with_character(shard);
    let shard = &world.shard;
    shard.assert_sql("UPDATE game_account SET gm_level = 3 WHERE username = 'CONFORMANCE'");
    shard.assert_call(
        "create_character",
        &[
            &world.account,
            "\"Absentee\"",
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
    let mut wire = world.log_in();
    wire.drain_packets();
    let mut body = 0u32.to_le_bytes().to_vec();
    body.extend(7u32.to_le_bytes());
    body.extend(b".guild create Absentee \"Absent Guild\"\0");
    let refusal = send_refused(&mut wire, CMSG_MESSAGECHAT, body);
    assert!(
        replies_with(&refusal, SMSG_MESSAGECHAT, b"no player named Absentee"),
        "the Game Master did not hear that the leader is offline: {refusal}"
    );
    assert!(shard
        .query_rows("SELECT guild_id FROM game_guild")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_accepted_emblem_charges_once_and_applies_its_design() {
    let realm = realm_and_world("guild-emblem-accepted");
    let mut wire = realm.log_in();
    let vendor = realm.charter_vendor();
    realm.found_guild(&mut wire);
    let money = realm.money();
    realm.save_emblem(&mut wire, vendor);
    realm.settled_everywhere();
    assert_eq!(realm.money(), money - EMBLEM_COST);
    let design: Vec<String> = EMBLEM.iter().map(u32::to_string).collect();
    let applied = |database: &str| {
        realm.emblems(database).iter().all(|row| {
            [
                "emblem_style",
                "emblem_color",
                "border_style",
                "border_color",
                "background_color",
            ]
            .iter()
            .zip(&design)
            .all(|(column, value)| &row[*column] == value)
        })
    };
    assert!(
        applied(&realm.database),
        "the Realm Shard did not apply the emblem"
    );
    assert!(
        poll_until(Duration::from_secs(30), || applied(
            realm.world.shard.shard_name()
        )),
        "the emblem did not reach the World Shard"
    );
    assert_eq!(realm.guilds_led(&realm.database), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_emblem_the_realm_shard_refuses_refunds_and_leaves_the_guild() {
    let realm = realm_and_world("guild-emblem-refused");
    let mut wire = realm.log_in();
    let vendor = realm.charter_vendor();
    realm.found_guild(&mut wire);
    let before = realm.emblems(&realm.database);
    // The Realm Shard no longer counts the Character as leader, so it refuses the emblem.
    realm.realm_sql("UPDATE game_guild SET leader_guid = 424242");
    let money = realm.money();
    realm.save_emblem(&mut wire, vendor);
    realm.settled_everywhere();
    assert_eq!(realm.money(), money, "the emblem's copper was not refunded");
    assert_eq!(realm.emblems(&realm.database), before);
    assert_eq!(realm.emblems(realm.world.shard.shard_name()), before);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_emblem_the_realm_shard_cannot_run_refunds_and_leaves_the_guild() {
    let realm = realm_and_world("guild-emblem-undelivered");
    let mut wire = realm.log_in();
    let vendor = realm.charter_vendor();
    realm.found_guild(&mut wire);
    let before = realm.emblems(&realm.database);
    let money = realm.money();
    realm.outage(true);
    realm.save_emblem(&mut wire, vendor);
    assert!(
        poll_until(Duration::from_secs(30), || realm.money() == money),
        "the emblem's copper was not refunded"
    );
    realm.outage(false);
    realm.settled_everywhere();
    assert_eq!(realm.money(), money);
    assert_eq!(realm.emblems(&realm.database), before);
    assert_eq!(realm.emblems(realm.world.shard.shard_name()), before);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_accepted_turn_in_founds_the_guild_and_consumes_the_charter() {
    let realm = realm_and_world("guild-turn-in-accepted");
    let mut wire = realm.log_in();
    let vendor = realm.charter_vendor();
    realm.buy_charter(&mut wire, vendor, "Signed Founders");
    let charter = realm
        .petition_charter()
        .expect("the purchase opens a Petition");
    realm.sign_petition();
    let money = realm.money();
    realm.turn_in(&mut wire, charter);
    realm.settled_everywhere();
    assert_eq!(realm.money(), money, "a turn-in moved copper");
    assert_eq!(realm.charters(), 0, "the charter was kept");
    assert_eq!(realm.petition_charter(), None);
    assert_eq!(realm.guilds_led(&realm.database), 1);
    assert!(
        poll_until(Duration::from_secs(30), || realm
            .guilds_led(realm.world.shard.shard_name())
            == 1),
        "the guild did not reach the World Shard"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_turn_in_the_realm_shard_refuses_keeps_the_charter_and_the_petition() {
    let realm = realm_and_world("guild-turn-in-refused");
    let mut wire = realm.log_in();
    let vendor = realm.charter_vendor();
    realm.buy_charter(&mut wire, vendor, "Unsigned Founders");
    let charter = realm
        .petition_charter()
        .expect("the purchase opens a Petition");
    let money = realm.money();
    // No signatures: the Realm Shard refuses with "need more signatures".
    realm.turn_in(&mut wire, charter);
    realm.settled_everywhere();
    assert_eq!(realm.money(), money);
    assert_eq!(realm.charters(), 1, "the charter was not kept");
    assert_eq!(realm.petition_charter(), Some(charter));
    assert_eq!(realm.guilds_led(&realm.database), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_turn_in_the_realm_shard_cannot_run_keeps_the_charter_and_the_petition() {
    let realm = realm_and_world("guild-turn-in-undelivered");
    let mut wire = realm.log_in();
    let vendor = realm.charter_vendor();
    realm.buy_charter(&mut wire, vendor, "Unheard Signers");
    let charter = realm
        .petition_charter()
        .expect("the purchase opens a Petition");
    realm.sign_petition();
    let money = realm.money();
    realm.outage(true);
    realm.turn_in(&mut wire, charter);
    // The notice comes from the step settling Undelivered, so the Realm Shard can no longer run it.
    assert!(
        receives(&mut wire, SMSG_NOTIFICATION, b"Guild request unavailable"),
        "the turn-in was not answered Undelivered"
    );
    // Settling it starts the Reconcile that resends until the outage ends.
    let operations = realm
        .world
        .shard
        .query_rows("SELECT operation FROM game_guild_transaction");
    assert_eq!(operations.len(), 1);
    assert!(operations[0]["operation"].contains("reconcile"));
    assert_eq!(
        realm.charters(),
        1,
        "the Undelivered turn-in took the charter"
    );
    realm.outage(false);
    realm.settled_everywhere();
    assert_eq!(realm.money(), money);
    assert_eq!(realm.charters(), 1, "the charter was not kept");
    assert_eq!(realm.petition_charter(), Some(charter));
    assert_eq!(realm.guilds_led(&realm.database), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_charter_cannot_be_sold_while_its_purchase_awaits_the_realm_shard() {
    let world = world_shard("guild-charter-sale-held");
    let mut wire = world.log_in();
    let vendor = world.charter_vendor();
    let money = number::<u32>(&world.entity(), "money");
    world.send_purchase(&mut wire, vendor, "Held Founders");
    assert_eq!(world.charters(), 1);
    let charter = number::<u64>(
        &world.shard.query_rows(&format!(
            "SELECT guid FROM game_item_instance WHERE entry = {GUILD_CHARTER}"
        ))[0],
        "guid",
    );
    let mut body = vendor.to_le_bytes().to_vec();
    body.extend(charter.to_le_bytes());
    body.push(0);
    wire.call("native_world_receive", json!([CMSG_SELL_ITEM, body]))
        .unwrap();
    let mut refusal = vendor.to_le_bytes().to_vec();
    refusal.extend(charter.to_le_bytes());
    refusal.push(2);
    assert!(wire
        .drain_packets()
        .iter()
        .any(|packet| packet.opcode == Some(SMSG_SELL_ITEM) && packet.body == refusal));
    assert_eq!(world.charters(), 1, "the charter left the bags");
    assert!(world
        .shard
        .query_rows("SELECT item_guid FROM game_buyback_item")
        .is_empty());
    assert_eq!(number::<u32>(&world.entity(), "money"), money - 1000);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_close_of_a_charter_whose_petition_another_owns_settles() {
    let realm = realm_and_world("guild-close-not-owner");
    let mut wire = realm.log_in();
    let vendor = realm.charter_vendor();
    realm.buy_charter(&mut wire, vendor, "Borrowed Founders");
    let charter = realm
        .petition_charter()
        .expect("the purchase opens a Petition");
    realm.realm_sql("UPDATE game_guild_petition SET owner_guid = 424242");
    realm.sell_and_log_out(&mut wire, vendor, charter);
    realm.settled_everywhere();
    assert_eq!(
        realm
            .realm_rows("SELECT owner_guid FROM game_guild_petition")
            .len(),
        1,
        "the Close touched a Petition the Character does not own"
    );
    assert_eq!(realm.charters(), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_abandoned_close_settles_and_the_next_reconcile_closes_the_petition() {
    let realm = realm_and_world("guild-close-abandoned");
    let mut wire = realm.log_in();
    let vendor = realm.charter_vendor();
    realm.buy_charter(&mut wire, vendor, "Abandoned Founders");
    let charter = realm
        .petition_charter()
        .expect("the purchase opens a Petition");
    realm.outage(true);
    realm.sell_and_log_out(&mut wire, vendor, charter);
    let shard = &realm.world.shard;
    // A retry row can fire and be replaced between reading its id and abandoning it.
    assert!(
        poll_until(Duration::from_secs(30), || shard
            .query_rows("SELECT id FROM game_peer_call_retry")
            .first()
            .is_some_and(|retry| shard
                .call("operator_abandon_peer_call", &[&retry["id"]])
                .status
                .success())),
        "the charter's Close did not wait to resend"
    );
    // The Close settles; the Reconcile that follows it waits for the Realm Shard instead.
    let operations = shard.query_rows("SELECT operation FROM game_guild_transaction");
    assert_eq!(operations.len(), 1);
    assert!(operations[0]["operation"].contains("reconcile"));
    assert_eq!(realm.petition_charter(), Some(charter));
    realm.outage(false);
    realm.settled_everywhere();
    assert_eq!(
        realm.petition_charter(),
        None,
        "the Reconcile did not close the Petition"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_group_request_waiting_for_its_realm_shard_blocks_removing_it() {
    let world = world_shard("party-request-blocks-removal");
    let mut wire = world.log_in();
    send(&mut wire, CMSG_GROUP_INVITE, b"Nobody\0".to_vec());
    assert_eq!(
        world
            .shard
            .query_rows("SELECT id FROM game_peer_call WHERE kind = 7")
            .len(),
        1,
        "the invite is not waiting for the Realm Shard"
    );
    let output = world.shard.call_database(
        world.shard.shard_name(),
        "operator_remove_peer_shard",
        &[&peer("11")],
    );
    let text = String::from_utf8_lossy(&output.stderr).into_owned()
        + &String::from_utf8_lossy(&output.stdout);
    assert!(
        !output.status.success() && text.contains("Group request(s) or Realm chat line(s)"),
        "removing the Realm Shard did not wait for the invite: {text}"
    );
}

impl Realm {
    // Partner, a fixture Character of this World Shard on its own Account, online for the Realm
    // Shard, which stores its facts from a first call.
    fn partner(&self) {
        let shard = &self.world.shard;
        shard.insert_row(
            "game_character",
            &[
                ("guid", &PARTNER),
                ("account_id", &PARTNER),
                ("name", &"Partner"),
                ("race", &1u8),
                ("class", &1u8),
                ("owner_identity", &format!("0x{}", "00".repeat(32))),
            ],
        );
        shard.assert_call_database(
            &self.database,
            "debug_seat_on_world",
            &[&PARTNER.to_string(), "1", &self.world_identity],
        );
        shard.assert_call("debug_meeting_stone", &[&PARTNER.to_string(), "2", "0"]);
        assert!(
            poll_until(Duration::from_secs(30), || !shard
                .query_database_rows(
                    &self.database,
                    &format!("SELECT guid FROM game_party_character WHERE guid = {PARTNER}"),
                )
                .is_empty()),
            "Partner's facts did not reach the Realm Shard"
        );
    }
}

fn chat_line(kind: u32, text: &str) -> Vec<u8> {
    let mut body = kind.to_le_bytes().to_vec();
    body.extend(7u32.to_le_bytes());
    body.extend(text.as_bytes());
    body.push(0);
    body
}

fn party_result(name: &str, result: u32) -> Vec<u8> {
    let mut body = 0u32.to_le_bytes().to_vec();
    body.extend(name.as_bytes());
    body.push(0);
    body.extend(result.to_le_bytes());
    body
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_world_session_hears_each_unavailable_notice_when_the_realm_shard_cannot_run_a_kind_7_call() {
    let realm = realm_and_world("party-unavailable-notices");
    let mut wire = realm.log_in();
    realm.outage(true);
    for (opcode, body, notice) in [
        (
            CMSG_MESSAGECHAT,
            chat_line(1, "hello"),
            "Party request unavailable",
        ),
        (
            CMSG_MESSAGECHAT,
            chat_line(3, "guild"),
            "Guild request unavailable",
        ),
        (
            CMSG_MEETINGSTONE_INFO,
            Vec::new(),
            "Meeting Stone request unavailable",
        ),
        (
            CMSG_RESET_INSTANCES,
            Vec::new(),
            "Instance reset request unavailable",
        ),
        (
            CMSG_GROUP_INVITE,
            b"Partner\0".to_vec(),
            "Party request unavailable",
        ),
    ] {
        wire.drain_packets();
        send(&mut wire, opcode, body);
        assert!(
            receives(&mut wire, SMSG_NOTIFICATION, notice.as_bytes()),
            "opcode {opcode:#x} did not answer {notice:?}"
        );
    }
    realm.outage(false);
    realm.settled_everywhere();
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_accepted_invite_and_raid_convert_answer_success_and_a_refused_invite_replays_its_refusal() {
    let realm = realm_and_world("party-command-results");
    let mut wire = realm.log_in();
    realm.partner();
    let mut expect = |opcode: u32, body: Vec<u8>, answer: Vec<u8>, what: &str| {
        wire.drain_packets();
        send(&mut wire, opcode, body);
        assert!(
            receives(&mut wire, SMSG_PARTY_COMMAND_RESULT, &answer),
            "{what} did not answer {answer:?}"
        );
    };
    // ERR_BAD_PLAYER_NAME_S
    expect(
        CMSG_GROUP_INVITE,
        b"Nobody\0".to_vec(),
        party_result("Nobody", 1),
        "a refused invite",
    );
    expect(
        CMSG_GROUP_INVITE,
        b"Partner\0".to_vec(),
        party_result("Partner", 0),
        "an accepted invite",
    );
    realm.world.shard.assert_call(
        "debug_party_command",
        &[&PARTNER.to_string(), &CMSG_GROUP_ACCEPT.to_string(), "[]"],
    );
    assert!(
        poll_until(Duration::from_secs(30), || realm
            .realm_rows("SELECT character_guid FROM game_group_member")
            .len()
            == 2),
        "Partner did not join the Group"
    );
    expect(
        CMSG_GROUP_RAID_CONVERT,
        Vec::new(),
        party_result("", 0),
        "an accepted Raid Convert",
    );
}

fn charter_purchase_body(vendor: u64, name: &str) -> Vec<u8> {
    let mut body = vendor.to_le_bytes().to_vec();
    body.extend(0u32.to_le_bytes());
    body.extend(0u64.to_le_bytes());
    body.extend(name.as_bytes());
    body.push(0);
    body.extend([0u8; 51]);
    body
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_charter_purchase_reports_npc_receipt_and_queries_by_petition_id() {
    let mut shard = Standalone::start("charter-receipt-query");
    shard.publish_module();
    let world = with_character(shard);
    let mut wire = world.log_in();
    let vendor = world.charter_vendor();
    let body = charter_purchase_body(vendor, "Night Watch");
    wire.call("native_world_receive", json!([CMSG_PETITION_BUY, body]))
        .unwrap();
    let push = wire
        .drain_packets()
        .into_iter()
        .find(|packet| packet.opcode == Some(0x166))
        .unwrap();
    assert_eq!(&push.body[8..12], &1u32.to_le_bytes());
    let petitions = world
        .shard
        .query_rows("SELECT petition_id, charter_item_guid FROM game_guild_petition");
    let id: u32 = number(&petitions[0], "petition_id");
    let charter: u64 = number(&petitions[0], "charter_item_guid");
    let mut query = |id: u32, charter: u64| {
        let mut body = id.to_le_bytes().to_vec();
        body.extend(charter.to_le_bytes());
        send(&mut wire, 0x1c6, body).contains(&0x1c7)
    };
    assert!(query(id, 0));
    assert!(!query(0, charter));
}
