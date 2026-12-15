mod support;

use lyracore_package_delta::{packed_gameobject_spawn_guid, packed_spell_effect_id};
use lyracore_shared::constants::{npc_flags, unit_flags};
use lyracore_shared::spell::taxonomy::{E_CREATE_ITEM, E_OPEN_LOCK, T_SCRIPTED, T_SELF};
use lyracore_test_support::{NativeAudience, NativePacket, ReducerConnection};
use serde_json::json;
use support::{number, Row, Standalone};

const ARATHI_BASIN: u32 = 529;
const IN_PROGRESS: u32 = 3;
const WAIT_LEAVE: u32 = 4;
// The first test Character `debug_fill_battleground_queue` stages; Alliance comes first.
const ALLIANCE: u64 = 489_000_000;
const HORDE: u64 = ALLIANCE + 1;
const GOOBER: u8 = 10;
const BUTTON: u8 = 1;
// The stables' banners, by `NodeState`: neutral, contested and occupied by each side.
const NEUTRAL_BANNER: u32 = 180_087;
const ALLIANCE_CONTESTED: u32 = 180_059;
const HORDE_CONTESTED: u32 = 180_061;
const ALLIANCE_BANNER: u32 = 180_058;
const HORDE_BANNER: u32 = 180_060;
const STABLES: u8 = 0;
// The Alliance starts on the stables' buff, the Horde a few yards away; both reach the banner.
const ALLIANCE_START: [f32; 3] = [1185.0, 1184.0, -56.0];
const HORDE_START: [f32; 3] = [1190.0, 1184.0, -56.0];
const BANNER: [f32; 3] = [1187.5, 1188.0, -56.0];
const STABLES_GRAVEYARD: [f32; 3] = [1200.0, 1150.0, -50.0];
const ALLIANCE_GRAVEYARD: [f32; 3] = [1300.0, 1300.0, -50.0];
const HORDE_GRAVEYARD: [f32; 3] = [700.0, 650.0, -50.0];
const BUFFS: [u32; 3] = [179_871, 179_904, 179_905];
const MARK: u32 = 20_559;
const FILLER: u32 = 5_529_001;
const WIN_MARKS: u32 = 5_529_002;
const LOSE_MARKS: u32 = 5_529_003;
// vmangos `BG_AB_WinMatchHonor` in the level 60 bracket, which begins at level 20.
const WIN_HONOR: u32 = 198;
const AB_BATTLEMASTER: u32 = 14_879;
// One debug_advance_roll_batch tick is 50 ms of the virtual clock.
const TICKS_PER_SECOND: u32 = 20;
// Opening: a 10-second cast that damage and movement cancel, 5 yards, at lock 1479.
const OPENING: u32 = 21_651;
const OPENING_MS: u32 = 10_000;
const BANNER_LOCK: u32 = 1_479;
const ALLIANCE_SPIRIT_GUIDE: u32 = 13_116;
const STABLES_GUIDE_SPAWN: u64 = 5_529_100;
const STABLES_GUIDE: [f32; 3] = [1200.0, 1155.0, -50.0];
const SMSG_SPELL_START: u16 = 0x0131;
const ALLIANCE_FACTION: u32 = 5_529_020;
const HORDE_FACTION: u32 = 5_529_021;

fn graveyard(shard: &Standalone, id: u32, at: [f32; 3]) {
    shard.insert_row(
        "game_graveyard",
        &[
            ("id", &id),
            ("map_id", &ARATHI_BASIN),
            ("x", &at[0]),
            ("y", &at[1]),
            ("z", &at[2]),
            ("o", &0.0),
            ("name", &"Arathi Basin fixture"),
        ],
    );
}

/// The stables' banner of `variant`, bound to its Battleground Event.
fn banner(shard: &Standalone, entry: u32, type_id: u8, variant: u8) {
    let args = [
        entry.to_string(),
        type_id.to_string(),
        "1".into(),
        "0".into(),
        ARATHI_BASIN.to_string(),
        BANNER[0].to_string(),
        BANNER[1].to_string(),
        BANNER[2].to_string(),
        "0".into(),
        "0".into(),
        "0".into(),
        "0".into(),
    ];
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    shard.assert_call("debug_spawn_gameobject", &args);
    shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET lock_id = {BANNER_LOCK} WHERE entry = {entry}"
    ));
    shard.insert_row(
        "game_battleground_spawn",
        &[
            ("id", &(u32::from(variant) + 1)),
            ("map_id", &ARATHI_BASIN),
            ("spawn", &packed_gameobject_spawn_guid(entry)),
            ("is_gameobject", &true),
            ("event", &STABLES),
            ("variant", &variant),
        ],
    );
}

/// A spell that creates `count` Marks of Honor, as a template's win or lose spell does.
fn mark_spell(shard: &Standalone, spell_id: u32, count: i32) {
    shard.insert_row(
        "game_spell",
        &[("spell_id", &spell_id), ("name", &"Mark of Honor fixture")],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell_id, 0)),
            ("spell_id", &spell_id),
            ("kind", &E_CREATE_ITEM),
            ("base_points", &count),
            ("target", &T_SELF),
            ("p_0", &MARK),
        ],
    );
}

fn opening_spell(shard: &Standalone) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &OPENING),
            ("name", &"Opening"),
            ("cast_time_ms", &OPENING_MS),
            ("range_yd", &5),
            ("interrupt_flags", &31),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(OPENING, 0)),
            ("spell_id", &OPENING),
            ("kind", &E_OPEN_LOCK),
            ("target", &T_SCRIPTED),
        ],
    );
}

