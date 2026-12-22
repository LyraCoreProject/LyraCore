use spacetimedb::{table, ReducerContext, Table};

use lyracore_shared::constants::creature_traits::WIELDS_LOOT;

use super::{creature_loot_rows, roll_loot_rows, LootConditions, LootDrop};
use crate::WorldEntity;

/// The body loot a creature whose template wields its loot rolled as it last took its equipment.
#[table(accessor = game_creature_wielded_loot, name = "volatile_game_creature_wielded_loot")]
pub struct CreatureWieldedLoot {
    #[primary_key]
    pub creature_guid: u64,
    pub drops: Vec<LootDrop>,
    #[default(0)]
    pub money: u32,
}

impl CreatureWieldedLoot {
    pub(super) fn empty(&self) -> bool {
        self.drops.is_empty() && self.money == 0
    }
}

pub(super) fn body_money(ctx: &ReducerContext, entry: u32) -> u32 {
    use crate::game_creature_template;
    ctx.db
        .game_creature_template()
        .entry()
        .find(entry)
        .map_or(0, |template| {
            roll_body_money(&template, || ctx.random::<u32>())
        })
}

fn roll_body_money(template: &crate::CreatureTemplate, draw: impl FnOnce() -> u32) -> u32 {
    super::money_in_range(template.money_min, template.money_max, draw)
}

/// vmangos `Creature::GenerateLootForBody` with no looter: rolls `creature`'s body loot and keeps
/// it for its death in place of what it rolled before.
pub(crate) fn roll_wielded_loot(ctx: &ReducerContext, creature: &WorldEntity) -> Vec<LootDrop> {
    let guid = creature.guid;
    let mut conditions = LootConditions::wielded(ctx, guid);
    let drops = roll_loot_rows(
        ctx,
        guid,
        creature_loot_rows(ctx, creature.entry),
        &mut conditions,
    );
    let table = ctx.db.game_creature_wielded_loot();
    let row = CreatureWieldedLoot {
        creature_guid: guid,
        drops: drops.clone(),
        money: body_money(ctx, creature.entry),
    };
    if table.creature_guid().find(guid).is_some() {
        table.creature_guid().update(row);
    } else {
        table.insert(row);
    }
    drops
}

/// The loot a dying wielder rolled while it lived; `None` for any other creature, which rolls at
/// death.
pub(crate) fn take_wielded_loot(
    ctx: &ReducerContext,
    creature: &WorldEntity,
) -> Option<CreatureWieldedLoot> {
    if !creature.has_trait(WIELDS_LOOT) {
        return None;
    }
    let table = ctx.db.game_creature_wielded_loot();
    let row = table.creature_guid().find(creature.guid)?;
    table.creature_guid().delete(creature.guid);
    Some(row)
}

/// A dead spawn or a corpse changing its default equipment receives the roll immediately.
pub(crate) fn equip_corpse(ctx: &ReducerContext, corpse: &WorldEntity) {
    let Some(row) = take_wielded_loot(ctx, corpse) else {
        return;
    };
    let guid = corpse.guid;
    let looters = super::corpse_eligible_recipients(ctx, guid);
    super::clear_drops(ctx, guid);
    super::clear_rolls(ctx, guid);
    let mut conditions = LootConditions::for_body(ctx, guid, &looters);
    super::insert_corpse_rows(
        ctx,
        guid,
        row.drops,
        &looters,
        super::UnneededQuestDrop::Drop,
        &mut conditions,
    );
    use super::tag::{game_corpse_kill_group, DeathEntitlement};
    if let Some(kill) = ctx.db.game_corpse_kill_group().corpse_guid().find(guid) {
        super::apply_group_loot_rules(
            ctx,
            guid,
            &DeathEntitlement {
                tagger_guid: kill.looter_guid,
                group_id: Some(kill.group_id),
                recipients: looters.clone(),
                fallen: Vec::new(),
            },
        );
    }
    use crate::game_world_entity;
    if let Some(mut current) = ctx.db.game_world_entity().guid().find(guid) {
        current.money = row.money;
        current.update(ctx);
        if !looters.is_empty() {
            super::refresh_lootable(ctx, guid);
        }
    }
}

/// Drops the loot a creature rolled for its death, as it leaves the world or is pickpocketed;
/// vmangos rolls a pickpocketed creature's body loot again at death.
pub(crate) fn forget_wielded_loot(ctx: &ReducerContext, creature_guid: u64) {
    ctx.db
        .game_creature_wielded_loot()
        .creature_guid()
        .delete(creature_guid);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corpse_money_uses_template_bounds_at_every_rank_and_wide_ranges_roll_in_steps() {
        let mut template = crate::CreatureTemplate::blank(1531, "Lost Soul");
        template.money_min = 1;
        template.money_max = 12;
        for rank in 0..=4 {
            template.rank = rank;
            assert_eq!(roll_body_money(&template, || 0), 1);
            assert_eq!(roll_body_money(&template, || 11), 12);
        }
        // World 7846, Teremus the Devourer.
        template.money_min = 8283;
        template.money_max = 41416;
        assert_eq!(roll_body_money(&template, || 0), 8192);
        assert_eq!(roll_body_money(&template, || 129), 41216);
    }

    #[test]
    fn a_wielder_rerolls_only_a_body_without_items_or_money() {
        let mut body = CreatureWieldedLoot {
            creature_guid: 1,
            drops: vec![],
            money: 0,
        };
        assert!(body.empty());
        body.money = 1;
        assert!(!body.empty());
        body.money = 0;
        body.drops.push(LootDrop {
            item_entry: 7,
            count: 1,
            quest_only: false,
            condition_id: 0,
        });
        assert!(!body.empty());
    }
}
