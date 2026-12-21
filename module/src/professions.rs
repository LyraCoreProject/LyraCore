use spacetimedb::ReducerContext;

use crate::game_creature_template;
use crate::game_fishing_loot;
use crate::game_item_template;
use crate::game_skinning_loot;
use crate::loot::LootRow;

#[spacetimedb::reducer]
pub fn set_skinning_skill_chance_steps(ctx: &ReducerContext, steps: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let mut config = crate::config::server_config(ctx);
    config.skinning_skill_chance_steps = steps;
    crate::config::save_server_config(ctx, config);
    Ok(())
}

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
    skin(ctx, looter_guid, corpse_guid, false)
}

pub(crate) fn open_skinning(
    ctx: &ReducerContext,
    looter_guid: u64,
    corpse_guid: u64,
) -> Result<(), crate::Refusal> {
    skin(ctx, looter_guid, corpse_guid, true)
}

// Spell::CheckCast 5940-5965. Only the current timed cast rolls, never a readiness probe.
fn skinning_roll_fails(
    required: u32,
    skill: u32,
    completion: bool,
    draw: impl FnOnce() -> u32,
) -> bool {
    completion
        && skill < 300
        && i64::from(required) > i64::from(skill) - 25 + i64::from(draw() % 63)
}

pub(crate) fn check_skinning(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    target: Option<&crate::WorldEntity>,
    completion: bool,
) -> Result<(), crate::spell::CastGateRefusal> {
    use crate::spell::{CastGateRefusal as Error, CastRefusalReason as R};
    let Some(corpse) = target.filter(|u| caster.is_player() && !u.is_player()) else {
        return Err(Error::other(R::BadTargets, "Skinning requires a creature"));
    };
    if !corpse.dead {
        return Err(Error::other(R::TargetNotDead, "the creature is alive"));
    }
    if corpse.unit_flags & lyracore_shared::constants::unit_flags::SKINNABLE == 0
        || corpse.skinned
        || skinning_rows(ctx, corpse.entry).is_empty()
    {
        return Err(Error::other(R::TargetUnskinnable, "creature has no skin"));
    }
    crate::loot::reach_corpse_to_skin(ctx, caster.guid, corpse.guid)
        .map_err(|_| Error::other(R::TargetNotLooted, "corpse is reserved"))?;
    let skill =
        crate::skill::skill_value(ctx, caster.guid, crate::skill::skill_line::SKINNING, false);
    let required = required_skinning(corpse.level, skill);
    if skill == 0 || skill < required {
        return Err(Error::other(R::LowCastLevel, "Skinning skill is too low"));
    }
    if !critter(ctx, corpse.entry) && !crate::loot::corpse_is_looted(ctx, corpse.guid, corpse.money)
    {
        return Err(Error::other(R::TargetNotLooted, "corpse still has loot"));
    }
    if skinning_roll_fails(required, skill, completion, || {
        crate::conformance_rolls::draw(
            ctx,
            crate::conformance_rolls::RollStream::Caster(caster.guid),
        )
    }) {
        return Err(Error::other(R::TryAgain, "Skinning attempt failed"));
    }
    Ok(())
}
fn critter(ctx: &ReducerContext, entry: u32) -> bool {
    ctx.db
        .game_creature_template()
        .entry()
        .find(entry)
        .is_some_and(|t| t.creature_type == crate::spell::CRITTER_TYPE)
}

#[test]
fn skinning_rolls_only_on_completion_below_cap_and_ties_succeed() {
    assert!(!skinning_roll_fails(299, 299, false, || panic!()));
    assert!(!skinning_roll_fails(300, 300, true, || panic!()));
    assert!(skinning_roll_fails(299, 299, true, || 24));
    assert!(!skinning_roll_fails(299, 299, true, || 25));
    assert!(!skinning_roll_fails(299, 299, true, || 62));
    assert!(skinning_roll_fails(0, 1, true, || 0));
}

pub(crate) fn skinning_target(
    ctx: &ReducerContext,
    looter_guid: u64,
    corpse_guid: u64,
) -> Result<(crate::WorldEntity, crate::WorldEntity, Vec<LootRow>), crate::Refusal> {
    let (skinner, corpse) =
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
    if !critter(ctx, corpse.entry) && !crate::loot::corpse_is_looted(ctx, corpse_guid, corpse.money)
    {
        return Err("corpse still has loot".into());
    }

    Ok((skinner, corpse, rows))
}

