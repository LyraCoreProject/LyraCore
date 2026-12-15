use spacetimedb::ReducerContext;

use crate::game_npc_vendor;
use crate::native::game_native_player;

use super::inventory::is_carried_slot;
use super::rules::{
    buy_cost, durability_multiplier_id, meets_required_honor_rank, repair_bill, repair_cost,
    repaired_by_repair_all, sell_value, sell_value_after_wear,
};
use super::tables::{
    game_durability_cost, game_durability_quality, game_item_instance, game_item_template,
    item_in_slot, ItemInstance, ItemTemplate, NpcVendor,
};

use crate::npc_interaction::{NpcGate, NpcRefusal, NpcService};

// BankBagSlotPrices.dbc rows 1 through 12, in copper. The purchase handler
// uses every priced row even though only six bank bags fit in the inventory.
pub(crate) const MAX_BANK_BAG_SLOTS: u8 = 12;
const BANK_SLOT_PRICES: [u32; MAX_BANK_BAG_SLOTS as usize] = [
    1_000,
    10_000,
    100_000,
    250_000,
    500_000,
    1_000_000,
    999_999_999,
    999_999_999,
    999_999_999,
    999_999_999,
    999_999_999,
    999_999_999,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BankSlotRefusal {
    AlreadyMaxed,
    CannotAfford { price: u32 },
    Banker(NpcRefusal),
}

impl std::fmt::Display for BankSlotRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use lyracore_protocol::messages::vanilla::BuyBankSlotResult as Code;
        match self {
            Self::AlreadyMaxed => write!(
                f,
                "[{}] no bank bag slots left to buy",
                Code::FailedTooMany.as_int()
            ),
            Self::CannotAfford { price } => write!(
                f,
                "[{}] not enough money (need {price})",
                Code::InsufficientFunds.as_int()
            ),
            Self::Banker(refusal) => write!(f, "[{}] {refusal}", Code::NotBanker.as_int()),
        }
    }
}

impl From<BankSlotRefusal> for String {
    fn from(refusal: BankSlotRefusal) -> Self {
        refusal.to_string()
    }
}

const SEC_TICKETMASTER: u8 = 2;

/// WorldSession::CheckBanker accepts the caller's own GUID with .bank access.
pub(crate) fn check_banker(
    ctx: &ReducerContext,
    player: &crate::WorldEntity,
    banker_guid: u64,
) -> Result<(), NpcRefusal> {
    if banker_guid == player.guid
        && crate::auth::gm_level(ctx, player.account_id) >= SEC_TICKETMASTER
    {
        return Ok(());
    }
    crate::npc_interaction::serving_npc(ctx, player, banker_guid, NpcService::Banker).map(drop)
}

pub(crate) fn apply_buy_bank_slot(
    ctx: &ReducerContext,
    player_guid: u64,
    banker_guid: u64,
) -> Result<(), BankSlotRefusal> {
    let mut player = crate::helpers::acting_entity_by_guid(ctx, player_guid)
        .filter(crate::WorldEntity::is_player)
        .ok_or(BankSlotRefusal::Banker(NpcRefusal {
            gate: NpcGate::CharacterAbsent,
            service: NpcService::Banker,
        }))?;
    check_banker(ctx, &player, banker_guid).map_err(BankSlotRefusal::Banker)?;
    let price = BANK_SLOT_PRICES
        .get(usize::from(player.bank_bag_slots))
        .copied()
        .ok_or(BankSlotRefusal::AlreadyMaxed)?;
    if player.money < price {
        return Err(BankSlotRefusal::CannotAfford { price });
    }
    player.money -= price;
    player.bank_bag_slots += 1;
    player.player_bytes_2 =
        lyracore_shared::packing::with_bank_bag_slots(player.player_bytes_2, player.bank_bag_slots);
    player.update(ctx);
    Ok(())
}

fn purchase_rank(
    ctx: &ReducerContext,
    character: u64,
    vendor: &crate::WorldEntity,
    item: &ItemTemplate,
) -> u32 {
    use crate::game_faction_template;
    let faction = if item.required_reputation_faction != 0 {
        item.required_reputation_faction
    } else {
        ctx.db
            .game_faction_template()
            .id()
            .find(vendor.faction_template)
            .map_or(0, |row| row.faction)
    };
    let standing = crate::reputation::reputation(ctx, character, faction).unwrap_or(0);
    u32::from(crate::reputation::reputation_rank(standing))
}

