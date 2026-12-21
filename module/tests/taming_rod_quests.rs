// The taming rod quests against vmangos d9173eca: SpellAuras.cpp casts a rod's credit spell when its
// channel ends, and SpellEffects.cpp Spell::EffectQuestComplete meets the quest's event.
mod support;

use lyracore_package_delta::{fixture_ids::SCENARIO_QUESTGIVER_ENTRY, packed_spell_effect_id};
use lyracore_shared::quest::quest_role;
use lyracore_shared::spell::taxonomy::{
    A_CONTROL, A_PERIODIC_SELF_TRIGGER, A_PERIODIC_TRIGGER, CAST_FLAG_ALWAYS_HIT,
    CAST_FLAG_CHANNELED, E_DAMAGE, E_QUEST_COMPLETE, E_SCRIPTED, M_CHARM, P_MECHANIC, P_RAW,
    T_SELF, T_TARGET_ENEMY,
};
use serde_json::json;
use support::{number, ReducerConnection, Row, Standalone};

const BOAR: &str = "51008";
/// A two-second taming rod channel whose one trigger at its end casts `CREDIT`, as the importer
/// writes Tame Ice Claw Bear (19548).
const ROD: u32 = 5_170_001;
/// The rod's credit spell: a charm of the beast and the rod quest's event, as 19597 is.
const CREDIT: u32 = 5_170_002;
/// A spell whose one effect meets the rod quest's event for its caster.
const QUEST_EVENT: u32 = 5_170_003;
const QUEST: u32 = 5_170_010;
/// SPELL_ATTR_EX2_NO_ACTIVE_PETS and SPELL_ATTR_EX2_SPECIAL_TAMING_FLAG, as the rods carry.
const TAMING_ATTRIBUTES: u32 = 0x0001_0400;
const AURA_MOD_CHARM: i32 = 6;

type Field<'a> = (&'a str, &'a dyn std::fmt::Display);

fn seed_spell(shard: &Standalone, spell_id: u32, name: &str, columns: &[Field]) {
    let mut row: Vec<Field> = vec![("spell_id", &spell_id), ("name", &name), ("gcd_ms", &0)];
    row.extend_from_slice(columns);
    shard.insert_row("game_spell", &row);
}

fn seed_effect(shard: &Standalone, spell_id: u32, index: u8, columns: &[Field]) {
    let id = packed_spell_effect_id(spell_id, index);
    let mut row: Vec<Field> = vec![
        ("id", &id),
        ("spell_id", &spell_id),
        ("effect_index", &index),
    ];
    row.extend_from_slice(columns);
    shard.insert_row("game_spell_effect", &row);
}

fn seed_rod_spells(shard: &Standalone) {
    let channel = CAST_FLAG_CHANNELED | CAST_FLAG_ALWAYS_HIT;
    seed_spell(
        shard,
        ROD,
        "Taming rod fixture",
        &[
            ("duration_ms", &2_000),
            ("cast_flags", &channel),
            ("attributes_ex_2", &TAMING_ATTRIBUTES),
            ("range_yd", &30),
            ("is_negative", &true),
        ],
    );
    seed_effect(
        shard,
        ROD,
        0,
        &[
            ("kind", &A_PERIODIC_TRIGGER),
            ("target", &T_TARGET_ENEMY),
            ("period_ms", &2_000),
            ("trigger_spell", &CREDIT),
            ("p_0_kind", &P_RAW),
        ],
    );
    seed_spell(
        shard,
        CREDIT,
        "Taming rod credit fixture",
        &[
            ("duration_ms", &900_000),
            ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
            ("range_yd", &30),
            ("is_negative", &true),
        ],
    );
    seed_effect(
        shard,
        CREDIT,
        0,
        &[
            ("kind", &A_CONTROL),
            ("target", &T_TARGET_ENEMY),
            ("base_points", &20),
            ("p_0", &M_CHARM),
            ("p_0_kind", &P_MECHANIC),
            ("p_1", &AURA_MOD_CHARM),
        ],
    );
    for (spell_id, index) in [(CREDIT, 1), (QUEST_EVENT, 0)] {
        seed_effect(
            shard,
            spell_id,
            index,
            &[
                ("kind", &E_QUEST_COMPLETE),
                ("target", &T_SELF),
                ("p_0", &QUEST),
                ("p_0_kind", &P_RAW),
            ],
        );
    }
    seed_spell(shard, QUEST_EVENT, "Quest event fixture", &[]);
}

