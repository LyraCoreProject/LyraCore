use lyracore_shared::{
    packing::power_type::{ENERGY, MANA, RAGE},
    spell::taxonomy::*,
};
use spacetimedb::{table, ReducerContext, Table};

use crate::modifiers::stacked_amount;
use crate::time::now_ms;
use crate::{
    game_creature_template, game_spell, game_spell_effect, game_world_entity, WorldEntity,
};

pub(crate) const PLAYER_UPDATE_MS: u64 = 100;

#[table(
    accessor = game_character_regeneration,
    index(accessor = by_next_tick, btree(columns = [next_tick_ms]))
)]
pub struct CharacterRegeneration {
    #[primary_key]
    pub character_guid: u64,
    pub health_fraction: f32,
    pub next_tick_ms: u64,
    #[default(false)]
    pub pending_health: bool,
    #[default(false)]
    pub pending_full_health: bool,
}

crate::character_owned!(delete, fn sweep_delete_game_character_regeneration(ctx, character_guid) {
    ctx.db.game_character_regeneration().character_guid().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_character_regeneration(ctx, character_guid, io) {
    table = game_character_regeneration,
    primary_key = character_guid,
});

const TICK_MS: u64 = 2000;
// WorldUpdateCounter::timeElapsed(now) is zero until UpdateRealTime first
// resets it. Player::RegenerateAll pays the first tick then starts its timer.
const FIRST_UPDATE: u64 = 0;
// Parked deadlines start here plus their grid phase: nothing to regenerate, or out of the world.
const PARKED_MS: u64 = u64::MAX - TICK_MS;

fn parked(deadline_ms: u64) -> u64 {
    PARKED_MS + deadline_ms % TICK_MS
}

/// The deadline a parked row resumes from: its grid phase, which lies before any real clock.
fn unparked(deadline_ms: u64) -> u64 {
    deadline_ms.checked_sub(PARKED_MS).unwrap_or(deadline_ms)
}

fn state(ctx: &ReducerContext, e: &WorldEntity) -> CharacterRegeneration {
    let rows = ctx.db.game_character_regeneration();
    rows.character_guid().find(e.guid).unwrap_or_else(|| {
        rows.insert(CharacterRegeneration {
            character_guid: e.guid,
            health_fraction: 0.0,
            // Full pools still run Player::RegenerateAll on the first update.
            next_tick_ms: FIRST_UPDATE,
            pending_health: false,
            pending_full_health: false,
        })
    })
}

pub(crate) fn enter_character_regeneration(ctx: &ReducerContext, e: &WorldEntity) {
    let mut row = state(ctx, e);
    if row.next_tick_ms >= PARKED_MS {
        // A parked row stores only a phase, never a recoverable backlog.
        let phase = unparked(row.next_tick_ms);
        let now = now_ms(ctx);
        row.next_tick_ms = if phase <= now {
            next_tick_after(phase, now)
        } else {
            phase
        };
        ctx.db
            .game_character_regeneration()
            .character_guid()
            .update(row);
    }
}

/// Makes the Character's next tick due now instead of on its two-second grid.
pub(crate) fn regenerate_at_once(ctx: &ReducerContext, e: &WorldEntity) {
    let mut row = state(ctx, e);
    row.next_tick_ms = FIRST_UPDATE;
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
        row.next_tick_ms = FIRST_UPDATE;
    } else if row.next_tick_ms < PARKED_MS {
        // An outstanding update belongs to the next pass, even when already due.
        return;
    } else if deadline_ms <= now {
        row.next_tick_ms = next_tick_after(deadline_ms, now);
    } else {
        row.next_tick_ms = deadline_ms;
    }
    ctx.db
        .game_character_regeneration()
        .character_guid()
        .update(row);
}

