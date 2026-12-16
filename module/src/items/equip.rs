use spacetimedb::ReducerContext;

use crate::{
    game_aura, game_item_instance, game_item_template, game_spell, game_spell_cd, game_world_entity,
};
use crate::{ItemInstance, ItemTemplate};

const NO_EQUIP_COOLDOWN: u32 = 0x80;
const SPELLMOD_COOLDOWN: i32 = 11;

pub(crate) fn spell_ready(ctx: &ReducerContext, caster: u64, spell: u32, category: u32) -> bool {
    spell_cooldown_end_micros(ctx, caster, spell, category).is_none()
}

/// The Unix microsecond the caster's cooldown on `spell` or its category ends; `None` once over.
pub(crate) fn spell_cooldown_end_micros(
    ctx: &ReducerContext,
    caster: u64,
    spell: u32,
    category: u32,
) -> Option<i64> {
    let now_micros = crate::time::now(ctx).to_micros_since_unix_epoch();
    ctx.db
        .game_spell_cd()
        .by_caster()
        .filter(caster)
        .filter_map(|cooldown| {
            let own = (cooldown.spell_id == spell)
                .then(|| cooldown.ready_at.to_micros_since_unix_epoch());
            let shared = (cooldown.spell_id == spell
                || (category != 0 && cooldown.category == category))
                .then_some(cooldown.category_ready_micros);
            own.max(shared)
        })
        .filter(|end_micros| *end_micros > now_micros)
        .max()
}

pub(crate) fn use_category(item: &ItemTemplate, spell: u32) -> u32 {
    spells(item)
        .into_iter()
        .zip([
            item.spellcategory_1,
            item.spellcategory_2,
            item.spellcategory_3,
            item.spellcategory_4,
            item.spellcategory_5,
        ])
        .find(|((id, _), _)| *id == spell)
        .map_or(0, |(_, category)| category)
}

pub(crate) fn spells(item: &ItemTemplate) -> [(u32, u8); 5] {
    [
        (item.spellid_1, item.spelltrigger_1),
        (item.spellid_2, item.spelltrigger_2),
        (item.spellid_3, item.spelltrigger_3),
        (item.spellid_4, item.spelltrigger_4),
        (item.spellid_5, item.spelltrigger_5),
    ]
}

// vmangos Player::_ApplyItemMods skips a broken item.
fn usable_weapon(ctx: &ReducerContext, item: &ItemInstance) -> bool {
    ctx.db
        .game_item_template()
        .entry()
        .find(item.entry)
        .is_some_and(|template| {
            template.class == lyracore_shared::constants::starter_item::CLASS_WEAPON
                && template.delay_ms != 0
                && !super::item_is_broken(&template, item)
        })
}