/// vmangos IsVendorItemVisible. Only SendListInventory limits the number of visible offers.
pub(crate) fn vendor_offers<'a>(
    ctx: &'a ReducerContext,
    character: &'a crate::WorldEntity,
    vendor: &'a crate::WorldEntity,
) -> impl Iterator<Item = (NpcVendor, ItemTemplate)> + 'a {
    use lyracore_shared::race_class::{mask_admits, ZeroMask};

    let mut offers: Vec<_> = ctx
        .db
        .game_npc_vendor()
        .by_vendor()
        .filter(vendor.entry)
        .collect();
    offers.sort_by_key(|offer| (offer.from_template, offer.slot, offer.id));
    let game_master = crate::auth::is_game_master(ctx, character.guid);
    let mut vendor_rank = None;
    let mut check = crate::condition::Check::for_character(ctx, character.guid)
        .source(crate::condition::Party::Unit(vendor.guid));
    offers.into_iter().filter_map(move |offer| {
        let item = ctx.db.game_item_template().entry().find(offer.item_entry)?;
        if !game_master {
            if item.bonding == super::rules::bonding::BIND_ON_PICKUP
                && !mask_admits(item.allowed_class, character.class(), ZeroMask::AdmitsNone)
            {
                return None;
            }
            if !mask_admits(item.allowed_race, character.race(), ZeroMask::AdmitsNone) {
                return None;
            }
            // An explicit faction restricts purchase only on the 1.12 client.
            if item.required_reputation_faction == 0
                && item.required_reputation_rank > 0
                && *vendor_rank
                    .get_or_insert_with(|| purchase_rank(ctx, character.guid, vendor, &item))
                    < item.required_reputation_rank
            {
                return None;
            }
            if offer.condition_id != 0 && !check.holds(offer.condition_id) {
                return None;
            }
        }
        Some((offer, item))
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SellRefusal {
    Vendor(NpcRefusal),
    NoItemInSlot(u8),
    MissingTemplate(u32),
    Settlement(String),
    Refused(crate::Refusal),
}

impl From<String> for SellRefusal {
    fn from(cause: String) -> Self {
        Self::Refused(cause.into())
    }
}

impl From<crate::Refusal> for SellRefusal {
    fn from(refusal: crate::Refusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<NpcRefusal> for SellRefusal {
    fn from(refusal: NpcRefusal) -> Self {
        Self::Vendor(refusal)
    }
}

impl std::fmt::Display for SellRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Vendor(refusal) => refusal.fmt(f),
            Self::MissingTemplate(entry) => write!(f, "no template for item entry {entry}"),
            Self::Settlement(reason) => f.write_str(reason),
            Self::NoItemInSlot(slot) => write!(f, "no item in slot {slot}"),
            Self::Refused(refusal) => refusal.fmt(f),
        }
    }
}

impl From<SellRefusal> for String {
    fn from(refusal: SellRefusal) -> Self {
        refusal.to_string()
    }
}

pub(crate) fn apply_item_sell(
    ctx: &ReducerContext,
    player_guid: u64,
    vendor_guid: u64,
    slot: u8,
) -> Result<(), SellRefusal> {
    visit_vendor(ctx, player_guid, vendor_guid)?;
    let inst = item_in_slot(ctx, player_guid, slot).ok_or(SellRefusal::NoItemInSlot(slot))?;
    sell(ctx, inst, 0)
}

fn visit_vendor(
    ctx: &ReducerContext,
    player_guid: u64,
    vendor_guid: u64,
) -> Result<(), NpcRefusal> {
    crate::npc_interaction::gate(ctx, player_guid, vendor_guid, NpcService::Vendor)?;
    crate::spell::remove_feign_death(ctx, player_guid);
    Ok(())
}

pub(crate) fn apply_item_sell_count(
    ctx: &ReducerContext,
    player_guid: u64,
    vendor_guid: u64,
    item_guid: u64,
    count: u32,
) -> Result<(), SellRefusal> {
    visit_vendor(ctx, player_guid, vendor_guid)?;
    let Some(inst) = ctx
        .db
        .game_item_instance()
        .guid()
        .find(item_guid)
        .filter(|item| item.owner_guid == player_guid)
    else {
        // HandleSellItemOpcode silently ignores a miss in the player's inventory.
        return Ok(());
    };
    sell(ctx, inst, count)
}

fn sell(ctx: &ReducerContext, inst: ItemInstance, count: u32) -> Result<(), SellRefusal> {
    let player_guid = inst.owner_guid;
    if ctx
        .db
        .game_native_player()
        .character_guid()
        .find(player_guid)
        .is_some_and(|player| player.open_loot == inst.guid)
    {
        return Err("cannot sell the current loot target".to_string().into());
    }
    let count = if count == 0 { inst.stack_count } else { count };
    if count > inst.stack_count {
        return Err("invalid sell count".to_string().into());
    }
    if crate::trade::item_is_offered(ctx, player_guid, inst.guid) {
        return Err(super::refused(lyracore_shared::item::ItemRefusal::NotRightNow).into());
    }
    // A charter stays in the bags while a purchase or turn-in awaits the Realm Shard, so the
    // settlement that deletes it finds it there.
    if inst.entry == lyracore_shared::guild::GUILD_CHARTER_ENTRY
        && crate::native::realm_petition::payment_pending(ctx, player_guid)
    {
        return Err(super::refused(lyracore_shared::item::ItemRefusal::NotRightNow).into());
    }
    if super::inventory::bag_has_contents(ctx, player_guid, inst.slot) {
        return Err("cannot sell a nonempty bag".to_string().into());
    }
    if !is_carried_slot(inst.slot) {
        return Err("cannot sell a banked item".to_string().into());
    }
    let tmpl = ctx
        .db
        .game_item_template()
        .entry()
        .find(inst.entry)
        .ok_or(SellRefusal::MissingTemplate(inst.entry))?;
    if tmpl.sell_price == 0 {
        return Err("item has no sell value".to_string().into());
    }
    let spent = super::spent_charges(ctx, inst.guid);
    let mut earned = super::charged_sale_value(&tmpl, spent, sell_value(tmpl.sell_price, count));
    let lost_durability = tmpl.max_durability.saturating_sub(inst.durability);
    if lost_durability > 0 {
        let cost = wear_repair_cost(ctx, &tmpl, lost_durability)
            .ok_or_else(|| format!("no repair cost for item level {}", tmpl.item_level))?;
        earned = sell_value_after_wear(earned, cost);
    }
    super::buyback::sell(ctx, inst, &tmpl, count, earned).map_err(SellRefusal::Settlement)?;
    // Removing the item updated the Character row, so read it again before paying.
    let mut player =
        crate::helpers::live_entity(ctx, player_guid).map_err(SellRefusal::Settlement)?;
    player.money = player.money.saturating_add(earned);
    player.update(ctx);
    Ok(())
}

#[derive(Debug)]
pub(crate) enum BuybackRefusal {
    Vendor(NpcRefusal),
    Empty,
    Money {
        entry: u32,
    },
    Limit {
        item_guid: u64,
    },
    Storage {
        item_guid: u64,
        must_roll_back: bool,
        cause: crate::actor::ActionRefusal,
    },
    Refused(crate::Refusal),
}

impl std::fmt::Display for BuybackRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Vendor(cause) => cause.fmt(f),
            Self::Empty => f.write_str("no item in buyback slot"),
            Self::Money { .. } => f.write_str("not enough money"),
            Self::Limit { .. } => f.write_str("unique item limit"),
            Self::Storage { cause, .. } => cause.fmt(f),
            Self::Refused(cause) => cause.fmt(f),
        }
    }
}

