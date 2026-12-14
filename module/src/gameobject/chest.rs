//! vmangos DoLootRelease and the chest branches of GameObject::Update.
use super::*;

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
    let delay = if restocking {
        u64::from(restock_secs) * 1_000_000
    } else {
        PARTLY_LOOTED_CHEST_MICROS
    };
    let due = now_micros(ctx) + delay;
    clear(ctx, chest.guid);
    ctx.db.game_chest_cooldown().insert(ChestCooldown {
        go_guid: chest.guid,
        restocking,
        summon_end,
    });
    chest.state = 0;
    chest.respawn_at_micros = if summon_end == 0 {
        due
    } else {
        due.min(summon_end)
    };
    chest.update(ctx);
}

pub(super) fn elapsed(ctx: &ReducerContext, mut chest: GameObject, template: &GameObjectTemplate) {
    if let Some(timer) = cooldown(ctx, chest.guid) {
        if timer.summon_end != 0 && timer.summon_end <= now_micros(ctx) {
            hide(ctx, chest);
        } else if timer.restocking {
            clear(ctx, chest.guid);
            chest.respawn_at_micros = timer.summon_end;
            chest.update(ctx);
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
    crate::loot::reap_corpse_loot_family(ctx, chest.guid);
    close_loot_windows(ctx, chest.guid);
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
        crate::loot::reap_corpse_loot_family(ctx, chest.guid);
        close_loot_windows(ctx, chest.guid);
        close(ctx, chest, settings.restock_secs);
    }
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
