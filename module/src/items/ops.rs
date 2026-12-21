use crate::actor::ActionRefusal;
use spacetimedb::ReducerContext;

use lyracore_package_delta::packed_race_class_id;
use lyracore_shared::constants::starter_item;
use lyracore_shared::item::{is_equipment_slot, ItemRefusal, ItemSlot};

use super::{next_item_guid, refuse, select_property};
use crate::game_character;
use crate::game_spell;
use crate::game_start_item;
use crate::game_world_entity;

use super::inventory::{free_slot_for, is_carried_slot};
use super::rules::{binds_on_grant, equip_slot, resolve_equip_slot, template_stat, EquipStat};
use super::tables::{
    game_item_instance, game_item_template, item_in_slot, ItemInstance, ItemTemplate,
};

fn starter_stack(remaining: u32, limit: u32, equip: bool) -> u32 {
    // Player::StoreNewItemInBestSlots equips the remaining copies together if they fit.
    if equip && remaining > limit.max(1) {
        1
    } else {
        remaining.min(limit.max(1))
    }
}

#[test]
fn starter_copies_equip_one_at_a_time_then_fill_backpack_stacks() {
    let mut remaining = 45;
    for (equip, expected) in [(true, 1), (true, 1), (false, 20), (false, 20), (false, 3)] {
        let amount = starter_stack(remaining, 20, equip);
        assert_eq!(amount, expected);
        remaining -= amount;
    }
    assert_eq!(remaining, 0);
    assert_eq!(starter_stack(2, 0, false), 1);
    assert_eq!(starter_stack(100, 100, true), 100);
}

// EffectSummonChangeItem replaces the casting instance. A fresh GUID keeps TakeCastItem
// from applying the original item's charge policy to its replacement.
pub(crate) fn change_cast_item(ctx: &ReducerContext, owner: u64, guid: u64, entry: u32) {
    let Some(old) = ctx
        .db
        .game_item_instance()
        .guid()
        .find(guid)
        .filter(|i| i.owner_guid == owner && i.stack_count == 1 && i.entry != entry)
    else {
        return;
    };
    let templates = ctx.db.game_item_template();
    let (Some(from), Some(to)) = (
        templates.entry().find(old.entry),
        templates.entry().find(entry),
    ) else {
        return;
    };
    if (to.max_count != 0 && item_count(ctx, owner, entry) >= to.max_count)
        || (super::equip::equipped(&old) && from.inventory_type != to.inventory_type)
    {
        return;
    }
    let Ok(new_guid) = next_item_guid(ctx) else {
        return;
    };
    let durability = if from.max_durability == 0 {
        to.max_durability
    } else {
        (u64::from(to.max_durability) * u64::from(old.durability.min(from.max_durability)))
            .div_ceil(u64::from(from.max_durability)) as u32
    };
    let temporary = super::temporary_enchantment::pause(ctx, guid);
    ItemInstance::delete_for_exchange(ctx, guid, true);
    let replacement = ItemInstance::insert_as(
        ctx,
        ItemInstance {
            guid: new_guid,
            entry,
            durability,
            created_at: crate::time::now(ctx),
            soulbound: old.soulbound || binds_on_grant(to.bonding),
            random_property_id: 0,
            item_text_id: 0,
            ..old
        },
        Some(super::ItemPush::SPELL_CREATED),
    );
    if let Some(paused) = temporary {
        super::temporary_enchantment::resume(ctx, &replacement, &paused);
    }
}

pub(crate) fn grant_starter_item(ctx: &ReducerContext, owner_guid: u64) -> Result<(), String> {
    let instances = ctx.db.game_item_instance();
    if instances
        .by_owner_guid()
        .filter(&owner_guid)
        .next()
        .is_some()
    {
        return Ok(());
    }
    // Whether the item was granted: a missing template or a failed property roll skips it.
    let grant_one = |entry: u32, slot: u8, stack: u32| -> Result<bool, String> {
        let Some(tmpl) = ctx.db.game_item_template().entry().find(entry) else {
            return Ok(false);
        };
        let Ok(random_property_id) = select_property(ctx, &tmpl) else {
            return Ok(false);
        };
        crate::ItemInstance::insert(
            ctx,
            ItemInstance {
                guid: next_item_guid(ctx)?,
                entry: tmpl.entry,
                owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
                owner_guid,
                slot,
                stack_count: stack.min(tmpl.max_stack.max(1)),
                durability: tmpl.max_durability,
                created_at: crate::time::now(ctx),
                enchant_id: 0,
                soulbound: binds_on_grant(tmpl.bonding),
                random_property_id,
                bank_position: 0,
                item_text_id: 0,
            },
        );
        Ok(true)
    };
    let race_class: u16 = ctx
        .db
        .game_character()
        .guid()
        .find(owner_guid)
        .map(|c| packed_race_class_id(c.race, c.class) as u16)
        .unwrap_or(0);
    // ObjectMgr appends playercreateinfo_item in query order. The importer
    // numbers those rows consecutively. A DBC-only World has no SQL list.
    use lyracore_package_delta::ids::CREATEINFO_START_ITEM_ID_FLOOR;
    let mut outfit: Vec<_> = ctx
        .db
        .game_start_item()
        .by_race_class()
        .filter(race_class)
        .collect();
    if outfit
        .iter()
        .any(|row| row.id >= CREATEINFO_START_ITEM_ID_FLOOR)
    {
        outfit.retain(|row| row.id >= CREATEINFO_START_ITEM_ID_FLOOR);
    }
    outfit.sort_unstable_by_key(|row| row.id);
    if !outfit.is_empty() {
        let mut occupied: std::collections::HashSet<u8> = std::collections::HashSet::new();
        for row in outfit {
            let entry = row.item_entry;
            let Some(tmpl) = ctx.db.game_item_template().entry().find(entry) else {
                continue;
            };
            let mut granted = false;
            let mut remaining = row.count.max(1);
            while remaining > 0 {
                let equip = if tmpl.inventory_type == super::rules::invtype::BAG {
                    super::inventory::starter_bag_slot(ctx, owner_guid, &tmpl)
                } else {
                    resolve_equip_slot(tmpl.inventory_type, false, |s| occupied.contains(&s))
                        .filter(|slot| !occupied.contains(slot))
                };
                let Some(slot) = equip.or_else(|| free_slot_for(ctx, owner_guid, &tmpl)) else {
                    break;
                };
                let amount = starter_stack(remaining, tmpl.max_stack, equip.is_some());
                if !grant_one(entry, slot, amount)? {
                    break;
                }
                occupied.insert(slot);
                granted = true;
                remaining -= amount;
            }
            // vmangos StoreNewItemInBestSlots sets a starting projectile as the chosen ammunition.
            if granted && tmpl.inventory_type == super::rules::invtype::AMMO {
                crate::client_state::set_ammo(ctx, owner_guid, entry);
            }
        }
        if occupied
            .into_iter()
            .any(super::inventory::is_equipped_bag_slot)
        {
            super::inventory::repack_starter_items(ctx, owner_guid);
        }
        return Ok(());
    }

    grant_one(
        starter_item::HEARTHSTONE_ENTRY,
        starter_item::HEARTHSTONE_SLOT,
        1,
    )?;
    grant_one(starter_item::ENTRY, starter_item::MAINHAND_SLOT, 1)?;
    grant_one(51, starter_item::BACKPACK_SLOT_0, 1)?;
    grant_one(52, starter_item::BACKPACK_SLOT_0 + 1, 5)?;
    Ok(())
}

