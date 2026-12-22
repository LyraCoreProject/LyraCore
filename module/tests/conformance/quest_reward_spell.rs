// vmangos d9173eca Player::RewardQuest and Player::LearnQuestRewardedSpells.
use lyracore_package_delta::{
    fixture_ids::{FIXTURE_BLADE, FIXTURE_JERKY, SCENARIO_QUESTGIVER_ENTRY},
    packed_spell_effect_id,
};
use lyracore_shared::constants::npc_flags;
use lyracore_shared::spell::taxonomy::{
    A_MOD_STAT, A_PERIODIC_SELF_TRIGGER, E_ADD_HONOR, E_CREATE_ITEM, E_LEARN_SPELL, P_ITEM_ENTRY,
    P_STAT_ID, STAT_STR, T_AREA_ALLY, T_SELF, T_TARGET_ALLY,
};
use lyracore_test_support::{ReducerConnection, Standalone};

use super::buy_in_slot::request;
use super::{enter, fixture};

const TIMED_BUFF: u32 = 12521;
const QUEST: u32 = 5_091_300;
const ALLY_BUFF: u32 = 5_091_301;
const SELF_BUFF: u32 = 5_091_302;
const TEACHER: u32 = 5_091_303;
const FIRST_TAUGHT: u32 = 5_091_304;
const SECOND_TAUGHT: u32 = 5_091_305;
const CONJURER: u32 = 5_091_306;
const LATE_CONJURER: u32 = 5_091_307;

const CMSG_QUESTGIVER_REQUEST_REWARD: u32 = 0x18C;
const CMSG_QUESTGIVER_CHOOSE_REWARD: u32 = 0x18E;
const SMSG_QUESTGIVER_OFFER_REWARD: u16 = 0x18D;
const SMSG_QUESTGIVER_QUEST_COMPLETE: u16 = 0x191;
const SMSG_SPELL_GO: u16 = 0x132;

struct Stage {
    shard: Standalone,
    connection: ReducerConnection,
    character: u64,
    giver: u64,
}

fn stage(name: &str, reward_spell: u32, reward_spell_cast: u32) -> Stage {
    let (shard, character, _) = fixture(name);
    stage_character(shard, character, reward_spell, reward_spell_cast)
}

fn stage_character(
    shard: Standalone,
    character: u64,
    reward_spell: u32,
    reward_spell_cast: u32,
) -> Stage {
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    // The seeded chicken and wolf wander into the replies unless the creature cycle stops.
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call("debug_spawn_player_entity", &[&character.to_string()]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[
            &character.to_string(),
            &SCENARIO_QUESTGIVER_ENTRY.to_string(),
            "2.0",
        ],
    );
    let giver: u64 = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {SCENARIO_QUESTGIVER_ENTRY}"
        ))
        .iter()
        .map(|row| row["guid"].parse().unwrap())
        .max()
        .unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {}, faction_template = 35 WHERE guid = {giver}",
        npc_flags::QUESTGIVER
    ));
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &QUEST),
            ("quest_level", &2),
            ("title", &"Reward spell quest"),
            ("zone_or_sort", &12),
            ("reward_spell", &reward_spell),
            ("reward_spell_cast", &reward_spell_cast),
        ],
    );
    shard.insert_row(
        "game_creature_quest",
        &[
            ("id", &u64::from(QUEST)),
            ("creature_entry", &SCENARIO_QUESTGIVER_ENTRY),
            ("quest_entry", &QUEST),
            ("role", &1),
        ],
    );
    shard.assert_call(
        "debug_grant_quest",
        &[&character.to_string(), &QUEST.to_string()],
    );
    let mut connection = enter(&shard, character);
    connection.drain_packets();
    Stage {
        shard,
        connection,
        character,
        giver,
    }
}

fn spell(shard: &Standalone, spell_id: u32, effects: &[(u8, u8, u32)]) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &format!("Reward spell fixture {spell_id}")),
            ("school_mask", &1),
            ("range_yd", &30),
            ("duration_ms", &60_000),
            (
                "cast_time_ms",
                &if spell_id == TIMED_BUFF { 1000 } else { 0 },
            ),
            ("spell_level", &1),
            ("visual_id", &1),
        ],
    );
    for (index, &(kind, target, trigger_spell)) in effects.iter().enumerate() {
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell_id, index as u8)),
                ("spell_id", &spell_id),
                ("effect_index", &(index as u8)),
                ("kind", &kind),
                ("base_points", &5),
                ("target", &target),
                ("trigger_spell", &trigger_spell),
                ("p_0", &i32::from(STAT_STR)),
                ("p_0_kind", &P_STAT_ID),
            ],
        );
    }
}

pub(super) fn buff(shard: &Standalone, spell_id: u32, target: u8) {
    spell(shard, spell_id, &[(A_MOD_STAT, target, 0)]);
}

fn conjurer(shard: &Standalone) {
    spell(shard, CONJURER, &[]);
    creates_jerky(shard, CONJURER, 0);
}

