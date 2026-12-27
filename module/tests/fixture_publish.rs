mod support;

use std::sync::Barrier;

use support::Standalone;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn concurrent_fixtures_publish_complete_modules() {
    let fixtures: Vec<_> = (0..4)
        .map(|index| Standalone::start(&format!("concurrent-publish-{index}")))
        .collect();
    let ready = Barrier::new(fixtures.len());
    std::thread::scope(|threads| {
        for mut standalone in fixtures {
            let ready = &ready;
            threads.spawn(move || {
                ready.wait();
                standalone.publish_module();
                let counted = standalone
                    .query_rows_anonymous("SELECT COUNT(*) AS count FROM game_item_template")
                    .expect("an anonymous client reads item templates");
                assert_eq!(
                    counted[0]["count"], "10",
                    "init seeds six core and four fixture item templates: {counted:?}"
                );
            });
        }
    });
}