/// The Alliance spirit guide of the stables, which stands while the Alliance holds them.
fn stables_guide(shard: &Standalone) {
    shard.insert_row(
        "game_creature_template",
        &[
            ("entry", &ALLIANCE_SPIRIT_GUIDE),
            ("name", &"Spirit Guide fixture"),
            ("display_id", &1),
            ("level", &60),
            ("health", &100),
            ("faction_template", &35),
            ("npc_flags", &npc_flags::SPIRITGUIDE),
            ("creature_type", &1),
            ("scale", &1.0),
            ("base_attack_time_ms", &2000),
        ],
    );
    support::load_spawns(
        shard,
        "insert",
        &[support::world_spawn(
            STABLES_GUIDE_SPAWN,
            ALLIANCE_SPIRIT_GUIDE,
            ARATHI_BASIN,
            STABLES_GUIDE,
            0,
            0,
        )],
    );
    shard.insert_row(
        "game_battleground_spawn",
        &[
            ("id", &6u32),
            ("map_id", &ARATHI_BASIN),
            ("spawn", &STABLES_GUIDE_SPAWN),
            ("is_gameobject", &false),
            ("event", &STABLES),
            ("variant", &3u8),
        ],
    );
}

/// A Shard that can run Arathi Basin with one Character a side, on the virtual clock.
fn arathi(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.insert_row(
        "game_battleground_template",
        &[
            ("kind", &3),
            ("map_id", &ARATHI_BASIN),
            ("min_players_per_team", &1),
            ("max_players_per_team", &15),
            ("min_level", &20u32),
            ("max_level", &60),
            ("alliance_win_spell", &WIN_MARKS),
            ("alliance_lose_spell", &LOSE_MARKS),
            ("horde_win_spell", &WIN_MARKS),
            ("horde_lose_spell", &LOSE_MARKS),
            ("alliance_start_loc", &890),
            ("horde_start_loc", &889),
            ("alliance_start_o", &0.0),
            ("horde_start_o", &0.0),
            ("player_loot_id", &0),
        ],
    );
    graveyard(&shard, 890, ALLIANCE_START);
    graveyard(&shard, 889, HORDE_START);
    graveyard(&shard, 895, STABLES_GRAVEYARD);
    graveyard(&shard, 898, ALLIANCE_GRAVEYARD);
    graveyard(&shard, 899, HORDE_GRAVEYARD);
    banner(&shard, NEUTRAL_BANNER, GOOBER, 0);
    banner(&shard, ALLIANCE_CONTESTED, BUTTON, 1);
    banner(&shard, HORDE_CONTESTED, BUTTON, 2);
    banner(&shard, ALLIANCE_BANNER, BUTTON, 3);
    banner(&shard, HORDE_BANNER, BUTTON, 4);
    shard.insert_rows(
        "game_item_template",
        &[
            &[
                ("entry", &MARK),
                ("name", &"Arathi Basin Mark of Honor"),
                ("max_stack", &100u32),
            ],
            &[
                ("entry", &FILLER),
                ("name", &"Bag filler fixture"),
                ("max_stack", &1u32),
            ],
        ],
    );
    mark_spell(&shard, WIN_MARKS, 3);
    mark_spell(&shard, LOSE_MARKS, 1);
    opening_spell(&shard);
    for entry in BUFFS {
        shard.insert_row(
            "game_gameobject_template",
            &[
                ("entry", &entry),
                ("name", &"Arathi buff"),
                ("type_id", &6),
                ("display_id", &1),
            ],
        );
    }
    stables_guide(&shard);
    shard
}

/// One Character a side accepts, and the battleground leaves its preparation unless `prepare`.
fn entered(name: &str, prepare: bool) -> (Standalone, u64) {
    let shard = arathi(name);
    shard.assert_call(
        "debug_fill_battleground_queue",
        &[&ARATHI_BASIN.to_string(), "1", "1", "60"],
    );
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    let rows = battleground(&shard);
    let instance_id: u64 = number(&rows, "instance_id");
    if !prepare {
        shard.assert_call(
            "debug_skip_battleground_preparation",
            &[&instance_id.to_string()],
        );
    }
    (shard, instance_id)
}

fn started(name: &str) -> (Standalone, u64) {
    entered(name, false)
}

fn advance(shard: &Standalone, seconds: u32) {
    let mut left = seconds * TICKS_PER_SECOND;
    while left > 0 {
        let batch = left.min(4000);
        shard.assert_call("debug_advance_roll_batch", &[&batch.to_string()]);
        left -= batch;
    }
}

fn battleground(shard: &Standalone) -> Row {
    let rows = shard.query_rows(
        "SELECT instance_id, status, alliance_score, horde_score, winner FROM game_battleground",
    );
    assert_eq!(rows.len(), 1, "one battleground runs: {rows:?}");
    rows.into_iter().next().unwrap()
}

fn node(shard: &Standalone, instance_id: u64, node: u8) -> Row {
    shard
        .query_rows(&format!(
            "SELECT state, previous, capture_due_micros FROM game_arathi_node WHERE key = {}",
            instance_id * 8 + u64::from(node)
        ))
        .into_iter()
        .next()
        .expect("each node has its row")
}

fn set_node(shard: &Standalone, instance_id: u64, node: u8, state: u8) {
    shard.assert_call(
        "debug_set_arathi_node",
        &[
            &instance_id.to_string(),
            &node.to_string(),
            &state.to_string(),
        ],
    );
}

fn score(shard: &Standalone, guid: u64) -> Row {
    shard
        .query_rows(&format!(
            "SELECT objective_1, objective_2, bonus_honor FROM game_battleground_player \
             WHERE character_guid = {guid}"
        ))
        .into_iter()
        .next()
        .expect("the Character has its scoreboard row")
}

