// Tutorial hints, action bar toggles and inactive factions against vmangos d9173eca
// HandleTutorialFlagOpcode, HandleTutorialClearOpcode, HandleTutorialResetOpcode,
// HandleSetActionBarTogglesOpcode and ReputationMgr::SetInactive.
mod support;

use serde_json::json;
use support::{number, ReducerConnection, Standalone};

const CMSG_PING: u32 = 0x01DC;
const CMSG_TUTORIAL_FLAG: u32 = 0x00FE;
const CMSG_TUTORIAL_CLEAR: u32 = 0x00FF;
const CMSG_TUTORIAL_RESET: u32 = 0x0100;
const CMSG_SET_ACTIONBAR_TOGGLES: u32 = 0x02BF;
const CMSG_SET_FACTION_INACTIVE: u32 = 0x0317;
const SMSG_TUTORIAL_FLAGS: u16 = 0x00FD;
const SMSG_INITIALIZE_FACTIONS: u16 = 0x0122;
const FIXTURE_FACTION: u32 = 50_900;
const FIXTURE_REPUTATION_INDEX: usize = 60;
// vmangos ReputationMgr.h FactionFlags.
const VISIBLE: u8 = 0x01;
const HIDDEN: u8 = 0x04;
const INACTIVE: u8 = 0x20;

fn realm(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard
}

fn account(shard: &Standalone, name: &str) -> String {
    let username = name.to_uppercase();
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &[&format!("\"{username}\""), &credentials, &credentials],
    );
    shard.query_rows(&format!(
        "SELECT id FROM game_account WHERE username = '{username}'"
    ))[0]["id"]
        .clone()
}

fn create(shard: &Standalone, account: &str, name: &str) -> u64 {
    shard.assert_call(
        "create_character",
        &[
            account,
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
    number(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_character WHERE name = '{name}'"
        ))[0],
        "guid",
    )
}

/// Enters the world on a new connection, which replaces the Account's earlier World Session, and
/// returns the connection with the packets the login sent.
fn login(shard: &Standalone, guid: u64) -> (ReducerConnection, Vec<(u16, Vec<u8>)>) {
    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
    let packets = delivered(&mut connection);
    (connection, packets)
}

fn delivered(connection: &mut ReducerConnection) -> Vec<(u16, Vec<u8>)> {
    connection
        .drain_packets()
        .into_iter()
        .filter_map(|packet| packet.opcode.map(|opcode| (opcode, packet.body)))
        .collect()
}

fn request(connection: &mut ReducerConnection, opcode: u32, body: Vec<u8>) {
    connection
        .call("native_world_receive", json!([CMSG_PING, vec![0u8; 8]]))
        .unwrap();
    connection.drain_packets();
    connection
        .call("native_world_receive", json!([opcode, body]))
        .unwrap();
}

