mod support;

use std::io::Cursor;
use std::time::Duration;

use serde_json::json;
use support::{actor, number, poll_until, ReducerConnection, Row, Standalone, POLL_TIMEOUT};
use wow_world_messages::vanilla::{
    ClientMessage, SpellCastTargets, SpellCastTargets_SpellCastTargetFlags, CMSG_CAST_SPELL,
};

const HUNTER: &str = "1";
const BOAR: &str = "51008";
const TAME: &str = "50300";
/// `UNIT_FLAG_PET_RENAME`: the 1.12 client offers "Rename Pet" while the live pet carries it.
const PET_RENAME_FLAG: u32 = 0x10;
const PET_NAME_INVALID: &str = "PET_NAME_INVALID";

fn wild_boar(shard: &Standalone, owner: &str) -> String {
    let before = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {BOAR} AND owner_guid = 0"
    ));
    shard.assert_call("debug_spawn_at_feet", &[owner, BOAR, "5"]);
    let rows = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {BOAR} AND owner_guid = 0"
    ));
    let added: Vec<_> = rows
        .into_iter()
        .filter(|row| !before.contains(row))
        .collect();
    assert_eq!(added.len(), 1);
    added[0]["guid"].clone()
}

// `PetPresence` codes in `game_hunter_pet.presence`.
const DISMISSED: &str = "0";
const OUT: &str = "1";
const DEAD: &str = "2";
/// CMSG_PET_ACTION data 0x07000003: a command action carrying COMMAND_DISMISS.
const DISMISS: &str = "117440515";
/// CMSG_PET_ACTION data 0x07000000: a command action carrying COMMAND_STAY.
const STAY: &str = "117440512";

fn presence(shard: &Standalone) -> String {
    shard
        .query_rows("SELECT presence FROM game_hunter_pet WHERE owner_guid = 1")
        .remove(0)["presence"]
        .clone()
}

fn live_pet(shard: &Standalone) -> Option<Row> {
    let pet = support::live_pet_guid(shard, 1)?;
    shard
        .query_rows(&format!(
            "SELECT guid, owner_guid, entry, level, health, max_health, display_id FROM game_world_entity WHERE guid = {pet}"
        ))
        .pop()
}

/// Rewrites the fixture Tame Beast into an instant self-cast of `kind` with `points` as its amount.
fn rewrite_tame(shard: &Standalone, kind: u8, points: i32) {
    use lyracore_shared::spell::taxonomy::T_SELF;
    shard.assert_sql(&format!(
        "DELETE FROM game_spell_effect WHERE spell_id = {TAME} AND effect_index = 1"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_flags = 0, duration_ms = 0 WHERE spell_id = {TAME}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET kind = {kind}, target = {T_SELF}, p0 = 0, base_points = {points}, die_sides = 0 WHERE spell_id = {TAME}"
    ));
}

/// Call Pet is SPELL_EFFECT_SUMMON_PET with no creature entry.
fn make_tame_call_pet(shard: &Standalone) {
    rewrite_tame(shard, lyracore_shared::spell::taxonomy::E_SUMMON_PET, 0);
}

/// Revive Pet (982) returns the pet with 15 percent of its maximum health.
const REVIVE_PERCENT: u32 = 15;
const REVIVE_PET_SPELL: u64 = 982;
const DISMISS_PET_DRAIN: u32 = 50_000;

/// Dismiss Pet (2641) is SPELL_EFFECT_DISMISS_PET.
fn make_tame_dismiss_pet(shard: &Standalone) {
    rewrite_tame(shard, lyracore_shared::spell::taxonomy::E_DISMISS_PET, 0);
}

/// Dismiss Pet (2641) drains 50000 happiness from the caster's pet in effect 0, then dismisses it.
fn make_tame_dismiss_pet_with_drain(shard: &Standalone) {
    use lyracore_shared::spell::taxonomy::{E_DISMISS_PET, E_DRAIN_HAPPINESS, T_SELF};
    aim_tame_at_pet(shard, E_DRAIN_HAPPINESS, DISMISS_PET_DRAIN as i32);
    let dismiss_effect_id = (TAME.parse::<u64>().unwrap() << 2) | 1;
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &dismiss_effect_id),
            ("spell_id", &TAME),
            ("effect_index", &1u8),
            ("kind", &E_DISMISS_PET),
            ("target", &T_SELF),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn owner_death_retires_live_and_dead_summons_and_refunds_once_before_release() {
    use lyracore_package_delta::fixture_ids::FIXTURE_JERKY;
    for (name, kill_first) in [("owner-death-live", false), ("owner-death-dead", true)] {
        let shard = hunter(name);
        shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
        seed_pet_spells(&shard);
        cast_until_resolved(&shard, SUMMON_WOLF);
        let pet = support::live_pet_guid(&shard, 1).unwrap();
        shard.insert_row(
            "game_spell_reagent",
            &[
                ("id", &(u64::from(SUMMON_WOLF) << 3)),
                ("spell_id", &SUMMON_WOLF),
                ("item_entry", &FIXTURE_JERKY),
                ("count", &2),
            ],
        );
        let count = || {
            shard.query_rows(&format!("SELECT stack_count FROM game_item_instance WHERE owner_guid = 1 AND entry = {FIXTURE_JERKY}")).iter().map(|row|number::<u32>(row,"stack_count")).sum::<u32>()
        };
        let before = count();
        if kill_first {
            shard.assert_call("debug_kill_creature", &[HUNTER, &pet.to_string()]);
            assert_eq!(count(), before);
            assert!(pet_body(&shard, pet).is_some());
        }
        shard.assert_call("debug_set_health", &[HUNTER, "0"]);
        assert!(pet_body(&shard, pet).is_none());
        assert_eq!(count(), before + 2);
        advance_seconds(&shard, 2);
        assert_eq!(count(), before + 2);
    }
}

fn pet_body(shard: &Standalone, guid: u64) -> Option<Row> {
    shard.query_rows(&format!("SELECT health, dead, unit_flags, dynamic_flags FROM game_world_entity WHERE guid = {guid}")).pop()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn flat_resurrection_revives_hunter_pets_and_summons_on_their_original_guid() {
    use lyracore_shared::constants::unit_flags;
    use lyracore_shared::spell::taxonomy::{E_RESURRECT, P_FLAT_MANA, T_TARGET_ALLY};
    const RES: u32 = 5_143_103;
    for (name, saved) in [("res-hunter", true), ("res-summon", false)] {
        let shard = hunter(name);
        shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
        // The fixture reuses Tame Beast for Dismiss Pet without advancing the clock.
        shard.assert_sql(&format!(
            "UPDATE game_spell SET gcd_ms = 0 WHERE spell_id = {TAME}"
        ));
        if saved {
            let wild = wild_boar(&shard, HUNTER);
            shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
        } else {
            seed_pet_spells(&shard);
            cast_until_resolved(&shard, SUMMON_WOLF);
        }
        let pet = support::live_pet_guid(&shard, 1).unwrap();
        shard.assert_call("debug_kill_creature", &[HUNTER, &pet.to_string()]);
        make_tame_dismiss_pet(&shard);
        // Spell::CheckCast rejects Dismiss Pet before effect 102 can remove this corpse.
        assert_cast_refused(&shard, "the caster's pet is dead");
        let body = pet_body(&shard, pet).expect("Dismiss Pet leaves a targetable corpse");
        assert_eq!(body["dead"], "true");
        assert_eq!(body["health"], "0");
        assert_eq!(body["dynamic_flags"], "0");
        assert_eq!(
            number::<u32>(&body, "unit_flags") & (unit_flags::STUNNED | unit_flags::SKINNABLE),
            unit_flags::STUNNED
        );
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &RES),
                ("name", &"Resurrection"),
                ("range_yd", &30),
                ("gcd_ms", &0),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                (
                    "id",
                    &lyracore_package_delta::packed_spell_effect_id(RES, 0),
                ),
                ("spell_id", &RES),
                ("effect_index", &0),
                ("kind", &E_RESURRECT),
                ("target", &T_TARGET_ALLY),
                ("p_0_kind", &P_FLAT_MANA),
                ("base_points", &17),
            ],
        );
        shard.assert_call(
            "debug_force_cast_at",
            &[HUNTER, &RES.to_string(), &pet.to_string()],
        );
        assert_eq!(support::live_pet_guid(&shard, 1), Some(pet));
        let revived = pet_body(&shard, pet).unwrap();
        assert_eq!(revived["health"], "17");
        assert_eq!(
            number::<u32>(&revived, "unit_flags") & unit_flags::STUNNED,
            0
        );
        if saved {
            assert_eq!(presence(&shard), OUT);
        }
    }
}

fn pet_happiness(shard: &Standalone) -> u32 {
    number(
        &shard
            .query_rows("SELECT happiness FROM game_hunter_pet WHERE owner_guid = 1")
            .remove(0),
        "happiness",
    )
}

