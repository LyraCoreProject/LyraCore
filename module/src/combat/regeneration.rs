use lyracore_shared::{packing::power_type::MANA, spell::taxonomy::*};
use spacetimedb::{table, ReducerContext, Table};

use crate::modifiers::stacked_amount;
use crate::{game_creature_template, game_spell, game_world_entity, WorldEntity};

#[table(
    accessor = game_character_regeneration,
    index(accessor = by_next_tick, btree(columns = [next_tick_ms]))
)]
pub struct CharacterRegeneration {
    #[primary_key]
    pub character_guid: u64,
    pub health_fraction: f32,
    pub next_tick_ms: u64,
}

crate::character_owned!(delete, fn sweep_delete_game_character_regeneration(ctx, character_guid) {
    ctx.db.game_character_regeneration().character_guid().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_character_regeneration(ctx, character_guid, io) {
    table = game_character_regeneration,
    primary_key = character_guid,
});

const TICK_MS: u64 = 2000;
// Parked deadlines start here plus their grid phase: nothing to regenerate, or out of the world.
const PARKED_MS: u64 = u64::MAX - TICK_MS;

fn parked(deadline_ms: u64) -> u64 {
    PARKED_MS + deadline_ms % TICK_MS
}

/// The deadline a parked row resumes from: its grid phase, which lies before any real clock.
fn unparked(deadline_ms: u64) -> u64 {
    deadline_ms.checked_sub(PARKED_MS).unwrap_or(deadline_ms)
}

fn now_ms(ctx: &ReducerContext) -> u64 {
    crate::time::now(ctx).to_micros_since_unix_epoch().max(0) as u64 / 1000
}

fn state(ctx: &ReducerContext, e: &WorldEntity) -> CharacterRegeneration {
    let rows = ctx.db.game_character_regeneration();
    rows.character_guid().find(e.guid).unwrap_or_else(|| {
        rows.insert(CharacterRegeneration {
            character_guid: e.guid,
            health_fraction: 0.0,
            next_tick_ms: now_ms(ctx).saturating_add(
                if e.health < e.max_health || mana_below_max(e) {
                    0
                } else {
                    TICK_MS
                },
            ),
        })
    })
}

pub(crate) fn enter_character_regeneration(ctx: &ReducerContext, e: &WorldEntity) {
    let mut row = state(ctx, e);
    if row.next_tick_ms >= PARKED_MS {
        row.next_tick_ms = unparked(row.next_tick_ms);
        ctx.db
            .game_character_regeneration()
            .character_guid()
            .update(row);
    }
}

/// Makes the Character's next tick due now instead of on its two-second grid.
pub(crate) fn regenerate_at_once(ctx: &ReducerContext, e: &WorldEntity) {
    let mut row = state(ctx, e);
    row.next_tick_ms = now_ms(ctx);
    ctx.db
        .game_character_regeneration()
        .character_guid()
        .update(row);
}

pub(crate) fn activate_character_regeneration(
    ctx: &ReducerContext,
    old: &WorldEntity,
    e: &WorldEntity,
) {
    if e.dead || (!old.dead && (old.regeneration_pending || !e.regeneration_pending)) {
        return;
    }
    let now = now_ms(ctx);
    let mut row = state(ctx, e);
    let deadline_ms = unparked(row.next_tick_ms);
    if old.dead && !e.dead {
        row.next_tick_ms = now;
    } else if deadline_ms <= now {
        row.next_tick_ms = next_tick_after(deadline_ms, now);
    } else if deadline_ms != row.next_tick_ms {
        row.next_tick_ms = deadline_ms;
    } else {
        return;
    }
    ctx.db
        .game_character_regeneration()
        .character_guid()
        .update(row);
}

#[derive(Default)]
struct Bonuses {
    mana_per_five: f32,
    health_per_five: f32,
    food_per_tick: f32,
    spirit_mana_rate: f32,
    spirit_health_rate: f32,
    combat_health_pct: f32,
    casting_mana_pct: f32,
    polymorphed: bool,
}

impl Bonuses {
    fn read(ctx: &ReducerContext, e: &WorldEntity) -> Self {
        let mut bonuses = Self {
            spirit_mana_rate: 1.0,
            spirit_health_rate: 1.0,
            mana_per_five: crate::items::equipped_stat_bonus(
                ctx,
                e.guid,
                crate::items::EquipStat::ManaPerFive,
            ) as f32,
            health_per_five: crate::items::equipped_stat_bonus(
                ctx,
                e.guid,
                crate::items::EquipStat::HealthPerFive,
            ) as f32,
            ..Self::default()
        };
        let now = crate::time::now(ctx);
        for aura in crate::spell::auras_on(ctx, e.guid)
            .filter(|aura| !crate::spell::is_due_for_expiry(aura.eff_kind, aura.expires_at, now))
        {
            let amount = stacked_amount(aura.amount, aura.stacks) as f32;
            match aura.eff_kind {
                A_MOD_POWER_REGEN if aura.eff_p0 == i32::from(MANA) => {
                    bonuses.mana_per_five += amount
                }
                A_MOD_HEALTH_REGEN => bonuses.health_per_five += amount,
                A_MOD_REGEN => {
                    bonuses.food_per_tick +=
                        amount * 2000.0 / if aura.eff_p1 > 0 { aura.eff_p1 } else { 5000 } as f32
                }
                A_MOD_HEALTH_REGEN_PCT => bonuses.spirit_health_rate *= (100.0 + amount) / 100.0,
                A_MOD_POWER_REGEN_PCT if aura.eff_p0 == i32::from(MANA) => {
                    bonuses.spirit_mana_rate *= (100.0 + amount) / 100.0
                }
                A_COMBAT_HEALTH_REGEN_PCT => bonuses.combat_health_pct += amount,
                A_MANA_REGEN_INTERRUPT => bonuses.casting_mana_pct += amount,
                A_CONTROL if aura.eff_p0 == M_POLY => {
                    bonuses.polymorphed |= ctx
                        .db
                        .game_spell()
                        .spell_id()
                        .find(aura.spell_id)
                        .is_some_and(|spell| spell.mechanic == 17);
                }
                _ => {}
            }
        }
        bonuses.casting_mana_pct = bonuses.casting_mana_pct.min(100.0);
        bonuses
    }

    fn mana_per_tick(&self, class: u8, spirit: u32, casting: bool) -> u32 {
        let spirit = mana_per_second(class, spirit) * self.spirit_mana_rate;
        let rate = self.mana_per_five / 5.0
            + spirit
                * if casting {
                    self.casting_mana_pct / 100.0
                } else {
                    1.0
                };
        (rate * 2.0).max(0.0) as u32
    }
}

// The first grid point after `now`; missed ticks are dropped, not paid out in a burst.
fn next_tick_after(deadline_ms: u64, now: u64) -> u64 {
    deadline_ms.saturating_add(((now - deadline_ms) / TICK_MS + 1) * TICK_MS)
}

pub(super) fn regenerate_characters(ctx: &ReducerContext) {
    let now = now_ms(ctx);
    let rows = ctx.db.game_character_regeneration();
    // A deadline over one tick ahead was stamped before the clock stepped back.
    let due: Vec<_> = rows
        .by_next_tick()
        .filter(..=now)
        .chain(
            rows.by_next_tick()
                .filter(now.saturating_add(TICK_MS + 1)..PARKED_MS),
        )
        .collect();
    for mut row in due {
        let recovering = ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.character_guid)
            .filter(|e| {
                e.type_mask == lyracore_shared::constants::type_mask::PLAYER
                    && e.regeneration_pending
            });
        let Some(mut e) = recovering else {
            row.next_tick_ms = parked(row.next_tick_ms);
            rows.character_guid().update(row);
            continue;
        };
        row.next_tick_ms = next_tick_after(row.next_tick_ms.min(now), now);
        if e.health >= e.max_health && !mana_below_max(&e) {
            ctx.db
                .game_character_regeneration()
                .character_guid()
                .update(row);
            continue;
        }
        let bonuses = Bonuses::read(ctx, &e);
        let in_combat = e.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0
            || super::is_engaged(ctx, e.guid);
        let class = (e.unit_bytes_0 >> 8) as u8;
        let before = (e.health, e.power, e.reserve_power);
        if mana_below_max(&e) {
            let gain = bonuses.mana_per_tick(class, e.spirit, now < e.mana_regen_paused_until_ms);
            e.gain_power(MANA, gain);
        }
        if e.health < e.max_health
            && (!in_combat
                || bonuses.combat_health_pct != 0.0
                || bonuses.health_per_five != 0.0
                || bonuses.polymorphed)
        {
            let gain = health_per_tick(&e, class, in_combat, &bonuses) + row.health_fraction;
            row.health_fraction = gain - gain as i32 as f32;
            e.health = e
                .health
                .saturating_add((gain as i32).max(0) as u32)
                .min(e.max_health);
        }
        ctx.db
            .game_character_regeneration()
            .character_guid()
            .update(row);
        let guid = e.guid;
        if before != (e.health, e.power, e.reserve_power) {
            e.update(ctx);
        }
        // Its folds are done; held rows of every regenerated Character would pile up in the firing.
        crate::pass::forget_auras(guid);
        crate::items::forget_equipped_summary(guid);
    }
}