/// The rod quest: its event objective is the only one it has, and the scenario quest giver ends it.
fn seed_rod_quest(shard: &Standalone) {
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &QUEST),
            ("quest_level", &10),
            ("title", &"Taming rod quest"),
            ("zone_or_sort", &1),
        ],
    );
    shard.insert_row(
        "game_quest_event_requirement",
        &[("id", &u64::from(QUEST)), ("quest_entry", &QUEST)],
    );
    shard.insert_row(
        "game_creature_quest",
        &[
            ("id", &u64::from(QUEST)),
            ("creature_entry", &SCENARIO_QUESTGIVER_ENTRY),
            ("quest_entry", &QUEST),
            ("role", &quest_role::END),
        ],
    );
}

struct Hunter {
    shard: Standalone,
    connection: ReducerConnection,
    guid: u64,
}

/// A level 10 Hunter in the world on a native connection, on a clock only the test advances.
fn hunter(name: &str) -> Hunter {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    // The Dwarf Hunter shares the Human spawn and needs a valid home map at login.
    shard.insert_row(
        "game_map",
        &[("id", &0), ("map_type", &0), ("name", &"Eastern Kingdoms")],
    );
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"RODHUNTER\"", &credentials, &credentials],
    );
    let account = shard.query_rows("SELECT id FROM game_account WHERE username = 'RODHUNTER'")[0]
        ["id"]
        .clone();
    // Race 3 (Dwarf) with class 3 (Hunter); the remaining arguments are appearance.
    shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Rodhunter\"",
            "3",
            "3",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    let guid: u64 = number(
        &shard.query_rows("SELECT guid FROM game_character WHERE name = 'Rodhunter'")[0],
        "guid",
    );
    shard.assert_sql(&format!(
        "UPDATE game_character SET played_total_secs = 1 WHERE guid = {guid}"
    ));
    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
    shard.assert_call("debug_set_level", &[&guid.to_string(), "10"]);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = true WHERE guid = {guid}"
    ));
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    seed_rod_spells(&shard);
    seed_rod_quest(&shard);
    Hunter {
        shard,
        connection,
        guid,
    }
}

impl Hunter {
    fn wild_boar_at(&self, offset_yd: u32) -> u64 {
        self.spawn_at(BOAR, offset_yd)
    }

    fn spawn_at(&self, entry: &str, offset_yd: u32) -> u64 {
        let wild =
            format!("SELECT guid FROM game_world_entity WHERE entry = {entry} AND owner_guid = 0");
        let before = self.shard.query_rows(&wild);
        self.shard.assert_call(
            "debug_spawn_at_feet",
            &[&self.guid.to_string(), entry, &offset_yd.to_string()],
        );
        let added: Vec<Row> = self
            .shard
            .query_rows(&wild)
            .into_iter()
            .filter(|row| !before.contains(row))
            .collect();
        assert_eq!(added.len(), 1);
        number(&added[0], "guid")
    }

    fn take_quest(&self) {
        self.shard.assert_call(
            "debug_grant_quest",
            &[&self.guid.to_string(), &QUEST.to_string()],
        );
    }

    fn cast_at(&mut self, spell: u32, target: u64) {
        if let Err(error) = self
            .connection
            .call("debug_force_cast_at", json!([self.guid, spell, target]))
        {
            panic!("the cast of {spell} failed: {error}");
        }
    }

    /// Turns the rod quest in at `giver`; an incomplete quest is refused.
    fn turn_in(&mut self, giver: u64) -> Result<(), String> {
        self.connection
            .call("debug_turn_in_quest", json!([self.guid, giver, QUEST, 0]))
            .map(|_| ())
    }

