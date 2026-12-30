use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use spacetimedb::ReducerContext;

use super::tables::{game_item_set_bonus, game_item_set_item, ItemSetBonus};
use crate::aoi::Index;
use crate::{game_spell, game_spell_effect, game_world_entity, ItemInstance};

/// The sets that a unit wears, each with its number of Items.
type Worn = Vec<(u32, u8)>;

thread_local! {
    /// Held between calls, because every step outdoors asks for them.
    static WORN: RefCell<Index<u64, Worn>> = RefCell::default();
}

/// Every write of an Item names its owner here.
pub(super) fn forget_worn(ctx: &ReducerContext, guid: u64) {
    WORN.with_borrow_mut(|held| held.changed(ctx.timestamp, guid));
}

/// Every write of `game_item_set_item` in the Module calls this.
pub(crate) fn forget_sets(ctx: &ReducerContext) {
    WORN.with_borrow_mut(|held| held.clear(ctx.timestamp));
}

/// For [`crate::outside_writes::lyracore_forget`] only.
pub(crate) fn start_over() {
    WORN.take();
}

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
    qualifying_sets(ctx, guid).into_keys().collect()
}

pub(crate) fn wears_any_set(ctx: &ReducerContext, guid: u64, sets: &[u32]) -> bool {
    !sets.is_empty()
        && worn_sets(ctx, guid)
            .iter()
            .any(|(set, _)| sets.contains(set))
}

fn worn_sets(ctx: &ReducerContext, guid: u64) -> Rc<Worn> {
    let read = || {
        let mut worn = BTreeMap::<u32, u8>::new();
        for item in super::items_in_slots(ctx, guid, 0..=super::equip::LAST_EQUIPPED_SLOT) {
            let set_id = item_set_of(ctx, item.entry);
            if set_id != 0 {
                let count = worn.entry(set_id).or_default();
                *count = count.saturating_add(1);
            }
        }
        worn.into_iter().collect()
    };
    WORN.with_borrow_mut(|held| held.read(ctx.timestamp, guid, read, Vec::len))
}

fn qualifying_sets(ctx: &ReducerContext, guid: u64) -> BTreeMap<u32, BTreeSet<u32>> {
    let mut desired = BTreeMap::new();
    for &(set_id, count) in worn_sets(ctx, guid).iter() {
        let bonuses = ctx.db.game_item_set_bonus().by_set().filter(set_id);
        add_set_bonuses(&mut desired, count, bonuses, |bonus| {
            skilled(ctx, guid, bonus)
        });
    }
    desired
}

fn add_set_bonuses(
    desired: &mut BTreeMap<u32, BTreeSet<u32>>,
    count: u8,
    bonuses: impl IntoIterator<Item = ItemSetBonus>,
    skilled: impl Fn(&ItemSetBonus) -> bool,
) {
    for bonus in bonuses {
        if bonus.item_count <= count && skilled(&bonus) {
            desired
                .entry(bonus.spell_id)
                .or_default()
                .insert(bonus.set_id);
        }
    }
}

/// vmangos `AddItemsSetItem`: a bonus holds while enough set Items, broken or not, are worn.
pub(super) fn reconcile(ctx: &ReducerContext, guid: u64) {
    let Some(entity) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let form = crate::form::shapeshift_state(ctx, &entity);
    // Each set casts once. Keep the existing rows of every effect so their timers and
    // proc charges survive a recount, including when only one of two sets is removed.
    let mut desired = BTreeMap::new();
    for (spell_id, sets) in qualifying_sets(ctx, guid) {
        let Some(spell) = ctx.db.game_spell().spell_id().find(spell_id) else {
            continue;
        };
        let requirement = crate::spell::FormRequirement::of(ctx, spell_id, form.map(|f| f.form_id));
        if spell.form_refusal(requirement, form).is_some()
            || (spell.outdoor_passive() && crate::mount::indoors_for_passive(ctx, guid))
        {
            continue;
        }
        let copies = if spell.equip_passive() { sets.len() } else { 1 };
        for effect in ctx
            .db
            .game_spell_effect()
            .by_spell()
            .filter(spell_id)
            .filter(|e| crate::spell::cast::resolve::passive_applies_effect_kind(e.kind))
        {
            desired.insert(effect.id, (spell.clone(), effect, copies));
        }
    }
    let ended = crate::spell::auras_on(ctx, guid)
        .filter(|aura| gave(ctx, aura))
        .filter(|aura| {
            !desired
                .get_mut(&aura.effect_id)
                .is_some_and(|(_, effect, remaining)| {
                    // An import can turn a previously inert effect into a working one.
                    aura.eff_kind == effect.kind
                        && aura.eff_p0 == effect.p0
                        && aura.eff_p1 == crate::spell::cast::frozen_eff_p1(effect)
                        && aura.modifier_mask_high == effect.modifier_mask_high
                        && reserve_copy(remaining)
                })
        })
        .collect();
    crate::native::aura::relay_scope(ctx, || {
        crate::spell::shed_auras(ctx, ended);
        for (spell, effect, missing) in desired.into_values() {
            for _ in 0..missing {
                crate::spell::cast::apply_set_effect(ctx, &spell, &effect, &entity);
            }
        }
    });
}

fn reserve_copy(remaining: &mut usize) -> bool {
    let Some(rest) = remaining.checked_sub(1) else {
        return false;
    };
    *remaining = rest;
    true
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lawbringer_and_blood_tiger_each_keep_one_crit_effect() {
        let bonus = |set_id, item_count| ItemSetBonus {
            id: 0,
            set_id,
            spell_id: 7597,
            item_count,
            required_skill: 0,
            required_skill_rank: 0,
        };
        let mut desired = BTreeMap::new();
        add_set_bonuses(&mut desired, 4, [bonus(208, 5)], |_| true);
        assert!(desired.is_empty());
        add_set_bonuses(&mut desired, 5, [bonus(208, 5)], |_| true);
        add_set_bonuses(&mut desired, 2, [bonus(442, 2), bonus(442, 2)], |_| true);
        assert_eq!(desired[&7597], BTreeSet::from([208, 442]));
        let mut missing = desired[&7597].len();
        assert!(reserve_copy(&mut missing));
        assert_eq!(missing, 1);
        assert!(reserve_copy(&mut missing));
        assert!(!reserve_copy(&mut missing));
        let mut remaining = 1;
        assert!(reserve_copy(&mut remaining));
        assert!(!reserve_copy(&mut remaining));
    }
}
