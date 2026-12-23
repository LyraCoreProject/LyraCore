mod support;

use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::item::ItemRefusal;
use lyracore_shared::spell::taxonomy::{A_STEALTH, E_CREATE_ITEM, E_HEAL, T_SELF};
use support::{
    actor, event_rows, fence_subscription, number, subscribe_with_fence, Row, Standalone,
    TableSubscription,
};

const PLAYER: &str = "1";
const CRAFT_SPELL: u32 = 5_098_301;
const PRODUCT: u32 = 5_098_302;
const CRAFT_ITEM: u32 = 5_098_303;
const HEAL_SPELL: u32 = 5_098_304;
const HEAL_ITEM: u32 = 5_098_305;
const INSTANT_SPELL: u32 = 5_098_306;
const CHARGED_ITEM: u32 = 5_098_307;
const STEALTH_SPELL: u32 = 5_098_308;
const CAST_TIME_MS: u32 = 5000;
// `game_spell.aura_interrupt` bit 15, vmangos AURA_INTERRUPT_ITEM_USE_CANCELS.
const BREAKS_ON_ITEM_USE: u32 = 1 << 15;
// vmangos SPELL_ATTR_EX_ALLOW_WHILE_STEALTHED.
const ALLOW_WHILE_STEALTHED: u32 = 0x20;
const DISPEL_STEALTH: u32 = 5;
// `CastRefusalReason` codes in `game_spell_cast_event_live.failure_reason`.
const INTERRUPTED: &str = "2";
const UNREPORTED: &str = "3";
const ITEM_GONE: &str = "29";

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_variable_craft_checks_the_rolled_quantity_before_spending_the_item() {
    let shard = stage("item-cast-rolled-quantity");
    craft_fixture(&shard, 0);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 5, max_count = 2 WHERE entry = {PRODUCT}"
    ));
    shard.assert_sql(&format!("UPDATE game_spell_effect SET die_sides = 3 WHERE spell_id = {CRAFT_SPELL} AND effect_index = 0"));
    let slot = grant(&shard, CRAFT_ITEM, 2);
    shard.insert_row(
        "game_conformance_held_spell_draw",
        &[("caster_guid", &1), ("target_guid", &1), ("draw", &2)],
    );
    let refused = shard.call("gw_use_item", &[&actor(PLAYER), &slot]);
    let text = String::from_utf8_lossy(&refused.stderr);
    assert!(
        !refused.status.success() && text.contains(ItemRefusal::CantCarryMore.as_tag()),
        "{text}"
    );
    assert_eq!(stack(&shard, CRAFT_ITEM), Some(2));
    assert_eq!(stack(&shard, PRODUCT), None);
    shard.assert_sql("UPDATE game_conformance_held_spell_draw SET draw = 1 WHERE caster_guid = 1");
    use_item(&shard, &slot);
    assert_eq!(stack(&shard, PRODUCT), Some(2));
    assert_eq!(stack(&shard, CRAFT_ITEM), Some(1));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_crafting_item_cast_uses_up_its_item_through_its_storage_plan() {
    let shard = stage("item-cast-craft");
    craft_fixture(&shard, CAST_TIME_MS);
    let slot = grant(&shard, CRAFT_ITEM, 2);
    let casts = subscribe_casts(&shard, CRAFT_SPELL);
    use_item(&shard, &slot);
    assert_eq!(stack(&shard, CRAFT_ITEM), Some(2));

    shard.assert_call("debug_advance_roll_batch", &["120"]);
    let rows = cast_rows(&shard, &casts);
    assert!(rows.iter().any(is_completion), "{rows:?}");
    assert_eq!(stack(&shard, CRAFT_ITEM), Some(1));
    assert_eq!(stack(&shard, PRODUCT), Some(1));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_crafting_item_whose_product_cannot_be_stored_is_refused_and_kept() {
    let shard = stage("item-cast-craft-refused");
    craft_fixture(&shard, 0);
    grant(&shard, PRODUCT, 1);
    let slot = grant(&shard, CRAFT_ITEM, 2);

    let refused = shard.call("gw_use_item", &[&actor(PLAYER), &slot]);
    let text = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success(), "{text}");
    assert!(text.contains(ItemRefusal::CantCarryMore.as_tag()), "{text}");
    assert_eq!(health(&shard), 5000, "no effect applies");
    assert_eq!(stack(&shard, PRODUCT), Some(1));
    assert_eq!(stack(&shard, CRAFT_ITEM), Some(2));
    assert!(pending_casts(&shard).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_craft_with_full_bags_is_refused_as_inventory_full() {
    let shard = stage("item-cast-craft-bags-full");
    craft_fixture(&shard, 0);
    heal_fixture(&shard);
    shard.assert_call("debug_grant_item", &[PLAYER, &HEAL_ITEM.to_string(), "80"]);
    assert_eq!(items(&shard, HEAL_ITEM).len(), 16, "the backpack is full");

    let refused = shard.call("debug_cast_at", &[PLAYER, &CRAFT_SPELL.to_string(), PLAYER]);
    let text = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success(), "{text}");
    assert!(text.contains(ItemRefusal::InventoryFull.as_tag()), "{text}");
    assert_eq!(health(&shard), 5000, "no effect applies");
    assert_eq!(stack(&shard, PRODUCT), None);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_crafting_item_cast_whose_product_cannot_be_stored_at_completion_fails_and_keeps_the_item() {
    let shard = stage("item-cast-craft-refused-late");
    craft_fixture(&shard, CAST_TIME_MS);
    let slot = grant(&shard, CRAFT_ITEM, 2);
    let casts = subscribe_casts(&shard, CRAFT_SPELL);
    use_item(&shard, &slot);
    grant(&shard, PRODUCT, 1);

    shard.assert_call("debug_advance_roll_batch", &["120"]);
    let rows = cast_rows(&shard, &casts);
    assert!(!rows.iter().any(is_completion), "{rows:?}");
    assert_eq!(refusal_reasons(&rows), [UNREPORTED], "{rows:?}");
    assert_eq!(health(&shard), 5000, "no effect applies");
    assert_eq!(stack(&shard, PRODUCT), Some(1));
    assert_eq!(stack(&shard, CRAFT_ITEM), Some(2));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cast_item_destroyed_mid_cast_interrupts_the_cast_at_once() {
    let shard = stage("item-cast-destroyed");
    heal_fixture(&shard);
    let slot = grant(&shard, HEAL_ITEM, 2);
    let casts = subscribe_casts(&shard, HEAL_SPELL);
    use_item(&shard, &slot);
    shard.assert_call("gw_destroy_item", &[&actor(PLAYER), &slot, "2"]);

    assert_interrupted(&shard, &casts);
    assert_eq!(stack(&shard, HEAL_ITEM), None);
    shard.assert_call("debug_advance_roll_batch", &["120"]);
    assert_interrupted(&shard, &casts);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn destroying_part_of_a_cast_item_stack_leaves_the_cast_to_complete() {
    let shard = stage("item-cast-destroyed-part");
    heal_fixture(&shard);
    let slot = grant(&shard, HEAL_ITEM, 2);
    let casts = subscribe_casts(&shard, HEAL_SPELL);
    use_item(&shard, &slot);
    shard.assert_call("gw_destroy_item", &[&actor(PLAYER), &slot, "1"]);
    assert_eq!(pending_casts(&shard).len(), 1);

    shard.assert_call("debug_advance_roll_batch", &["120"]);
    let rows = cast_rows(&shard, &casts);
    assert!(rows.iter().any(is_completion), "{rows:?}");
    assert!(refusal_reasons(&rows).is_empty(), "{rows:?}");
    assert_eq!(stack(&shard, HEAL_ITEM), None);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cast_item_traded_away_mid_cast_interrupts_the_cast_at_once() {
    let shard = stage("item-cast-traded-away");
    heal_fixture(&shard);
    let slot = grant(&shard, HEAL_ITEM, 2);
    let other = open_trade(&shard);
    let casts = subscribe_casts(&shard, HEAL_SPELL);
    use_item(&shard, &slot);
    shard.assert_call("gw_set_trade_item", &[&actor(PLAYER), "0", &slot]);
    assert_eq!(pending_casts(&shard).len(), 1, "an offer keeps the cast");
    support::expire_trade_delay(&shard);
    shard.assert_call("gw_accept_trade", &[&actor(&other)]);
    shard.assert_call("gw_accept_trade", &[&actor(PLAYER)]);

    assert_interrupted(&shard, &casts);
    assert_eq!(stack(&shard, HEAL_ITEM), None);
    assert_eq!(
        number::<u32>(
            &shard.query_rows(&format!(
                "SELECT stack_count FROM game_item_instance WHERE owner_guid = {other} \
                 AND entry = {HEAL_ITEM}"
            ))[0],
            "stack_count"
        ),
        2
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cast_item_offered_in_trade_mid_cast_fails_the_completion_and_is_kept() {
    let shard = stage("item-cast-traded");
    heal_fixture(&shard);
    let slot = grant(&shard, HEAL_ITEM, 2);
    open_trade(&shard);
    let casts = subscribe_casts(&shard, HEAL_SPELL);
    use_item(&shard, &slot);
    shard.assert_call("gw_set_trade_item", &[&actor(PLAYER), "0", &slot]);
    assert_eq!(
        shard
            .query_rows("SELECT id FROM game_trade_slot WHERE owner_guid = 1")
            .len(),
        1
    );

    shard.assert_call("debug_advance_roll_batch", &["120"]);
    assert_item_gone(&shard, &casts);
    assert_eq!(stack(&shard, HEAL_ITEM), Some(2));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_item_naming_itself_as_its_target_is_refused_and_kept() {
    let shard = stage("item-cast-self-target");
    heal_fixture(&shard);
    let slot = grant(&shard, HEAL_ITEM, 2);
    let refused = shard.call("debug_use_item_on_item", &[PLAYER, &slot, &slot]);
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("item:not_right_now"),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );
    assert!(pending_casts(&shard).is_empty());
    assert_eq!(stack(&shard, HEAL_ITEM), Some(2));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_item_heal_logs_overheal_but_only_a_spell_heal_triggers_the_brooch() {
    use lyracore_shared::spell::taxonomy::{
        A_ABSORB, A_PROC_TRIGGER, CAST_FLAG_CANNOT_CRIT, P_SCHOOL_MASK, T_TARGET_ALLY,
    };
    let shard = stage("item-heal-overheal");
    let slot = charged_fixture(&shard, 1, -1);
    shard.assert_sql(&format!("UPDATE game_spell SET cast_flags = {CAST_FLAG_CANNOT_CRIT}, gcd_ms = 0 WHERE spell_id = {INSTANT_SPELL}"));
    // Scarab Brooch grants a shield for 15% of the roll, including overheal.
    spell(&shard, 26467, "Persistent Shield", 0);
    spell(&shard, 26470, "Persistent Shield effect", 0);
    shard.assert_sql("UPDATE game_spell SET duration_ms = 30000, family_name = 3, proc_flags = 16384, proc_chance = 100 WHERE spell_id = 26467");
    shard.assert_sql(
        "UPDATE game_spell SET duration_ms = 8000, family_name = 3 WHERE spell_id = 26470",
    );
    effect(&shard, 26467, 0, (A_PROC_TRIGGER, 1), 0);
    shard.assert_sql("UPDATE game_spell_effect SET trigger_spell = 13567 WHERE spell_id = 26467");
    effect(&shard, 26470, 0, (A_ABSORB, 1), 127);
    shard.assert_sql(&format!("UPDATE game_spell_effect SET target = {T_TARGET_ALLY}, p_0_kind = {P_SCHOOL_MASK} WHERE spell_id = 26470"));
    shard.assert_call("debug_force_cast", &[PLAYER, "26467"]);
    pass_global_cooldown(&shard);
    shard.assert_sql(
        "UPDATE game_world_entity SET health = 9990, max_health = 10000 WHERE guid = 1",
    );
    let casts = subscribe_casts(&shard, INSTANT_SPELL);
    let shields = || {
        shard.query_rows("SELECT amount FROM game_aura WHERE target_guid = 1 AND spell_id = 26470")
    };
    use_item(&shard, &slot);
    assert_eq!(health(&shard), 10000);
    assert!(cast_rows(&shard, &casts)
        .iter()
        .any(|row| row["healed"] == "100"));
    assert!(shields().is_empty());
    pass_global_cooldown(&shard);
    shard.assert_call("debug_force_cast", &[PLAYER, &INSTANT_SPELL.to_string()]);
    let shield = shields();
    assert_eq!(shield.len(), 1);
    assert_eq!(shield[0]["amount"], "15");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_item_spell_without_charges_keeps_its_item() {
    let shard = stage("item-cast-no-charges");
    let slot = charged_fixture(&shard, 1, 0);
    use_item(&shard, &slot);
    pass_global_cooldown(&shard);
    use_item(&shard, &slot);
    assert_eq!(stack(&shard, CHARGED_ITEM), Some(1));
    assert!(spent_charges(&shard).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_item_without_charges_left_stays_and_refuses_its_use() {
    let shard = stage("item-cast-no-charges-remain");
    let slot = charged_fixture(&shard, 1, 1);
    use_item(&shard, &slot);
    assert_eq!(stack(&shard, CHARGED_ITEM), Some(1));
    assert_eq!(spent_charges(&shard), ["1"]);

    pass_global_cooldown(&shard);
    let refused = shard.call("gw_use_item", &[&actor(PLAYER), &slot]);
    let text = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success(), "{text}");
    assert!(
        text.contains(ItemRefusal::NoChargesRemain(INSTANT_SPELL).as_tag()),
        "{text}"
    );
    assert_eq!(stack(&shard, CHARGED_ITEM), Some(1));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_expendable_item_is_used_up_by_its_last_charge() {
    let shard = stage("item-cast-last-charge");
    let slot = charged_fixture(&shard, 1, -2);
    use_item(&shard, &slot);
    assert_eq!(stack(&shard, CHARGED_ITEM), Some(1));
    assert_eq!(spent_charges(&shard), ["1"]);

    pass_global_cooldown(&shard);
    use_item(&shard, &slot);
    assert_eq!(stack(&shard, CHARGED_ITEM), None);
    assert!(spent_charges(&shard).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn using_an_item_ends_auras_that_cancel_on_item_use() {
    let shard = stage("item-cast-ends-stealth");
    let slot = charged_fixture(&shard, 5, -1);
    stealth_fixture(&shard);
    assert_eq!(stealth_auras(&shard), 1, "the fixture stealth must land");

    use_item(&shard, &slot);
    assert_eq!(stealth_auras(&shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_item_spell_that_allows_stealth_keeps_the_stealth_aura() {
    let shard = stage("item-cast-keeps-stealth");
    let slot = charged_fixture(&shard, 5, -1);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes_ex = {ALLOW_WHILE_STEALTHED} WHERE spell_id = {INSTANT_SPELL}"
    ));
    stealth_fixture(&shard);

    use_item(&shard, &slot);
    assert_eq!(stealth_auras(&shard), 1);
}

fn stealth_fixture(shard: &Standalone) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &STEALTH_SPELL),
            ("name", &"Item use stealth fixture"),
            ("duration_ms", &600_000),
            ("spell_level", &1),
            ("aura_interrupt", &BREAKS_ON_ITEM_USE),
            ("dispel_type", &DISPEL_STEALTH),
        ],
    );
    effect(shard, STEALTH_SPELL, 0, (A_STEALTH, 0), 0);
    shard.assert_call(
        "debug_force_cast_at",
        &[PLAYER, &STEALTH_SPELL.to_string(), PLAYER],
    );
}

fn stealth_auras(shard: &Standalone) -> usize {
    shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = 1 AND spell_id = {STEALTH_SPELL}"
        ))
        .len()
}

fn stage(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &[PLAYER]);
    shard.assert_sql(
        "UPDATE game_world_entity SET health = 5000, max_health = 10000 WHERE guid = 1",
    );
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard
}

fn craft_fixture(shard: &Standalone, cast_time_ms: u32) {
    spell(shard, CRAFT_SPELL, "Crafting item fixture", cast_time_ms);
    effect(shard, CRAFT_SPELL, 0, (E_CREATE_ITEM, 1), PRODUCT as i32);
    effect(shard, CRAFT_SPELL, 1, (E_HEAL, 100), 0);
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &PRODUCT),
            ("name", &"Unique product fixture"),
            ("max_stack", &1),
            ("max_count", &1),
        ],
    );
    item(shard, CRAFT_ITEM, "Crafting item fixture item", CRAFT_SPELL);
}

fn heal_fixture(shard: &Standalone) {
    spell(shard, HEAL_SPELL, "Timed item heal fixture", CAST_TIME_MS);
    effect(shard, HEAL_SPELL, 0, (E_HEAL, 100), 0);
    item(shard, HEAL_ITEM, "Timed item heal fixture item", HEAL_SPELL);
}

fn spell(shard: &Standalone, spell_id: u32, name: &str, cast_time_ms: u32) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &name),
            ("cast_time_ms", &cast_time_ms),
            ("spell_level", &1),
        ],
    );
}

