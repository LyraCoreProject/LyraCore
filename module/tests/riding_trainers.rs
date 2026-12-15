mod support;

use lyracore_package_delta::fixture_ids::{FIXTURE_REINS, PROFESSION_TRAINER_ENTRY};
use lyracore_shared::trainer::TrainerRefusal;
use serde_json::json;
use support::{actor, Standalone};

const HUMAN: u8 = 1;
const ORC: u8 = 2;
const WARRIOR: u8 = 1;
const OFFER: u32 = 5_093_001;
const TRAINER_TEMPLATE: u32 = 5_093_101;
const FIXTURE_FACTION: u32 = 50900;
const CMSG_TRAINER_LIST: u32 = 0x1b0;
const SMSG_TRAINER_LIST: u16 = 0x1b1;
const RIDING: u32 = 762;
const APPRENTICE_RIDING: u32 = 33388;
const JOURNEYMAN_RIDING: u32 = 33391;
const WOLF_RIDING: u32 = 149;
const HORSE_RIDING: u32 = 148;
const WOLF_ABILITY_ROW: u32 = 5_093_201;
const WOLF_RIDING_SPELL: u32 = 5_093_202;
const WARHORSE: u32 = 13819;
const DREADSTEED: u32 = 23161;

fn character(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_set_level", &["1", "60"]);
    shard.assert_call("debug_set_money", &["1", "1000000"]);
    shard
}

fn mount_trainer(name: &str) -> (Standalone, String) {
    let shard = character(name);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET trainer_type = {} WHERE entry = {PROFESSION_TRAINER_ENTRY}",
        lyracore_shared::trainer::trainer_type::MOUNTS
    ));
    shard.insert_row(
        "game_spell_effect",
        &[
            (
                "id",
                &lyracore_package_delta::packed_spell_effect_id(OFFER, 0),
            ),
            ("spell_id", &OFFER),
            ("kind", &lyracore_shared::spell::taxonomy::E_LEARN_SPELL),
            ("trigger_spell", &(OFFER + 1)),
        ],
    );
    shard.insert_row(
        "game_trainer_spell",
        &[
            ("id", &OFFER),
            ("trainer_entry", &PROFESSION_TRAINER_ENTRY),
            ("spell_id", &OFFER),
            ("cost", &10),
            ("required_level", &1),
            ("learn_skill_line", &0),
            ("learn_skill_cap", &75),
            ("required_skill", &0),
            ("required_skill_value", &0),
        ],
    );
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &PROFESSION_TRAINER_ENTRY.to_string(), "2"],
    );
    // Spawn 1 is the seeded trainer outside interaction range.
    let npc =
        lyracore_package_delta::packed_creature_spawn_guid(PROFESSION_TRAINER_ENTRY, 2).to_string();
    (shard, npc)
}

fn name_race(shard: &Standalone, race: u8) {
    shard.insert_row(
        "game_trainer_race",
        &[
            ("trainer_entry", &PROFESSION_TRAINER_ENTRY),
            ("race", &race),
        ],
    );
}

fn set_race(shard: &Standalone, race: u8) {
    let bytes = u32::from(race) | u32::from(WARRIOR) << 8;
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_0 = {bytes} WHERE guid = 1"
    ));
}

fn open_world(shard: &Standalone) -> support::ReducerConnection {
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();
    wire.drain_packets();
    wire
}

fn answers_with_a_list(wire: &mut support::ReducerConnection, npc: &str) -> bool {
    let npc: u64 = npc.parse().unwrap();
    wire.call(
        "native_world_receive",
        json!([CMSG_TRAINER_LIST, npc.to_le_bytes().to_vec()]),
    )
    .is_ok_and(|rows| {
        rows.packets()
            .iter()
            .any(|packet| packet.opcode == Some(SMSG_TRAINER_LIST))
    })
}

fn money(shard: &Standalone) -> u64 {
    shard.query_rows("SELECT money FROM game_world_entity WHERE guid = 1")[0]["money"]
        .parse()
        .unwrap()
}