// Player::_ApplyItemBonuses(false) clears each active damage range.
// A non-weapon replacement does not write a new one. Keep this on the
// live Unit, not on the saved character or the replacement item.
fn remove_main_hand_damage(
    ctx: &ReducerContext,
    old: &ItemInstance,
    current: Option<&ItemInstance>,
) {
    let Some(template) = ctx.db.game_item_template().entry().find(old.entry) else {
        return;
    };
    if template.class != lyracore_shared::constants::starter_item::CLASS_WEAPON
        || template.damage_max == 0.0
        || super::item_is_broken(&template, old)
        || current.is_some_and(|new| {
            new.owner_guid == old.owner_guid
                && new.slot == old.slot
                && new.entry == old.entry
                && !super::item_is_broken(&template, new)
        })
    {
        return;
    }
    if let Some(mut unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(old.owner_guid)
        .filter(|u| !u.main_hand_base_cleared)
    {
        unit.main_hand_base_cleared = true;
        unit.update_unshown(ctx);
    }
}

// Equipment slots and the four bag slots, whose Items carry equip spells.
pub(super) const LAST_EQUIPPED_SLOT: u8 = 22;

pub(super) fn equipped(item: &ItemInstance) -> bool {
    item.owner_guid != 0 && item.slot <= LAST_EQUIPPED_SLOT
}

pub(super) fn changed(
    ctx: &ReducerContext,
    previous: Option<&ItemInstance>,
    current: Option<&ItemInstance>,
) {
    if previous.zip(current).is_some_and(|(old, new)| {
        old.owner_guid == new.owner_guid
            && old.slot == new.slot
            && old.entry == new.entry
            && old.enchant_id == new.enchant_id
            && old.random_property_id == new.random_property_id
            && (old.durability == 0) == (new.durability == 0)
    }) {
        return;
    }
    if let Some(old) =
        previous.filter(|old| old.slot == super::equip_slot::MAINHAND && equipped(old))
    {
        remove_main_hand_damage(ctx, old, current);
    }
    crate::native::aura::relay_scope(ctx, || {
        if let Some(previous) = previous.filter(|item| equipped(item)) {
            if current.is_some_and(|item| {
                equipped(item)
                    && item.owner_guid == previous.owner_guid
                    && item.slot != previous.slot
            }) {
                let removed = ctx
                    .db
                    .game_aura()
                    .by_target()
                    .filter(previous.owner_guid)
                    .filter(|aura| aura.item_guid(ctx) == previous.guid)
                    .collect();
                crate::spell::shed_auras(ctx, removed);
            }
            enchantment_changed(ctx, previous);
        }
        for item in [previous, current].into_iter().flatten() {
            if equipped(item) && usable_weapon(ctx, item) {
                crate::combat::weapon_changed(ctx, item.owner_guid, item.slot);
            }
        }
        if let Some(current) = current.filter(|item| equipped(item)) {
            if previous.is_none_or(|old| !equipped(old) || old.owner_guid != current.owner_guid) {
                reconcile_item(
                    ctx,
                    current.owner_guid,
                    Some(current.guid),
                    Reconcile::Equip,
                );
            }
            if previous
                .is_none_or(|old| old.owner_guid != current.owner_guid || old.slot != current.slot)
            {
                cooldown(ctx, current);
            }
        }
        super::set_bonus::worn_changed(ctx, previous, current);
        let stats_changed_for = match (previous, current) {
            (Some(old), None) if equipped(old) => Some(old.owner_guid),
            (Some(old), Some(new))
                if old.owner_guid == new.owner_guid
                    && equipped(new)
                    && (old.durability == 0) != (new.durability == 0) =>
            {
                Some(new.owner_guid)
            }
            _ => None,
        };
        if let Some(owner_guid) = stats_changed_for {
            crate::spell::recompute_vitals(ctx, owner_guid);
            crate::spell::recompute_sheet(ctx, owner_guid);
        }
    });
}

pub(crate) fn reconcile(ctx: &ReducerContext, guid: u64) {
    reconcile_item(ctx, guid, None, Reconcile::Refresh);
    super::set_bonus::reconcile(ctx, guid);
}

pub(crate) fn repair(ctx: &ReducerContext, guid: u64) {
    let stale = ctx
        .db
        .game_aura()
        .by_target()
        .filter(guid)
        .filter(|aura| aura.item_guid(ctx) != 0 && !aura.item_definition_matches(ctx))
        .collect();
    crate::spell::shed_auras(ctx, stale);
    restore(ctx, guid);
}

pub(crate) fn restore(ctx: &ReducerContext, guid: u64) {
    reconcile_item(ctx, guid, None, Reconcile::Restore);
    super::set_bonus::reconcile(ctx, guid);
}

// The two non-aura equip spells in build 5875. A repair or form change
// must not repeat the well event or award another quest credit.
fn casts_on_equip(spell: u32, changed_item: Option<u64>, item: u64) -> bool {
    matches!(spell, 4977 | 17816) && changed_item == Some(item)
}

#[test]
fn well_cleansing_and_sharp_dresser_trigger_only_on_the_equipped_item() {
    for spell in [4977, 17816] {
        assert!(casts_on_equip(spell, Some(1), 1));
        assert!(!casts_on_equip(spell, None, 1));
        assert!(!casts_on_equip(spell, Some(2), 1));
    }
    assert!(!casts_on_equip(24392, Some(1), 1));
}

pub(super) fn enchantment_changed(ctx: &ReducerContext, item: &ItemInstance) {
    reconcile_item(ctx, item.owner_guid, Some(item.guid), Reconcile::Refresh);
}

enum Reconcile {
    Equip,
    Refresh,
    Restore,
}

fn reconcile_item(ctx: &ReducerContext, guid: u64, changed_item: Option<u64>, reason: Reconcile) {
    crate::native::aura::relay_scope(ctx, || {
        let Some(entity) = ctx.db.game_world_entity().guid().find(guid) else {
            return;
        };
        let form = crate::form::shapeshift_state(ctx, &entity);
        let mut desired = std::collections::BTreeMap::new();
        let items: Vec<_> = if let Some(item) = changed_item {
            ctx.db
                .game_item_instance()
                .guid()
                .find(item)
                .into_iter()
                .filter(|item| item.owner_guid == guid)
                .collect()
        } else {
            super::items_in_slots(ctx, guid, 0..=LAST_EQUIPPED_SLOT).collect()
        };
        for item in items.into_iter().filter(equipped) {
            let Some(template) = ctx.db.game_item_template().entry().find(item.entry) else {
                continue;
            };
            if super::item_is_broken(&template, &item) {
                continue;
            }
            let mut masks = std::collections::BTreeMap::new();
            for (spell, trigger) in spells(&template) {
                if spell != 0 && trigger == 1 {
                    masks.insert(spell, 0b111u8);
                }
            }
            for (enchant, _) in super::enchantments(ctx, &item) {
                if let Some(index) = enchant.equip_effect() {
                    *masks.entry(enchant.spell_id).or_default() |= 1 << index;
                }
            }
            for (spell, mask) in masks {
                let Some(header) = ctx.db.game_spell().spell_id().find(spell) else {
                    continue;
                };
                if (!entity.dead || header.equip_passive())
                    && header
                        .form_refusal(
                            crate::spell::FormRequirement::of(
                                ctx,
                                spell,
                                form.map(|form| form.form_id),
                            ),
                            form,
                        )
                        .is_none()
                {
                    desired.insert((item.guid, spell), (header, mask, item.entry));
                }
            }
        }
        let active: Vec<_> = ctx.db.game_aura().by_target().filter(guid).collect();
        let removed = active
            .into_iter()
            .filter(|aura| {
                let item = aura.item_guid(ctx);
                item != 0
                    && changed_item.is_none_or(|changed| item == changed)
                    && !desired.contains_key(&(item, aura.spell_id))
            })
            .collect();
        crate::spell::shed_auras(ctx, removed);
        for ((item, _), (header, mask, entry)) in desired {
            if !entity.dead || (matches!(reason, Reconcile::Restore) && header.equip_passive()) {
                if matches!(reason, Reconcile::Equip)
                    && casts_on_equip(header.spell_id, changed_item, item)
                {
                    let mut request = crate::spell::CastRequest::new(
                        guid,
                        header.spell_id,
                        entity.level as u8,
                        guid,
                    );
                    request.cast_item = Some(item);
                    let _ = crate::spell::cast::resolve::cast_trigger_request(ctx, &request);
                } else {
                    crate::spell::apply_item_auras(ctx, &header, &entity, item, entry, mask);
                }
            }
        }
    });
}

pub(crate) fn clear(ctx: &ReducerContext, guid: u64) {
    let auras: Vec<_> = ctx
        .db
        .game_aura()
        .by_target()
        .filter(guid)
        .filter(|aura| aura.item_guid(ctx) != 0 || super::set_bonus::gave(ctx, aura))
        .collect();
    crate::spell::shed_auras(ctx, auras);
}

// SharedDefines.h, builds after 1.8.4. The weapon timer is independent of
// the global cooldown, which another spell can already have started.
fn weapon_switch_spell(class: u8) -> u32 {
    if class == 4 {
        6123
    } else {
        6119
    }
}

pub(super) fn weapon_switch_ready(ctx: &ReducerContext, owner: &crate::WorldEntity) -> bool {
    spell_ready(ctx, owner.guid, weapon_switch_spell(owner.class()), 0)
}

fn weapon_switch(ctx: &ReducerContext, owner: &crate::WorldEntity) {
    let id = weapon_switch_spell(owner.class());
    let Some(spell) = ctx.db.game_spell().spell_id().find(id) else {
        return;
    };
    if spell.gcd_ms == 0 || !weapon_switch_ready(ctx, owner) {
        return;
    }
    crate::spell::record_spell_cooldown(ctx, owner.guid, id, spell.gcd_ms);
    let now = crate::time::now(ctx);
    if crate::spell::global_cooldown_end(ctx, owner.guid, spell.gcd_category, now).is_none() {
        crate::spell::cast::resolve::start_global_cooldown(ctx, owner, &spell, now);
    }
    crate::native::inventory::weapon_switch_cooldown(ctx, owner.guid, id);
}

fn cooldown(ctx: &ReducerContext, item: &ItemInstance) {
    let Some(owner) = ctx.db.game_world_entity().guid().find(item.owner_guid) else {
        return;
    };
    let Some(template) = ctx.db.game_item_template().entry().find(item.entry) else {
        return;
    };
    if owner.combat_active
        && (template.class == lyracore_shared::item::item_class::WEAPON
            || template.inventory_type == super::invtype::RELIC)
    {
        weapon_switch(ctx, &owner);
    }
    if template.item_flags & NO_EQUIP_COOLDOWN != 0 {
        return;
    }
    for (spell_id, trigger) in spells(&template) {
        if spell_id == 0 || trigger != 0 {
            continue;
        }
        let Some(spell) = ctx.db.game_spell().spell_id().find(spell_id) else {
            continue;
        };
        if spell_ready(ctx, item.owner_guid, spell_id, 0) {
            let (flat, percent) =
                crate::spell::spell_mod(ctx, item.owner_guid, SPELLMOD_COOLDOWN, &spell);
            let duration = crate::spell::apply_spell_mod(30_000, flat, percent);
            if duration != 0 || spell.category_cooldown_ms != 0 {
                crate::spell::record_spell_cooldown(ctx, item.owner_guid, spell_id, duration);
            }
            if spell.category != 0 && spell.category_cooldown_ms != 0 {
                let ready = crate::time::now(ctx)
                    .to_micros_since_unix_epoch()
                    .saturating_add(i64::from(spell.category_cooldown_ms) * 1000);
                let cooldowns = ctx.db.game_spell_cd();
                let row = cooldowns
                    .by_caster()
                    .filter(item.owner_guid)
                    .find(|row| {
                        row.category == spell.category
                            && row.category_ready_micros
                                > crate::time::now(ctx).to_micros_since_unix_epoch()
                    })
                    .or_else(|| {
                        cooldowns
                            .by_caster()
                            .filter(item.owner_guid)
                            .find(|row| row.spell_id == spell_id)
                    });
                if let Some(mut row) = row {
                    row.category = spell.category;
                    row.category_ready_micros = ready;
                    cooldowns.id().update(row);
                }
            }
        }
        crate::native::inventory::item_equip_cooldown(ctx, item.owner_guid, item.guid, spell_id);
    }
}