fn effect(shard: &Standalone, spell_id: u32, index: u8, (kind, points): (u8, i32), p0: i32) {
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell_id, index)),
            ("spell_id", &spell_id),
            ("effect_index", &index),
            ("kind", &kind),
            ("base_points", &points),
            ("target", &T_SELF),
            ("p_0", &p0),
        ],
    );
}

fn item(shard: &Standalone, entry: u32, name: &str, spell_id: u32) {
    charged_item(shard, entry, name, spell_id, (5, -1));
}

fn charged_item(
    shard: &Standalone,
    entry: u32,
    name: &str,
    spell_id: u32,
    (max_stack, charges): (u32, i32),
) {
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &entry),
            ("name", &name),
            ("max_stack", &max_stack),
            ("spellid_1", &spell_id),
            ("spellcharges_1", &charges),
        ],
    );
}

fn charged_fixture(shard: &Standalone, max_stack: u32, charges: i32) -> String {
    spell(shard, INSTANT_SPELL, "Instant item heal fixture", 0);
    effect(shard, INSTANT_SPELL, 0, (E_HEAL, 100), 0);
    let name = "Charged item fixture";
    charged_item(
        shard,
        CHARGED_ITEM,
        name,
        INSTANT_SPELL,
        (max_stack, charges),
    );
    grant(shard, CHARGED_ITEM, 1)
}

