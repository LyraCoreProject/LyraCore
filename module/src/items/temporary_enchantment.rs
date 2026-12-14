use spacetimedb::{
    reducer, table, ReducerContext, ScheduleAt, SpacetimeType, Table, TimeDuration, Timestamp,
};

use crate::{game_item_instance, game_world_entity, ItemInstance};

// vmangos spell_enchant_charges: the charges a temporary enchantment spell puts on its item.
#[table(accessor = game_spell_enchant_charges)]
pub struct SpellEnchantCharges {
    #[primary_key]
    pub spell_id: u32,
    pub charges: u32,
}

// The schedule fires at `expires_at` and removes the enchantment.
#[table(accessor = game_temporary_enchantment, scheduled(expire_temporary_enchantment))]
pub struct TemporaryEnchantment {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub item_guid: u64,
    pub enchant_id: u32,
    pub expires_at: Timestamp,
    // Zero means no charge limit.
    pub charges: u32,
    // vmangos d9173eca Item::SetEnchantment stores the duration word. Player::UpdateEnchantTime
    // counts down a separate timer until removal, leaving the item field unchanged.
    #[default(0u32)]
    pub duration_ms: u32,
}

fn milliseconds(micros: i64) -> u32 {
    (micros / 1000).clamp(0, i64::from(u32::MAX)) as u32
}

impl TemporaryEnchantment {
    pub(crate) fn remaining_ms(&self, now: Timestamp) -> u32 {
        milliseconds(
            self.expires_at
                .to_micros_since_unix_epoch()
                .saturating_sub(now.to_micros_since_unix_epoch()),
        )
    }
}

crate::outside_table_catalog!(game_spell_enchant_charges, game_temporary_enchantment);

pub(crate) fn temporary_enchantment(
    ctx: &ReducerContext,
    item_guid: u64,
) -> Option<TemporaryEnchantment> {
    ctx.db
        .game_temporary_enchantment()
        .item_guid()
        .find(item_guid)
}

pub(crate) fn temporary_enchant_id(ctx: &ReducerContext, item_guid: u64) -> u32 {
    temporary_enchantment(ctx, item_guid).map_or(0, |row| row.enchant_id)
}

#[derive(SpacetimeType, Clone, Debug)]
pub struct PausedEnchantment {
    pub enchant_id: u32,
    pub remaining_micros: i64,
    pub charges: u32,
}

pub(crate) fn pause(ctx: &ReducerContext, item_guid: u64) -> Option<PausedEnchantment> {
    let row = temporary_enchantment(ctx, item_guid)?;
    forget_item(ctx, item_guid);
    if let Some(item) = ctx.db.game_item_instance().guid().find(item_guid) {
        super::properties::temporary_defense_changed(ctx, &item, row.enchant_id, 0);
    }
    Some(PausedEnchantment {
        enchant_id: row.enchant_id,
        remaining_micros: row
            .expires_at
            .to_micros_since_unix_epoch()
            .saturating_sub(crate::time::now(ctx).to_micros_since_unix_epoch())
            .max(0),
        charges: row.charges,
    })
}

pub(crate) fn resume(ctx: &ReducerContext, item: &ItemInstance, paused: &PausedEnchantment) {
    let expires_at = crate::time::now(ctx)
        .checked_add(TimeDuration::from_micros(paused.remaining_micros))
        .unwrap_or(crate::time::now(ctx));
    ctx.db
        .game_temporary_enchantment()
        .insert(TemporaryEnchantment {
            scheduled_id: 0,
            scheduled_at: crate::time::schedule_time(ctx, expires_at),
            item_guid: item.guid,
            enchant_id: paused.enchant_id,
            expires_at,
            charges: paused.charges,
            duration_ms: milliseconds(paused.remaining_micros),
        });
    super::equipped::forget(item.owner_guid);
    super::properties::temporary_defense_changed(ctx, item, 0, paused.enchant_id);
    changed(ctx, item);
}

// Follows vmangos Spell::EffectEnchantItemTmp: the new enchantment replaces the old one.
pub(crate) fn enchant_item_temporarily(
    ctx: &ReducerContext,
    item: &ItemInstance,
    spell_id: u32,
    enchant_id: u32,
    duration_ms: u32,
) {
    enchant_from(
        ctx,
        item.owner_guid,
        item,
        spell_id,
        enchant_id,
        duration_ms,
    );
}

pub(crate) fn enchant_from(
    ctx: &ReducerContext,
    caster: u64,
    item: &ItemInstance,
    spell_id: u32,
    enchant_id: u32,
    duration_ms: u32,
) {
    let charges = ctx
        .db
        .game_spell_enchant_charges()
        .spell_id()
        .find(spell_id)
        .map_or(0, |row| row.charges);
    let expires_at = crate::time::now(ctx)
        .checked_add(TimeDuration::from_micros(i64::from(duration_ms) * 1000))
        .unwrap_or(crate::time::now(ctx));
    let enchantments = ctx.db.game_temporary_enchantment();
    let previous = enchantments.item_guid().find(item.guid);
    // Item::SetEnchantment leaves identical applications alone.
    if previous.as_ref().is_some_and(|old| {
        old.enchant_id == enchant_id && old.expires_at == expires_at && old.charges == charges
    }) {
        return;
    }
    crate::native::inventory::enchantment_log(
        ctx,
        caster,
        item,
        previous.as_ref().map_or(0, |old| old.enchant_id),
        enchant_id,
    );
    enchantments.item_guid().delete(item.guid);
    enchantments.insert(TemporaryEnchantment {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, expires_at),
        item_guid: item.guid,
        enchant_id,
        expires_at,
        duration_ms,
        charges,
    });
    super::equipped::forget(item.owner_guid);
    super::properties::temporary_defense_changed(
        ctx,
        item,
        previous.map_or(0, |old| old.enchant_id),
        enchant_id,
    );
    changed(ctx, item);
}