fn creates_jerky(shard: &Standalone, spell_id: u32, index: u8) {
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell_id, index)),
            ("spell_id", &spell_id),
            ("effect_index", &index),
            ("kind", &E_CREATE_ITEM),
            ("base_points", &1),
            ("target", &T_TARGET_ALLY),
            ("p_0", &FIXTURE_JERKY),
            ("p_0_kind", &P_ITEM_ENTRY),
        ],
    );
}

fn owed(shard: &Standalone) -> usize {
    shard
        .query_rows("SELECT id FROM game_quest_reward_spell")
        .len()
}

fn conjurer_with(shard: &Standalone, change: &str) {
    conjurer(shard);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET {change} WHERE spell_id = {CONJURER}"
    ));
}

/// An Aura of 1.5 seconds that casts [`CONJURER`] after one.
fn late_conjurer(shard: &Standalone) {
    conjurer(shard);
    spell(
        shard,
        LATE_CONJURER,
        &[(A_PERIODIC_SELF_TRIGGER, T_TARGET_ALLY, CONJURER)],
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET duration_ms = 1500 WHERE spell_id = {LATE_CONJURER}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET period_ms = 1000 WHERE spell_id = {LATE_CONJURER}"
    ));
}

/// The reward creates five jerky, and the Character has 4 of a stack of 5 and `free` empty slots.
fn nearly_full_bags(shard: &Standalone, guid: u64, free: usize) {
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET base_points = 5 WHERE spell_id = {CONJURER}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 1 WHERE entry = {FIXTURE_BLADE}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 5 WHERE entry = {FIXTURE_JERKY}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {guid}"
    ));
    grant(shard, guid, FIXTURE_JERKY, "4");
    for _ in free..15 {
        grant(shard, guid, FIXTURE_BLADE, "1");
    }
}

fn grant(shard: &Standalone, guid: u64, entry: u32, count: &str) {
    shard.assert_call(
        "debug_grant_item",
        &[&guid.to_string(), &entry.to_string(), count],
    );
}

fn jerky_stacks(shard: &Standalone, guid: u64) -> Vec<u32> {
    let mut stacks: Vec<_> = shard
        .query_rows(&format!(
            "SELECT stack_count FROM game_item_instance WHERE owner_guid = {guid} AND entry = {FIXTURE_JERKY}"
        ))
        .iter()
        .map(|row| row["stack_count"].parse().unwrap())
        .collect();
    stacks.sort_unstable();
    stacks
}

fn drop_a_blade(shard: &Standalone, guid: u64) {
    let blade = shard.query_rows(&format!(
        "SELECT guid FROM game_item_instance WHERE owner_guid = {guid} AND entry = {FIXTURE_BLADE}"
    ))[0]["guid"]
        .clone();
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE guid = {blade}"
    ));
}

fn advance(connection: &mut ReducerConnection, millis: u32) {
    for _ in 0..millis.div_ceil(50) {
        connection
            .call("debug_advance_virtual_clock", serde_json::json!([50_000]))
            .unwrap();
    }
}

fn fill_buff_slots(shard: &Standalone, guid: u64) {
    shard.assert_call(
        "debug_fill_aura_slots",
        &[&guid.to_string(), "1", "false", "32"],
    );
}

fn free_buff_slots(shard: &Standalone, guid: u64) {
    shard.assert_sql(&format!("DELETE FROM game_aura WHERE target_guid = {guid}"));
}

fn turn_in(stage: &mut Stage) -> Vec<(u16, Vec<u8>)> {
    turn_in_quest(stage, QUEST)
}

fn turn_in_quest(stage: &mut Stage, quest: u32) -> Vec<(u16, Vec<u8>)> {
    let mut body = stage.giver.to_le_bytes().to_vec();
    body.extend(quest.to_le_bytes());
    body.extend(0u32.to_le_bytes());
    request(&mut stage.connection, CMSG_QUESTGIVER_CHOOSE_REWARD, body)
}

fn aura_casters(shard: &Standalone, target: u64, spell_id: u32) -> Vec<String> {
    shard
        .query_rows(&format!(
            "SELECT caster_guid FROM game_aura WHERE target_guid = {target} AND spell_id = {spell_id}"
        ))
        .into_iter()
        .map(|row| row["caster_guid"].clone())
        .collect()
}

fn jerky_owned_by(shard: &Standalone, owner: u64) -> usize {
    shard
        .query_rows(&format!(
            "SELECT guid FROM game_item_instance WHERE owner_guid = {owner} AND entry = {FIXTURE_JERKY}"
        ))
        .len()
}

