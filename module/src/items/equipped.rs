//! A swing or a cast reads each unit's equipped Items once: ADR 0012 §5, step 6a.

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use lyracore_shared::item_property as kind;
use spacetimedb::ReducerContext;

use super::rules::template_stat;
use super::tables::{ItemInstance, ItemTemplate};
use super::EquipStat;
use crate::{game_item_enchantment, game_item_random_property, game_item_template};

type Effects = Vec<(u8, i32, u32)>;

/// An equipped Item and its template; its enchantment effects load on the first stat it answers.
pub(crate) struct EquippedItem {
    item: ItemInstance,
    template: ItemTemplate,
    effects: OnceCell<ItemEffects>,
}

struct ItemEffects {
    enchant: Effects,
    temporary: Effects,
    property: Option<([u32; 3], [Effects; 3])>,
}

fn enchant_effects(ctx: &ReducerContext, enchant_id: u32) -> Effects {
    if enchant_id == 0 {
        return Vec::new();
    }
    ctx.db
        .game_item_enchantment()
        .by_enchant()
        .filter(enchant_id)
        .map(|row| (row.kind, row.amount, row.school_mask))
        .collect()
}

impl ItemEffects {
    fn read(ctx: &ReducerContext, item: &ItemInstance) -> Self {
        let property = (item.random_property_id != 0)
            .then(|| {
                ctx.db
                    .game_item_random_property()
                    .property_id()
                    .find(item.random_property_id)
            })
            .flatten()
            .map(|property| {
                let ids = [
                    property.enchant_id_1,
                    property.enchant_id_2,
                    property.enchant_id_3,
                ];
                (ids, ids.map(|id| enchant_effects(ctx, id)))
            });
        Self {
            enchant: enchant_effects(ctx, item.enchant_id),
            temporary: enchant_effects(ctx, super::temporary_enchant_id(ctx, item.guid)),
            property,
        }
    }
}

impl EquippedItem {
    fn read(ctx: &ReducerContext, item: ItemInstance) -> Option<Self> {
        let template = ctx.db.game_item_template().entry().find(item.entry)?;
        Some(Self {
            item,
            template,
            effects: OnceCell::new(),
        })
    }

    pub(crate) fn item(&self) -> &ItemInstance {
        &self.item
    }

    pub(crate) fn template(&self) -> &ItemTemplate {
        &self.template
    }

    fn effects(&self, ctx: &ReducerContext) -> &ItemEffects {
        self.effects
            .get_or_init(|| ItemEffects::read(ctx, &self.item))
    }

    /// The Item's own value of `which`, as `item_stat_bonus_for_school` folds it.
    pub(crate) fn stat(&self, ctx: &ReducerContext, which: EquipStat, school_mask: u32) -> i32 {
        let effects = self.effects(ctx);
        let stat_kind = which.kind();
        let enchant = kind::enchant_stat(stat_kind, school_mask, effects.enchant.iter().copied())
            .saturating_add(kind::enchant_stat(
                stat_kind,
                school_mask,
                effects.temporary.iter().copied(),
            ));
        let property = effects.property.as_ref().map_or(0, |(_, enchants)| {
            kind::property_stat([0, 1, 2], |index| {
                kind::enchant_stat(
                    stat_kind,
                    school_mask,
                    enchants[index as usize].iter().copied(),
                )
            })
        });
        let value = kind::item_stat(template_stat(&self.template, which), enchant, property);
        audit("an Item stat", &value, || {
            super::ops::item_stat_bonus_for_school(
                ctx,
                &self.item,
                &self.template,
                which,
                school_mask,
            )
        });
        value
    }

    /// The random property's three enchantments, as `resistance_items` reports them.
    pub(crate) fn property_enchants(&self, ctx: &ReducerContext) -> [u32; 3] {
        self.effects(ctx)
            .property
            .as_ref()
            .map_or([0; 3], |(ids, _)| *ids)
    }
}

/// The Items in a unit's equipment slots, in slot order.
struct EquippedSummary {
    items: Vec<Rc<EquippedItem>>,
}