fn knows(shard: &Standalone, spell: u32) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT spell_id FROM game_player_spell WHERE character_guid = 1 AND spell_id = {spell}"
        ))
        .is_empty()
}

fn refused_buy(shard: &Standalone, npc: &str) {
    let money_before = money(shard);
    let output = shard.call("gw_trainer_buy", &[&actor("1"), npc, &OFFER.to_string()]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!output.status.success(), "{text}");
    assert!(
        text.contains(TrainerRefusal::Unavailable.as_tag()),
        "{text}"
    );
    assert_eq!(money(shard), money_before);
    assert!(!knows(shard, OFFER + 1));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_mount_trainer_naming_a_race_lists_and_sells_only_to_that_race() {
    let (shard, npc) = mount_trainer("riding-trainer-race");
    let mut wire = open_world(&shard);

    set_race(&shard, HUMAN);
    assert!(
        answers_with_a_list(&mut wire, &npc),
        "a trainer that names no race serves every race"
    );

    name_race(&shard, ORC);
    assert!(!answers_with_a_list(&mut wire, &npc));
    refused_buy(&shard, &npc);

    shard.assert_sql(&format!("UPDATE game_creature_template SET trainer_race = {HUMAN} WHERE entry = {PROFESSION_TRAINER_ENTRY}"));
    assert!(answers_with_a_list(&mut wire, &npc));
    set_race(&shard, ORC);
    assert!(!answers_with_a_list(&mut wire, &npc));
    refused_buy(&shard, &npc);
    shard.assert_sql(&format!("UPDATE game_creature_template SET trainer_race = 0 WHERE entry = {PROFESSION_TRAINER_ENTRY}"));
    assert!(answers_with_a_list(&mut wire, &npc));
    shard.assert_call("gw_trainer_buy", &[&actor("1"), &npc, &OFFER.to_string()]);
    assert!(knows(&shard, OFFER + 1));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn an_exalted_character_of_another_race_is_served_by_a_mount_trainer_naming_a_race() {
    const EXALTED: i32 = 42_000;
    let (shard, npc) = mount_trainer("riding-trainer-exalted");
    name_race(&shard, ORC);
    shard.insert_row(
        "game_faction_template",
        &[("id", &TRAINER_TEMPLATE), ("faction", &FIXTURE_FACTION)],
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {TRAINER_TEMPLATE} WHERE guid = {npc}"
    ));
    let mut wire = open_world(&shard);
    set_race(&shard, HUMAN);

    shard.assert_call(
        "debug_grant_reputation",
        &[
            "1",
            &FIXTURE_FACTION.to_string(),
            &(EXALTED - 1).to_string(),
        ],
    );
    assert!(
        !answers_with_a_list(&mut wire, &npc),
        "one point short of Exalted"
    );
    refused_buy(&shard, &npc);

    shard.assert_call(
        "debug_grant_reputation",
        &["1", &FIXTURE_FACTION.to_string(), "1"],
    );
    assert!(answers_with_a_list(&mut wire, &npc));
    shard.assert_call("gw_trainer_buy", &[&actor("1"), &npc, &OFFER.to_string()]);
    assert!(knows(&shard, OFFER + 1));
}

fn riding(shard: &Standalone) -> Vec<(String, String)> {
    shard
        .query_rows(&format!(
            "SELECT current, max_rank FROM game_player_skill \
             WHERE character_guid = 1 AND skill_line = {RIDING}"
        ))
        .into_iter()
        .map(|row| (row["current"].clone(), row["max_rank"].clone()))
        .collect()
}

fn holds_skill(shard: &Standalone, line: u32) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT id FROM game_player_skill WHERE character_guid = 1 AND skill_line = {line}"
        ))
        .is_empty()
}

fn log_in(shard: &Standalone) {
    drop(open_world(shard));
}