/// Rewrites the fixture Tame Beast into an instant cast of `kind` aimed at the caster's pet.
fn aim_tame_at_pet(shard: &Standalone, kind: u8, points: i32) {
    use lyracore_shared::spell::taxonomy::T_CASTER_PET;
    rewrite_tame(shard, kind, points);
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET target = {T_CASTER_PET} WHERE spell_id = {TAME}"
    ));
}

fn make_tame_revive_pet(shard: &Standalone) {
    rewrite_tame(
        shard,
        lyracore_shared::spell::taxonomy::E_REVIVE_PET,
        REVIVE_PERCENT as i32,
    );
}

fn cast_at_self(shard: &Standalone) {
    assert!(
        poll_until(POLL_TIMEOUT, || shard
            .call("debug_force_cast_at", &[HUNTER, TAME, HUNTER])
            .status
            .success()),
        "the cast must resolve after the global cooldown"
    );
}

fn assert_cast_refused(shard: &Standalone, reason: &str) {
    assert!(
        poll_until(POLL_TIMEOUT, || {
            let output = shard.call("debug_force_cast_at", &[HUNTER, TAME, HUNTER]);
            !output.status.success() && String::from_utf8_lossy(&output.stderr).contains(reason)
        }),
        "the cast must be refused because {reason}"
    );
}

fn saved_vitals(shard: &Standalone) -> (u32, u32) {
    let row = shard
        .query_rows("SELECT saved_health, saved_power FROM game_hunter_pet WHERE owner_guid = 1")
        .remove(0);
    (number(&row, "saved_health"), number(&row, "saved_power"))
}

/// Regeneration may add a little health between the build and the read, never a full heal.
fn assert_wounded(live: &Row, at_least: u32) {
    let health: u32 = number(live, "health");
    assert!(
        (at_least..number::<u32>(live, "max_health")).contains(&health),
        "health {health} is below {at_least} or a full heal in {live:?}"
    );
}

