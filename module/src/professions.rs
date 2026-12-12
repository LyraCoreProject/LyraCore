use spacetimedb::ReducerContext;

use crate::game_creature_template;
use crate::game_fishing_loot;
use crate::game_item_template;
use crate::game_skinning_loot;
use crate::loot::LootRow;

// Spell::CheckCast uses the skinner's effective skill to choose the level curve.
fn required_skinning(creature_level: u32, skill: u32) -> u32 {
    if skill < 100 {
        creature_level.saturating_sub(10).saturating_mul(10)
    } else {
        creature_level.saturating_mul(5)
    }
}

// Creature::SetDeathState requires a populated skinning table, independent of creature type.
// Pet deaths bypass corpse eligibility in combat::death.
pub(crate) fn skinning_rows(ctx: &ReducerContext, entry: u32) -> Vec<LootRow> {
    let Some(template) = ctx.db.game_creature_template().entry().find(entry) else {
        return Vec::new();
    };
    if template.skin_loot_id == 0 {
        return Vec::new();
    }
    ctx.db
        .game_skinning_loot()
        .by_skin()
        .filter(&template.skin_loot_id)
        .map(LootRow::from)
        .collect()
}

pub(crate) fn skin_corpse(
    ctx: &ReducerContext,
    looter_guid: u64,
    corpse_guid: u64,
) -> Result<(), crate::Refusal> {
    let (_, mut corpse) =
        crate::loot::reach_corpse_to_skin(ctx, looter_guid, corpse_guid).map_err(String::from)?;
    if corpse.skinned {
        return Err("already skinned".into());
    }
    let rows = skinning_rows(ctx, corpse.entry);
    if rows.is_empty() {
        return Err("corpse has no skinning loot table".into());
    }
    let learned_skinning =
        crate::skill::skill_value(ctx, looter_guid, crate::skill::skill_line::SKINNING, false);
    if learned_skinning == 0 {
        return Err("you have not learned Skinning".into());
    }
    let required = required_skinning(corpse.level, learned_skinning);
    if learned_skinning < required {
        return Err(format!(
            "your Skinning skill ({learned_skinning}) is too low — need {required}"
        )
        .into());
    }
    if !crate::loot::corpse_is_looted(ctx, corpse_guid, corpse.money) {
        return Err("corpse still has loot".into());
    }

    let mut conditions = crate::loot::LootConditions::new(
        ctx,
        Some(crate::condition::Party::Unit(corpse_guid)),
        &[looter_guid],
    );
    let winners = crate::loot::roll_loot_rows(ctx, corpse_guid, rows, &mut conditions);
    for drop in conditions.kept(winners) {
        crate::items::grant_item(ctx, looter_guid, drop.item_entry, drop.count)?;
    }

    crate::skill::gain_profession_skill(ctx, looter_guid, crate::skill::skill_line::SKINNING, 1, 0);

    corpse.skinned = true;
    corpse.update(ctx);
    Ok(())
}

pub(crate) const FISH_POOL: &[u32] = &[6291, 6303, 6289];

/// The rolled catch as `(item_entry, count)`; with no winner, one fish from the pool.
pub(crate) fn pick_caught_fish(winner: Option<(u32, u32)>, pool_idx: usize) -> (u32, u32) {
    winner.unwrap_or_else(|| (FISH_POOL[pool_idx % FISH_POOL.len()], 1))
}

pub(crate) fn apply_fish(ctx: &ReducerContext, guid: u64) -> Result<(), crate::Refusal> {
    let player =
        crate::helpers::live_entity(ctx, guid).map_err(|_| "fisher not in world".to_string())?;
    if player.dead {
        return Err("dead players cannot fish".into());
    }
    crate::skill::learn_profession(
        ctx,
        guid,
        crate::skill::skill_line::FISHING,
        crate::skill::APPRENTICE_CAP,
    );
    let at = crate::world::position(ctx, &player);
    let rows: Vec<LootRow> = crate::terrain::zone_id_at(ctx, player.map_id, at.x, at.y)
        .map(|zone| {
            ctx.db
                .game_fishing_loot()
                .by_zone()
                .filter(&zone)
                .map(LootRow::from)
                .collect()
        })
        .unwrap_or_default();
    let mut conditions = crate::loot::LootConditions::new(ctx, None, &[guid]);
    let winners = crate::loot::roll_loot_rows(ctx, guid, rows, &mut conditions);
    let winner = conditions
        .kept(winners)
        .into_iter()
        .next()
        .map(|drop| (drop.item_entry, drop.count));
    let (fish, count) = pick_caught_fish(winner, ctx.random::<usize>());
    crate::items::grant_item(ctx, guid, fish, count)?;
    crate::skill::gain_profession_skill(ctx, guid, crate::skill::skill_line::FISHING, 1, 0);
    Ok(())
}

