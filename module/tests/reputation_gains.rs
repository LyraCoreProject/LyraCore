//! Kill, spell and Aura reputation against vmangos d9173eca `Player::RewardReputation`,
//! `Player::CalculateReputationGain` and `Spell::EffectReputation`.
mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{A_FLAG, E_REPUTATION, P_FLAG, P_RAW, T_SELF};
use std::sync::atomic::{AtomicU64, Ordering};
use support::{number, Field, Standalone};

static NEXT_TAG_MEMBER_ID: AtomicU64 = AtomicU64::new(1);

const FIRST: u32 = 5_210_001;
const SECOND: u32 = 5_210_002;
const PARENT: u32 = 5_210_003;
const GROUP: u64 = 5_210_004;
const EVERY_GAIN: u32 = 5_210_005;
const FIRST_FACTION_GAIN: u32 = 5_210_006;
const GRANT: u32 = 5_210_007;
const LOSS: u32 = 5_210_008;
const RELATED: u32 = 5_210_011;
const CAPPED: u32 = 5_210_012;
// Spell.dbc aura kinds, which a flag Aura keeps in p1.
const SOURCE_REPUTATION_GAIN: i32 = 156;
const SOURCE_FACTION_REPUTATION_GAIN: i32 = 190;
const NEUTRAL: u8 = 3;
const EXALTED: u8 = 7;
const HUMAN: &str = "1";
const ORC: &str = "2";