fn copy_of(shard: &Standalone, instance_id: u64, entry: u32) -> Row {
    let mut copies: Vec<Row> = shard
        .query_rows(&format!(
            "SELECT guid, despawned, respawn_at_micros, instance_id FROM game_gameobject \
             WHERE template_entry = {entry}"
        ))
        .into_iter()
        .filter(|row| number::<u64>(row, "instance_id") == instance_id)
        .collect();
    assert_eq!(copies.len(), 1, "one copy of {entry} in the battleground");
    copies.remove(0)
}

fn shown(shard: &Standalone, instance_id: u64, entry: u32) -> bool {
    copy_of(shard, instance_id, entry)["despawned"] == "false"
}

fn begin_opening(shard: &Standalone, guid: u64, instance_id: u64, entry: u32) {
    let object = copy_of(shard, instance_id, entry);
    shard.assert_call(
        "debug_open_battleground_object",
        &[&guid.to_string(), &object["guid"], &OPENING.to_string()],
    );
}

/// The Character casts Opening at the banner and the cast completes.
fn open(shard: &Standalone, guid: u64, instance_id: u64, entry: u32) {
    begin_opening(shard, guid, instance_id, entry);
    advance(shard, OPENING_MS / 1000);
}

fn opening_casts(shard: &Standalone, guid: u64) -> usize {
    shard
        .query_rows(&format!(
            "SELECT spell_id FROM game_pending_cast WHERE caster_guid = {guid}"
        ))
        .len()
}

/// Hostile factions, and the PvP flag the battleground's zone gives the Alliance Character.
fn rivals(shard: &Standalone) {
    shard.insert_rows(
        "game_faction_template",
        &[
            &[
                ("id", &ALLIANCE_FACTION),
                ("faction", &ALLIANCE_FACTION),
                ("faction_group", &1),
                ("friend_group", &1),
                ("enemy_group", &2),
            ],
            &[
                ("id", &HORDE_FACTION),
                ("faction", &HORDE_FACTION),
                ("faction_group", &2),
                ("friend_group", &2),
                ("enemy_group", &1),
            ],
        ],
    );
    for (guid, faction) in [(ALLIANCE, ALLIANCE_FACTION), (HORDE, HORDE_FACTION)] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {faction} WHERE guid = {guid}"
        ));
    }
    let rows = shard.query_rows(&format!(
        "SELECT unit_flags FROM game_world_entity WHERE guid = {ALLIANCE}"
    ));
    let flags: u32 = number(&rows[0], "unit_flags");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {} WHERE guid = {ALLIANCE}",
        flags | unit_flags::PVP
    ));
}

