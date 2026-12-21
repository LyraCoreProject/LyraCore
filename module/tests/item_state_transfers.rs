mod support;

use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, FIXTURE_JERKY};
use lyracore_shared::trade::{decode_offer, event_kind};
use support::{actor, refused, Standalone};

const ACTOR: &str = r#"{"guid":1,"ownership":null}"#;

struct Fixture {
    shard: Standalone,
    other: String,
}

fn fixture(name: &str) -> Fixture {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call(
        "create_character",
        &["1", "\"Other\"", "1", "1", "0", "0", "0", "0", "0", "0"],
    );
    let other =
        shard.query_rows("SELECT guid FROM game_character WHERE name = 'Other'")[0]["guid"].clone();
    shard.assert_call("debug_spawn_player_entity", &[&other]);
    shard.assert_sql("UPDATE game_world_entity SET x = 100, y = 100, z = 100 WHERE guid = 1");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = 100, y = 100, z = 100 WHERE guid = {other}"
    ));
    shard.assert_sql("DELETE FROM game_item_instance");
    shard.clear_schedule("game_event_reaper_schedule");
    Fixture { shard, other }
}

impl Fixture {
    fn grant_at(&self, entry: u32, count: u32, slot: u8) -> String {
        self.shard.assert_call(
            "debug_grant_item",
            &["1", &entry.to_string(), &count.to_string()],
        );
        self.shard.assert_sql(&format!(
            "UPDATE game_item_instance SET slot = {slot} WHERE owner_guid = 1 AND entry = {entry}"
        ));
        self.shard.query_rows(&format!(
            "SELECT guid FROM game_item_instance WHERE owner_guid = 1 AND entry = {entry}"
        ))[0]["guid"]
            .clone()
    }

    // A purse row is what an open leaves on an item whose loot is rolled.
    fn open(&self, item: &str) {
        self.shard.insert_row(
            "game_loot_money",
            &[("source_guid", &item), ("owner_guid", &1), ("money", &5)],
        );
    }

    // A spent-charge row is what a cast that spends a charge leaves on an item that cannot stack.
    fn spend_charge(&self, item: &str) {
        self.shard.insert_row(
            "game_item_spell_charges",
            &[("item_guid", &item), ("owner_guid", &1), ("spent", &1)],
        );
    }

    // The row wrapping leaves on a gift.
    fn wrap(&self, item: &str) {
        self.shard.insert_row(
            "game_item_dynflags",
            &[
                ("item_guid", &item),
                ("owner_guid", &1),
                ("unlocked", &false),
                ("wrapped_entry", &FIXTURE_JERKY),
                ("wrapped_unlocked", &false),
                ("gift_creator_guid", &999),
            ],
        );
    }

    fn owner_of(&self, item: &str) -> Vec<String> {
        self.shard
            .query_rows(&format!(
                "SELECT owner_guid FROM game_item_instance WHERE guid = {item}"
            ))
            .into_iter()
            .map(|row| row["owner_guid"].clone())
            .collect()
    }

