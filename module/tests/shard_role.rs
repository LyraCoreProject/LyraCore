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

    shard.assert_sql(
        "INSERT INTO game_guild (guild_id,name_key,name,leader_guid,team,motd,info,emblem_style,\
         emblem_color,border_style,border_color,background_color,created_micros) \
         VALUES (33,'local guild','Local Guild',7,469,'','',0,0,0,0,0,0)",
    );
    refuses("a guild");
    shard.assert_sql("DELETE FROM game_guild WHERE guild_id = 33");

    shard.assert_sql(
        "INSERT INTO game_guild_petition (petition_id,charter_item_guid,owner_guid,owner_name,\
         team,name,created_micros) VALUES (70,71,7,'Owner',469,'Local Petition',0)",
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