fn place(shard: &Standalone, guid: u64) -> [f32; 3] {
    let rows = shard.query_rows(&format!(
        "SELECT x, y, z FROM game_world_entity WHERE guid = {guid}"
    ));
    ["x", "y", "z"].map(|axis| number(&rows[0], axis))
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn each_side_can_leave_only_through_its_own_exit_during_preparation() {
    let (shard, _) = entered("arathi-preparation-exits", true);
    let roster = || shard.query_rows("SELECT character_guid FROM game_battleground_player");
    for (guid, wrong, own) in [(ALLIANCE, "3949", "3948"), (HORDE, "3948", "3949")] {
        let guid = guid.to_string();
        shard.assert_call("debug_enter_areatrigger", &[&guid, wrong]);
        assert!(roster().iter().any(|row| row["character_guid"] == guid));
        shard.assert_call("debug_enter_areatrigger", &[&guid, own]);
        assert!(roster().iter().all(|row| row["character_guid"] != guid));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_gates_return_only_distant_players_to_the_preparation_graveyard() {
    let (shard, instance_id) = entered("arathi-gate-return", true);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET z = 50.0 WHERE guid = {ALLIANCE}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = 1100.0 WHERE guid = {HORDE}"
    ));
    shard.assert_call(
        "debug_skip_battleground_preparation",
        &[&instance_id.to_string()],
    );
    assert_eq!(place(&shard, ALLIANCE), ALLIANCE_START);
    assert_eq!(
        place(&shard, HORDE),
        [1100.0, HORDE_START[1], HORDE_START[2]]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_match_end_interrupts_a_banner_opening() {
    let (shard, instance_id) = started("arathi-opening-end");
    begin_opening(&shard, ALLIANCE, instance_id, NEUTRAL_BANNER);
    assert_eq!(opening_casts(&shard, ALLIANCE), 1);
    shard.assert_call("debug_end_battleground", &[&instance_id.to_string(), "0"]);
    assert_eq!(opening_casts(&shard, ALLIANCE), 0);
    assert!(shard
        .query_rows("SELECT caster_guid FROM game_battleground_opening")
        .is_empty());
    advance(&shard, OPENING_MS / 1000);
    assert_eq!(node(&shard, instance_id, STABLES)["state"], "0");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_claimed_node_turns_after_a_minute_and_then_gathers_resources() {
    let (shard, instance_id) = started("arathi-claim");
    assert!(shown(&shard, instance_id, NEUTRAL_BANNER));
    for entry in [
        ALLIANCE_CONTESTED,
        HORDE_CONTESTED,
        ALLIANCE_BANNER,
        HORDE_BANNER,
    ] {
        assert!(!shown(&shard, instance_id, entry), "{entry} waits hidden");
    }

    open(&shard, ALLIANCE, instance_id, NEUTRAL_BANNER);
    let claimed = node(&shard, instance_id, STABLES);
    assert_eq!(
        (&claimed["state"][..], &claimed["previous"][..]),
        ("1", "0")
    );
    assert_eq!(
        score(&shard, ALLIANCE)["objective_1"],
        "1",
        "a base assaulted"
    );
    assert!(!shown(&shard, instance_id, NEUTRAL_BANNER));
    advance(&shard, 2);
    assert!(
        shown(&shard, instance_id, ALLIANCE_CONTESTED),
        "the contested banner rises a second later"
    );

    advance(&shard, 59);
    assert_eq!(
        node(&shard, instance_id, STABLES)["state"],
        "3",
        "taken after a minute"
    );
    assert!(!shown(&shard, instance_id, ALLIANCE_CONTESTED));
    advance(&shard, 6);
    assert!(
        shown(&shard, instance_id, ALLIANCE_BANNER),
        "five seconds later"
    );

    let before: u32 = number(&battleground(&shard), "alliance_score");
    advance(&shard, 12);
    let after: u32 = number(&battleground(&shard), "alliance_score");
    assert_eq!(
        after - before,
        10,
        "one node gathers 10 resources every 12 seconds"
    );
    assert_eq!(battleground(&shard)["horde_score"], "0");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_defender_takes_back_its_assaulted_node_at_once() {
    let (shard, instance_id) = started("arathi-defend");
    set_node(&shard, instance_id, STABLES, 4);
    advance(&shard, 6);
    assert!(shown(&shard, instance_id, HORDE_BANNER));

    open(&shard, ALLIANCE, instance_id, HORDE_BANNER);
    let assaulted = node(&shard, instance_id, STABLES);
    assert_eq!(
        (&assaulted["state"][..], &assaulted["previous"][..]),
        ("1", "4")
    );
    advance(&shard, 2);
    open(&shard, HORDE, instance_id, ALLIANCE_CONTESTED);

    let defended = node(&shard, instance_id, STABLES);
    assert_eq!(
        (&defended["state"][..], &defended["capture_due_micros"][..]),
        ("4", "0"),
        "held again with no capture minute"
    );
    assert_eq!(score(&shard, HORDE)["objective_2"], "1", "a base defended");
    assert_eq!(score(&shard, ALLIANCE)["objective_1"], "1");
    advance(&shard, 6);
    open(&shard, HORDE, instance_id, HORDE_BANNER);
    assert_eq!(
        score(&shard, HORDE)["objective_2"],
        "1",
        "its own banner is not its to use"
    );
    assert_eq!(node(&shard, instance_id, STABLES)["state"], "4");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_deciding_resource_tick_precedes_a_short_handed_finish() {
    let (shard, instance_id) = started("arathi-short-handed");
    // Neither side can win by attendance. The countdown starts on the first update.
    shard.assert_sql("UPDATE game_battleground_template SET min_players_per_team = 2");
    advance(&shard, 300);
    let timers = shard.query_rows(
        "SELECT started_micros, short_handed_micros, short_handed_left_ms FROM game_battleground",
    );
    let started: i64 = number(&timers[0], "started_micros");
    assert_eq!(
        number::<i64>(&timers[0], "short_handed_micros"),
        started + 1_000_000
    );
    assert_eq!(number::<u32>(&timers[0], "short_handed_left_ms"), 1_000);
    for node in 0..5 {
        set_node(&shard, instance_id, node, 3);
    }
    shard.assert_call(
        "debug_set_battleground_score",
        &[&instance_id.to_string(), "1990", "0"],
    );

    advance(&shard, 1);
    let boundary = battleground(&shard);
    assert_eq!(number::<u32>(&boundary, "status"), IN_PROGRESS);
    assert_eq!(boundary["alliance_score"], "1990");

    advance(&shard, 1);
    let ended = battleground(&shard);
    assert_eq!(number::<u32>(&ended, "status"), WAIT_LEAVE);
    assert_eq!(ended["alliance_score"], "2000");
    assert_eq!(ended["winner"], "1", "the Alliance won on resources");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn arathi_holiday_starting_mid_match_doubles_only_the_win() {
    let (shard, instance_id) = started("arathi-holiday");
    shard.insert_row(
        "game_event",
        &[
            ("event_entry", &20),
            ("holiday_id", &285),
            ("length_mins", &1),
        ],
    );
    shard.insert_row(
        "game_event_override",
        &[("event_entry", &20), ("running", &true)],
    );
    for node in 0..5 {
        set_node(&shard, instance_id, node, 3);
    }
    advance(&shard, 8);
    assert!(number::<u32>(&battleground(&shard), "alliance_score") >= 200);
    assert_eq!(score(&shard, ALLIANCE)["bonus_honor"], "0");
    shard.assert_call("debug_end_battleground", &[&instance_id.to_string(), "0"]);
    assert_eq!(
        number::<u32>(&score(&shard, ALLIANCE), "bonus_honor"),
        2 * WIN_HONOR
    );
    assert_eq!(score(&shard, HORDE)["bonus_honor"], "0");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn two_thousand_resources_win_and_marks_that_do_not_fit_come_by_mail() {
    let (shard, instance_id) = started("arathi-victory");
    for node in 0..5 {
        set_node(&shard, instance_id, node, 3);
    }
    shard.assert_call(
        "debug_set_battleground_score",
        &[&instance_id.to_string(), "1790", "0"],
    );
    advance(&shard, 2);
    let near = shard.query_rows("SELECT near_victory_announced FROM game_arathi_basin");
    assert_eq!(near[0]["near_victory_announced"], "true", "past 1800");
    assert_eq!(number::<u32>(&battleground(&shard), "status"), IN_PROGRESS);

    // A grant stores all or nothing, so halving fills any bags of up to 127 free slots.
    for count in [64, 32, 16, 8, 4, 2, 1] {
        shard.call(
            "debug_grant_item",
            &[
                &ALLIANCE.to_string(),
                &FILLER.to_string(),
                &count.to_string(),
            ],
        );
    }
    // The battle began more than ten minutes ago, so the losing side earns its Mark too.
    shard.assert_sql("UPDATE game_battleground SET prepared_micros = 1");
    shard.assert_call(
        "debug_set_battleground_score",
        &[&instance_id.to_string(), "1990", "0"],
    );
    advance(&shard, 2);

    let ended = battleground(&shard);
    assert_eq!(number::<u32>(&ended, "status"), WAIT_LEAVE);
    assert_eq!(ended["winner"], "1", "the Alliance won");
    assert_eq!(number::<u32>(&ended, "alliance_score"), 2000);
    assert_eq!(
        number::<u32>(&score(&shard, ALLIANCE), "bonus_honor"),
        WIN_HONOR
    );
    assert_eq!(score(&shard, HORDE)["bonus_honor"], "0");

    let marks = |guid: u64| {
        shard
            .query_rows(&format!(
                "SELECT stack_count FROM game_item_instance WHERE owner_guid = {guid} \
                 AND entry = {MARK}"
            ))
            .iter()
            .map(|row| number::<u32>(row, "stack_count"))
            .sum::<u32>()
    };
    assert_eq!(marks(ALLIANCE), 0, "the winner's bags are full");
    assert_eq!(marks(HORDE), 1, "the loser's Mark");
    let mail = shard.query_rows(&format!(
        "SELECT id, item_entry, item_stack_count, sender_entry, subject, created_at, deliver_micros \
         FROM game_mail \
         WHERE recipient_guid = {ALLIANCE}"
    ));
    assert_eq!(mail.len(), 1, "one letter: {mail:?}");
    assert_eq!(
        (
            number::<u32>(&mail[0], "item_entry"),
            number::<u32>(&mail[0], "item_stack_count"),
            number::<u32>(&mail[0], "sender_entry"),
            &mail[0]["subject"][..],
        ),
        (MARK, 3, AB_BATTLEMASTER, "Arathi Basin Mark of Honor")
    );
    let deadline = shard.query_rows(&format!(
        "SELECT expires FROM game_mail_read_deadline WHERE mail_id = {}",
        mail[0]["id"]
    ));
    assert_eq!(deadline.len(), 1);
    let micros = |value: &str| {
        spacetimedb::Timestamp::parse_from_rfc3339(value)
            .unwrap()
            .to_micros_since_unix_epoch()
    };
    let delivery = number::<i64>(&mail[0], "deliver_micros");
    assert_eq!(delivery - micros(&mail[0]["created_at"]), 900_000_000);
    assert_eq!(micros(&deadline[0]["expires"]) - delivery, 86_400_000_000);
    let frozen = shard.query_rows("SELECT character_guid FROM game_battleground_score");
    assert_eq!(frozen.len(), 2, "the scoreboard of the end is kept");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ghost_rises_at_the_nearest_node_its_side_holds_or_at_its_start() {
    let (shard, instance_id) = entered("arathi-graveyards", true);
    shard.assert_call("debug_set_health", &[&HORDE.to_string(), "0"]);
    shard.assert_call("debug_repop", &[&HORDE.to_string()]);
    assert_eq!(
        place(&shard, HORDE),
        HORDE_START,
        "before the battle, its start"
    );

    shard.assert_call(
        "debug_skip_battleground_preparation",
        &[&instance_id.to_string()],
    );
    set_node(&shard, instance_id, STABLES, 3);
    shard.assert_call("debug_set_health", &[&ALLIANCE.to_string(), "0"]);
    shard.assert_call("debug_repop", &[&ALLIANCE.to_string()]);
    assert_eq!(
        place(&shard, ALLIANCE),
        STABLES_GRAVEYARD,
        "the stables it holds"
    );

    // The Alliance exit is no battleground trigger for the Horde; what else it is does not matter.
    shard.call("debug_enter_areatrigger", &[&HORDE.to_string(), "3948"]);
    assert_eq!(
        score(&shard, HORDE)["objective_1"],
        "0",
        "the Alliance exit holds it"
    );
    shard.assert_call("debug_enter_areatrigger", &[&HORDE.to_string(), "3949"]);
    assert!(
        shard
            .query_rows(&format!(
                "SELECT side FROM game_battleground_player WHERE character_guid = {HORDE}"
            ))
            .is_empty(),
        "the Horde leaves by its own exit"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn each_node_shows_one_of_three_buffs_and_a_taken_buff_comes_back_in_three_minutes() {
    let (shard, instance_id) = entered("arathi-buffs", true);
    for entry in BUFFS {
        shard.insert_row(
            "game_gameobject_trap",
            &[("entry", &entry), ("spell_id", &0), ("cooldown_secs", &3)],
        );
    }
    let buffs = |shard: &Standalone| {
        let mut rows = shard.query_rows(&format!(
            "SELECT guid, template_entry, despawned, respawn_at_micros, x FROM game_gameobject \
             WHERE instance_id = {instance_id}"
        ));
        rows.retain(|row| BUFFS.contains(&number::<u32>(row, "template_entry")));
        rows.sort_by_key(|row| number::<u64>(row, "guid"));
        rows
    };
    assert_eq!(buffs(&shard).len(), 15, "three buffs at each of five nodes");
    assert!(
        buffs(&shard).iter().all(|row| row["despawned"] == "true"),
        "no buff stands during the preparation"
    );

    shard.assert_call(
        "debug_skip_battleground_preparation",
        &[&instance_id.to_string()],
    );
    let standing = buffs(&shard)
        .iter()
        .filter(|row| row["despawned"] == "false")
        .count();
    assert_eq!(standing, 5, "one buff a node");

    // The trap measures the gap between bounding radii, including height.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = 1185.566, y = 1184.629, z = -52.0 WHERE guid = {ALLIANCE}"
    ));
    advance(&shard, 1);
    assert_eq!(
        buffs(&shard)
            .iter()
            .filter(|row| row["despawned"] == "false")
            .count(),
        5
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET z = -52.9 WHERE guid = {ALLIANCE}"
    ));

    advance(&shard, 1);
    let stables: Vec<Row> = buffs(&shard)
        .into_iter()
        .filter(|row| (number::<f32>(row, "x") - 1185.566).abs() < 0.01)
        .collect();
    assert_eq!(stables.len(), 3);
    assert!(
        stables.iter().all(|row| row["despawned"] == "true"),
        "the Alliance Character took the stables' buff: {stables:?}"
    );
    let waiting = stables
        .iter()
        .filter(|row| row["respawn_at_micros"] != "0")
        .count();
    assert_eq!(waiting, 1, "one of the three comes back");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = 1100.0 WHERE guid = {ALLIANCE}"
    ));
    advance(&shard, 181);
    let back = buffs(&shard)
        .into_iter()
        .filter(|row| (number::<f32>(row, "x") - 1185.566).abs() < 0.01)
        .filter(|row| row["despawned"] == "false")
        .count();
    assert_eq!(back, 1, "three minutes later");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_banner_turns_only_when_its_ten_second_opening_completes() {
    let (shard, instance_id) = started("arathi-opening");
    begin_opening(&shard, ALLIANCE, instance_id, NEUTRAL_BANNER);
    assert_eq!(opening_casts(&shard, ALLIANCE), 1, "Opening is cast");
    advance(&shard, OPENING_MS / 1000 - 1);
    assert_eq!(node(&shard, instance_id, STABLES)["state"], "0");
    assert!(shown(&shard, instance_id, NEUTRAL_BANNER));

    advance(&shard, 1);
    assert_eq!(opening_casts(&shard, ALLIANCE), 0);
    assert_eq!(
        node(&shard, instance_id, STABLES)["state"],
        "1",
        "claimed when the cast completes"
    );
    assert!(shard
        .query_rows("SELECT caster_guid FROM game_battleground_opening")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn opening_a_banner_credits_its_spell_objective_only_at_completion() {
    let (shard, instance_id) = started("arathi-opening-credit");
    let quest = 5_529_030u32;
    shard.insert_row(
        "game_quest_template",
        &[("entry", &quest), ("title", &"Open the banner")],
    );
    shard.insert_row(
        "game_quest_objective",
        &[
            ("id", &quest),
            ("quest_entry", &quest),
            (
                "kind",
                &lyracore_shared::quest::objective_kind::USE_GAMEOBJECT,
            ),
            ("target_entry", &NEUTRAL_BANNER),
            ("required_count", &2),
        ],
    );
    shard.insert_row(
        "game_quest_cast_objective",
        &[
            ("id", &quest),
            ("quest_entry", &quest),
            ("spell_id", &OPENING),
        ],
    );
    shard.assert_call(
        "debug_grant_quest",
        &[&ALLIANCE.to_string(), &quest.to_string()],
    );
    let counts = || {
        shard.query_rows(&format!(
            "SELECT counts FROM game_character_quest WHERE quest_entry = {quest}"
        ))[0]["counts"]
            .clone()
    };

    begin_opening(&shard, ALLIANCE, instance_id, NEUTRAL_BANNER);
    advance(&shard, OPENING_MS / 1000 - 1);
    assert_eq!(counts(), "0");
    advance(&shard, 1);
    assert_eq!(counts(), "1");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn damage_during_an_opening_cancels_it_and_the_banner_stays() {
    let (shard, instance_id) = started("arathi-opening-damage");
    begin_opening(&shard, ALLIANCE, instance_id, NEUTRAL_BANNER);
    advance(&shard, 3);
    rivals(&shard);
    shard.assert_call(
        "debug_apply_damage",
        &[&ALLIANCE.to_string(), "10", &HORDE.to_string()],
    );
    assert_eq!(opening_casts(&shard, ALLIANCE), 0, "damage cancels Opening");
    advance(&shard, OPENING_MS / 1000);
    assert_eq!(node(&shard, instance_id, STABLES)["state"], "0");
    assert!(shown(&shard, instance_id, NEUTRAL_BANNER));
    assert_eq!(score(&shard, ALLIANCE)["objective_1"], "0");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_opening_start_goes_to_everyone_who_sees_the_caster() {
    let (shard, instance_id) = started("arathi-opening-seen");
    let (mut connection, _) = world_session(&shard);
    let banner = copy_of(&shard, instance_id, NEUTRAL_BANNER);
    let started = connection
        .call(
            "debug_open_battleground_object",
            json!([HORDE, number::<u64>(&banner, "guid"), OPENING]),
        )
        .unwrap();
    let starts: Vec<&NativePacket> = started
        .packets()
        .iter()
        .filter(|packet| packet.opcode == Some(SMSG_SPELL_START))
        .collect();
    assert_eq!(starts.len(), 1, "one START: {starts:?}");
    assert!(
        matches!(
            starts[0].audience,
            NativeAudience::Aoi {
                entity_guid: HORDE,
                exclude_connection: None,
                ..
            }
        ),
        "every World Session that sees the caster: {:?}",
        starts[0].audience
    );
    let caster = packed_guid(HORDE);
    // Opening explicitly targets the battleground copy of the banner.
    let object = packed_guid(number::<u64>(&banner, "guid"));
    let expected = [
        &caster[..],
        &caster[..],
        &OPENING.to_le_bytes(),
        &2u16.to_le_bytes(),
        &OPENING_MS.to_le_bytes(),
        &0x0800u16.to_le_bytes(),
        &object[..],
    ]
    .concat();
    assert_eq!(starts[0].body, expected);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_new_node_guide_starts_its_own_thirty_second_resurrection_cycle() {
    let (shard, instance_id) = started("arathi-node-resurrection");
    advance(&shard, 15);
    set_node(&shard, instance_id, STABLES, 3);
    advance(&shard, 2);
    let owner = ALLIANCE.to_string();
    shard.assert_call("debug_set_health", &[&owner, "0"]);
    shard.assert_call("debug_repop", &[&owner]);
    assert_eq!(place(&shard, ALLIANCE), STABLES_GRAVEYARD);
    let dead = || {
        shard.query_rows(&format!(
            "SELECT dead FROM game_world_entity WHERE guid = {ALLIANCE}"
        ))[0]["dead"]
            .clone()
    };
    advance(&shard, 15);
    assert_eq!(
        dead(),
        "true",
        "the starting graveyards have already healed"
    );
    advance(&shard, 15);
    assert_eq!(dead(), "false", "the stables' own deadline has passed");
}

/// Give the Alliance Hunter a live pet before entering the match.
fn hunter_at_the_stables(name: &str) -> Standalone {
    use lyracore_shared::spell::taxonomy::E_SUMMON_PET;

    const WOLF: u32 = 5_529_101;
    const CALL: u32 = 5_529_102;
    let shard = arathi(name);
    shard.assert_sql("UPDATE game_character SET class = 3 WHERE guid = 1");
    shard.assert_call(
        "debug_fill_battleground_queue",
        &[&ARATHI_BASIN.to_string(), "1", "1", "60"],
    );
    shard.insert_row(
        "game_creature_template",
        &[
            ("entry", &WOLF),
            ("name", &"Hunter wolf"),
            ("display_id", &1),
            ("level", &60),
            ("health", &100),
            ("faction_template", &35),
            ("creature_type", &1),
            ("creature_family", &1),
            ("type_flags", &1),
            ("scale", &1.0),
            ("base_attack_time_ms", &2000),
        ],
    );
    shard.insert_row(
        "game_spell",
        &[("spell_id", &CALL), ("name", &"Call Pet"), ("gcd_ms", &0)],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(CALL, 0)),
            ("spell_id", &CALL),
            ("kind", &E_SUMMON_PET),
            ("target", &T_SELF),
        ],
    );
    let owner = ALLIANCE.to_string();
    shard.assert_call("debug_grant_pet", &[&owner, &WOLF.to_string()]);
    shard.assert_call("debug_force_cast_at", &[&owner, &CALL.to_string(), &owner]);
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    let instance_id: u64 = number(&battleground(&shard), "instance_id");
    let pet = support::live_pet_guid(&shard, ALLIANCE).unwrap();
    let live = shard.query_rows(&format!(
        "SELECT instance_id FROM game_world_entity WHERE guid = {pet}"
    ));
    assert_eq!(number::<u64>(&live[0], "instance_id"), instance_id);
    shard.assert_call(
        "debug_skip_battleground_preparation",
        &[&instance_id.to_string()],
    );
    set_node(&shard, instance_id, STABLES, 3);
    advance(&shard, 2);
    shard
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn spirit_heal_returns_the_same_hunter_pet_and_revives_it_if_dead() {
    let shard = hunter_at_the_stables("arathi-hunter-spirit-heal");
    let owner = ALLIANCE.to_string();
    let current = || {
        shard.query_rows(&format!(
            "SELECT pet_id FROM game_hunter_pet WHERE owner_guid = {ALLIANCE}"
        ))
    };
    let original = current();
    assert_eq!(original.len(), 1);
    let live = || {
        shard.query_rows(&format!(
            "SELECT health, max_health, instance_id FROM game_world_entity WHERE owner_guid = {ALLIANCE}"
        ))
    };
    for dead in [false, true] {
        if dead {
            let pet = support::live_pet_guid(&shard, ALLIANCE).unwrap();
            shard.assert_call("debug_set_health", &[&pet.to_string(), "0"]);
        }
        shard.assert_call("debug_set_health", &[&owner, "0"]);
        let saved = shard.query_rows(&format!(
            "SELECT spirit_heal_pet_id FROM game_battleground_player WHERE character_guid = {ALLIANCE}"
        ));
        assert_eq!(
            saved[0]["spirit_heal_pet_id"], original[0]["pet_id"],
            "pet dead before owner = {dead}"
        );
        shard.assert_call("debug_repop", &[&owner]);
        assert!(live().is_empty());
        advance(&shard, 30);
        let returned = live();
        assert_eq!(returned.len(), 1);
        assert_eq!(current(), original);
        assert_eq!(returned[0]["health"], returned[0]["max_health"]);
    }
    shard.assert_call("debug_enter_areatrigger", &[&owner, "3948"]);
    assert_eq!(live()[0]["instance_id"], "0", "the pet leaves immediately");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn spirit_heal_leaves_a_dismissed_hunter_pet_at_home() {
    let shard = hunter_at_the_stables("arathi-dismissed-pet");
    let owner = ALLIANCE.to_string();
    shard.assert_call("debug_dismiss_pet", &[&owner]);
    shard.assert_call("debug_set_health", &[&owner, "0"]);
    shard.assert_call("debug_repop", &[&owner]);
    advance(&shard, 30);
    let rows = shard.query_rows(&format!(
        "SELECT dead FROM game_world_entity WHERE guid = {ALLIANCE}"
    ));
    assert_eq!(rows[0]["dead"], "false");
    assert!(support::live_pet_guid(&shard, ALLIANCE).is_none());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ghost_waiting_at_a_lost_node_goes_to_the_next_graveyard() {
    let (shard, instance_id) = started("arathi-lost-guide");
    set_node(&shard, instance_id, STABLES, 3);
    advance(&shard, 2);
    let guide = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {ALLIANCE_SPIRIT_GUIDE}"
    ));
    assert_eq!(guide.len(), 1, "the stables' guide stands");

    shard.assert_call("debug_set_health", &[&ALLIANCE.to_string(), "0"]);
    shard.assert_call("debug_repop", &[&ALLIANCE.to_string()]);
    assert_eq!(place(&shard, ALLIANCE), STABLES_GRAVEYARD);
    // The centers are 20.25 yards apart, but the gap between the bodies is under 20.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET y = 1134.75 WHERE guid = {ALLIANCE}"
    ));
    set_node(&shard, instance_id, STABLES, 2);

    assert!(shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {ALLIANCE_SPIRIT_GUIDE}"
        ))
        .is_empty());
    assert_eq!(
        place(&shard, ALLIANCE),
        ALLIANCE_GRAVEYARD,
        "no node is the Alliance's, so its start"
    );
    let waits = shard.query_rows(&format!(
        "SELECT awaits_resurrection FROM game_battleground_player WHERE character_guid = {ALLIANCE}"
    ));
    assert_eq!(waits[0]["awaits_resurrection"], "true");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn four_held_nodes_complete_the_control_quest_for_the_side() {
    let (shard, instance_id) = started("arathi-control");
    for quest in [8114u32, 8121] {
        shard.insert_row(
            "game_quest_template",
            &[("entry", &quest), ("title", &"Control fixture")],
        );
        shard.assert_call(
            "debug_grant_quest",
            &[&ALLIANCE.to_string(), &quest.to_string()],
        );
    }
    for node in 0..3 {
        set_node(&shard, instance_id, node, 3);
    }
    set_node(&shard, instance_id, 3, 1);
    advance(&shard, 61);
    let mut credits: Vec<u32> = shard
        .query_rows(&format!(
            "SELECT quest_entry FROM game_character_quest_event_credit \
             WHERE character_guid = {ALLIANCE}"
        ))
        .iter()
        .map(|row| number(row, "quest_entry"))
        .collect();
    credits.sort_unstable();
    assert_eq!(credits, [8114, 8121], "four bases held");
}

/// vmangos `ByteBuffer::appendPackGUID`: a mask of the non-zero bytes, then those bytes.
fn packed_guid(guid: u64) -> Vec<u8> {
    let mut packed = vec![0u8];
    for (index, byte) in guid.to_le_bytes().into_iter().enumerate() {
        if byte != 0 {
            packed[0] |= 1 << index;
            packed.push(byte);
        }
    }
    packed
}

/// A level 1 human Character of a new Account, in the world through a World Session.
fn world_session(shard: &Standalone) -> (ReducerConnection, u64) {
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"ARATHOR\"", &credentials, &credentials],
    );
    let account =
        shard.query_rows("SELECT id FROM game_account WHERE username = 'ARATHOR'")[0]["id"].clone();
    shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Arathor\"",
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
        &shard.query_rows("SELECT guid FROM game_character WHERE name = 'Arathor'")[0],
        "guid",
    );
    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
    (connection, guid)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ghost_can_query_and_queue_at_the_stables_spirit_guide() {
    const CMSG_BATTLEFIELD_PORT: u32 = 0x2d5;
    const MSG_MOVE_WORLDPORT_ACK: u32 = 0xdc;
    const CMSG_AREA_SPIRIT_HEALER_QUERY: u32 = 0x2e2;
    const CMSG_AREA_SPIRIT_HEALER_QUEUE: u32 = 0x2e3;
    const SMSG_AREA_SPIRIT_HEALER_TIME: u16 = 0x2e4;
    let (shard, instance) = started("arathi-guide-requests");
    set_node(&shard, instance, STABLES, 3);
    advance(&shard, 2);
    let (mut wire, guid) = world_session(&shard);
    shard.assert_call("debug_set_level", &[&guid.to_string(), "60"]);
    wire.call(
        "debug_queue_for_battleground",
        json!([guid, ARATHI_BASIN, false]),
    )
    .unwrap();
    let mut port = ARATHI_BASIN.to_le_bytes().to_vec();
    port.push(1);
    wire.call("native_world_receive", json!([CMSG_BATTLEFIELD_PORT, port]))
        .unwrap();
    wire.call("native_world_receive", json!([MSG_MOVE_WORLDPORT_ACK, []]))
        .unwrap();
    assert_eq!(place(&shard, guid), ALLIANCE_START);
    let guide: u64 = number(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {ALLIANCE_SPIRIT_GUIDE}"
        ))[0],
        "guid",
    );
    shard.assert_call("debug_set_health", &[&guid.to_string(), "0"]);
    let waiting = || {
        shard.query_rows(&format!("SELECT awaits_resurrection FROM game_battleground_player WHERE character_guid = {guid}"))[0]["awaits_resurrection"].clone()
    };
    assert_eq!(waiting(), "false");
    let request = guide.to_le_bytes();
    let reply = wire
        .call(
            "native_world_receive",
            json!([CMSG_AREA_SPIRIT_HEALER_QUERY, request]),
        )
        .unwrap();
    let timer = &reply
        .packets()
        .iter()
        .find(|p| p.opcode == Some(SMSG_AREA_SPIRIT_HEALER_TIME))
        .unwrap()
        .body;
    assert_eq!(timer[..8], request);
    let remaining = u32::from_le_bytes(timer[8..].try_into().unwrap());
    assert!((28_000..=30_000).contains(&remaining), "{remaining}");
    assert_eq!(waiting(), "false");
    wire.call(
        "native_world_receive",
        json!([CMSG_AREA_SPIRIT_HEALER_QUEUE, request]),
    )
    .unwrap();
    assert_eq!(waiting(), "true");
}