/// One half of a reward row: the faction, its value, its highest paying rank and its team faction.
type Side = (u32, i32, u8, u32);
const NOTHING: Side = (0, 0, 0, 0);

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_kill_pays_its_reputation_until_the_rank_passes_the_cap() {
    let (shard, account) = realm("reputation-kill-cap");
    let killer = character(&shard, &account, "Killer", HUMAN);
    spawn(&shard, killer);
    reward(
        &shard,
        false,
        (FIRST, 40, NEUTRAL, 0),
        (SECOND, -15, EXALTED, 0),
    );
    shard.assert_call(
        "debug_grant_reputation",
        &[&killer.to_string(), &FIRST.to_string(), "2980"],
    );

    kill_tagged_wolf(&shard, killer, &[killer], None);

    assert_eq!(
        standing(&shard, killer, FIRST),
        Some(3020),
        "the rank before the kill is Neutral, so the whole gain lands"
    );
    assert_eq!(standing(&shard, killer, SECOND), Some(-15));

    kill_tagged_wolf(&shard, killer, &[killer], None);

    assert_eq!(standing(&shard, killer, FIRST), Some(3020));
    assert_eq!(standing(&shard, killer, SECOND), Some(-30));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_team_dependent_kill_pays_the_killers_side_and_its_team_faction_half() {
    let (shard, account) = realm("reputation-kill-team");
    let human = character(&shard, &account, "Human", HUMAN);
    let orc = character(&shard, &account, "Orc", ORC);
    spawn(&shard, human);
    spawn_beside(&shard, orc, human, 2.0);
    reward(
        &shard,
        true,
        (FIRST, 25, EXALTED, PARENT),
        (SECOND, 30, EXALTED, 0),
    );

    kill_tagged_wolf(&shard, human, &[human], None);
    kill_tagged_wolf(&shard, orc, &[orc], None);

    assert_eq!(standing(&shard, human, FIRST), Some(25));
    assert_eq!(standing(&shard, human, PARENT), Some(12));
    assert_eq!(standing(&shard, human, SECOND), None);
    assert_eq!(standing(&shard, orc, SECOND), Some(30));
    assert_eq!(standing(&shard, orc, FIRST), None);
    assert_eq!(standing(&shard, orc, PARENT), None);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_group_kill_pays_a_dead_member_whose_corpse_is_in_reach() {
    let (shard, account) = realm("reputation-kill-group");
    let killer = character(&shard, &account, "Killer", HUMAN);
    let near = character(&shard, &account, "Near", HUMAN);
    let fallen = character(&shard, &account, "Fallen", HUMAN);
    let far = character(&shard, &account, "Far", HUMAN);
    spawn(&shard, killer);
    spawn_beside(&shard, near, killer, 3.0);
    spawn_beside(&shard, fallen, killer, 4.0);
    spawn_beside(&shard, far, killer, 500.0);
    reward(&shard, false, (FIRST, 40, EXALTED, 0), NOTHING);
    group(&shard, &[killer, near, fallen, far]);
    shard.assert_call("debug_set_health", &[&fallen.to_string(), "0"]);
    shard.assert_call("debug_repop", &[&fallen.to_string()]);
    let (map_id, x, _, _) = position(&shard, killer);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = {map_id}, x = {} WHERE guid = {fallen}",
        x + 500.0
    ));

    kill_tagged_wolf(&shard, killer, &[killer, near, fallen, far], Some(GROUP));

    assert_eq!(standing(&shard, killer, FIRST), Some(40));
    assert_eq!(standing(&shard, near, FIRST), Some(40), "no group split");
    assert_eq!(standing(&shard, fallen, FIRST), Some(40));
    assert_eq!(standing(&shard, far, FIRST), None);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_group_with_no_one_alive_in_reach_is_paid_only_while_its_tagger_is_there() {
    let (shard, account) = realm("reputation-kill-no-living");
    let tagger = character(&shard, &account, "Tagger", HUMAN);
    let friend = character(&shard, &account, "Friend", HUMAN);
    spawn(&shard, tagger);
    spawn_beside(&shard, friend, tagger, 3.0);
    reward(&shard, false, (FIRST, 40, EXALTED, 0), NOTHING);
    group(&shard, &[tagger, friend]);

    let wolf = tagged_wolf(&shard, tagger, &[tagger, friend], Some(GROUP));
    for guid in [tagger, friend] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET dead = true WHERE guid = {guid}"
        ));
    }
    kill(&shard, tagger, wolf);

    assert_eq!(standing(&shard, tagger, FIRST), Some(40));
    assert_eq!(standing(&shard, friend, FIRST), Some(40));

    let wolf = tagged_wolf(&shard, tagger, &[tagger, friend], Some(GROUP));
    let (_, x, _, _) = position(&shard, tagger);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET dead = false, x = {} WHERE guid = {tagger}",
        x + 500.0
    ));
    kill(&shard, tagger, wolf);

    assert_eq!(standing(&shard, tagger, FIRST), Some(40));
    assert_eq!(standing(&shard, friend, FIRST), Some(40));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_grey_kill_pays_a_fifth_of_its_reputation() {
    let (shard, account) = realm("reputation-kill-grey");
    let killer = character(&shard, &account, "Killer", HUMAN);
    spawn(&shard, killer);
    reward(&shard, false, (FIRST, 100, EXALTED, 0), NOTHING);
    shard.assert_call("debug_set_level", &[&killer.to_string(), "60"]);

    kill_tagged_wolf(&shard, killer, &[killer], None);

    assert_eq!(standing(&shard, killer, FIRST), Some(20));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn both_reputation_gain_auras_raise_a_kill() {
    let (shard, account) = realm("reputation-kill-auras");
    let killer = character(&shard, &account, "Killer", HUMAN);
    spawn(&shard, killer);
    reward(
        &shard,
        false,
        (FIRST, 100, EXALTED, 0),
        (SECOND, 100, EXALTED, 0),
    );
    gain_auras(&shard, killer);

    kill_tagged_wolf(&shard, killer, &[killer], None);

    assert_eq!(standing(&shard, killer, FIRST), Some(135));
    assert_eq!(
        standing(&shard, killer, SECOND),
        Some(110),
        "the faction Aura names only the first faction"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn faction_rates_scale_kills_and_spell_losses_once_before_spillover() {
    let (shard, account) = realm("reputation-source-rates");
    let killer = character(&shard, &account, "Killer", HUMAN);
    spawn(&shard, killer);
    for faction in [FIRST, RELATED] {
        shard.insert_row(
            "game_reputation_reward_rate",
            &[
                ("faction", &faction),
                ("quest_rate", &0.0f32),
                ("creature_rate", &2.0f32),
                ("spell_rate", &0.5f32),
            ],
        );
    }
    reward(&shard, false, (FIRST, 100, EXALTED, PARENT), NOTHING);
    spillover(&shard, FIRST, [(RELATED, 0.5, EXALTED), (0, 0.0, 0)]);
    gain_auras(&shard, killer);

    kill_tagged_wolf(&shard, killer, &[killer], None);

    assert_eq!(standing(&shard, killer, FIRST), Some(270));
    assert_eq!(standing(&shard, killer, PARENT), Some(135));
    assert_eq!(standing(&shard, killer, RELATED), Some(135));

    spell(
        &shard,
        LOSS,
        0,
        &[
            ("kind", &E_REPUTATION),
            ("target", &T_SELF),
            ("base_points", &-50),
            ("p_0", &(FIRST as i32)),
            ("p_0_kind", &P_RAW),
        ],
    );
    cast(&shard, killer, LOSS);

    assert_eq!(standing(&shard, killer, FIRST), Some(245));
    assert_eq!(standing(&shard, killer, RELATED), Some(123));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_kill_spills_a_share_over_to_each_related_faction_whose_rank_allows_it() {
    let (shard, account) = realm("reputation-kill-spillover");
    let killer = character(&shard, &account, "Killer", HUMAN);
    spawn(&shard, killer);
    spillover(
        &shard,
        FIRST,
        [(RELATED, 0.5, EXALTED), (CAPPED, 0.25, NEUTRAL)],
    );
    spillover(&shard, SECOND, [(RELATED, 0.5, EXALTED), (0, 0.0, 0)]);
    spillover(&shard, PARENT, [(RELATED, 1.0, EXALTED), (0, 0.0, 0)]);
    reward(
        &shard,
        false,
        (FIRST, 40, EXALTED, PARENT),
        (SECOND, -25, EXALTED, 0),
    );
    shard.assert_call(
        "debug_grant_reputation",
        &[&killer.to_string(), &CAPPED.to_string(), "3000"],
    );

    kill_tagged_wolf(&shard, killer, &[killer], None);

    assert_eq!(standing(&shard, killer, FIRST), Some(40));
    assert_eq!(standing(&shard, killer, SECOND), Some(-25));
    assert_eq!(
        standing(&shard, killer, RELATED),
        Some(8),
        "+20 from the first and -12 from the second, cut toward zero; the team faction spills none"
    );
    assert_eq!(standing(&shard, killer, PARENT), Some(20));
    assert_eq!(
        standing(&shard, killer, CAPPED),
        Some(3000),
        "Friendly is above the slot's highest rank, Neutral"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reputation_spell_spills_over_and_the_debug_grant_does_not() {
    let (shard, account) = realm("reputation-spell-spillover");
    let caster = character(&shard, &account, "Caster", HUMAN);
    spawn(&shard, caster);
    spillover(&shard, FIRST, [(RELATED, 0.5, EXALTED), (0, 0.0, 0)]);
    spell(
        &shard,
        GRANT,
        0,
        &[
            ("kind", &E_REPUTATION),
            ("target", &T_SELF),
            ("base_points", &100),
            ("p_0", &(FIRST as i32)),
            ("p_0_kind", &P_RAW),
        ],
    );
    shard.assert_call(
        "debug_grant_reputation",
        &[&caster.to_string(), &FIRST.to_string(), "10"],
    );

    assert_eq!(standing(&shard, caster, RELATED), None);

    cast(&shard, caster, GRANT);

    assert_eq!(standing(&shard, caster, FIRST), Some(110));
    assert_eq!(standing(&shard, caster, RELATED), Some(50));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reputation_spell_takes_the_general_gain_aura_only_and_its_loss_none() {
    let (shard, account) = realm("reputation-spell");
    let caster = character(&shard, &account, "Caster", HUMAN);
    spawn(&shard, caster);
    gain_auras(&shard, caster);
    for (spell_id, points) in [(GRANT, 100), (LOSS, -50)] {
        spell(
            &shard,
            spell_id,
            0,
            &[
                ("kind", &E_REPUTATION),
                ("target", &T_SELF),
                ("base_points", &points),
                ("p_0", &(FIRST as i32)),
                ("p_0_kind", &P_RAW),
            ],
        );
    }

    cast(&shard, caster, GRANT);
    assert_eq!(standing(&shard, caster, FIRST), Some(110));

    cast(&shard, caster, LOSS);
    assert_eq!(standing(&shard, caster, FIRST), Some(60));
}

fn realm(name: &str) -> (Standalone, String) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"REPUTATION\"", &credentials, &credentials],
    );
    let account = shard.query_rows("SELECT id FROM game_account WHERE username = 'REPUTATION'")[0]
        ["id"]
        .clone();
    // No creature acts on the stopped clock; the seeded wolf goes so that a test's own is unique.
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    for table in ["game_creature_spawn", "game_world_entity"] {
        shard.assert_sql(&format!(
            "DELETE FROM {table} WHERE entry = {TEST_WOLF_ENTRY}"
        ));
    }
    for (reputation_index, faction_id) in (20..).zip([FIRST, SECOND, PARENT, RELATED, CAPPED]) {
        shard.insert_row(
            "game_faction",
            &[
                ("faction_id", &faction_id),
                ("reputation_index", &reputation_index),
            ],
        );
    }
    (shard, account)
}

fn character(shard: &Standalone, account: &str, name: &str, race: &str) -> u64 {
    shard.assert_call(
        "create_character",
        &[
            account,
            &format!("\"{name}\""),
            race,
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

fn spawn(shard: &Standalone, guid: u64) {
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
}

fn position(shard: &Standalone, guid: u64) -> (u32, f32, f32, f32) {
    let row = shard
        .query_rows(&format!(
            "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {guid}"
        ))
        .remove(0);
    (
        number(&row, "map_id"),
        number(&row, "x"),
        number(&row, "y"),
        number(&row, "z"),
    )
}

/// Brings `guid` into the world `offset` yards along +x from `anchor`, whatever its race's start.
fn spawn_beside(shard: &Standalone, guid: u64, anchor: u64, offset: f32) {
    let (map_id, x, y, z) = position(shard, anchor);
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = {map_id}, x = {}, y = {y}, z = {z} WHERE guid = {guid}",
        x + offset
    ));
    spawn(shard, guid);
}

fn group(shard: &Standalone, members: &[u64]) {
    shard.insert_row(
        "game_group",
        &[("group_id", &GROUP), ("leader_guid", &members[0])],
    );
    let no_identity = format!("0x{}", "00".repeat(32));
    for (id, character_guid) in (GROUP * 1_000..).zip(members) {
        shard.insert_row(
            "game_group_member",
            &[
                ("id", &id),
                ("group_id", &GROUP),
                ("character_guid", character_guid),
                ("owner_identity", &no_identity),
            ],
        );
    }
}

/// The test wolf's `game_creature_onkill_reputation` row: an Alliance half and a Horde half.
fn reward(shard: &Standalone, team_dependent: bool, alliance: Side, horde: Side) {
    shard.insert_row(
        "game_creature_onkill_reputation",
        &[
            ("creature_entry", &TEST_WOLF_ENTRY),
            ("team_dependent", &team_dependent),
            ("faction_1", &alliance.0),
            ("value_1", &alliance.1),
            ("max_rank_1", &alliance.2),
            ("team_faction_1", &alliance.3),
            ("faction_2", &horde.0),
            ("value_2", &horde.1),
            ("max_rank_2", &horde.2),
            ("team_faction_2", &horde.3),
        ],
    );
}

/// `faction`'s `game_reputation_spillover` row with two slots: the faction, its rate and its
/// highest rank.
fn spillover(shard: &Standalone, faction: u32, slots: [(u32, f32, u8); 2]) {
    let [first, second] = slots;
    shard.insert_row(
        "game_reputation_spillover",
        &[
            ("faction", &faction),
            ("faction_1", &first.0),
            ("rate_1", &first.1),
            ("max_rank_1", &first.2),
            ("faction_2", &second.0),
            ("rate_2", &second.1),
            ("max_rank_2", &second.2),
            ("faction_3", &0),
            ("rate_3", &0.0f32),
            ("max_rank_3", &0),
            ("faction_4", &0),
            ("rate_4", &0.0f32),
            ("max_rank_4", &0),
        ],
    );
}

fn kill_tagged_wolf(shard: &Standalone, killer: u64, tagged: &[u64], group_id: Option<u64>) {
    let wolf = tagged_wolf(shard, killer, tagged, group_id);
    kill(shard, killer, wolf);
}

fn kill(shard: &Standalone, killer: u64, creature: u64) {
    shard.assert_call(
        "debug_kill_creature",
        &[&killer.to_string(), &creature.to_string()],
    );
}

/// Spawns a level 1 test wolf beside `tagger` and tags it for `tagged`.
fn tagged_wolf(shard: &Standalone, tagger: u64, tagged: &[u64], group_id: Option<u64>) -> u64 {
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&tagger.to_string(), &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    let wolves = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND dead = false"
    ));
    assert_eq!(wolves.len(), 1, "the kill target must be unique");
    let wolf: u64 = number(&wolves[0], "guid");
    shard.insert_row(
        "game_creature_quest_tap",
        &[("creature_guid", &wolf), ("character_guid", &tagger)],
    );
    for character_guid in tagged {
        let id = NEXT_TAG_MEMBER_ID.fetch_add(1, Ordering::Relaxed);
        shard.insert_row(
            "game_creature_quest_tap_member",
            &[
                ("id", &id),
                ("creature_guid", &wolf),
                ("character_guid", character_guid),
            ],
        );
    }
    if let Some(group_id) = group_id {
        shard.insert_row(
            "game_creature_loot_tag_group",
            &[("creature_guid", &wolf), ("group_id", &group_id)],
        );
    }
    wolf
}

fn spell(shard: &Standalone, spell_id: u32, duration_ms: u32, effect: &[Field]) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &format!("Reputation fixture {spell_id}")),
            ("duration_ms", &duration_ms),
            ("spell_level", &1),
        ],
    );
    let id = packed_spell_effect_id(spell_id, 0);
    let mut fields: Vec<Field> = vec![("id", &id), ("spell_id", &spell_id)];
    fields.extend_from_slice(effect);
    shard.insert_row("game_spell_effect", &fields);
}