fn bind_session(shard: &Standalone) {
    let key = serde_json::to_string(&vec![7u8; 40]).unwrap();
    shard.assert_call(
        "establish_session",
        &[HUNTER, &key, r#"{"__identity__":"0x1"}"#],
    );
}

fn relog(shard: &Standalone) {
    shard.assert_call("debug_logout_character", &[HUNTER]);
    assert!(live_pet(shard).is_none(), "logout removes the live pet");
    shard.assert_call("gw_player_login", &[HUNTER, &actor(HUNTER)]);
}

fn hunter(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    // The fixture Hunter shares the Human Warrior spawn, so its login needs a valid home map.
    shard.insert_row(
        "game_map",
        &[("id", &0), ("map_type", &0), ("name", &"Eastern Kingdoms")],
    );
    shard.assert_sql("UPDATE game_character SET class = 3, level = 10 WHERE guid = 1");
    shard.assert_call("debug_spawn_player_entity", &[HUNTER]);
    shard.assert_call("debug_set_level", &[HUNTER, "60"]);
    shard
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn feed_pet_consumes_one_item_and_only_aura_ticks_raise_happiness_before_loyalty() {
    use lyracore_package_delta::fixture_ids::{EATING_SPELL, FIXTURE_JERKY};
    use lyracore_shared::packing::power_type::HAPPINESS;
    use lyracore_shared::spell::taxonomy::{
        A_PERIODIC_ENERGIZE, E_FEED_PET, P_POWER_TYPE, T_CASTER_PET,
    };

    let shard = hunter("hunter-pet-feeding");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    shard.assert_sql("UPDATE game_hunter_pet SET happiness = 610000 WHERE owner_guid = 1");
    rewrite_tame(&shard, E_FEED_PET, 0);
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET trigger_spell = {EATING_SPELL} WHERE spell_id = {TAME}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell SET duration_ms = 2000 WHERE spell_id = {EATING_SPELL}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET kind = {A_PERIODIC_ENERGIZE}, target = {T_CASTER_PET}, \
         period_ms = 1000, p0_kind = {P_POWER_TYPE}, p0 = {HAPPINESS} WHERE spell_id = {EATING_SPELL}"
    ));
    shard.assert_call(
        "debug_grant_item",
        &[HUNTER, &FIXTURE_JERKY.to_string(), "2"],
    );
    let food_query = format!(
        "SELECT slot, stack_count FROM game_item_instance WHERE owner_guid = 1 AND entry = {FIXTURE_JERKY}"
    );
    let slot = shard.query_rows(&food_query)[0]["slot"].clone();
    let feed = || shard.assert_call("gw_cast_item_target", &[&actor(HUNTER), TAME, &slot]);
    feed();
    assert_eq!(shard.query_rows(&food_query)[0]["stack_count"], "1");
    assert_eq!(pet_happiness(&shard), 610_000);
    for expected in [645_000, 680_000, 680_000] {
        shard.assert_call("debug_advance_roll_batch", &["20"]);
        assert_eq!(pet_happiness(&shard), expected);
        let protocol =
            shard.query_rows("SELECT happiness FROM game_hunter_pet_protocol WHERE owner_guid = 1");
        assert_eq!(number::<u32>(&protocol[0], "happiness"), expected);
    }
    // At 12 seconds the pet is still happy after one 7.5-second loss.
    shard.assert_call("debug_advance_roll_batch", &["180"]);
    assert_eq!(pet_happiness(&shard), 671_250);
    let saved =
        shard.query_rows("SELECT loyalty_progress FROM game_hunter_pet WHERE owner_guid = 1");
    assert_eq!(saved[0]["loyalty_progress"], "1020");

    shard.assert_sql("UPDATE game_hunter_pet SET happiness = 1040000 WHERE owner_guid = 1");
    feed();
    assert!(shard.query_rows(&food_query).is_empty());
    shard.assert_call("debug_advance_roll_batch", &["40"]);
    assert_eq!(pet_happiness(&shard), 1_050_000);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_kill_that_reaches_the_owner_level_awards_loyalty_at_the_new_level() {
    let shard = hunter("hunter-pet-kill-loyalty");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call("debug_set_level", &[HUNTER, "11"]);
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 10 WHERE guid = {wild}"
    ));
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    shard.assert_sql("UPDATE game_hunter_pet SET pet_xp = 1899 WHERE owner_guid = 1");
    // A wounded pet with no imported row must take unscaled warrior health.
    shard.assert_sql("DELETE FROM game_pet_level_stats WHERE level = 11");
    let hunter_pet = support::live_pet_guid(&shard, 1).unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 1 WHERE guid = {hunter_pet}"
    ));
    let prey = wild_boar(&shard, HUNTER);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 11 WHERE guid = {prey}"
    ));
    for table in ["game_creature_quest_tap", "game_creature_quest_tap_member"] {
        shard.insert_row(
            table,
            &[("creature_guid", &prey), ("character_guid", &1u64)],
        );
    }
    shard.assert_call("debug_kill_creature", &[HUNTER, &prey]);
    let rows = shard.query_rows(
        "SELECT level, pet_xp, loyalty_progress FROM game_hunter_pet WHERE owner_guid = 1",
    );
    assert_eq!(rows[0]["level"], "11");
    assert_eq!(rows[0]["pet_xp"], "0");
    let live = live_pet(&shard).unwrap();
    assert_eq!(live["level"], "11");
    assert_eq!(number::<u32>(&live, "max_health"), 222);
    assert_eq!(live["health"], live["max_health"]);
    // At level 11 the bonus falls from 14 to 13.
    assert_eq!(rows[0]["loyalty_progress"], "1013");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn simultaneous_care_uses_the_new_happiness_band_before_scaling_loyalty() {
    let shard = hunter("hunter-pet-loyalty-gain");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    shard.assert_call(
        "set_package_config",
        &[r#""pets""#, r#""Rate.Loyalty""#, r#""1.5""#, "true"],
    );
    shard.assert_sql(
        "UPDATE game_hunter_pet SET happiness = 735999, loyalty_progress = 5365 WHERE owner_guid = 1",
    );
    let loyalty = || {
        let rows = shard.query_rows(
            "SELECT loyalty_level, loyalty_progress FROM game_hunter_pet WHERE owner_guid = 1",
        );
        (
            number::<u8>(&rows[0], "loyalty_level"),
            number::<u32>(&rows[0], "loyalty_progress"),
        )
    };

    // Four happy ticks earn 30 each. At 60 seconds the eighth loss makes the pet content.
    shard.assert_call("debug_advance_roll_batch", &["1199"]);
    assert_eq!(loyalty(), (1, 5_485));
    shard.assert_call("debug_advance_roll_batch", &["1"]);
    assert_eq!(pet_happiness(&shard), 665_999);
    assert_eq!(loyalty(), (1, 5_500));
    shard.assert_call("debug_advance_roll_batch", &["240"]);
    assert_eq!(loyalty(), (2, 4_500));
    let protocol =
        shard.query_rows("SELECT loyalty_level FROM game_hunter_pet_protocol WHERE owner_guid = 1");
    assert_eq!(protocol[0]["loyalty_level"], "2");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_unhappy_rebellious_pet_stays_at_zero_and_leaves_on_the_next_loss() {
    let shard = hunter("hunter-pet-loyalty-loss");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    shard.assert_sql("UPDATE game_hunter_pet SET loyalty_progress = 20 WHERE owner_guid = 1");
    shard.assert_call("debug_advance_roll_batch", &["240"]);
    let saved =
        shard.query_rows("SELECT loyalty_progress FROM game_hunter_pet WHERE owner_guid = 1");
    assert_eq!(saved[0]["loyalty_progress"], "0");
    assert!(live_pet(&shard).is_some());
    shard.assert_call("debug_advance_roll_batch", &["240"]);
    assert!(live_pet(&shard).is_none());
    for table in ["game_hunter_pet", "game_hunter_pet_protocol"] {
        assert!(shard
            .query_rows(&format!("SELECT pet_id FROM {table} WHERE owner_guid = 1"))
            .is_empty());
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn tame_and_dismiss_keep_one_durable_identity_and_a_second_tame_is_refused() {
    let shard = hunter("hunter-pet-lifetime");
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    let hunter_pet = support::live_pet_guid(&shard, 1).unwrap();
    let pet = hunter_pet.to_string();
    assert!(shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE guid = {wild}"
        ))
        .is_empty());
    let live = shard.query_rows(&format!(
        "SELECT owner_guid, entry FROM game_world_entity WHERE guid = {pet}"
    ));
    assert_eq!(live.len(), 1);
    assert_eq!(live[0]["owner_guid"], HUNTER);
    assert_eq!(live[0]["entry"], BOAR);
    let identities =
        shard.query_rows("SELECT pet_id, creature_entry FROM game_hunter_pet WHERE owner_guid = 1");
    assert_eq!(identities.len(), 1);
    let spawn = shard.query_rows(&format!(
        "SELECT respawn_at, despawn_at FROM game_creature_spawn WHERE guid = {wild}"
    ));
    assert_eq!(spawn.len(), 1, "taming preserves the authored spawn");
    let respawn = spacetimedb::Timestamp::parse_from_rfc3339(&spawn[0]["respawn_at"])
        .expect("respawn timestamp")
        .to_micros_since_unix_epoch();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros() as i64;
    assert!(
        (now..now + 600_000_000).contains(&respawn),
        "taming rearms a finite future respawn"
    );
    let despawn = spacetimedb::Timestamp::parse_from_rfc3339(&spawn[0]["despawn_at"])
        .expect("despawn timestamp")
        .to_micros_since_unix_epoch();
    assert!(
        despawn > now + 100 * 365 * 86_400 * 1_000_000,
        "taming disarms the despawn timer"
    );
    let protocol =
        shard.query_rows("SELECT live_pet_guid FROM game_hunter_pet_protocol WHERE owner_guid = 1");
    assert_eq!(number::<u64>(&protocol[0], "live_pet_guid"), hunter_pet);

    shard.assert_call("debug_dismiss_pet", &[HUNTER]);
    for table in ["game_world_entity", "game_live_pet_kind"] {
        let key = if table == "game_live_pet_kind" {
            "pet_guid"
        } else {
            "guid"
        };
        assert!(
            shard
                .query_rows(&format!("SELECT * FROM {table} WHERE {key} = {pet}"))
                .is_empty(),
            "{table} retains the dismissed pet"
        );
    }
    assert!(shard
        .query_rows("SELECT * FROM game_pet_command WHERE owner_guid = 1")
        .is_empty());
    assert_eq!(
        shard.query_rows("SELECT pet_id, creature_entry FROM game_hunter_pet WHERE owner_guid = 1"),
        identities
    );

    assert_eq!(presence(&shard), DISMISSED);

    let replacement = wild_boar(&shard, HUNTER);
    assert!(
        poll_until(POLL_TIMEOUT, || {
            let output = shard.call("debug_force_cast_at", &[HUNTER, TAME, &replacement]);
            !output.status.success()
                && String::from_utf8_lossy(&output.stderr).contains("already has a pet")
        }),
        "a Hunter with a durable pet cannot tame another"
    );
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT owner_guid FROM game_world_entity WHERE guid = {replacement}"
        ))[0]["owner_guid"],
        "0"
    );
    assert!(live_pet(&shard).is_none());
    assert_eq!(
        shard.query_rows("SELECT pet_id, creature_entry FROM game_hunter_pet WHERE owner_guid = 1"),
        identities
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn call_pet_builds_the_dismissed_pet_from_its_durable_identity() {
    let shard = hunter("hunter-pet-call");
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    let tamed_display = live_pet(&shard).expect("tamed pet")["display_id"].clone();
    let hunter_pet = support::live_pet_guid(&shard, 1).unwrap();
    assert!(rename(&shard, HUNTER, hunter_pet, "Fang").status.success());
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 7 WHERE guid = {hunter_pet}"
    ));
    shard.assert_call("debug_dismiss_pet", &[HUNTER]);
    let saved_health = saved_vitals(&shard).0;
    assert!(
        saved_health >= 7,
        "a dismiss saves the wounded pet's health"
    );
    shard.assert_sql(
        "UPDATE game_hunter_pet SET level = 12, loyalty_level = 3, happiness = 700000 WHERE owner_guid = 1",
    );

    make_tame_call_pet(&shard);
    cast_at_self(&shard);
    let live = live_pet(&shard).expect("Call Pet builds the live pet");
    assert_eq!(live["owner_guid"], HUNTER);
    assert_eq!(live["entry"], BOAR);
    assert_eq!(live["level"], "12");
    assert_wounded(&live, saved_health);
    assert!(
        saved_vitals(&shard).0 >= saved_health,
        "the built pet keeps a saved health"
    );
    let called = number::<u64>(&live, "guid");
    assert_ne!(called, hunter_pet);
    assert_eq!(live["display_id"], tamed_display);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT hunter_pet_id FROM game_live_pet_kind WHERE pet_guid = {called}"
        ))[0]["hunter_pet_id"],
        shard.query_rows("SELECT pet_id FROM game_hunter_pet WHERE owner_guid = 1")[0]["pet_id"]
    );
    let protocol = shard
        .query_rows(
            "SELECT live_pet_guid, name, level, loyalty_level, happiness FROM game_hunter_pet_protocol WHERE owner_guid = 1",
        )
        .remove(0);
    assert_eq!(number::<u64>(&protocol, "live_pet_guid"), called);
    assert_eq!(protocol["name"], "Fang");
    assert_eq!(protocol["level"], "12");
    assert_eq!(protocol["loyalty_level"], "3");
    assert_eq!(protocol["happiness"], "700000");
    assert_eq!(live_pet_flags(&shard) & PET_RENAME_FLAG, 0);
    assert_eq!(presence(&shard), OUT);

    assert_cast_refused(&shard, "already has a pet");
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE owner_guid = {HUNTER}"
            ))
            .len(),
        1,
        "a refused Call Pet adds nothing"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn dismiss_pet_dismisses_the_live_pet_and_call_pet_brings_it_back() {
    let shard = hunter("hunter-pet-dismiss-spell");
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    let identities =
        shard.query_rows("SELECT pet_id, creature_entry FROM game_hunter_pet WHERE owner_guid = 1");
    let hunter_pet = support::live_pet_guid(&shard, 1).unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 7 WHERE guid = {hunter_pet}"
    ));

    make_tame_dismiss_pet(&shard);
    cast_at_self(&shard);
    assert!(live_pet(&shard).is_none(), "Dismiss Pet removes the pet");
    for (table, key, value) in [
        ("game_live_pet_kind", "pet_guid", hunter_pet),
        ("game_pet_command", "owner_guid", 1),
    ] {
        assert!(
            shard
                .query_rows(&format!("SELECT * FROM {table} WHERE {key} = {value}"))
                .is_empty(),
            "{table} retains the dismissed pet"
        );
    }
    assert_eq!(presence(&shard), DISMISSED);
    let saved_health = saved_vitals(&shard).0;
    assert!(
        saved_health >= 7,
        "a dismiss saves the wounded pet's health"
    );
    assert_eq!(
        shard.query_rows("SELECT pet_id, creature_entry FROM game_hunter_pet WHERE owner_guid = 1"),
        identities
    );

    assert_cast_refused(&shard, "no live pet");
    assert!(live_pet(&shard).is_none());
    assert_eq!(presence(&shard), DISMISSED);
    assert_eq!(saved_vitals(&shard).0, saved_health);

    make_tame_call_pet(&shard);
    cast_at_self(&shard);
    let live = live_pet(&shard).expect("Call Pet returns the dismissed pet");
    assert_wounded(&live, saved_health);
    assert_eq!(presence(&shard), OUT);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn dismiss_pet_takes_happiness_before_saving_the_pet_and_call_pet_keeps_the_loss() {
    let shard = hunter("hunter-pet-dismiss-drain");
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);

    for (before, after) in [(700_000, 650_000), (30_000, 0)] {
        shard.assert_sql(&format!(
            "UPDATE game_hunter_pet SET happiness = {before} WHERE owner_guid = 1"
        ));
        make_tame_dismiss_pet_with_drain(&shard);
        cast_at_self(&shard);
        assert_eq!(presence(&shard), DISMISSED);
        assert_eq!(
            pet_happiness(&shard),
            after,
            "a dismissed pet from {before}"
        );

        make_tame_call_pet(&shard);
        cast_at_self(&shard);
        assert_eq!(presence(&shard), OUT);
        assert_eq!(pet_happiness(&shard), after, "Call Pet keeps the loss");
        let protocol = shard
            .query_rows("SELECT happiness FROM game_hunter_pet_protocol WHERE owner_guid = 1")
            .remove(0);
        assert_eq!(number::<u32>(&protocol, "happiness"), after);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_pet_bar_dismiss_leaves_a_hunter_pet_and_dismisses_a_summoned_pet() {
    let shard = hunter("hunter-pet-bar-dismiss");
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);

    shard.assert_call("debug_pet_command", &[HUNTER, DISMISS, "0"]);
    assert!(
        live_pet(&shard).is_some(),
        "the bar does not dismiss a Hunter pet"
    );
    assert_eq!(presence(&shard), OUT);

    rewrite_tame(&shard, lyracore_shared::spell::taxonomy::E_SUMMON_PET, 0);
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET p0 = {BOAR} WHERE spell_id = {TAME}"
    ));
    cast_at_self(&shard);
    let summoned = support::live_pet_guid(&shard, 1).unwrap();
    let kind = shard.query_rows(&format!(
        "SELECT hunter_pet_id FROM game_live_pet_kind WHERE pet_guid = {summoned}"
    ));
    assert_eq!(
        kind[0]["hunter_pet_id"], "0",
        "the new pet is a summoned pet"
    );

    shard.assert_call("debug_pet_command", &[HUNTER, DISMISS, "0"]);
    assert!(
        live_pet(&shard).is_none(),
        "the bar dismisses a summoned pet"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spell_aimed_at_the_caster_pet_heals_the_pet_and_is_refused_without_a_live_pet() {
    let shard = hunter("hunter-pet-aimed-spell");
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    let hunter_pet = support::live_pet_guid(&shard, 1).unwrap();
    for guid in [hunter_pet.to_string(), HUNTER.to_string()] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET health = 1 WHERE guid = {guid}"
        ));
    }

    aim_tame_at_pet(&shard, lyracore_shared::spell::taxonomy::E_HEAL, 100_000);
    cast_at_self(&shard);
    let live = live_pet(&shard).expect("the pet stays out");
    assert_eq!(
        live["health"], live["max_health"],
        "the heal reaches the pet"
    );
    let hunter = shard
        .query_rows(&format!(
            "SELECT health, max_health FROM game_world_entity WHERE guid = {HUNTER}"
        ))
        .remove(0);
    assert!(
        number::<u32>(&hunter, "health") < number::<u32>(&hunter, "max_health") / 2,
        "the heal passes over the caster: {hunter:?}"
    );

    shard.assert_call("debug_dismiss_pet", &[HUNTER]);
    assert_cast_refused(&shard, "the caster has no live pet");

    make_tame_call_pet(&shard);
    cast_at_self(&shard);
    let called = support::live_pet_guid(&shard, 1).unwrap();
    shard.assert_call("debug_kill_creature", &[HUNTER, &called.to_string()]);
    assert_eq!(presence(&shard), DEAD);
    aim_tame_at_pet(&shard, lyracore_shared::spell::taxonomy::E_HEAL, 100_000);
    assert_cast_refused(&shard, "the caster's pet is dead");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_out_pet_returns_at_world_entry_and_a_dismissed_pet_stays_away() {
    let shard = hunter("hunter-pet-world-entry");
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    let mut tamed = live_pet(&shard).expect("tamed pet");
    let saved = shard.query_rows("SELECT pet_id FROM game_hunter_pet WHERE owner_guid = 1");
    assert_eq!(saved.len(), 1);
    bind_session(&shard);

    relog(&shard);
    let mut returned = live_pet(&shard).expect("pet restored on login");
    // A fresh world GUID prevents stale pet commands from reaching the next life.
    let guid = returned.remove("guid").unwrap();
    assert_ne!(guid, tamed.remove("guid").unwrap());
    assert_eq!(returned, tamed);
    let links = shard.query_rows(&format!(
        "SELECT hunter_pet_id FROM game_live_pet_kind WHERE pet_guid = {guid}"
    ));
    assert_eq!(links.len(), 1);
    assert_eq!(links[0]["hunter_pet_id"], saved[0]["pet_id"]);
    assert_eq!(presence(&shard), OUT);
    shard.assert_call("gw_player_world_port", &[HUNTER, &actor(HUNTER)]);
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE owner_guid = {HUNTER}"
            ))
            .len(),
        1,
        "a world port keeps the one live pet"
    );

    shard.assert_call("debug_dismiss_pet", &[HUNTER]);
    assert_eq!(presence(&shard), DISMISSED);
    relog(&shard);
    assert!(live_pet(&shard).is_none());
    assert_eq!(presence(&shard), DISMISSED);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_left_on_stay_more_than_120_yards_from_its_hunter_is_dismissed() {
    let shard = hunter("hunter-pet-stay-leash");
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    shard.assert_call("debug_pet_command", &[HUNTER, STAY, "0"]);
    let at = shard
        .query_rows("SELECT x FROM game_world_entity WHERE guid = 1")
        .remove(0);
    let x = number::<f32>(&at, "x");
    // A teleport this far would bring the pet along, so the Hunter's place is written.
    let stand_away = |yards: f32| {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET x = {} WHERE guid = 1",
            x + yards
        ));
    };

    // The boar stood 5 yd from the Hunter, so 100 yd keeps it inside the 120 yd leash.
    stand_away(100.0);
    std::thread::sleep(Duration::from_secs(9));
    assert!(live_pet(&shard).is_some(), "a pet within 120 yd stays");
    assert_eq!(presence(&shard), OUT);

    stand_away(150.0);
    assert!(
        poll_until(POLL_TIMEOUT, || live_pet(&shard).is_none()),
        "vmangos Pet::Update unsummons a pet more than 120 yd from its owner"
    );
    assert_eq!(presence(&shard), DISMISSED);
    make_tame_call_pet(&shard);
    cast_at_self(&shard);
    assert!(live_pet(&shard).is_some(), "Call Pet brings the pet back");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn battleground_death_keeps_happiness_but_still_marks_the_pet_dead() {
    let shard = hunter("hunter-pet-battleground-death");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    // Only the pet is in Warsong Gulch. The owner's map must not decide the penalty.
    let hunter_pet = support::live_pet_guid(&shard, 1).unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = 489 WHERE guid = {hunter_pet}"
    ));
    let before = pet_happiness(&shard);
    assert!(before > 0);
    shard.assert_call("debug_kill_creature", &[HUNTER, &hunter_pet.to_string()]);
    assert_eq!(presence(&shard), DEAD);
    assert!(live_pet(&shard).is_none());
    assert_eq!(pet_happiness(&shard), before);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dead_pet_answers_neither_call_pet_nor_world_entry() {
    let shard = hunter("hunter-pet-dead");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    shard.assert_sql("UPDATE game_hunter_pet SET happiness = 700000 WHERE owner_guid = 1");
    let hunter_pet = support::live_pet_guid(&shard, 1).unwrap();
    shard.assert_call("debug_kill_creature", &[HUNTER, &hunter_pet.to_string()]);
    assert_eq!(pet_happiness(&shard), 367_000);
    assert!(live_pet(&shard).is_none());
    assert_eq!(presence(&shard), DEAD);
    make_tame_call_pet(&shard);
    advance_seconds(&shard, 2);
    assert_cast_refused(&shard, "already has a pet");
    bind_session(&shard);
    relog(&shard);
    assert!(pet_body(&shard, hunter_pet).is_none());
    assert!(live_pet(&shard).is_none());

    make_tame_call_pet(&shard);
    advance_seconds(&shard, 2);
    cast_at_self(&shard);
    assert!(
        live_pet(&shard).is_none(),
        "a dead pet waits for Revive Pet"
    );
    assert_eq!(presence(&shard), DEAD);

    shard.assert_sql("DELETE FROM game_hunter_pet WHERE owner_guid = 1");
    advance_seconds(&shard, 2);
    cast_at_self(&shard);
    assert!(
        live_pet(&shard).is_none(),
        "Call Pet without a pet brings none"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn revive_pet_returns_only_a_dead_pet_and_it_stays_out_across_login() {
    let shard = hunter("hunter-pet-revive");
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    make_tame_revive_pet(&shard);
    assert_cast_refused(&shard, "already has a pet");
    assert_eq!(presence(&shard), OUT);

    let hunter_pet = support::live_pet_guid(&shard, 1).unwrap();
    shard.assert_call("debug_kill_creature", &[HUNTER, &hunter_pet.to_string()]);
    assert_eq!(presence(&shard), DEAD);
    cast_at_self(&shard);
    assert!(pet_body(&shard, hunter_pet).is_none());
    let live = live_pet(&shard).expect("Revive Pet builds the dead pet");
    assert_eq!(live["owner_guid"], HUNTER);
    assert_eq!(live["entry"], BOAR);
    let max_health: u32 = number(&live, "max_health");
    assert_wounded(&live, (max_health * REVIVE_PERCENT / 100).max(1));
    assert_eq!(presence(&shard), OUT);

    bind_session(&shard);
    shard.assert_call("debug_logout_character", &[HUNTER]);
    let saved_health = saved_vitals(&shard).0;
    shard.assert_call("gw_player_login", &[HUNTER, &actor(HUNTER)]);
    let relogged = live_pet(&shard).expect("a revived pet is out at login");
    assert_wounded(&relogged, saved_health);

    shard.assert_call("debug_dismiss_pet", &[HUNTER]);
    assert_cast_refused(&shard, "pet is not dead");
    assert!(live_pet(&shard).is_none());
    shard.assert_sql("DELETE FROM game_hunter_pet WHERE owner_guid = 1");
    assert_cast_refused(&shard, "has no pet");
    assert!(live_pet(&shard).is_none());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_tame_replaces_a_dead_pet_only_while_revive_pet_is_not_imported() {
    use lyracore_shared::spell::taxonomy::E_REVIVE_PET;

    let shard = hunter("hunter-pet-dead-retame");
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    let hunter_pet = support::live_pet_guid(&shard, 1).unwrap();
    assert!(rename(&shard, HUNTER, hunter_pet, "Fang").status.success());
    shard.assert_call("debug_kill_creature", &[HUNTER, &hunter_pet.to_string()]);
    assert_eq!(presence(&shard), DEAD);

    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &(REVIVE_PET_SPELL << 2)),
            ("spell_id", &REVIVE_PET_SPELL),
            ("kind", &E_REVIVE_PET),
        ],
    );
    let replacement = wild_boar(&shard, HUNTER);
    assert!(
        poll_until(POLL_TIMEOUT, || {
            let output = shard.call("debug_force_cast_at", &[HUNTER, TAME, &replacement]);
            !output.status.success()
                && String::from_utf8_lossy(&output.stderr).contains("already has a pet")
        }),
        "with Revive Pet imported, a dead pet still blocks a tame"
    );
    assert_eq!(identity(&shard)["name"], "Fang");
    assert_eq!(presence(&shard), DEAD);

    shard.assert_sql(&format!(
        "DELETE FROM game_spell_effect WHERE spell_id = {REVIVE_PET_SPELL}"
    ));
    assert!(
        poll_until(POLL_TIMEOUT, || shard
            .call("debug_force_cast_at", &[HUNTER, TAME, &replacement])
            .status
            .success()),
        "without Revive Pet imported, a tame replaces the dead pet"
    );
    let replaced = identity(&shard);
    assert_ne!(replaced["name"], "Fang");
    assert_eq!(replaced["rename_allowed"], "true");
    assert_eq!(presence(&shard), OUT);
    assert!(live_pet(&shard).is_some());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn abandon_removes_the_hunter_pet_for_good_and_a_new_tame_succeeds() {
    use wow_world_messages::vanilla::CMSG_PET_ABANDON;

    let NativeHunter {
        shard,
        mut connection,
        hunter,
        owner,
    } = native_hunter("hunter-pet-abandon");
    let wild = wild_boar(&shard, &owner);
    shard.assert_call("debug_force_cast_at", &[&owner, TAME, &wild]);
    let pet = support::live_pet_guid(&shard, hunter).unwrap();
    shard.assert_call("debug_pet_command", &[&owner, STAY, "0"]);
    assert!(!shard
        .query_rows(&format!(
            "SELECT * FROM game_pet_command WHERE owner_guid = {hunter}"
        ))
        .is_empty());

    let mut frame = Vec::new();
    CMSG_PET_ABANDON {
        pet: wow_world_messages::Guid::new(pet),
    }
    .write_unencrypted_client(&mut Cursor::new(&mut frame))
    .unwrap();
    // A client frame is a two-byte size and a four-byte opcode before the body.
    connection
        .call(
            "native_world_receive",
            serde_json::json!([0x0176u32, &frame[6..]]),
        )
        .unwrap();
    for (table, key, value) in [
        ("game_world_entity", "guid", pet),
        ("game_live_pet_kind", "pet_guid", pet),
        ("game_hunter_pet", "owner_guid", hunter),
        ("game_hunter_pet_protocol", "owner_guid", hunter),
        ("game_pet_command", "owner_guid", hunter),
    ] {
        assert!(
            shard
                .query_rows(&format!("SELECT * FROM {table} WHERE {key} = {value}"))
                .is_empty(),
            "{table} keeps the abandoned pet"
        );
    }

    let replacement = wild_boar(&shard, &owner);
    assert!(
        poll_until(POLL_TIMEOUT, || shard
            .call("debug_force_cast_at", &[&owner, TAME, &replacement])
            .status
            .success()),
        "a Hunter tames again after abandoning its pet"
    );
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT presence FROM game_hunter_pet WHERE owner_guid = {hunter}"
            ))
            .remove(0)["presence"],
        OUT
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn abandoning_a_dead_hunter_pet_deletes_its_saved_identity_before_decay() {
    let NativeHunter {
        shard,
        mut connection,
        hunter,
        owner,
    } = native_hunter("hunter-pet-abandon-dead");
    let wild = wild_boar(&shard, &owner);
    shard.assert_call("debug_force_cast_at", &[&owner, TAME, &wild]);
    let pet = support::live_pet_guid(&shard, hunter).unwrap();
    shard.assert_call("debug_kill_creature", &[&owner, &pet.to_string()]);
    let saved = format!("SELECT presence FROM game_hunter_pet WHERE owner_guid = {hunter}");
    assert_eq!(shard.query_rows(&saved)[0]["presence"], DEAD);
    connection
        .call(
            "native_world_receive",
            serde_json::json!([0x0176u32, pet.to_le_bytes()]),
        )
        .unwrap();
    assert!(shard.query_rows(&saved).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn spells_report_a_dead_summon_only_until_its_fifteen_second_decay() {
    let shard = hunter("hunter-pet-summon-decay");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    seed_pet_spells(&shard);
    cast_until_resolved(&shard, SUMMON_WOLF);
    let hunter_pet = support::live_pet_guid(&shard, 1).unwrap();
    shard.assert_call("debug_kill_creature", &[HUNTER, &hunter_pet.to_string()]);
    aim_tame_at_pet(&shard, lyracore_shared::spell::taxonomy::E_HEAL, 100);
    advance_seconds(&shard, 14);
    assert!(pet_body(&shard, hunter_pet).is_some());
    assert_cast_refused(&shard, "the caster's pet is dead");
    advance_seconds(&shard, 1);
    assert_cast_refused(&shard, "the caster has no live pet");
}

const PET_BUFF: u32 = 5_143_101;
const SUMMON_WOLF: u32 = 5_143_102;
const PET_BUFF_MS: u32 = 60_000;
// One debug_advance_roll_batch tick is 50 ms of the virtual clock.
const TICKS_PER_SECOND: u32 = 20;

/// A positive one-minute Aura the Hunter casts on its pet, and a summon of the fixture wolf.
fn seed_pet_spells(shard: &Standalone) {
    use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
    use lyracore_package_delta::packed_spell_effect_id;
    use lyracore_shared::spell::taxonomy::{A_INERT, E_SUMMON_PET, P_ENTRY, T_CASTER_PET, T_SELF};

    for (spell_id, name, duration_ms) in [
        (PET_BUFF, "Pet buff fixture", PET_BUFF_MS),
        (SUMMON_WOLF, "Summon wolf fixture", 0),
    ] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell_id),
                ("name", &name),
                ("duration_ms", &duration_ms),
                ("is_negative", &false),
                ("gcd_ms", &0),
                ("range_yd", &30),
            ],
        );
    }
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(PET_BUFF, 0)),
            ("spell_id", &PET_BUFF),
            ("effect_index", &0),
            ("kind", &A_INERT),
            ("target", &T_CASTER_PET),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SUMMON_WOLF, 0)),
            ("spell_id", &SUMMON_WOLF),
            ("effect_index", &0),
            ("kind", &E_SUMMON_PET),
            ("target", &T_SELF),
            ("p_0", &TEST_WOLF_ENTRY),
            ("p_0_kind", &P_ENTRY),
        ],
    );
}

