use spacetimedb::ReducerContext;

use super::{game_buyback_item, tables::game_item_instance};
use crate::mail::game_mail_item_guid;

pub(crate) fn item_guid_exists(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db.game_item_instance().guid().find(guid).is_some()
        || super::DetachedItem::get(ctx, guid).is_some()
        || ctx
            .db
            .game_mail_item_guid()
            .item_guid()
            .find(guid)
            .is_some()
        || ctx.db.game_buyback_item().item_guid().find(guid).is_some()
}

const ITEM_PREFIX: u64 = lyracore_shared::guid::compose(lyracore_shared::guid::ITEM, 0);
// Keep the old tagged namespace reserved for items already in circulation.
// Ordinary counters occupy only the low word, as in ObjectGuid(HIGHGUID_ITEM, counter).
const MAX_LOW_ID: u64 = (1 << 47) - 1;

fn item_guid(id: u64) -> u64 {
    ITEM_PREFIX | id
}

// The shared GUID Range never rewinds, even after items are deleted.
pub(crate) fn allocate_item_guids(ctx: &ReducerContext, count: usize) -> Result<Vec<u64>, String> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let ids = crate::auth::reserve_guids(ctx, count as u64, MAX_LOW_ID)?;
    let guids: Vec<u64> = ids.map(item_guid).collect();
    if let Some(guid) = guids.iter().find(|guid| item_guid_exists(ctx, **guid)) {
        return Err(format!("ITEM_GUID_CONFLICT: item {guid}"));
    }
    Ok(guids)
}

pub(crate) fn next_item_guid(ctx: &ReducerContext) -> Result<u64, String> {
    Ok(allocate_item_guids(ctx, 1)?[0])
}

#[test]
fn ordinary_item_counters_keep_the_reference_high_word_without_aliasing_wide_ranges() {
    for id in [1, 999_999_999, u32::MAX as u64] {
        assert_eq!(item_guid(id) >> 32, 0x4000_0000);
        assert_eq!(item_guid(id) as u32 as u64, id);
    }
    assert_ne!(item_guid(1), item_guid((1 << 32) + 1));
    assert_ne!(item_guid(MAX_LOW_ID), ITEM_PREFIX | (1 << 47) | MAX_LOW_ID);
}

#[test]
fn copied_letters_use_the_classic_item_high_word_without_aliasing_legacy_items() {
    let letter = item_guid(42);
    assert_eq!(letter, 0x4000_0000_0000_002a);
    let legacy = ITEM_PREFIX | (1 << 47) | 42;
    assert_ne!(letter, legacy);
    assert_ne!(letter, item_guid((1 << 32) + 42));
}

#[test]
fn a_new_guild_charter_create_uses_the_ordinary_item_high_word() {
    use lyracore_protocol::codec;
    let charter = codec::build_item_create_object(&codec::ItemInstanceView {
        guid: item_guid(82),
        entry: lyracore_shared::guild::GUILD_CHARTER_ENTRY,
        enchantment: 1,
        ..Default::default()
    });
    assert_eq!(charter.field_value(0), 82);
    assert_eq!(charter.field_value(1), 0x4000_0000);
}
