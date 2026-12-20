//! vmangos DoLootRelease and the chest branches of GameObject::Update.
use super::*;

/// A final claim survives unloading the raid. The low 64 bits identify the
/// original spawn or tagged pool point, never the transient copy. The upper
/// bits bind its template so a different placement reusing the ID is unaffected.
#[table(
    accessor = game_depleted_raid_chest,
    index(accessor = by_instance_key, btree(columns = [instance_id, key]))
)]
pub struct DepletedRaidChest {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub instance_id: u64,
    pub key: u128,
}

crate::outside_table_catalog!(game_depleted_raid_chest);

fn placement_key(source: u64, entry: u32) -> u128 {
    (u128::from(entry) << 64) | u128::from(source)
}

pub(crate) fn depleted_chests(ctx: &ReducerContext, instance_id: u64) -> Vec<u128> {
    ctx.db
        .game_depleted_raid_chest()
        .by_instance_key()
        .filter(instance_id)
        .map(|row| row.key)
        .collect()
}

pub(super) fn clear_instance(ctx: &ReducerContext, instance_id: u64) {
    ctx.db
        .game_depleted_raid_chest()
        .by_instance_key()
        .delete(instance_id);
}

pub(crate) fn restore_depleted_chests(ctx: &ReducerContext, instance_id: u64, keys: &[u128]) {
    let rows = ctx.db.game_depleted_raid_chest();
    for &key in keys {
        if rows
            .by_instance_key()
            .filter((instance_id, key))
            .next()
            .is_none()
        {
            rows.insert(DepletedRaidChest {
                id: 0,
                instance_id,
                key,
            });
        }
    }
}

pub(crate) fn raid_chest_depleted(
    ctx: &ReducerContext,
    instance_id: u64,
    source: u64,
    entry: u32,
) -> bool {
    instance_id != 0
        && ctx
            .db
            .game_depleted_raid_chest()
            .by_instance_key()
            .filter((instance_id, placement_key(source, entry)))
            .next()
            .is_some()
}

pub(super) fn depleted(ctx: &ReducerContext, object: &GameObject) -> bool {
    object.instance_id != 0
        && placement_guid(ctx, object).is_some_and(|source| {
            raid_chest_depleted(ctx, object.instance_id, source, object.template_entry)
        })
}

/// LootMgr.cpp AddItem, FillQuestLoot and FillNonQuestNonFFAConditionalLoot
/// count outstanding claims, independently of who can take them right now.
/// A retained quest candidate with no assigned slots has never been counted.
pub(super) fn holds_loot(ctx: &ReducerContext, guid: u64) -> bool {
    use crate::loot::game_loot_quest_slots;
    crate::loot::purse(ctx, guid) != 0
        || ctx
            .db
            .game_corpse_loot()
            .by_corpse()
            .filter(guid)
            .any(|row| {
                if row.reserved_for != 0
                    || row.withheld
                    || row.master_only
                    || row.designated_looter_guid != 0
                {
                    return true;
                }
                if row.quest_only {
                    // A legacy roll without projections has no proof of an empty claim list.
                    return ctx
                        .db
                        .game_loot_quest_slots()
                        .loot_id()
                        .find(row.id)
                        .is_none_or(|slots| !slots.viewers.is_empty());
                }
                row.condition_id == 0 || row.chest_counted(ctx)
            })
}

/// Called only after a successful take, before release can run scripts or a
/// disconnect can discard the roll. Unclaimed personal rows still count.
pub(crate) fn record_chest_claim(ctx: &ReducerContext, source_guid: u64) {
    if !is_gameobject_guid(source_guid) || script::is_summon(source_guid) {
        return;
    }
    let Some(object) = ctx.db.game_gameobject().guid().find(source_guid) else {
        return;
    };
    if object.instance_id == 0
        || object.despawned
        || holds_loot(ctx, source_guid)
        || ctx
            .db
            .game_map()
            .id()
            .find(object.map_id)
            .is_none_or(|map| map.map_type != crate::instance::MAP_TYPE_RAID)
    {
        return;
    }
    let Some(source) = placement_guid(ctx, &object) else {
        return;
    };
    if source == source_guid || summoned_only_spawn(ctx, source) {
        return;
    }
    let Some(template) = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
    else {
        return;
    };
    if template.type_id != go_type::CHEST || base_delay(ctx, &object, Some(&template)) != 0 {
        return;
    }
    let config = settings(ctx, template.entry);
    if config.restock_secs != 0 || (config.min != 0 && config.max > config.min) {
        return;
    }
    restore_depleted_chests(
        ctx,
        object.instance_id,
        &[placement_key(source, template.entry)],
    );
}

