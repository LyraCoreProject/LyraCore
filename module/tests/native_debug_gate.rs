use syn::{Expr, Item, Lit, Meta};

fn debug_module_is_gated(source: &str) -> bool {
    let file = syn::parse_file(source).unwrap();
    let modules: Vec<_> = file
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Mod(module) if module.ident == "debug" => Some(module),
            _ => None,
        })
        .collect();
    if modules.len() != 1 {
        return false;
    }
    modules[0].attrs.iter().any(|attr| {
        if !attr.path().is_ident("cfg") {
            return false;
        }
        let Ok(Meta::NameValue(meta)) = attr.parse_args::<Meta>() else {
            return false;
        };
        meta.path.is_ident("feature") && matches!(meta.value,
            Expr::Lit(syn::ExprLit { lit: Lit::Str(value), .. }) if value.value() == "conformance_test_fixture")
    })
}

#[test]
fn native_debug_entry_is_compiled_only_with_conformance_test_fixture() {
    assert!(debug_module_is_gated(include_str!("../src/native/mod.rs")));
}

#[test]
fn the_architecture_check_detects_a_missing_or_ineffective_feature_gate() {
    assert!(debug_module_is_gated(
        "#[cfg(feature = \"conformance_test_fixture\")] mod debug;"
    ));
    for source in [
        "mod debug;",
        "#[cfg(feature = \"debug_reducers\")] mod debug;",
        "// #[cfg(feature = \"conformance_test_fixture\")]\nmod debug;",
        "#[cfg(test)] mod debug;",
        "#[cfg(any(feature = \"conformance_test_fixture\", unix))] mod debug;",
        "#[cfg(feature = \"conformance_test_fixture\")] fn unrelated() {} mod debug;",
    ] {
        assert!(!debug_module_is_gated(source), "{source}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn debug_reducers_build_does_not_export_conformance_entry() {
    use lyracore_test_support::{module_bytes_with_features, schema_section, Standalone};

    let wasm = module_bytes_with_features("debug_reducers");
    let mut shard = Standalone::start("native-debug-gate");
    shard.publish_module_bytes(&wasm);
    let schema = shard.describe();
    let reducers = schema_section(&schema, "Reducers")
        .as_array()
        .expect("Module reducers");
    assert!(reducers
        .iter()
        .any(|reducer| reducer["source_name"] == "debug_learn_taxi_node"));
    assert!(!reducers
        .iter()
        .any(|reducer| reducer["source_name"] == "debug_native_enter_world"));
    assert!(!reducers
        .iter()
        .any(|reducer| reducer["source_name"] == "debug_native_project"));
    for name in [
        "debug_start_virtual_clock",
        "debug_advance_virtual_clock",
        "debug_prepare_roll_character",
        "debug_advance_roll_batch",
        "debug_prepare_spell_roll_character",
        "debug_prepare_queued_strike_character",
        "debug_prepare_weapon_strike_character",
        "debug_prepare_auto_shot_character",
        "debug_prepare_wand_shot_character",
        "debug_prepare_throw_character",
        "debug_script_swing_draws",
        "debug_put_terrain_cells",
        "debug_put_legacy_terrain",
        "debug_put_navigation_cells",
        "debug_clear_navigation_cells",
        "debug_put_legacy_navigation",
        "debug_raise_wall",
        "debug_assert_unreachable_goal_stops_at_wall",
    ] {
        assert!(!reducers
            .iter()
            .any(|reducer| reducer["source_name"] == name));
    }
    assert!(!schema_section(&schema, "Tables")
        .as_array()
        .expect("Module tables")
        .iter()
        .any(|table| table["source_name"] == "game_conformance_clock"));
    for name in [
        "game_native_conformance_projection",
        "game_native_conformance_cache",
        "game_native_conformance_create",
        "game_native_conformance_birth",
        "game_conformance_swing_random",
        "game_conformance_spell_random",
        "game_conformance_wear_random",
        "game_conformance_scripted_swing_draw",
        "game_conformance_held_spell_draw",
        "game_conformance_schedule_revision",
    ] {
        assert!(!schema_section(&schema, "Tables")
            .as_array()
            .expect("Module tables")
            .iter()
            .any(|table| table["source_name"] == name));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn default_build_does_not_export_taxi_discovery() {
    use lyracore_test_support::{module_bytes_with_features, schema_section, Standalone};

    let wasm = module_bytes_with_features("");
    let mut shard = Standalone::start("taxi-debug-gate");
    shard.publish_module_bytes(&wasm);
    let schema = shard.describe();
    let reducers = schema_section(&schema, "Reducers")
        .as_array()
        .expect("Module reducers");
    assert!(!reducers
        .iter()
        .any(|reducer| reducer["source_name"] == "debug_learn_taxi_node"));
}
