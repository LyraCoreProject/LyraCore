use lyracore_package_delta::{packed_class_level_id, packed_race_class_level_id};
use lyracore_shared::packing::power_type;
use spacetimedb::{table, ReducerContext, Table};

use crate::{game_character, game_world_entity, WorldEntity};

#[table(accessor = game_crit_per_agility, public)]
pub struct CritPerAgility {
    #[primary_key]
    pub class_level: u32,
    pub class: u8,
    pub level: u32,
    pub rate: f32,
}

#[table(accessor = game_dodge_per_agility, public)]
pub struct DodgePerAgility {
    #[primary_key]
    pub class_level: u32,
    pub class: u8,
    pub level: u32,
    pub rate: f32,
}

pub(crate) fn dodge_per_agility_for(ctx: &ReducerContext, class: u8, level: u32) -> Option<f32> {
    ctx.db
        .game_dodge_per_agility()
        .class_level()
        .find(class_level_key(class, level.clamp(1, crate::xp::LEVEL_CAP)))
        .map(|row| row.rate)
        .filter(|rate| rate.is_finite() && *rate > 0.0)
}

#[table(accessor = game_missing_crit_catalogue)]
pub struct MissingCritCatalogue {
    #[primary_key]
    pub id: u8,
    pub class: u8,
    pub level: u32,
}

crate::outside_table_catalog!(
    game_crit_per_agility,
    game_dodge_per_agility,
    game_missing_crit_catalogue
);

pub(crate) fn crit_per_agility_for(ctx: &ReducerContext, class: u8, level: u32) -> Option<f32> {
    let level = level.clamp(1, crate::xp::LEVEL_CAP);
    let rate = ctx
        .db
        .game_crit_per_agility()
        .class_level()
        .find(class_level_key(class, level))
        .map(|row| row.rate)
        .filter(|rate| rate.is_finite() && *rate > 0.0);
    if rate.is_none() && ctx.db.game_missing_crit_catalogue().id().find(0).is_none() {
        ctx.db
            .game_missing_crit_catalogue()
            .insert(MissingCritCatalogue {
                id: 0,
                class,
                level,
            });
        spacetimedb::log::warn!(
            "Missing crit-per-agility catalogue rate for class {class}, level {level}; \
             using the previous crit formula for missing rates. Reimport globals."
        );
    }
    rate
}

#[table(accessor = game_class_level_stats, public)]
pub struct ClassLevelStats {
    #[primary_key]
    pub class_level: u32,
    pub class: u8,
    pub level: u32,
    pub base_health: u32,
    pub base_mana: u32,
}

#[table(accessor = game_level_stats, public)]
pub struct LevelStats {
    #[primary_key]
    pub race_class_level: u32,
    pub race: u8,
    pub class: u8,
    pub level: u32,
    pub strength: u32,
    pub agility: u32,
    pub stamina: u32,
    pub intellect: u32,
    pub spirit: u32,
}

pub(crate) fn class_level_key(class: u8, level: u32) -> u32 {
    packed_class_level_id(class, level as u8) as u32
}
pub(crate) fn race_class_level_key(race: u8, class: u8, level: u32) -> u32 {
    packed_race_class_level_id(race, class, level as u8) as u32
}

pub(crate) fn hp_from_stamina(stamina: u32) -> u32 {
    if stamina <= 20 {
        stamina
    } else {
        20 + (stamina - 20) * 10
    }
}

pub(crate) fn mana_from_intellect(intellect: u32) -> u32 {
    if intellect <= 20 {
        intellect
    } else {
        20 + (intellect - 20) * 15
    }
}

pub(crate) fn max_health_for(ctx: &ReducerContext, race: u8, class: u8, level: u32) -> u32 {
    let base = ctx
        .db
        .game_class_level_stats()
        .class_level()
        .find(class_level_key(class, level));
    let attrs = ctx
        .db
        .game_level_stats()
        .race_class_level()
        .find(race_class_level_key(race, class, level));
    match (base, attrs) {
        (Some(b), Some(a)) => b.base_health + hp_from_stamina(a.stamina),
        _ => crate::xp::max_health_for_level(level),
    }
}

// Older spell imports stored Endurance as A_INERT.
pub(crate) fn is_endurance(spell_id: u32, kind: u8) -> bool {
    use lyracore_shared::spell::taxonomy::{A_INERT, A_MOD_HEALTH_POWER};
    spell_id == 20550 && matches!(kind, A_INERT | A_MOD_HEALTH_POWER)
}