fn cast_until_resolved(shard: &Standalone, spell_id: u32) {
    assert!(
        poll_until(POLL_TIMEOUT, || shard
            .call(
                "debug_force_cast_at",
                &[HUNTER, &spell_id.to_string(), HUNTER]
            )
            .status
            .success()),
        "spell {spell_id} must resolve"
    );
}

/// When the pet's buff expires, in Unix microseconds; `None` while the pet does not hold it.
fn pet_buff_expiry(shard: &Standalone) -> Option<i64> {
    let pet = support::live_pet_guid(shard, 1)?;
    let rows = shard.query_rows(&format!(
        "SELECT expires_at FROM game_aura WHERE target_guid = {pet} AND spell_id = {PET_BUFF}"
    ));
    assert!(rows.len() <= 1, "one buff Aura at most: {rows:?}");
    rows.first().map(|row| {
        spacetimedb::Timestamp::parse_from_rfc3339(&row["expires_at"])
            .unwrap_or_else(|error| panic!("invalid durable timestamp {row:?}: {error}"))
            .to_micros_since_unix_epoch()
    })
}

fn advance_seconds(shard: &Standalone, seconds: u32) {
    shard.assert_call(
        "debug_advance_roll_batch",
        &[&(seconds * TICKS_PER_SECOND).to_string()],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn pet_care_rearms_after_each_happiness_loss() {
    let shard = hunter("hunter-pet-care");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    let before = pet_happiness(&shard);
    shard.assert_call("debug_advance_roll_batch", &["149"]);
    assert_eq!(pet_happiness(&shard), before);

    // Fire 2 ms late. The next loss is due at 15.002 s, past the original 15 s boundary.
    shard
        .assert_sql("UPDATE game_conformance_clock SET now_micros = 1800000007502000 WHERE id = 0");
    shard.assert_call("debug_advance_roll_batch", &["149"]);
    shard.assert_call("debug_advance_virtual_clock", &["48000"]);
    assert_eq!(pet_happiness(&shard), before - 8_750);
    shard.assert_call("debug_advance_virtual_clock", &["2000"]);
    assert_eq!(pet_happiness(&shard), before - 17_500);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn revive_pet_restores_only_death_persistent_buffs() {
    let shard = hunter("hunter-pet-revive-buff");
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    seed_pet_spells(&shard);
    make_tame_revive_pet(&shard);
    for persistent in [false, true] {
        if persistent {
            shard.assert_sql(&format!(
                "UPDATE game_spell SET attributes_ex_3 = 1048576 WHERE spell_id = {PET_BUFF}"
            ));
        }
        cast_until_resolved(&shard, PET_BUFF);
        assert!(pet_buff_expiry(&shard).is_some());
        let pet = support::live_pet_guid(&shard, 1).unwrap();
        shard.assert_call("debug_kill_creature", &[HUNTER, &pet.to_string()]);
        assert!(pet_buff_expiry(&shard).is_none());
        cast_at_self(&shard);
        assert!(live_pet(&shard).is_some());
        assert_eq!(pet_buff_expiry(&shard).is_some(), persistent);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn call_pet_restores_the_cast_item_of_a_saved_buff() {
    let shard = hunter("hunter-pet-item-buff");
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    seed_pet_spells(&shard);
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &5143103),
            ("name", &"Pet buff item"),
            ("max_stack", &1),
            ("spellid_1", &PET_BUFF),
        ],
    );
    shard.assert_call("debug_grant_item", &[HUNTER, "5143103", "1"]);
    let item = &shard.query_rows(
        "SELECT guid, slot FROM game_item_instance WHERE owner_guid = 1 AND entry = 5143103",
    )[0];
    shard.assert_call("gw_use_item", &[&actor(HUNTER), &item["slot"]]);
    let source = || {
        let pet = support::live_pet_guid(&shard, 1).unwrap();
        let aura = &shard.query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = {pet} AND spell_id = {PET_BUFF}"
        ))[0];
        shard.query_rows(&format!(
            "SELECT item_guid FROM game_item_aura WHERE aura_id = {}",
            aura["id"]
        ))[0]["item_guid"]
            .clone()
    };
    assert_eq!(source(), item["guid"]);
    shard.assert_call("debug_dismiss_pet", &[HUNTER]);
    assert!(pet_buff_expiry(&shard).is_none());
    make_tame_call_pet(&shard);
    cast_at_self(&shard);
    assert_eq!(source(), item["guid"]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn call_pet_brings_back_the_pets_buff_with_the_time_it_had_left() {
    let shard = hunter("hunter-pet-saved-aura");
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    seed_pet_spells(&shard);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    cast_until_resolved(&shard, PET_BUFF);
    let cast_expiry = pet_buff_expiry(&shard).expect("the buff lands on the pet");

    advance_seconds(&shard, 10);
    shard.assert_call("debug_dismiss_pet", &[HUNTER]);
    assert_eq!(
        pet_buff_expiry(&shard),
        None,
        "the dismissed pet takes its Aura with it"
    );

    advance_seconds(&shard, 20);
    make_tame_call_pet(&shard);
    cast_at_self(&shard);
    assert!(live_pet(&shard).is_some(), "Call Pet builds the pet");
    assert_eq!(
        pet_buff_expiry(&shard),
        Some(cast_expiry + 20_000_000),
        "a buff keeps the 50 seconds it had left while the pet was away"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_summoned_pet_starts_without_the_auras_of_the_pet_before_it() {
    use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;

    let shard = hunter("hunter-pet-aura-not-inherited");
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    seed_pet_spells(&shard);
    cast_until_resolved(&shard, PET_BUFF);
    assert!(
        pet_buff_expiry(&shard).is_some(),
        "the buff lands on the pet"
    );

    cast_until_resolved(&shard, SUMMON_WOLF);
    let summoned = live_pet(&shard).expect("the summon replaces the Hunter pet");
    assert_eq!(summoned["entry"], TEST_WOLF_ENTRY.to_string());
    assert_eq!(
        pet_buff_expiry(&shard),
        None,
        "the summoned pet does not inherit the Hunter pet's buff"
    );

    cast_until_resolved(&shard, PET_BUFF);
    assert!(
        pet_buff_expiry(&shard).is_some(),
        "the buff lands on the summoned pet"
    );
    shard.assert_call("debug_dismiss_pet", &[HUNTER]);
    cast_until_resolved(&shard, SUMMON_WOLF);
    assert!(live_pet(&shard).is_some(), "the summon brings a new pet");
    assert_eq!(
        pet_buff_expiry(&shard),
        None,
        "a summoned pet comes back without the Auras it was dismissed with"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_permanent_summon_returns_with_its_own_buff_after_logout() {
    let shard = hunter("summon-current-login");
    seed_pet_spells(&shard);
    bind_session(&shard);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    cast_until_resolved(&shard, SUMMON_WOLF);
    cast_until_resolved(&shard, PET_BUFF);
    let before = live_pet(&shard).unwrap();
    let expiry = pet_buff_expiry(&shard).unwrap();
    shard.assert_call("debug_logout_character", &[HUNTER]);
    assert!(live_pet(&shard).is_none());
    advance_seconds(&shard, 20);
    shard.assert_call("gw_player_login", &[HUNTER, &actor(HUNTER)]);
    let after = live_pet(&shard).unwrap();
    assert_eq!(before["entry"], after["entry"]);
    assert_ne!(before["guid"], after["guid"]);
    assert_eq!(pet_buff_expiry(&shard), Some(expiry + 20_000_000));
    shard.assert_call("debug_dismiss_pet", &[HUNTER]);
    relog(&shard);
    assert!(live_pet(&shard).is_none());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_map_change_rebuilds_the_pet_and_its_auras_beside_the_owner() {
    let shard = hunter("summon-world-port");
    shard.insert_row(
        "game_map",
        &[("id", &1), ("map_type", &0), ("name", &"Kalimdor")],
    );
    seed_pet_spells(&shard);
    cast_until_resolved(&shard, SUMMON_WOLF);
    cast_until_resolved(&shard, PET_BUFF);
    let old = support::live_pet_guid(&shard, 1).unwrap();
    shard.assert_call("debug_teleport", &[HUNTER, "1", "0", "0", "0", "0"]);
    let new = support::live_pet_guid(&shard, 1).unwrap();
    assert_ne!(old, new);
    assert!(shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE guid = {old}"
        ))
        .is_empty());
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT map_id FROM game_world_entity WHERE guid = {new}"
        ))[0]["map_id"],
        "1"
    );
    assert!(pet_buff_expiry(&shard).is_some());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_teleport_on_the_same_map_brings_a_pet_that_would_be_out_of_range() {
    let shard = hunter("summon-near-teleport");
    seed_pet_spells(&shard);
    cast_until_resolved(&shard, SUMMON_WOLF);
    cast_until_resolved(&shard, PET_BUFF);
    let at = shard
        .query_rows("SELECT map_id, x, y, z FROM game_world_entity WHERE guid = 1")
        .remove(0);
    let x = number::<f32>(&at, "x");
    let teleport_to = |x: f32| {
        shard.assert_call(
            "debug_teleport",
            &[
                HUNTER,
                &at["map_id"],
                &x.to_string(),
                &at["y"],
                &at["z"],
                "0",
            ],
        );
    };
    let old = support::live_pet_guid(&shard, 1).unwrap();
    teleport_to(x + 50.0);
    assert_eq!(
        support::live_pet_guid(&shard, 1),
        Some(old),
        "a pet in range walks after its owner"
    );

    teleport_to(x + 1_500.0);
    let new = support::live_pet_guid(&shard, 1).expect("the pet arrives with its owner");
    assert_ne!(old, new);
    let pet_x = number::<f32>(
        &shard.query_rows(&format!(
            "SELECT x FROM game_world_entity WHERE guid = {new}"
        ))[0],
        "x",
    );
    assert!((pet_x - (x + 1_500.0)).abs() < 10.0);
    assert!(shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE guid = {old}"
        ))
        .is_empty());
    assert!(pet_buff_expiry(&shard).is_some());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn direct_transfer_saves_the_pet_and_ends_movement_sensitive_owner_auras_before_export() {
    let shard = hunter("pet-transfer-freeze");
    seed_pet_spells(&shard);
    bind_session(&shard);
    cast_until_resolved(&shard, SUMMON_WOLF);
    cast_until_resolved(&shard, PET_BUFF);
    shard.assert_sql("UPDATE game_spell SET aura_interrupt = 2, gcd_ms = 0 WHERE spell_id = 168");
    cast_until_resolved(&shard, 168);
    let armor =
        || shard.query_rows("SELECT id FROM game_aura WHERE target_guid = 1 AND spell_id = 168");
    assert!(!armor().is_empty());
    assert!(pet_buff_expiry(&shard).is_some());
    shard.assert_call(
        "begin_transfer",
        &[
            "731",
            &actor(HUNTER),
            "0",
            "0",
            "1200",
            "1200",
            "50",
            "0",
            "false",
        ],
    );
    assert!(live_pet(&shard).is_none());
    assert!(armor().is_empty());
    shard.assert_call("import_character", &["731"]);
    shard.assert_call("finish_transfer", &["731", &actor(HUNTER)]);
    shard.assert_call("gw_player_world_port", &[HUNTER, &actor(HUNTER)]);
    assert!(pet_buff_expiry(&shard).is_some());
}

struct NativeHunter {
    shard: Standalone,
    connection: ReducerConnection,
    hunter: u64,
    owner: String,
}

/// A level 60 Hunter in the world on a native connection who knows the fixture spell, a 10 s
/// channel until `rewrite_tame` makes it an instant cast.
fn native_hunter(name: &str) -> NativeHunter {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    // The fixture Hunter shares the Human Warrior spawn, so its login needs a valid home map.
    shard.insert_row(
        "game_map",
        &[("id", &0), ("map_type", &0), ("name", &"Eastern Kingdoms")],
    );
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"WIREHUNTER\"", &credentials, &credentials],
    );
    let account = shard.query_rows("SELECT id FROM game_account WHERE username = 'WIREHUNTER'")[0]
        ["id"]
        .clone();
    // Race 3 (Dwarf) with class 3 (Hunter); the remaining arguments are appearance.
    shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Wirehunter\"",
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
    let hunter: u64 = number(
        &shard.query_rows("SELECT guid FROM game_character WHERE name = 'Wirehunter'")[0],
        "guid",
    );
    let owner = hunter.to_string();
    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([hunter]))
        .unwrap();
    shard.assert_call("debug_set_level", &[&owner, "60"]);
    shard.assert_call("debug_learn_spell", &[&owner, TAME]);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET gcd_ms = 0, cooldown_ms = 0 WHERE spell_id = {TAME}"
    ));
    NativeHunter {
        shard,
        connection,
        hunter,
        owner,
    }
}