impl EquippedSummary {
    fn read(ctx: &ReducerContext, owner_guid: u64) -> Self {
        Self {
            items: super::equipped_items(ctx, owner_guid)
                .filter_map(|item| EquippedItem::read(ctx, item))
                .map(Rc::new)
                .collect(),
        }
    }
}

// Nested passes share the outermost map; a trap replaces the instance, so no map outlives a call.
struct Scope {
    depth: u32,
    units: HashMap<u64, Rc<EquippedSummary>>,
}

thread_local! {
    static SCOPE: RefCell<Option<Scope>> = const { RefCell::new(None) };
}

/// Runs `pass` reading each unit's equipped Items once; outside a pass every read folds the rows.
pub(crate) fn with_equipped_summaries<T>(pass: impl FnOnce() -> T) -> T {
    struct Exit;
    impl Drop for Exit {
        fn drop(&mut self) {
            SCOPE.with(|scope| {
                let mut scope = scope.borrow_mut();
                if let Some(open) = scope.as_mut() {
                    open.depth -= 1;
                    if open.depth == 0 {
                        *scope = None;
                    }
                }
            });
        }
    }
    SCOPE.with(|scope| {
        let mut scope = scope.borrow_mut();
        match scope.as_mut() {
            Some(open) => open.depth += 1,
            None => {
                *scope = Some(Scope {
                    depth: 1,
                    units: HashMap::new(),
                })
            }
        }
    });
    let _exit = Exit;
    pass()
}

fn summary(ctx: &ReducerContext, owner_guid: u64) -> Option<Rc<EquippedSummary>> {
    let held = SCOPE.with(|scope| {
        scope
            .borrow()
            .as_ref()
            .map(|open| open.units.get(&owner_guid).cloned())
    })?;
    if let Some(summary) = held {
        return Some(summary);
    }
    let summary = Rc::new(EquippedSummary::read(ctx, owner_guid));
    SCOPE.with(|scope| {
        if let Some(open) = scope.borrow_mut().as_mut() {
            open.units.insert(owner_guid, summary.clone());
        }
    });
    Some(summary)
}

/// Drops the summary of a unit whose Items changed.
pub(crate) fn forget(owner_guid: u64) {
    SCOPE.with(|scope| {
        if let Some(open) = scope.borrow_mut().as_mut() {
            open.units.remove(&owner_guid);
        }
    });
}

/// Drops every summary; a temporary enchantment names its Item, not the Item's owner.
pub(crate) fn forget_all() {
    SCOPE.with(|scope| {
        if let Some(open) = scope.borrow_mut().as_mut() {
            open.units.clear();
        }
    });
}

/// In conformance fixture builds every summary read is checked against a fresh fold.
#[cfg_attr(
    not(feature = "conformance_test_fixture"),
    allow(unused_variables, clippy::extra_unused_type_parameters)
)]
fn audit<T: PartialEq + std::fmt::Debug>(what: &str, summary: &T, fresh: impl FnOnce() -> T) {
    #[cfg(feature = "conformance_test_fixture")]
    {
        let fresh = fresh();
        assert!(
            *summary == fresh,
            "stale equipped summary for {what}: {summary:?}, a fresh fold reads {fresh:?}"
        );
    }
}

/// `equipped_stat_bonus_for_school` from the pass's summary of the unit, or `None` outside a pass.
pub(super) fn stat(
    ctx: &ReducerContext,
    owner_guid: u64,
    which: EquipStat,
    school_mask: u32,
) -> Option<i32> {
    let summary = summary(ctx, owner_guid)?;
    let value = kind::equipped_stat(summary.items.iter().filter_map(|equipped| {
        let (item, template) = (&equipped.item, &equipped.template);
        if !lyracore_shared::item::grants_equipped_stats(
            item.slot,
            template.max_durability,
            item.durability,
        ) {
            return None;
        }
        Some((
            item.slot,
            template.max_durability,
            item.durability,
            equipped.stat(ctx, which, school_mask),
        ))
    }));
    audit("an equipped stat", &value, || {
        super::ops::fresh_equipped_stat_bonus(ctx, owner_guid, which, school_mask)
    });
    Some(value)
}