pub(crate) fn player_pools(
    ctx: &ReducerContext,
    unit: &WorldEntity,
) -> (crate::modifiers::pools::Pool, crate::modifiers::pools::Pool) {
    use lyracore_shared::spell::taxonomy::A_MOD_HEALTH_POWER;
    let auras = crate::spell::auras_on(ctx, unit.guid).map(|aura| {
        let mut amount = crate::modifiers::AuraAmount::from(&aura);
        // The legacy starting spell and scripted health fixtures predate source aura IDs.
        if is_endurance(aura.spell_id, aura.eff_kind) {
            amount.kind = A_MOD_HEALTH_POWER;
            amount.p1 = 133;
        } else if crate::spell::temporary_health(aura.spell_id, aura.eff_kind) {
            amount.p1 = 34;
        }
        amount
    });
    crate::modifiers::pools::pool_modifiers(unit.own_pool().power_type, auras)
}

pub(crate) fn effective_max_health(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    base: u32,
    stamina: u32,
    hp: &crate::modifiers::pools::Pool,
) -> u32 {
    let health = crate::spell::rederive_pool(base, unit.stamina, stamina, hp_from_stamina);
    let gear = crate::items::equipped_stat_bonus(ctx, unit.guid, crate::items::EquipStat::Health);
    hp.maximum(crate::spell::add_flat_pool_bonus(health, gear), 0.0)
        .max(1)
}

pub(crate) fn max_power_for(ctx: &ReducerContext, race: u8, class: u8, level: u32) -> u32 {
    match power_type::for_class(class) {
        power_type::MANA => {
            let base = ctx
                .db
                .game_class_level_stats()
                .class_level()
                .find(class_level_key(class, level));
            let attrs = ctx
                .db
                .game_level_stats()
                .race_class_level()
                .find(race_class_level_key(race, class, level));
            match (base, attrs) {
                (Some(b), Some(a)) => b.base_mana + mana_from_intellect(a.intellect),
                _ => 0,
            }
        }
        power_type::ENERGY => 100,
        _ => 1000,
    }
}

pub(crate) fn starting_power(pt: u8, max_power: u32) -> u32 {
    if pt == power_type::MANA || pt == power_type::ENERGY {
        max_power
    } else {
        0
    }
}

pub(crate) fn base_attributes_for(
    ctx: &ReducerContext,
    race: u8,
    class: u8,
    level: u32,
) -> (u32, u32, u32, u32, u32) {
    match ctx
        .db
        .game_level_stats()
        .race_class_level()
        .find(race_class_level_key(race, class, level))
    {
        Some(a) => (a.strength, a.agility, a.stamina, a.intellect, a.spirit),
        None => (0, 0, 0, 0, 0),
    }
}

/// Creation values used by Player::GiveLevel, before gear and auras.
pub(crate) struct LevelBase {
    pub health: u32,
    pub power: u32,
    pub attributes: (u32, u32, u32, u32, u32),
}

pub(crate) fn level_base(ctx: &ReducerContext, race: u8, class: u8, level: u32) -> LevelBase {
    LevelBase {
        health: max_health_for(ctx, race, class, level),
        power: max_power_for(ctx, race, class, level),
        attributes: base_attributes_for(ctx, race, class, level),
    }
}

pub(crate) fn apply_level_stats(
    ctx: &ReducerContext,
    e: &mut WorldEntity,
    race: u8,
    class: u8,
    level: u32,
) -> LevelBase {
    crate::skill::sync_level_caps(ctx, e.guid, race, class, level);
    let base = level_base(ctx, race, class, level);
    (e.strength, e.agility, e.stamina, e.intellect, e.spirit) = base.attributes;
    let effective_stamina =
        crate::modifiers::effective_stat(ctx, e, lyracore_shared::spell::taxonomy::STAT_STA);
    e.max_health = effective_max_health(
        ctx,
        e,
        base.health,
        effective_stamina,
        &player_pools(ctx, e).0,
    );
    e.set_own_pool(e.own_pool().current, base.power);
    base
}

// Gear and aura modifiers read the persisted level and base attributes.
pub(crate) fn finish_level_change(
    ctx: &ReducerContext,
    mut entity: WorldEntity,
    changed: bool,
) -> WorldEntity {
    let refill = |unit: &mut WorldEntity| {
        if changed {
            crate::xp::refill_level_pools(unit);
        } else {
            // Same-level fixture refreshes do not grant a level or fill hidden energy.
            unit.health = unit.max_health;
            let max_power = unit.own_pool().max;
            unit.set_own_pool(max_power, max_power);
        }
    };
    // Keep current power within the base maximum until vitals restore gear and aura bonuses.
    refill(&mut entity);
    let guid = entity.guid;
    let saved = entity.update(ctx);
    crate::spell::recompute_vitals(ctx, guid);
    crate::spell::recompute_sheet(ctx, guid);
    let mut levelled = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .unwrap_or(saved);
    refill(&mut levelled);
    levelled
}

