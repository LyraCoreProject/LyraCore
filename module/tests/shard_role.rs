mod support;

use support::{refused, Standalone};

const SPLIT_IN_PLACE: &str = "cannot be split in place";

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_shard_holding_guilds_petitions_or_listings_refuses_a_world_role() {
    let mut shard = Standalone::start("populated-world-role");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    let realm = format!(r#"{{"__identity__":"0x{}"}}"#, "11".repeat(32));
    let role = format!(r#"{{"some":{{"world":{realm}}}}}"#);
    shard.assert_call("operator_add_peer_shard", &[&realm, "\"realm\""]);
    let refuses = |state: &str| {
        refused(&shard, "operator_set_shard_role", &[&role], SPLIT_IN_PLACE);
        assert!(
            shard
                .query_rows("SELECT id FROM game_shard_role")
                .is_empty(),
            "a Shard holding {state} took a World role"
        );
    };

    shard.insert_row(
        "game_guild",
        &[
            ("guild_id", &33),
            ("name_key", &"local guild"),
            ("name", &"Local Guild"),
            ("leader_guid", &7),
            ("team", &469),
        ],
    );
    refuses("a guild");
    shard.assert_sql("DELETE FROM game_guild WHERE guild_id = 33");

    shard.insert_row(
        "game_guild_petition",
        &[
            ("petition_id", &70),
            ("charter_item_guid", &71),
            ("owner_guid", &7),
            ("owner_name", &"Owner"),
            ("team", &469),
            ("name", &"Local Petition"),
        ],
    );
    refuses("a guild petition");
    shard.assert_sql("DELETE FROM game_guild_petition WHERE petition_id = 70");

    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_stage_auction_expiry_fixture", &[]);
    refuses("a Listing");
    shard.assert_sql("DELETE FROM game_auction");

    shard.assert_call("operator_set_shard_role", &[&role]);
    assert_eq!(shard.query_rows("SELECT id FROM game_shard_role").len(), 1);
}
