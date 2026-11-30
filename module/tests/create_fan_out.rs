use std::fmt::Write as _;
use std::time::Duration;

use lyracore_package_delta::fixture_ids::{
    TEST_TAME_BEAST_SPELL, TEST_TAME_BOAR_ENTRY, TEST_WOLF_ENTRY,
};
use lyracore_test_support::{NativeAudience, NativePacket, ReducerConnection, Standalone};
use serde_json::{json, Value};

const FIXTURE: &str = "tests/fixtures/create-fan-out.txt";
/// Set to rewrite the fixture from this build instead of comparing with it.
const RECORD: &str = "LYRACORE_RECORD_CREATE_FAN_OUT";
const STAMINA_BUFF: u32 = 5_090_420;
const SLOW: u32 = 5_090_421;
const CHEST_ENTRY: u32 = 5_090_422;
const FAR_X: f32 = 1_000.0;

/// What each World Session receives from one fan-out, as a role sees it.
struct Scene {
    shard: Standalone,
    sessions: Vec<(&'static str, ReducerConnection)>,
    record: String,
}

impl Scene {
    fn enter(&mut self, role: &'static str, guid: u64) {
        let mut connection = self
            .shard
            .connect_reducers(&["SELECT * FROM game_native_packet"]);
        connection.call("native_world_open", json!([42])).unwrap();
        connection
            .call("debug_native_enter_world", json!([guid]))
            .unwrap();
        self.sessions.push((role, connection));
    }

    fn step(&mut self, name: &str, reducer: &str, args: Value) {
        let (_, driver) = self.sessions.last_mut().unwrap();
        let rows = driver
            .call(reducer, args)
            .unwrap_or_else(|error| panic!("{name}: {reducer} failed: {error}"));
        let mut packets: Vec<&NativePacket> = rows.packets().iter().collect();
        packets.sort_by_key(|packet| packet.id);
        writeln!(self.record, "# {name}").unwrap();
        for (role, session) in &self.sessions {
            let connection = session.connection_id();
            for packet in &packets {
                let audience = match packet.audience {
                    NativeAudience::Connection(to) if to == connection => "to".to_owned(),
                    NativeAudience::Grant(to) if to.connection == connection => {
                        format!("grant {}:{:x}", to.layer, to.entity_guid)
                    }
                    NativeAudience::Revoke(to) if to.connection == connection => {
                        format!("revoke {}:{:x}", to.layer, to.entity_guid)
                    }
                    _ => continue,
                };
                writeln!(self.record, "{role} {audience} {}", wire(packet)).unwrap();
            }
        }
        for packet in &packets {
            if let NativeAudience::Aoi {
                layer,
                entity_guid,
                exclude_connection,
            } = packet.audience
            {
                let except = self
                    .sessions
                    .iter()
                    .find(|(_, session)| Some(session.connection_id()) == exclude_connection)
                    .map_or("-", |(role, _)| role);
                writeln!(
                    self.record,
                    "aoi {layer}:{entity_guid:x} except {except} {}",
                    wire(packet)
                )
                .unwrap();
            }
        }
        for (_, session) in &mut self.sessions {
            let _ = session.wait_for_packets(Duration::from_millis(10));
        }
    }

    /// Moves a unit beyond every viewer's keep and back; the return is one fan-out of CREATEs.
    fn leave_and_return(&mut self, name: &str, guid: u64) {
        let (x, y) = position(&self.shard, guid);
        self.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET x = {FAR_X} WHERE guid = {guid}"
        ));
        self.shard.assert_call("debug_regrid", &[]);
        self.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET x = {x}, y = {y} WHERE guid = {guid}"
        ));
        self.step(name, "debug_regrid", json!([]));
    }
}

fn wire(packet: &NativePacket) -> String {
    let opcode = packet
        .opcode
        .map_or("-".to_owned(), |op| format!("{op:04x}"));
    let body: String = packet
        .body
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{opcode} {body}")
}

fn position(shard: &Standalone, guid: u64) -> (String, String) {
    let row = &shard.query_rows(&format!(
        "SELECT x, y FROM game_world_entity WHERE guid = {guid}"
    ))[0];
    (row["x"].clone(), row["y"].clone())
}

fn character(shard: &Standalone, name: &str, race: u8, class: u8, x: i32) -> u64 {
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    let account_name = name.to_uppercase();
    shard.assert_call(
        "provision_account",
        &[&format!("\"{account_name}\""), &credentials, &credentials],
    );
    let account = shard.query_rows(&format!(
        "SELECT id FROM game_account WHERE username = '{account_name}'"
    ))[0]["id"]
        .clone();
    let (race, class) = (race.to_string(), class.to_string());
    shard.assert_call(
        "create_character",
        &[
            &account,
            &format!("\"{name}\""),
            &race,
            &class,
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    let guid: u64 = shard.query_rows(&format!(
        "SELECT guid FROM game_character WHERE name = '{name}'"
    ))[0]["guid"]
        .parse()
        .unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = 0, x = {x}, y = 0, z = 0 WHERE guid = {guid}"
    ));
    guid
}

fn spawned(shard: &Standalone, entry: u32) -> u64 {
    shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {entry} AND x < 100 AND x > -100"
    ))[0]["guid"]
        .parse()
        .unwrap()
}

fn self_aura(shard: &Standalone, spell_id: u32, kind: u8, points: i32, parameter: i32) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &"Fan-out fixture"),
            ("school_mask", &1),
            ("duration_ms", &600_000),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &(spell_id * 4)),
            ("spell_id", &spell_id),
            ("kind", &kind),
            ("base_points", &points),
            ("target", &lyracore_shared::spell::taxonomy::T_SELF),
            ("p_0", &parameter),
            ("p_0_kind", &1),
        ],
    );
}