/// Reserve the selected branch at each level, even across an event unload
/// which removes all the physical copies and child selection rows.
pub(super) fn reserved_pools(ctx: &ReducerContext, scope: PoolScope) -> HashSet<u32> {
    let mut reserved = HashSet::new();
    let PoolScope::Instance {
        instance_id,
        map_id,
    } = scope
    else {
        return reserved;
    };
    for key in depleted_chests(ctx, instance_id) {
        let source = key as u64;
        let Some(point) = pool_point_id_of(source) else {
            continue;
        };
        let Some(member) = ctx.db.game_gameobject_pool_member().point_id().find(point) else {
            continue;
        };
        if member.map_id != map_id || placement_key(source, member.template_entry) != key {
            continue;
        }
        let mut pool = member.pool_id;
        for _ in 0..=MAX_POOL_DEPTH {
            if pool == 0 || !reserved.insert(pool) {
                break;
            }
            let Some(link) = ctx.db.game_gameobject_pool_link().pool_id().find(pool) else {
                break;
            };
            pool = link.parent_pool_id;
        }
    }
    reserved
}

/// The indexed object deadline wakes both kinds of cooldown. Keep a summon’s
/// own end here while a shorter cooldown occupies the deadline.
#[table(accessor = game_chest_cooldown)]
pub struct ChestCooldown {
    #[primary_key]
    pub go_guid: u64,
    pub restocking: bool,
    pub summon_end: u64,
}

crate::outside_table_catalog!(game_chest_cooldown);

pub(super) fn clear(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_chest_cooldown().go_guid().delete(guid);
}

fn cooldown(ctx: &ReducerContext, guid: u64) -> Option<ChestCooldown> {
    ctx.db.game_chest_cooldown().go_guid().find(guid)
}

pub(super) fn restocking(ctx: &ReducerContext, guid: u64) -> bool {
    cooldown(ctx, guid).is_some_and(|timer| timer.restocking)
}

fn summon_end(ctx: &ReducerContext, chest: &GameObject) -> u64 {
    if !summoned_only(ctx, chest) {
        return 0;
    }
    cooldown(ctx, chest.guid).map_or(chest.respawn_at_micros, |timer| timer.summon_end)
}

pub(super) fn close(ctx: &ReducerContext, mut chest: GameObject, restock_secs: u32) {
    let summon_end = summon_end(ctx, &chest);
    let restocking = restock_secs != 0;
    let due = if restocking {
        // GameObject::Update readies the chest at cooldownTime <= time(nullptr).
        (crate::time::now_secs(ctx) + u64::from(restock_secs)) * 1_000_000
    } else {
        // An activated chest expires strictly after the deadline second.
        activation_deadline(now_micros(ctx), PARTLY_LOOTED_CHEST_SECS, 0)
    };
    clear(ctx, chest.guid);
    ctx.db.game_chest_cooldown().insert(ChestCooldown {
        go_guid: chest.guid,
        restocking,
        summon_end,
    });
    let already_closed = chest.state == 0;
    chest.state = 0;
    chest.respawn_at_micros = if summon_end == 0 {
        due
    } else {
        due.min(summon_end)
    };
    let chest = chest.update(ctx);
    // Closing an open chest already sends the dynamic flags with its state.
    if restocking && already_closed {
        crate::native::object::restock_changed(ctx, &chest);
    }
}