fn cast(shard: &Standalone, guid: u64, spell_id: u32) {
    shard.assert_call(
        "debug_force_cast",
        &[&guid.to_string(), &spell_id.to_string()],
    );
}

/// +10% on every gain, and +25% on a kill's gain with the first faction.
fn gain_auras(shard: &Standalone, guid: u64) {
    for (spell_id, points, faction, source) in [
        (EVERY_GAIN, 10, 0, SOURCE_REPUTATION_GAIN),
        (
            FIRST_FACTION_GAIN,
            25,
            FIRST as i32,
            SOURCE_FACTION_REPUTATION_GAIN,
        ),
    ] {
        let param_kind = if faction == 0 { P_FLAG } else { P_RAW };
        spell(
            shard,
            spell_id,
            900_000,
            &[
                ("kind", &A_FLAG),
                ("target", &T_SELF),
                ("base_points", &points),
                ("p_0", &faction),
                ("p_0_kind", &param_kind),
                ("p_1", &source),
            ],
        );
        cast(shard, guid, spell_id);
    }
}

fn standing(shard: &Standalone, guid: u64, faction_id: u32) -> Option<i32> {
    shard
        .query_rows(&format!(
            "SELECT standing FROM game_player_reputation \
             WHERE character_guid = {guid} AND faction_id = {faction_id}"
        ))
        .first()
        .map(|row| number(row, "standing"))
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_raid_corpse_pays_distant_group_members_only_in_the_same_dungeon_copy() {
    use lyracore_shared::constants::creature_traits::CORPSE_RAID;

    let (shard, account) = realm("reputation-raid-corpse");
    let killer = character(&shard, &account, "Killer", HUMAN);
    let far = character(&shard, &account, "Far", HUMAN);
    let other = character(&shard, &account, "Other", HUMAN);
    spawn(&shard, killer);
    spawn_beside(&shard, far, killer, 500.0);
    spawn_beside(&shard, other, killer, 3.0);
    reward(&shard, false, (FIRST, 40, EXALTED, 0), NOTHING);
    group(&shard, &[killer, far, other]);
    let wolf = tagged_wolf(&shard, killer, &[killer, far, other], Some(GROUP));
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET traits = {CORPSE_RAID} WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    for (guid, instance) in [(wolf, 1), (killer, 1), (far, 1), (other, 2)] {
        shard.assert_sql(&format!("UPDATE game_world_entity SET map_id = 36, instance_id = {instance} WHERE guid = {guid}"));
    }
    kill(&shard, killer, wolf);
    assert_eq!(standing(&shard, killer, FIRST), Some(40));
    assert_eq!(standing(&shard, far, FIRST), Some(40));
    assert_eq!(standing(&shard, other, FIRST), None);
}
