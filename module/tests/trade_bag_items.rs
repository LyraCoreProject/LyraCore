mod support;

use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, FIXTURE_JERKY, FIXTURE_REINS};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::unit_flags::IN_COMBAT;
use lyracore_shared::spell::taxonomy::{E_ENCHANT_ITEM_TEMPORARY, P_ENCHANT_ID, T_SELF};
use lyracore_shared::trade::{decode_offer, event_kind, OfferSlot};
use support::{number, Standalone};

const ACTOR: &str = r#"{"guid":1,"ownership":null}"#;
const BAG_SLOT: &str = "120";
const BANK_SLOT: &str = "39";
const POISON: u32 = 5_090_200;
const POISON_ENCHANTMENT: u32 = 323;
const POISON_CHARGES: u32 = 40;
const VIRTUAL_START_MICROS: i64 = 1_800_000_000_000_000;

struct Fixture {
    shard: Standalone,
    other: String,
    partner: String,
}

fn fixture(name: &str) -> Fixture {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_sql("DELETE FROM game_item_instance");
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
    let partner = format!(r#"{{"guid":{other},"ownership":null}}"#);
    Fixture {
        shard,
        other,
        partner,
    }
}

impl Fixture {
    fn open_trade(&self) {
        self.shard
            .assert_call("gw_initiate_trade", &[ACTOR, &self.other]);
        self.shard.assert_call("gw_begin_trade", &[&self.partner]);
    }

    fn equip_bag(&self) {
        self.shard.assert_sql(&format!(
            "UPDATE game_item_template SET class = 1, subclass = 0, inventory_type = 18, \
             container_slots = 4, max_stack = 1 WHERE entry = {FIXTURE_BLADE}"
        ));
        self.grant_at(FIXTURE_BLADE, 1, "19", false);
    }

    fn grant_at(&self, entry: u32, count: u32, slot: &str, soulbound: bool) {
        self.shard.assert_call(
            "debug_grant_item",
            &["1", &entry.to_string(), &count.to_string()],
        );
        self.shard.assert_sql(&format!(
            "UPDATE game_item_instance SET slot = {slot}, soulbound = {soulbound} \
             WHERE owner_guid = 1 AND entry = {entry}"
        ));
    }

    fn enter_combat(&self) {
        self.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET unit_flags = {IN_COMBAT}, combat_active = true, \
             combat_until_ms = 1800000000000 WHERE guid = 1"
        ));
    }

    fn max_health(&self) -> u32 {
        number(
            &self
                .shard
                .query_rows("SELECT max_health FROM game_world_entity WHERE guid = 1")[0],
            "max_health",
        )
    }

    fn make_armour(&self, entry: u32) {
        self.shard.assert_sql(&format!(
            "UPDATE game_item_template SET class = 4, subclass = 1, inventory_type = 5 \
             WHERE entry = {entry}"
        ));
    }

    fn poison_the_equipped_weapon(&self) {
        self.shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &POISON),
                ("name", &"Trade poison"),
                ("range_yd", &5),
                ("school_mask", &1),
            ],
        );
        self.shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(POISON, 0)),
                ("spell_id", &POISON),
                ("kind", &E_ENCHANT_ITEM_TEMPORARY),
                ("base_points", &60),
                ("target", &T_SELF),
                ("p_0", &POISON_ENCHANTMENT),
                ("p_0_kind", &P_ENCHANT_ID),
            ],
        );
        self.shard.insert_row(
            "game_item_enchantment",
            &[
                ("id", &82688),
                ("enchant_id", &POISON_ENCHANTMENT),
                ("kind", &1),
            ],
        );
        self.shard.insert_row(
            "game_spell_enchant_charges",
            &[("spell_id", &POISON), ("charges", &POISON_CHARGES)],
        );
        self.shard.assert_sql(&format!(
            "UPDATE game_item_template SET spellid_1 = {POISON}, spelltrigger_1 = 0 \
             WHERE entry = {FIXTURE_JERKY}"
        ));
        self.shard
            .assert_call("debug_grant_item", &["1", &FIXTURE_JERKY.to_string(), "1"]);
        let vial_slot = self.shard.query_rows(&format!(
            "SELECT slot FROM game_item_instance WHERE entry = {FIXTURE_JERKY}"
        ))[0]["slot"]
            .clone();
        self.shard
            .assert_call("debug_use_item_on_item", &["1", &vial_slot, "15"]);
        for _ in 0..20 {
            if !self.enchantments().is_empty() {
                return;
            }
            self.shard
                .assert_call("debug_advance_virtual_clock", &["50000"]);
        }
        panic!("the poison never coated the weapon");
    }

    fn enchantments(&self) -> Vec<support::Row> {
        self.shard.query_rows(
            "SELECT item_guid, enchant_id, charges, expires_at FROM game_temporary_enchantment",
        )
    }

    fn accept_both(&self) {
        support::expire_trade_delay(&self.shard);
        self.shard.assert_call("gw_accept_trade", &[ACTOR]);
        self.shard.assert_call("gw_accept_trade", &[&self.partner]);
    }

    fn events(&self, recipient_guid: &str, kind: u8) -> Vec<support::Row> {
        self.shard.query_rows(&format!(
            "SELECT * FROM game_trade_event WHERE recipient_guid = {recipient_guid} AND kind = {kind}"
        ))
    }

    fn last_offer(&self, recipient_guid: &str, kind: u8) -> Vec<OfferSlot> {
        let events = self.events(recipient_guid, kind);
        let last = events
            .iter()
            .max_by_key(|event| number::<u64>(event, "id"))
            .expect("an offer event");
        decode_offer(&last["payload"]).expect("offer payload").1
    }

    fn offered_rows(&self) -> Vec<support::Row> {
        let mut rows = self.shard.query_rows("SELECT * FROM game_trade_slot");
        rows.sort_by_key(|row| {
            (
                number::<u8>(row, "trade_slot"),
                number::<u64>(row, "owner_guid"),
            )
        });
        rows
    }

    fn assert_canceled_only_for_actor(&self, trade_slot: &str, inv_slot: &str, canceled: usize) {
        let before = self.offered_rows();
        self.shard
            .assert_call("gw_set_trade_item", &[ACTOR, trade_slot, inv_slot]);
        assert_eq!(
            self.events("1", event_kind::TRADE_CANCELED).len(),
            canceled,
            "trade slot {trade_slot} from slot {inv_slot}"
        );
        assert!(self
            .events(&self.other, event_kind::TRADE_CANCELED)
            .is_empty());
        assert_eq!(self.offered_rows(), before);
        assert_eq!(
            self.shard
                .query_rows("SELECT * FROM game_trade_session")
                .len(),
            1,
            "the session stays open"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn death_keeps_an_open_trade_until_logout_clears_the_offer_and_notifies_the_partner() {
    let f = fixture("trade-death-logout");
    f.equip_bag();
    f.grant_at(FIXTURE_JERKY, 5, BAG_SLOT, false);
    f.open_trade();
    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "0", BAG_SLOT]);
    f.shard.assert_call("debug_set_health", &["1", "0"]);
    assert_eq!(f.offered_rows().len(), 1);
    assert!(f.events(&f.other, event_kind::TRADE_CANCELED).is_empty());
    support::expire_trade_delay(&f.shard);
    f.shard.assert_call("gw_accept_trade", &[&f.partner]);
    assert_eq!(f.events("1", event_kind::TRADE_ACCEPT).len(), 1);

    f.shard.assert_call("debug_logout_character", &["1"]);
    assert!(f.offered_rows().is_empty());
    assert!(f
        .shard
        .query_rows("SELECT * FROM game_trade_session")
        .is_empty());
    assert_eq!(f.events(&f.other, event_kind::TRADE_CANCELED).len(), 1);
    assert_eq!(
        f.shard.query_rows(&format!(
            "SELECT owner_guid FROM game_item_instance WHERE entry = {FIXTURE_JERKY}"
        ))[0]["owner_guid"],
        "1"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn moving_or_teleporting_out_of_interaction_range_cancels_both_trade_windows() {
    use lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT;

    let f = fixture("trade-move-away");
    let map = f
        .shard
        .query_rows("SELECT map_id FROM game_world_entity WHERE guid = 1")[0]["map_id"]
        .clone();
    let teleport = |x: &str| {
        f.shard
            .assert_call("debug_teleport", &["1", &map, x, "100", "100", "0"])
    };
    f.open_trade();
    teleport("104");
    assert!(f.events(&f.other, event_kind::TRADE_CANCELED).is_empty());
    teleport("109");
    // Nine yards still permits a fresh invitation.
    f.open_trade();
    f.shard.assert_call(
        "gw_movement_update",
        &[
            &f.partner,
            &MSG_MOVE_HEARTBEAT.to_string(),
            "[]",
            "99",
            "100",
            "100",
            "0",
            "1",
        ],
    );
    for guid in ["1", f.other.as_str()] {
        assert_eq!(f.events(guid, event_kind::TRADE_CANCELED).len(), 2);
    }
    assert!(f
        .shard
        .query_rows("SELECT * FROM game_trade_session")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn busy_and_ignore_cancel_pending_and_open_trades_for_both_characters() {
    let f = fixture("trade-busy-ignore");
    f.equip_bag();
    f.grant_at(FIXTURE_JERKY, 5, BAG_SLOT, false);

    for (request, kind) in [
        ("gw_busy_trade", event_kind::BUSY),
        ("gw_ignore_trade", event_kind::IGNORE_YOU),
    ] {
        for open in [false, true] {
            let actor = if open {
                f.open_trade();
                f.shard
                    .assert_call("gw_set_trade_item", &[ACTOR, "0", BAG_SLOT]);
                assert_eq!(f.offered_rows().len(), 1);
                ACTOR
            } else {
                f.shard.assert_call("gw_initiate_trade", &[ACTOR, &f.other]);
                f.partner.as_str()
            };

            f.shard.assert_sql("DELETE FROM game_trade_event");
            f.shard.assert_call(request, &[actor]);
            assert!(f
                .shard
                .query_rows("SELECT * FROM game_trade_session")
                .is_empty());
            assert!(f.offered_rows().is_empty());
            assert_eq!(
                f.shard.query_rows("SELECT * FROM game_trade_event").len(),
                2
            );
            assert_eq!(f.events("1", kind)[0]["other_guid"], f.other);
            assert_eq!(f.events(&f.other, kind)[0]["other_guid"], "1");
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_trade_detaches_the_givers_item_and_restores_it_without_a_loot_receipt() {
    use support::{actor, enter_viewer, enter_viewer_beside, object_updates, NativeAudience};

    let f = fixture("trade-item-packets");
    let shard = &f.shard;
    let (giver, sender) = enter_viewer(shard, "Giver");
    let (recipient, mut receiver) = enter_viewer_beside(shard, "Receiver", giver);
    shard.assert_call(
        "debug_grant_item",
        &[&giver.to_string(), &FIXTURE_JERKY.to_string(), "5"],
    );
    let item = &shard.query_rows(&format!(
        "SELECT guid, slot FROM game_item_instance WHERE owner_guid = {giver} AND entry = {FIXTURE_JERKY}"
    ))[0];
    let guid: u64 = number(item, "guid");
    shard.assert_call(
        "gw_initiate_trade",
        &[&actor(giver), &recipient.to_string()],
    );
    shard.assert_call("gw_begin_trade", &[&actor(recipient)]);
    shard.assert_call("gw_set_trade_item", &[&actor(giver), "0", &item["slot"]]);
    support::expire_trade_delay(shard);
    shard.assert_call("gw_accept_trade", &[&actor(giver)]);
    let commit = receiver
        .call(
            "native_world_receive",
            serde_json::json!([0x011a, 1u32.to_le_bytes()]),
        )
        .unwrap();
    let packets = commit.packets();
    let detached = object_updates(packets, sender.connection_id(), guid);
    let restored = object_updates(packets, receiver.connection_id(), guid);
    assert_eq!(detached.len(), 1);
    assert_eq!(detached[0].0, 2);
    assert_eq!(detached[0].1["field_6"], giver);
    assert!(!detached[0].1.contains_key("field_8"));
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].0, 2);
    assert_eq!(restored[0].1["field_6"], recipient);
    assert_eq!(restored[0].1["field_8"], recipient);
    assert!(!packets.iter().any(|packet| matches!(packet.audience,
        NativeAudience::Connection(id) if id == receiver.connection_id())
        && packet.opcode == Some(0x0166)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_item_from_a_bag_is_shown_to_the_partner_and_moves_to_them() {
    let f = fixture("trade-bag-item");
    f.equip_bag();
    f.grant_at(FIXTURE_JERKY, 5, BAG_SLOT, false);
    let item = f.shard.query_rows(&format!(
        "SELECT guid FROM game_item_instance WHERE entry = {FIXTURE_JERKY}"
    ))[0]["guid"]
        .clone();
    f.open_trade();

    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "0", BAG_SLOT]);

    let rows = f.offered_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["item_guid"], item);
    assert!(f.events("1", event_kind::OFFER_SELF).is_empty());
    {
        let offer = f.last_offer(&f.other, event_kind::OFFER_PARTNER);
        assert_eq!(offer.len(), 1);
        assert_eq!(
            (offer[0].trade_slot, offer[0].entry, offer[0].stack_count),
            (0, FIXTURE_JERKY, 5)
        );
    }

    f.accept_both();

    assert!(f
        .shard
        .query_rows(&format!(
            "SELECT * FROM game_item_instance WHERE owner_guid = 1 AND entry = {FIXTURE_JERKY}"
        ))
        .is_empty());
    let received = f.shard.query_rows(&format!(
        "SELECT guid, stack_count FROM game_item_instance \
         WHERE owner_guid = {} AND entry = {FIXTURE_JERKY}",
        f.other
    ));
    assert_eq!(received.len(), 1);
    assert_eq!(received[0]["guid"], item);
    assert_eq!(received[0]["stack_count"], "5");
    for guid in ["1", f.other.as_str()] {
        assert_eq!(f.events(guid, event_kind::TRADE_COMPLETE).len(), 1);
    }
    assert!(f
        .shard
        .query_rows("SELECT * FROM game_trade_session")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_full_backpack_can_receive_a_whole_stack_once_in_its_last_partial_stack() {
    let f = fixture("trade-full-merge");
    f.shard.assert_call(
        "debug_grant_item",
        &[&f.other, &FIXTURE_JERKY.to_string(), "315"],
    );
    let partial = f
        .shard
        .query_rows("SELECT guid FROM game_item_instance WHERE stack_count = 15")[0]["guid"]
        .clone();
    f.grant_at(FIXTURE_JERKY, 10, "23", false);
    f.shard
        .assert_call("gw_split_item", &[ACTOR, "23", "24", "5"]);
    f.open_trade();
    for (slot, source) in [("0", "23"), ("1", "24")] {
        f.shard
            .assert_call("gw_set_trade_item", &[ACTOR, slot, source]);
    }
    f.accept_both();
    assert_eq!(f.events(&f.other, event_kind::INV_FULL_SELF).len(), 1);
    assert_eq!(f.offered_rows().len(), 2);
    assert!(f
        .shard
        .query_rows("SELECT id FROM game_trade_transaction")
        .is_empty());
    f.shard.assert_call("gw_clear_trade_item", &[ACTOR, "1"]);
    f.accept_both();
    assert_eq!(f.events(&f.other, event_kind::TRADE_COMPLETE).len(), 1);
    let received = f.shard.query_rows(&format!(
        "SELECT guid, stack_count FROM game_item_instance WHERE owner_guid = {}",
        f.other
    ));
    assert_eq!(received.len(), 16);
    assert!(received.iter().all(|row| row["stack_count"] == "20"));
    assert!(received.iter().any(|row| row["guid"] == partial));
    let left = f
        .shard
        .query_rows("SELECT slot, stack_count FROM game_item_instance WHERE owner_guid = 1");
    assert_eq!(left.len(), 1);
    assert_eq!(left[0]["slot"], "24");
    assert_eq!(left[0]["stack_count"], "5");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_trade_tops_up_partial_stacks_and_keeps_the_offered_guid_on_the_remainder() {
    let f = fixture("trade-remainder");
    f.shard.assert_call(
        "debug_grant_item",
        &[&f.other, &FIXTURE_JERKY.to_string(), "18"],
    );
    let partial = f.shard.query_rows("SELECT guid FROM game_item_instance")[0]["guid"].clone();
    f.grant_at(FIXTURE_JERKY, 5, "23", false);
    f.open_trade();
    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "0", "23"]);
    let offered = f.offered_rows()[0]["item_guid"].clone();
    f.accept_both();
    let rows = f
        .shard
        .query_rows("SELECT guid, owner_guid, stack_count FROM game_item_instance");
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row["owner_guid"] == f.other));
    for (guid, count) in [(partial, "20"), (offered, "3")] {
        assert!(rows
            .iter()
            .any(|row| row["guid"] == guid && row["stack_count"] == count));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_trade_counts_banked_items_and_the_whole_offer_against_the_unique_limit() {
    let f = fixture("trade-unique");
    f.shard.assert_call(
        "set_package_config",
        &["\"trade\"", "\"LogsDB.Transactions\"", "\"true\"", "true"],
    );
    f.shard.assert_call(
        "debug_grant_item",
        &[&f.other, &FIXTURE_JERKY.to_string(), "1"],
    );
    f.shard.assert_sql(&format!(
        "UPDATE game_item_instance SET slot = {BANK_SLOT} WHERE owner_guid = {}",
        f.other
    ));
    f.grant_at(FIXTURE_JERKY, 2, "23", false);
    f.shard
        .assert_call("gw_split_item", &[ACTOR, "23", "24", "1"]);
    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_count = 2 WHERE entry = {FIXTURE_JERKY}"
    ));
    f.open_trade();
    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "0", "23"]);
    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "1", "24"]);
    f.accept_both();
    assert_eq!(f.events(&f.other, event_kind::INV_FULL_SELF).len(), 1);
    assert_eq!(f.offered_rows().len(), 2);
    let attempts = || f.shard.query_rows("SELECT * FROM game_trade_transaction");
    let refused = attempts();
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0]["initiator_guid"], "1");
    assert_eq!(refused[0]["target_guid"], f.other);
    assert_eq!(refused[0]["initiator_spell"], "0");
    for offered in f.offered_rows() {
        assert!(refused[0]["items"].contains(offered["item_guid"].as_str()));
    }
    f.shard.assert_call("gw_clear_trade_item", &[ACTOR, "1"]);
    f.accept_both();
    assert_eq!(f.events(&f.other, event_kind::TRADE_COMPLETE).len(), 1);
    assert_eq!(attempts().len(), 2);
    let rows = f.shard.query_rows(&format!(
        "SELECT slot, stack_count FROM game_item_instance WHERE owner_guid = {}",
        f.other
    ));
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row["stack_count"] == "1"));
    assert!(rows.iter().any(|row| row["slot"] == BANK_SLOT));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_lower_stack_cap_rolls_back_both_offers_without_losing_items() {
    let f = fixture("trade-stack-cap");
    f.grant_at(FIXTURE_JERKY, 5, "23", false);
    f.shard.assert_call(
        "debug_grant_item",
        &[&f.other, &FIXTURE_BLADE.to_string(), "1"],
    );
    f.open_trade();
    for actor in [ACTOR, f.partner.as_str()] {
        f.shard
            .assert_call("gw_set_trade_item", &[actor, "0", "23"]);
    }
    support::expire_trade_delay(&f.shard);
    f.shard.assert_call("gw_accept_trade", &[ACTOR]);
    let items = || {
        let mut rows = f.shard.query_rows("SELECT * FROM game_item_instance");
        rows.sort_by_key(|row| number::<u64>(row, "guid"));
        rows
    };
    let before = items();
    let offers = f.offered_rows();
    assert_eq!(offers.len(), 2);
    let session = f.shard.query_rows("SELECT * FROM game_trade_session");
    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 4 WHERE entry = {FIXTURE_JERKY}"
    ));

    // The blade is delivered first. Refusing the jerky must undo that delivery too.
    assert!(!f
        .shard
        .call("gw_accept_trade", &[&f.partner])
        .status
        .success());
    assert_eq!(items(), before);
    assert_eq!(f.offered_rows(), offers);
    assert_eq!(
        f.shard.query_rows("SELECT * FROM game_trade_session"),
        session
    );
    assert!(f.events("1", event_kind::TRADE_COMPLETE).is_empty());

    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 20 WHERE entry = {FIXTURE_JERKY}"
    ));
    f.shard.assert_call("gw_accept_trade", &[&f.partner]);
    let after = items();
    assert_eq!(after.len(), 2);
    assert!(after.iter().any(|row| row["owner_guid"] == f.other
        && number::<u32>(row, "entry") == FIXTURE_JERKY
        && row["stack_count"] == "5"));
    assert!(after.iter().any(|row| row["owner_guid"] == "1"
        && number::<u32>(row, "entry") == FIXTURE_BLADE
        && row["stack_count"] == "1"));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn permanent_trade_enchants_train_once_by_recipe_difficulty() {
    use lyracore_shared::spell::taxonomy::E_ENCHANT_ITEM;
    const SPELL: u32 = 5091960;
    const ENCHANT: u32 = 5091961;
    let f = fixture("trade-enchant-skill");
    let shard = &f.shard;
    shard.assert_call("debug_set_level", &[&f.other, "20"]);
    shard.assert_call("debug_set_skill", &[&f.other, "333", "50"]);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &SPELL),
            ("name", &"Trade enchant"),
            ("school_mask", &1),
            ("spell_level", &1),
            ("equipped_item_class", &-1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SPELL, 0)),
            ("spell_id", &SPELL),
            ("kind", &E_ENCHANT_ITEM),
            ("target", &T_SELF),
            ("p_0", &ENCHANT),
            ("p_0_kind", &P_ENCHANT_ID),
        ],
    );
    shard.insert_row(
        "game_item_enchantment",
        &[
            ("id", &(u64::from(ENCHANT) << 8)),
            ("enchant_id", &ENCHANT),
            ("kind", &lyracore_shared::item_property::STAMINA),
            ("amount", &3),
        ],
    );
    shard.insert_row(
        "game_skill_ability",
        &[
            ("id", &SPELL),
            ("spell_id", &SPELL),
            ("skill_line", &333),
            ("green", &25),
            ("gray", &50),
        ],
    );
    shard.assert_call("debug_learn_spell", &[&f.other, &SPELL.to_string()]);
    f.grant_at(FIXTURE_BLADE, 1, "23", false);
    for expected in [50, 51] {
        if expected == 51 {
            shard.assert_sql(&format!(
                "UPDATE game_skill_ability SET green = 75, gray = 100 WHERE spell_id = {SPELL}"
            ));
        }
        f.open_trade();
        shard.assert_call("gw_set_trade_item", &[ACTOR, "6", "23"]);
        // Stage the pending spell. Both validation and commit run on accept.
        shard.assert_sql(&format!(
            "UPDATE game_trade_slot SET partner_spell = {SPELL} WHERE owner_guid = 1"
        ));
        f.accept_both();
        assert!(f.offered_rows().is_empty());
        assert_eq!(
            shard.query_rows(
                "SELECT enchant_id FROM game_item_instance WHERE owner_guid = 1 AND slot = 23"
            )[0]["enchant_id"],
            ENCHANT.to_string()
        );
        assert_eq!(shard.query_rows(&format!("SELECT current FROM game_player_skill WHERE character_guid = {} AND skill_line = 333", f.other))[0]["current"], expected.to_string());
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_soulbound_item_goes_in_the_will_not_be_traded_slot_only_and_stays_with_its_owner() {
    let f = fixture("trade-soulbound-untraded");
    f.grant_at(FIXTURE_REINS, 1, "23", true);
    let item = f.shard.query_rows("SELECT guid FROM game_item_instance")[0]["guid"].clone();
    f.open_trade();

    f.assert_canceled_only_for_actor("1", "23", 1);

    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "6", "23"]);
    let rows = f.offered_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (
            rows[0]["trade_slot"].as_str(),
            rows[0]["item_guid"].as_str()
        ),
        ("6", item.as_str())
    );
    assert!(f.events("1", event_kind::OFFER_SELF).is_empty());
    {
        let offer = f.last_offer(&f.other, event_kind::OFFER_PARTNER);
        assert_eq!(offer.len(), 1);
        assert_eq!((offer[0].trade_slot, offer[0].entry), (6, FIXTURE_REINS));
    }

    f.accept_both();

    let owned = f.shard.query_rows(&format!(
        "SELECT guid, owner_guid, slot FROM game_item_instance WHERE entry = {FIXTURE_REINS}"
    ));
    assert_eq!(owned.len(), 1);
    assert_eq!(
        (
            owned[0]["guid"].as_str(),
            owned[0]["owner_guid"].as_str(),
            owned[0]["slot"].as_str()
        ),
        (item.as_str(), "1", "23")
    );
    for guid in ["1", f.other.as_str()] {
        assert_eq!(f.events(guid, event_kind::TRADE_COMPLETE).len(), 1);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refused_offer_answers_trade_canceled_to_the_offerer_and_leaves_the_trade_as_it_was() {
    let f = fixture("trade-offer-refusals");
    f.equip_bag();
    f.grant_at(FIXTURE_JERKY, 5, BAG_SLOT, false);
    f.grant_at(FIXTURE_REINS, 1, BANK_SLOT, false);
    f.open_trade();

    f.assert_canceled_only_for_actor("0", BANK_SLOT, 1);
    f.assert_canceled_only_for_actor("0", "30", 2);
    f.assert_canceled_only_for_actor("7", BAG_SLOT, 3);
    f.assert_canceled_only_for_actor("7", "4", 4);

    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "0", BAG_SLOT]);
    f.assert_canceled_only_for_actor("0", BAG_SLOT, 5);
    f.assert_canceled_only_for_actor("1", BAG_SLOT, 6);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_equipped_weapon_is_offered_and_taken_off_at_the_trade_commit() {
    let f = fixture("trade-equipped-weapon");
    // The fixture blade binds on equip, and a soulbound item cannot be traded.
    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET stat_stamina = 10, bonding = 0 WHERE entry = {FIXTURE_BLADE}"
    ));
    let bare_health = f.max_health();
    f.grant_at(FIXTURE_BLADE, 1, "23", false);
    f.shard.assert_call("debug_equip_item", &["1", "23"]);
    assert!(f.max_health() > bare_health, "the blade's stamina applies");
    f.open_trade();

    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "0", "15"]);

    assert_eq!(f.offered_rows().len(), 1);
    assert!(f.events("1", event_kind::TRADE_CANCELED).is_empty());
    assert_eq!(
        f.last_offer(&f.other, event_kind::OFFER_PARTNER)[0].entry,
        FIXTURE_BLADE
    );
    assert_eq!(
        f.shard
            .query_rows("SELECT slot FROM game_item_instance WHERE owner_guid = 1")[0]["slot"],
        "15",
        "the blade stays equipped until the Trade Commit"
    );

    f.accept_both();

    assert!(f
        .shard
        .query_rows("SELECT * FROM game_item_instance WHERE owner_guid = 1")
        .is_empty());
    assert_eq!(f.max_health(), bare_health, "its stamina leaves");
    let received = f.shard.query_rows(&format!(
        "SELECT slot FROM game_item_instance WHERE owner_guid = {} AND entry = {FIXTURE_BLADE}",
        f.other
    ));
    assert_eq!(received.len(), 1);
    assert!(number::<u8>(&received[0], "slot") >= 23, "it is carried");
    for guid in ["1", f.other.as_str()] {
        assert_eq!(f.events(guid, event_kind::TRADE_COMPLETE).len(), 1);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_equipped_item_that_cannot_be_unequipped_is_refused_at_accept_and_when_offered() {
    let f = fixture("trade-equipped-in-combat");
    f.make_armour(FIXTURE_REINS);
    f.grant_at(FIXTURE_REINS, 1, "4", false);
    f.grant_at(FIXTURE_BLADE, 1, "15", false);
    f.open_trade();
    f.shard.assert_call("gw_set_trade_item", &[ACTOR, "0", "4"]);
    assert_eq!(f.offered_rows().len(), 1);
    support::expire_trade_delay(&f.shard);
    f.shard.assert_call("gw_accept_trade", &[&f.partner]);
    f.enter_combat();

    f.shard.assert_call("gw_accept_trade", &[ACTOR]);

    assert_eq!(f.events("1", event_kind::TRADE_CANCELED).len(), 1);
    assert!(f.events(&f.other, event_kind::TRADE_CANCELED).is_empty());
    for guid in ["1", f.other.as_str()] {
        assert!(f.events(guid, event_kind::TRADE_COMPLETE).is_empty());
    }
    assert_eq!(
        f.shard.query_rows(&format!(
            "SELECT slot FROM game_item_instance WHERE entry = {FIXTURE_REINS}"
        ))[0]["slot"],
        "4"
    );
    f.assert_canceled_only_for_actor("1", "4", 2);

    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "2", "15"]);
    assert_eq!(f.offered_rows().len(), 2, "a weapon can come off in combat");
    assert_eq!(f.events("1", event_kind::TRADE_CANCELED).len(), 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_equipped_bag_cancels_the_offer_but_may_go_in_the_will_not_be_traded_slot() {
    let f = fixture("trade-equipped-bag");
    f.equip_bag();
    f.open_trade();

    f.assert_canceled_only_for_actor("0", "19", 1);

    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "6", "19"]);
    assert_eq!(f.offered_rows().len(), 1);
    f.accept_both();
    let bag = f.shard.query_rows(&format!(
        "SELECT owner_guid, slot FROM game_item_instance WHERE entry = {FIXTURE_BLADE}"
    ));
    assert_eq!(bag.len(), 1);
    assert_eq!(
        (bag[0]["owner_guid"].as_str(), bag[0]["slot"].as_str()),
        ("1", "19"),
        "the bag never changes hands"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_traded_weapon_keeps_its_temporary_enchantment_and_the_time_left_on_it() {
    let f = fixture("trade-temporary-enchantment");
    f.shard.assert_call(
        "debug_start_virtual_clock",
        &[&VIRTUAL_START_MICROS.to_string()],
    );
    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET bonding = 0 WHERE entry = {FIXTURE_BLADE}"
    ));
    f.grant_at(FIXTURE_BLADE, 1, "23", false);
    f.shard.assert_call("debug_equip_item", &["1", "23"]);
    f.poison_the_equipped_weapon();
    let coated = f.enchantments();
    assert_eq!(coated.len(), 1);
    f.shard.assert_sql(&format!(
        "UPDATE game_conformance_clock SET now_micros = {} WHERE id = 0",
        VIRTUAL_START_MICROS + 20_000_000
    ));
    f.open_trade();
    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "0", "15"]);

    f.accept_both();

    let carried = f.enchantments();
    assert_eq!(
        carried.len(),
        1,
        "one Temporary Enchantment, on the new item"
    );
    let received = f.shard.query_rows(&format!(
        "SELECT guid FROM game_item_instance WHERE owner_guid = {} AND entry = {FIXTURE_BLADE}",
        f.other
    ));
    assert_eq!(received.len(), 1);
    assert_eq!(carried[0]["item_guid"], received[0]["guid"]);
    assert_eq!(carried[0]["item_guid"], coated[0]["item_guid"]);
    assert_eq!(carried[0]["enchant_id"], POISON_ENCHANTMENT.to_string());
    assert_eq!(carried[0]["charges"], POISON_CHARGES.to_string());
    assert_eq!(
        carried[0]["expires_at"], coated[0]["expires_at"],
        "the time left at the Trade Commit is the time left on the receiver"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_partners_free_quiver_slots_are_no_room_for_an_offered_blade() {
    let f = fixture("trade-quiver-room");
    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 11, subclass = 2, inventory_type = 18, \
         container_slots = 4, max_stack = 1, bag_family = 1 WHERE entry = {FIXTURE_REINS}"
    ));
    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 1 WHERE entry = {FIXTURE_BLADE}"
    ));
    f.shard.assert_call(
        "debug_grant_item",
        &[&f.other, &FIXTURE_REINS.to_string(), "1"],
    );
    f.shard.assert_sql(&format!(
        "UPDATE game_item_instance SET slot = 19 WHERE owner_guid = {}",
        f.other
    ));
    f.shard.assert_call(
        "debug_grant_item",
        &[&f.other, &FIXTURE_BLADE.to_string(), "16"],
    );
    f.grant_at(FIXTURE_BLADE, 1, "23", false);

    f.open_trade();
    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "0", "23"]);
    f.accept_both();

    assert_eq!(f.offered_rows().len(), 1);
    let session = f
        .shard
        .query_rows("SELECT initiator_accepted, target_accepted FROM game_trade_session");
    assert_eq!(session[0]["initiator_accepted"], "false");
    assert_eq!(session[0]["target_accepted"], "false");
    assert_eq!(f.events(&f.other, event_kind::INV_FULL_SELF).len(), 1);
    assert_eq!(f.events("1", event_kind::INV_FULL_PARTNER).len(), 1);
    assert_eq!(
        f.shard
            .query_rows("SELECT guid FROM game_item_instance WHERE owner_guid = 1")
            .len(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn offer_edits_delay_both_accepts_until_the_next_clock_second() {
    let f = fixture("trade-offer-delay");
    f.shard.assert_call(
        "debug_start_virtual_clock",
        &[&(VIRTUAL_START_MICROS + 999_999).to_string()],
    );
    f.shard.assert_call("debug_set_money", &["1", "100"]);
    f.open_trade();
    let accepted = || {
        let rows = f
            .shard
            .query_rows("SELECT initiator_accepted, target_accepted FROM game_trade_session");
        (
            rows[0]["initiator_accepted"] == "true",
            rows[0]["target_accepted"] == "true",
        )
    };
    f.shard.assert_call("gw_set_trade_gold", &[ACTOR, "100"]);
    assert_eq!(f.events("1", event_kind::BACK_TO_TRADE).len(), 1);
    assert_eq!(f.events(&f.other, event_kind::BACK_TO_TRADE).len(), 2);
    for actor in [ACTOR, f.partner.as_str()] {
        f.shard.assert_call("gw_accept_trade", &[actor]);
    }
    assert_eq!(accepted(), (false, false));
    assert_eq!(f.events("1", event_kind::BACK_TO_TRADE).len(), 2);
    assert_eq!(f.events(&f.other, event_kind::BACK_TO_TRADE).len(), 3);
    f.shard.assert_call("debug_advance_virtual_clock", &["1"]);
    f.shard.assert_call("gw_accept_trade", &[&f.partner]);
    assert_eq!(accepted(), (false, true));
    f.shard.assert_call("gw_set_trade_gold", &[ACTOR, "101"]);
    f.shard.assert_call("gw_clear_trade_item", &[ACTOR, "7"]);
    assert_eq!(accepted(), (false, true));
    f.shard.assert_call("gw_set_trade_gold", &[ACTOR, "100"]);
    assert_eq!(accepted(), (false, false));
    f.shard.assert_call("gw_accept_trade", &[ACTOR]);
    assert_eq!(accepted(), (false, false));
    f.shard.assert_call("debug_advance_roll_batch", &["20"]);
    f.shard.assert_call("gw_accept_trade", &[&f.partner]);
    assert_eq!(accepted(), (false, true));
    f.shard.assert_call("gw_clear_trade_item", &[ACTOR, "6"]);
    assert_eq!(accepted(), (false, false));
    assert_eq!(f.events(&f.other, event_kind::OFFER_PARTNER).len(), 1);
    assert_eq!(f.events(&f.other, event_kind::BACK_TO_TRADE).len(), 5);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn each_accept_checks_both_purses_and_a_short_offer_can_be_retried() {
    let f = fixture("trade-purse-retry");
    f.shard.assert_call("debug_set_money", &["1", "1"]);
    f.shard
        .assert_call("debug_set_money", &[&f.other, "2147483646"]);
    f.open_trade();
    f.shard.assert_call("gw_set_trade_gold", &[ACTOR, "1"]);
    support::expire_trade_delay(&f.shard);
    f.shard.assert_call("gw_accept_trade", &[ACTOR]);
    assert_eq!(f.events("1", event_kind::TRADE_CANCELED).len(), 1);
    assert!(f.events(&f.other, event_kind::TRADE_ACCEPT).is_empty());
    f.shard.assert_call("debug_set_money", &[&f.other, "0"]);
    f.shard.assert_call("debug_set_money", &["1", "0"]);
    f.shard.assert_call("gw_accept_trade", &[&f.partner]);
    assert_eq!(f.events("1", event_kind::GOLD_FAIL_SELF).len(), 1);
    let rows = f.shard.query_rows(
        "SELECT initiator_accepted, target_accepted, initiator_gold FROM game_trade_session",
    );
    assert_eq!(rows[0]["initiator_accepted"], "false");
    assert_eq!(rows[0]["target_accepted"], "true");
    assert_eq!(rows[0]["initiator_gold"], "1");
    f.shard.assert_call("debug_set_money", &["1", "1"]);
    support::expire_trade_delay(&f.shard);
    f.shard.assert_call("gw_accept_trade", &[ACTOR]);
    assert_eq!(f.events(&f.other, event_kind::TRADE_COMPLETE).len(), 1);
    assert_eq!(
        f.shard.query_rows(&format!(
            "SELECT money FROM game_world_entity WHERE guid = {}",
            f.other
        ))[0]["money"],
        "1"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn splits_and_unequip_grow_the_same_offer_and_require_fresh_accepts() {
    let f = fixture("trade-storage-merges");
    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 2, subclass = 16, inventory_type = 25 \
         WHERE entry = {FIXTURE_JERKY}"
    ));
    f.shard
        .assert_call("debug_grant_item", &["1", &FIXTURE_JERKY.to_string(), "32"]);
    f.shard
        .assert_call("gw_split_item", &[ACTOR, "24", "25", "5"]);
    f.shard
        .assert_call("gw_split_item", &[ACTOR, "23", "24", "1"]);
    f.open_trade();
    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "0", "24"]);
    let offered = f.offered_rows();
    let accept = || {
        support::expire_trade_delay(&f.shard);
        f.shard.assert_call("gw_accept_trade", &[&f.partner]);
        assert_eq!(
            f.shard
                .query_rows("SELECT target_accepted FROM game_trade_session")[0]["target_accepted"],
            "true"
        );
    };
    let refreshed = |count| {
        assert_eq!(f.offered_rows(), offered);
        let session = f.shard.query_rows("SELECT * FROM game_trade_session");
        assert_eq!(session[0]["target_accepted"], "false");
        assert_eq!(session[0]["initiator_accepted"], "false");
        for (recipient, kind) in [
            ("1", event_kind::OFFER_SELF),
            (f.other.as_str(), event_kind::OFFER_PARTNER),
        ] {
            assert_eq!(f.last_offer(recipient, kind)[0].stack_count, count);
        }
    };

    accept();
    f.shard
        .assert_sql("UPDATE game_item_instance SET soulbound = true WHERE slot = 25");
    assert!(!f
        .shard
        .call("gw_split_item", &[ACTOR, "25", "24", "1"])
        .status
        .success());
    f.shard
        .assert_sql("UPDATE game_item_instance SET soulbound = false WHERE slot = 25");
    f.shard
        .assert_call("gw_split_item", &[ACTOR, "25", "24", "1"]);
    refreshed(9);
    accept();
    // One fits the requested stack, two spill into the offer.
    f.shard
        .assert_call("gw_split_item", &[ACTOR, "25", "23", "3"]);
    refreshed(11);
    accept();
    f.shard
        .assert_sql("UPDATE game_item_instance SET slot = 17 WHERE slot = 25");
    f.shard.assert_call("gw_unequip_item", &[ACTOR, "17"]);
    refreshed(12);

    f.accept_both();
    let rows = f
        .shard
        .query_rows("SELECT owner_guid, stack_count FROM game_item_instance");
    assert_eq!(rows.len(), 2);
    for (owner, count) in [("1", "20"), (f.other.as_str(), "12")] {
        assert!(rows
            .iter()
            .any(|row| row["owner_guid"] == owner && row["stack_count"] == count));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn either_trial_account_refuses_the_invitation_before_a_trade_exists() {
    let f = fixture("trade-trial");
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    f.shard.assert_call(
        "provision_account",
        &[r#""PARTNER""#, &credentials, &credentials],
    );
    let account = f
        .shard
        .query_rows("SELECT id FROM game_account WHERE username = 'PARTNER'")[0]["id"]
        .clone();
    f.shard.assert_sql(&format!(
        "UPDATE game_character SET account_id = {account} WHERE guid = {}",
        f.other
    ));
    f.shard
        .assert_call("set_restrict_unverified_accounts", &["true"]);
    // Tester has staff access. Only the partner is restricted.
    f.shard.assert_call("gw_initiate_trade", &[ACTOR, &f.other]);
    assert_eq!(f.events("1", event_kind::TRIAL_ACCOUNT).len(), 1);
    assert!(f
        .shard
        .query_rows("SELECT * FROM game_trade_session")
        .is_empty());
    f.shard
        .assert_call("set_account_verified", &[&account, "true"]);
    f.shard.assert_call("set_gm_level", &[r#""Tester""#, "0"]);
    f.shard.assert_call("gw_initiate_trade", &[ACTOR, &f.other]);
    assert_eq!(f.events("1", event_kind::TRIAL_ACCOUNT).len(), 2);
    assert!(f
        .shard
        .query_rows("SELECT * FROM game_trade_session")
        .is_empty());
    f.shard.assert_call("set_account_verified", &["1", "true"]);
    f.open_trade();
    assert_eq!(
        f.shard.query_rows("SELECT * FROM game_trade_session").len(),
        1
    );
}
