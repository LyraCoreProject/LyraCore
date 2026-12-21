pub(crate) mod ammunition;
mod buyback;
mod detached;
pub(crate) use detached::DetachedItem;
pub(crate) mod dynflags;
mod economy;
pub(crate) mod equip;
mod equipped;
mod exchange;
mod guids;
mod inventory;
pub(crate) mod lifetime;
mod lockpicking;
mod ops;
pub(crate) mod properties;
mod rules;
mod set_bonus;
pub(crate) mod spell_charges;
pub(crate) mod tables;
pub(crate) mod temporary_enchantment;
pub(crate) mod vendor_stock;
mod wrapping;

use lyracore_shared::item::ItemRefusal;

pub(crate) fn refuse(refusal: ItemRefusal, detail: impl std::fmt::Display) -> ItemRefusal {
    spacetimedb::log::info!("item refused {}: {detail}", refusal.as_tag());
    refusal
}

pub(crate) fn refused(refusal: ItemRefusal) -> String {
    refusal.as_tag().to_string()
}

pub(crate) use buyback::{
    begin_session as begin_buyback_session, clear as clear_buyback,
    discard_legacy as discard_legacy_buyback, entries as buyback_entries, game_buyback_item,
    game_buyback_state, sweep_delete_game_buyback_item, sweep_delete_game_buyback_state,
    sweep_transfer_game_buyback_item, sweep_transfer_game_buyback_state, BuybackItem, BuybackState,
    StoredItem, BUYBACK_START,
};
pub(crate) use dynflags::{sweep_delete_game_item_dynflags, sweep_transfer_game_item_dynflags};
#[cfg(feature = "debug_reducers")]
pub(crate) use economy::apply_repair_item;
#[cfg(feature = "debug_reducers")]
pub(crate) use economy::vendor_price_modifier;
pub(crate) use economy::{
    apply_buy_bank_slot, apply_buy_item, apply_buy_item_to, apply_buyback_item, apply_item_sell,
    apply_item_sell_count, apply_player_repair, check_banker, repair_all_free, vendor_offers,
    vendor_purchase_price, BankSlotRefusal, BuyRefusal, BuybackRefusal, SellRefusal,
    MAX_BANK_BAG_SLOTS,
};
pub(crate) use equipped::{
    equipped_in_slot, forget as forget_equipped_summary, stat_penalties, EquippedSummary,
};
pub(crate) use exchange::{consumption_order, exchange_items, ItemStoragePlan};
pub(crate) use guids::{allocate_item_guids, item_guid_exists, next_item_guid};
#[cfg(feature = "conformance_test_fixture")]
pub(crate) use inventory::bag_contents;
pub(crate) use inventory::{
    apply_auto_bank_item, apply_autostore_item, apply_equip_item, apply_equip_profile_upgrade,
    apply_item_destroy, apply_item_move, apply_item_split, apply_item_swap, apply_unequip_item,
    auto_equip, bank_access, can_receive, check_can_use, check_can_use_ammo, check_saved_slots,
    check_unequip, destroy_zone_limited_items, expire_conjured_items, first_free_storage_slot,
    has_free_slot, is_bank_slot, is_carried_slot, is_equipped_bag_slot, is_unequipped_carried_slot,
    reconcile_saved_items, validate_bag_dest_slot, BankTransfer,
};
pub(crate) use lifetime::{sweep_delete_game_item_lifetime, sweep_transfer_game_item_lifetime};
pub(crate) use lockpicking::{
    check_item_lock, lock_log, object_opening, pick_trade_lock, unlock_item_target,
};
pub(crate) use ops::{
    apply_death_durability_loss, apply_item_use, apply_item_use_on,
    apply_spirit_healer_durability_loss, change_cast_item, check_consumable_completion,
    damage_durability, equipped_school_stat_bonus, equipped_stat_bonus, grant_item, grant_item_as,
    grant_letter_item, grant_starter_item, item_count, remove_items, request_grant_item,
    request_missing_items, request_profile_item, resistance_items, store_instance_state,
    store_snapshot, take_quest_source, use_up_one, ItemSnapshot, ItemUseOutcome, ItemUseTarget,
    StoreRefusal,
};
pub(crate) use properties::{
    enchant_stat, enchant_stat_for_school, enchantments, is_known_enchant, property_stat,
    property_stat_for_school, seed_compatibility_enchantments, select_loot_property,
    select_property,
};
pub(crate) use set_bonus::{item_set_of, worn_set_spells};
pub(crate) use spell_charges::{
    cast_item_use_of, charged_sale_value, charges_remain, displayed_charges, has_spent_charges,
    record_spent, show_spent_charges, spent_charges, sweep_delete_game_item_spell_charges,
    sweep_transfer_game_item_spell_charges, take_cast_item, CastItemUse,
};
pub(crate) use tables::ItemPush;
pub(crate) use wrapping::{check_wrapper, unwrap_gift, wrap_item};

#[cfg(feature = "debug_reducers")]
pub(crate) use rules::binds_on_equip;
pub(crate) use rules::{
    binds_on_grant, credit_money, is_conjured, is_quest_bonded, merge_amount, EquipStat, MAX_MONEY,
};

pub use rules::weapon_subclass;

pub(crate) use tables::{equipped_items, item_in_slot, item_is_broken, items_in_slots};
pub(crate) use temporary_enchantment::{
    enchant_item_temporarily, forget_item as forget_temporary_enchantment,
    spend_charge as spend_temporary_enchantment_charge, temporary_enchant_id,
    temporary_enchantment,
};

pub(crate) use tables::{
    sweep_delete_game_character_buyback, sweep_delete_game_item_instance,
    sweep_transfer_game_character_buyback, sweep_transfer_game_item_instance,
};

pub(crate) use rules::{
    bonding, equip_slot, invtype, meets_required_honor_rank, meets_required_reputation,
    meets_required_skill,
};

#[cfg(test)]
pub(crate) use rules::tests;