// vmangos Player::CastItemCombatSpell spends a charge per proc and clears the slot on the last.
pub(crate) fn spend_charge(ctx: &ReducerContext, item_guid: u64) {
    let Some(mut row) = temporary_enchantment(ctx, item_guid) else {
        return;
    };
    let expired = (row.charges == 1).then_some(row.enchant_id);
    match row.charges {
        0 => return,
        1 => {
            ctx.db
                .game_temporary_enchantment()
                .item_guid()
                .delete(item_guid);
            forget_owner(ctx, item_guid);
        }
        _ => {
            row.charges -= 1;
            spend_one_of_several(ctx, row);
        }
    }
    if let Some(item) = ctx.db.game_item_instance().guid().find(item_guid) {
        if let Some(old) = expired {
            super::properties::temporary_defense_changed(ctx, &item, old, 0);
        }
        changed(ctx, &item);
    }
}

// The equipped summary reads a temporary enchantment's id, not its charges.
fn spend_one_of_several(ctx: &ReducerContext, row: TemporaryEnchantment) {
    ctx.db
        .game_temporary_enchantment()
        .scheduled_id()
        .update(row);
}

pub(crate) fn forget_item(ctx: &ReducerContext, item_guid: u64) {
    ctx.db
        .game_temporary_enchantment()
        .item_guid()
        .delete(item_guid);
    forget_owner(ctx, item_guid);
}

// An Item row already gone dropped its owner's summary when it was deleted or sold.
fn forget_owner(ctx: &ReducerContext, item_guid: u64) {
    if let Some(item) = ctx.db.game_item_instance().guid().find(item_guid) {
        super::equipped::forget(item.owner_guid);
    }
}

// vmangos Player::UpdateEnchantTime counts only online time, so an enchantment whose owner is
// offline waits, parked this long, for the owner's next login. A park that runs out while the owner
// is still away parks again. SpacetimeDB refuses a schedule more than about 2.18 years away.
const OFFLINE_PARK_MICROS: i64 = 365 * 24 * 3600 * 1_000_000;

fn owner_is_offline(ctx: &ReducerContext, item_guid: u64) -> bool {
    ctx.db
        .game_item_instance()
        .guid()
        .find(item_guid)
        .is_some_and(|item| {
            ctx.db
                .game_world_entity()
                .guid()
                .find(item.owner_guid)
                .is_none()
        })
}

/// A login restarts the clock of each temporary enchantment on the Character's items with the
/// time it had left at logout. An enchantment is only parked while its owner is offline, never
/// dropped, so the time that passed offline is not spent.
pub(crate) fn resume_after_offline(ctx: &ReducerContext, owner: u64, last_logout_micros: u64) {
    if last_logout_micros == 0 {
        return;
    }
    let now = crate::time::now(ctx);
    let logout = i64::try_from(last_logout_micros).unwrap_or(i64::MAX);
    let enchantments = ctx.db.game_temporary_enchantment();
    for item in ctx.db.game_item_instance().by_owner_guid().filter(owner) {
        let Some(mut row) = temporary_enchantment(ctx, item.guid) else {
            continue;
        };
        let remaining = row
            .expires_at
            .to_micros_since_unix_epoch()
            .saturating_sub(logout)
            .max(0);
        row.duration_ms = milliseconds(remaining);
        row.expires_at = now
            .checked_add(TimeDuration::from_micros(remaining))
            .unwrap_or(now);
        row.scheduled_at = crate::time::schedule_time(ctx, row.expires_at);
        enchantments.scheduled_id().update(row);
    }
    super::equipped::forget(owner);
}

#[reducer]
pub(crate) fn expire_temporary_enchantment(ctx: &ReducerContext, row: TemporaryEnchantment) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    if owner_is_offline(ctx, row.item_guid) {
        let now = crate::time::now(ctx);
        let parked = now
            .checked_add(TimeDuration::from_micros(OFFLINE_PARK_MICROS))
            .unwrap_or(now);
        // A one-shot schedule row is deleted when its reducer returns, so parking re-inserts it.
        let enchantments = ctx.db.game_temporary_enchantment();
        enchantments.scheduled_id().delete(row.scheduled_id);
        enchantments.insert(TemporaryEnchantment {
            scheduled_id: 0,
            scheduled_at: crate::time::schedule_time(ctx, parked),
            ..row
        });
        forget_owner(ctx, row.item_guid);
        return;
    }
    ctx.db
        .game_temporary_enchantment()
        .scheduled_id()
        .delete(row.scheduled_id);
    forget_owner(ctx, row.item_guid);
    if let Some(item) = ctx.db.game_item_instance().guid().find(row.item_guid) {
        super::properties::temporary_defense_changed(ctx, &item, row.enchant_id, 0);
        changed(ctx, &item);
    }
}

fn changed(ctx: &ReducerContext, item: &ItemInstance) {
    crate::native::inventory::temporary_enchantment_changed(ctx, item);
    if item.slot <= super::equip_slot::END {
        crate::spell::recompute_vitals(ctx, item.owner_guid);
        crate::spell::recompute_sheet(ctx, item.owner_guid);
    }
}