/// The unit's equipped Items from the pass's summary, or `None` outside a pass.
pub(super) fn items(ctx: &ReducerContext, owner_guid: u64) -> Option<Vec<Rc<EquippedItem>>> {
    summary(ctx, owner_guid).map(|summary| summary.items.clone())
}

/// The Item in one equipment slot with its template; one seek outside a pass.
pub(crate) fn equipped_in_slot(
    ctx: &ReducerContext,
    owner_guid: u64,
    slot: u8,
) -> Option<Rc<EquippedItem>> {
    let summary = (slot <= super::equip_slot::END)
        .then(|| summary(ctx, owner_guid))
        .flatten();
    let Some(summary) = summary else {
        let item = super::item_in_slot(ctx, owner_guid, slot)?;
        return EquippedItem::read(ctx, item).map(Rc::new);
    };
    let held = summary
        .items
        .iter()
        .find(|equipped| equipped.item.slot == slot)
        .cloned();
    let shape = |item: Option<&ItemInstance>| {
        item.map(|item| {
            (
                item.guid,
                item.entry,
                item.slot,
                item.durability,
                item.enchant_id,
                item.random_property_id,
            )
        })
    };
    audit(
        "an equipment slot",
        &shape(held.as_ref().map(|equipped| &equipped.item)),
        || {
            shape(
                super::item_in_slot(ctx, owner_guid, slot)
                    .filter(|item| {
                        ctx.db
                            .game_item_template()
                            .entry()
                            .find(item.entry)
                            .is_some()
                    })
                    .as_ref(),
            )
        },
    );
    held
}

#[cfg(feature = "conformance_test_fixture")]
mod fixture {
    use spacetimedb::{reducer, ReducerContext};

    use super::super::{equip_slot, EquipStat};
    use crate::{game_world_entity, ItemInstance};

    const STATS: [EquipStat; 25] = [
        EquipStat::Strength,
        EquipStat::Agility,
        EquipStat::Stamina,
        EquipStat::Intellect,
        EquipStat::Spirit,
        EquipStat::Health,
        EquipStat::Mana,
        EquipStat::HolyResistance,
        EquipStat::FireResistance,
        EquipStat::NatureResistance,
        EquipStat::FrostResistance,
        EquipStat::ShadowResistance,
        EquipStat::ArcaneResistance,
        EquipStat::Crit,
        EquipStat::Hit,
        EquipStat::Armor,
        EquipStat::WeaponDamage,
        EquipStat::SpellPower,
        EquipStat::HealingPower,
        EquipStat::ManaPerFive,
        EquipStat::HealthPerFive,
        EquipStat::Defense,
        EquipStat::Dodge,
        EquipStat::Parry,
        EquipStat::Block,
    ];

    /// Every equipped value a fold reads of the unit, through the summary inside a pass.
    fn readings(ctx: &ReducerContext, owner_guid: u64) -> Vec<i64> {
        let mut out = Vec::new();
        for which in STATS {
            out.push(i64::from(super::super::equipped_stat_bonus(
                ctx, owner_guid, which,
            )));
            for school in 0..7 {
                out.push(i64::from(super::super::equipped_school_stat_bonus(
                    ctx,
                    owner_guid,
                    which,
                    1 << school,
                )));
            }
        }
        for item in super::super::resistance_items(ctx, owner_guid) {
            out.extend([
                i64::from(item.slot),
                i64::from(item.max_durability),
                i64::from(item.durability),
            ]);
            out.extend(item.template.map(i64::from));
            out.push(item.enchant_id.into());
            out.extend(item.property_enchants.map(i64::from));
        }
        for slot in 0..=equip_slot::END {
            let Some(equipped) = super::equipped_in_slot(ctx, owner_guid, slot) else {
                out.push(-1);
                continue;
            };
            let item = equipped.item();
            out.extend([
                item.guid as i64,
                i64::from(item.entry),
                i64::from(item.durability),
            ]);
            out.push(i64::from(equipped.stat(
                ctx,
                EquipStat::WeaponDamage,
                u32::MAX,
            )));
        }
        out
    }