pub(crate) fn set_character_level(
    ctx: &ReducerContext,
    character_guid: u64,
    level: u32,
) -> Result<(), String> {
    let char_row = ctx.db.game_character().guid().find(character_guid);
    let (race, class) = char_row
        .as_ref()
        .map(|c| (c.race, c.class))
        .unwrap_or((1, 1));

    let entities = ctx.db.game_world_entity();
    let live = entities.guid().find(character_guid);
    if live.is_none() && char_row.is_none() {
        return Err(format!(
            "no live entity or character row for guid {character_guid}"
        ));
    }
    let chars = ctx.db.game_character();
    if let Some(mut c) = chars.guid().find(character_guid) {
        if u32::from(c.level) != level {
            c.level_played_start_secs = crate::character::played_total_now(ctx, &c);
            // GiveLevel fills energy even before the first WorldEntity exists.
            c.hidden_energy = crate::world::power_pool::physical_pool_max(power_type::ENERGY);
            if c.first_login && c.health != 0 {
                let base = level_base(ctx, race, class, level);
                c.health = base.health;
                c.power = starting_power(power_type::for_class(class), base.power);
            }
        }
        c.level = level as u8;
        c.xp = 0;
        c.next_level_xp = crate::xp::xp_to_next_level(level);
        chars.guid().update(c);
    }
    if let Some(mut e) = live {
        let changed = e.level != level;
        e.level = level;
        e.xp = 0;
        e.next_level_xp = crate::xp::xp_to_next_level(level);
        apply_level_stats(ctx, &mut e, race, class, level);
        finish_level_change(ctx, e, changed).update(ctx);
        if let Some(levelled) = entities.guid().find(character_guid) {
            crate::character::checkpoint_entity(ctx, &levelled);
        }
    } else {
        crate::skill::sync_level_caps(ctx, character_guid, race, class, level);
    }
    crate::battleground::level_changed(ctx, character_guid, level);
    crate::creatures::owner_levelled(ctx, character_guid, level);
    spacetimedb::log::info!("set_character_level: guid {character_guid} -> level {level}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamina_curve_matches_vanilla_breakpoints() {
        assert_eq!(hp_from_stamina(0), 0);
        assert_eq!(hp_from_stamina(20), 20);
        assert_eq!(hp_from_stamina(21), 30);
        assert_eq!(20 + hp_from_stamina(22), 60);
    }

    #[test]
    fn endurance_scales_stamina_and_gear_before_truncating() {
        let health = 199 + hp_from_stamina(45);
        let aura = crate::modifiers::AuraAmount {
            kind: lyracore_shared::spell::taxonomy::A_MOD_HEALTH_POWER,
            parameter: 0,
            p1: 133,
            amount: 5,
            stacks: 1,
        };
        let (hp, _) = crate::modifiers::pools::pool_modifiers(0, std::iter::once(aura));
        assert_eq!(hp.maximum(health, 0.0), 492);
        // The reference float multiplier puts 480 * 1.05 just below 504.
        assert_eq!(hp.maximum(health + 11, 0.0), 503);
    }

    #[test]
    fn intellect_curve_matches_vanilla_breakpoints() {
        assert_eq!(mana_from_intellect(20), 20);
        assert_eq!(mana_from_intellect(21), 35);
    }

    #[test]
    fn starting_power_full_for_mana_and_energy_empty_for_rage() {
        assert_eq!(starting_power(power_type::MANA, 1500), 1500);
        assert_eq!(starting_power(power_type::ENERGY, 100), 100);
        assert_eq!(starting_power(power_type::RAGE, 1000), 0);
        assert_eq!(starting_power(power_type::MANA, 0), 0);
    }

    #[test]
    fn keys_pack_class_race_level_uniquely() {
        assert_eq!(class_level_key(1, 1), (1 << 8) | 1);
        assert_eq!(class_level_key(9, 60), (9 << 8) | 60);
        assert_ne!(class_level_key(1, 60), class_level_key(60, 1));
        assert_eq!(race_class_level_key(1, 1, 1), (1 << 16) | (1 << 8) | 1);
        assert_ne!(race_class_level_key(1, 2, 3), race_class_level_key(3, 2, 1));
    }
}