type Packet = (u16, Vec<u8>);

const SMSG_CAST_RESULT: u16 = 0x0130;
const SMSG_PET_TAME_FAILURE: u16 = 0x0173;
// 1.12.1 SpellCastResult and PetTameFailureReason values from vmangos.
const SPELL_FAILED_ALREADY_HAVE_SUMMON: u8 = 0x05;
const SPELL_FAILED_DONT_REPORT: u8 = 0x17;
const SPELL_FAILED_NO_PET: u8 = 0x4C;
/// SMSG_SPELL_FAILED_OTHER, which the Interrupt of a refused completion sends before the result.
const SMSG_SPELL_FAILED_OTHER: u16 = 0x02A6;
/// `SPELL_ATTR_EX2_NO_ACTIVE_PETS`, which Tame Beast (1515) carries.
const NO_ACTIVE_PETS: u32 = 0x1_0000;
const PETTAME_INVALIDCREATURE: u8 = 0x01;
const PETTAME_ANOTHERSUMMONACTIVE: u8 = 0x05;
const PETTAME_NOTDEAD: u8 = 0x0B;

fn failed_cast_result(reason: u8) -> Packet {
    let mut body = TAME.parse::<u32>().unwrap().to_le_bytes().to_vec();
    body.extend([2, reason]);
    (SMSG_CAST_RESULT, body)
}