fn epic_mount_item(shard: &Standalone) {
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET required_skill = {RIDING}, required_skill_rank = 150 \
         WHERE entry = {FIXTURE_REINS}"
    ));
    shard.assert_call("debug_grant_item", &["1", &FIXTURE_REINS.to_string(), "1"]);
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn an_old_racial_riding_line_becomes_apprentice_riding_at_login() {
    let shard = character("riding-old-line");
    shard.assert_call("debug_set_skill", &["1", &WOLF_RIDING.to_string(), "75"]);
    shard.assert_call("debug_set_skill", &["1", &HORSE_RIDING.to_string(), "75"]);
    assert!(riding(&shard).is_empty());
    shard.insert_row(
        "game_skill_ability",
        &[
            ("id", &WOLF_ABILITY_ROW),
            ("spell_id", &WOLF_RIDING_SPELL),
            ("skill_line", &WOLF_RIDING),
        ],
    );
    shard.assert_call("debug_learn_spell", &["1", &WOLF_RIDING_SPELL.to_string()]);

    log_in(&shard);

    assert_eq!(riding(&shard), [("75".to_string(), "75".to_string())]);
    assert!(!holds_skill(&shard, WOLF_RIDING));
    assert!(!holds_skill(&shard, HORSE_RIDING));
    assert!(
        !knows(&shard, WOLF_RIDING_SPELL),
        "a dropped line takes its spells"
    );
    assert!(knows(&shard, APPRENTICE_RIDING));
    assert!(!knows(&shard, JOURNEYMAN_RIDING));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_class_mount_spell_gives_apprentice_riding_at_login() {
    let shard = character("riding-class-mount");
    shard.assert_call("debug_learn_spell", &["1", &WARHORSE.to_string()]);

    log_in(&shard);

    assert_eq!(riding(&shard), [("75".to_string(), "75".to_string())]);
    assert!(knows(&shard, APPRENTICE_RIDING));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn an_epic_class_mount_spell_gives_journeyman_riding_at_login() {
    let shard = character("riding-epic-spell");
    shard.assert_call("debug_learn_spell", &["1", &WARHORSE.to_string()]);
    shard.assert_call("debug_learn_spell", &["1", &DREADSTEED.to_string()]);

    log_in(&shard);

    assert_eq!(riding(&shard), [("150".to_string(), "150".to_string())]);
    assert!(knows(&shard, JOURNEYMAN_RIDING));
    assert!(!knows(&shard, APPRENTICE_RIDING));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_rank_150_mount_item_in_the_bags_makes_the_converted_riding_journeyman() {
    let shard = character("riding-epic-item");
    shard.assert_call("debug_set_skill", &["1", &WOLF_RIDING.to_string(), "75"]);
    epic_mount_item(&shard);

    log_in(&shard);

    assert_eq!(riding(&shard), [("150".to_string(), "150".to_string())]);
    assert!(knows(&shard, JOURNEYMAN_RIDING));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn an_epic_mount_without_an_old_line_or_a_class_mount_converts_nothing_at_login() {
    let shard = character("riding-epic-alone");
    epic_mount_item(&shard);
    shard.assert_call("debug_learn_spell", &["1", &DREADSTEED.to_string()]);

    log_in(&shard);

    assert!(riding(&shard).is_empty());
    assert!(!knows(&shard, JOURNEYMAN_RIDING));
    assert!(!knows(&shard, APPRENTICE_RIDING));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_character_holding_riding_keeps_it_at_login_whatever_mounts_it_knows() {
    let shard = character("riding-held");
    shard.assert_call("debug_learn_spell", &["1", &WARHORSE.to_string()]);
    shard.assert_call("debug_learn_spell", &["1", &DREADSTEED.to_string()]);
    shard.assert_call("debug_learn_riding", &["1", "75"]);

    log_in(&shard);

    assert_eq!(riding(&shard), [("75".to_string(), "75".to_string())]);
    assert!(!knows(&shard, JOURNEYMAN_RIDING));
    assert!(!knows(&shard, APPRENTICE_RIDING));
}