    fn advance_seconds(&self, seconds: u32) {
        self.shard
            .assert_call("debug_advance_roll_batch", &[&(seconds * 20).to_string()]);
    }

    fn holds(&self, unit: u64, spell: u32) -> bool {
        !self
            .shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {unit} AND spell_id = {spell}"
            ))
            .is_empty()
    }

    fn has_quest_event(&self) -> bool {
        !self
            .shard
            .query_rows(&format!(
                "SELECT id FROM game_character_quest_event_credit WHERE character_guid = {} \
                 AND quest_entry = {QUEST}",
                self.guid
            ))
            .is_empty()
    }

    /// The units the Hunter charms.
    fn charmed(&self) -> Vec<u64> {
        self.shard
            .query_rows(&format!(
                "SELECT charmed_guid FROM game_charm WHERE charmer_guid = {}",
                self.guid
            ))
            .iter()
            .map(|row| number(row, "charmed_guid"))
            .collect()
    }
}

fn take_cast_quest(hunter: &Hunter, spell: u32, required: u32) {
    // Insert matching slots in reverse order to distinguish slot order from storage order.
    for index in [1u8, 0] {
        let id = QUEST + u32::from(1 - index);
        hunter.shard.insert_row(
            "game_quest_objective",
            &[
                ("id", &id),
                ("quest_entry", &QUEST),
                ("obj_index", &index),
                (
                    "kind",
                    &lyracore_shared::quest::objective_kind::KILL_CREATURE,
                ),
                ("target_entry", &BOAR.parse::<u32>().unwrap()),
                ("required_count", &required),
            ],
        );
        hunter.shard.insert_row(
            "game_quest_cast_objective",
            &[
                ("id", &id),
                ("quest_entry", &QUEST),
                ("obj_index", &index),
                ("spell_id", &spell),
            ],
        );
    }
    hunter.take_quest();
}

