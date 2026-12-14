use lyracore_shared::item::ItemRefusal;
use spacetimedb::ReducerContext;

use super::dynflags::{self, ItemDynFlags};
use super::tables::game_item_wrapper;
use crate::{game_item_template, game_melee_attack};
use crate::{ItemInstance, ItemTemplate};

const ITEM_FLAG_WRAPPER: u32 = 0x200;

/// The Items vmangos `HandleWrapItemOpcode` will not wrap, in the order it refuses them.
fn blocks_wrapping(
    item: &ItemInstance,
    template: &ItemTemplate,
    wrapped: bool,
) -> Option<ItemRefusal> {
    if item.slot <= super::equip_slot::END {
        Some(ItemRefusal::EquippedCantBeWrapped)
    } else if wrapped {
        Some(ItemRefusal::WrappedCantBeWrapped)
    } else if template.container_slots != 0 {
        Some(ItemRefusal::BagsCantBeWrapped)
    } else if item.soulbound {
        Some(ItemRefusal::BoundCantBeWrapped)
    } else if template.max_stack != 1 {
        Some(ItemRefusal::StackableCantBeWrapped)
    } else if template.max_count != 0 {
        Some(ItemRefusal::UniqueCantBeWrapped)
    } else {
        None
    }
}

/// A Refusal names the Item guid the client's error is about, zero for a missing Item.
pub(crate) fn wrap_item(
    ctx: &ReducerContext,
    owner_guid: u64,
    paper: Option<ItemInstance>,
    item: Option<ItemInstance>,
) -> Result<(), (ItemRefusal, u64)> {
    let templates = ctx.db.game_item_template();
    let paper = paper.ok_or((ItemRefusal::ItemNotFound, 0))?;
    let gift_entry = templates
        .entry()
        .find(paper.entry)
        .filter(|template| template.item_flags & ITEM_FLAG_WRAPPER != 0)
        .and_then(|_| ctx.db.game_item_wrapper().entry().find(paper.entry))
        .ok_or((ItemRefusal::ItemNotFound, paper.guid))?
        .gift_entry;
    let item = item.ok_or((ItemRefusal::ItemNotFound, 0))?;
    let refuse = |refusal| (refusal, item.guid);
    if item.guid == paper.guid {
        return Err(refuse(ItemRefusal::WrappedCantBeWrapped));
    }
    let template = templates
        .entry()
        .find(item.entry)
        .ok_or(refuse(ItemRefusal::ItemNotFound))?;
    let flags = dynflags::of(ctx, item.guid);
    let wrapped = flags.as_ref().is_some_and(|flags| flags.wrapped_entry != 0);
    if let Some(refusal) = blocks_wrapping(&item, &template, wrapped) {
        return Err(refuse(refusal));
    }
    // vmangos refuses a casting Character, who could otherwise wrap the item a cast is using.
    let shooting = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(owner_guid)
        .is_some_and(|attack| attack.ranged_spell_id != 0);
    if shooting || crate::spell::is_non_melee_spell_casting(ctx, owner_guid) {
        return Err(refuse(ItemRefusal::NotRightNow));
    }
    dynflags::store(
        ctx,
        ItemDynFlags {
            item_guid: item.guid,
            owner_guid,
            unlocked: false,
            wrapped_entry: item.entry,
            crafter_guid: flags.as_ref().map_or(0, |f| f.crafter_guid),
            wrapped_unlocked: flags.is_some_and(|flags| flags.unlocked),
            gift_creator_guid: owner_guid,
        },
    );
    ItemInstance {
        entry: gift_entry,
        ..item
    }
    .update_merged(ctx);
    super::use_up_one(ctx, paper.guid);
    Ok(())
}

/// Returns false for an Item that is no gift.
pub(crate) fn unwrap_gift(ctx: &ReducerContext, item: &ItemInstance) -> bool {
    let Some(flags) = dynflags::of(ctx, item.guid).filter(|flags| flags.wrapped_entry != 0) else {
        return false;
    };
    let entry = flags.wrapped_entry;
    dynflags::store(
        ctx,
        ItemDynFlags {
            unlocked: flags.wrapped_unlocked,
            wrapped_entry: 0,
            wrapped_unlocked: false,
            gift_creator_guid: 0,
            ..flags
        },
    );
    ItemInstance {
        entry,
        ..item.clone()
    }
    .update_merged(ctx);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use spacetimedb::{Identity, Timestamp};

    fn bagged() -> ItemInstance {
        ItemInstance {
            guid: 1,
            entry: 25,
            owner_identity: Identity::ZERO,
            owner_guid: 7,
            slot: 23,
            stack_count: 1,
            durability: 20,
            created_at: Timestamp::UNIX_EPOCH,
            enchant_id: 0,
            soulbound: false,
            random_property_id: 0,
            bank_position: 0,
            item_text_id: 0,
        }
    }

    #[test]
    fn only_a_loose_unbound_single_item_can_be_wrapped() {
        let sword = ItemTemplate {
            max_stack: 1,
            ..ItemTemplate::blank(25, "Sword")
        };
        assert_eq!(blocks_wrapping(&bagged(), &sword, false), None);

        let worn = ItemInstance {
            slot: 15,
            soulbound: true,
            ..bagged()
        };
        let bound = ItemInstance {
            soulbound: true,
            ..bagged()
        };
        let bag = ItemTemplate {
            max_stack: 1,
            container_slots: 6,
            ..ItemTemplate::blank(805, "Bag")
        };
        let stack = ItemTemplate {
            max_stack: 20,
            ..ItemTemplate::blank(159, "Water")
        };
        let unique = ItemTemplate {
            max_stack: 1,
            max_count: 1,
            ..ItemTemplate::blank(5060, "Tools")
        };
        for (item, template, wrapped, refusal) in [
            (&worn, &sword, false, ItemRefusal::EquippedCantBeWrapped),
            (&bound, &sword, true, ItemRefusal::WrappedCantBeWrapped),
            (&bound, &bag, false, ItemRefusal::BagsCantBeWrapped),
            (&bound, &stack, false, ItemRefusal::BoundCantBeWrapped),
            (
                &bagged(),
                &stack,
                false,
                ItemRefusal::StackableCantBeWrapped,
            ),
            (&bagged(), &unique, false, ItemRefusal::UniqueCantBeWrapped),
        ] {
            assert_eq!(blocks_wrapping(item, template, wrapped), Some(refusal));
        }
    }
}
