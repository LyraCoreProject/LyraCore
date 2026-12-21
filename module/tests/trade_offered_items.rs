mod support;

use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, FIXTURE_JERKY, TEST_WOLF_ENTRY};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::item::ItemRefusal;
use lyracore_shared::mail::{ITEM_IS_SOULBOUND, SENDER_IS_TRADING};
use lyracore_shared::spell::taxonomy::{
    CAST_FLAG_ALWAYS_HIT, CAST_FLAG_CANNOT_CRIT, E_WEAPON_STRIKE, T_TARGET_ENEMY,
};
use lyracore_shared::trade::event_kind;
use support::{refused, Standalone};

const ACTOR: &str = r#"{"guid":1,"ownership":null}"#;
const PURSE: u32 = 1_000;
const PARTNER_GOLD: u32 = 500;
const STRANGE_DUST: u32 = 10_940;
const ENCHANT: u32 = 5_091_230;
const OFFERED_ARROWS: u32 = 5_091_231;
const SPARE_ARROWS: u32 = 5_091_232;
const BULLETS: u32 = 5_091_235;
const ARROW_STACK: u32 = 20;
const RANGED_SLOT: u8 = 17;
const STRIKE: u32 = 5_091_233;
const SOURCE_ITEM_QUEST: u32 = 5_091_234;
const BIND_QUEST_ITEM: u8 = 4;
// BIND_QUEST_ITEM1: vmangos marks it "not used in game" and StoreItem ignores it.
const BIND_QUEST_ITEM1: u8 = 5;
// Spell.dbc Attributes of Throw; 0x02 marks the ranged slot.
const STRIKE_ATTRIBUTES: u32 = 0x0041_0012;
const DAMAGE_CLASS_RANGED: u8 = 3;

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
    for guid in ["1", other.as_str()] {
        shard.assert_call("debug_set_money", &[guid, &PURSE.to_string()]);
    }
    let partner = format!(r#"{{"guid":{other},"ownership":null}}"#);
    Fixture {
        shard,
        other,
        partner,
    }
}

impl Fixture {
    fn grant_at(&self, entry: u32, slot: u8) -> String {
        self.shard
            .assert_call("debug_grant_item", &["1", &entry.to_string(), "1"]);
        self.shard.assert_sql(&format!(
            "UPDATE game_item_instance SET slot = {slot}, soulbound = false \
             WHERE owner_guid = 1 AND entry = {entry}"
        ));
        self.item(entry)[0]["guid"].clone()
    }

    fn item(&self, entry: u32) -> Vec<support::Row> {
        self.shard.query_rows(&format!(
            "SELECT guid, owner_guid, enchant_id FROM game_item_instance WHERE entry = {entry}"
        ))
    }

    fn stack_count(&self, entry: u32) -> String {
        self.shard.query_rows(&format!(
            "SELECT stack_count FROM game_item_instance WHERE entry = {entry}"
        ))[0]["stack_count"]
            .clone()
    }

    fn money(&self, guid: &str) -> u32 {
        support::number(
            &self.shard.query_rows(&format!(
                "SELECT money FROM game_world_entity WHERE guid = {guid}"
            ))[0],
            "money",
        )
    }

    fn events(&self, recipient_guid: &str, kind: u8) -> usize {
        self.shard
            .query_rows(&format!(
                "SELECT id FROM game_trade_event \
                 WHERE recipient_guid = {recipient_guid} AND kind = {kind}"
            ))
            .len()
    }

