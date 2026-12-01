mod support;

use std::path::PathBuf;
use std::process::Command;

use lyracore_test_support::{Field, Standalone};
use support::output_text;

const OPERATOR_CREATURE: u32 = 5_200_500;

/// A Shard with `marked` rows already stored and an empty World Source beside it.
fn shard(name: &str, marked: &[(&str, &[Field])]) -> (Standalone, PathBuf) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    for (table, fields) in marked {
        shard.insert_row(table, fields);
    }
    let source = shard.cli_config_path().with_file_name("world.sqlite");
    support::world_source(&source);
    (shard, source)
}

fn reimport(shard: &Standalone, source: &std::path::Path, family: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_lyracore-importer"))
        .env("LYRACORE_SPACETIME_CONFIG_PATH", shard.cli_config_path())
        .args([
            "--dump",
            source.to_str().unwrap(),
            "--family",
            family,
            "--world-profile",
            "full-world",
            "--source-sha",
            "1111111111111111111111111111111111111111",
            "--apply",
            "--server",
            shard.server(),
            "--db",
            shard.shard_name(),
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", output_text(&output));
}

fn stored(shard: &Standalone, table: &str, key: &str, value: u64) -> bool {
    !shard
        .query_rows(&format!("SELECT {key} FROM {table} WHERE {key} = {value}"))
        .is_empty()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_loot_reimport_replaces_operator_and_package_pickpocket_rows() {
    let (shard, source) = shard(
        "world-reimport-loot",
        &[
            (
                "game_pickpocket_loot",
                &[("id", &9_000_001u64), ("creature_entry", &15_000_001u32)],
            ),
            (
                "game_pickpocket_loot",
                &[("id", &60u64), ("creature_entry", &OPERATOR_CREATURE)],
            ),
        ],
    );

    reimport(&shard, &source, "loot");

    assert!(!stored(&shard, "game_pickpocket_loot", "id", 9_000_001));
    assert!(!stored(&shard, "game_pickpocket_loot", "id", 60));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_gossip_reimport_keeps_package_texts_and_curated_menus_and_reloads_source_texts() {
    let (shard, source) = shard(
        "world-reimport-gossip",
        &[
            ("game_npc_text", &[("text_id", &12_000_001u32)]),
            ("game_gossip_menu", &[("entry", &1_000_001u32)]),
            ("game_gossip_option", &[("row_id", &1_000_001u32)]),
            ("game_npc_text", &[("text_id", &50_009u32)]),
            ("game_gossip_menu_profile", &[("menu_id", &12_000_002u32)]),
        ],
    );

    reimport(&shard, &source, "gossip");

    assert!(stored(&shard, "game_npc_text", "text_id", 12_000_001));
    assert!(stored(&shard, "game_gossip_menu", "entry", 1_000_001));
    assert!(stored(&shard, "game_gossip_option", "row_id", 1_000_001));
    assert!(!stored(&shard, "game_npc_text", "text_id", 50_009));
    assert!(!stored(
        &shard,
        "game_gossip_menu_profile",
        "menu_id",
        12_000_002
    ));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quests_reimport_replaces_package_quests() {
    let (shard, source) = shard(
        "world-reimport-quests",
        &[("game_quest_template", &[("entry", &8_000_001u32)])],
    );

    reimport(&shard, &source, "quests");

    assert!(!stored(&shard, "game_quest_template", "entry", 8_000_001));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_trainers_reimport_replaces_package_and_curated_offers() {
    let (shard, source) = shard(
        "world-reimport-trainers",
        &[
            ("game_trainer_spell", &[("id", &11_000_001u64)]),
            ("game_trainer_spell", &[("id", &5_200_000u64)]),
        ],
    );

    reimport(&shard, &source, "trainers");

    assert!(!stored(&shard, "game_trainer_spell", "id", 11_000_001));
    assert!(!stored(&shard, "game_trainer_spell", "id", 5_200_000));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_casts_reimport_clears_operator_and_package_flat_casts() {
    let (shard, source) = shard(
        "world-reimport-casts",
        &[
            (
                "game_creature_cast",
                &[("creature_entry", &OPERATOR_CREATURE)],
            ),
            ("game_creature_spell", &[("id", &10_000_001u64)]),
        ],
    );

    reimport(&shard, &source, "casts");

    assert!(!stored(
        &shard,
        "game_creature_cast",
        "creature_entry",
        u64::from(OPERATOR_CREATURE)
    ));
    assert!(!stored(&shard, "game_creature_spell", "id", 10_000_001));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spellmeta_reimport_keeps_synthetic_proc_events_and_replaces_package_chains() {
    let (shard, source) = shard(
        "world-reimport-spellmeta",
        &[
            ("game_spell_proc_event", &[("spell_id", &60_001u32)]),
            ("game_spell_chain", &[("spell_id", &6_000_001u32)]),
        ],
    );

    reimport(&shard, &source, "spellmeta");

    assert!(stored(&shard, "game_spell_proc_event", "spell_id", 60_001));
    assert!(!stored(&shard, "game_spell_chain", "spell_id", 6_000_001));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_ai_reimport_replaces_package_broadcast_texts() {
    let (shard, source) = shard(
        "world-reimport-creature-ai",
        &[("game_creature_ai_broadcast_text", &[("id", &17_000_001u32)])],
    );

    reimport(&shard, &source, "creature-ai");

    assert!(!stored(
        &shard,
        "game_creature_ai_broadcast_text",
        "id",
        17_000_001
    ));
}