fn mana_below_max(e: &WorldEntity) -> bool {
    e.pool(MANA).is_some_and(|pool| pool.current < pool.max)
}

// vmangos `Unit::GetRegenMPPerSpirit`, which halves the per-tick rate to a per-second rate.
fn mana_per_second(class: u8, spirit: u32) -> f32 {
    let spirit = spirit as f32;
    match class {
        2 | 3 | 9 | 11 => (spirit / 5.0 + 15.0) / 2.0,
        5 | 8 => (spirit / 4.0 + 12.5) / 2.0,
        7 => (spirit / 5.0 + 17.0) / 2.0,
        _ => 0.0,
    }
}

/// vmangos `Creature::UpdateManaRegen`: the mana a creature in combat gains each regeneration, from
/// its template's unit class and its level's spirit and intellect.
pub(crate) fn creature_mana_per_regeneration(ctx: &ReducerContext, e: &WorldEntity) -> f32 {
    let template = ctx.db.game_creature_template().entry().find(e.entry);
    let unit_class = template.as_ref().map_or(0, |template| template.unit_class);
    // vmangos `Pet::InitStatsForLevel`: a summoned pet takes its stats from `pet_levelstats`.
    let pet = crate::creatures::pet_power::is_character_pet(e)
        .then(|| crate::creatures::catalogue::pet_level_stats(ctx, e.entry, e.level))
        .flatten();
    let (intellect, spirit) = match pet {
        Some(stats) => (stats.intellect, stats.spirit),
        None => template
            .and_then(|template| crate::creatures::catalogue::level_stats(ctx, &template, e.level))
            .map_or((0, 0), |stats| (stats.intellect, stats.spirit)),
    };
    let bonuses = Bonuses::read(ctx, e);
    creature_mana_rate(
        unit_class,
        crate::modifiers::stat_from_base(ctx, e.guid, spirit, STAT_SPI),
        crate::modifiers::stat_from_base(ctx, e.guid, intellect, STAT_INT),
        &bonuses,
    )
}