    fn mail_args<'a>(&'a self, money: &'a str, item_guid: &'a str) -> [&'a str; 8] {
        [
            ACTOR,
            self.other.as_str(),
            "\"trading\"",
            "\"\"",
            money,
            "0",
            item_guid,
            "true",
        ]
    }

    fn offer_for_gold(&self, inv_slot: u8) {
        self.shard
            .assert_call("gw_initiate_trade", &[ACTOR, &self.other]);
        self.shard.assert_call("gw_begin_trade", &[&self.partner]);
        self.shard
            .assert_call("gw_set_trade_item", &[ACTOR, "0", &inv_slot.to_string()]);
        self.shard.assert_call(
            "gw_set_trade_gold",
            &[&self.partner, &PARTNER_GOLD.to_string()],
        );
        let sessions = self.sessions();
        assert_eq!(sessions.len(), 1, "the trade opened: {sessions:?}");
        assert_eq!(
            (
                sessions[0]["open"].as_str(),
                sessions[0]["target_gold"].as_str()
            ),
            ("true", PARTNER_GOLD.to_string().as_str())
        );
        let slots = self
            .shard
            .query_rows("SELECT owner_guid, trade_slot FROM game_trade_slot");
        assert_eq!(slots.len(), 1, "one item is offered: {slots:?}");
        assert_eq!(
            (
                slots[0]["owner_guid"].as_str(),
                slots[0]["trade_slot"].as_str()
            ),
            ("1", "0")
        );
    }

    fn sessions(&self) -> Vec<support::Row> {
        self.shard
            .query_rows("SELECT open, target_gold FROM game_trade_session")
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_in_a_trade_cannot_send_any_mail_until_it_ends() {
    let f = fixture("trade-mail-refused");
    let jerky = f.grant_at(FIXTURE_JERKY, 23);
    let blade = f.grant_at(FIXTURE_BLADE, 24);

    f.shard.assert_call("gw_initiate_trade", &[ACTOR, &f.other]);
    let proposed = f.sessions();
    assert_eq!(proposed.len(), 1, "the trade is proposed: {proposed:?}");
    assert_eq!(proposed[0]["open"], "false");
    refused(
        &f.shard,
        "realm_mail_send",
        &f.mail_args("0", "0"),
        SENDER_IS_TRADING,
    );

    f.shard.assert_call("gw_begin_trade", &[&f.partner]);
    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "0", "23"]);
    assert_eq!(f.sessions()[0]["open"], "true");
    assert_eq!(
        f.shard
            .query_rows(&format!(
                "SELECT id FROM game_trade_slot WHERE item_guid = {jerky}"
            ))
            .len(),
        1,
        "the jerky is offered"
    );
    for (money, item) in [
        ("0", jerky.as_str()),
        ("0", blade.as_str()),
        ("0", "0"),
        ("100", "0"),
    ] {
        refused(
            &f.shard,
            "realm_mail_send",
            &f.mail_args(money, item),
            SENDER_IS_TRADING,
        );
    }
    assert!(f.shard.query_rows("SELECT id FROM game_mail").is_empty());
    assert_eq!(f.money("1"), PURSE);

    f.shard.assert_call("gw_cancel_trade", &[ACTOR]);
    f.shard
        .assert_call("realm_mail_send", &f.mail_args("100", &jerky));
    let mailed = f
        .shard
        .query_rows("SELECT item_entry, money FROM game_mail");
    assert_eq!(mailed.len(), 1);
    assert_eq!(
        (
            mailed[0]["item_entry"].as_str(),
            mailed[0]["money"].as_str()
        ),
        (FIXTURE_JERKY.to_string().as_str(), "100")
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_offered_item_cannot_be_enchanted_until_it_leaves_the_trade() {
    let f = fixture("trade-offered-enchant");
    f.shard.insert_row(
        "game_item_template",
        &[
            ("entry", &STRANGE_DUST),
            ("name", &"Strange Dust"),
            ("max_stack", &20u32),
        ],
    );
    f.shard.insert_row(
        "game_item_enchantment",
        &[
            ("id", &(u64::from(ENCHANT) << 8)),
            ("enchant_id", &ENCHANT),
            ("kind", &lyracore_shared::item_property::STRENGTH),
            ("amount", &1i32),
        ],
    );
    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 2 WHERE entry = {FIXTURE_BLADE}"
    ));
    f.grant_at(FIXTURE_BLADE, 23);
    f.grant_at(STRANGE_DUST, 24);
    f.offer_for_gold(23);

    refused(
        &f.shard,
        "gw_enchant_item",
        &[ACTOR, "23", &ENCHANT.to_string()],
        ItemRefusal::NotRightNow.as_tag(),
    );
    assert_eq!(f.item(FIXTURE_BLADE)[0]["enchant_id"], "0");
    assert_eq!(f.item(STRANGE_DUST).len(), 1, "the reagent is kept");

    f.shard.assert_call("gw_clear_trade_item", &[ACTOR, "0"]);
    f.shard
        .assert_call("gw_enchant_item", &[ACTOR, "23", &ENCHANT.to_string()]);
    assert_eq!(f.item(FIXTURE_BLADE)[0]["enchant_id"], ENCHANT.to_string());
    assert!(f.item(STRANGE_DUST).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn binding_enchantments_can_be_shown_in_trade_but_cannot_be_transferred() {
    let f = fixture("trade-binding-enchant");
    f.shard.insert_row(
        "game_item_enchantment",
        &[
            ("id", &((u64::from(ENCHANT) << 8) | 192)),
            ("enchant_id", &ENCHANT),
            ("kind", &lyracore_shared::item_property::SOULBIND),
        ],
    );
    let blade = f.grant_at(FIXTURE_BLADE, 23);
    f.shard.assert_sql(&format!(
        "UPDATE game_item_instance SET enchant_id = {ENCHANT} WHERE guid = {blade}"
    ));

    f.shard.assert_call("gw_initiate_trade", &[ACTOR, &f.other]);
    f.shard.assert_call("gw_begin_trade", &[&f.partner]);
    let slots = || {
        f.shard
            .query_rows("SELECT item_guid, trade_slot FROM game_trade_slot")
    };
    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "0", "23"]);
    assert!(slots().is_empty());

    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "6", "23"]);
    assert_eq!(slots()[0]["item_guid"], blade);
    assert_eq!(slots()[0]["trade_slot"], "6");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_commit_whose_offered_item_is_gone_or_reowned_cancels_and_moves_no_gold() {
    let f = fixture("trade-offered-gone");
    let removals = [
        "DELETE FROM game_item_instance WHERE guid = {item}",
        "UPDATE game_item_instance SET owner_guid = 999 WHERE guid = {item}",
    ];
    for (round, removal) in removals.iter().enumerate() {
        let item = f.grant_at(FIXTURE_JERKY, 23);
        f.offer_for_gold(23);
        support::expire_trade_delay(&f.shard);
        f.shard.assert_call("gw_accept_trade", &[ACTOR]);
        f.shard.assert_sql(&removal.replace("{item}", &item));

        f.shard.assert_call("gw_accept_trade", &[&f.partner]);

        assert_eq!(f.money("1"), PURSE, "{removal}");
        assert_eq!(f.money(&f.other), PURSE, "{removal}");
        assert!(f
            .shard
            .query_rows("SELECT id FROM game_trade_session")
            .is_empty());
        for guid in ["1", f.other.as_str()] {
            assert_eq!(
                f.events(guid, event_kind::TRADE_CANCELED),
                round + 1,
                "{removal}"
            );
            assert_eq!(f.events(guid, event_kind::TRADE_COMPLETE), 0, "{removal}");
        }
        f.shard.assert_sql("DELETE FROM game_item_instance");
    }
}