// Map::Update runs UpdatePlayers before SendObjectUpdates. A changed
// maximum and the regeneration already due share one visible health pair.
// Any intervening damage or heal publishes the pair and cancels the wait.
pub(crate) fn defer_health(ctx: &ReducerContext, old: &WorldEntity, new: &WorldEntity) -> bool {
    let rows = ctx.db.game_character_regeneration();
    let Some(mut row) = rows.character_guid().find(new.guid) else {
        return false;
    };
    // Map::Update flushes values after player updates. If an object hit and
    // regeneration share that update, only SetHealth's forced maximum is
    // dirty when the player is back at the original full health.
    let restored =
        row.pending_full_health && new.health == old.max_health && old.max_health == new.max_health;
    // A player parked at full health can resume on the next melee pass.
    // Only a gain from full health starts a new recovery here. An injured
    // player already owed an update must see SetMaxHealth immediately.
    let due = new.regeneration_pending
        && row.next_tick_ms <= now_ms(ctx).saturating_add(PLAYER_UPDATE_MS);
    let object_hit = due
        && old.health == old.max_health
        && old.max_health == new.max_health
        && new.health < old.health
        && !new.dead
        && crate::pass::with_open(|pass| pass.object_hit_depth != 0) == Some(true);
    let defer = object_hit
        || due
            && old.health == old.max_health
            && old.max_health < new.max_health
            && old.health == new.health;
    if row.pending_health != defer || row.pending_full_health != object_hit {
        row.pending_full_health = object_hit;
        row.pending_health = defer;
        rows.character_guid().update(row);
    }
    if restored {
        crate::native::health::send_maximum(ctx, new);
    }
    defer || restored
}

fn interrupts_regeneration(aura: &crate::Aura) -> bool {
    // A_FLAG carries SPELL_AURA_INTERRUPT_REGEN in p1.
    aura.eff_kind == A_FLAG && aura.eff_p1 == 94
}

pub(crate) fn holds_combat(ctx: &ReducerContext, character: &WorldEntity) -> bool {
    let now = crate::time::now(ctx);
    character.is_player()
        && crate::spell::auras_on(ctx, character.guid).any(|aura| {
            interrupts_regeneration(&aura)
                && !crate::spell::is_due_for_expiry(aura.eff_kind, aura.expires_at, now)
        })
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
    interrupt_regen: bool,
    energy_per_tick: f32,
    rage_per_tick: f32,
}

impl Bonuses {
    fn read(ctx: &ReducerContext, e: &WorldEntity) -> Self {
        let mut bonuses = Self {
            energy_per_tick: 20.0,
            rage_per_tick: 20.0,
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
        let mut transform = None;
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
                        amount * (2000.0 / if aura.eff_p1 > 0 { aura.eff_p1 } else { 5000 } as f32)
                }
                A_MOD_HEALTH_REGEN_PCT => bonuses.spirit_health_rate *= (100.0 + amount) / 100.0,
                A_MOD_POWER_REGEN_PCT if aura.eff_p0 == i32::from(MANA) => {
                    bonuses.spirit_mana_rate *= (100.0 + amount) / 100.0
                }
                A_COMBAT_HEALTH_REGEN_PCT => bonuses.combat_health_pct += amount,
                A_MANA_REGEN_INTERRUPT => bonuses.casting_mana_pct += amount,
                A_MOD_POWER_REGEN_PCT if aura.eff_p0 == i32::from(RAGE) => {
                    bonuses.rage_per_tick *= (100.0 + amount) / 100.0;
                }
                A_MOD_POWER_REGEN_PCT if aura.eff_p0 == i32::from(ENERGY) => {
                    bonuses.energy_per_tick *= (100.0 + amount) / 100.0;
                }
                _ if interrupts_regeneration(&aura) => bonuses.interrupt_regen = true,
                A_TRANSFORM => {
                    transform = transform.max(Some((aura.applied_at, aura.id, aura.spell_id)));
                }
                _ => {}
            }
        }
        if let Some((_, _, spell_id)) = transform {
            let first = lyracore_package_delta::packed_spell_effect_id(spell_id, 0);
            if let (Some(spell), Some(effect)) = (
                ctx.db.game_spell().spell_id().find(spell_id),
                ctx.db.game_spell_effect().id().find(first),
            ) {
                bonuses.polymorphed = mage_polymorph(&spell, &effect);
            }
        }
        bonuses.casting_mana_pct = bonuses.casting_mana_pct.min(100.0);
        bonuses
    }

    fn regenerate_power(&self, e: &mut WorldEntity, in_combat: bool) {
        e.set_each_pool(|pool| match pool.power_type {
            ENERGY => pool.current.saturating_add(self.energy_per_tick as u32),
            RAGE if !in_combat && !self.interrupt_regen => {
                pool.current.saturating_sub(self.rage_per_tick as u32)
            }
            _ => pool.current,
        });
    }

    fn mana_per_tick(&self, class: u8, spirit: u32, casting: bool) -> u32 {
        let spirit = mana_per_second(class, spirit) * self.spirit_mana_rate;
        let rate = self.mana_per_five / 5.0
            + if casting {
                spirit * self.casting_mana_pct / 100.0
            } else {
                spirit
            };
        (rate * 2.0).max(0.0) as u32
    }
}