fn tame_failure(reason: u8) -> Packet {
    (SMSG_PET_TAME_FAILURE, vec![reason])
}

impl NativeHunter {
    fn pet_guid(&self) -> u64 {
        support::live_pet_guid(&self.shard, self.hunter).unwrap()
    }

    fn presence(&self) -> String {
        self.shard
            .query_rows(&format!(
                "SELECT presence FROM game_hunter_pet WHERE owner_guid = {}",
                self.hunter
            ))
            .remove(0)["presence"]
            .clone()
    }

    fn tame(&self) {
        let wild = wild_boar(&self.shard, &self.owner);
        self.shard
            .assert_call("debug_force_cast_at", &[&self.owner, TAME, &wild]);
    }

    /// Casts the fixture spell on the Hunter as a client does; a refusal returns its replies.
    fn cast(&mut self) -> Result<(), Vec<Packet>> {
        let mut frame = Vec::new();
        CMSG_CAST_SPELL {
            spell: TAME.parse().unwrap(),
            targets: SpellCastTargets {
                target_flags: SpellCastTargets_SpellCastTargetFlags::empty(),
            },
        }
        .write_unencrypted_client(&mut Cursor::new(&mut frame))
        .unwrap();
        // A client frame is a two-byte size and a four-byte opcode before the body.
        match self
            .connection
            .call("native_world_receive", json!([0x012Eu32, &frame[6..]]))
        {
            Ok(_) => Ok(()),
            Err(reason) => Err(serde_json::from_str(
                reason.strip_prefix("native_reply:").expect(&reason),
            )
            .unwrap()),
        }
    }