impl Fixture {
    /// The Character takes a quest whose source item is `FIXTURE_JERKY`, then offers every jerky.
    fn offer_quest_source_item(&self, extra_jerky: u32) -> u8 {
        self.shard.insert_row(
            "game_quest_template",
            &[
                ("entry", &SOURCE_ITEM_QUEST),
                ("quest_level", &2),
                ("title", &"Source item quest"),
                ("zone_or_sort", &12),
                ("src_item", &FIXTURE_JERKY),
                ("src_item_count", &1u32),
            ],
        );
        self.shard
            .assert_call("debug_grant_quest", &["1", &SOURCE_ITEM_QUEST.to_string()]);
        if extra_jerky > 0 {
            self.shard.assert_call(
                "debug_grant_item",
                &["1", &FIXTURE_JERKY.to_string(), &extra_jerky.to_string()],
            );
        }
        let stacks = self.shard.query_rows(&format!(
            "SELECT slot FROM game_item_instance WHERE entry = {FIXTURE_JERKY}"
        ));
        assert_eq!(stacks.len(), 1, "the jerky is one stack: {stacks:?}");
        let slot: u8 = support::number(&stacks[0], "slot");
        self.offer_for_gold(slot);
        support::expire_trade_delay(&self.shard);
        self.shard.assert_call("gw_accept_trade", &[ACTOR]);
        assert_eq!(self.accepts(), (true, false));
        slot
    }

    fn accepts(&self) -> (bool, bool) {
        let sessions = self
            .shard
            .query_rows("SELECT initiator_accepted, target_accepted FROM game_trade_session");
        assert_eq!(sessions.len(), 1, "the trade is still open: {sessions:?}");
        (
            sessions[0]["initiator_accepted"] == "true",
            sessions[0]["target_accepted"] == "true",
        )
    }