// Unit::IsPolymorphed classifies the current transform through Spells::GetSpellSpecific.
fn mage_polymorph(spell: &crate::Spell, first: &crate::SpellEffect) -> bool {
    const MAGE: u8 = 3;
    const MOD_CONFUSE: i32 = 5;
    spell.family_name == MAGE
        && spell.family_flags & 0x1200_0000 == 0
        && spell.silenceable()
        && first.kind == A_CONTROL
        && first.p1 == MOD_CONFUSE
}

// Parked pools were full at earlier grid points and have no arrears.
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
        let pending_health = std::mem::take(&mut row.pending_health);
        let recovering = ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.character_guid)
            .filter(|e| e.is_player() && e.regeneration_pending);
        let Some(mut e) = recovering else {
            row.pending_full_health = false;
            row.next_tick_ms = parked(if row.next_tick_ms == FIRST_UPDATE {
                now
            } else {
                row.next_tick_ms
            });
            rows.character_guid().update(row);
            continue;
        };
        row.next_tick_ms = if row.next_tick_ms == FIRST_UPDATE {
            now.saturating_add(TICK_MS)
        } else {
            // Player.cpp:1242,2286 keeps overdue time and pays at most one tick per update.
            row.next_tick_ms.min(now).saturating_add(TICK_MS)
        };
        let bonuses = Bonuses::read(ctx, &e);
        // An armed attack can be waiting for its first swing outside combat.
        let in_combat = e.in_combat();
        let class = (e.unit_bytes_0 >> 8) as u8;
        let before = (
            e.health,
            e.power,
            e.reserve_power,
            e.hidden_energy,
            e.mana_regen_channel,
        );
        bonuses.regenerate_power(&mut e, in_combat);
        if mana_below_max(&e) {
            // Unit.cpp:235-254 keeps the five-second rule through the same paid channel.
            let casting = now < e.mana_regen_paused_until_ms
                || (e.mana_regen_channel != 0
                    && crate::spell::channel_spell_ids(ctx, e.guid)
                        .contains(&e.mana_regen_channel));
            if !casting {
                e.mana_regen_channel = 0;
            }
            let gain = bonuses.mana_per_tick(class, e.spirit, casting);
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
        if before.0 == e.health {
            row.pending_full_health = false;
        }
        ctx.db
            .game_character_regeneration()
            .character_guid()
            .update(row);
        let guid = e.guid;
        // A suppressed or fractional tick still owes the new maximum.
        // When health did change, e.update sends the final pair itself.
        if pending_health && before.0 == e.health {
            crate::native::health::send(ctx, &e);
        }
        if before
            != (
                e.health,
                e.power,
                e.reserve_power,
                e.hidden_energy,
                e.mana_regen_channel,
            )
        {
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
        if !e.is_standing_up() {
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
    fn player_power_ticks_decay_rage_only_when_uninterrupted_and_restore_energy_in_combat() {
        let mut e = WorldEntity::blank(1, 0, 0, [0.0; 4]);
        e.unit_bytes_0 = u32::from(RAGE) << 24;
        e.max_power = 1000;
        e.power = 100;
        let mut bonuses = Bonuses {
            energy_per_tick: 20.0,
            rage_per_tick: 20.0,
            ..Bonuses::default()
        };
        bonuses.regenerate_power(&mut e, false);
        bonuses.regenerate_power(&mut e, false);
        assert_eq!(e.power, 60);
        bonuses.regenerate_power(&mut e, true);
        bonuses.interrupt_regen = true;
        bonuses.regenerate_power(&mut e, false);
        assert_eq!(e.power, 60);
        e.unit_bytes_0 = u32::from(ENERGY) << 24;
        e.max_power = 100;
        bonuses.regenerate_power(&mut e, true);
        assert_eq!(e.power, 80);
        bonuses.energy_per_tick = 40.0;
        bonuses.regenerate_power(&mut e, false);
        assert_eq!(e.power, 100);
    }

    #[test]
    fn hidden_energy_ticks_for_a_mana_character_without_changing_mana() {
        let mut player = WorldEntity::blank(1, 0, 0, [0.0; 4]);
        player.type_mask = lyracore_shared::constants::type_mask::PLAYER;
        player.max_power = 200;
        player.power = 100;
        let bonuses = Bonuses {
            energy_per_tick: 20.0,
            ..Bonuses::default()
        };
        for expected in [20, 40, 60, 80, 100, 100] {
            bonuses.regenerate_power(&mut player, true);
            assert_eq!((player.hidden_energy, player.power), (expected, 100));
        }
    }

    #[test]
    fn reserved_rage_and_energy_tick_independently_of_the_shown_pool() {
        let bonuses = Bonuses {
            energy_per_tick: 40.0,
            rage_per_tick: 20.0,
            ..Bonuses::default()
        };
        for (own, shown) in [(RAGE, ENERGY), (ENERGY, RAGE)] {
            let mut e = WorldEntity::blank(1, 0, 0, [0.0; 4]);
            e.unit_bytes_0 = u32::from(own) << 24;
            e.max_power = 100;
            e.power = 50;
            e.show_pool(shown);
            e.power = 50;
            bonuses.regenerate_power(&mut e, false);
            assert_eq!(e.pool(ENERGY).unwrap().current, 90);
            assert_eq!(e.pool(RAGE).unwrap().current, 30);
            bonuses.regenerate_power(&mut e, true);
            assert_eq!(e.pool(ENERGY).unwrap().current, 100);
            assert_eq!(e.pool(RAGE).unwrap().current, 30);
        }
    }

    #[test]
    fn a_mage_polymorph_restores_ten_percent_even_in_combat() {
        let mut spell = crate::Spell::blank(118, "Polymorph");
        spell.family_name = 3;
        spell.prevention_type = 1;
        let mut first = crate::SpellEffect::blank(118, 0);
        first.kind = A_CONTROL;
        first.p1 = 5;
        let mut e = WorldEntity::blank(1, 0, 0, [0.0; 4]);
        e.max_health = 105;
        let bonuses = Bonuses {
            polymorphed: mage_polymorph(&spell, &first),
            ..Bonuses::default()
        };
        assert_eq!(health_per_tick(&e, 8, true, &bonuses), 10.5);
        spell.mechanic = 17;
        spell.family_name = 0;
        assert!(!mage_polymorph(&spell, &first));
    }

    #[test]
    fn the_dead_pose_gets_standing_health_regeneration() {
        let mut e = WorldEntity::blank(1, 0, 0, [0.0; 4]);
        e.spirit = 100;
        let bonuses = Bonuses {
            spirit_health_rate: 1.0,
            ..Bonuses::default()
        };
        e.unit_bytes_1 = 7;
        assert_eq!(health_per_tick(&e, 8, false, &bonuses), 12.0);
        e.unit_bytes_1 = 1;
        assert_eq!(health_per_tick(&e, 8, false, &bonuses), 18.0);
    }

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