fn knows(shard: &Standalone, character: u64, spell_id: u32) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT id FROM game_player_spell WHERE character_guid = {character} AND spell_id = {spell_id}"
        ))
        .is_empty()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_spell_credits_honor_to_the_character_without_a_kill() {
    const HONOR: u32 = 5_091_307;
    let mut stage = stage("quest-reward-honor", 0, HONOR);
    spell(&stage.shard, HONOR, &[(E_ADD_HONOR, T_TARGET_ALLY, 0)]);

    let replies = turn_in(&mut stage);

    assert!(replies.contains(&lyracore_protocol::codec::build_pvp_credit(5, 0, 0)));
    let rows = stage.shard.query_rows(
        "SELECT character_guid, today_honor, week_honor, today_honorable_kills, week_honorable_kills FROM game_character_honor",
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["character_guid"], stage.character.to_string());
    assert_eq!(rows[0]["today_honor"], "5");
    assert_eq!(rows[0]["week_honor"], "5");
    assert_eq!(rows[0]["today_honorable_kills"], "0");
    assert_eq!(rows[0]["week_honorable_kills"], "0");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_ally_buff_reward_lands_on_the_character_from_the_quest_giver() {
    let mut stage = stage("quest-reward-spell-ally-buff", ALLY_BUFF, 0);
    buff(&stage.shard, ALLY_BUFF, T_TARGET_ALLY);

    turn_in(&mut stage);

    assert_eq!(
        aura_casters(&stage.shard, stage.character, ALLY_BUFF),
        [stage.giver.to_string()]
    );
    assert!(aura_casters(&stage.shard, stage.giver, ALLY_BUFF).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_self_buff_reward_is_cast_by_the_character_on_itself() {
    let mut stage = stage("quest-reward-spell-self-buff", 0, SELF_BUFF);
    buff(&stage.shard, SELF_BUFF, T_SELF);

    turn_in(&mut stage);

    assert_eq!(
        aura_casters(&stage.shard, stage.character, SELF_BUFF),
        [stage.character.to_string()]
    );
    assert!(aura_casters(&stage.shard, stage.giver, SELF_BUFF).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reward_spell_with_two_learn_effects_teaches_both_spells() {
    let mut stage = stage("quest-reward-spell-learn", 0, TEACHER);
    buff(&stage.shard, FIRST_TAUGHT, T_SELF);
    buff(&stage.shard, SECOND_TAUGHT, T_SELF);
    spell(
        &stage.shard,
        TEACHER,
        &[
            (E_LEARN_SPELL, T_TARGET_ALLY, FIRST_TAUGHT),
            (E_LEARN_SPELL, T_TARGET_ALLY, SECOND_TAUGHT),
        ],
    );

    turn_in(&mut stage);

    assert!(knows(&stage.shard, stage.character, FIRST_TAUGHT));
    assert!(knows(&stage.shard, stage.character, SECOND_TAUGHT));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_offer_shows_the_reward_spell_and_the_turn_in_casts_the_reward_cast_spell() {
    let mut stage = stage("quest-reward-spell-display", ALLY_BUFF, SELF_BUFF);
    buff(&stage.shard, ALLY_BUFF, T_TARGET_ALLY);
    buff(&stage.shard, SELF_BUFF, T_SELF);

    let mut body = stage.giver.to_le_bytes().to_vec();
    body.extend(QUEST.to_le_bytes());
    let offer = request(&mut stage.connection, CMSG_QUESTGIVER_REQUEST_REWARD, body);
    assert_eq!(offer.len(), 1);
    assert_eq!(offer[0].0, SMSG_QUESTGIVER_OFFER_REWARD);
    let tail = &offer[0].1[offer[0].1.len() - 4..];
    assert_eq!(
        tail,
        ALLY_BUFF.to_le_bytes(),
        "the offer ends with RewSpell"
    );

    turn_in(&mut stage);

    assert_eq!(
        aura_casters(&stage.shard, stage.character, SELF_BUFF).len(),
        1
    );
    assert!(aura_casters(&stage.shard, stage.character, ALLY_BUFF).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_create_item_reward_cast_by_the_giver_fills_the_characters_bags() {
    let mut stage = stage("quest-reward-spell-create-item", 0, CONJURER);
    conjurer(&stage.shard);
    let carried = jerky_owned_by(&stage.shard, stage.character);

    turn_in(&mut stage);

    assert_eq!(jerky_owned_by(&stage.shard, stage.character), carried + 1);
    assert_eq!(jerky_owned_by(&stage.shard, stage.giver), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_quest_completion_is_sent_before_the_reward_spell_casts() {
    let mut stage = stage("quest-reward-spell-order", 0, SELF_BUFF);
    buff(&stage.shard, SELF_BUFF, T_SELF);

    let mut sent: Vec<u16> = turn_in(&mut stage)
        .into_iter()
        .map(|(opcode, _)| opcode)
        .collect();

    sent.retain(|opcode| [SMSG_QUESTGIVER_QUEST_COMPLETE, SMSG_SPELL_GO].contains(opcode));
    assert_eq!(sent, [SMSG_QUESTGIVER_QUEST_COMPLETE, SMSG_SPELL_GO]);
}

fn saved_quest(shard: &Standalone, guid: u64, entry: u32, display: u32, cast: u32, rewarded: bool) {
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &entry),
            ("quest_level", &2),
            ("title", &"Saved quest"),
            ("zone_or_sort", &12),
            ("reward_spell", &display),
            ("reward_spell_cast", &cast),
        ],
    );
    shard.assert_call(
        "debug_grant_quest",
        &[&guid.to_string(), &entry.to_string()],
    );
    if rewarded {
        shard.assert_sql(&format!(
            "UPDATE game_character_quest SET rewarded = true WHERE quest_entry = {entry}"
        ));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn login_recasts_only_rewarded_teachers_with_a_missing_lesson() {
    let (shard, guid, _) = fixture("quest-reward-recovery");
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    // Quest 6082 teaches Tame Beast, Call Pet and Dismiss Pet through spell 1579.
    for id in [1515, 883, 2641, 688, 697] {
        buff(&shard, id, T_SELF);
    }
    shard.assert_call("debug_learn_spell", &[&guid.to_string(), "1515"]);
    spell(
        &shard,
        1579,
        &[
            (E_LEARN_SPELL, T_TARGET_ALLY, 1515),
            (E_LEARN_SPELL, T_TARGET_ALLY, 883),
            (E_LEARN_SPELL, T_TARGET_ALLY, 2641),
        ],
    );
    saved_quest(&shard, guid, 6082, 0, 1579, true);
    spell(&shard, 7763, &[(E_LEARN_SPELL, T_TARGET_ALLY, 688)]);
    saved_quest(&shard, guid, 1470, 0, 7763, false);
    spell(&shard, 11520, &[(E_LEARN_SPELL, T_TARGET_ALLY, 697)]);
    saved_quest(&shard, guid, QUEST, 11520, 0, true);
    // The extra Aura would expose a redundant cast of the already-known lesson.
    spell(
        &shard,
        TEACHER,
        &[
            (E_LEARN_SPELL, T_TARGET_ALLY, 1515),
            (A_MOD_STAT, T_SELF, 0),
        ],
    );
    saved_quest(&shard, guid, QUEST + 1, 0, TEACHER, true);
    buff(&shard, SELF_BUFF, T_SELF);
    saved_quest(&shard, guid, QUEST + 2, 0, SELF_BUFF, true);

    let _connection = enter(&shard, guid);

    for id in [1515, 883, 2641] {
        assert!(knows(&shard, guid, id), "missing lesson {id}");
    }
    assert!(!knows(&shard, guid, 688));
    assert!(!knows(&shard, guid, 697));
    assert!(aura_casters(&shard, guid, TEACHER).is_empty());
    assert!(aura_casters(&shard, guid, SELF_BUFF).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn login_requires_the_first_rank_and_only_upgrades_a_known_specialization() {
    let (shard, guid, _) = fixture("quest-reward-ranks");
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    // A Weaponsmith can recover Master Swordsmith, but cannot also learn Armorsmith.
    for (id, previous, first, rank) in [
        (9787, 9785, 2018, 5),
        (9788, 9785, 2018, 5),
        (17039, 9787, 2018, 6),
        (10140, 10139, 5504, 7),
    ] {
        buff(&shard, id, T_SELF);
        shard.insert_row(
            "game_spell_chain",
            &[
                ("spell_id", &id),
                ("prev_spell", &previous),
                ("first_spell", &first),
                ("rank", &rank),
            ],
        );
    }
    // Learning 9787 also learns its predecessor. Login requires templates for
    // every learned spell when it checks competing specializations.
    buff(&shard, 9785, T_SELF);
    buff(&shard, 2018, T_SELF);
    for id in [2018, 9787] {
        shard.assert_call("debug_learn_spell", &[&guid.to_string(), &id.to_string()]);
    }
    // Create-info spells can be present without their templates in the
    // small fixture catalogue. The specialization scan checks every entry.
    for row in shard.query_rows(&format!(
        "SELECT spell_id FROM game_player_spell WHERE character_guid = {guid}"
    )) {
        let id = row["spell_id"].parse::<u32>().unwrap();
        if shard
            .query_rows(&format!(
                "SELECT spell_id FROM game_spell WHERE spell_id = {id}"
            ))
            .is_empty()
        {
            buff(&shard, id, T_SELF);
        }
    }
    for (entry, teacher, lesson) in [
        (5307, 17042, 17039),
        (5283, 9790, 9788),
        (7463, 10143, 10140),
    ] {
        spell(&shard, teacher, &[(E_LEARN_SPELL, T_TARGET_ALLY, lesson)]);
        saved_quest(&shard, guid, entry, 0, teacher, true);
    }

    let _connection = enter(&shard, guid);

    assert!(knows(&shard, guid, 17039));
    assert!(!knows(&shard, guid, 9788));
    assert!(!knows(&shard, guid, 10140));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn elder_reward_names_the_player_as_both_hit_and_selected_unit() {
    use lyracore_shared::spell::taxonomy::E_SCRIPTED;
    let mut stage = stage("elder-reward-bow", 0, 25716);
    spell(&stage.shard, 25716, &[(E_SCRIPTED, T_SELF, 0)]);
    let mut expected = Vec::new();
    for _ in 0..2 {
        lyracore_protocol::codec::write_packed_guid_u64(&mut expected, stage.character);
    }
    expected.extend(25716u32.to_le_bytes());
    expected.extend(0x100u16.to_le_bytes());
    expected.push(1);
    expected.extend(stage.character.to_le_bytes());
    expected.push(0);
    expected.extend(2u16.to_le_bytes());
    lyracore_protocol::codec::write_packed_guid_u64(&mut expected, stage.character);
    let packets = turn_in(&mut stage);
    assert!(packets.contains(&(SMSG_SPELL_GO, expected)), "{packets:?}");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn hex_of_weakness_reward_opens_shadow_at_the_priests_level_cap() {
    let (shard, _, account) = fixture("quest-shadow-skill");
    shard.insert_row(
        "game_start_position",
        &[
            ("race_class", &2053),
            ("race", &8),
            ("class", &5),
            ("map_id", &1),
            ("zone_id", &14),
            ("x", &-618.518),
            ("y", &-4251.67),
            ("z", &38.718),
            ("orientation", &0.0),
            ("display_id", &1478),
        ],
    );
    shard.assert_call("set_character_creation_rules", &["10", "10", "10", "0"]);
    // One imported playercreateinfo_spell link per Troll Priest starter skill, build 5875.
    super::skills::seed_starter_skills(
        &shard,
        8,
        5,
        &[
            (54, 198, 6, 128),
            (56, 585, 7, 1040),
            (95, 81, 6, 128),
            (109, 669, 10, 128),
            (162, 203, 6, 128),
            (183, 2382, 12, 1170),
            (228, 5009, 6, 128),
            (315, 7341, 10, 128),
            (415, 9078, 8, 128),
            (733, 20554, 9, 1170),
        ],
    );
    shard.assert_call(
        "create_character",
        &[
            &account,
            r#""Hexpriest""#,
            "8",
            "5",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    let guid: u64 = shard.query_rows("SELECT guid FROM game_character WHERE name = 'Hexpriest'")[0]
        ["guid"]
        .parse()
        .unwrap();
    let mut saved = shard
        .query_rows(&format!(
            "SELECT skill_line FROM game_player_skill WHERE character_guid = {guid}"
        ))
        .iter()
        .map(|row| row["skill_line"].parse::<u32>().unwrap())
        .collect::<Vec<_>>();
    saved.sort_unstable();
    assert_eq!(saved, [54, 56, 95, 109, 162, 183, 228, 315, 415, 733]);
    let mut stage = stage_character(shard, guid, 0, 19325);
    stage.shard.insert_row(
        "game_skill_ability",
        &[
            ("id", &10181),
            ("skill_line", &78),
            ("spell_id", &9035),
            ("race_mask", &128),
            ("class_mask", &16),
            ("acquire_method", &0),
        ],
    );
    stage.shard.insert_row(
        "game_skill_availability",
        &[
            ("id", &32),
            ("skill_line", &78),
            ("race_mask", &511),
            ("class_mask", &16),
            ("flags", &0x410),
        ],
    );
    buff(&stage.shard, 9035, T_SELF);
    spell(&stage.shard, 19325, &[(E_LEARN_SPELL, T_TARGET_ALLY, 9035)]);
    let updates = super::quest_turn_in::character_updates(&turn_in(&mut stage), guid);
    assert!(knows(&stage.shard, guid, 9035));
    assert!(
        updates
            .iter()
            .any(|fields| fields.get(&748) == Some(&78)
                && fields.get(&749) == Some(&(50 | 50 << 16))),
        "{updates:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_timed_triggered_reward_waits_for_its_cast_timer() {
    let mut stage = stage("quest-reward-timer", 0, TIMED_BUFF);
    buff(&stage.shard, TIMED_BUFF, T_SELF);
    let mut packets = turn_in(&mut stage);
    for _ in 0..19 {
        stage
            .connection
            .call("debug_advance_virtual_clock", serde_json::json!([50_000]))
            .unwrap();
    }
    packets.extend(super::buy_in_slot::delivered(&mut stage.connection));
    assert!(packets.iter().all(|p| p.0 != SMSG_SPELL_GO));
    assert!(aura_casters(&stage.shard, stage.character, TIMED_BUFF).is_empty());
    stage
        .connection
        .call("debug_advance_virtual_clock", serde_json::json!([50_000]))
        .unwrap();
    let packets = super::buy_in_slot::delivered_while(&mut stage.connection, vec![], |p| {
        p.iter().all(|p| p.0 != SMSG_SPELL_GO)
    });
    assert_eq!(packets.iter().filter(|p| p.0 == SMSG_SPELL_GO).count(), 1);
    assert_eq!(
        aura_casters(&stage.shard, stage.character, TIMED_BUFF),
        [stage.character.to_string()]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_timed_reward_that_a_logout_interrupts_is_cast_once_at_the_next_login() {
    let mut stage = stage("quest-reward-owed", 0, TIMED_BUFF);
    buff(&stage.shard, TIMED_BUFF, T_SELF);
    turn_in(&mut stage);
    let Stage {
        shard,
        connection,
        character,
        ..
    } = stage;
    assert!(aura_casters(&shard, character, TIMED_BUFF).is_empty());
    assert_eq!(owed(&shard), 1);

    drop(connection);
    let mut connection = enter(&shard, character);
    assert_eq!(
        aura_casters(&shard, character, TIMED_BUFF),
        [character.to_string()]
    );
    assert_eq!(owed(&shard), 0);

    connection.drain_packets();
    for _ in 0..21 {
        connection
            .call("debug_advance_virtual_clock", serde_json::json!([50_000]))
            .unwrap();
    }
    let packets = super::buy_in_slot::delivered(&mut connection);
    assert!(packets.iter().all(|p| p.0 != SMSG_SPELL_GO));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reward_item_that_does_not_fit_comes_at_a_login_with_room() {
    let mut stage = stage("quest-reward-owed-item", 0, CONJURER);
    conjurer(&stage.shard);
    let guid = stage.character;
    stage.shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 1 WHERE entry = {FIXTURE_BLADE} OR entry = {FIXTURE_JERKY}"
    ));
    stage.shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {guid}"
    ));
    for _ in 0..16 {
        stage.shard.assert_call(
            "debug_grant_item",
            &[&guid.to_string(), &FIXTURE_BLADE.to_string(), "1"],
        );
    }

    turn_in(&mut stage);
    let Stage {
        shard, connection, ..
    } = stage;
    assert_eq!(jerky_owned_by(&shard, guid), 0);
    assert_eq!(owed(&shard), 1);

    drop(connection);
    let connection = enter(&shard, guid);
    assert_eq!(owed(&shard), 1);

    let blade = shard.query_rows(&format!(
        "SELECT guid FROM game_item_instance WHERE owner_guid = {guid}"
    ))[0]["guid"]
        .clone();
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE guid = {blade}"
    ));
    drop(connection);
    let _connection = enter(&shard, guid);
    assert_eq!(jerky_owned_by(&shard, guid), 1);
    assert_eq!(owed(&shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reward_whose_character_dies_before_the_cast_ends_comes_at_a_later_login() {
    let mut stage = stage("quest-reward-owed-dead", 0, CONJURER);
    conjurer_with(&stage.shard, "cast_time_ms = 1000");
    let guid = stage.character;
    let carried = jerky_owned_by(&stage.shard, guid);
    turn_in(&mut stage);
    let Stage {
        shard,
        mut connection,
        ..
    } = stage;

    let life = |dead: bool, health: u32| {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET dead = {dead}, health = {health} WHERE guid = {guid}"
        ));
    };
    life(true, 0);
    advance(&mut connection, 1_050);
    assert_eq!(jerky_owned_by(&shard, guid), carried);
    assert_eq!(owed(&shard), 1);

    life(false, 1);
    drop(connection);
    let _connection = enter(&shard, guid);
    assert_eq!(jerky_owned_by(&shard, guid), carried + 1);
    assert_eq!(owed(&shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reward_in_flight_is_owed_until_it_lands() {
    let mut stage = stage("quest-reward-flight", 0, CONJURER);
    conjurer_with(&stage.shard, "speed_yps = 5.0");
    let guid = stage.character;
    let carried = jerky_owned_by(&stage.shard, guid);

    turn_in(&mut stage);
    assert_eq!(jerky_owned_by(&stage.shard, guid), carried);
    assert_eq!(owed(&stage.shard), 1);

    advance(&mut stage.connection, 2_000);
    assert_eq!(jerky_owned_by(&stage.shard, guid), carried + 1);
    assert_eq!(owed(&stage.shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reward_in_flight_at_a_login_is_paid_once() {
    let mut stage = stage("quest-reward-flight-login", 0, CONJURER);
    conjurer_with(&stage.shard, "speed_yps = 5.0");
    let guid = stage.character;
    let carried = jerky_owned_by(&stage.shard, guid);
    turn_in(&mut stage);
    let Stage {
        shard, connection, ..
    } = stage;
    assert_eq!(owed(&shard), 1);

    drop(connection);
    let mut connection = enter(&shard, guid);
    assert_eq!(jerky_owned_by(&shard, guid), carried + 1);
    assert_eq!(owed(&shard), 0);

    // The first missile still arrives, and finds the debt paid.
    advance(&mut connection, 2_000);
    assert_eq!(jerky_owned_by(&shard, guid), carried + 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reward_that_an_aura_triggers_is_owed_until_the_trigger_fires() {
    let mut stage = stage("quest-reward-trigger", 0, LATE_CONJURER);
    late_conjurer(&stage.shard);
    let guid = stage.character;
    let carried = jerky_owned_by(&stage.shard, guid);
    turn_in(&mut stage);
    let Stage {
        shard,
        mut connection,
        ..
    } = stage;
    assert_eq!(aura_casters(&shard, guid, LATE_CONJURER).len(), 1);
    assert_eq!(owed(&shard), 1);

    // What is left of the Aura is shorter than its interval, so the login casts it anew.
    advance(&mut connection, 750);
    drop(connection);
    let mut connection = enter(&shard, guid);
    assert_eq!(aura_casters(&shard, guid, LATE_CONJURER).len(), 1);
    assert_eq!(jerky_owned_by(&shard, guid), carried);
    assert_eq!(owed(&shard), 1);

    // So does its removal before the trigger.
    advance(&mut connection, 500);
    shard.assert_call(
        "debug_shed_spell_auras",
        &[&guid.to_string(), &LATE_CONJURER.to_string()],
    );
    assert!(aura_casters(&shard, guid, LATE_CONJURER).is_empty());
    advance(&mut connection, 50);
    assert_eq!(aura_casters(&shard, guid, LATE_CONJURER).len(), 1);
    assert_eq!(owed(&shard), 1);

    advance(&mut connection, 1_050);
    assert_eq!(jerky_owned_by(&shard, guid), carried + 1);
    assert_eq!(owed(&shard), 0);
    advance(&mut connection, 2_000);
    assert_eq!(jerky_owned_by(&shard, guid), carried + 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_owed_reward_that_teaches_and_gives_is_paid_once_at_login() {
    let mut stage = stage("quest-reward-teach-and-give", 0, TEACHER);
    buff(&stage.shard, FIRST_TAUGHT, T_SELF);
    spell(
        &stage.shard,
        TEACHER,
        &[(E_LEARN_SPELL, T_TARGET_ALLY, FIRST_TAUGHT)],
    );
    creates_jerky(&stage.shard, TEACHER, 1);
    stage.shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_time_ms = 1000 WHERE spell_id = {TEACHER}"
    ));
    let guid = stage.character;
    let carried = jerky_owned_by(&stage.shard, guid);
    turn_in(&mut stage);
    let Stage {
        shard, connection, ..
    } = stage;
    assert!(!knows(&shard, guid, FIRST_TAUGHT));

    drop(connection);
    let _connection = enter(&shard, guid);
    assert!(knows(&shard, guid, FIRST_TAUGHT));
    assert_eq!(jerky_owned_by(&shard, guid), carried + 1);
    assert_eq!(owed(&shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reward_that_fits_only_in_part_stays_owed_as_a_whole() {
    let mut stage = stage("quest-reward-part", 0, CONJURER);
    conjurer(&stage.shard);
    nearly_full_bags(&stage.shard, stage.character, 0);

    turn_in(&mut stage);
    assert_eq!(jerky_stacks(&stage.shard, stage.character), [4]);
    assert_eq!(owed(&stage.shard), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reward_whose_room_goes_while_it_flies_stays_owed_as_a_whole() {
    let mut stage = stage("quest-reward-flight-part", 0, CONJURER);
    conjurer_with(&stage.shard, "speed_yps = 5.0");
    let guid = stage.character;
    nearly_full_bags(&stage.shard, guid, 1);
    turn_in(&mut stage);
    let Stage {
        shard,
        mut connection,
        ..
    } = stage;

    grant(&shard, guid, FIXTURE_BLADE, "1");
    advance(&mut connection, 2_000);
    assert_eq!(jerky_stacks(&shard, guid), [4]);
    assert_eq!(owed(&shard), 1);

    drop_a_blade(&shard, guid);
    drop(connection);
    let mut connection = enter(&shard, guid);
    advance(&mut connection, 2_000);
    assert_eq!(jerky_stacks(&shard, guid), [4, 5]);
    assert_eq!(owed(&shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reward_that_an_aura_triggers_into_full_bags_stays_owed_as_a_whole() {
    let mut stage = stage("quest-reward-trigger-part", 0, LATE_CONJURER);
    late_conjurer(&stage.shard);
    let guid = stage.character;
    nearly_full_bags(&stage.shard, guid, 0);
    turn_in(&mut stage);
    let Stage {
        shard,
        mut connection,
        ..
    } = stage;

    advance(&mut connection, 2_000);
    assert!(aura_casters(&shard, guid, LATE_CONJURER).is_empty());
    assert_eq!(jerky_stacks(&shard, guid), [4]);
    assert_eq!(owed(&shard), 1);

    drop_a_blade(&shard, guid);
    drop(connection);
    let mut connection = enter(&shard, guid);
    advance(&mut connection, 1_050);
    assert_eq!(jerky_stacks(&shard, guid), [4, 5]);
    assert_eq!(owed(&shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_buff_that_the_character_refuses_stays_owed() {
    let mut stage = stage("quest-reward-refused-buff", 0, SELF_BUFF);
    buff(&stage.shard, SELF_BUFF, T_SELF);
    let guid = stage.character;
    fill_buff_slots(&stage.shard, guid);
    turn_in(&mut stage);
    let Stage {
        shard, connection, ..
    } = stage;
    assert!(aura_casters(&shard, guid, SELF_BUFF).is_empty());
    assert_eq!(owed(&shard), 1);

    free_buff_slots(&shard, guid);
    drop(connection);
    let _connection = enter(&shard, guid);
    assert_eq!(aura_casters(&shard, guid, SELF_BUFF).len(), 1);
    assert_eq!(owed(&shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_buff_refused_beside_honor_comes_later_without_the_honor() {
    let mut stage = stage("quest-reward-honor-and-buff", 0, SELF_BUFF);
    spell(
        &stage.shard,
        SELF_BUFF,
        &[
            (E_ADD_HONOR, T_TARGET_ALLY, 0),
            (A_MOD_STAT, T_TARGET_ALLY, 0),
        ],
    );
    let guid = stage.character;
    let honor = |shard: &Standalone| {
        shard.query_rows("SELECT today_honor FROM game_character_honor")[0]["today_honor"].clone()
    };
    fill_buff_slots(&stage.shard, guid);
    turn_in(&mut stage);
    let Stage {
        shard, connection, ..
    } = stage;
    assert_eq!(honor(&shard), "5");
    assert!(aura_casters(&shard, guid, SELF_BUFF).is_empty());
    assert_eq!(owed(&shard), 1);

    free_buff_slots(&shard, guid);
    drop(connection);
    let _connection = enter(&shard, guid);
    assert_eq!(aura_casters(&shard, guid, SELF_BUFF).len(), 1);
    assert_eq!(honor(&shard), "5");
    assert_eq!(owed(&shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_item_beside_an_aura_that_casts_the_rest_is_given_once() {
    let mut stage = stage("quest-reward-item-and-trigger", 0, LATE_CONJURER);
    late_conjurer(&stage.shard);
    creates_jerky(&stage.shard, LATE_CONJURER, 1);
    let guid = stage.character;
    let jerky = |shard: &Standalone| jerky_stacks(shard, guid).iter().sum::<u32>();
    let carried = jerky(&stage.shard);
    turn_in(&mut stage);
    let Stage {
        shard,
        mut connection,
        ..
    } = stage;
    assert_eq!(jerky(&shard), carried + 1);
    assert_eq!(owed(&shard), 1);

    advance(&mut connection, 750);
    drop(connection);
    let mut connection = enter(&shard, guid);
    assert_eq!(jerky(&shard), carried + 1);
    assert_eq!(owed(&shard), 1);

    advance(&mut connection, 1_050);
    assert_eq!(jerky(&shard), carried + 2);
    assert_eq!(owed(&shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn two_rewards_of_one_aura_that_triggers_come_one_after_the_other() {
    let mut stage = stage("quest-reward-trigger-twice", 0, LATE_CONJURER);
    late_conjurer(&stage.shard);
    let guid = stage.character;
    let jerky = |shard: &Standalone| jerky_stacks(shard, guid).iter().sum::<u32>();
    let carried = jerky(&stage.shard);
    stage.shard.insert_row(
        "game_quest_reward_spell",
        &[
            ("id", &900),
            ("character_guid", &guid),
            ("spell_id", &LATE_CONJURER),
            ("effects", &1),
        ],
    );
    turn_in(&mut stage);
    assert_eq!(owed(&stage.shard), 2);

    advance(&mut stage.connection, 1_050);
    assert_eq!(jerky(&stage.shard), carried + 1);
    assert_eq!(owed(&stage.shard), 1);

    // The first Aura ends after 1.5 seconds, and the second one takes a second to fire.
    advance(&mut stage.connection, 3_000);
    assert_eq!(jerky(&stage.shard), carried + 2);
    assert_eq!(owed(&stage.shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_buff_that_only_another_unit_refuses_is_paid() {
    const FRIENDS: u32 = 5_091_308;
    let mut stage = stage("quest-reward-area-buff", 0, SELF_BUFF);
    let (guid, giver) = (stage.character, stage.giver);
    buff(&stage.shard, SELF_BUFF, T_AREA_ALLY);
    stage.shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET radius_yd = 10.0 WHERE spell_id = {SELF_BUFF}"
    ));
    stage.shard.insert_row(
        "game_faction_template",
        &[
            ("id", &FRIENDS),
            ("faction", &FRIENDS),
            ("faction_group", &1),
            ("friend_group", &1),
        ],
    );
    for unit in [guid, giver] {
        stage.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {FRIENDS} WHERE guid = {unit}"
        ));
    }
    fill_buff_slots(&stage.shard, giver);
    turn_in(&mut stage);
    advance(&mut stage.connection, 500);
    assert_eq!(aura_casters(&stage.shard, guid, SELF_BUFF).len(), 1);
    assert!(aura_casters(&stage.shard, giver, SELF_BUFF).is_empty());
    assert_eq!(owed(&stage.shard), 0);

    // With free slots the giver takes it, so the first cast did reach the giver.
    free_buff_slots(&stage.shard, giver);
    let second = QUEST + 1;
    saved_quest(&stage.shard, guid, second, 0, SELF_BUFF, false);
    stage.shard.insert_row(
        "game_creature_quest",
        &[
            ("id", &u64::from(second)),
            ("creature_entry", &SCENARIO_QUESTGIVER_ENTRY),
            ("quest_entry", &second),
            ("role", &1),
        ],
    );
    turn_in_quest(&mut stage, second);
    advance(&mut stage.connection, 500);
    assert_eq!(aura_casters(&stage.shard, giver, SELF_BUFF).len(), 1);
}