fn cast_counts(hunter: &Hunter) -> String {
    hunter.shard.query_rows(&format!(
        "SELECT counts FROM game_character_quest WHERE quest_entry = {QUEST}"
    ))[0]["counts"]
        .clone()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_rod_credit_spell_advances_only_the_first_matching_creature_slot() {
    let mut hunter = hunter("rod-cast-objective");
    take_cast_quest(&hunter, CREDIT, 1);
    let boar = hunter.wild_boar_at(25);
    hunter.cast_at(ROD, boar);
    assert_eq!(cast_counts(&hunter), "00");
    hunter.advance_seconds(3);
    assert_eq!(hunter.charmed(), [boar]);
    assert!(hunter.has_quest_event());
    assert_eq!(cast_counts(&hunter), "10");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_channel_spell_credits_its_creature_once_at_expiry() {
    let mut hunter = hunter("rod-channel-credit");
    take_cast_quest(&hunter, ROD, 2);
    let boar = hunter.wild_boar_at(25);
    hunter.cast_at(ROD, boar);
    hunter.advance_seconds(1);
    assert_eq!(cast_counts(&hunter), "00");
    hunter.advance_seconds(2);
    assert_eq!(cast_counts(&hunter), "10");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn cancelling_the_channel_leaves_its_creature_objective_unchanged() {
    let mut hunter = hunter("rod-channel-cancel");
    take_cast_quest(&hunter, ROD, 1);
    let boar = hunter.wild_boar_at(25);
    hunter.cast_at(ROD, boar);
    hunter.advance_seconds(1);
    assert!(hunter.holds(boar, ROD));
    hunter
        .shard
        .assert_call("debug_cancel_cast", &[&hunter.guid.to_string()]);
    hunter.advance_seconds(2);
    assert_eq!(cast_counts(&hunter), "00");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_channel_without_an_aura_credits_each_hit_creature_once_at_completion() {
    let mut hunter = hunter("quest-channel-no-aura");
    let bolt = 5_170_005;
    seed_spell(
        &hunter.shard,
        bolt,
        "Quest bolt",
        &[
            ("school_mask", &4),
            ("duration_ms", &2000),
            ("range_yd", &30),
            ("is_negative", &true),
            ("cast_flags", &(CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CHANNELED)),
        ],
    );
    for index in 0..2 {
        seed_effect(
            &hunter.shard,
            bolt,
            index,
            &[
                ("kind", &E_DAMAGE),
                ("target", &T_TARGET_ENEMY),
                ("base_points", &1),
            ],
        );
    }
    take_cast_quest(&hunter, bolt, 2);
    let boar = hunter.wild_boar_at(25);
    hunter.cast_at(bolt, boar);
    assert_eq!(cast_counts(&hunter), "00");
    hunter.advance_seconds(1);
    assert_eq!(cast_counts(&hunter), "00");
    hunter.advance_seconds(2);
    assert_eq!(cast_counts(&hunter), "10");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn two_damage_effects_on_one_creature_credit_one_cast_at_impact() {
    let mut hunter = hunter("quest-cast-impact");
    let bolt = 5_170_004;
    seed_spell(
        &hunter.shard,
        bolt,
        "Quest bolt",
        &[
            ("school_mask", &4),
            ("speed_yps", &10),
            ("range_yd", &30),
            ("is_negative", &true),
            ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
        ],
    );
    for index in 0..2 {
        seed_effect(
            &hunter.shard,
            bolt,
            index,
            &[
                ("kind", &E_DAMAGE),
                ("target", &T_TARGET_ENEMY),
                ("base_points", &1),
            ],
        );
    }
    take_cast_quest(&hunter, bolt, 2);
    let boar = hunter.wild_boar_at(25);
    hunter.cast_at(bolt, boar);
    assert_eq!(cast_counts(&hunter), "00");
    hunter.advance_seconds(3);
    assert_eq!(cast_counts(&hunter), "10");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_taming_rod_channel_that_runs_its_course_charms_the_beast_and_meets_the_quest_event() {
    let mut hunter = hunter("taming-rod-complete");
    hunter.take_quest();
    let giver = hunter.spawn_at(&SCENARIO_QUESTGIVER_ENTRY.to_string(), 2);
    // Far enough that the boar cannot reach the Hunter before the channel ends.
    let boar = hunter.wild_boar_at(25);
    assert!(
        hunter.turn_in(giver).is_err(),
        "the quest is incomplete before the rod is used"
    );

    hunter.cast_at(ROD, boar);
    assert!(hunter.holds(boar, ROD), "the rod's Aura sits on the beast");
    hunter.advance_seconds(1);
    assert!(
        !hunter.has_quest_event() && hunter.charmed().is_empty(),
        "nothing happens half way through the channel"
    );
    hunter.advance_seconds(2);

    assert_eq!(
        hunter.charmed(),
        [boar],
        "the channel's end charms the beast"
    );
    assert!(
        hunter.has_quest_event(),
        "the credit spell meets the rod quest's event"
    );
    if let Err(error) = hunter.turn_in(giver) {
        panic!("the quest is complete after the channel, but its turn-in failed: {error}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_rod_credit_aura_despawns_its_holder_on_the_first_pulse() {
    let mut hunter = hunter("taming-rod-despawn");
    hunter.take_quest();
    let boar = hunter.wild_boar_at(25);
    // Compress the imported ten-minute period to four seconds.
    seed_spell(&hunter.shard, 19614, "Despawn Caster", &[]);
    seed_effect(
        &hunter.shard,
        19614,
        0,
        &[("kind", &E_SCRIPTED), ("target", &T_SELF)],
    );
    seed_effect(
        &hunter.shard,
        CREDIT,
        2,
        &[
            ("kind", &A_PERIODIC_SELF_TRIGGER),
            ("target", &T_TARGET_ENEMY),
            ("period_ms", &4_000),
            ("trigger_spell", &19614),
        ],
    );
    hunter.cast_at(ROD, boar);
    hunter.advance_seconds(3);
    assert_eq!(hunter.charmed(), [boar]);
    hunter.advance_seconds(4);
    assert!(hunter.charmed().is_empty());
    assert!(hunter
        .shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE guid = {boar}"
        ))
        .is_empty());
    assert!(hunter.has_quest_event());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_taming_rod_channel_cut_short_neither_charms_the_beast_nor_meets_the_quest_event() {
    let mut hunter = hunter("taming-rod-cancelled");
    hunter.take_quest();
    let boar = hunter.wild_boar_at(25);

    hunter.cast_at(ROD, boar);
    hunter.advance_seconds(1);
    hunter
        .shard
        .assert_call("debug_cancel_cast", &[&hunter.guid.to_string()]);
    assert!(!hunter.holds(boar, ROD), "the cancel ends the channel");
    hunter.advance_seconds(2);

    assert!(hunter.charmed().is_empty());
    assert!(!hunter.has_quest_event());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_complete_effect_meets_no_event_without_the_quest_or_for_a_failed_quest() {
    let mut hunter = hunter("taming-rod-quest-event");
    let me = hunter.guid;

    hunter.cast_at(QUEST_EVENT, me);
    assert!(!hunter.has_quest_event(), "no credit without the quest");

    hunter.take_quest();
    hunter.cast_at(QUEST_EVENT, me);
    assert!(
        hunter.has_quest_event(),
        "the spell meets the event of a taken quest"
    );
    hunter.shard.assert_sql(&format!(
        "DELETE FROM game_character_quest_event_credit WHERE character_guid = {me}"
    ));
    hunter
        .shard
        .assert_call("debug_expire_quest", &[&me.to_string(), &QUEST.to_string()]);
    hunter.cast_at(QUEST_EVENT, me);
    assert!(!hunter.has_quest_event(), "no credit for a failed quest");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_flag_quest_effect_rewards_once_without_an_accepted_quest() {
    let mut hunter = hunter("quest-event-flag");
    let me = hunter.guid;
    let money = |hunter: &Hunter| {
        number::<u32>(
            &hunter.shard.query_rows(&format!(
                "SELECT money FROM game_world_entity WHERE guid = {me}"
            ))[0],
            "money",
        )
    };
    hunter.shard.insert_row(
        "game_quest_flags",
        &[("quest_entry", &QUEST), ("flags", &0x400u32)],
    );
    hunter.shard.assert_sql(&format!(
        "UPDATE game_quest_template SET min_level = 11, reward_money = 17 WHERE entry = {QUEST}"
    ));
    let before = money(&hunter);
    hunter.cast_at(QUEST_EVENT, me);
    assert_eq!(money(&hunter), before, "minimum level still applies");

    hunter.shard.assert_sql(&format!(
        "UPDATE game_quest_template SET min_level = 10 WHERE entry = {QUEST}"
    ));
    hunter.cast_at(QUEST_EVENT, me);
    assert_eq!(money(&hunter), before + 17);
    assert!(!hunter.has_quest_event(), "no log objective was credited");
    let rows = hunter.shard.query_rows(&format!(
        "SELECT rewarded FROM game_character_quest WHERE character_guid = {me} AND quest_entry = {QUEST}"
    ));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["rewarded"], "true");
    hunter.cast_at(QUEST_EVENT, me);
    assert_eq!(money(&hunter), before + 17, "a second effect cannot repay");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_complete_effect_needs_its_spell_focus_in_reach() {
    let mut hunter = hunter("taming-rod-quest-focus");
    let me = hunter.guid;
    hunter.take_quest();
    let effect = packed_spell_effect_id(QUEST_EVENT, 0);
    // No GameObject in the world is this spell focus.
    hunter.shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET p_1 = 5170020 WHERE id = {effect}"
    ));

    let refused = hunter
        .connection
        .call("debug_force_cast_at", json!([me, QUEST_EVENT, me]));

    assert!(refused.is_err(), "the cast needs its spell focus");
    assert!(!hunter.has_quest_event());
    hunter.shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET p_1 = 0 WHERE id = {effect}"
    ));
    hunter.cast_at(QUEST_EVENT, me);
    assert!(hunter.has_quest_event(), "without a spell focus it lands");
}