    fn quest_rows(&self) -> usize {
        self.shard
            .query_rows(&format!(
                "SELECT id FROM game_character_quest WHERE quest_entry = {SOURCE_ITEM_QUEST}"
            ))
            .len()
    }

    fn offered_slots(&self) -> usize {
        self.shard
            .query_rows("SELECT id FROM game_trade_slot")
            .len()
    }

    fn abandon_source_item_quest(&self) {
        self.shard
            .assert_call("gw_abandon_quest", &[ACTOR, &SOURCE_ITEM_QUEST.to_string()]);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn abandoning_a_quest_takes_its_offered_source_item_out_of_the_trade() {
    let f = fixture("trade-abandon-offered-source");
    f.offer_quest_source_item(0);
    let partner_resets = f.events(&f.other, event_kind::BACK_TO_TRADE);

    f.abandon_source_item_quest();

    assert_eq!(f.quest_rows(), 0, "the quest left the log");
    assert!(f.item(FIXTURE_JERKY).is_empty(), "the source item is gone");
    assert_eq!(f.offered_slots(), 0, "the trade window shows no item");
    assert_eq!(f.accepts(), (false, false));
    assert_eq!(
        f.events(&f.other, event_kind::BACK_TO_TRADE),
        partner_resets + 1,
        "the partner is sent back to the trade window"
    );
    assert_eq!(f.money("1"), PURSE);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn abandoning_a_quest_shrinks_an_offered_stack_that_holds_more_than_the_source_item() {
    let f = fixture("trade-abandon-offered-stack");
    f.offer_quest_source_item(2);

    f.abandon_source_item_quest();

    assert_eq!(f.quest_rows(), 0);
    assert_eq!(f.stack_count(FIXTURE_JERKY), "2");
    assert_eq!(f.offered_slots(), 1, "the smaller stack stays offered");
    assert_eq!(f.accepts(), (false, false));
}

fn stage_bow_strike(f: &Fixture) -> String {
    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 2, subclass = 2, inventory_type = 15, \
         damage_min = 10.0, damage_max = 10.0, delay_ms = 3000 WHERE entry = {FIXTURE_BLADE}"
    ));
    f.grant_at(FIXTURE_BLADE, RANGED_SLOT);
    for (entry, name) in [
        (OFFERED_ARROWS, "Offered Arrow"),
        (SPARE_ARROWS, "Spare Arrow"),
    ] {
        f.shard.insert_row(
            "game_item_template",
            &[
                ("entry", &entry),
                ("name", &name),
                ("class", &6u8),
                ("subclass", &2u8),
                ("inventory_type", &24u8),
                ("max_stack", &200u32),
            ],
        );
    }
    f.shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &STRIKE),
            ("name", &"Ranged strike fixture"),
            ("range_yd", &30),
            ("school_mask", &1),
            ("attributes", &STRIKE_ATTRIBUTES),
            ("damage_class", &DAMAGE_CLASS_RANGED),
            (
                "cast_flags",
                &(CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT),
            ),
            ("is_negative", &true),
        ],
    );
    f.shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(STRIKE, 0)),
            ("spell_id", &STRIKE),
            ("kind", &E_WEAPON_STRIKE),
            ("base_points", &0),
            ("target", &T_TARGET_ENEMY),
            ("p_0", &100),
            ("p_0_kind", &255),
        ],
    );
    f.shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    let wolf = f
        .shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .filter_map(|row| row["guid"].parse::<u64>().ok())
        .max()
        .expect("the spawned wolf must exist")
        .to_string();
    // The shooter at x = 100 faces east, toward the wolf 15 yards away.
    f.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, x = 115, y = 100, z = 100, \
         orientation = {} WHERE guid = {wolf}",
        std::f32::consts::PI
    ));
    f.shard
        .assert_sql("UPDATE game_world_entity SET orientation = 0 WHERE guid = 1");
    wolf
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ranged_strike_spends_carried_ammo_and_leaves_offered_ammo_in_the_trade() {
    let f = fixture("trade-offered-ammo");
    let wolf = stage_bow_strike(&f);
    // Two full stacks of the one chosen item: the offered one at 23 and a carried one at 24.
    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = {ARROW_STACK} WHERE entry = {OFFERED_ARROWS}"
    ));
    let offered = f.grant_at(OFFERED_ARROWS, 23);
    f.shard.assert_sql(&format!(
        "UPDATE game_item_instance SET stack_count = {ARROW_STACK} WHERE guid = {offered}"
    ));
    f.shard
        .assert_call("debug_grant_item", &["1", &OFFERED_ARROWS.to_string(), "1"]);
    let carried = f.shard.query_rows(&format!(
        "SELECT guid FROM game_item_instance WHERE owner_guid = 1 AND entry = {OFFERED_ARROWS} \
         AND guid != {offered}"
    ))[0]["guid"]
        .clone();
    f.shard.assert_sql(&format!(
        "UPDATE game_item_instance SET slot = 24, soulbound = false, stack_count = {ARROW_STACK} \
         WHERE guid = {carried}"
    ));
    f.shard
        .assert_call("debug_set_ammo", &["1", &OFFERED_ARROWS.to_string()]);
    f.offer_for_gold(23);

    f.shard
        .assert_call("debug_cast_at", &["1", &STRIKE.to_string(), &wolf]);

    let stack = |guid: &str| {
        f.shard.query_rows(&format!(
            "SELECT stack_count FROM game_item_instance WHERE guid = {guid}"
        ))[0]["stack_count"]
            .clone()
    };
    assert_eq!(stack(&offered), ARROW_STACK.to_string());
    assert_eq!(stack(&carried), (ARROW_STACK - 1).to_string());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ranged_strike_spends_only_the_chosen_ammunition_and_a_gun_refuses_arrows() {
    const GUN: u8 = 3;
    const BOW: u8 = 2;
    let f = fixture("ammunition-chosen");
    let wolf = stage_bow_strike(&f);
    f.shard.insert_row(
        "game_item_template",
        &[
            ("entry", &BULLETS),
            ("name", &"Fixture bullet"),
            ("class", &6u8),
            ("subclass", &3u8),
            ("inventory_type", &24u8),
            ("max_stack", &200u32),
        ],
    );
    for (entry, slot) in [(OFFERED_ARROWS, 23), (SPARE_ARROWS, 24), (BULLETS, 25)] {
        let stack = f.grant_at(entry, slot);
        f.shard.assert_sql(&format!(
            "UPDATE game_item_instance SET stack_count = {ARROW_STACK} WHERE guid = {stack}"
        ));
    }
    let carried = || [OFFERED_ARROWS, SPARE_ARROWS, BULLETS].map(|entry| f.stack_count(entry));
    let untouched = [ARROW_STACK; 3].map(|count| count.to_string());
    f.shard
        .assert_call("debug_set_ammo", &["1", &SPARE_ARROWS.to_string()]);

    // vmangos Player::CheckAmmoCompatibility: a gun fires bullets, so chosen arrows are refused.
    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET subclass = {GUN} WHERE entry = {FIXTURE_BLADE}"
    ));
    let _ = f
        .shard
        .call("debug_cast_at", &["1", &STRIKE.to_string(), &wolf]);
    assert_eq!(carried(), untouched);

    // A bow fires arrows: only the chosen stack loses one, not the lower slot's arrows.
    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET subclass = {BOW} WHERE entry = {FIXTURE_BLADE}"
    ));
    f.shard
        .assert_call("debug_cast_at", &["1", &STRIKE.to_string(), &wolf]);
    assert_eq!(
        carried(),
        [
            ARROW_STACK.to_string(),
            (ARROW_STACK - 1).to_string(),
            ARROW_STACK.to_string()
        ]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_exotic_ammo_strike_checks_the_chosen_template_before_the_stack() {
    let f = fixture("ammunition-exotic");
    let wolf = stage_bow_strike(&f);
    f.shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = {} WHERE spell_id = {STRIKE}",
        STRIKE_ATTRIBUTES | 0x08
    ));
    let strike = STRIKE.to_string();
    let cast = ["1", strike.as_str(), wolf.as_str()];
    f.shard.assert_call("debug_set_ammo", &["1", "0"]);
    refused(&f.shard, "debug_cast_at", &cast, "needs ammo");

    f.shard
        .assert_call("debug_set_ammo", &["1", &SPARE_ARROWS.to_string()]);
    refused(&f.shard, "debug_cast_at", &cast, "needs exotic ammo");
    let stack = f.grant_at(SPARE_ARROWS, 23);
    f.shard.assert_sql(&format!(
        "UPDATE game_item_instance SET stack_count = {ARROW_STACK} WHERE guid = {stack}"
    ));
    refused(&f.shard, "debug_cast_at", &cast, "needs exotic ammo");
    assert_eq!(f.stack_count(SPARE_ARROWS), ARROW_STACK.to_string());

    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET item_flags = 8 WHERE entry = {SPARE_ARROWS}"
    ));
    f.shard.assert_call("debug_cast_at", &cast);
    assert_eq!(f.stack_count(SPARE_ARROWS), (ARROW_STACK - 1).to_string());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn auto_repeat_refuses_ordinary_arrows_for_an_exotic_shot() {
    let f = fixture("ammunition-exotic-repeat");
    let _wolf = stage_bow_strike(&f);
    f.shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = {} WHERE spell_id = {STRIKE}",
        STRIKE_ATTRIBUTES | 0x08
    ));
    f.grant_at(SPARE_ARROWS, 23);
    f.shard
        .assert_call("debug_set_ammo", &["1", &SPARE_ARROWS.to_string()]);
    let spell = STRIKE.to_string();
    let args = ["1", spell.as_str()];
    refused(
        &f.shard,
        "debug_ranged_attack_nearest",
        &args,
        "needs exotic ammo",
    );
    assert_eq!(f.stack_count(SPARE_ARROWS), "1");
    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET item_flags = 8 WHERE entry = {SPARE_ARROWS}"
    ));
    f.shard.assert_call("debug_ranged_attack_nearest", &args);
}