    fn change_item(
        ctx: &ReducerContext,
        owner_guid: u64,
        change: u8,
        slot: u8,
        value: u32,
    ) -> Result<(), String> {
        let item = || {
            super::super::item_in_slot(ctx, owner_guid, slot)
                .ok_or_else(|| format!("no Item in slot {slot}"))
        };
        match change {
            1 => super::super::apply_equip_item(ctx, owner_guid, slot)
                .map_err(super::super::refused)?,
            2 => super::super::apply_unequip_item(ctx, owner_guid, slot)
                .map_err(super::super::refused)?,
            3 => {
                ItemInstance::update(
                    ItemInstance {
                        durability: 0,
                        ..item()?
                    },
                    ctx,
                );
            }
            4 => super::super::enchant_item_temporarily(ctx, &item()?, 0, value, 60_000),
            5 => {
                ItemInstance::update(
                    ItemInstance {
                        random_property_id: value,
                        ..item()?
                    },
                    ctx,
                );
            }
            _ => return Err(format!("unknown change {change}")),
        }
        Ok(())
    }

    /// Refuses when recomputing a Character's sheet would change its stored sheet values.
    #[reducer]
    pub fn debug_audit_sheet(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
        let sheet = |guid: u64| {
            ctx.db.game_world_entity().guid().find(guid).map(|e| {
                format!(
                    "str {} agi {} sta {} int {} spi {} ap {}+{} x{}/{} dmg {}-{} crit {} \
                     ranged ap {} x{}/{} dmg {}{:+}-{}{:+} crit {} swing {}/{}",
                    e.sheet_str_bonus,
                    e.sheet_agi_bonus,
                    e.sheet_sta_bonus,
                    e.sheet_int_bonus,
                    e.sheet_spi_bonus,
                    e.sheet_ap_base,
                    e.sheet_ap_mods,
                    e.sheet_ap_modifiers,
                    e.sheet_ap_multiplier,
                    e.sheet_dmg_min,
                    e.sheet_dmg_max,
                    e.sheet_crit_bp,
                    e.sheet_ranged_ap,
                    e.sheet_ranged_ap_modifiers,
                    e.sheet_ranged_ap_multiplier,
                    e.sheet_ranged_dmg_min,
                    e.sheet_ranged_dmg_min_fraction,
                    e.sheet_ranged_dmg_max,
                    e.sheet_ranged_dmg_max_fraction,
                    e.sheet_ranged_crit_bp,
                    e.swing_time_ms,
                    e.off_hand_swing_time_ms,
                )
            })
        };
        let Some(stored) = sheet(character_guid) else {
            return Ok(());
        };
        crate::spell::recompute_sheet(ctx, character_guid);
        match sheet(character_guid) {
            Some(fresh) if fresh != stored => Err(format!(
                "stale sheet of {character_guid}: stored {stored}, fresh {fresh}"
            )),
            _ => Ok(()),
        }
    }

    /// Refuses unless a pass that changes one Item then reads what a direct fold reads after it.
    #[reducer]
    pub fn debug_audit_equipped_summary(
        ctx: &ReducerContext,
        owner_guid: u64,
        change: u8,
        slot: u8,
        value: u32,
    ) -> Result<(), String> {
        let (before, after) = super::with_equipped_summaries(|| {
            let before = readings(ctx, owner_guid);
            change_item(ctx, owner_guid, change, slot, value)?;
            Ok::<_, String>((before, readings(ctx, owner_guid)))
        })?;
        let direct = readings(ctx, owner_guid);
        if after != direct {
            return Err(format!(
                "the pass read {after:?}, a direct fold reads {direct:?}"
            ));
        }
        if before == after {
            return Err(format!(
                "change {change} on slot {slot} moved no equipped value"
            ));
        }
        Ok(())
    }
}