    fn dismiss(&self) {
        self.shard.assert_call("debug_dismiss_pet", &[&self.owner]);
    }
}

fn refused_tail(refused: &[Packet], length: usize) -> &[Packet] {
    &refused[refused.len().saturating_sub(length)..]
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn call_pet_with_a_pet_out_is_refused_already_have_summon_and_a_refused_tame_sends_its_reason_first(
) {
    let mut wire = native_hunter("hunter-pet-refusal-packets");
    wire.tame();

    make_tame_call_pet(&wire.shard);
    let refused = wire.cast().expect_err("Call Pet with the pet out");
    assert_eq!(
        refused_tail(&refused, 1),
        [failed_cast_result(SPELL_FAILED_ALREADY_HAVE_SUMMON)],
        "vmangos Unit::UnsummonOldPetBeforeNewSummon refuses with a cast result alone"
    );
    assert!(
        !refused
            .iter()
            .any(|(opcode, _)| *opcode == SMSG_PET_TAME_FAILURE),
        "{refused:?}"
    );
    wire.dismiss();
    wire.cast().expect("Call Pet with the pet dismissed");
    assert_eq!(wire.presence(), OUT);

    use lyracore_shared::spell::taxonomy::{E_DISMISS_PET, E_SCRIPTED, E_TAME_CREATURE};

    let both = [
        tame_failure(PETTAME_ANOTHERSUMMONACTIVE),
        failed_cast_result(SPELL_FAILED_DONT_REPORT),
    ];
    wire.shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes_ex_2 = {NO_ACTIVE_PETS} WHERE spell_id = {TAME}"
    ));
    rewrite_tame(&wire.shard, E_SCRIPTED, 0);
    let refused = wire.cast().expect_err("a spell that forbids an active pet");
    assert_eq!(refused_tail(&refused, 2), both);
    wire.shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes_ex_2 = 0 WHERE spell_id = {TAME}"
    ));
    wire.cast().expect("the same spell without the attribute");

    rewrite_tame(&wire.shard, E_TAME_CREATURE, 0);
    let refused = wire.cast().expect_err("a tame with the pet out");
    assert_eq!(refused_tail(&refused, 2), both);
    wire.dismiss();
    let refused = wire.cast().expect_err("a tame with a dismissed pet");
    assert_eq!(refused_tail(&refused, 2), both);

    wire.shard.assert_sql(&format!(
        "DELETE FROM game_hunter_pet WHERE owner_guid = {}",
        wire.hunter
    ));
    let refused = wire.cast().expect_err("a tame aimed at the Hunter");
    assert_eq!(
        refused_tail(&refused, 2),
        [
            tame_failure(PETTAME_INVALIDCREATURE),
            failed_cast_result(SPELL_FAILED_DONT_REPORT)
        ]
    );

    rewrite_tame(&wire.shard, E_DISMISS_PET, 0);
    let refused = wire.cast().expect_err("Dismiss Pet with no pet");
    assert_eq!(
        refused_tail(&refused, 1),
        [failed_cast_result(SPELL_FAILED_NO_PET)]
    );
    assert!(
        !refused
            .iter()
            .any(|(opcode, _)| *opcode == SMSG_PET_TAME_FAILURE),
        "{refused:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_revive_pet_refused_at_completion_sends_its_tame_failure_before_the_cast_result() {
    let mut wire = native_hunter("hunter-pet-revive-completion");
    wire.tame();
    wire.shard.assert_call(
        "debug_kill_creature",
        &[&wire.owner, &wire.pet_guid().to_string()],
    );
    assert_eq!(wire.presence(), DEAD);
    make_tame_revive_pet(&wire.shard);
    wire.shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_time_ms = 1000 WHERE spell_id = {TAME}"
    ));
    wire.cast().expect("a dead pet starts the Revive Pet cast");
    wire.shard.assert_sql(&format!(
        "UPDATE game_hunter_pet SET presence = {OUT} WHERE owner_guid = {}",
        wire.hunter
    ));

    let refusal = failed_cast_result(SPELL_FAILED_DONT_REPORT);
    let mut packets: Vec<Packet> = Vec::new();
    let refused = poll_until(Duration::from_secs(10), || {
        let mut batch = wire
            .connection
            .wait_for_packets(Duration::from_secs(1))
            .unwrap();
        batch.sort_by_key(|packet| packet.id);
        packets.extend(
            batch
                .into_iter()
                .filter_map(|packet| Some((packet.opcode?, packet.body))),
        );
        packets.contains(&refusal)
    });
    assert!(refused, "the completion was not refused: {packets:?}");
    let at = packets
        .iter()
        .position(|packet| *packet == refusal)
        .unwrap();
    assert_eq!(packets[at - 1].0, SMSG_SPELL_FAILED_OTHER, "{packets:?}");
    assert_eq!(
        packets[at - 2],
        tame_failure(PETTAME_NOTDEAD),
        "vmangos sends the tame failure, then the teardown, then the cast result: {packets:?}"
    );
    assert_eq!(wire.presence(), OUT);
}