pub(crate) fn grant_item(
    ctx: &ReducerContext,
    player_guid: u64,
    item_entry: u32,
    count: u32,
) -> Result<(), String> {
    grant_item_property(ctx, player_guid, item_entry, count, None)
}

pub(crate) fn grant_item_property(
    ctx: &ReducerContext,
    player_guid: u64,
    item_entry: u32,
    count: u32,
    property: Option<u32>,
) -> Result<(), String> {
    request_grant_item(ctx, player_guid, item_entry, count, property).map_err(Into::into)
}

pub(crate) fn request_grant_item(
    ctx: &ReducerContext,
    player_guid: u64,
    item_entry: u32,
    count: u32,
    property: Option<u32>,
) -> Result<(), ActionRefusal> {
    let push = super::ItemPush::LOOTED;
    grant_item_as(ctx, player_guid, item_entry, count, property, push)
}

pub(crate) fn grant_item_as(
    ctx: &ReducerContext,
    player_guid: u64,
    item_entry: u32,
    count: u32,
    property: Option<u32>,
    push: super::ItemPush,
) -> Result<(), ActionRefusal> {
    let _ = crate::helpers::live_entity(ctx, player_guid).map_err(|_| {
        ActionRefusal::new(
            crate::actor::ActionRefusalKind::MissingActor,
            "player not in world",
        )
    })?;
    let tmpl = ctx
        .db
        .game_item_template()
        .entry()
        .find(item_entry)
        .ok_or_else(|| {
            ActionRefusal::new(
                crate::actor::ActionRefusalKind::MissingResource,
                format!("no such item {item_entry}"),
            )
        })?;
    store_item_typed(ctx, player_guid, &tmpl, count.max(1), false, property, push)
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn request_profile_item(
    ctx: &ReducerContext,
    player_guid: u64,
    item_entry: u32,
    target_count: u32,
) -> Result<u32, ActionRefusal> {
    profile_item_target_admitted(target_count)?;
    let push = super::ItemPush::LOOTED;
    request_missing_items(ctx, player_guid, item_entry, target_count, push)
}

/// Grants what the owner's stacks, bank included, lack of `target_count`; returns that amount.
pub(crate) fn request_missing_items(
    ctx: &ReducerContext,
    player_guid: u64,
    item_entry: u32,
    target_count: u32,
    push: super::ItemPush,
) -> Result<u32, ActionRefusal> {
    let owned = ctx
        .db
        .game_item_instance()
        .by_owner_guid()
        .filter(&player_guid)
        .filter(|row| row.entry == item_entry)
        .map(|row| row.stack_count)
        .fold(0u32, u32::saturating_add);
    let missing = target_count.saturating_sub(owned);
    if missing == 0 {
        return Ok(0);
    }
    grant_item_as(ctx, player_guid, item_entry, missing, None, push)?;
    Ok(missing)
}

#[cfg_attr(not(has_packages), allow(dead_code))]
const PROFILE_ITEM_LIMIT: u32 = 200;

#[cfg_attr(not(has_packages), allow(dead_code))]
fn profile_item_target_admitted(target_count: u32) -> Result<(), ActionRefusal> {
    if (1..=PROFILE_ITEM_LIMIT).contains(&target_count) {
        return Ok(());
    }
    Err(ActionRefusal::new(
        crate::actor::ActionRefusalKind::ProfileLimit,
        format!("profile item target {target_count} is outside 1..={PROFILE_ITEM_LIMIT}"),
    ))
}

// Callers may catch a Refusal, so failed storage must leave inventory unchanged.
fn store_item_typed(
    ctx: &ReducerContext,
    player_guid: u64,
    tmpl: &ItemTemplate,
    count: u32,
    force_soulbound: bool,
    preselected_property: Option<u32>,
    push: super::ItemPush,
) -> Result<(), ActionRefusal> {
    if count == 0 {
        return Ok(());
    }
    let mut plan = super::exchange::ItemStoragePlan::read(ctx, player_guid);
    plan.grant(ctx, tmpl, count, force_soulbound, preselected_property)?;
    plan.commit_with_source(ctx, push)
}

pub(crate) enum StoreRefusal {
    CantCarryMore,
    InventoryFull,
    Refused(crate::Refusal),
}

impl From<String> for StoreRefusal {
    fn from(cause: String) -> Self {
        Self::Refused(cause.into())
    }
}

impl From<StoreRefusal> for String {
    fn from(refusal: StoreRefusal) -> Self {
        match refusal {
            StoreRefusal::CantCarryMore => ItemRefusal::CantCarryMore.as_tag().into(),
            StoreRefusal::InventoryFull => lyracore_shared::mail::INVENTORY_FULL.into(),
            StoreRefusal::Refused(refusal) => refusal.into(),
        }
    }
}

impl From<StoreRefusal> for crate::Refusal {
    fn from(refusal: StoreRefusal) -> Self {
        String::from(refusal).into()
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct ItemSnapshot {
    pub entry: u32,
    pub stack_count: u32,
    pub durability: u32,
    pub enchant_id: u32,
    pub soulbound: bool,
    pub random_property_id: u32,
    // ITEM_FIELD_ITEM_TEXT_ID; zero except on a Letter Copy.
    pub item_text_id: u32,
    pub dynflags: Option<super::dynflags::DynFlags>,
}

impl ItemSnapshot {
    pub(crate) fn is_empty(&self) -> bool {
        self.entry == 0
    }
}

impl From<&ItemInstance> for ItemSnapshot {
    fn from(item: &ItemInstance) -> Self {
        Self {
            entry: item.entry,
            stack_count: item.stack_count,
            durability: item.durability,
            enchant_id: item.enchant_id,
            soulbound: item.soulbound,
            random_property_id: item.random_property_id,
            item_text_id: item.item_text_id,
            // Read with `dynflags::carried`; an Item row does not hold them.
            dynflags: None,
        }
    }
}

/// Stores `snapshot` whole as the Item `guid` in an empty slot; it tops up no partial stack.
pub(crate) fn store_instance_state(
    ctx: &ReducerContext,
    player_guid: u64,
    tmpl: &ItemTemplate,
    guid: u64,
    snapshot: &ItemSnapshot,
    push: super::ItemPush,
) -> Result<(), StoreRefusal> {
    let slot = free_slot_for(ctx, player_guid, tmpl).ok_or(StoreRefusal::InventoryFull)?;
    super::dynflags::restore(ctx, guid, player_guid, snapshot.dynflags);
    crate::ItemInstance::insert_as(
        ctx,
        ItemInstance {
            guid,
            entry: tmpl.entry,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            owner_guid: player_guid,
            slot,
            // Snapshots can outlive template edits, including a lower stack cap.
            stack_count: snapshot.stack_count.max(1).min(tmpl.max_stack.max(1)),
            durability: snapshot.durability,
            created_at: crate::time::now(ctx),
            enchant_id: snapshot.enchant_id,
            soulbound: snapshot.soulbound || binds_on_grant(tmpl.bonding),
            random_property_id: snapshot.random_property_id,
            bank_position: 0,
            item_text_id: snapshot.item_text_id,
        },
        Some(push),
    );
    Ok(())
}

/// vmangos `Player::CanStoreItem` then `StoreItem` for a Mail's item: it tops up partial stacks
/// before it takes an empty slot.
pub(crate) fn store_snapshot(
    ctx: &ReducerContext,
    player_guid: u64,
    tmpl: &ItemTemplate,
    item_guid: u64,
    snapshot: &ItemSnapshot,
) -> Result<(), StoreRefusal> {
    let store_refusal = |refusal: ActionRefusal| match refusal.kind {
        crate::actor::ActionRefusalKind::DuplicateItem => StoreRefusal::CantCarryMore,
        crate::actor::ActionRefusalKind::InventoryFull => StoreRefusal::InventoryFull,
        _ => StoreRefusal::Refused(String::from(refusal).into()),
    };
    let mut plan = super::exchange::ItemStoragePlan::read(ctx, player_guid);
    // Flags are keyed by Item GUID, so a flagged Item needs its GUID before the plan commits.
    let guid = match (item_guid, snapshot.dynflags) {
        (0, Some(_)) => next_item_guid(ctx)?,
        _ => item_guid,
    };
    let (item, temporary) = match super::DetachedItem::get(ctx, guid) {
        Some(original) => {
            let item = ItemInstance::from(original.item);
            if item.owner_guid != player_guid
                || ItemSnapshot::from(&item)
                    != (ItemSnapshot {
                        dynflags: None,
                        ..*snapshot
                    })
            {
                return Err("Mail attachment does not match the stored Item"
                    .to_string()
                    .into());
            }
            (item, original.temporary_enchantment)
        }
        None => (
            ItemInstance {
                guid,
                entry: tmpl.entry,
                owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
                owner_guid: player_guid,
                slot: 0,
                stack_count: snapshot.stack_count.max(1).min(tmpl.max_stack.max(1)),
                durability: snapshot.durability,
                created_at: crate::time::now(ctx),
                enchant_id: snapshot.enchant_id,
                soulbound: snapshot.soulbound,
                random_property_id: snapshot.random_property_id,
                bank_position: 0,
                item_text_id: snapshot.item_text_id,
            },
            None,
        ),
    };
    let retained = plan.restore(ctx, tmpl, &item).map_err(store_refusal)?;
    if retained {
        super::dynflags::restore(ctx, guid, player_guid, snapshot.dynflags);
    }
    plan.commit(ctx).map_err(store_refusal)?;
    if let Some(paused) = temporary.filter(|_| retained) {
        let restored = ctx
            .db
            .game_item_instance()
            .guid()
            .find(guid)
            .expect("restore kept the Item GUID");
        super::temporary_enchantment::resume(ctx, &restored, &paused);
    }
    Ok(())
}

// Retry identity is item_text_id, so a lost reply cannot duplicate a Letter Copy.
pub(crate) fn grant_letter_item(
    ctx: &ReducerContext,
    player_guid: u64,
    item_entry: u32,
    item_text_id: u32,
) -> Result<(), StoreRefusal> {
    let already_granted = ctx
        .db
        .game_item_instance()
        .by_owner_guid()
        .filter(&player_guid)
        .any(|i| item_text_id != 0 && i.item_text_id == item_text_id)
        || super::buyback::entries(ctx, player_guid)
            .iter()
            .any(|row| item_text_id != 0 && row.item.item_text_id == item_text_id);
    if already_granted {
        return Ok(());
    }
    let _ = crate::helpers::acting_entity_by_guid(ctx, player_guid)
        .ok_or_else(|| lyracore_shared::mail::NOT_IN_WORLD.to_string())?;
    let tmpl = ctx
        .db
        .game_item_template()
        .entry()
        .find(item_entry)
        .ok_or_else(|| format!("mail: no template for letter item {item_entry}"))?;
    let slot = free_slot_for(ctx, player_guid, &tmpl).ok_or(StoreRefusal::InventoryFull)?;
    let guid = next_item_guid(ctx)?;
    // HandleMailCreateTextItem stores the copy without SendNewItem.
    crate::ItemInstance::insert_as(
        ctx,
        ItemInstance {
            guid,
            entry: tmpl.entry,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            owner_guid: player_guid,
            slot,
            stack_count: 1,
            durability: tmpl.max_durability,
            created_at: crate::time::now(ctx),
            enchant_id: 0,
            soulbound: binds_on_grant(tmpl.bonding),
            random_property_id: 0,
            bank_position: 0,
            item_text_id,
        },
        None,
    );
    Ok(())
}

pub(crate) fn item_count(ctx: &ReducerContext, owner_guid: u64, item_entry: u32) -> u32 {
    lyracore_shared::item::carried_quantity(
        item_entry,
        ctx.db
            .game_item_instance()
            .by_owner_guid()
            .filter(&owner_guid)
            .map(|item| (item.slot, item.entry, item.stack_count)),
    )
}

// A caught Refusal must leave every stack unchanged. Stacks offered in a Trade Session give up
// items last; one that does is shrunk or deleted through the write path, which resets both accepts
// and resends the offer.
pub(crate) fn remove_items(
    ctx: &ReducerContext,
    owner_guid: u64,
    item_entry: u32,
    count: u32,
) -> Result<(), String> {
    let instances = ctx.db.game_item_instance();
    let stacks: Vec<ItemInstance> = instances
        .by_owner_guid()
        .filter(&owner_guid)
        .filter(|i| is_carried_slot(i.slot) && i.entry == item_entry)
        .collect();
    remove_from_stacks(ctx, owner_guid, item_entry, count, stacks)
}

// Player::CanUnequipItems checks worn copies before HasItemCount includes
// the bank. A blocked copy is harmless if other carried stacks cover the cost.
pub(crate) fn take_quest_source(
    ctx: &ReducerContext,
    owner: u64,
    entry: u32,
    required: u32,
) -> Result<bool, ItemRefusal> {
    let mut banked = 0u32;
    let mut available = 0u32;
    let mut blocked = None;
    let mut stacks = Vec::new();
    for item in ctx
        .db
        .game_item_instance()
        .by_owner_guid()
        .filter(owner)
        .filter(|item| item.entry == entry)
    {
        if super::is_bank_slot(item.slot) {
            banked = banked.saturating_add(item.stack_count);
        } else if is_carried_slot(item.slot) {
            if !super::is_unequipped_carried_slot(item.slot) {
                if let Err(reason) = super::check_unequip(ctx, &item, false) {
                    blocked = Some(reason);
                    continue;
                }
            }
            available = available.saturating_add(item.stack_count);
            stacks.push(item);
        }
    }
    if available < required {
        if let Some(reason) = blocked {
            return Err(reason);
        }
        if banked.saturating_add(available) < required {
            return Ok(false);
        }
    }
    // Banked copies count toward ownership but only carried ones are spent.
    if available != 0 {
        remove_from_stacks(ctx, owner, entry, available.min(required), stacks)
            .map_err(|_| ItemRefusal::ItemNotFound)?;
    }
    Ok(true)
}

fn remove_from_stacks(
    ctx: &ReducerContext,
    owner_guid: u64,
    item_entry: u32,
    count: u32,
    mut stacks: Vec<ItemInstance>,
) -> Result<(), String> {
    let original_counts: Vec<u32> = stacks.iter().map(|item| item.stack_count).collect();
    let offered = crate::trade::offered_items(ctx, owner_guid);
    super::exchange::consume_item_stacks_sparing(&mut stacks, item_entry, count, |item| {
        offered.contains(&item.guid)
    })
    .map_err(String::from)?;
    for (inst, original_count) in stacks.into_iter().zip(original_counts) {
        if inst.stack_count == original_count {
            continue;
        }
        if inst.stack_count == 0 {
            crate::ItemInstance::delete(ctx, inst.guid);
        } else {
            inst.update(ctx);
        }
    }
    Ok(())
}

// HandleUseItemOpcode validates the client's index, then CastItemUseSpell starts
// with the first on-use spell in template order. Internal callers have no index.
fn use_spell_for(tmpl: &ItemTemplate, spell_index: Option<u8>) -> Option<u32> {
    if let Some(index) = spell_index {
        let (spell, trigger) = *super::equip::spells(tmpl).get(usize::from(index))?;
        if spell == 0 || trigger != 0 {
            return None;
        }
    }
    on_use_spells(tmpl).next()
}

fn on_use_spells(tmpl: &ItemTemplate) -> impl Iterator<Item = u32> {
    super::equip::spells(tmpl)
        .into_iter()
        .filter_map(|(spell, trigger)| (spell != 0 && trigger == 0).then_some(spell))
}

pub(crate) fn use_up_one(ctx: &ReducerContext, item_guid: u64) {
    let Some(mut inst) = ctx.db.game_item_instance().guid().find(item_guid) else {
        return;
    };
    if inst.stack_count > 1 {
        inst.stack_count -= 1;
        inst.update(ctx);
    } else {
        crate::ItemInstance::delete(ctx, inst.guid);
    }
}

// Spell::CheckItems accepts a rejuvenation potion if any direct effect can help.
// Otherwise the last applicable effect determines the reported failure.
pub(crate) fn check_consumable_completion(
    template: &crate::ItemTemplate,
    target: &crate::WorldEntity,
    effects: &[crate::SpellEffect],
) -> Result<(), crate::spell::CastGateRefusal> {
    use crate::spell::{CastGateRefusal, CastRefusalReason};
    if template.class != ITEM_CLASS_CONSUMABLE {
        return Ok(());
    }
    match consumable_refusal(target, effects) {
        Some(ItemUseOutcome::FullHealth(_)) => Err(CastGateRefusal::other(
            CastRefusalReason::FullHealth,
            "target is already at full health",
        )),
        Some(ItemUseOutcome::FullPower(_)) => Err(CastGateRefusal::other(
            CastRefusalReason::FullPower,
            "target is already at full power",
        )),
        _ => Ok(()),
    }
}

fn consumable_refusal(
    target: &crate::WorldEntity,
    effects: &[crate::SpellEffect],
) -> Option<ItemUseOutcome> {
    use crate::spell::{E_ENERGIZE, E_HEAL, T_CASTER_PET};
    let mut failure = None;
    for effect in effects {
        if effect.target == T_CASTER_PET {
            continue;
        }
        match effect.kind {
            E_HEAL if target.health == target.max_health => {
                failure = Some(ItemUseOutcome::FullHealth(effect.spell_id));
            }
            E_HEAL => return None,
            E_ENERGIZE => {
                if target
                    .energized_pool(effect.p0_kind, effect.p0)
                    .is_some_and(|pool| pool.current != pool.max)
                {
                    return None;
                }
                failure = Some(ItemUseOutcome::FullPower(effect.spell_id));
            }
            _ => {}
        }
    }
    failure
}

pub(crate) fn apply_item_use(
    ctx: &ReducerContext,
    player_guid: u64,
    slot: u8,
) -> Result<(), ItemRefusal> {
    apply_item_use_on(ctx, player_guid, slot, None, None, ItemUseTarget::User)?.into_result()
}

/// Native use must commit a new binding, an ended Aura or a later slot's cast even when the first
/// spell is refused.
pub(crate) enum ItemUseOutcome {
    Cast,
    Shapeshifted(u32),
    BadTargets(u32),
    FullHealth(u32),
    FullPower(u32),
    BoundRefusal(ItemRefusal),
}

impl ItemUseOutcome {
    pub(crate) fn into_result(self) -> Result<(), ItemRefusal> {
        match self {
            Self::Cast => Ok(()),
            Self::BoundRefusal(reason) => Err(reason),
            Self::BadTargets(spell) => Err(ItemRefusal::CastRefused {
                spell,
                reason: crate::spell::CastRefusalReason::BadTargets.failure_code(),
            }),
            Self::FullHealth(_) | Self::FullPower(_) => Err(ItemRefusal::ItemNotUsable),
            Self::Shapeshifted(_) => Err(ItemRefusal::NotRightNow),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ItemUseTarget {
    User,
    Ground(f32, f32, f32),
    Unit(u64),
    /// Another of the user's items, such as a weapon for a poison.
    Item(u64),
    Trade(u64),
    GameObject(u64),
}

impl ItemUseTarget {
    fn destination(self, effects: &[crate::SpellEffect]) -> Option<(f32, f32, f32)> {
        let Self::Ground(x, y, z) = self else {
            return None;
        };
        // Areas anchored at the caster or a fixed location must not follow a client point.
        let aimed = crate::spell::cast::resolve::requires_ground_point(effects)
            || effects
                .iter()
                .any(|e| e.target == crate::spell::T_GROUND_AREA);
        (aimed && [x, y, z].into_iter().all(f32::is_finite)).then_some((x, y, z))
    }

    fn request(
        self,
        player: &crate::WorldEntity,
        item: &ItemInstance,
        spell: &crate::spell::LoadedSpell,
        extras: Option<crate::native::spell::CastExtras>,
    ) -> crate::spell::CastRequest {
        let id = spell.header.spell_id;
        let mut request =
            crate::spell::CastRequest::new(player.guid, id, player.level as u8, player.guid);
        request.cast_item = Some(item.guid);
        match self {
            Self::Unit(guid) => {
                request.target_guid = guid;
                request.explicit_self = guid == player.guid;
            }
            Self::Item(guid) => request.item_target = Some(guid),
            // Object spells use the non-unit slot for their gameobject.
            Self::GameObject(guid)
                if id == crate::instance::molten_core::DOUSE
                    || crate::encounter::dungeons::blackrock_spire::rookery::freezes_egg(id)
                    || super::lockpicking::instance_lock(id, item.entry).is_some()
                    || super::lockpicking::targets_object_lock(&spell.effects)
                    || crate::spell::cast::resolve::targets_object(&spell.effects) =>
            {
                request.item_target = Some(guid);
            }
            Self::Ground(..) => request.dest = self.destination(&spell.effects),
            Self::User | Self::GameObject(_) => {}
            Self::Trade(_) => unreachable!("trade spells wait for both accepts"),
        }
        // EffectTransmitted uses the destination even with an implicit self target.
        // A unit or item may also be present in the same target block.
        if spell
            .effects
            .iter()
            .any(|e| e.kind == lyracore_shared::spell::taxonomy::E_SUMMON_OBJECT)
        {
            if let Some(point) = extras.as_ref().and_then(|x| x.destination.as_ref()) {
                request.dest = Some((point.x, point.y, point.z));
            }
        }
        request.extras = extras;
        request
    }
}

fn required_target_matches(
    mut requirements: impl Iterator<Item = super::tables::ItemRequiredTarget>,
    target: impl FnOnce() -> Option<crate::WorldEntity>,
) -> bool {
    let Some(first) = requirements.next() else {
        return true;
    };
    let Some(unit) = target().filter(|unit| !unit.is_player()) else {
        return false;
    };
    std::iter::once(first)
        .chain(requirements)
        .any(|row| row.creature_entry == unit.entry && row.dead == unit.dead)
}

pub(crate) fn apply_item_use_on(
    ctx: &ReducerContext,
    player_guid: u64,
    slot: impl Into<ItemSlot>,
    spell_index: Option<u8>,
    mask: Option<(u32, Option<crate::native::spell::CastExtras>)>,
    target: ItemUseTarget,
) -> Result<ItemUseOutcome, ItemRefusal> {
    let entities = ctx.db.game_world_entity();
    let player = entities
        .guid()
        .find(player_guid)
        .ok_or_else(|| refuse(ItemRefusal::Internal, "user not in world"))?;
    let slot = slot.into();
    let mut inst = item_in_slot(ctx, player_guid, slot).ok_or_else(|| {
        refuse(
            ItemRefusal::ItemNotFound,
            format!("no item in slot {slot:?}"),
        )
    })?;
    let tmpl = ctx
        .db
        .game_item_template()
        .entry()
        .find(inst.entry)
        .ok_or_else(|| {
            refuse(
                ItemRefusal::ItemNotFound,
                format!("no template for item entry {}", inst.entry),
            )
        })?;
    let spell_id = use_spell_for(&tmpl, spell_index).ok_or(ItemRefusal::ItemNotFound)?;
    if tmpl.inventory_type != 0 && !is_equipment_slot(inst.slot) {
        return Err(ItemRefusal::ItemNotFound);
    }
    super::inventory::check_can_use(ctx, &player, &tmpl)?;
    if crate::trade::item_is_offered(ctx, player_guid, inst.guid) {
        return Err(ItemRefusal::ItemNotFound);
    }
    if player.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0
        && super::equip::spells(&tmpl).into_iter().any(|(spell, _)| {
            ctx.db
                .game_spell()
                .spell_id()
                .find(spell)
                .is_some_and(|spell| spell.non_combat())
        })
    {
        return Err(refuse(
            ItemRefusal::NotInCombat,
            format!("item {} cannot be used in combat", inst.entry),
        ));
    }
    let binds = !inst.soulbound
        && (tmpl.bonding == super::rules::bonding::BIND_ON_USE || binds_on_grant(tmpl.bonding));
    if binds {
        inst.soulbound = true;
        inst = inst.update(ctx);
    }
    // HandleUseItemOpcode binds first, then checks the explicit unit before shapeshift
    // restrictions or any spell (including secondary slots) can run.
    use super::tables::game_item_required_target;
    let requested = || {
        spell_index
            .map(|index| super::equip::spells(&tmpl)[usize::from(index)].0)
            .unwrap_or(spell_id)
    };
    if !required_target_matches(
        ctx.db
            .game_item_required_target()
            .by_item()
            .filter(inst.entry),
        || match target {
            ItemUseTarget::Unit(guid) => entities.guid().find(guid).filter(|unit| {
                crate::helpers::in_same_partition(unit, player.map_id, player.instance_id)
            }),
            _ => None,
        },
    ) {
        return Ok(ItemUseOutcome::BadTargets(requested()));
    }
    if !is_equipment_slot(inst.slot)
        && crate::form::active_form(ctx, player_guid).is_some_and(|form| form.acts_as_shapeshifted)
    {
        return Ok(ItemUseOutcome::Shapeshifted(requested()));
    }
    match cast_item_spells(ctx, &player, &inst, &tmpl, target, mask) {
        Ok(outcome) => Ok(outcome),
        Err((reason, committed)) if binds || committed => Ok(ItemUseOutcome::BoundRefusal(reason)),
        Err((reason, _)) => Err(reason),
    }
}

const ITEM_CLASS_CONSUMABLE: u8 = 0;

fn cast_item_spells(
    ctx: &ReducerContext,
    player: &crate::WorldEntity,
    inst: &ItemInstance,
    tmpl: &ItemTemplate,
    target: ItemUseTarget,
    mask: Option<(u32, Option<crate::native::spell::CastExtras>)>,
) -> Result<ItemUseOutcome, (ItemRefusal, bool)> {
    let mut spells = on_use_spells(tmpl);
    // CastItemUseSpell skips unknown spell entries without counting them as casts.
    let first = spells
        .find_map(|id| crate::spell::LoadedSpell::load(ctx, id).ok())
        .ok_or((ItemRefusal::NotRightNow, false))?;
    // Each slot is its own Spell in vmangos: a refused first cast does not stop the later slots.
    // The flag says the refusal must still commit what the use already did.
    let mut committed = crate::spell::break_auras_on_item_use(ctx, player.guid, &first.header);
    let first_cast = cast_first_item_spell(ctx, player, inst, tmpl, target, &first, mask.clone());
    if matches!(target, ItemUseTarget::Trade(_)) {
        // The trade stores one spell. Do not trigger secondary effects before payment.
        return first_cast.map_err(|reason| (reason, committed));
    }
    for id in spells {
        let Ok(spell) = crate::spell::LoadedSpell::load(ctx, id) else {
            continue;
        };
        committed |= crate::spell::break_auras_on_item_use(ctx, player.guid, &spell.header);
        let request = target.request(
            player,
            inst,
            &spell,
            mask.as_ref().and_then(|(_, extras)| extras.clone()),
        );
        if tmpl.class == ITEM_CLASS_CONSUMABLE {
            let unit = ctx.db.game_world_entity().guid().find(request.target_guid);
            if unit
                .as_ref()
                .and_then(|target| consumable_refusal(target, &spell.effects))
                .is_some()
            {
                continue;
            }
        }
        match spell.trigger_item_use(ctx, &request, inst.entry) {
            Ok(()) => committed = true,
            Err(reason) => {
                spacetimedb::log::debug!("item {} trigger {id} refused: {reason}", inst.entry);
            }
        }
    }
    first_cast.map_err(|reason| (reason, committed))
}

fn cast_first_item_spell(
    ctx: &ReducerContext,
    player: &crate::WorldEntity,
    inst: &ItemInstance,
    tmpl: &ItemTemplate,
    target: ItemUseTarget,
    first: &crate::spell::LoadedSpell,
    mask: Option<(u32, Option<crate::native::spell::CastExtras>)>,
) -> Result<ItemUseOutcome, ItemRefusal> {
    let player_guid = player.guid;
    let spell_id = first.header.spell_id;
    // Player::CastItemUseSpell triggers only subsequent slots.
    crate::spell::cast::rules::prepare(ctx, player, &first.header).map_err(|error| {
        ItemRefusal::CastRefused {
            spell: spell_id,
            reason: error.reason.failure_code(),
        }
    })?;
    let category = super::equip::use_category(tmpl, spell_id);
    if first.header.attributes & crate::spell::SPELL_ATTR_PASSIVE == 0
        && first.header.cast_flags & lyracore_shared::spell::taxonomy::CAST_FLAG_RANGED_AUTO_REPEAT
            == 0
        && !super::equip::spell_ready(ctx, player_guid, spell_id, category)
    {
        return Err(ItemRefusal::SpellCooldown(spell_id));
    }
    if crate::battleground::match_ended(ctx, player_guid) {
        return Err(ItemRefusal::CastRefused {
            spell: spell_id,
            reason: crate::spell::CastRefusalReason::Unreported.failure_code(),
        });
    }
    if mask
        .as_ref()
        .is_some_and(|(m, _)| !crate::spell::cast::rules::valid_mask(&first.header, *m))
    {
        return Ok(ItemUseOutcome::BadTargets(spell_id));
    }
    if matches!(target, ItemUseTarget::Item(guid) if guid == inst.guid) {
        return Err(refuse(
            ItemRefusal::NotRightNow,
            format!("item {} cannot target itself", inst.guid),
        ));
    }
    if let ItemUseTarget::Trade(slot) = target {
        crate::trade::offer_spell(ctx, player, spell_id, slot, Some(inst.guid)).map_err(
            |error| ItemRefusal::CastRefused {
                spell: spell_id,
                reason: error.reason.failure_code(),
            },
        )?;
        return Ok(ItemUseOutcome::Cast);
    }
    let mut request = target.request(player, inst, first, mask.and_then(|(_, extras)| extras));
    if tmpl.class == ITEM_CLASS_CONSUMABLE {
        // CheckItems checks every limited slot before considering a full target.
        if !super::charges_remain(tmpl, super::spent_charges(ctx, inst.guid)) {
            return Err(ItemRefusal::NoChargesRemain(spell_id));
        }
        let failure = if request.target_guid == player_guid {
            consumable_refusal(player, &first.effects)
        } else {
            ctx.db
                .game_world_entity()
                .guid()
                .find(request.target_guid)
                .filter(|unit| {
                    crate::helpers::in_same_partition(unit, player.map_id, player.instance_id)
                })
                .and_then(|unit| consumable_refusal(&unit, &first.effects))
        };
        if let Some(failure) = failure {
            return Ok(failure);
        }
    }
    request.cooldown_category = Some(category);
    crate::spell::begin_loaded_cast(
        ctx,
        &request,
        first,
        crate::spell::CreatureSpellCasterAdmission::Living,
    )
    .map_err(|detail| {
        use crate::spell::CastRefusalReason as R;
        let cast_result = ItemRefusal::CastRefused {
            spell: spell_id,
            reason: detail.reason.failure_code(),
        };
        let refusal = match detail.reason {
            R::NoChargesRemain => ItemRefusal::NoChargesRemain(spell_id),
            // The client reports these failures against the spell on the item.
            R::ItemNotReady
            | R::Immune
            | R::PlayTime
            | R::NotTrading
            | R::CantCastOnTapped
            | R::OnlyBattlegrounds
            | R::NotOnTaxi
            | R::Rooted
            | R::NoPath
            | R::TargetIsPlayer
            | R::RequiresSpellFocus
            | R::CannotDisenchant
            | R::DamageImmune
            | R::ChestInUse
            | R::AuraBounced
            | R::EquippedItem
            | R::EquippedItemClass
            | R::EquippedItemClassMainhand
            | R::EquippedItemClassOffhand
            | R::MainhandEmpty
            | R::EnchantError
            | R::TargetFriendly
            | R::Confused
            | R::Fleeing
            | R::Silenced
            | R::AlreadyOpen
            | R::LowCastLevel
            | R::MountIndoors
            | R::NoMountsAllowed
            | R::RequiresArea
            | R::NothingToDispel
            | R::TryAgain => cast_result,
            R::BadTargets if request.item_target.is_some() => cast_result,
            _ => detail.item_refusal.unwrap_or(ItemRefusal::NotRightNow),
        };
        refuse(refusal, detail)
    })?;
    Ok(ItemUseOutcome::Cast)
}

pub(crate) fn resistance_items(
    ctx: &ReducerContext,
    owner_guid: u64,
) -> Vec<crate::modifiers::ResistanceItem> {
    super::equipped::resistance_items(ctx, owner_guid)
        .unwrap_or_else(|| fresh_resistance_items(ctx, owner_guid))
}

pub(super) fn fresh_resistance_items(
    ctx: &ReducerContext,
    owner_guid: u64,
) -> Vec<crate::modifiers::ResistanceItem> {
    use crate::game_item_random_property;
    super::equipped_items(ctx, owner_guid)
        .filter_map(|item| {
            let tmpl = ctx.db.game_item_template().entry().find(item.entry)?;
            let property = (item.random_property_id != 0)
                .then(|| {
                    ctx.db
                        .game_item_random_property()
                        .property_id()
                        .find(item.random_property_id)
                })
                .flatten()
                .map_or([0; 3], |p| [p.enchant_id_1, p.enchant_id_2, p.enchant_id_3]);
            Some(crate::modifiers::ResistanceItem::new(
                (item.slot, tmpl.max_durability, item.durability),
                resistance_template(&tmpl),
                item.enchant_id,
                property,
                |id, kind| super::enchant_stat(ctx, id, kind),
            ))
        })
        .collect()
}

pub(super) fn resistance_template(tmpl: &ItemTemplate) -> [i32; 7] {
    [
        EquipStat::Armor,
        EquipStat::HolyResistance,
        EquipStat::FireResistance,
        EquipStat::NatureResistance,
        EquipStat::FrostResistance,
        EquipStat::ShadowResistance,
        EquipStat::ArcaneResistance,
    ]
    .map(|which| template_stat(tmpl, which))
}

pub(super) fn item_stat_bonus_for_school(
    ctx: &ReducerContext,
    item: &ItemInstance,
    tmpl: &ItemTemplate,
    which: EquipStat,
    school_mask: u32,
) -> i32 {
    let temporary = super::temporary_enchant_id(ctx, item.guid);
    let (enchant, property) = if school_mask == u32::MAX {
        (
            super::enchant_stat(ctx, item.enchant_id, which.kind())
                .saturating_add(super::enchant_stat(ctx, temporary, which.kind())),
            super::property_stat(ctx, item.random_property_id, which.kind()),
        )
    } else {
        (
            super::enchant_stat_for_school(ctx, item.enchant_id, which.kind(), school_mask)
                .saturating_add(super::enchant_stat_for_school(
                    ctx,
                    temporary,
                    which.kind(),
                    school_mask,
                )),
            super::property_stat_for_school(
                ctx,
                item.random_property_id,
                which.kind(),
                school_mask,
            ),
        )
    };
    lyracore_shared::item_property::item_stat(template_stat(tmpl, which), enchant, property)
}

fn equipped_stat_bonus_for_school(
    ctx: &ReducerContext,
    owner_guid: u64,
    which: EquipStat,
    school_mask: u32,
) -> i32 {
    super::equipped::stat(ctx, owner_guid, which, school_mask)
        .unwrap_or_else(|| fresh_equipped_stat_bonus(ctx, owner_guid, which, school_mask))
}

pub(super) fn fresh_equipped_stat_bonus(
    ctx: &ReducerContext,
    owner_guid: u64,
    which: EquipStat,
    school_mask: u32,
) -> i32 {
    let templates = ctx.db.game_item_template();
    lyracore_shared::item_property::equipped_stat(
        super::equipped_items(ctx, owner_guid).filter_map(|item| {
            let tmpl = templates.entry().find(item.entry)?;
            if !lyracore_shared::item::grants_equipped_stats(
                item.slot,
                tmpl.max_durability,
                item.durability,
            ) {
                return None;
            }
            Some((
                item.slot,
                tmpl.max_durability,
                item.durability,
                item_stat_bonus_for_school(ctx, &item, &tmpl, which, school_mask),
            ))
        }),
    )
}

pub(crate) fn equipped_stat_bonus(ctx: &ReducerContext, owner_guid: u64, which: EquipStat) -> i32 {
    equipped_stat_bonus_for_school(ctx, owner_guid, which, u32::MAX)
}

pub(crate) fn equipped_school_stat_bonus(
    ctx: &ReducerContext,
    owner_guid: u64,
    which: EquipStat,
    school_mask: u8,
) -> i32 {
    equipped_stat_bonus_for_school(ctx, owner_guid, which, u32::from(school_mask))
}

const DEATH_DURABILITY_LOSS_PERCENT: u32 = 10;
const SPIRIT_HEALER_DURABILITY_LOSS_PERCENT: u32 = 25;

fn durability_loss(max_durability: u32, durability: u32, percent: u32) -> u32 {
    if max_durability == 0 || durability == 0 {
        return durability;
    }
    let loss = (max_durability * percent / 100).max(1);
    durability.saturating_sub(loss)
}

pub(crate) fn apply_death_durability_loss(ctx: &ReducerContext, player_guid: u64) -> bool {
    lose_durability(
        ctx,
        player_guid,
        [0..=equip_slot::END],
        DEATH_DURABILITY_LOSS_PERCENT,
    )
}

pub(crate) fn apply_spirit_healer_durability_loss(ctx: &ReducerContext, player_guid: u64) {
    lose_durability(
        ctx,
        player_guid,
        lyracore_shared::item::CARRIED_SLOTS,
        SPIRIT_HEALER_DURABILITY_LOSS_PERCENT,
    );
}

// Spell::EffectDurabilityDamage logs a valid occupied slot even if no points changed.
pub(crate) fn damage_durability(
    ctx: &ReducerContext,
    owner: u64,
    slot: i32,
    points: i32,
) -> Option<u32> {
    let mut items = Vec::new();
    let entry = if slot < 0 {
        items.extend(super::equipped_items(ctx, owner));
        if slot < -1 {
            items.extend(super::items_in_slots(ctx, owner, 23..=38));
            for range in (19..=22).flat_map(lyracore_shared::item::bag_content_runs) {
                items.extend(super::items_in_slots(ctx, owner, range));
            }
        }
        u32::MAX
    } else {
        let item = item_in_slot(ctx, owner, u8::try_from(slot).ok().filter(|&s| s < 23)?)?;
        let entry = item.entry;
        items.push(item);
        entry
    };
    for mut item in items {
        let Some(template) = ctx.db.game_item_template().entry().find(item.entry) else {
            continue;
        };
        let after = durability_after_points(item.durability, template.max_durability, points);
        if after != item.durability {
            item.durability = after;
            item.update(ctx);
        }
    }
    Some(entry)
}

fn durability_after_points(current: u32, max: u32, points: i32) -> u32 {
    (i64::from(current) - i64::from(points)).clamp(0, i64::from(max)) as u32
}

fn lose_durability(
    ctx: &ReducerContext,
    owner_guid: u64,
    slots: impl IntoIterator<Item = std::ops::RangeInclusive<u8>>,
    percent: u32,
) -> bool {
    let templates = ctx.db.game_item_template();
    let items: Vec<_> = slots
        .into_iter()
        .flat_map(|slots| super::items_in_slots(ctx, owner_guid, slots))
        .collect();
    let mut any_lost = false;
    for mut inst in items {
        if let Some(tmpl) = templates.entry().find(inst.entry) {
            let new_durability = durability_loss(tmpl.max_durability, inst.durability, percent);
            if new_durability != inst.durability {
                inst.durability = new_durability;
                inst.update(ctx);
                any_lost = true;
            }
        }
    }
    any_lost
}

#[cfg(test)]
mod tests {
    use super::{durability_loss, profile_item_target_admitted, use_spell_for};

    #[test]
    fn rage_potion_and_thistle_tea_check_the_named_pool_instead_of_mana() {
        use super::{consumable_refusal, ItemUseOutcome};
        use lyracore_shared::packing::{power_type, unit_bytes_0};
        for (spell, class, power, max) in [
            (6612, 1, power_type::RAGE, 1000),
            (9512, 4, power_type::ENERGY, 100),
        ] {
            let mut user = crate::WorldEntity::blank(1, 0, 0, [0.; 4]);
            user.unit_bytes_0 = unit_bytes_0(1, class, 0, power);
            user.max_power = max;
            user.power = max - 1;
            let mut effect = crate::SpellEffect::blank(spell, 0);
            effect.kind = crate::spell::E_ENERGIZE;
            effect.p0_kind = crate::spell::P_POWER_TYPE;
            effect.p0 = i32::from(power);
            let check =
                |unit: &crate::WorldEntity| consumable_refusal(unit, std::slice::from_ref(&effect));
            assert!(check(&user).is_none());
            user.power = max;
            assert!(matches!(check(&user), Some(ItemUseOutcome::FullPower(id)) if id == spell));
            user.power = 0;
            effect.p0 = 0;
            assert!(matches!(
                consumable_refusal(&user, &[effect]),
                Some(ItemUseOutcome::FullPower(_))
            ));
        }
    }

    #[test]
    fn rejuvenation_accepts_either_deficit_and_skips_pet_and_periodic_effects() {
        use super::{consumable_refusal, ItemUseOutcome};
        let mut user = crate::WorldEntity::blank(1, 0, 0, [0.; 4]);
        user.max_health = 100;
        user.max_power = 100;
        user.health = 100;
        user.power = 100;
        let mut effects = [
            crate::SpellEffect::blank(2370, 0),
            crate::SpellEffect::blank(2370, 1),
        ];
        effects[0].kind = crate::spell::E_ENERGIZE;
        effects[1].kind = crate::spell::E_HEAL;
        assert!(matches!(
            consumable_refusal(&user, &effects),
            Some(ItemUseOutcome::FullHealth(2370))
        ));
        user.power = 99;
        assert!(consumable_refusal(&user, &effects).is_none());
        user.power = 100;
        user.health = 99;
        assert!(consumable_refusal(&user, &effects).is_none());
        effects[1].target = crate::spell::T_CASTER_PET;
        assert!(matches!(
            consumable_refusal(&user, &effects),
            Some(ItemUseOutcome::FullPower(2370))
        ));
        effects[0].kind = crate::spell::A_PERIODIC_ENERGIZE;
        assert!(consumable_refusal(&user, &effects).is_none());
    }

    #[test]
    fn required_targets_match_creature_entry_and_life_state_before_casting() {
        use super::required_target_matches;
        let targets = || {
            [(100, false), (200, true)]
                .into_iter()
                .map(
                    |(creature_entry, dead)| crate::items::tables::ItemRequiredTarget {
                        id: 1,
                        item_entry: 2,
                        creature_entry,
                        dead,
                    },
                )
        };
        let accepts = |entry, dead, player| {
            required_target_matches(targets(), || {
                let mut unit = crate::WorldEntity::blank(1, 0, 0, [0.; 4]);
                unit.entry = entry;
                unit.dead = dead;
                unit.type_mask = if player {
                    lyracore_shared::constants::type_mask::PLAYER
                } else {
                    0
                };
                Some(unit)
            })
        };
        assert!(required_target_matches(std::iter::empty(), || panic!()));
        assert!(!required_target_matches(targets(), || None));
        assert!(accepts(100, false, false));
        assert!(accepts(200, true, false));
        assert!(!accepts(100, true, false));
        assert!(!accepts(200, false, false));
        assert!(!accepts(300, false, false));
        assert!(!accepts(100, false, true));
    }

    #[test]
    fn an_item_supplies_only_a_finite_point_to_a_dummy_spell() {
        use super::ItemUseTarget::{Ground, User};
        let mut summon = crate::SpellEffect::blank(4071, 0);
        summon.kind = lyracore_shared::spell::taxonomy::E_SUMMON_GUARDIANS;
        let effects = std::slice::from_ref(&summon);
        let ground = Ground(10., -3., 0.);
        assert_eq!(ground.destination(effects), Some((10., -3., 0.)));
        assert_eq!(Ground(f32::NAN, 1., 1.).destination(effects), None);
        assert_eq!(User.destination(effects), None);
        summon.spell_id = 5200;
        assert_eq!(ground.destination(&[summon]), None);
    }

    #[test]
    fn a_client_point_cannot_redirect_an_area_anchored_at_the_user() {
        let mut area = crate::SpellEffect::blank(1, 0);
        area.target = crate::spell::T_GROUND_AREA_AT_CASTER;
        assert_eq!(
            super::ItemUseTarget::Ground(1., 2., 3.).destination(&[area]),
            None
        );
    }

    #[test]
    fn profile_item_target_refuses_zero_and_over_limit_counts() {
        for target in [0, 201] {
            assert_eq!(
                profile_item_target_admitted(target).unwrap_err().kind,
                crate::actor::ActionRefusalKind::ProfileLimit
            );
        }
        assert!(profile_item_target_admitted(1).is_ok());
        assert!(profile_item_target_admitted(200).is_ok());
    }

    #[test]
    fn use_spell_for_reads_spellid_1_gated_on_the_on_use_trigger() {
        let mut tmpl = crate::ItemTemplate::blank(1, "x");
        tmpl.spellid_1 = 50110;
        tmpl.spelltrigger_1 = 0;
        assert_eq!(use_spell_for(&tmpl, None), Some(50110));

        tmpl.spellid_1 = 0;
        assert_eq!(use_spell_for(&tmpl, None), None);

        tmpl.spellid_1 = 50110;
        tmpl.spelltrigger_1 = 1;
        assert_eq!(use_spell_for(&tmpl, None), None);
    }

    #[test]
    fn the_requested_slot_must_be_usable_but_template_order_decides_the_first_spell() {
        let mut tmpl = crate::ItemTemplate::blank(1, "x");
        tmpl.spellid_1 = 50110;
        tmpl.spellid_2 = 50111;
        tmpl.spelltrigger_2 = 1;
        tmpl.spellid_5 = 50112;
        for index in [1, 2, 5, u8::MAX] {
            assert_eq!(use_spell_for(&tmpl, Some(index)), None);
        }
        assert_eq!(use_spell_for(&tmpl, Some(4)), Some(50110));
        tmpl.spellid_1 = 0;
        assert_eq!(use_spell_for(&tmpl, Some(4)), Some(50112));
        assert_eq!(use_spell_for(&tmpl, None), Some(50112));
    }

    #[test]
    fn durability_damage_uses_signed_points_and_clamps_at_both_ends() {
        use super::durability_after_points;
        assert_eq!(durability_after_points(40, 100, 7), 33);
        assert_eq!(durability_after_points(40, 100, 80), 0);
        assert_eq!(durability_after_points(40, 100, -12), 52);
        assert_eq!(durability_after_points(40, 100, i32::MIN), 100);
        assert_eq!(durability_after_points(0, 0, -1), 0);
    }

    #[test]
    fn durability_loss_is_a_percent_of_max_floored_at_one_and_saturating() {
        assert_eq!(durability_loss(100, 100, 10), 90);
        assert_eq!(durability_loss(10, 10, 10), 9);
        assert_eq!(durability_loss(5, 5, 10), 4);
        assert_eq!(durability_loss(100, 5, 10), 0);
        assert_eq!(durability_loss(100, 0, 10), 0);
        assert_eq!(durability_loss(0, 50, 10), 50);
        assert_eq!(durability_loss(100, 100, 25), 75);
        assert_eq!(durability_loss(3, 3, 25), 2);
    }
}