fn skin(
    ctx: &ReducerContext,
    looter_guid: u64,
    corpse_guid: u64,
    window: bool,
) -> Result<(), crate::Refusal> {
    let (skinner, mut corpse, rows) = skinning_target(ctx, looter_guid, corpse_guid)?;
    let mut conditions = crate::loot::LootConditions::new(
        ctx,
        Some(crate::condition::Party::Unit(corpse_guid)),
        &[looter_guid],
    );
    let winners = crate::loot::roll_loot_rows(ctx, corpse_guid, rows, &mut conditions);
    if window {
        crate::native::loot::close_window(ctx, looter_guid);
        crate::loot::purge_corpse_residue(ctx, corpse_guid);
        corpse.money = 0;
        crate::loot::tag::record_corpse_eligibility(ctx, corpse_guid, &[looter_guid]);
        crate::loot::insert_corpse_rows(
            ctx,
            corpse_guid,
            winners,
            &[looter_guid],
            crate::loot::UnneededQuestDrop::Drop,
            &mut conditions,
        );
        crate::native::loot::show_private_window(ctx, looter_guid, corpse_guid);
    } else {
        for drop in conditions.kept(winners) {
            crate::items::grant_item(ctx, looter_guid, drop.item_entry, drop.count)?;
        }
    }

    corpse.skinned = true;
    corpse.unit_flags &= !lyracore_shared::constants::unit_flags::SKINNABLE;
    let corpse = corpse.update(ctx);
    let elite = ctx
        .db
        .game_creature_template()
        .entry()
        .find(corpse.entry)
        .is_some_and(|template| !matches!(template.rank, 0 | 4));
    crate::skill::gain_skinning_skill(ctx, looter_guid, corpse.level, elite);

    crate::encounter::dungeons::blackrock_spire::skinned(ctx, &corpse, &skinner);
    if window {
        crate::loot::refresh_lootable(ctx, corpse_guid);
    }
    Ok(())
}

pub(crate) const FISH_POOL: &[u32] = &[6291, 6303, 6289];

// Keep the ordinary catch and any eligible quest drops that rolled alongside it.
fn catches(drops: Vec<crate::loot::LootDrop>, pool_idx: usize) -> Vec<(u32, u32)> {
    let mut caught = Vec::new();
    for drop in drops {
        if caught.is_empty() || drop.quest_only {
            caught.push((drop.item_entry, drop.count));
        }
    }
    if caught.is_empty() {
        caught.push((FISH_POOL[pool_idx % FISH_POOL.len()], 1));
    }
    caught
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
    let rows: Vec<LootRow> =
        crate::terrain::zone_id_at_height(ctx, player.map_id, at.x, at.y, at.z)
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
    for (fish, count) in catches(conditions.kept(winners), ctx.random::<usize>()) {
        crate::items::grant_item(ctx, guid, fish, count)?;
    }
    crate::skill::gain_profession_skill(ctx, guid, crate::skill::skill_line::FISHING, 1, 0);
    Ok(())
}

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

// The gateway and debug reducers supply no recipe spell. Native casts train
// through the actual SkillLineAbility after the item operation succeeds.
pub(crate) fn apply_disenchant(
    ctx: &ReducerContext,
    guid: u64,
    slot: u8,
) -> Result<(), crate::Refusal> {
    disenchant(ctx, guid, slot)?;
    crate::skill::learn_profession(
        ctx,
        guid,
        crate::skill::skill_line::ENCHANTING,
        crate::skill::APPRENTICE_CAP,
    );
    crate::skill::gain_profession_skill(ctx, guid, crate::skill::skill_line::ENCHANTING, 1, 0);
    Ok(())
}

fn disenchant(ctx: &ReducerContext, guid: u64, slot: u8) -> Result<(), crate::Refusal> {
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
    crate::loot::disenchant(ctx, guid, inst)?;
    Ok(())
}

pub(crate) fn apply_enchant_item(
    ctx: &ReducerContext,
    guid: u64,
    target_slot: u8,
    enchant_id: u32,
) -> Result<(), crate::Refusal> {
    enchant_item(ctx, guid, target_slot, enchant_id)?;
    crate::skill::gain_profession_skill(ctx, guid, crate::skill::skill_line::ENCHANTING, 1, 0);
    Ok(())
}

fn enchant_item(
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
    let inst = crate::items::item_in_slot(ctx, guid, target_slot)
        .ok_or_else(|| format!("no item in slot {target_slot}"))?;
    if crate::trade::item_is_offered(ctx, guid, inst.guid) {
        return Err(crate::items::refused(lyracore_shared::item::ItemRefusal::NotRightNow).into());
    }
    require_gear(ctx, inst.entry)?;
    const STRANGE_DUST: u32 = 10940;
    crate::items::remove_items(ctx, guid, STRANGE_DUST, 1)?;

    set_permanent_enchant(ctx, guid, inst, enchant_id);
    Ok(())
}

/// The caller has already paid the spell's reagents or the operator fixture's cost.
pub(crate) fn set_permanent_enchant(
    ctx: &ReducerContext,
    caster: u64,
    mut item: crate::ItemInstance,
    enchant: u32,
) {
    if item.enchant_id != enchant {
        crate::native::inventory::enchantment_log(ctx, caster, &item, item.enchant_id, enchant);
    }
    item.enchant_id = enchant;
    let item = item.update(ctx);
    if item.slot <= crate::items::equip_slot::END {
        crate::spell::recompute_vitals(ctx, item.owner_guid);
        crate::spell::recompute_sheet(ctx, item.owner_guid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ordinary_catch_does_not_displace_quest_drops() {
        let drop = |item_entry, quest_only| crate::loot::LootDrop {
            item_entry,
            count: 1,
            quest_only,
            condition_id: 0,
        };
        assert_eq!(
            catches(vec![drop(1, false), drop(2, false), drop(3, true)], 0),
            [(1, 1), (3, 1)]
        );
        assert_eq!(catches(vec![drop(3, true)], 0), [(3, 1)]);
        assert_eq!(catches(Vec::new(), 1), [(FISH_POOL[1], 1)]);
    }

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
