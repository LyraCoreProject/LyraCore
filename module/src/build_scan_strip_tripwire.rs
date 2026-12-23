// game_tick_pass!(fn ghost_commented_out_pass(ctx) { unreachable!() })
// character_owned!(delete, fn ghost_commented_out_sweep(ctx, character_guid) { unreachable!() })

#[test]
fn commented_out_markers_do_not_register() {
    // Read generated text; registry pointers would require wasm-only imports in native tests.
    let registries = include_str!(concat!(env!("OUT_DIR"), "/package_registries.rs"));
    assert!(
        !registries.contains("ghost_commented_out_pass"),
        "a commented-out game_tick_pass registered — build.rs comment-stripping regressed"
    );
    let sweeps = include_str!(concat!(env!("OUT_DIR"), "/character_sweeps.rs"));
    assert!(
        !sweeps.contains("ghost_commented_out_sweep"),
        "a commented-out character_owned marker registered — build.rs comment-stripping regressed"
    );
}