impl From<BuybackRefusal> for String {
    fn from(cause: BuybackRefusal) -> Self {
        cause.to_string()
    }
}

pub(crate) fn apply_buyback_item(
    ctx: &ReducerContext,
    player_guid: u64,
    vendor_guid: u64,
    slot_idx: u8,
) -> Result<(), BuybackRefusal> {
    visit_vendor(ctx, player_guid, vendor_guid).map_err(BuybackRefusal::Vendor)?;
    let row = super::buyback::entries(ctx, player_guid)
        .into_iter()
        .find(|row| {
            u16::from(row.slot) == u16::from(super::buyback::BUYBACK_START) + u16::from(slot_idx)
        })
        .ok_or(BuybackRefusal::Empty)?;
    // Removing Feign Death can update the Character row.
    let mut player = crate::helpers::live_entity(ctx, player_guid)
        .map_err(|cause| BuybackRefusal::Refused(cause.into()))?;
    if player.money < row.price {
        return Err(BuybackRefusal::Money {
            entry: row.item.entry,
        });
    }
    let template = ctx
        .db
        .game_item_template()
        .entry()
        .find(row.item.entry)
        .ok_or_else(|| BuybackRefusal::Refused("buyback item has no template".into()))?;
    let owned: u64 = ctx
        .db
        .game_item_instance()
        .by_owner_guid()
        .filter(player_guid)
        .filter(|item| item.entry == row.item.entry)
        .map(|item| u64::from(item.stack_count))
        .sum();
    if template.max_count != 0
        && owned + u64::from(row.item.stack_count) > u64::from(template.max_count)
    {
        return Err(BuybackRefusal::Limit {
            item_guid: row.item_guid,
        });
    }
    let mut plan = super::ItemStoragePlan::read(ctx, player_guid);
    let retained = plan
        .restore(ctx, &template, &row.item.clone().into())
        .map_err(|cause| BuybackRefusal::Storage {
            item_guid: row.item_guid,
            must_roll_back: false,
            cause,
        })?;
    plan.commit_restored(ctx)
        .map_err(|cause| BuybackRefusal::Storage {
            item_guid: row.item_guid,
            must_roll_back: true,
            cause,
        })?;
    player.money -= row.price;
    player.update(ctx);
    super::buyback::take(ctx, &row);
    if retained {
        if let Some(paused) = &row.temporary_enchantment {
            let item = ctx
                .db
                .game_item_instance()
                .guid()
                .find(row.item_guid)
                .expect("restore kept the Item GUID");
            super::temporary_enchantment::resume(ctx, &item, paused);
        }
    } else {
        super::lifetime::forget(ctx, row.item_guid);
        crate::native::economy::buyback_destroyed(ctx, &row);
        crate::mail_text::drop_letter_text(ctx, row.item.item_text_id);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BuyRefusal {
    Vendor(NpcRefusal),
    NotEnoughMoney {
        have: u32,
        need: u32,
    },
    Storage(crate::actor::ActionRefusal),
    SoldOut,
    UnknownItem,
    Reputation,
    HonorRank,
    Equipment {
        result: lyracore_protocol::messages::vanilla::InventoryResult,
        required_level: u8,
    },
    Refused(crate::Refusal),
    /// The caller must roll back the transaction.
    CommitFailed(Box<BuyRefusal>),
}

impl From<lyracore_protocol::messages::vanilla::InventoryResult> for BuyRefusal {
    fn from(result: lyracore_protocol::messages::vanilla::InventoryResult) -> Self {
        Self::Equipment {
            result,
            required_level: 0,
        }
    }
}

impl From<String> for BuyRefusal {
    fn from(cause: String) -> Self {
        Self::Refused(cause.into())
    }
}

impl From<crate::Refusal> for BuyRefusal {
    fn from(refusal: crate::Refusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<NpcRefusal> for BuyRefusal {
    fn from(refusal: NpcRefusal) -> Self {
        Self::Vendor(refusal)
    }
}

impl From<crate::actor::ActionRefusal> for BuyRefusal {
    fn from(refusal: crate::actor::ActionRefusal) -> Self {
        Self::Storage(refusal)
    }
}

impl std::fmt::Display for BuyRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Vendor(refusal) => refusal.fmt(f),
            Self::NotEnoughMoney { have, need } => {
                write!(f, "not enough money: have {have}, need {need}")
            }
            Self::Storage(cause) => cause.fmt(f),
            Self::SoldOut => f.write_str("vendor item already sold"),
            Self::Equipment { result, .. } => write!(f, "{result:?}"),
            Self::UnknownItem => f.write_str("unknown purchase item"),
            Self::Reputation => f.write_str("purchase requires reputation"),
            Self::HonorRank => f.write_str("purchase requires honor rank"),
            Self::Refused(refusal) => refusal.fmt(f),
            Self::CommitFailed(refusal) => refusal.fmt(f),
        }
    }
}

impl From<BuyRefusal> for String {
    fn from(refusal: BuyRefusal) -> Self {
        refusal.to_string()
    }
}

pub(crate) fn vendor_purchase_price(
    ctx: &ReducerContext,
    character_guid: u64,
    faction_template: u32,
    price: u32,
) -> u32 {
    let modifier = vendor_price_modifier(ctx, character_guid, faction_template);
    crate::reputation::discounted(price, modifier)
}

pub(crate) fn vendor_price_modifier(
    ctx: &ReducerContext,
    character_guid: u64,
    faction_template: u32,
) -> f32 {
    crate::reputation::price_modifier(
        ctx,
        character_guid,
        faction_template,
        crate::reputation::PriceService::Purchase,
    )
}

pub(crate) fn apply_buy_item(
    ctx: &ReducerContext,
    player_guid: u64,
    vendor_guid: u64,
    item_entry: u32,
    count: u32,
) -> Result<(), BuyRefusal> {
    apply_buy_item_to(ctx, player_guid, vendor_guid, item_entry, count, None)
}

pub(crate) fn apply_buy_item_to(
    ctx: &ReducerContext,
    character_guid: u64,
    vendor_guid: u64,
    item_entry: u32,
    count: u32,
    destination: Option<(u8, u8)>,
) -> Result<(), BuyRefusal> {
    let tmpl = ctx
        .db
        .game_item_template()
        .entry()
        .find(item_entry)
        .ok_or(BuyRefusal::UnknownItem)?;
    let (mut character, vendor) =
        crate::npc_interaction::gate(ctx, character_guid, vendor_guid, NpcService::Vendor)?;
    let lots = count.max(1);
    let (index, (offer, _)) = vendor_offers(ctx, &character, &vendor)
        .enumerate()
        .find(|(_, (offer, _))| offer.item_entry == item_entry)
        .ok_or_else(|| "vendor does not sell that item".to_string())?;
    let total_count = lots.saturating_mul(tmpl.buy_count.max(1));
    let available = super::vendor_stock::available(ctx, vendor_guid, &offer, &tmpl);
    if offer.restock_seconds != 0 && offer.max_count != 0 && available < total_count {
        return Err(BuyRefusal::SoldOut);
    }
    if tmpl.required_reputation_rank != 0
        && purchase_rank(ctx, character_guid, &vendor, &tmpl) < tmpl.required_reputation_rank
    {
        return Err(BuyRefusal::Reputation);
    }
    // vmangos `BuyItemFromVendor`: a rank item needs the rank held now and its required level.
    if tmpl.required_honor_rank != 0
        && (character.level < u32::from(tmpl.required_level)
            || !meets_required_honor_rank(
                u32::from(crate::honor::current_rank(ctx, character_guid)),
                tmpl.required_honor_rank,
            ))
    {
        return Err(BuyRefusal::HonorRank);
    }
    let cost = vendor_purchase_price(
        ctx,
        character_guid,
        vendor.faction_template,
        buy_cost(tmpl.buy_price, lots),
    );
    if character.money < cost {
        return Err(BuyRefusal::NotEnoughMoney {
            have: character.money,
            need: cost,
        });
    }
    let mut plan = super::ItemStoragePlan::read(ctx, character_guid);
    let last_slot = if let Some((bag, slot)) = destination {
        Some(plan.purchase(ctx, &tmpl, total_count, bag, slot)?)
    } else {
        plan.grant(ctx, &tmpl, total_count, false, None)?;
        None
    };
    let remaining = if offer.max_count == 0 {
        u32::MAX
    } else {
        available.saturating_sub(total_count)
    };
    crate::native::economy::purchase_started(
        ctx,
        character_guid,
        vendor_guid,
        index as u32 + 1,
        remaining,
        lots,
    );
    // A commit failure must roll back payment, stock debit and the queued reply.
    character.money = character.money.saturating_sub(cost);
    character.update(ctx);
    super::vendor_stock::purchase(ctx, vendor_guid, &offer, remaining);
    let committed = if let Some(slot) = last_slot {
        plan.commit_purchase(ctx, slot, total_count)
    } else {
        plan.commit_with_source(ctx, super::ItemPush::FROM_NPC)
    };
    committed.map_err(|cause| BuyRefusal::CommitFailed(Box::new(cause.into())))
}

#[cfg_attr(not(feature = "debug_reducers"), allow(dead_code))]
pub(crate) fn apply_repair_item(
    ctx: &ReducerContext,
    owner_guid: u64,
    slot: u8,
) -> Result<(), String> {
    let mut inst =
        item_in_slot(ctx, owner_guid, slot).ok_or_else(|| format!("no item in slot {slot}"))?;
    let tmpl = ctx
        .db
        .game_item_template()
        .entry()
        .find(inst.entry)
        .ok_or_else(|| format!("item {} has no template", inst.entry))?;
    if tmpl.max_durability == 0 {
        return Err(format!("item in slot {slot} has no durability to repair"));
    }
    inst.durability = tmpl.max_durability;
    inst.update(ctx);
    Ok(())
}

pub(crate) const REPAIR_ALL: u8 = u8::MAX;

// None when DurabilityCosts or DurabilityQuality has no row for the item, as in vmangos.
fn wear_repair_cost(
    ctx: &ReducerContext,
    tmpl: &ItemTemplate,
    lost_durability: u32,
) -> Option<u32> {
    let multiplier = ctx
        .db
        .game_durability_cost()
        .by_level_multiplier()
        .filter((
            u32::from(tmpl.item_level),
            durability_multiplier_id(tmpl.class, tmpl.subclass),
        ))
        .next()?
        .cost;
    let quality_mod = ctx
        .db
        .game_durability_quality()
        .id()
        .find((u32::from(tmpl.quality) + 1) * 2)?
        .quality_mod;
    Some(repair_cost(lost_durability, multiplier, quality_mod))
}

// vmangos repairs item by item in slot order and skips an item the Character cannot pay for.
pub(crate) fn apply_player_repair(
    ctx: &ReducerContext,
    player_guid: u64,
    npc_guid: u64,
    slot: impl Into<lyracore_shared::item::ItemSlot>,
) -> Result<(), String> {
    let slot = slot.into();
    let (mut player, npc) =
        crate::npc_interaction::gate(ctx, player_guid, npc_guid, NpcService::Repair)?;
    let discount_mod = vendor_price_modifier(ctx, player_guid, npc.faction_template);
    let before = player.money;
    repair(ctx, player_guid, slot, |tmpl, lost| {
        let Some(cost) = wear_repair_cost(ctx, tmpl, lost) else {
            return false;
        };
        let bill = repair_bill(cost, discount_mod);
        if player.money < bill {
            return false;
        }
        player.money -= bill;
        true
    })?;
    if player.money != before {
        // Repairing worn gear updated the Character row, so write the money onto a fresh read.
        let mut fresh = crate::helpers::live_entity(ctx, player_guid)?;
        fresh.money = player.money;
        fresh.update(ctx);
    }
    Ok(())
}

pub(crate) fn repair_all_free(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    repair(ctx, guid, REPAIR_ALL.into(), |_, _| true)
}

fn repair(
    ctx: &ReducerContext,
    player_guid: u64,
    slot: lyracore_shared::item::ItemSlot,
    mut pay: impl FnMut(&ItemTemplate, u32) -> bool,
) -> Result<(), String> {
    let templates = ctx.db.game_item_template();
    let mut targets: Vec<ItemInstance> = if slot.slot == REPAIR_ALL {
        ctx.db
            .game_item_instance()
            .by_owner_guid()
            .filter(&player_guid)
            .filter(|i| repaired_by_repair_all(i.slot))
            .collect()
    } else {
        item_in_slot(ctx, player_guid, slot).into_iter().collect()
    };
    if slot.slot != REPAIR_ALL && targets.is_empty() {
        return Err(format!("no item in slot {}", slot.slot));
    }
    targets.sort_by_key(|inst| inst.address().container().unwrap_or((0, inst.slot)));

    for mut inst in targets {
        let Some(tmpl) = templates.entry().find(inst.entry) else {
            continue;
        };
        if inst.durability < tmpl.max_durability
            && pay(&tmpl, tmpl.max_durability - inst.durability)
        {
            inst.durability = tmpl.max_durability;
            inst.update(ctx);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{BankSlotRefusal, BANK_SLOT_PRICES};
    use crate::npc_interaction::{NpcGate, NpcRefusal, NpcService};

    #[test]
    fn bank_slot_prices_end_after_the_twelfth_dbc_row() {
        assert_eq!(
            BANK_SLOT_PRICES[..6],
            [1_000, 10_000, 100_000, 250_000, 500_000, 1_000_000]
        );
        assert_eq!(BANK_SLOT_PRICES[6..], [999_999_999; 6]);
    }

    #[test]
    fn bank_slot_refusal_text_leads_with_the_buy_bank_slot_result_code() {
        let out_of_range = NpcRefusal {
            gate: NpcGate::OutOfRange,
            service: NpcService::Banker,
        };
        for (refusal, text) in [
            (
                BankSlotRefusal::AlreadyMaxed,
                "[0] no bank bag slots left to buy",
            ),
            (
                BankSlotRefusal::CannotAfford { price: 10_000 },
                "[1] not enough money (need 10000)",
            ),
            (
                BankSlotRefusal::Banker(out_of_range),
                "[2] banker out of range",
            ),
        ] {
            assert_eq!(String::from(refusal), text);
        }
    }
}