fn spent_charges(shard: &Standalone) -> Vec<String> {
    shard
        .query_rows("SELECT spent FROM game_item_spell_charges WHERE owner_guid = 1")
        .into_iter()
        .map(|row| row["spent"].clone())
        .collect()
}

fn pass_global_cooldown(shard: &Standalone) {
    shard.assert_call("debug_advance_roll_batch", &["40"]);
}

fn grant(shard: &Standalone, entry: u32, count: u32) -> String {
    shard.assert_call(
        "debug_grant_item",
        &[PLAYER, &entry.to_string(), &count.to_string()],
    );
    items(shard, entry).remove(0)["slot"].clone()
}

fn items(shard: &Standalone, entry: u32) -> Vec<Row> {
    shard.query_rows(&format!(
        "SELECT slot, stack_count FROM game_item_instance WHERE owner_guid = 1 AND entry = {entry}"
    ))
}

fn stack(shard: &Standalone, entry: u32) -> Option<u32> {
    let items = items(shard, entry);
    assert!(items.len() <= 1, "{items:?}");
    items.first().map(|item| number(item, "stack_count"))
}

fn health(shard: &Standalone) -> u32 {
    number(
        &shard.query_rows("SELECT health FROM game_world_entity WHERE guid = 1")[0],
        "health",
    )
}

