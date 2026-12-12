mod support;

use lyracore_shared::group::{event_kind, realm_op};
use serde_json::json;
use support::Standalone;

const HUMAN: u8 = 1;
const ORC: u8 = 2;
const WARRIOR: u8 = 1;
const STONE_AT: (f32, f32, f32) = (-8949.95, -132.493, 83.5312);

fn start(name: &str) -> Standalone {
    let mut realm = Standalone::start(name);
    realm.publish_module();
    realm.assert_call("claim_operator", &[]);
    realm.assert_call("install_guid_range", &["0"]);
    realm.clear_schedule("game_event_reaper_schedule");
    realm
}

fn stage(realm: &Standalone, guid: u64, race: u8) {
    let (x, y, z) = STONE_AT;
    realm.assert_call(
        "debug_stage_meeting_stone_character",
        &[
            &guid.to_string(),
            &guid.to_string(),
            &race.to_string(),
            &WARRIOR.to_string(),
            "18",
            "0",
            &x.to_string(),
            &y.to_string(),
            &z.to_string(),
        ],
    );
}

fn session(guid: u64) -> String {
    json!({
        "guid": guid,
        "ownership": { "some": { "account_id": guid, "generation": 1, "request_nonce": guid } },
    })
    .to_string()
}

fn realm_group_op(realm: &Standalone, op: u8, actor_guid: u64, target_guid: u64) {
    realm.assert_call(
        "realm_group_op",
        &[
            &op.to_string(),
            &session(actor_guid),
            &target_guid.to_string(),
            "0",
            "0",
            "0",
        ],
    );
}

fn package_invite_and_accept(realm: &Standalone, leader: u64, joiner: u64) {
    realm.assert_call("gw_group_invite", &[&session(leader), &joiner.to_string()]);
    realm.assert_call("gw_accept_group_invite", &[&session(joiner)]);
}

fn group_of(realm: &Standalone, guid: u64) -> u64 {
    realm.query_rows(&format!(
        "SELECT group_id FROM game_group_member WHERE character_guid = {guid}"
    ))[0]["group_id"]
        .parse()
        .unwrap()
}

fn roster_revision(realm: &Standalone, group_id: u64) -> Option<(u64, bool)> {
    realm
        .query_rows(&format!(
            "SELECT revision, active FROM game_group_roster_revision WHERE group_id = {group_id}"
        ))
        .first()
        .map(|row| (row["revision"].parse().unwrap(), row["active"] == "true"))
}