    fn canceled(&self, recipient: &str) -> usize {
        self.shard
            .query_rows(&format!(
                "SELECT id FROM game_trade_event WHERE recipient_guid = {recipient} AND kind = {}",
                event_kind::TRADE_CANCELED
            ))
            .len()
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_opened_item_cannot_be_mailed() {
    let f = fixture("opened-item-mail");
    let item = f.grant_at(FIXTURE_JERKY, 1, 23);
    f.open(&item);
    f.shard.assert_call("debug_set_money", &["1", "1000"]);

    refused(
        &f.shard,
        "realm_mail_send",
        &[
            ACTOR,
            &f.other,
            "\"Pearls\"",
            "\"\"",
            "0",
            "0",
            &item,
            "true",
        ],
        lyracore_shared::mail::ITEM_HAS_LOOT,
    );

    assert_eq!(f.owner_of(&item), ["1"]);
    assert!(f
        .shard
        .query_rows(&format!(
            "SELECT id FROM game_mail WHERE item_entry = {FIXTURE_JERKY}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_conjured_item_cannot_be_mailed() {
    let f = fixture("conjured-item-mail");
    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET item_flags = 2 WHERE entry = {FIXTURE_JERKY}"
    ));
    let item = f.grant_at(FIXTURE_JERKY, 1, 23);
    f.shard.assert_call("debug_set_money", &["1", "1000"]);

    refused(
        &f.shard,
        "realm_mail_send",
        &[
            ACTOR,
            &f.other,
            "\"Water\"",
            "\"\"",
            "0",
            "0",
            &item,
            "true",
        ],
        lyracore_shared::mail::ITEM_IS_CONJURED,
    );

    assert_eq!(f.owner_of(&item), ["1"]);
    assert!(f
        .shard
        .query_rows(&format!(
            "SELECT id FROM game_mail WHERE item_entry = {FIXTURE_JERKY}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_timed_attachment_even_when_wrapped_stays_with_the_sender() {
    let f = fixture("timed-item-mail");
    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET duration_secs = 60, item_flags = 0 WHERE entry = {FIXTURE_JERKY}"
    ));
    let plain = f.grant_at(FIXTURE_JERKY, 1, 23);
    let gift = f.grant_at(FIXTURE_BLADE, 1, 24);
    f.wrap(&gift);
    f.shard.assert_call("debug_set_money", &["1", "1000"]);

    for item in [&plain, &gift] {
        refused(
            &f.shard,
            "debug_auction_list_from_bags",
            &["1", item, "100", "500"],
            lyracore_shared::auction::AuctionRefusal::ItemNotListable.as_tag(),
        );
        refused(
            &f.shard,
            "realm_mail_send",
            &[ACTOR, &f.other, "\"Gift\"", "\"\"", "50", "0", item, "true"],
            lyracore_shared::mail::ITEM_HAS_DURATION,
        );
        assert_eq!(f.owner_of(item), ["1"]);
    }
    assert_eq!(
        f.shard
            .query_rows("SELECT money FROM game_world_entity WHERE guid = 1")[0]["money"],
        "1000"
    );
    assert!(f
        .shard
        .query_rows("SELECT id FROM game_mail WHERE subject = 'Gift'")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_opened_item_can_be_neither_offered_nor_traded_at_accept() {
    let f = fixture("opened-item-trade");
    let opened = f.grant_at(FIXTURE_JERKY, 1, 23);
    let offered = f.grant_at(FIXTURE_BLADE, 1, 24);
    f.open(&opened);
    let partner = format!(r#"{{"guid":{},"ownership":null}}"#, f.other);
    f.shard.assert_call("gw_initiate_trade", &[ACTOR, &f.other]);
    f.shard.assert_call("gw_begin_trade", &[&partner]);

    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "0", "23"]);
    assert_eq!(f.canceled("1"), 1, "offering an opened item cancels it");
    assert!(f
        .shard
        .query_rows("SELECT id FROM game_trade_slot")
        .is_empty());

    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "0", "24"]);
    assert_eq!(
        f.shard.query_rows("SELECT id FROM game_trade_slot").len(),
        1,
        "the unopened blade is offered"
    );
    f.open(&offered);

    support::expire_trade_delay(&f.shard);
    f.shard.assert_call("gw_accept_trade", &[ACTOR]);
    assert_eq!(
        (f.canceled("1"), f.canceled(&f.other)),
        (2, 0),
        "only the accepting player is told"
    );
    f.shard.assert_call("gw_accept_trade", &[&partner]);
    assert_eq!((f.canceled("1"), f.canceled(&f.other)), (2, 1));

    assert_eq!(f.owner_of(&offered), ["1"], "the trade does not complete");
    assert_eq!(
        f.shard
            .query_rows("SELECT id FROM game_trade_session")
            .len(),
        1,
        "vmangos leaves the trade open"
    );
    let session = &f
        .shard
        .query_rows("SELECT initiator_accepted, target_accepted FROM game_trade_session")[0];
    assert_eq!(
        (
            session["initiator_accepted"].as_str(),
            session["target_accepted"].as_str()
        ),
        ("true", "true"),
        "vmangos keeps a refused accept"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_opened_stack_cannot_be_split() {
    let f = fixture("opened-item-split");
    let stack = f.grant_at(FIXTURE_JERKY, 5, 23);
    f.open(&stack);

    refused(
        &f.shard,
        "debug_split_item",
        &["1", "23", "2", "24"],
        "item:couldnt_split_items",
    );

    let rows = f.shard.query_rows(&format!(
        "SELECT guid, stack_count FROM game_item_instance WHERE owner_guid = 1 AND entry = {FIXTURE_JERKY}"
    ));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["stack_count"], "5");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_item_with_spent_charges_cannot_be_mailed() {
    let f = fixture("spent-charge-mail");
    let item = f.grant_at(FIXTURE_BLADE, 1, 23);
    f.spend_charge(&item);
    f.shard.assert_call("debug_set_money", &["1", "1000"]);

    refused(
        &f.shard,
        "realm_mail_send",
        &[
            ACTOR,
            &f.other,
            "\"Charges\"",
            "\"\"",
            "0",
            "0",
            &item,
            "true",
        ],
        lyracore_shared::mail::ITEM_HAS_SPENT_CHARGES,
    );

    assert_eq!(f.owner_of(&item), ["1"]);
    assert!(f
        .shard
        .query_rows(&format!(
            "SELECT id FROM game_mail WHERE item_entry = {FIXTURE_BLADE}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_traded_item_keeps_its_guid_and_spent_charges() {
    let f = fixture("spent-charge-trade");
    let item = f.grant_at(FIXTURE_BLADE, 1, 23);
    f.spend_charge(&item);
    let partner = format!(r#"{{"guid":{},"ownership":null}}"#, f.other);
    f.shard.assert_call("gw_initiate_trade", &[ACTOR, &f.other]);
    f.shard.assert_call("gw_begin_trade", &[&partner]);
    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "0", "23"]);
    support::expire_trade_delay(&f.shard);
    f.shard.assert_call("gw_accept_trade", &[ACTOR]);
    f.shard.assert_call("gw_accept_trade", &[&partner]);

    let received = f.shard.query_rows(&format!(
        "SELECT guid FROM game_item_instance WHERE owner_guid = {} AND entry = {FIXTURE_BLADE}",
        f.other
    ));
    assert_eq!(received.len(), 1, "the trade completes");
    assert_eq!(received[0]["guid"], item);
    let charges = f
        .shard
        .query_rows("SELECT item_guid, owner_guid, spent FROM game_item_spell_charges");
    assert_eq!(charges.len(), 1, "{charges:?}");
    assert_eq!(
        (
            charges[0]["item_guid"].as_str(),
            charges[0]["owner_guid"].as_str(),
            charges[0]["spent"].as_str()
        ),
        (item.as_str(), f.other.as_str(), "1")
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_mailed_picked_lockbox_arrives_unlocked() {
    let f = fixture("unlocked-mail");
    let item = f.grant_at(FIXTURE_BLADE, 1, 23);
    f.shard.insert_row(
        "game_item_dynflags",
        &[
            ("item_guid", &item),
            ("owner_guid", &1),
            ("unlocked", &true),
            ("wrapped_entry", &0),
            ("wrapped_unlocked", &false),
            ("gift_creator_guid", &0),
        ],
    );
    f.shard.assert_call("debug_set_money", &["1", "1000"]);
    f.shard.assert_call(
        "realm_mail_send",
        &[ACTOR, &f.other, "\"Box\"", "\"\"", "0", "0", &item, "true"],
    );
    let mail = f.shard.query_rows(&format!(
        "SELECT id FROM game_mail WHERE item_entry = {FIXTURE_BLADE}"
    ))[0]["id"]
        .clone();
    assert!(
        f.shard
            .query_rows("SELECT item_guid FROM game_item_dynflags")
            .is_empty(),
        "the sender's Item is gone, and its flags with it"
    );

    f.shard.assert_sql(&format!(
        "UPDATE game_mail SET deliver_micros = 0 WHERE id = {mail}"
    ));
    f.shard.assert_call(
        "realm_mail_take_item",
        &[
            &format!(r#"{{"guid":{},"ownership":null}}"#, f.other),
            &mail,
        ],
    );

    let flags = f
        .shard
        .query_rows("SELECT owner_guid, unlocked FROM game_item_dynflags");
    assert_eq!(flags.len(), 1, "{flags:?}");
    assert_eq!(
        (
            flags[0]["owner_guid"].as_str(),
            flags[0]["unlocked"].as_str()
        ),
        (f.other.as_str(), "true")
    );
    assert!(f
        .shard
        .query_rows("SELECT mail_id FROM game_mail_dynflags")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_transfer_keeps_a_gift_in_the_inbox_wrapped() {
    let source = fixture("gift-mail-transfer-source");
    let item = source.grant_at(FIXTURE_BLADE, 1, 23);
    source.wrap(&item);
    source.shard.assert_call("debug_set_money", &["1", "1000"]);
    source.shard.assert_call(
        "realm_mail_send",
        &[
            ACTOR,
            &source.other,
            "\"Gift\"",
            "\"\"",
            "0",
            "0",
            &item,
            "true",
        ],
    );
    let sent = source.shard.query_rows(&format!(
        "SELECT id FROM game_mail WHERE item_entry = {FIXTURE_BLADE}"
    ))[0]["id"]
        .clone();
    source.shard.assert_sql(&format!(
        "UPDATE game_mail SET deliver_micros = 0 WHERE id = {sent}"
    ));
    source
        .shard
        .assert_call("realm_mail_mark_read", &[&actor(&source.other), &sent]);
    let deadline = source
        .shard
        .query_rows("SELECT expires FROM game_mail_read_deadline");
    assert_eq!(deadline.len(), 1);
    let timer = || {
        source.shard.query_rows(&format!(
            "SELECT scheduled_id, scheduled_at FROM game_mail_timer WHERE mail_id = {sent}"
        ))
    };
    let armed = timer();
    assert_eq!(armed.len(), 1);
    source
        .shard
        .assert_call("realm_mail_mark_read", &[&actor(&source.other), &sent]);
    assert_eq!(timer(), armed, "a repeat read keeps the original timer");
    source.shard.assert_call(
        "begin_transfer",
        &[
            "5090097",
            &actor(&source.other),
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
            "true",
        ],
    );
    let out = source
        .shard
        .query_rows("SELECT blob FROM game_transfer_out WHERE transfer_id = 5090097");
    let blob = serde_json::to_string(out[0]["blob"].strip_prefix("0x").unwrap()).unwrap();

    let mut destination = Standalone::start("gift-mail-transfer-destination");
    destination.publish_module();
    destination.assert_call("claim_operator", &[]);
    destination.assert_call("install_guid_range", &["1000000000"]);
    // An earlier Mail, so the arriving one cannot keep its id.
    destination.assert_call("debug_seed_mail", &["1", "2", "\"First\"", "\"\"", "0"]);
    let system = actor(0);
    destination.assert_call("import_character_blob", &["5090097", &blob, &system]);
    source
        .shard
        .assert_call("confirm_import", &["5090097", &system]);
    source
        .shard
        .assert_call("finish_transfer", &["5090097", &system]);

    let arrived = destination.query_rows(&format!(
        "SELECT id FROM game_mail WHERE recipient_guid = {}",
        source.other
    ));
    assert_eq!(arrived.len(), 1, "{arrived:?}");
    assert_ne!(arrived[0]["id"], sent);
    let guids = destination.query_rows("SELECT mail_id, item_guid FROM game_mail_item_guid");
    assert_eq!(guids.len(), 1);
    assert_eq!(guids[0]["mail_id"], arrived[0]["id"]);
    assert_eq!(guids[0]["item_guid"], item);
    let limits = destination.query_rows("SELECT mail_id, expires FROM game_mail_read_deadline");
    assert_eq!(limits.len(), 1);
    assert_eq!(limits[0]["mail_id"], arrived[0]["id"]);
    assert_eq!(limits[0]["expires"], deadline[0]["expires"]);
    assert!(source
        .shard
        .query_rows("SELECT mail_id FROM game_mail_read_deadline")
        .is_empty());
    let flags = destination.query_rows("SELECT mail_id, dynflags FROM game_mail_dynflags");
    assert_eq!(flags.len(), 1, "{flags:?}");
    assert_eq!(flags[0]["mail_id"], arrived[0]["id"]);
    assert!(flags[0]["dynflags"].contains("999"), "{flags:?}");
    assert!(source
        .shard
        .query_rows("SELECT mail_id FROM game_mail_dynflags")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_trade_window_shows_a_gift_wrapped_and_names_its_wrapper() {
    let f = fixture("gift-trade-window");
    let item = f.grant_at(FIXTURE_BLADE, 1, 23);
    f.wrap(&item);
    let partner = format!(r#"{{"guid":{},"ownership":null}}"#, f.other);
    f.shard.assert_call("gw_initiate_trade", &[ACTOR, &f.other]);
    f.shard.assert_call("gw_begin_trade", &[&partner]);

    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "0", "23"]);

    let offers = f.shard.query_rows(&format!(
        "SELECT payload FROM game_trade_event WHERE recipient_guid = {} AND kind = {}",
        f.other,
        event_kind::OFFER_PARTNER
    ));
    let (_, slots) = offers
        .iter()
        .filter_map(|row| decode_offer(&row["payload"]))
        .find(|(_, slots)| !slots.is_empty())
        .unwrap_or_else(|| panic!("the partner sees the offered Item: {offers:?}"));
    assert_eq!((slots[0].wrapped, slots[0].gift_creator_guid), (true, 999));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_traded_gift_keeps_its_guid_and_wrapping() {
    let f = fixture("gift-trade");
    let item = f.grant_at(FIXTURE_BLADE, 1, 23);
    f.wrap(&item);
    let partner = format!(r#"{{"guid":{},"ownership":null}}"#, f.other);
    f.shard.assert_call("gw_initiate_trade", &[ACTOR, &f.other]);
    f.shard.assert_call("gw_begin_trade", &[&partner]);
    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "0", "23"]);
    support::expire_trade_delay(&f.shard);
    f.shard.assert_call("gw_accept_trade", &[ACTOR]);
    f.shard.assert_call("gw_accept_trade", &[&partner]);

    let received = f.shard.query_rows(&format!(
        "SELECT guid FROM game_item_instance WHERE owner_guid = {} AND entry = {FIXTURE_BLADE}",
        f.other
    ));
    assert_eq!(received.len(), 1, "the trade completes");
    assert_eq!(received[0]["guid"], item);
    let gifts = f.shard.query_rows("SELECT * FROM game_item_dynflags");
    assert_eq!(gifts.len(), 1, "{gifts:?}");
    assert_eq!(
        (
            gifts[0]["item_guid"].as_str(),
            gifts[0]["owner_guid"].as_str(),
            gifts[0]["wrapped_entry"].as_str()
        ),
        (
            received[0]["guid"].as_str(),
            f.other.as_str(),
            FIXTURE_JERKY.to_string().as_str()
        )
    );
    assert_eq!(
        gifts[0]["gift_creator_guid"], "1",
        "vmangos names the giver"
    );
}