fn use_item(shard: &Standalone, slot: &str) {
    shard.assert_call("gw_use_item", &[&actor(PLAYER), slot]);
}

fn open_trade(shard: &Standalone) -> String {
    shard.assert_call(
        "create_character",
        &["1", "\"Other\"", "1", "1", "0", "0", "0", "0", "0", "0"],
    );
    let other =
        shard.query_rows("SELECT guid FROM game_character WHERE name = 'Other'")[0]["guid"].clone();
    shard.assert_call("debug_spawn_player_entity", &[&other]);
    for guid in [PLAYER, other.as_str()] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET x = 100, y = 100, z = 100 WHERE guid = {guid}"
        ));
    }
    shard.assert_call("gw_initiate_trade", &[&actor(PLAYER), &other]);
    shard.assert_call("gw_begin_trade", &[&actor(&other)]);
    other
}

fn subscribe_casts(shard: &Standalone, spell_id: u32) -> TableSubscription {
    let query = format!(
        "SELECT * FROM game_spell_cast_event_live WHERE caster_guid = 1 AND spell_id = {spell_id}"
    );
    subscribe_with_fence(shard, &[query.as_str()])
}

fn cast_rows(shard: &Standalone, casts: &TableSubscription) -> Vec<Row> {
    fence_subscription(shard, casts);
    event_rows(casts, "game_spell_cast_event_live")
}

