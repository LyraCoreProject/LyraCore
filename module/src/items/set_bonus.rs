use std::collections::{BTreeMap, BTreeSet};

use spacetimedb::ReducerContext;

use super::tables::{game_item_set_bonus, game_item_set_item, ItemSetBonus};
use crate::{game_spell, game_world_entity, ItemInstance};

/// The `ItemSet.dbc` id of `entry`'s set; 0 when the item belongs to none.
pub(crate) fn item_set_of(ctx: &ReducerContext, entry: u32) -> u32 {
    ctx.db
        .game_item_set_item()
        .entry()
        .find(entry)
        .map_or(0, |item| item.set_id)
}

/// Recounts the wearer's sets when a write puts an Item of a set on or takes it off.
pub(super) fn worn_changed(
    ctx: &ReducerContext,
    previous: Option<&ItemInstance>,
    current: Option<&ItemInstance>,
) {
    let worn = |item: Option<&ItemInstance>| {
        item.filter(|item| super::equip::equipped(item))
            .map(|item| (item.owner_guid, item.entry))
    };
    let (before, after) = (worn(previous), worn(current));
    if before == after {
        return;
    }
    let wearers: BTreeSet<u64> = [before, after]
        .into_iter()
        .flatten()
        .filter(|&(_, entry)| item_set_of(ctx, entry) != 0)
        .map(|(owner, _)| owner)
        .collect();
    for wearer in wearers {
        reconcile(ctx, wearer);
    }
}

pub(crate) fn worn_set_spells(ctx: &ReducerContext, guid: u64) -> BTreeSet<u32> {
    let mut worn = BTreeMap::<u32, u8>::new();
    for item in super::items_in_slots(ctx, guid, 0..=super::equip::LAST_EQUIPPED_SLOT) {
        let set_id = item_set_of(ctx, item.entry);
        if set_id != 0 {
            let count = worn.entry(set_id).or_default();
            *count = count.saturating_add(1);
        }
    }
    let mut desired = BTreeSet::new();
    for (set_id, count) in worn {
        for bonus in ctx.db.game_item_set_bonus().by_set().filter(set_id) {
            if bonus.item_count > count || !skilled(ctx, guid, &bonus) {
                continue;
            }
            desired.insert(bonus.spell_id);
        }
    }
    desired
}

/// vmangos `AddItemsSetItem`: a bonus holds while enough set Items, broken or not, are worn.
pub(super) fn reconcile(ctx: &ReducerContext, guid: u64) {
    let Some(entity) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let form = crate::form::shapeshift_state(ctx, &entity);
    let mut desired = worn_set_spells(ctx, guid);
    desired.retain(|&spell_id| {
        let Some(spell) = ctx.db.game_spell().spell_id().find(spell_id) else {
            return false;
        };
        let requirement = crate::spell::FormRequirement::of(ctx, spell_id, form.map(|f| f.form_id));
        spell.form_refusal(requirement, form).is_none()
    });
    let (kept, ended): (Vec<_>, Vec<_>) = crate::spell::auras_on(ctx, guid)
        .filter(|aura| gave(ctx, aura))
        .partition(|aura| desired.contains(&aura.spell_id));
    crate::native::aura::relay_scope(ctx, || {
        crate::spell::shed_auras(ctx, ended);
        for spell_id in desired {
            if !kept.iter().any(|aura| aura.spell_id == spell_id) {
                crate::spell::apply_spell_auras(ctx, spell_id, guid, entity.level as u8, 1);
            }
        }
    });
}

/// Whether a set bonus holds `aura`: vmangos casts it on the wearer with no cast item.
pub(super) fn gave(ctx: &ReducerContext, aura: &crate::Aura) -> bool {
    aura.caster_guid == aura.target_guid
        && ctx
            .db
            .game_item_set_bonus()
            .by_spell()
            .filter(aura.spell_id)
            .next()
            .is_some()
        && aura.item_guid(ctx) == 0
}

// vmangos checks the skill as each Item is added; this checks it at every recount.
fn skilled(ctx: &ReducerContext, guid: u64, bonus: &ItemSetBonus) -> bool {
    bonus.required_skill == 0
        || crate::skill::skill_value(ctx, guid, bonus.required_skill, false)
            >= bonus.required_skill_rank
}
