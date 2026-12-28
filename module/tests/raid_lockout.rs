// vmangos d9173eca DungeonMap::PermBindAllPlayers, DungeonResetScheduler::Update,
// Player::SendRaidInfo and DungeonMap::CanEnter.
mod support;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use support::named_test_account as account;

use support::instance::enter_trigger as enter;

use lyracore_package_delta::fixture_ids::{FIXTURE_JERKY, TEST_WOLF_ENTRY};
use lyracore_shared::constants::creature_traits;
use serde_json::json;
use support::{group_op, number, poll_until, refused, NativePacket, ReducerConnection, Standalone};

const BLACKWING_LAIR: u32 = 469;
const TO_BLACKWING_LAIR: u32 = 5_340_003;
const MOLTEN_CORE: u32 = 409;
const DEADMINES: u32 = 36;
const TO_MOLTEN_CORE: u32 = 5_340_001;
const TO_DEADMINES: u32 = 5_340_002;

const INVITE: &str = "0";
const ACCEPT: &str = "1";
const LEAVE: &str = "3";
const UNINVITE: &str = "4";
const RAID_CONVERT: &str = "6";
const SET_LEADER: &str = "7";

const SECOND: i64 = 1_000_000;
/// Thursday 2027-07-01 04:00 UTC. Molten Core resets every seven days at 04:00 UTC, and the Unix
/// epoch began on a Thursday.
const RESET: i64 = (21_000 * 86_400 + 4 * 3_600) * SECOND;

const CMSG_REQUEST_RAID_INFO: u32 = 0x02CD;
const SMSG_RAID_INSTANCE_INFO: u16 = 0x02CC;
const SMSG_RAID_INSTANCE_MESSAGE: u16 = 0x02FA;
const SMSG_TRANSFER_ABORTED: u16 = 0x0040;
const RAID_INSTANCE_WARNING_HOURS: u32 = 1;
const TRANSFER_ABORT_MAX_PLAYERS: u8 = 1;

fn unix_micros() -> i64 {
    let since_epoch = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    since_epoch.as_micros() as i64
}

fn realm(name: &str) -> Standalone {
    setup(Standalone::start(name))
}

fn setup(mut shard: Standalone) -> Standalone {
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("set_gm_level", &["\"Tester\"", "0"]);
    for (map, map_type, player_limit, reset_delay, trigger) in [
        (MOLTEN_CORE, 2u32, 40u32, 7u32, TO_MOLTEN_CORE),
        (DEADMINES, 1, 2, 0, TO_DEADMINES),
        (BLACKWING_LAIR, 2, 40, 7, TO_BLACKWING_LAIR),
    ] {
        support::instance::insert_instance_map(
            &shard,
            map,
            "Fixture",
            map_type,
            player_limit,
            Some(reset_delay),
        );
        support::instance::insert_area_portal(&shard, trigger, 0, map, [10.0, 20.0, 30.0]);
    }
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET traits = {} WHERE entry = {TEST_WOLF_ENTRY}",
        creature_traits::LOCKS_RAID
    ));
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard
}

fn create_character(shard: &Standalone, account: &str, name: &str) -> u64 {
    let guid = support::create_warrior(shard, account, name, "1");
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    guid
}

fn join(shard: &Standalone, inviter: u64, guid: u64) {
    group_op(shard, INVITE, inviter, guid, 0);
    group_op(shard, ACCEPT, guid, 0, 0);
}

fn standing(shard: &Standalone, guid: u64) -> (u32, u64) {
    let entity = shard
        .query_rows(&format!(
            "SELECT map_id, instance_id FROM game_world_entity WHERE guid = {guid}"
        ))
        .remove(0);
    (number(&entity, "map_id"), number(&entity, "instance_id"))
}

fn walk_out(shard: &Standalone, guid: u64) {
    shard.assert_call(
        "debug_teleport",
        &[&guid.to_string(), "0", "0", "0", "0", "0"],
    );
}

/// Kills a lockout boss at the feet of `killer`.
fn kill_boss(shard: &Standalone, killer: u64) {
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&killer.to_string(), &TEST_WOLF_ENTRY.to_string(), "2"],
    );
    let (map, run) = standing(shard, killer);
    let boss: u64 = number(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} \
             AND map_id = {map} AND instance_id = {run}"
        ))[0],
        "guid",
    );
    shard.assert_call(
        "debug_kill_creature",
        &[&killer.to_string(), &boss.to_string()],
    );
}

fn lockouts(shard: &Standalone) -> Vec<(u64, u32, u64, i64)> {
    let mut rows: Vec<_> = shard
        .query_rows(
            "SELECT character_guid, map_id, instance_id, reset_at_micros FROM game_raid_lockout",
        )
        .iter()
        .map(|row| {
            (
                number(row, "character_guid"),
                number(row, "map_id"),
                number(row, "instance_id"),
                number(row, "reset_at_micros"),
            )
        })
        .collect();
    rows.sort_unstable();
    rows
}

fn session(shard: &Standalone, guid: u64) -> ReducerConnection {
    let mut wire = support::enter_test_character(shard, guid);
    wire.drain_packets();
    wire
}

fn bodies(packets: &[NativePacket], opcode: u16) -> Vec<Vec<u8>> {
    packets
        .iter()
        .filter(|packet| packet.opcode == Some(opcode))
        .map(|packet| packet.body.clone())
        .collect()
}