fn is_completion(row: &Row) -> bool {
    row["is_completion"] == "true"
}

fn refusal_reasons(rows: &[Row]) -> Vec<&str> {
    rows.iter()
        .filter(|row| row["is_interrupted"] == "true")
        .map(|row| row["failure_reason"].as_str())
        .collect()
}

fn assert_refused_as(shard: &Standalone, casts: &TableSubscription, reason: &str) {
    let rows = cast_rows(shard, casts);
    assert!(!rows.iter().any(is_completion), "{rows:?}");
    assert_eq!(refusal_reasons(&rows), [reason], "{rows:?}");
    assert!(pending_casts(shard).is_empty());
}

fn assert_interrupted(shard: &Standalone, casts: &TableSubscription) {
    assert_refused_as(shard, casts, INTERRUPTED);
}

fn assert_item_gone(shard: &Standalone, casts: &TableSubscription) {
    assert_refused_as(shard, casts, ITEM_GONE);
}

fn pending_casts(shard: &Standalone) -> Vec<Row> {
    shard.query_rows("SELECT scheduled_id FROM game_pending_cast WHERE caster_guid = 1")
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn changing_a_cast_item_preserves_slot_enchantment_and_fractional_wear() {
    use lyracore_shared::spell::taxonomy::{E_SCRIPTED, P_ITEM_ENTRY};
    let shard = stage("change-cast-item");
    spell(&shard, INSTANT_SPELL, "Change item", 0);
    effect(&shard, INSTANT_SPELL, 0, (E_SCRIPTED, 1), 5094050);
    shard.assert_sql(&format!("UPDATE game_spell_effect SET p_0_kind = {P_ITEM_ENTRY}, p_1 = 34 WHERE spell_id = {INSTANT_SPELL}"));
    charged_item(&shard, CHARGED_ITEM, "First form", INSTANT_SPELL, (1, 0));
    charged_item(&shard, 5094050, "Second form", 0, (1, 0));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_durability = 20 WHERE entry = {CHARGED_ITEM}"
    ));
    shard.assert_sql("UPDATE game_item_template SET max_durability = 40 WHERE entry = 5094050");
    let slot = grant(&shard, CHARGED_ITEM, 1);
    shard.assert_sql(&format!("UPDATE game_item_instance SET durability = 15, enchant_id = 31 WHERE entry = {CHARGED_ITEM}"));
    use_item(&shard, &slot);
    assert_eq!(stack(&shard, CHARGED_ITEM), None);
    let rows=shard.query_rows("SELECT slot,durability,enchant_id FROM game_item_instance WHERE owner_guid = 1 AND entry = 5094050");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["slot"], slot);
    assert_eq!(rows[0]["durability"], "30");
    assert_eq!(rows[0]["enchant_id"], "31");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_empty_consumable_reports_charges_before_full_health() {
    let shard = stage("item-empty-before-full");
    let slot = charged_fixture(&shard, 1, 1);
    use_item(&shard, &slot);
    pass_global_cooldown(&shard);
    shard.assert_sql("UPDATE game_world_entity SET health = 10000 WHERE guid = 1");
    let refused = shard.call("gw_use_item", &[&actor(PLAYER), &slot]);
    let text = String::from_utf8_lossy(&refused.stderr);
    assert!(
        !refused.status.success()
            && text.contains(ItemRefusal::NoChargesRemain(INSTANT_SPELL).as_tag()),
        "{text}"
    );
    assert_eq!(spent_charges(&shard), ["1"]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn engineering_trinkets_pass_their_item_to_both_guardian_paths() {
    use lyracore_shared::spell::taxonomy::{E_SCRIPTED, E_SUMMON_GUARDIANS, P_ENTRY};
    let shard = stage("engineering-guardian-level");
    shard.insert_row(
        "game_player_skill",
        &[
            ("id", &5098330),
            ("character_guid", &1),
            ("owner_identity", &format!("0x{}", "00".repeat(32))),
            ("skill_line", &202),
            ("current", &275),
            ("max_rank", &300),
        ],
    );
    for (item_id, wrapper, child, kind, entry, source) in [
        (16022, 23074, 19804, E_SUMMON_GUARDIANS, 12473, 0),
        (4396, 23076, 4073, E_SCRIPTED, 2678, 42),
    ] {
        shard.insert_row(
            "game_creature_template",
            &[
                ("entry", &entry),
                ("name", &"Dragonling"),
                ("level", &20),
                ("max_level", &20),
                ("health", &100),
                ("max_level_health", &100),
                ("scale", &1),
                ("faction_template", &14),
                ("base_attack_time_ms", &2000),
            ],
        );
        spell(&shard, wrapper, "Use trinket", 0);
        effect(&shard, wrapper, 0, (E_SCRIPTED, 1), 0);
        spell(&shard, child, "Summon Dragonling", 0);
        effect(&shard, child, 0, (kind, 1), entry);
        shard.assert_sql(&format!("UPDATE game_spell_effect SET p_0_kind = {P_ENTRY}, p_1 = {source} WHERE spell_id = {child}"));
        shard.assert_sql(&format!(
            "UPDATE game_spell SET duration_ms = 60000 WHERE spell_id = {child}"
        ));
        shard.insert_row(
            "game_item_template",
            &[
                ("entry", &item_id),
                ("name", &"Engineering trinket"),
                ("class", &4),
                ("inventory_type", &12),
                ("required_skill", &202),
                ("max_stack", &1),
                ("spellid_1", &wrapper),
            ],
        );
        let bag_slot = grant(&shard, item_id, 1);
        shard.assert_call("gw_equip_item", &[&actor(PLAYER), &bag_slot]);
        let slot = &items(&shard, item_id)[0]["slot"];
        // Player::ApplyEquipCooldown puts on-use spells on cooldown for 30 seconds.
        shard.assert_call("debug_advance_roll_batch", &["601"]);
        use_item(&shard, slot);
        let guardians = shard.query_rows(&format!(
            "SELECT level FROM game_world_entity WHERE owner_guid = 1 AND entry = {entry}"
        ));
        assert_eq!(guardians.len(), 1, "trinket {item_id}");
        assert_eq!(guardians[0]["level"], "55", "trinket {item_id}");
        pass_global_cooldown(&shard);
        shard.assert_call("debug_force_cast", &[PLAYER, &child.to_string()]);
        assert!(
            shard
                .query_rows(&format!(
                    "SELECT guid FROM game_world_entity WHERE owner_guid = 1 AND entry = {entry}"
                ))
                .is_empty(),
            "direct recast must dismiss the guardian"
        );
    }
}
