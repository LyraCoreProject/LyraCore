mod support;

use lyracore_package_delta::{packed_gameobject_spawn_guid, packed_spell_effect_id};
use lyracore_shared::spell::taxonomy::{E_CREATE_ITEM, T_SELF};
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

/// A Shard that can run Arathi Basin with one Character a side, on the virtual clock.
fn arathi(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.insert_row(
        "game_battleground_template",
        &[
            ("kind", &3),
            ("map_id", &ARATHI_BASIN),
            ("min_players_per_team", &1),
            ("max_players_per_team", &15),
            ("min_level", &20),
            ("max_level", &60),
            ("alliance_win_spell", &WIN_MARKS),
            ("alliance_lose_spell", &LOSE_MARKS),
            ("horde_win_spell", &WIN_MARKS),
            ("horde_lose_spell", &LOSE_MARKS),
            ("alliance_start_loc", &890),
            ("horde_start_loc", &889),
            ("alliance_start_o", &0.0),
            ("horde_start_o", &0.0),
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

fn open(shard: &Standalone, guid: u64, instance_id: u64, entry: u32) {
    let object = copy_of(shard, instance_id, entry);
    shard.assert_call(
        "debug_open_battleground_object",
        &[&guid.to_string(), &object["guid"]],
    );
}

fn place(shard: &Standalone, guid: u64) -> [f32; 3] {
    let rows = shard.query_rows(&format!(
        "SELECT x, y, z FROM game_world_entity WHERE guid = {guid}"
    ));
    ["x", "y", "z"].map(|axis| number(&rows[0], axis))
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
fn two_thousand_resources_win_and_marks_that_do_not_fit_come_by_mail() {
    let (shard, instance_id) = started("arathi-victory");
    for node in 0..5 {
        set_node(&shard, instance_id, node, 3);
    }
    shard.assert_call(
        "debug_set_battleground_score",
        &[&instance_id.to_string(), "1790", "0"],
    );
    advance(&shard, 1);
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
        "SELECT item_entry, item_stack_count, sender_entry, subject FROM game_mail \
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