pub(crate) const DISENCHANT_MATS_ENTRY: u32 = 10940;
pub(crate) const DISENCHANT_MATS_COUNT: u32 = 1;

fn require_gear(ctx: &ReducerContext, entry: u32) -> Result<(), String> {
    const ITEM_CLASS_WEAPON: u8 = 2;
    const ITEM_CLASS_ARMOR: u8 = 4;
    let tmpl = ctx
        .db
        .game_item_template()
        .entry()
        .find(entry)
        .ok_or_else(|| format!("no template for item {entry}"))?;
    if tmpl.class != ITEM_CLASS_WEAPON && tmpl.class != ITEM_CLASS_ARMOR {
        return Err(format!(
            "item {entry} is not enchantable (weapon/armor only)"
        ));
    }
    Ok(())
}

pub(crate) fn apply_disenchant(
    ctx: &ReducerContext,
    guid: u64,
    slot: u8,
) -> Result<(), crate::Refusal> {
    let player =
        crate::helpers::live_entity(ctx, guid).map_err(|_| "enchanter not in world".to_string())?;
    if player.dead {
        return Err("dead players cannot disenchant".into());
    }
    let inst = crate::items::item_in_slot(ctx, guid, slot)
        .ok_or_else(|| format!("no item in slot {slot}"))?;
    if crate::trade::item_is_offered(ctx, guid, inst.guid) {
        return Err(crate::items::refused(lyracore_shared::item::ItemRefusal::NotRightNow).into());
    }
    require_gear(ctx, inst.entry)?;
    crate::skill::learn_profession(
        ctx,
        guid,
        crate::skill::skill_line::ENCHANTING,
        crate::skill::APPRENTICE_CAP,
    );
    // Grant materials before consuming the item so a full bag destroys nothing.
    crate::items::grant_item(ctx, guid, DISENCHANT_MATS_ENTRY, DISENCHANT_MATS_COUNT)?;
    crate::ItemInstance::delete(ctx, inst.guid);
    crate::skill::gain_profession_skill(ctx, guid, crate::skill::skill_line::ENCHANTING, 1, 0);
    Ok(())
}

pub(crate) fn apply_enchant_item(
    ctx: &ReducerContext,
    guid: u64,
    target_slot: u8,
    enchant_id: u32,
) -> Result<(), crate::Refusal> {
    let player =
        crate::helpers::live_entity(ctx, guid).map_err(|_| "enchanter not in world".to_string())?;
    if player.dead {
        return Err("dead players cannot enchant".into());
    }
    if !crate::items::is_known_enchant(ctx, enchant_id) {
        return Err(format!("unknown enchant {enchant_id}").into());
    }
    let mut inst = crate::items::item_in_slot(ctx, guid, target_slot)
        .ok_or_else(|| format!("no item in slot {target_slot}"))?;
    if crate::trade::item_is_offered(ctx, guid, inst.guid) {
        return Err(crate::items::refused(lyracore_shared::item::ItemRefusal::NotRightNow).into());
    }
    require_gear(ctx, inst.entry)?;
    crate::items::remove_items(ctx, guid, DISENCHANT_MATS_ENTRY, DISENCHANT_MATS_COUNT)?;

    inst.enchant_id = enchant_id;
    inst.update(ctx);
    crate::skill::gain_profession_skill(ctx, guid, crate::skill::skill_line::ENCHANTING, 1, 0);
    if target_slot <= crate::items::equip_slot::END {
        crate::spell::recompute_vitals(ctx, guid);
        crate::spell::recompute_sheet(ctx, guid);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skinning_switches_level_curves_at_skill_100() {
        assert_eq!(required_skinning(1, 1), 0);
        assert_eq!(required_skinning(10, 1), 0);
        assert_eq!(required_skinning(11, 9), 10);
        assert_eq!(required_skinning(19, 99), 90);
        assert_eq!(required_skinning(20, 99), 100);
        assert_eq!(required_skinning(20, 100), 100);
        assert_eq!(required_skinning(21, 100), 105);
        assert_eq!(required_skinning(60, 300), 300);
    }
}