fn words(body: &[u8]) -> Vec<u32> {
    body.chunks_exact(4)
        .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_boss_kill_locks_the_raid_inside_to_its_run_until_the_maps_reset() {
    let shard = realm("raid-lockout");
    let raider = create_character(&shard, "1", "Raider");
    let newcomer = create_character(&shard, "1", "Newcomer");
    join(&shard, 1, raider);
    group_op(&shard, RAID_CONVERT, 1, 0, 0);
    shard.assert_call(
        "debug_start_virtual_clock",
        &[&(RESET - 3_601 * SECOND).to_string()],
    );
    enter(&shard, 1, TO_MOLTEN_CORE);
    enter(&shard, raider, TO_MOLTEN_CORE);
    let (_, run) = standing(&shard, 1);
    assert_eq!(standing(&shard, raider), (MOLTEN_CORE, run));

    kill_boss(&shard, raider);

    assert_eq!(
        lockouts(&shard),
        [
            (1, MOLTEN_CORE, run, RESET),
            (raider, MOLTEN_CORE, run, RESET)
        ],
        "everyone inside is locked until Thursday's reset"
    );

    walk_out(&shard, 1);
    group_op(&shard, LEAVE, raider, 0, 0);
    assert!(
        shard
            .query_rows(&format!(
                "SELECT character_guid FROM game_instance_removal WHERE character_guid = {raider}"
            ))
            .is_empty(),
        "a Character locked to the run stays in it outside the Group"
    );

    join(&shard, newcomer, 1);
    group_op(&shard, RAID_CONVERT, newcomer, 0, 0);
    enter(&shard, newcomer, TO_MOLTEN_CORE);
    let (_, groups_run) = standing(&shard, newcomer);
    assert_ne!(groups_run, run, "the new Raid's leader holds no lockout");
    enter(&shard, 1, TO_MOLTEN_CORE);
    assert_eq!(
        standing(&shard, 1),
        (MOLTEN_CORE, run),
        "the lockout takes its holder back to the saved run, not to the Group's run"
    );

    let mut wire = session(&shard, 1);
    let info = wire
        .call(
            "native_world_receive",
            json!([CMSG_REQUEST_RAID_INFO, Vec::<u8>::new()]),
        )
        .unwrap();
    assert_eq!(
        bodies(info.packets(), SMSG_RAID_INSTANCE_INFO)
            .iter()
            .map(|body| words(body))
            .collect::<Vec<_>>(),
        [vec![1, MOLTEN_CORE, 3_601, run as u32]],
        "one lockout: the map, the seconds to its reset and the run"
    );

    let notice = wire.call("debug_advance_roll_batch", json!([20])).unwrap();
    assert_eq!(
        bodies(notice.packets(), SMSG_RAID_INSTANCE_MESSAGE)
            .iter()
            .map(|body| words(body))
            .collect::<Vec<_>>(),
        [vec![RAID_INSTANCE_WARNING_HOURS, MOLTEN_CORE, 3_600]],
        "an hour before the reset the raid inside is warned"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_new_leader_takes_the_group_off_its_saved_run_and_brings_its_own() {
    let shard = realm("raid-lockout-leader");
    let raider = create_character(&shard, "1", "Raider");
    let heir = create_character(&shard, "1", "Heir");
    join(&shard, 1, raider);
    group_op(&shard, RAID_CONVERT, 1, 0, 0);
    enter(&shard, 1, TO_MOLTEN_CORE);
    enter(&shard, raider, TO_MOLTEN_CORE);
    let (_, saved) = standing(&shard, 1);
    kill_boss(&shard, 1);
    join(&shard, 1, heir);
    let group = shard.query_rows("SELECT group_id FROM game_group")[0]["group_id"].clone();
    let owner = |run: u64| {
        let row = shard
            .query_rows(&format!(
                "SELECT party_id, holder_guid FROM game_instance WHERE instance_id = {run}"
            ))
            .remove(0);
        (row["party_id"].clone(), number::<u64>(&row, "holder_guid"))
    };
    assert_eq!(owner(saved), (group.clone(), 0));

    group_op(&shard, SET_LEADER, 1, heir, 0);
    assert_eq!(
        owner(saved),
        ("0".to_owned(), 0),
        "vmangos Group::_setLeader drops the saved run and gives it to no one"
    );
    enter(&shard, heir, TO_MOLTEN_CORE);
    let (_, fresh) = standing(&shard, heir);
    assert_ne!(
        fresh, saved,
        "a leader without a lockout leads into a fresh run"
    );

    group_op(&shard, SET_LEADER, heir, 1, 0);
    assert_eq!(
        owner(saved),
        (group, 0),
        "the new leader's lockout becomes the Group's run"
    );
    assert_eq!(
        owner(fresh),
        ("0".to_owned(), heir),
        "the old leader keeps the run it led, as for a solo run"
    );
}

fn locked(shard: &Standalone) -> Vec<(u64, u64)> {
    lockouts(shard)
        .into_iter()
        .map(|(guid, _, run, _)| (guid, run))
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_summon_into_another_saved_run_lands_a_locked_character_in_its_own_run() {
    let shard = realm("raid-lockout-summon");
    let raider = create_character(&shard, "1", "Raider");
    let summoner = create_character(&shard, "1", "Summoner");
    let ally = create_character(&shard, "1", "Ally");
    join(&shard, 1, raider);
    group_op(&shard, RAID_CONVERT, 1, 0, 0);
    enter(&shard, 1, TO_MOLTEN_CORE);
    enter(&shard, raider, TO_MOLTEN_CORE);
    let (_, own) = standing(&shard, 1);
    kill_boss(&shard, 1);
    walk_out(&shard, 1);

    join(&shard, summoner, ally);
    group_op(&shard, RAID_CONVERT, summoner, 0, 0);
    enter(&shard, summoner, TO_MOLTEN_CORE);
    enter(&shard, ally, TO_MOLTEN_CORE);
    let (_, other) = standing(&shard, summoner);
    assert_ne!(other, own);
    kill_boss(&shard, summoner);
    let before = locked(&shard);

    let offer = |run: u64| {
        shard.assert_call(
            "debug_offer_summon",
            &[
                "1",
                &summoner.to_string(),
                &MOLTEN_CORE.to_string(),
                &run.to_string(),
                "10",
                "20",
                "30",
            ],
        );
    };
    offer(other);
    shard.assert_call("debug_accept_summon", &["1", &summoner.to_string()]);
    assert_eq!(
        standing(&shard, 1),
        (MOLTEN_CORE, own),
        "vmangos MapManager::CreateInstance takes the Character's own permanent bind first"
    );
    assert_eq!(
        locked(&shard),
        before,
        "a lockout stays with its run until the reset; nobody can kill a boss twice a week"
    );

    walk_out(&shard, 1);
    shard.assert_sql(&format!(
        "DELETE FROM game_instance WHERE instance_id = {own}"
    ));
    offer(other);
    refused(
        &shard,
        "debug_accept_summon",
        &["1", &summoner.to_string()],
        "names a run that is gone",
    );
    assert_eq!(
        standing(&shard, 1).0,
        0,
        "a summon to another run is refused"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_that_logs_in_inside_a_saved_run_takes_its_lockout() {
    let shard = realm("raid-lockout-login");
    let raider = create_character(&shard, "1", "Raider");
    join(&shard, 1, raider);
    let removed = create_character(&shard, &account(&shard, "Former"), "Former");
    join(&shard, 1, removed);
    group_op(&shard, RAID_CONVERT, 1, 0, 0);
    enter(&shard, 1, TO_MOLTEN_CORE);
    enter(&shard, raider, TO_MOLTEN_CORE);
    enter(&shard, removed, TO_MOLTEN_CORE);
    shard.assert_call("debug_logout_character", &[&removed.to_string()]);
    group_op(&shard, UNINVITE, 1, removed, 0);
    let (_, run) = standing(&shard, 1);
    shard.assert_call("debug_logout_character", &[&raider.to_string()]);

    kill_boss(&shard, 1);
    assert_eq!(
        locked(&shard),
        [(1, run)],
        "an offline Character is not inside"
    );

    // The same saved coordinates do not give a removed member access to the raid.
    let mut former = session(&shard, removed);
    assert_eq!(standing(&shard, removed), (0, 0));
    assert_eq!(locked(&shard), [(1, run)]);

    // A summon offered before removal no longer grants entry. The refusal
    // must reach the accepting player, even though the offer is consumed.
    shard.assert_call(
        "debug_offer_summon",
        &[
            &removed.to_string(),
            "1",
            &MOLTEN_CORE.to_string(),
            &run.to_string(),
            "10",
            "20",
            "30",
        ],
    );
    let reply = former
        .call("native_world_receive", json!([0x2ac, 1u64.to_le_bytes()]))
        .unwrap();
    assert_eq!(
        bodies(reply.packets(), 0x0286),
        [vec![0, 0, 0, 0, 1, 0, 0, 0]]
    );
    assert!(shard
        .query_rows("SELECT * FROM game_summon_offer")
        .is_empty());
    assert_eq!(standing(&shard, removed), (0, 0));

    let _wire = session(&shard, raider);
    assert_eq!(standing(&shard, raider), (MOLTEN_CORE, run));
    assert_eq!(
        locked(&shard),
        [(1, run), (raider, run)],
        "vmangos DungeonMap::Add binds a Character that logs in inside a saved run"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_raid_reset_frees_the_locked_sends_the_raid_home_and_a_fresh_run_follows() {
    let shard = realm("raid-reset");
    let raider = create_character(&shard, "1", "Raider");
    join(&shard, 1, raider);
    group_op(&shard, RAID_CONVERT, 1, 0, 0);
    shard.assert_call(
        "debug_start_virtual_clock",
        &[&(RESET - 61 * SECOND).to_string()],
    );
    zero_delay_chests(&shard);
    enter(&shard, 1, TO_MOLTEN_CORE);
    enter(&shard, raider, TO_MOLTEN_CORE);
    let (_, run) = standing(&shard, 1);
    claim_chests(&shard, run);
    kill_boss(&shard, 1);
    assert_eq!(lockouts(&shard).len(), 2);

    shard.assert_call("debug_advance_roll_batch", &["20"]);

    assert!(lockouts(&shard).is_empty(), "the reset frees the locked");
    assert!(shard
        .query_rows("SELECT instance_id FROM game_instance_save")
        .is_empty());
    for guid in [1, raider] {
        assert_ne!(
            standing(&shard, guid).0,
            MOLTEN_CORE,
            "{guid} is sent home from the reset run"
        );
    }
    assert!(
        shard
            .query_rows(&format!(
                "SELECT reset_requested FROM game_instance WHERE instance_id = {run}"
            ))
            .iter()
            .all(|row| row["reset_requested"] == "true"),
        "the reset run admits no one until the reaper takes it"
    );

    enter(&shard, 1, TO_MOLTEN_CORE);
    let (map, fresh) = standing(&shard, 1);
    assert_eq!(map, MOLTEN_CORE);
    assert_ne!(fresh, run, "a fresh run follows the reset");
    check_chests(&shard, fresh, false);
}

fn next_reset(shard: &Standalone) -> i64 {
    let rows = shard.query_rows(&format!(
        "SELECT reset_at_micros FROM game_raid_reset_schedule WHERE map_id = {MOLTEN_CORE}"
    ));
    number(&rows[0], "reset_at_micros")
}

/// Saves a raid whose reset then passes, while the stored wait stays as it was.
fn miss_a_reset(shard: &Standalone) -> u64 {
    enter(shard, 1, TO_MOLTEN_CORE);
    let (_, run) = standing(shard, 1);
    kill_boss(shard, 1);
    assert_eq!(
        lockouts(shard),
        [(1, MOLTEN_CORE, run, next_reset(shard))],
        "a boss kill saves the raid until the next reset"
    );
    walk_out(shard, 1);
    let missed = unix_micros() - 3_600 * SECOND;
    shard.assert_call(
        "debug_move_raid_reset",
        &[&MOLTEN_CORE.to_string(), &missed.to_string()],
    );
    run
}

fn assert_the_missed_reset_runs(shard: &Standalone) {
    assert!(
        poll_until(Duration::from_secs(20), || next_reset(shard)
            > unix_micros()),
        "the missed reset runs and the next one is scheduled"
    );
    assert!(lockouts(shard).is_empty(), "the reset frees the locked");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_missed_raid_reset_runs_at_the_start_and_at_the_repair_after_a_publish() {
    // The virtual clock keeps due times, so only the real clock shows a wait that starts over.
    let mut shard = setup(Standalone::start_persistent("raid-reset-restart"));
    let raider = create_character(&shard, "1", "Raider");
    join(&shard, 1, raider);
    group_op(&shard, RAID_CONVERT, 1, 0, 0);
    let run = miss_a_reset(&shard);

    shard.restart_persistent();
    shard.start_shard_again();
    assert_the_missed_reset_runs(&shard);

    shard.assert_call("debug_spawn_player_entity", &["1"]);
    let fresh = miss_a_reset(&shard);
    assert_ne!(fresh, run, "a fresh run follows the reset");

    shard.assert_call("debug_repair_after_publish", &[]);
    assert_the_missed_reset_runs(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_full_run_refuses_entry_with_instance_is_full_except_to_a_gm() {
    let shard = realm("instance-player-limit");
    let first = create_character(&shard, "1", "First");
    let second = create_character(&shard, "1", "Second");
    let late = account(&shard, "Late");
    let third = create_character(&shard, &late, "Third");
    join(&shard, first, second);
    join(&shard, first, third);
    enter(&shard, first, TO_DEADMINES);
    enter(&shard, second, TO_DEADMINES);
    let (_, run) = standing(&shard, first);
    assert_eq!(standing(&shard, second), (DEADMINES, run));

    let mut wire = session(&shard, third);
    let refused = wire
        .call("debug_enter_areatrigger", json!([third, TO_DEADMINES]))
        .unwrap();
    assert_eq!(
        bodies(refused.packets(), SMSG_TRANSFER_ABORTED),
        [vec![TRANSFER_ABORT_MAX_PLAYERS]],
        "the Deadmines admit two players here"
    );
    assert_eq!(standing(&shard, third).0, 0, "the third stays outside");
    assert!(shard
        .query_rows(&format!(
            "SELECT id FROM game_instance_binding WHERE character_guid = {third}"
        ))
        .is_empty());

    shard.assert_call("set_gm_level", &["\"Third\"", "1"]);
    let admitted = wire
        .call("debug_enter_areatrigger", json!([third, TO_DEADMINES]))
        .unwrap();
    assert!(bodies(admitted.packets(), SMSG_TRANSFER_ABORTED).is_empty());
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT instance_id FROM game_instance_binding WHERE character_guid = {third}"
        ))[0]["instance_id"],
        run.to_string(),
        "a GM enters the full run"
    );
}

const BLACKWING_DOORS: [u32; 6] = [176965, 179364, 179365, 179116, 179117, 176966];

fn place_blackwing_objects(shard: &Standalone) {
    shard.assert_call(
        "debug_spawn_gameobject",
        &[
            "177807", "10", "5972", "0", "469", "10", "21", "30", "0", "0", "120", "0",
        ],
    );
    // The template fixture above already places one egg.
    let placements: Vec<_> = (1..30)
        .map(|i| {
            support::world_placement(
                lyracore_package_delta::packed_gameobject_spawn_guid(234786 + i),
                177807,
                BLACKWING_LAIR,
                [10.0, 21.0, 30.0],
                0,
            )
        })
        .collect();
    support::load_placements(shard, "insert", &placements);
    for entry in BLACKWING_DOORS.into_iter().chain([176964]) {
        shard.assert_call(
            "debug_spawn_gameobject",
            &[
                &entry.to_string(),
                "0",
                "0",
                "0",
                "469",
                "10",
                "21",
                "30",
                "0",
                "0",
                "0",
                "0",
            ],
        );
    }
}

fn blackwing_eggs(shard: &Standalone, run: u64) -> Vec<u64> {
    let rows = shard.query_rows(&format!(
            "SELECT guid, despawned FROM game_gameobject WHERE template_entry = 177807 AND instance_id = {run}"
        ));
    rows.iter()
        .filter(|row| row["despawned"] == "false")
        .map(|row| number(row, "guid"))
        .collect()
}

fn blackwing_states(shard: &Standalone, run: u64) -> [u8; 6] {
    let rows = shard.query_rows(&format!(
            "SELECT template_entry, state FROM game_gameobject WHERE map_id = 469 AND instance_id = {run}"
        ));
    BLACKWING_DOORS.map(|entry| {
        let row = rows
            .iter()
            .find(|row| number::<u32>(row, "template_entry") == entry)
            .unwrap();
        number(row, "state")
    })
}

fn blackwing_done(shard: &Standalone, run: u64) -> u8 {
    number(
        &shard.query_rows(&format!(
            "SELECT blackwing_done FROM game_instance WHERE instance_id = {run}"
        ))[0],
        "blackwing_done",
    )
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn blackwing_progress_survives_restart_until_raid_reset() {
    let mut shard = setup(Standalone::start_persistent("blackwing-progress"));
    let raider = create_character(&shard, "1", "Raider");
    join(&shard, 1, raider);
    group_op(&shard, RAID_CONVERT, 1, 0, 0);
    place_blackwing_objects(&shard);
    let start = RESET - 62 * SECOND;
    shard.assert_call("debug_start_virtual_clock", &[&start.to_string()]);

    enter(&shard, 1, TO_BLACKWING_LAIR);
    let (map, run) = standing(&shard, 1);
    assert_eq!(map, BLACKWING_LAIR);
    assert_eq!(blackwing_states(&shard, run), [0; 6]);
    let leader = create_character(&shard, "1", "Leader");
    let ally = create_character(&shard, "1", "Ally");
    join(&shard, leader, ally);
    group_op(&shard, RAID_CONVERT, leader, 0, 0);
    enter(&shard, leader, TO_BLACKWING_LAIR);
    let (_, other) = standing(&shard, leader);
    assert_ne!(other, run);

    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET entry = 12435 WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    // A harmless self aura makes the Explosion casts observable across runs.
    use lyracore_shared::spell::taxonomy::{A_FLAG, T_SELF};
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &20038u32),
            ("name", &"Explosion"),
            ("duration_ms", &30_000),
            ("spell_level", &1),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            (
                "id",
                &lyracore_package_delta::packed_spell_effect_id(20038, 0),
            ),
            ("spell_id", &20038u32),
            ("kind", &A_FLAG),
            ("target", &T_SELF),
            ("p_1", &159),
        ],
    );
    let attempt = blackwing_eggs(&shard, run);
    assert_eq!(attempt.len(), 30);
    let mut wire = shard.connect_reducers(&[]);
    for egg in &attempt[..29] {
        wire.call("debug_use_gameobject", json!([1, egg])).unwrap();
    }
    refused(
        &shard,
        "debug_use_gameobject",
        &["1", &attempt[0].to_string()],
        "no such gameobject",
    );
    assert_eq!(blackwing_eggs(&shard, run).len(), 1);
    shard.assert_call("debug_spawn_corpse_at_feet", &["1", "12435", "2"]);
    let explosions =
        shard.query_rows("SELECT caster_guid, target_guid FROM game_aura WHERE spell_id = 20038");
    assert_eq!(explosions.len(), 1);
    assert_eq!(explosions[0]["caster_guid"], "1");
    assert_eq!(explosions[0]["target_guid"], "1");
    let bosses = shard.query_rows(&format!(
        "SELECT guid, dead FROM game_world_entity WHERE entry = 12435 AND instance_id = {run}"
    ));
    assert_eq!(bosses.len(), 1);
    assert_eq!(bosses[0]["dead"], "false");
    let razorgore = &bosses[0]["guid"];
    assert_eq!(blackwing_done(&shard, run), 0);
    assert_eq!(blackwing_states(&shard, run), [0; 6]);
    let entrance = shard.query_rows(&format!(
        "SELECT state FROM game_gameobject WHERE template_entry = 176964 AND instance_id = {run}"
    ));
    assert_eq!(entrance[0]["state"], "1");
    let retry = blackwing_eggs(&shard, run);
    assert_eq!(retry.len(), 30);
    for egg in retry {
        wire.call("debug_use_gameobject", json!([1, egg])).unwrap();
    }
    drop(wire);
    assert!(blackwing_eggs(&shard, run).is_empty());
    assert_eq!(blackwing_eggs(&shard, other).len(), 30);
    assert_eq!(blackwing_eggs(&shard, 0).len(), 30);
    assert_eq!(blackwing_done(&shard, run), 0);
    assert_eq!(blackwing_states(&shard, run), [0; 6]);
    shard.assert_call("debug_kill_creature", &["1", razorgore]);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT dead FROM game_world_entity WHERE guid = {razorgore}"
        ))[0]["dead"],
        "true"
    );
    assert_eq!(blackwing_done(&shard, run), 1);
    assert_eq!(blackwing_states(&shard, run), [1, 0, 0, 0, 0, 0]);

    // Evict an empty, saved map for one second with an hour left on the run.
    // Only the loaded map consumes the champion's remaining time.
    let deadline = start + 3600 * SECOND;
    shard.insert_row(
        "game_scepter_run",
        &[
            ("instance_id", &run),
            ("champion_guid", &1u64),
            ("state", &1u32),
            ("deadline_micros", &deadline),
        ],
    );
    let scepter = |shard: &Standalone| {
        shard.query_rows(&format!(
            "SELECT champion_guid, state, deadline_micros FROM game_scepter_run WHERE instance_id = {run}"
        ))
    };
    walk_out(&shard, 1);
    shard.assert_call("debug_reap_instance", &[&run.to_string()]);
    assert!(scepter(&shard).is_empty());
    shard.assert_call("debug_advance_roll_batch", &["20"]);
    enter(&shard, 1, TO_BLACKWING_LAIR);
    assert_eq!(standing(&shard, 1), (BLACKWING_LAIR, run));
    assert!(blackwing_eggs(&shard, run).is_empty());
    let restored = scepter(&shard).remove(0);
    assert_eq!(restored["champion_guid"], "1");
    assert_eq!(restored["state"], "1");
    assert_eq!(
        number::<i64>(&restored, "deadline_micros"),
        deadline + SECOND
    );
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT scheduled_id FROM game_instance_action WHERE instance_id = {run}"
            ))
            .len(),
        1
    );

    let mut template = 12435;
    for (entry, mask, expected) in [
        (13020, 3, [1, 1, 0, 0, 0, 0]),
        (12017, 7, [1, 1, 1, 0, 0, 0]),
        (14020, 71, [1, 1, 1, 0, 1, 0]),
        (11583, 199, [1, 1, 1, 0, 1, 1]),
    ] {
        shard.assert_sql(&format!(
            "UPDATE game_creature_template SET entry = {entry} WHERE entry = {template}"
        ));
        template = entry;
        shard.assert_call(
            "debug_spawn_corpse_at_feet",
            &["1", &entry.to_string(), "2"],
        );
        assert_eq!(blackwing_done(&shard, run), mask);
        assert_eq!(blackwing_states(&shard, run), expected);
    }
    assert_eq!(blackwing_states(&shard, 0), [0; 6]);
    assert_eq!(blackwing_states(&shard, other), [0; 6]);
    assert_eq!(blackwing_done(&shard, other), 0);
    walk_out(&shard, 1);

    shard.restart_persistent();
    shard.start_shard_again();
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    enter(&shard, 1, TO_BLACKWING_LAIR);
    assert_eq!(standing(&shard, 1), (BLACKWING_LAIR, run));
    assert_eq!(blackwing_done(&shard, run), 199);
    // The start builds the raid again. Lashlayer's door is gone, both of Chromaggus's doors are
    // open, and Nefarian's door is closed again.
    assert_eq!(blackwing_states(&shard, run), [1, 1, 0, 1, 1, 0]);

    shard.assert_call("debug_advance_roll_batch", &["20"]);
    assert!(shard
        .query_rows("SELECT blackwing_done FROM game_instance WHERE map_id = 469")
        .iter()
        .all(|row| row["blackwing_done"] == "0"));
    enter(&shard, 1, TO_BLACKWING_LAIR);
    let (map, fresh) = standing(&shard, 1);
    assert_eq!(map, BLACKWING_LAIR);
    assert_ne!(fresh, run);
    assert_eq!(blackwing_done(&shard, fresh), 0);
    assert!(shard
        .query_rows(&format!(
            "SELECT instance_id FROM game_scepter_run WHERE instance_id = {fresh}"
        ))
        .is_empty());
    assert_eq!(blackwing_eggs(&shard, fresh).len(), 30);
    assert_eq!(blackwing_states(&shard, fresh), [0; 6]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn molten_core_item_and_button_uses_share_progress_and_summon_once() {
    use lyracore_package_delta::{fixture_ids::FIXTURE_JERKY, packed_spell_effect_id};
    use lyracore_shared::spell::taxonomy::{E_OPEN_LOCK, T_SELF};
    use wow_world_messages::vanilla::{
        ClientMessage, SpellCastTargets, SpellCastTargets_SpellCastTargetFlags as Flags,
        SpellCastTargets_SpellCastTargetFlags_Gameobject as Target, CMSG_USE_ITEM,
    };
    use wow_world_messages::Guid;

    let shard = realm("molten-core-runes");
    let raider = create_character(&shard, "1", "Raider");
    join(&shard, 1, raider);
    group_op(&shard, RAID_CONVERT, 1, 0, 0);
    for entry in [12018, 11663, 11664] {
        shard.insert_row(
            "game_creature_template",
            &[
                ("entry", &entry),
                ("name", &"Majordomo encounter"),
                ("display_id", &720),
                ("level", &1),
                ("health", &60),
                ("faction_template", &14),
                ("creature_type", &1),
                ("scale", &1.0),
                ("base_attack_time_ms", &2000),
            ],
        );
    }
    for (entry, kind) in (176951..=176957).map(|e| (e, "1")).chain([(178187, "6")]) {
        shard.assert_call(
            "debug_spawn_gameobject",
            &[
                &entry.to_string(),
                kind,
                "0",
                "0",
                "409",
                "10",
                "21",
                "30",
                "0",
                "0",
                "0",
                "0",
            ],
        );
    }
    for rune in [176951, 176952] {
        shard.assert_sql(&format!(
            "UPDATE game_gameobject_template SET lock_id = 1459 WHERE entry = {rune}"
        ));
    }
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET entry = 17333, spellid_1 = 21358, spelltrigger_1 = 0, spellcharges_1 = -1, spellcategory_1 = 0 WHERE entry = {FIXTURE_JERKY}"
    ));
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &21358),
            ("name", &"Douse"),
            ("range_yd", &5),
            ("school_mask", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(21358, 0)),
            ("spell_id", &21358),
            ("kind", &E_OPEN_LOCK),
            ("target", &T_SELF),
        ],
    );
    enter(&shard, 1, TO_MOLTEN_CORE);
    let (_, run) = standing(&shard, 1);
    let object = |entry: u32, instance: u64| {
        let query = format!(
            "SELECT guid, state, despawned FROM game_gameobject \
             WHERE template_entry = {entry} AND instance_id = {instance}"
        );
        shard.query_rows(&query).remove(0)
    };
    let count = |entry: u32| {
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE instance_id = {run} AND entry = {entry}"
            ))
            .len()
    };
    let mut wire = session(&shard, 1);
    shard.assert_call("debug_grant_item", &["1", "17333", "1"]);
    let item = || {
        shard.query_rows(
            "SELECT slot FROM game_item_instance WHERE owner_guid = 1 AND entry = 17333",
        )
    };
    let mut template = TEST_WOLF_ENTRY;
    for (rune, entry) in (176951..=176957).zip([12098, 12056, 12264, 11988, 12057, 11982, 12259]) {
        let guid: u64 = number(&object(rune, run), "guid");
        let press = |wire: &mut ReducerConnection| {
            wire.call(
                "native_world_receive",
                json!([0x0b1u32, guid.to_le_bytes()]),
            )
            .unwrap();
        };
        press(&mut wire);
        assert_eq!(object(rune, run)["state"], "0");
        assert_eq!(count(12018), 0);
        shard.assert_sql(&format!(
            "UPDATE game_creature_template SET entry = {entry} WHERE entry = {template}"
        ));
        template = entry;
        shard.assert_call(
            "debug_spawn_corpse_at_feet",
            &["1", &entry.to_string(), "2"],
        );
        if rune == 176952 {
            // This time the first spell consumes the Quintessence before Douse runs.
            shard.insert_row(
                "game_spell",
                &[
                    ("spell_id", &5_091_158),
                    ("name", &"Use Quintessence"),
                    ("school_mask", &1),
                ],
            );
            shard.assert_sql(
                "UPDATE game_item_template SET spellid_1 = 5091158, spellid_2 = 21358, spelltrigger_2 = 0 WHERE entry = 17333",
            );
            shard.assert_call("debug_grant_item", &["1", "17333", "1"]);
        }
        if matches!(rune, 176951 | 176952) {
            let mut frame = Vec::new();
            CMSG_USE_ITEM {
                bag_index: 255,
                bag_slot: number(&item()[0], "slot"),
                spell_index: 0,
                targets: SpellCastTargets {
                    target_flags: Flags::new_gameobject(Target::Gameobject {
                        gameobject: Guid::new(guid),
                    }),
                },
            }
            .write_unencrypted_client(&mut std::io::Cursor::new(&mut frame))
            .unwrap();
            wire.call("native_world_receive", json!([0x0abu32, &frame[6..]]))
                .unwrap();
            assert!(item().is_empty());
            assert_eq!(object(178187, run)["despawned"], "true");
            assert_eq!(object(178187, 0)["despawned"], "false");
        } else {
            press(&mut wire);
        }
        assert_eq!(object(rune, run)["state"], "1");
        assert_eq!(object(rune, 0)["state"], "0");
        press(&mut wire);
    }
    assert_eq!([count(12018), count(11663), count(11664)], [1, 4, 4]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_kill_without_the_leader_leaves_a_temporary_group_bind_until_a_locked_leader_takes_over() {
    let shard = realm("raid-temporary-group-bind");
    let raider = create_character(&shard, "1", "Raider");
    let heir = create_character(&shard, "1", "Heir");
    join(&shard, 1, raider);
    join(&shard, 1, heir);
    group_op(&shard, RAID_CONVERT, 1, 0, 0);
    enter(&shard, raider, TO_MOLTEN_CORE);
    let (_, run) = standing(&shard, raider);
    kill_boss(&shard, raider);
    group_op(&shard, SET_LEADER, 1, heir, 0);
    enter(&shard, heir, TO_MOLTEN_CORE);
    assert_eq!(standing(&shard, heir), (MOLTEN_CORE, run));
    assert_eq!(locked(&shard), [(raider, run)]);
    group_op(&shard, SET_LEADER, heir, raider, 0);
    enter(&shard, 1, TO_MOLTEN_CORE);
    assert_eq!(standing(&shard, 1), (MOLTEN_CORE, run));
    assert_eq!(locked(&shard), [(1, run), (raider, run)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn two_live_groups_can_enter_the_same_save_through_their_locked_leaders() {
    let shard = realm("raid-shared-save");
    let raider = create_character(&shard, "1", "Raider");
    let other = create_character(&shard, "1", "Other");
    let newcomer = create_character(&shard, "1", "Newcomer");
    join(&shard, 1, raider);
    join(&shard, 1, other);
    group_op(&shard, RAID_CONVERT, 1, 0, 0);
    enter(&shard, 1, TO_MOLTEN_CORE);
    enter(&shard, raider, TO_MOLTEN_CORE);
    let (_, run) = standing(&shard, 1);
    kill_boss(&shard, raider);
    walk_out(&shard, raider);
    group_op(&shard, LEAVE, raider, 0, 0);
    join(&shard, raider, newcomer);
    group_op(&shard, RAID_CONVERT, raider, 0, 0);
    for entrant in [newcomer, other] {
        enter(&shard, entrant, TO_MOLTEN_CORE);
        assert_eq!(standing(&shard, entrant), (MOLTEN_CORE, run));
        assert!(locked(&shard).contains(&(entrant, run)));
    }
}

const RAID_CHEST: u32 = 5_288_803;
const CHEST_DUE: i64 = RESET - 3600 * SECOND;

const STATIC_CHEST: u32 = 5_288_804;
const PARTIAL_CHEST: u32 = 5_288_805;
const ZERO_POOL_CHEST: u32 = 5_288_806;
const EMPTY_CHEST: u32 = 5_288_807;

fn raid_chest_pool(shard: &Standalone, entry: u32, delay: u32, points: u32) {
    let pool = entry;
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &entry),
            ("data_0", &FIXTURE_JERKY),
            ("type_id", &3),
            ("name", &"Raid chest"),
        ],
    );
    shard.insert_row(
        "game_gameobject_pool",
        &[("pool_id", &pool), ("max_active", &1)],
    );
    shard.insert_row(
        "game_gameobject_pool_link",
        &[
            ("pool_id", &pool),
            ("parent_pool_id", &0),
            ("weight", &1),
            ("map_id", &MOLTEN_CORE),
        ],
    );
    for index in 0..points {
        shard.insert_row(
            "game_gameobject_pool_member",
            &[
                ("point_id", &u64::from(entry * 10 + index)),
                ("pool_id", &pool),
                ("template_entry", &entry),
                ("map_id", &MOLTEN_CORE),
                ("x", &(10.0 + index as f32)),
                ("y", &20.0),
                ("z", &30.0),
                ("weight", &1),
                ("respawn_min_secs", &delay),
                ("respawn_max_secs", &delay),
            ],
        );
    }
}

fn zero_delay_chests(shard: &Standalone) {
    for entry in [STATIC_CHEST, PARTIAL_CHEST, EMPTY_CHEST] {
        let item = if entry == EMPTY_CHEST {
            0
        } else {
            FIXTURE_JERKY
        };
        shard.assert_call(
            "debug_spawn_gameobject",
            &[
                &entry.to_string(),
                "3",
                "0",
                &item.to_string(),
                &MOLTEN_CORE.to_string(),
                "10",
                "20",
                "30",
                "0",
                "0",
                "0",
                "0",
            ],
        );
    }
    shard.assert_sql(&format!("UPDATE game_gameobject_template SET money_min = 10, money_max = 10 WHERE entry = {PARTIAL_CHEST}"));
    // A reroll could otherwise substitute the second point after unloading.
    raid_chest_pool(shard, ZERO_POOL_CHEST, 0, 2);
}

fn chest_rows(shard: &Standalone, run: u64, entry: u32) -> Vec<support::Row> {
    shard.query_rows(&format!("SELECT guid, despawned, respawn_at_micros FROM game_gameobject WHERE instance_id = {run} AND template_entry = {entry}"))
}

fn check_chests(shard: &Standalone, run: u64, depleted: bool) {
    for entry in [STATIC_CHEST, PARTIAL_CHEST, ZERO_POOL_CHEST, EMPTY_CHEST] {
        let rows = chest_rows(shard, run, entry);
        if depleted && entry == ZERO_POOL_CHEST {
            assert!(rows.is_empty(), "the spent point still occupies the pool");
            continue;
        }
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0]["despawned"],
            (depleted && entry == STATIC_CHEST).to_string()
        );
        assert_eq!(rows[0]["respawn_at_micros"], "0");
    }
}

