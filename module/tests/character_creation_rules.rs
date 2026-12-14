mod support;

use support::{refused, Standalone};

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn realm_creation_rules_apply_at_creation() {
    let mut shard = Standalone::start("creation-rules");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"CREATION\"", &credentials, &credentials],
    );
    let accounts = shard.query_rows("SELECT id FROM game_account WHERE username = 'CREATION'");
    let account = accounts[0]["id"].as_str();
    shard.assert_call("set_character_creation_rules", &["2", "3", "5", "123"]);
    let args = |name: &'static str| [account, name, "1", "1", "0", "0", "0", "0", "0", "0"];
    shard.assert_call("create_character", &args("\"Firstborn\""));
    shard.assert_call("set_gm_level", &["\"Firstborn\"", "1"]);
    shard.assert_call("create_character", &args("\"Secondborn\""));
    refused(
        &shard,
        "create_character",
        &args("\"Thirdborn\""),
        "SERVER_LIMIT",
    );
    for (name, level) in [("Firstborn", "3"), ("Secondborn", "5")] {
        let rows = shard.query_rows(&format!(
            "SELECT level, money FROM game_character WHERE name = '{name}'"
        ));
        assert_eq!(rows[0]["level"], level);
        assert_eq!(rows[0]["money"], "123");
    }
}