fn rosters_heard(realm: &Standalone, guid: u64) -> usize {
    realm
        .query_rows(&format!(
            "SELECT id FROM game_group_event WHERE recipient_guid = {guid} AND kind = {}",
            event_kind::LIST
        ))
        .len()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_package_acceptance_forms_a_party_at_the_first_roster_revision_like_a_realm_acceptance() {
    let realm = start("group-roster-package-accept");
    const REALM_LEADER: u64 = 509_7100;
    const REALM_JOINER: u64 = 509_7101;
    const PACKAGE_LEADER: u64 = 509_7102;
    const PACKAGE_JOINER: u64 = 509_7103;
    for guid in [REALM_LEADER, REALM_JOINER, PACKAGE_LEADER, PACKAGE_JOINER] {
        stage(&realm, guid, HUMAN);
    }

    realm_group_op(&realm, realm_op::INVITE, REALM_LEADER, REALM_JOINER);
    realm_group_op(&realm, realm_op::ACCEPT, REALM_JOINER, 0);
    package_invite_and_accept(&realm, PACKAGE_LEADER, PACKAGE_JOINER);

    let realm_party = group_of(&realm, REALM_JOINER);
    let package_party = group_of(&realm, PACKAGE_JOINER);
    assert_eq!(group_of(&realm, PACKAGE_LEADER), package_party);
    assert_eq!(roster_revision(&realm, realm_party), Some((1, true)));
    assert_eq!(roster_revision(&realm, package_party), Some((1, true)));
    assert_eq!(rosters_heard(&realm, PACKAGE_LEADER), 1);
    assert_eq!(rosters_heard(&realm, PACKAGE_JOINER), 1);
}

fn party_of_three(realm: &Standalone, leader: u64, joiners: [u64; 2]) -> u64 {
    for guid in std::iter::once(leader).chain(joiners) {
        stage(realm, guid, HUMAN);
    }
    for joiner in joiners {
        realm_group_op(realm, realm_op::INVITE, leader, joiner);
        realm_group_op(realm, realm_op::ACCEPT, joiner, 0);
    }
    let party = group_of(realm, leader);
    assert_eq!(roster_revision(realm, party), Some((2, true)));
    party
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_package_departure_advances_the_roster_revision_of_the_surviving_party() {
    let realm = start("group-roster-package-leave");
    const LEADER: u64 = 509_7110;
    const LEAVER: u64 = 509_7111;
    let party = party_of_three(&realm, LEADER, [LEAVER, 509_7112]);

    realm.assert_call("gw_group_leave", &[&session(LEAVER)]);

    assert_eq!(roster_revision(&realm, party), Some((3, true)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn deleting_a_member_advances_the_roster_revision_of_the_surviving_party() {
    let realm = start("group-roster-character-deleted");
    const LEADER: u64 = 509_7130;
    const DELETED: u64 = 509_7131;
    let party = party_of_three(&realm, LEADER, [DELETED, 509_7132]);

    realm.assert_call("debug_delete_character", &[&DELETED.to_string()]);

    assert_eq!(roster_revision(&realm, party), Some((3, true)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cross_faction_acceptance_through_the_package_path_is_refused() {
    let realm = start("group-roster-package-faction");
    const ALLIANCE_LEADER: u64 = 509_7120;
    const HORDE_JOINER: u64 = 509_7121;
    stage(&realm, ALLIANCE_LEADER, HUMAN);
    stage(&realm, HORDE_JOINER, ORC);
    realm_group_op(&realm, realm_op::INVITE, ALLIANCE_LEADER, HORDE_JOINER);
    let invitation = realm.query_rows("SELECT * FROM game_group_invite");
    assert_eq!(invitation.len(), 1);

    let output = realm.call("gw_accept_group_invite", &[&session(HORDE_JOINER)]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    assert!(!output.status.success(), "acceptance committed: {text}");
    assert!(text.contains("group:wrong_faction"), "{text}");
    assert_eq!(
        realm.query_rows("SELECT * FROM game_group_invite"),
        invitation
    );
    assert!(realm
        .query_rows("SELECT * FROM game_group_member")
        .is_empty());
    assert!(realm
        .query_rows("SELECT * FROM game_group_roster_revision")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_solo_invitation_reserves_both_players_until_answered() {
    let realm = start("group-solo-invitation");
    let [leader, guest, other] = [509_7140, 509_7141, 509_7142];
    for guid in [leader, guest, other] {
        stage(&realm, guid, HUMAN);
    }
    realm.assert_call("gw_group_invite", &[&session(leader), &guest.to_string()]);
    let pending = || realm.query_rows("SELECT * FROM game_group_invite");
    let original = pending();
    assert_eq!(original.len(), 1);
    for player in [leader, guest] {
        support::refused(
            &realm,
            "gw_group_invite",
            &[&session(other), &player.to_string()],
            "group:already_in_group",
        );
        support::refused(
            &realm,
            "gw_group_invite",
            &[&session(player), &other.to_string()],
            "group:action_suppressed",
        );
    }
    assert_eq!(pending(), original);
    realm.assert_call("gw_group_decline", &[&session(guest)]);
    package_invite_and_accept(&realm, leader, other);
    assert_eq!(group_of(&realm, leader), group_of(&realm, other));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn outstanding_invites_follow_the_party_when_leadership_changes() {
    let realm = start("group-invitation-leader");
    let [leader, successor, member, first, second] =
        [509_7150, 509_7151, 509_7152, 509_7153, 509_7154];
    let party = party_of_three(&realm, leader, [successor, member]);
    for guest in [first, second] {
        stage(&realm, guest, HUMAN);
        realm.assert_call("gw_group_invite", &[&session(leader), &guest.to_string()]);
    }
    realm_group_op(&realm, realm_op::SET_LEADER, leader, successor);
    let revision = roster_revision(&realm, party);
    support::refused(
        &realm,
        "gw_group_uninvite",
        &[&session(leader), &first.to_string()],
        "group:not_leader",
    );
    realm.assert_call(
        "gw_group_uninvite",
        &[&session(successor), &first.to_string()],
    );
    support::refused(
        &realm,
        "gw_accept_group_invite",
        &[&session(first)],
        "group:no_pending_invite",
    );
    realm.assert_call("gw_group_decline", &[&session(second)]);
    let declines = realm.query_rows(&format!(
        "SELECT recipient_guid, other_guid FROM game_group_event WHERE kind = {}",
        event_kind::DECLINE
    ));
    assert_eq!(declines.len(), 1);
    assert_eq!(declines[0]["recipient_guid"], successor.to_string());
    assert_eq!(declines[0]["other_guid"], second.to_string());
    assert!(realm
        .query_rows("SELECT * FROM game_group_invite")
        .is_empty());
    assert_eq!(roster_revision(&realm, party), revision);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_ignore_blocks_the_invite_before_membership_is_disclosed() {
    let realm = start("group-ignore");
    let [leader, guest, other] = [509_7160, 509_7161, 509_7162];
    for guid in [leader, guest, other] {
        stage(&realm, guid, HUMAN);
    }
    realm.assert_call("gw_add_ignore", &[&session(guest), &leader.to_string()]);
    let blocked = || {
        support::refused(
            &realm,
            "gw_group_invite",
            &[&session(leader), &guest.to_string()],
            "group:ignoring_you",
        );
    };
    blocked();
    assert!(realm
        .query_rows("SELECT id FROM game_group_invite")
        .is_empty());
    assert!(realm
        .query_rows("SELECT id FROM game_group_event")
        .is_empty());
    package_invite_and_accept(&realm, other, guest);
    blocked();
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn accepting_after_the_last_slot_fills_consumes_only_the_invite() {
    let realm = start("group-last-slot");
    let [leader, second, third, fourth, winner, late] =
        [509_7170, 509_7171, 509_7172, 509_7173, 509_7174, 509_7175];
    for guid in [leader, second, third, fourth, winner, late] {
        stage(&realm, guid, HUMAN);
    }
    for guid in [second, third, fourth] {
        package_invite_and_accept(&realm, leader, guid);
    }
    for guid in [winner, late] {
        realm.assert_call("gw_group_invite", &[&session(leader), &guid.to_string()]);
    }
    realm.assert_call("gw_accept_group_invite", &[&session(winner)]);
    let party = group_of(&realm, leader);
    let revision = roster_revision(&realm, party);
    realm.assert_call("gw_accept_group_invite", &[&session(late)]);
    assert_eq!(roster_revision(&realm, party), revision);
    assert_eq!(
        realm.query_rows("SELECT id FROM game_group_member").len(),
        5
    );
    assert_eq!(
        realm
            .query_rows(&format!(
                "SELECT id FROM game_group_event WHERE recipient_guid = {late} AND kind = {}",
                event_kind::ACCEPT_FULL
            ))
            .len(),
        1
    );
    realm.assert_call("gw_group_leave", &[&session(winner)]);
    support::refused(
        &realm,
        "gw_accept_group_invite",
        &[&session(late)],
        "group:no_pending_invite",
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_leader_sees_the_initial_roster_then_members_in_join_order() {
    let realm = start("group-join-order");
    let [leader, second, third] = [509_7182, 509_7181, 509_7180];
    for guid in [leader, second, third] {
        stage(&realm, guid, HUMAN);
    }
    package_invite_and_accept(&realm, leader, second);
    package_invite_and_accept(&realm, leader, third);
    realm.assert_call("gw_group_leave", &[&session(second)]);
    package_invite_and_accept(&realm, leader, second);
    let mut rows = realm.query_rows(&format!(
        "SELECT id, payload FROM game_group_event WHERE recipient_guid = {leader} AND (kind = {} OR kind = {})",
        event_kind::INITIAL_ROSTER, event_kind::LIST
    ));
    rows.sort_by_key(|row| row["id"].parse::<u64>().unwrap());
    let seen: Vec<Vec<_>> = rows
        .iter()
        .map(|row| {
            lyracore_shared::group::RosterPayload::decode(&row["payload"])
                .unwrap()
                .members
                .into_iter()
                .map(|member| member.guid)
                .collect()
        })
        .collect();
    assert_eq!(
        seen,
        [
            vec![leader],
            vec![leader, second],
            vec![leader, second, third],
            vec![leader, third],
            vec![leader, third, second],
        ]
    );
}