fn claim_chests(shard: &Standalone, run: u64) {
    check_chests(shard, run, false);
    // This use hides an empty roll without a claim. It must not survive reload.
    let empty = chest_rows(shard, run, EMPTY_CHEST);
    shard.assert_call("debug_use_gameobject", &["1", &empty[0]["guid"]]);
    assert_eq!(chest_rows(shard, run, EMPTY_CHEST)[0]["despawned"], "true");
    for entry in [STATIC_CHEST, ZERO_POOL_CHEST, PARTIAL_CHEST] {
        let rows = chest_rows(shard, run, entry);
        let guid = &rows[0]["guid"];
        shard.assert_call("debug_use_gameobject", &["1", guid]);
        shard.assert_call("debug_take_loot", &["1", guid, "0"]);
        if entry == PARTIAL_CHEST {
            assert_eq!(
                shard.query_rows(&format!(
                    "SELECT money FROM game_loot_money WHERE source_guid = {guid}"
                ))[0]["money"],
                "10"
            );
        }
    }
}

fn raid_chests(shard: &Standalone, run: u64) -> Vec<support::Row> {
    chest_rows(shard, run, RAID_CHEST)
}

fn empty_raid_with_dead_spawn(name: &str, saves: bool) -> (Standalone, u64, u64) {
    let shard = realm(name);
    let raider = create_character(&shard, "1", "Raider");
    join(&shard, 1, raider);
    group_op(&shard, RAID_CONVERT, 1, 0, 0);
    let now = RESET - 7200 * SECOND;
    shard.assert_call("debug_start_virtual_clock", &[&now.to_string()]);
    if !saves {
        shard.assert_sql(&format!(
            "UPDATE game_creature_template SET traits = 0 WHERE entry = {TEST_WOLF_ENTRY}"
        ));
    }
    let source = lyracore_package_delta::packed_creature_spawn_guid(TEST_WOLF_ENTRY, 3_000_017);
    support::load_spawns(
        &shard,
        "insert",
        &[support::world_spawn(
            source,
            TEST_WOLF_ENTRY,
            MOLTEN_CORE,
            [10.0, 20.0, 30.0],
            0,
            3600,
        )],
    );
    if saves {
        raid_chest_pool(&shard, RAID_CHEST, 3600, 1);
        zero_delay_chests(&shard);
    }
    enter(&shard, 1, TO_MOLTEN_CORE);
    let (_, run) = standing(&shard, 1);
    if saves {
        claim_chests(&shard, run);
        let chest = raid_chests(&shard, run).remove(0);
        assert_eq!(chest["despawned"], "false");
        shard.assert_sql(&format!(
            "UPDATE game_gameobject SET despawned = true, state = 1, respawn_at_micros = {CHEST_DUE} WHERE guid = {}", chest["guid"]
        ));
    }
    let copy = raid_copy(&shard, run, source);
    shard.assert_call("debug_kill_creature", &["1", &copy.to_string()]);
    assert_eq!(!locked(&shard).is_empty(), saves);
    walk_out(&shard, 1);
    shard.assert_sql(&format!(
        "UPDATE game_instance SET last_empty_at_micros = {} WHERE instance_id = {run}",
        now - 1800 * SECOND
    ));
    shard.assert_call("debug_advance_roll_batch", &["1220"]);
    (shard, run, source)
}

