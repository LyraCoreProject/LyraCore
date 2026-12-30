mod support;

use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, RECRUITS_TUNIC};
use lyracore_shared::spell::taxonomy::{A_INERT, T_SELF};
use support::{number, Standalone};

// ItemSet.dbc: Redemption Armor (528) gives Judgement of Light (28775) at two Items.
const REDEMPTION_ARMOR: u32 = 528;
const JUDGEMENT_OF_LIGHT: u32 = 28775;
const THREE_PIECE_BONUS: u32 = 5090910;
const TAILORING: &str = "197";
const CHEST: &str = "4";
const BACKPACK: &str = "23";
const PERMANENT_MS: u64 = 4294967295;
const PASSIVE_HIDDEN: u32 = 0xC0;

fn fixture(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_sql("DELETE FROM game_item_instance WHERE owner_guid = 1");
    for (spell, name) in [
        (JUDGEMENT_OF_LIGHT, "Judgement of Light"),
        (THREE_PIECE_BONUS, "Set fixture three-piece bonus"),
    ] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &name),
                ("duration_ms", &PERMANENT_MS),
                ("school_mask", &1u8),
                ("attributes", &PASSIVE_HIDDEN),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &(u64::from(spell) << 2)),
                ("spell_id", &spell),
                ("kind", &A_INERT),
                ("base_points", &19),
                ("target", &T_SELF),
            ],
        );
    }
    for entry in [RECRUITS_TUNIC, FIXTURE_BLADE] {
        shard.insert_row(
            "game_item_set_item",
            &[("entry", &entry), ("set_id", &REDEMPTION_ARMOR)],
        );
    }
    for (id, spell, item_count) in [
        (4226u32, JUDGEMENT_OF_LIGHT, 2u8),
        (4227, THREE_PIECE_BONUS, 3),
    ] {
        shard.insert_row(
            "game_item_set_bonus",
            &[
                ("id", &id),
                ("set_id", &REDEMPTION_ARMOR),
                ("spell_id", &spell),
                ("item_count", &item_count),
            ],
        );
    }
    shard
}

fn wear(shard: &Standalone, entry: u32) {
    shard.assert_call("debug_grant_item", &["1", &entry.to_string(), "1"]);
    shard.assert_call("debug_equip_item", &["1", BACKPACK]);
}

/// The set bonus spells the Character holds as Auras it cast on itself.
fn set_bonuses(shard: &Standalone) -> Vec<u32> {
    let mut spells: Vec<u32> = shard
        .query_rows("SELECT spell_id FROM game_aura WHERE target_guid = 1 AND caster_guid = 1")
        .iter()
        .map(|row| number::<u32>(row, "spell_id"))
        .filter(|spell| [JUDGEMENT_OF_LIGHT, THREE_PIECE_BONUS].contains(spell))
        .collect();
    spells.sort_unstable();
    spells
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_set_bonus_holds_while_enough_of_the_sets_items_are_worn_broken_or_not() {
    let shard = fixture("item-set-threshold");
    wear(&shard, RECRUITS_TUNIC);
    assert!(
        set_bonuses(&shard).is_empty(),
        "one Item of the set gives no bonus"
    );
    shard.assert_call("debug_grant_item", &["1", &FIXTURE_BLADE.to_string(), "1"]);
    shard.assert_sql(
        "UPDATE game_item_instance SET durability = 0 WHERE owner_guid = 1 AND slot = 23",
    );
    shard.assert_call("debug_equip_item", &["1", BACKPACK]);
    assert_eq!(
        set_bonuses(&shard),
        [JUDGEMENT_OF_LIGHT],
        "two Items, one of them broken, give the two-piece bonus and not the three-piece one"
    );
    shard.assert_call("debug_unequip_item", &["1", CHEST]);
    assert!(
        set_bonuses(&shard).is_empty(),
        "one Item fewer than two ends the bonus"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_set_bonus_returns_when_its_wearer_enters_the_world_again() {
    let shard = fixture("item-set-login");
    wear(&shard, RECRUITS_TUNIC);
    wear(&shard, FIXTURE_BLADE);
    assert_eq!(set_bonuses(&shard), [JUDGEMENT_OF_LIGHT]);
    shard.assert_call("debug_logout_character", &["1"]);
    assert!(
        set_bonuses(&shard).is_empty(),
        "the bonus leaves the world with its wearer"
    );
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    assert_eq!(
        set_bonuses(&shard),
        [JUDGEMENT_OF_LIGHT],
        "world entry counts the worn set again"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_set_that_requires_a_skill_gives_nothing_below_its_rank() {
    let shard = fixture("item-set-skill");
    shard.assert_sql(&format!(
        "UPDATE game_item_set_bonus SET required_skill = {TAILORING}, required_skill_rank = 5 WHERE set_id = {REDEMPTION_ARMOR}"
    ));
    wear(&shard, RECRUITS_TUNIC);
    wear(&shard, FIXTURE_BLADE);
    assert!(
        set_bonuses(&shard).is_empty(),
        "without Tailoring 5 the set gives nothing"
    );
    shard.assert_call("debug_set_skill", &["1", TAILORING, "5"]);
    shard.assert_call("debug_unequip_item", &["1", CHEST]);
    shard.assert_call("debug_equip_item", &["1", BACKPACK]);
    assert_eq!(
        set_bonuses(&shard),
        [JUDGEMENT_OF_LIGHT],
        "with Tailoring 5 the set gives its bonus"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_walk_outdoors_gives_back_the_outdoor_passive_of_a_set_put_on_since_the_last_step() {
    const ONLY_OUTDOORS: u32 = 0x8000;
    let shard = fixture("item-set-outdoors");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = {} WHERE spell_id = {JUDGEMENT_OF_LIGHT}",
        PASSIVE_HIDDEN | ONLY_OUTDOORS
    ));
    let step = |x: &str| {
        shard.assert_call("debug_teleport", &["1", "0", x, "0", "0", "0"]);
    };
    shard.assert_call("debug_register_aoi_viewer", &["1"]);
    step("1");
    step("2");
    wear(&shard, RECRUITS_TUNIC);
    wear(&shard, FIXTURE_BLADE);
    let spell = JUDGEMENT_OF_LIGHT.to_string();
    shard.assert_call("debug_shed_spell_auras", &["1", &spell]);
    assert!(set_bonuses(&shard).is_empty());
    step("3");
    assert_eq!(set_bonuses(&shard), [JUDGEMENT_OF_LIGHT]);
}