/// The eight tutorial words of the login's SMSG_TUTORIAL_FLAGS.
fn tutorials(packets: &[(u16, Vec<u8>)]) -> [u32; 8] {
    let (_, body) = packets
        .iter()
        .find(|(opcode, _)| *opcode == SMSG_TUTORIAL_FLAGS)
        .expect("login sends the tutorial flags");
    assert_eq!(body.len(), 32);
    let mut words = [0; 8];
    for (word, bytes) in words.iter_mut().zip(body.chunks_exact(4)) {
        *word = u32::from_le_bytes(bytes.try_into().unwrap());
    }
    words
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dismissed_tutorial_stays_dismissed_for_every_character_of_the_account() {
    let shard = realm("preferences-tutorial");
    let account = account(&shard, "Reader");
    let first = create(&shard, &account, "First");
    let second = create(&shard, &account, "Second");

    let (mut connection, packets) = login(&shard, first);
    assert_eq!(
        tutorials(&packets),
        [0; 8],
        "a new Account has dismissed nothing"
    );

    request(
        &mut connection,
        CMSG_TUTORIAL_FLAG,
        0u32.to_le_bytes().to_vec(),
    );
    request(
        &mut connection,
        CMSG_TUTORIAL_FLAG,
        33u32.to_le_bytes().to_vec(),
    );
    // A hint past the eighth word is ignored, as vmangos ignores it.
    request(
        &mut connection,
        CMSG_TUTORIAL_FLAG,
        256u32.to_le_bytes().to_vec(),
    );
    let expected = [1, 2, 0, 0, 0, 0, 0, 0];

    let (_, packets) = login(&shard, second);
    assert_eq!(
        tutorials(&packets),
        expected,
        "the Account's other Character"
    );
    let (_, packets) = login(&shard, first);
    assert_eq!(
        tutorials(&packets),
        expected,
        "the same Character at its next login"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn clearing_and_resetting_the_tutorials_mark_every_hint_seen_or_unseen() {
    let shard = realm("preferences-tutorial-clear");
    let account = account(&shard, "Reader");
    let guid = create(&shard, &account, "Reader");

    let (mut connection, _) = login(&shard, guid);
    request(&mut connection, CMSG_TUTORIAL_CLEAR, Vec::new());
    let (mut connection, packets) = login(&shard, guid);
    assert_eq!(tutorials(&packets), [u32::MAX; 8]);

    request(&mut connection, CMSG_TUTORIAL_RESET, Vec::new());
    let (_, packets) = login(&shard, guid);
    assert_eq!(tutorials(&packets), [0; 8]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_action_bar_toggles_are_kept_for_the_character() {
    let shard = realm("preferences-action-bars");
    let account = account(&shard, "Reader");
    let guid = create(&shard, &account, "Reader");
    let bars = |shard: &Standalone| {
        shard
            .query_rows(&format!(
                "SELECT action_bars FROM game_character_client_state WHERE character_guid = {guid}"
            ))
            .into_iter()
            .map(|row| row["action_bars"].clone())
            .collect::<Vec<_>>()
    };
    let (mut connection, _) = login(&shard, guid);
    assert!(bars(&shard).is_empty());

    request(&mut connection, CMSG_SET_ACTIONBAR_TOGGLES, vec![5]);
    assert_eq!(bars(&shard), ["5"]);
    let (mut connection, _) = login(&shard, guid);
    assert_eq!(bars(&shard), ["5"], "the toggles survive a login");

    request(&mut connection, CMSG_SET_ACTIONBAR_TOGGLES, vec![0]);
    assert!(bars(&shard).is_empty(), "no toggle keeps no row");
}

/// The flag byte of the fixture faction in the login's SMSG_INITIALIZE_FACTIONS: a u32 count, then
/// a u8 flag and an i32 standing for each reputation slot.
fn faction_flags(packets: &[(u16, Vec<u8>)]) -> u8 {
    let (_, factions) = packets
        .iter()
        .find(|(opcode, _)| *opcode == SMSG_INITIALIZE_FACTIONS)
        .expect("login sends the faction list");
    factions[4 + FIXTURE_REPUTATION_INDEX * 5]
}

fn set_inactive(connection: &mut ReducerConnection, inactive: bool) {
    let mut body = (FIXTURE_REPUTATION_INDEX as u32).to_le_bytes().to_vec();
    body.push(u8::from(inactive));
    request(connection, CMSG_SET_FACTION_INACTIVE, body);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_faction_marked_inactive_stays_inactive_at_the_next_login_and_a_hidden_one_cannot_be() {
    let shard = realm("preferences-inactive");
    let account = account(&shard, "Reader");
    let guid = create(&shard, &account, "Reader");
    // No default flags, so the faction is visible only once the Character has a row for it.
    shard.assert_sql(&format!(
        "UPDATE game_faction SET reputation_flags_1 = 0, reputation_flags_2 = 0, \
         reputation_flags_3 = 0, reputation_flags_4 = 0 WHERE faction_id = {FIXTURE_FACTION}"
    ));
    let (mut connection, packets) = login(&shard, guid);
    assert_eq!(faction_flags(&packets) & (VISIBLE | INACTIVE), 0);

    // vmangos refuses a faction the Character cannot see.
    set_inactive(&mut connection, true);
    let (mut connection, packets) = login(&shard, guid);
    assert_eq!(faction_flags(&packets) & INACTIVE, 0);

    shard.assert_call(
        "debug_grant_reputation",
        &[&guid.to_string(), &FIXTURE_FACTION.to_string(), "500"],
    );
    set_inactive(&mut connection, true);
    let (mut connection, packets) = login(&shard, guid);
    assert_eq!(
        faction_flags(&packets) & (VISIBLE | INACTIVE),
        VISIBLE | INACTIVE
    );

    set_inactive(&mut connection, false);
    let (_, packets) = login(&shard, guid);
    assert_eq!(faction_flags(&packets) & (VISIBLE | INACTIVE), VISIBLE);

    // A hidden faction cannot be inactive, and a mark made before it hid is not sent.
    let (mut connection, _) = login(&shard, guid);
    set_inactive(&mut connection, true);
    shard.assert_sql(&format!(
        "UPDATE game_faction SET reputation_flags_1 = {HIDDEN}, reputation_flags_2 = {HIDDEN}, \
         reputation_flags_3 = {HIDDEN}, reputation_flags_4 = {HIDDEN} WHERE faction_id = {FIXTURE_FACTION}"
    ));
    let (_, packets) = login(&shard, guid);
    assert_eq!(faction_flags(&packets) & (HIDDEN | INACTIVE), HIDDEN);
}

// vmangos d9173eca WorldSession::Update and SetAccountData keep the last Character
// for updates after logout until the client asks for its Character list.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn late_account_data_updates_end_at_character_enumeration() {
    use lyracore_protocol::codec;
    const SMSG_LOGOUT_COMPLETE: u16 = 0x004D;

    fn update(connection: &mut ReducerConnection, section: u32, text: &[u8]) {
        let (_, body) = codec::build_account_data(section, text).unwrap();
        request(connection, codec::CMSG_UPDATE_ACCOUNT_DATA_OPCODE, body);
    }

    fn check(connection: &mut ReducerConnection, section: u32, text: &[u8]) {
        request(
            connection,
            codec::CMSG_REQUEST_ACCOUNT_DATA_OPCODE,
            section.to_le_bytes().to_vec(),
        );
        let expected = codec::build_account_data(section, text).unwrap();
        assert!(
            delivered(connection).contains(&expected),
            "section {section}"
        );
    }

    let shard = realm("preferences-logout");
    let account = account(&shard, "Writer");
    let first = create(&shard, &account, "First");
    let second = create(&shard, &account, "Second");
    let (mut connection, _) = login(&shard, first);
    update(&mut connection, 2, b"old bindings");
    update(&mut connection, 3, b"old bindings");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET player_flags = 32 WHERE guid = {first}"
    ));
    request(
        &mut connection,
        codec::CMSG_LOGOUT_REQUEST_OPCODE,
        Vec::new(),
    );
    assert!(
        delivered(&mut connection)
            .iter()
            .any(|(opcode, _)| *opcode == SMSG_LOGOUT_COMPLETE),
        "logout completed"
    );

    update(&mut connection, 4, b"shared macro");
    update(&mut connection, 5, b"private macro");
    update(&mut connection, 2, b"");
    update(&mut connection, 3, b"");
    request(&mut connection, codec::CMSG_CHAR_ENUM_OPCODE, Vec::new());
    update(&mut connection, 4, b"too late");
    update(&mut connection, 5, b"too late");

    let (mut other, _) = login(&shard, second);
    check(&mut other, 4, b"shared macro");
    check(&mut other, 5, b"");
    let (mut original, _) = login(&shard, first);
    check(&mut original, 4, b"shared macro");
    check(&mut original, 5, b"private macro");
    check(&mut original, 2, b"");
    check(&mut original, 3, b"");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn account_cleardata_erases_only_the_callers_global_and_character_sections() {
    use lyracore_protocol::codec;
    let shard = realm("chat-clear-data");
    let owner = account(&shard, "Writer");
    let first = create(&shard, &owner, "First");
    let second = create(&shard, &owner, "Second");
    let other = create(&shard, &account(&shard, "Reader"), "Third");
    for guid in [other, second, first] {
        let (mut connection, _) = login(&shard, guid);
        for section in [4, 5] {
            let (_, body) = codec::build_account_data(section, b"macro").unwrap();
            request(
                &mut connection,
                codec::CMSG_UPDATE_ACCOUNT_DATA_OPCODE,
                body,
            );
        }
        if guid == first {
            let mut body = 0u32.to_le_bytes().to_vec();
            body.extend(7u32.to_le_bytes());
            body.extend(b".account cleardata Reader\0");
            request(&mut connection, 0x95, body);
            assert!(delivered(&mut connection)
                .iter()
                .any(|(opcode, body)| *opcode == 0x96
                    && body.ends_with(b"Saved account data cleared.\0\0")));
        }
    }
    for guid in [first, second, other] {
        let (mut connection, _) = login(&shard, guid);
        for section in [4u32, 5] {
            request(
                &mut connection,
                codec::CMSG_REQUEST_ACCOUNT_DATA_OPCODE,
                section.to_le_bytes().to_vec(),
            );
            let expected: &[u8] = if guid == other { b"macro" } else { b"" };
            assert!(delivered(&mut connection)
                .contains(&codec::build_account_data(section, expected).unwrap()));
        }
    }
}