fn raid_copy(shard: &Standalone, run: u64, source: u64) -> u64 {
    number(
        &shard.query_rows(&format!(
        "SELECT guid FROM game_creature_spawn WHERE instance_id = {run} AND source_guid = {source}"
    ))[0],
        "guid",
    )
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_saved_raid_unloads_its_copies_and_rebuilds_them_on_the_next_visit() {
    let (shard, run, source) = empty_raid_with_dead_spawn("raid-unload", true);
    assert!(shard
        .query_rows(&format!(
            "SELECT guid FROM game_creature_spawn WHERE instance_id = {run}"
        ))
        .is_empty());
    assert_eq!(locked(&shard), [(1, run)]);
    assert!(raid_chests(&shard, run).is_empty());
    enter(&shard, 1, TO_MOLTEN_CORE);
    assert_eq!(standing(&shard, 1), (MOLTEN_CORE, run));
    check_chests(&shard, run, true);
    walk_out(&shard, 1);
    shard.assert_sql(&format!(
        "UPDATE game_instance SET last_empty_at_micros = {} WHERE instance_id = {run}",
        RESET - 9000 * SECOND
    ));
    shard.assert_call("debug_advance_roll_batch", &["1220"]);
    assert!(raid_chests(&shard, run).is_empty());
    enter(&shard, 1, TO_MOLTEN_CORE);
    assert_eq!(standing(&shard, 1), (MOLTEN_CORE, run));
    check_chests(&shard, run, true);
    let chests = raid_chests(&shard, run);
    assert_eq!(chests.len(), 1);
    assert_eq!(chests[0]["despawned"], "true");
    assert_eq!(
        number::<u64>(&chests[0], "respawn_at_micros"),
        CHEST_DUE as u64
    );
    let copy = raid_copy(&shard, run, source);
    assert!(shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE guid = {copy}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_inside_a_run_at_a_restart_logs_in_and_loads_it() {
    for (map, trigger) in [(DEADMINES, TO_DEADMINES), (MOLTEN_CORE, TO_MOLTEN_CORE)] {
        let shard = realm(&format!("restart-inside-{map}"));
        let raider = create_character(&shard, "1", "Raider");
        if map == MOLTEN_CORE {
            join(&shard, 1, raider);
            group_op(&shard, RAID_CONVERT, 1, 0, 0);
        }
        let now = RESET - 7200 * SECOND;
        shard.assert_call("debug_start_virtual_clock", &[&now.to_string()]);
        let sources = [3_000_017, 3_000_018]
            .map(|low| lyracore_package_delta::packed_creature_spawn_guid(TEST_WOLF_ENTRY, low));
        let [dead, living] = sources;
        support::load_spawns(
            &shard,
            "insert",
            &sources.map(|guid| {
                support::world_spawn(guid, TEST_WOLF_ENTRY, map, [100.0, 20.0, 30.0], 0, 3600)
            }),
        );
        enter(&shard, 1, trigger);
        let inside = standing(&shard, 1);
        let run = inside.1;
        let wire = session(&shard, 1);
        assert_eq!(standing(&shard, 1), inside);
        let killed = raid_copy(&shard, run, dead);
        shard.assert_call("debug_kill_creature", &["1", &killed.to_string()]);
        let copies = || {
            shard.query_rows(&format!(
                "SELECT source_guid, respawn_at FROM game_creature_spawn WHERE instance_id = {run}"
            ))
        };
        let due = || {
            let dead = dead.to_string();
            let copy = copies().into_iter().find(|row| row["source_guid"] == dead);
            copy.map(|row| row["respawn_at"].clone())
        };
        let (before, loaded) = (due(), copies().len());
        assert!(before.is_some());

        shard.start_shard_again();
        assert!(copies().is_empty(), "the start unloads the run");
        drop(wire);
        let _wire = session(&shard, 1);

        assert_eq!(standing(&shard, 1), inside, "the login finds its run");
        assert_eq!(copies().len(), loaded);
        assert_eq!(due(), before, "the dead one keeps its time");
        let stands = |source| {
            let copy = raid_copy(&shard, run, source);
            !shard
                .query_rows(&format!(
                    "SELECT guid FROM game_world_entity WHERE guid = {copy}"
                ))
                .is_empty()
        };
        assert_eq!([stands(dead), stands(living)], [false, true]);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_bound_unsaved_raid_keeps_its_dead_creatures_respawn_deadline() {
    let (shard, run, source) = empty_raid_with_dead_spawn("raid-unsaved-respawn", false);
    enter(&shard, 1, TO_MOLTEN_CORE);
    assert_eq!(standing(&shard, 1), (MOLTEN_CORE, run));
    let copy = raid_copy(&shard, run, source);
    assert!(shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE guid = {copy}"
        ))
        .is_empty());
    assert!(locked(&shard).is_empty());
}
