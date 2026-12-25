mod support;

use support::Standalone;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn scheduled_bid_expiry_settles_once_and_a_callback_replay_is_a_no_op() {
    let mut standalone = Standalone::start("auction-expiry");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("install_guid_range", &["0"]);
    standalone.clear_schedule("game_event_reaper_schedule");
    standalone.assert_call(
        "set_package_config",
        &["\"auction\"", "\"LogsDB.Transactions\"", "\"true\"", "true"],
    );
    standalone.assert_call("debug_stage_auction_expiry_fixture", &[]);

    standalone.wait_until_call_succeeds("debug_verify_auction_expiry_fixture", &[]);

    for reducer in [
        "debug_replay_auction_expiry_fixture",
        "debug_verify_auction_expiry_fixture",
    ] {
        standalone.assert_call(reducer, &[]);
    }

    let sales = standalone.query_rows("SELECT * FROM game_auction_sale");
    assert_eq!(
        sales.len(),
        1,
        "neither unsold nor replayed auctions log a sale"
    );
    let sale = &sales[0];
    assert_eq!(sale["auction_id"], "5090060");
    assert_eq!(sale["seller_guid"], "5090060");
    assert_eq!(sale["winner_guid"], "5090061");
    assert_eq!(sale["item_guid"], "5090063");
    assert_eq!(sale["item_entry"], "5090060");
    assert_eq!(sale["item_count"], "2");
    assert_eq!(sale["price"], "201");

    standalone.assert_call("debug_stage_legacy_auction_mail_fixture", &[]);

    standalone.publish_module();
    for reducer in [
        "debug_repair_after_publish",
        "debug_verify_auction_expiry_fixture",
        "debug_verify_legacy_auction_mail_repaired",
        "debug_repair_after_publish",
        "debug_verify_legacy_auction_mail_repaired",
    ] {
        standalone.assert_call(reducer, &[]);
    }

    let operations = |table: &str| {
        let mut ids: Vec<_> = standalone
            .query_rows(&format!("SELECT operation_id FROM {table}"))
            .into_iter()
            .map(|row| row["operation_id"].clone())
            .collect();
        ids.sort();
        ids
    };
    let receipts = operations("game_auction_operation_receipt");
    assert!(!receipts.is_empty());
    assert_eq!(
        operations("game_auction_receipt_order"),
        receipts,
        "the repair orders each receipt from before the order once"
    );
}