fn identity(shard: &Standalone) -> Row {
    shard
        .query_rows(
            "SELECT name, rename_allowed, name_timestamp FROM game_hunter_pet WHERE owner_guid = 1",
        )
        .remove(0)
}

fn protocol_name(shard: &Standalone) -> (String, u32) {
    let row = shard
        .query_rows(
            "SELECT name, name_timestamp FROM game_hunter_pet_protocol WHERE owner_guid = 1",
        )
        .remove(0);
    (row["name"].clone(), number(&row, "name_timestamp"))
}

fn live_pet_flags(shard: &Standalone) -> u32 {
    let row = shard
        .query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {}",
            support::live_pet_guid(shard, 1).unwrap()
        ))
        .remove(0);
    number(&row, "unit_flags")
}

fn rename(shard: &Standalone, owner: &str, pet_guid: u64, name: &str) -> std::process::Output {
    shard.call(
        "gw_pet_rename",
        &[
            &actor(owner),
            &pet_guid.to_string(),
            &serde_json::to_string(name).unwrap(),
        ],
    )
}

fn assert_refused(output: std::process::Output, reason: &str) {
    assert!(!output.status.success(), "the rename must be refused");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(reason), "expected {reason:?} in {stderr}");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hunter_renames_its_own_pet_once_and_the_name_outlives_logout() {
    let shard = hunter("hunter-pet-rename");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    let pet = support::live_pet_guid(&shard, 1).unwrap();
    // vmangos `Pet::CreateBaseAtCreature` names a new pet after its family.
    let family_name = shard
        .query_rows("SELECT name FROM game_creature_family WHERE family_id = 5")
        .remove(0)["name"]
        .clone();
    let tamed = identity(&shard);
    assert_eq!(tamed["name"], family_name);
    assert_eq!(tamed["rename_allowed"], "true");
    let tamed_at: u32 = number(&tamed, "name_timestamp");
    assert!(tamed_at > 0, "taming stamps the name");
    assert_eq!(protocol_name(&shard), (family_name.clone(), tamed_at));
    assert_eq!(live_pet_flags(&shard) & 0x38, 0x38);

    shard.assert_call("native_set_reserved_names", &[r#"["cLaW"]"#, "true"]);
    shard.assert_call(
        "native_set_player_name_policy",
        &["2", "0", "1", r#"["bad"]"#, r#"["keeper"]"#],
    );
    for (pet_guid, name, reason) in [
        (pet, "Claw", PET_NAME_INVALID),
        (pet, "Badger", PET_NAME_INVALID),
        (pet, "Keeper", PET_NAME_INVALID),
        (wild.parse().unwrap(), "Fang", "has no live pet"),
        (pet, "Fang 2", PET_NAME_INVALID),
        (pet, "F", PET_NAME_INVALID),
        (pet, "Fangfangfangf", PET_NAME_INVALID),
    ] {
        assert_refused(rename(&shard, HUNTER, pet_guid, name), reason);
        assert_eq!(identity(&shard), tamed, "{name:?} changed the identity");
        assert_eq!(protocol_name(&shard), (family_name.clone(), tamed_at));
        assert_eq!(live_pet_flags(&shard) & 0x38, 0x38);
    }

    assert!(rename(&shard, HUNTER, pet, "Fang").status.success());
    let renamed = identity(&shard);
    assert_eq!(renamed["name"], "Fang");
    assert_eq!(renamed["rename_allowed"], "false");
    let renamed_at: u32 = number(&renamed, "name_timestamp");
    assert_eq!(renamed_at, tamed_at, "both actions used the same second");
    assert_eq!(protocol_name(&shard), ("Fang".to_string(), renamed_at));
    assert_eq!(live_pet_flags(&shard) & 0x38, 0x28);

    assert_refused(rename(&shard, HUNTER, pet, "Claw"), "already renamed");
    assert_eq!(identity(&shard), renamed);

    shard.assert_call("debug_logout_character", &[HUNTER]);
    assert!(shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE guid = {pet}"
        ))
        .is_empty());
    assert_eq!(identity(&shard), renamed);
    assert_eq!(protocol_name(&shard), ("Fang".to_string(), renamed_at));
    assert_refused(rename(&shard, HUNTER, pet, "Claw"), "not in world");
    assert_eq!(identity(&shard), renamed);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_summoned_pet_cannot_be_renamed_as_a_hunter_pet() {
    use lyracore_shared::spell::taxonomy::{E_SUMMON_PET, T_SELF};

    let shard = hunter("summoned-pet-rename");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_flags = 0, duration_ms = 0 WHERE spell_id = {TAME}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET kind = {E_SUMMON_PET}, target = {T_SELF}, p0 = {BOAR} WHERE spell_id = {TAME}"
    ));
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, HUNTER]);
    let pet = support::live_pet_guid(&shard, 1).unwrap();
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT hunter_pet_id FROM game_live_pet_kind WHERE pet_guid = {pet}"
        ))[0]["hunter_pet_id"],
        "0"
    );
    for name in ["Fang", "Fang 2"] {
        assert_refused(rename(&shard, HUNTER, pet, name), "not a Hunter pet");
        assert!(shard.query_rows("SELECT * FROM game_hunter_pet").is_empty());
        assert!(shard
            .query_rows("SELECT * FROM game_hunter_pet_protocol")
            .is_empty());
        assert_eq!(
            shard.query_rows(&format!(
                "SELECT owner_guid FROM game_world_entity WHERE guid = {pet}"
            ))[0]["owner_guid"],
            HUNTER
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn existing_live_pet_recovers_rename_eligibility_without_losing_other_flags() {
    let shard = hunter("hunter-pet-name-upgrade");
    let wild = wild_boar(&shard, HUNTER);
    shard.assert_call("debug_force_cast_at", &[HUNTER, TAME, &wild]);
    let pet = support::live_pet_guid(&shard, 1).unwrap();
    let original_name = protocol_name(&shard);
    shard.assert_sql("UPDATE game_hunter_pet SET name_timestamp = 0 WHERE owner_guid = 1");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, unit_flags = 512 WHERE guid = {pet}"
    ));
    assert!(poll_until(POLL_TIMEOUT, || live_pet_flags(&shard)
        & PET_RENAME_FLAG
        != 0));
    assert_eq!(live_pet_flags(&shard) & 0x238, 0x238);
    assert_eq!(protocol_name(&shard), original_name);

    assert!(rename(&shard, HUNTER, pet, "Fang").status.success());
    let renamed_name = protocol_name(&shard);
    assert!(renamed_name.1 >= original_name.1);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, unit_flags = 528 WHERE guid = {pet}"
    ));
    assert!(poll_until(POLL_TIMEOUT, || live_pet_flags(&shard)
        & PET_RENAME_FLAG
        == 0));
    assert_eq!(live_pet_flags(&shard) & 0x238, 0x228);
    assert_eq!(protocol_name(&shard), renamed_name);
}