pub(super) fn elapsed(ctx: &ReducerContext, mut chest: GameObject, template: &GameObjectTemplate) {
    if let Some(timer) = cooldown(ctx, chest.guid) {
        if timer.summon_end != 0 && timer.summon_end <= now_micros(ctx) {
            hide(ctx, chest);
        } else if timer.restocking {
            clear(ctx, chest.guid);
            chest.respawn_at_micros = timer.summon_end;
            let chest = chest.update(ctx);
            crate::native::object::restock_changed(ctx, &chest);
        } else {
            deactivate(ctx, chest, template, settings(ctx, template.entry));
        }
    } else if !loot_window_open(ctx, chest.guid) {
        // The initial open has no partial-release cooldown.
        if summoned_only(ctx, &chest) {
            hide(ctx, chest);
        } else {
            deactivate(ctx, chest, template, settings(ctx, template.entry));
        }
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
struct Settings {
    restock_secs: u32,
    min: u32,
    max: u32,
}

impl Settings {
    fn from_words(words: &[i32]) -> Self {
        let word = |i: usize| words.get(i).copied().unwrap_or_default() as u32;
        Self {
            restock_secs: if word(3) == 0 { word(2) } else { 0 },
            min: word(4),
            max: word(5),
        }
    }
}

pub(super) fn restock_delay(ctx: &ReducerContext, entry: u32) -> u32 {
    settings(ctx, entry).restock_secs
}

fn settings(ctx: &ReducerContext, entry: u32) -> Settings {
    ctx.db
        .game_gameobject_query()
        .entry()
        .find(entry)
        .map_or_else(Settings::default, |row| Settings::from_words(&row.data))
}

// Default Mining.Amount and Mining.Next rates are both 1. The skill bonus
// adds percentage points to the exponential chance.
fn vein_chance(uses: u32, max: u32, skill: u32, required: u32) -> f32 {
    let bonus = skill as f32 / (required as f32 + 25.0);
    (100.0 * 0.8_f64.powf(4.0 * f64::from(uses) / f64::from(max)) + f64::from(bonus)) as f32
}

fn vein_reopens(
    ctx: &ReducerContext,
    guid: u64,
    looter: u64,
    lock: u32,
    settings: &Settings,
) -> bool {
    if settings.min == 0 || settings.max <= settings.min {
        return false;
    }
    let counts = ctx.db.game_gameobject_uses();
    let previous = counts.guid().find(guid);
    let uses = previous
        .as_ref()
        .map_or(1, |row| row.count.saturating_add(1));
    if uses >= settings.max {
        return false;
    }
    if uses >= settings.min {
        let required = ctx
            .db
            .game_lock()
            .by_lock()
            .filter(&lock)
            .find(|row| row.index == 0)
            .map_or(175, |row| row.required_skill);
        let skill = crate::skill::skill_value(ctx, looter, crate::skill::skill_line::MINING, false);
        let roll = ctx.random::<f64>() * 100.0;
        if roll >= f64::from(vein_chance(uses, settings.max, skill, required)) {
            return false;
        }
    }
    let row = GameObjectUses { guid, count: uses };
    if previous.is_some() {
        counts.guid().update(row);
    } else {
        counts.insert(row);
    }
    true
}

fn party_quest_drop(quest_only: bool, reserved_for: u64, flags: impl FnOnce() -> u32) -> bool {
    const ITEM_FLAG_PARTY_LOOT: u32 = 0x800;
    quest_only && reserved_for == 0 && flags() & ITEM_FLAG_PARTY_LOOT != 0
}

// FillQuestLoot preserves the original shared candidate after a viewer takes
// their personal copy. DoLootRelease checks it before events or depletion.
pub(super) fn temporary_party_loot(ctx: &ReducerContext, chest: &GameObject) -> bool {
    use crate::game_item_template;
    summoned_only(ctx, chest)
        && ctx
            .db
            .game_corpse_loot()
            .by_corpse()
            .filter(chest.guid)
            .any(|row| {
                party_quest_drop(row.quest_only, row.reserved_for, || {
                    ctx.db
                        .game_item_template()
                        .entry()
                        .find(row.item_entry)
                        .map_or(0, |item| item.item_flags)
                })
            })
}

pub(super) fn ready(ctx: &ReducerContext, mut chest: GameObject) {
    discard_loot(ctx, chest.guid);
    chest.state = 0;
    chest.respawn_at_micros = summon_end(ctx, &chest);
    clear(ctx, chest.guid);
    chest.update(ctx);
}

pub(super) fn emptied(
    ctx: &ReducerContext,
    looter: u64,
    chest: GameObject,
    template: &GameObjectTemplate,
) {
    let settings = settings(ctx, template.entry);
    if vein_reopens(ctx, chest.guid, looter, template.lock_id, &settings) {
        ready(ctx, chest);
    } else {
        deactivate(ctx, chest, template, settings);
    }
}

fn deactivate(
    ctx: &ReducerContext,
    chest: GameObject,
    template: &GameObjectTemplate,
    settings: Settings,
) {
    ctx.db.game_gameobject_uses().guid().delete(chest.guid);
    if settings.restock_secs == 0 {
        despawn_chest(ctx, chest, template);
    } else {
        discard_loot(ctx, chest.guid);
        close(ctx, chest, settings.restock_secs);
    }
}

// Player::SendLoot runs UpdateLooterGuid twice. Keep the current eligible turn
// for this fill, then select the next eligible member for the following fill.
fn next_turn(method: u8, cursor: u32, nearby: &[bool]) -> Option<u32> {
    use crate::group::loot_method;
    use crate::loot::rolls::advance_rr_cursor;
    if matches!(method, loot_method::MASTER | loot_method::FFA) {
        return None;
    }
    let (_, after) = advance_rr_cursor(nearby, cursor)?;
    advance_rr_cursor(nearby, after).map(|(index, _)| index as u32)
}

pub(super) fn group_fill(
    ctx: &ReducerContext,
    chest: &GameObject,
    template: &GameObjectTemplate,
    opener: &crate::WorldEntity,
) -> (Vec<u64>, Option<u64>) {
    use crate::game_group;
    use lyracore_shared::faction::team_for_race;
    // GameObjectDefines.h chest.groupLootRules is query word 15.
    if template.data1 == 0
        || template.type_id != go_type::CHEST
        || !ctx
            .db
            .game_gameobject_query()
            .entry()
            .find(template.entry)
            .is_some_and(|query| query.data.get(15).is_some_and(|&word| word != 0))
    {
        return (Vec::new(), None);
    }
    let Some((_, mut group)) = crate::group::active_membership(ctx, opener.guid)
        .ok()
        .flatten()
    else {
        return (Vec::new(), None);
    };
    let mut members = crate::group::members_of(ctx, group.group_id);
    members.sort_unstable_by_key(|member| member.id);
    let reach = crate::loot::LootRewardReach::of_gameobject(chest);
    let mut looters = Vec::new();
    let mut nearby = Vec::new();
    let mut owner = Some(opener.guid);
    for member in members {
        let guid = member.character_guid;
        let unit = ctx.db.game_world_entity().guid().find(guid);
        let race = unit
            .as_ref()
            .map(crate::WorldEntity::race)
            .or_else(|| crate::helpers::character_by_guid(ctx, guid).map(|c| c.race));
        if race.is_some_and(|race| team_for_race(race) != team_for_race(opener.race())) {
            owner = None;
        }
        // FillLoot receives no distance anchor for chests. Only rotation is local.
        nearby.push(unit.as_ref().is_some_and(|unit| reach.includes(ctx, unit)));
        if unit.is_some() {
            looters.push(guid);
        }
    }
    if let Some(next) = next_turn(group.loot_method, group.rr_cursor, &nearby) {
        group.rr_cursor = next;
        ctx.db.game_group().group_id().update(group);
    }
    (looters, owner)
}

#[test]
fn group_chests_skip_absent_turns_and_leave_master_and_free_loot_alone() {
    use crate::group::loot_method::*;
    let nearby = [false, true, false, true];
    assert_eq!(next_turn(GROUP, 0, &nearby), Some(3));
    assert_eq!(next_turn(ROUND_ROBIN, 3, &nearby), Some(1));
    assert_eq!(next_turn(NEED_BEFORE_GREED, 2, &nearby), Some(1));
    assert_eq!(next_turn(GROUP, 0, &[false, true]), Some(1));
    assert_eq!(next_turn(MASTER, 1, &nearby), None);
    assert_eq!(next_turn(FFA, 1, &nearby), None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_shared_party_quest_candidate_rearms_a_temporary_chest() {
        assert!(party_quest_drop(true, 0, || 0x801));
        assert!(!party_quest_drop(true, 0, || 1));
        assert!(!party_quest_drop(false, 0, || unreachable!()));
        assert!(!party_quest_drop(true, 42, || unreachable!()));
    }

    #[test]
    fn consumable_overrides_restock_without_changing_vein_limits() {
        assert_eq!(Settings::from_words(&[]), Settings::default());
        assert_eq!(
            Settings::from_words(&[0, 0, 30, 0, 2, 4]),
            Settings {
                restock_secs: 30,
                min: 2,
                max: 4
            }
        );
        assert_eq!(
            Settings::from_words(&[0, 0, 30, 1, 2, 4]),
            Settings {
                restock_secs: 0,
                min: 2,
                max: 4
            }
        );
    }

    #[test]
    fn mining_skill_adds_percentage_points_to_the_remaining_vein_chance() {
        assert_eq!(vein_chance(1, 4, 0, 175), 80.0);
        assert_eq!(vein_chance(2, 4, 300, 175), 65.5);
        assert_eq!(vein_chance(3, 4, 150, 50), 53.2);
    }
}