fn has_row(shard: &Standalone, query: &str) -> bool {
    !shard.query_rows(query).is_empty()
}

/// Every viewer of a fanned-out subject receives the same packets, in the same order, as the
/// fixture recorded; viewers differ in party membership, Loot Tag, pet ownership and freshness.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn each_viewer_of_a_fan_out_receives_the_recorded_packets() {
    use lyracore_shared::spell::taxonomy::{A_MOD_SPEED, A_MOD_STAT, SPEED_MOVE, STAT_STA};

    let mut shard = Standalone::start("create-fan-out");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    self_aura(&shard, STAMINA_BUFF, A_MOD_STAT, 10, STAT_STA.into());
    self_aura(&shard, SLOW, A_MOD_SPEED, -30, SPEED_MOVE.into());
    let hunter = character(&shard, "Hunter", 3, 3, 0);
    let tagger = character(&shard, "Tagger", 1, 1, 3);
    let stranger = character(&shard, "Stranger", 1, 1, 6);
    let witness = character(&shard, "Witness", 1, 1, -3);
    let mut scene = Scene {
        shard,
        sessions: Vec::new(),
        record: String::new(),
    };
    scene.enter("hunter", hunter);
    scene.enter("tagger", tagger);
    scene.enter("stranger", stranger);
    scene.enter("witness", witness);
    let shard = &scene.shard;
    let (hunter_id, tagger_id) = (hunter.to_string(), tagger.to_string());
    shard.assert_call("debug_set_level", &[&hunter_id, "60"]);
    for spell in [STAMINA_BUFF, SLOW] {
        shard.assert_call("debug_force_cast", &[&hunter_id, &spell.to_string()]);
    }
    let actor = lyracore_test_support::actor;
    shard.assert_call(
        "realm_group_op",
        &["0", &actor(hunter), &tagger_id, "0", "0", "0"],
    );
    shard.assert_call("realm_group_op", &["1", &actor(tagger), "0", "0", "0", "0"]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&hunter_id, &TEST_TAME_BOAR_ENTRY.to_string(), "5"],
    );
    let boar = spawned(shard, TEST_TAME_BOAR_ENTRY);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET money_min = 7, money_max = 7 WHERE entry = {TEST_WOLF_ENTRY}"
    ));

    scene.step(
        "a wolf spawns",
        "debug_spawn_at_feet",
        json!([hunter, TEST_WOLF_ENTRY, 8.0]),
    );
    scene.step(
        "the hunter tames a pet",
        "debug_force_cast_at",
        json!([hunter, TEST_TAME_BEAST_SPELL, boar]),
    );
    let shard = &scene.shard;
    let pet: u64 = shard.query_rows(&format!(
        "SELECT live_pet_guid FROM game_hunter_pet_protocol WHERE owner_guid = {hunter}"
    ))[0]["live_pet_guid"]
        .parse()
        .unwrap();
    let wolf = spawned(shard, TEST_WOLF_ENTRY);
    let wolf_id = wolf.to_string();
    shard.assert_call("debug_apply_damage", &[&wolf_id, "1", &tagger_id]);
    shard.assert_call("debug_engage", &[&wolf_id, &tagger_id]);
    shard.assert_call("debug_creature_path", &[&wolf_id, "20", "4", "0", "false"]);
    // At a maximum of 100 the percent a stranger sees equals the health the party sees.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET max_health = 250 WHERE guid = {pet}"
    ));
    shard.assert_call("debug_set_health", &[&pet.to_string(), "90"]);
    assert!(has_row(
        shard,
        &format!("SELECT * FROM game_aura WHERE target_guid = {hunter} AND spell_id = {SLOW}")
    ));
    assert!(has_row(
        shard,
        &format!("SELECT * FROM game_group_member WHERE character_guid = {tagger}")
    ));
    assert!(has_row(
        shard,
        &format!("SELECT * FROM game_creature_quest_tap WHERE creature_guid = {wolf}")
    ));
    assert!(has_row(
        shard,
        &format!("SELECT * FROM game_melee_attack WHERE attacker_guid = {wolf}")
    ));
    assert!(has_row(
        shard,
        &format!("SELECT * FROM game_creature_spline WHERE guid = {wolf}")
    ));

    scene.leave_and_return("the tagged wolf returns", wolf);
    scene.leave_and_return("the pet returns", pet);
    scene.leave_and_return("the hunter returns", hunter);
    scene.step(
        "a chest spawns",
        "debug_spawn_gameobject",
        json!([CHEST_ENTRY, 3, 10, 0, 0, 2.0, 2.0, 0.0, 0, 0, 0, 0]),
    );
    scene
        .shard
        .assert_call("debug_set_health", &[&stranger.to_string(), "0"]);
    scene.step(
        "the stranger releases a corpse",
        "debug_repop",
        json!([stranger]),
    );
    scene
        .shard
        .assert_call("debug_kill_creature", &[&tagger_id, &wolf_id]);
    scene.leave_and_return("the tagged wolf corpse returns", wolf);

    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURE);
    if std::env::var_os(RECORD).is_some() {
        std::fs::write(&path, &scene.record).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap();
    for (line, (got, want)) in scene.record.lines().zip(expected.lines()).enumerate() {
        assert_eq!(got, want, "{FIXTURE} line {}", line + 1);
    }
    assert_eq!(
        scene.record.lines().count(),
        expected.lines().count(),
        "{FIXTURE} line count"
    );
}