impl Fixture {
    fn soulbound(&self, entry: u32) -> String {
        self.shard.query_rows(&format!(
            "SELECT soulbound FROM game_item_instance WHERE entry = {entry}"
        ))[0]["soulbound"]
            .clone()
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_item_with_quest_bonding_is_soulbound_and_cannot_be_traded_or_mailed() {
    let f = fixture("trade-quest-bonded-item");
    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET bonding = {BIND_QUEST_ITEM} WHERE entry = {FIXTURE_JERKY}"
    ));
    f.shard.assert_sql(&format!(
        "UPDATE game_item_template SET bonding = {BIND_QUEST_ITEM1} WHERE entry = {FIXTURE_BLADE}"
    ));
    f.shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &SOURCE_ITEM_QUEST),
            ("quest_level", &2),
            ("title", &"Quest bonded source item"),
            ("zone_or_sort", &12),
            ("src_item", &FIXTURE_JERKY),
            ("src_item_count", &1u32),
        ],
    );
    f.shard
        .assert_call("debug_grant_quest", &["1", &SOURCE_ITEM_QUEST.to_string()]);
    f.shard
        .assert_call("debug_grant_item", &["1", &FIXTURE_BLADE.to_string(), "1"]);
    assert_eq!(f.soulbound(FIXTURE_JERKY), "true", "the quest gave it");
    assert_eq!(
        f.soulbound(FIXTURE_BLADE),
        "false",
        "bonding 5 binds nothing"
    );
    let jerky = f.item(FIXTURE_JERKY)[0]["guid"].clone();
    let slot = f.shard.query_rows(&format!(
        "SELECT slot FROM game_item_instance WHERE guid = {jerky}"
    ))[0]["slot"]
        .clone();

    f.shard.assert_call("gw_initiate_trade", &[ACTOR, &f.other]);
    f.shard.assert_call("gw_begin_trade", &[&f.partner]);
    f.shard
        .assert_call("gw_set_trade_item", &[ACTOR, "0", &slot]);
    assert_eq!(f.events("1", event_kind::TRADE_CANCELED), 1);
    assert!(f
        .shard
        .query_rows("SELECT id FROM game_trade_slot")
        .is_empty());
    f.shard.assert_call("gw_cancel_trade", &[ACTOR]);

    refused(
        &f.shard,
        "realm_mail_send",
        &f.mail_args("0", &jerky),
        ITEM_IS_SOULBOUND,
    );
    assert!(f.shard.query_rows("SELECT id FROM game_mail").is_empty());
    assert_eq!(f.item(FIXTURE_JERKY)[0]["owner_guid"], "1");
}