fn creature_mana_rate(unit_class: u8, spirit: u32, intellect: u32, bonuses: &Bonuses) -> f32 {
    let intellect = intellect.max(1) as f32;
    (mana_per_second(unit_class, spirit) * bonuses.spirit_mana_rate
        + bonuses.mana_per_five / 5.0
        + 0.6 * intellect.sqrt() / 5.0)
        * 5.0
}

fn health_per_tick(e: &WorldEntity, class: u8, in_combat: bool, bonuses: &Bonuses) -> f32 {
    let mut gain = if bonuses.polymorphed {
        e.max_health as f32 / 10.0
    } else {
        let base = health_per_spirit(class, e.spirit);
        let mut gain = base
            * if in_combat {
                bonuses.combat_health_pct / 100.0
            } else {
                bonuses.spirit_health_rate
            };
        if e.unit_bytes_1 & 0xff != 0 {
            gain *= 1.5;
        }
        if !in_combat {
            gain += bonuses.food_per_tick;
        }
        gain
    };
    gain += 2.0 * (bonuses.health_per_five / 5.0);
    gain
}

fn health_per_spirit(class: u8, spirit: u32) -> f32 {
    let spirit = f64::from(spirit);
    (match class {
        1 => spirit * 1.26 - 22.6,
        2 => spirit * 0.25,
        3 => spirit * 0.43 - 5.5,
        4 => spirit * 0.84 - 13.0,
        5 => spirit * 0.15 + 1.4,
        7 => spirit * 0.28 - 3.6,
        8 | 11 => spirit * 0.11 + 1.0,
        9 => spirit * 0.12 + 1.5,
        _ => 0.0,
    })
    .max(0.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_mana_formulas_are_class_specific_and_ignore_level() {
        for (class, expected) in [
            (2, 17.5),
            (3, 17.5),
            (5, 18.75),
            (7, 18.5),
            (8, 18.75),
            (9, 17.5),
            (11, 17.5),
        ] {
            assert_eq!(mana_per_second(class, 100), expected);
        }
    }

    #[test]
    fn mana_regeneration_truncates_each_tick_after_adding_mp5_and_spirit() {
        let mut bonuses = Bonuses {
            mana_per_five: 12.0,
            spirit_mana_rate: 1.0,
            ..Bonuses::default()
        };
        assert_eq!(bonuses.mana_per_tick(8, 100, true), 4);
        assert_eq!(bonuses.mana_per_tick(8, 100, false), 42);
        bonuses.casting_mana_pct = 30.0;
        assert_eq!(bonuses.mana_per_tick(8, 100, true), 16);
        bonuses.spirit_mana_rate = 5.0;
        assert_eq!(bonuses.mana_per_tick(8, 100, false), 192);
        assert_eq!(bonuses.mana_per_tick(8, 100, true), 61);
    }

    #[test]
    fn a_parked_deadline_resumes_on_the_characters_grid() {
        assert!(parked(10_500) >= PARKED_MS);
        assert_eq!(unparked(parked(10_500)), 500);
        assert_eq!(next_tick_after(unparked(parked(10_500)), 20_000), 20_500);
        assert_eq!(unparked(10_500), 10_500, "a live deadline is not parked");
    }

    #[test]
    fn a_fighting_creature_regains_the_vmangos_update_mana_regen_rate() {
        let bonuses = Bonuses {
            spirit_mana_rate: 1.0,
            ..Bonuses::default()
        };
        // vmangos: ((60 / 4 + 12.5) / 2 + 0.6 * sqrt(70) / 5) * 5.
        let mage = creature_mana_rate(8, 60, 70, &bonuses);
        assert!((mage - 73.77).abs() < 0.01, "{mage}");
        // A warrior has no spirit rate; intellect 0 counts as 1.
        assert!((creature_mana_rate(1, 60, 0, &bonuses) - 0.6).abs() < 0.001);
        let with_mp5 = Bonuses {
            mana_per_five: 10.0,
            spirit_mana_rate: 2.0,
            ..Bonuses::default()
        };
        // vmangos: ((50 / 5 + 15) / 2 * 2 + 10 / 5 + 0.6 * sqrt(1) / 5) * 5; aura 110 scales
        // only the spirit rate.
        let paladin = creature_mana_rate(2, 50, 1, &with_mp5);
        assert!((paladin - 135.6).abs() < 0.01, "{paladin}");
    }

    #[test]
    fn a_late_tick_keeps_the_character_grid_and_drops_missed_ticks() {
        assert_eq!(next_tick_after(1000, 1000), 3000);
        assert_eq!(next_tick_after(1000, 1100), 3000);
        assert_eq!(next_tick_after(1000, 7500), 9000);
    }

    #[test]
    fn health_spirit_uses_the_source_class_formula_with_a_zero_floor() {
        for (class, expected) in [
            (1, 103.4),
            (2, 25.0),
            (3, 37.5),
            (4, 71.0),
            (5, 16.4),
            (7, 24.4),
            (8, 12.0),
            (9, 13.5),
            (11, 12.0),
        ] {
            assert_eq!(health_per_spirit(class, 100), expected);
        }
        assert_eq!(health_per_spirit(4, 0), 0.0);
    }
}
