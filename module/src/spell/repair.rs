use spacetimedb::{ReducerContext, Table};

use super::tables::game_paused_aura;
use super::*;
use crate::{game_aura, game_spell, game_spell_effect, Aura};
use crate::{
    game_character, game_character_talent, game_player_spell, game_talent, game_world_entity,
};
use lyracore_shared::packing::power_type;
use lyracore_shared::spell::taxonomy::{
    A_MOD_DAMAGE_DONE_FLAT, A_MOD_DAMAGE_DONE_PCT, A_MOD_DAMAGE_TAKEN_FLAT, A_MOD_HEALING_TAKEN,
    A_MOD_SCHOOL_CRIT, P_COMBAT_PERCENT,
};

/// Ends the Auras of a stealth spell whose unit no longer holds its `A_STEALTH` Aura. Returns how
/// many Auras it ended.
pub(crate) fn shed_stealth_remnants(ctx: &ReducerContext) -> u64 {
    let stealth_spells: std::collections::BTreeSet<u32> = ctx
        .db
        .game_spell_effect()
        .iter()
        .filter(|effect| effect.kind == A_STEALTH)
        .map(|effect| effect.spell_id)
        .collect();
    let held: Vec<Aura> = ctx
        .db
        .game_aura()
        .iter()
        .filter(|aura| stealth_spells.contains(&aura.spell_id))
        .collect();
    let stealthed: std::collections::BTreeSet<(u64, u32)> = held
        .iter()
        .filter(|aura| aura.eff_kind == A_STEALTH)
        .map(|aura| (aura.target_guid, aura.spell_id))
        .collect();
    let remnants: Vec<Aura> = held
        .into_iter()
        .filter(|aura| !stealthed.contains(&(aura.target_guid, aura.spell_id)))
        .collect();
    let ended = remnants.len() as u64;
    shed_auras(ctx, remnants);
    ended
}

/// Ends every Aura on a unit that is neither a Character nor in the world, which a removed unit
/// left before its removal shed its Auras. Returns how many Auras it ended.
pub(crate) fn shed_absent_unit_auras(ctx: &ReducerContext) -> u64 {
    let mut present = std::collections::BTreeMap::<u64, bool>::new();
    let absent: Vec<Aura> = ctx
        .db
        .game_aura()
        .iter()
        .filter(|aura| {
            !*present.entry(aura.target_guid).or_insert_with(|| {
                ctx.db
                    .game_character()
                    .guid()
                    .find(aura.target_guid)
                    .is_some()
                    || ctx
                        .db
                        .game_world_entity()
                        .guid()
                        .find(aura.target_guid)
                        .is_some()
            })
        })
        .collect();
    let ended = absent.len() as u64;
    shed_auras(ctx, absent);
    ended
}

pub(crate) fn repair_cast_auras(ctx: &ReducerContext) {
    let characters: Vec<_> = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(0u32)
        .filter(|entity| {
            entity.is_player() && crate::helpers::acting_entity_by_guid(ctx, entity.guid).is_some()
        })
        .collect();
    for character in characters {
        let starting = crate::skill::ensure_player_skills(
            ctx,
            character.guid,
            character.level,
            character.class(),
            crate::skill::SkillStart::LevelCap,
        );
        crate::native::book::load_skill_slots(ctx, character.guid, false, false, &starting);
    }
    let auras: Vec<_> = ctx
        .db
        .game_aura()
        .iter()
        .filter(|aura| aura.effect_id != 0 && aura.item_guid(ctx) == 0)
        .collect();
    for mut aura in auras {
        let definition = ctx
            .db
            .game_spell_effect()
            .id()
            .find(aura.effect_id)
            .zip(ctx.db.game_spell().spell_id().find(aura.spell_id));
        let Some((effect, header)) = definition.filter(|(effect, _)| {
            effect.spell_id == aura.spell_id && effect.kind & KIND_AURA_BIT != 0
        }) else {
            shed_auras(ctx, vec![aura]);
            continue;
        };
        let p1 = if matches!(
            effect.kind,
            A_MOUNTED | lyracore_shared::spell::taxonomy::A_TRANSFORM
        ) && effect.p0_kind == P_ENTRY
            && (aura.eff_kind, aura.eff_p0_kind, aura.eff_p0)
                == (effect.kind, effect.p0_kind, effect.p0)
        {
            aura.eff_p1
        } else {
            super::cast::frozen_eff_p1(&effect)
        };
        let p1 = super::control::preserve_feign_roll(&aura, effect.kind, p1);
        let period_ms = if effect.period_ms == 0 && header.cast_flags & CAST_FLAG_CHANNELED != 0 {
            100
        } else {
            super::spell_modifier::activation_time(ctx, aura.caster_guid, &header, effect.period_ms)
        };
        let visible =
            super::cast::aura_has_visible_slot(ctx, &header, aura.caster_guid, aura.target_guid);
        let wrong_slot = if visible {
            aura.slot >= 48 || (aura.slot >= 32) != header.negative()
        } else {
            aura.slot != u8::MAX
        };
        if !wrong_slot
            && aura.modifier_mask_high == effect.modifier_mask_high
            && (
                aura.eff_kind,
                aura.eff_p0,
                aura.eff_p0_kind,
                aura.eff_p1,
                aura.period_ms,
                aura.enters_combat,
            ) == (
                effect.kind,
                effect.p0,
                effect.p0_kind,
                p1,
                period_ms,
                effect.enters_combat,
            )
        {
            continue;
        }
        if wrong_slot && !visible {
            aura.slot = u8::MAX;
        } else if wrong_slot {
            let mut slots = if header.negative() { 32..48 } else { 0..32 };
            let current: Vec<_> = ctx
                .db
                .game_aura()
                .by_target()
                .filter(aura.target_guid)
                .collect();
            let slot = current
                .iter()
                .find(|other| other.spell_id == aura.spell_id && slots.contains(&other.slot))
                .map(|other| other.slot)
                .or_else(|| slots.find(|slot| current.iter().all(|other| other.slot != *slot)));
            let Some(slot) = slot else {
                shed_auras(ctx, vec![aura]);
                continue;
            };
            aura.slot = slot;
        }
        if aura.eff_p0_kind != P_COMBAT_PERCENT && effect.p0_kind == P_COMBAT_PERCENT {
            aura.amount = aura.amount.saturating_mul(100);
        } else if aura.eff_p0_kind == P_COMBAT_PERCENT && effect.p0_kind != P_COMBAT_PERCENT {
            aura.amount /= 100;
        }
        if aura.eff_p0_kind == P_PCT_MAX_POWER && effect.p0_kind != P_PCT_MAX_POWER {
            aura.amount = effect.base_points;
        } else if effect.kind == A_PERIODIC_ENERGIZE
            && (effect.p0, effect.p0_kind) == (i32::from(power_type::RAGE), P_POWER_TYPE)
            && (aura.period_ms, period_ms) == (5000, 3000)
        {
            aura.amount = aura.amount * 3 / 5;
        }
        aura.amount_remaining = match (effect.kind, aura.eff_kind) {
            (A_ABSORB, A_ABSORB) | (A_PERIODIC_DAMAGE, A_PERIODIC_DAMAGE) => aura.amount_remaining,
            (A_ABSORB, _) => aura.amount.max(0),
            (A_PERIODIC_DAMAGE, _) => super::scheduler::progressive_ticks(&header),
            _ => 0,
        };
        aura.eff_kind = effect.kind;
        aura.eff_p0 = effect.p0;
        aura.eff_p0_kind = effect.p0_kind;
        aura.eff_p1 = p1;
        if aura.period_ms != period_ms {
            let paused = ctx.db.game_paused_aura();
            let mut saved = paused.aura_id().find(aura.id);
            repair_tick(&mut aura, saved.as_mut(), period_ms, crate::time::now(ctx));
            if let Some(row) = saved {
                paused.aura_id().update(row);
            }
        }
        aura.modifier_mask_high = effect.modifier_mask_high;
        aura.enters_combat = effect.enters_combat;
        let target = aura.target_guid;
        aura.update(ctx);
        recompute_vitals(ctx, target);
        recompute_sheet(ctx, target);
    }
    restore_missing_seals(ctx);
    restore_missing_passives(ctx);
    repair_school_modifier_groups(ctx);
}

pub(super) fn repair_tick(
    aura: &mut Aura,
    saved: Option<&mut super::tables::PausedAura>,
    period_ms: u32,
    now: spacetimedb::Timestamp,
) {
    aura.period_ms = period_ms;
    let tick = super::cast::first_tick_micros(
        aura.spell_id,
        aura.eff_kind,
        aura.eff_p1,
        now.to_micros_since_unix_epoch(),
        period_ms,
    );
    if let Some(saved) = saved {
        saved.next_tick_micros = tick;
        aura.next_tick_micros = 0;
    } else {
        aura.next_tick_micros = tick;
    }
}

fn repair_school_modifier_groups(ctx: &ReducerContext) {
    let mut auras: Vec<_> = ctx
        .db
        .game_aura()
        .iter()
        .filter(|aura| {
            matches!(
                aura.eff_kind,
                A_MOD_DAMAGE_DONE_FLAT
                    | A_MOD_DAMAGE_TAKEN_FLAT
                    | A_MOD_SCHOOL_CRIT
                    | A_MOD_DAMAGE_DONE_PCT
                    | A_MOD_HEALING_TAKEN
            ) && aura.item_guid(ctx) == 0
        })
        .collect();
    auras.sort_by_key(|aura| {
        std::cmp::Reverse((aura.applied_at.to_micros_since_unix_epoch(), aura.id))
    });
    for aura in auras {
        if ctx.db.game_aura().id().find(aura.id).is_none() {
            continue;
        }
        if !super::stacking::apply_group_conflict(
            ctx,
            aura.spell_id,
            aura.caster_guid,
            aura.target_guid,
            super::stacking::rank_of(ctx, aura.spell_id),
            crate::modifiers::stacked_amount(aura.amount, aura.stacks).saturating_abs(),
        ) {
            let siblings = ctx
                .db
                .game_aura()
                .by_target()
                .filter(aura.target_guid)
                .filter(|row| {
                    row.spell_id == aura.spell_id
                        && row.caster_guid == aura.caster_guid
                        && row.item_guid(ctx) == 0
                })
                .collect();
            shed_auras(ctx, siblings);
        }
    }
}

fn restore_missing_seals(ctx: &ReducerContext) {
    let markers: Vec<_> = ctx
        .db
        .game_aura()
        .iter()
        .filter(|aura| aura.eff_kind == A_FLAG && aura.item_guid(ctx) == 0)
        .collect();
    for mut aura in markers {
        let Some(header) = ctx
            .db
            .game_spell()
            .spell_id()
            .find(aura.spell_id)
            .filter(|header| {
                header.cast_flags & lyracore_shared::spell::taxonomy::CAST_FLAG_RIGHTEOUSNESS != 0
            })
        else {
            continue;
        };
        let Some(effect) = ctx
            .db
            .game_spell_effect()
            .by_spell()
            .filter(aura.spell_id)
            .find(|effect| effect.effect_index == 0 && effect.kind == A_SEAL)
        else {
            continue;
        };
        if ctx
            .db
            .game_aura()
            .by_target()
            .filter(aura.target_guid)
            .any(|existing| {
                existing.effect_id == effect.id && existing.caster_guid == aura.caster_guid
            })
        {
            continue;
        }
        aura.id = 0;
        aura.effect_id = effect.id;
        aura.eff_kind = effect.kind;
        aura.eff_p0 = effect.p0;
        aura.eff_p0_kind = effect.p0_kind;
        aura.eff_p1 = effect.p1;
        aura.modifier_mask_high = effect.modifier_mask_high;
        aura.amount = effect_amount(
            effect.base_points,
            effect.die_sides,
            effect.per_level,
            header.effect_level_delta(u32::from(aura.level)),
            0,
        );
        aura.amount_remaining = 0;
        aura.insert(ctx);
    }
}

fn restore_missing_passives(ctx: &ReducerContext) {
    for learned in ctx.db.game_player_spell().iter() {
        let Some(header) = ctx
            .db
            .game_spell()
            .spell_id()
            .find(learned.spell_id)
            .filter(|header| header.attributes & SPELL_ATTR_PASSIVE != 0)
        else {
            continue;
        };
        let Some(character) = crate::helpers::character_by_guid(ctx, learned.character_guid) else {
            continue;
        };
        let rank = ctx
            .db
            .game_character_talent()
            .by_character()
            .filter(character.guid)
            .find_map(|learned| {
                let talent = ctx.db.game_talent().talent_id().find(learned.talent_id)?;
                (talent.tab_id == 0
                    && crate::talent::talent_rank_spell(&talent, learned.rank) == header.spell_id)
                    .then_some(learned.rank)
            })
            .unwrap_or(1);
        let mut header = header;
        if header.duration_ms == 0 {
            header.duration_ms = u32::MAX;
        }
        for effect in ctx
            .db
            .game_spell_effect()
            .by_spell()
            .filter(header.spell_id)
            .filter(|effect| effect.kind & KIND_AURA_BIT != 0)
        {
            if ctx
                .db
                .game_aura()
                .by_target()
                .filter(character.guid)
                .any(|aura| {
                    aura.effect_id == effect.id
                        && aura.caster_guid == character.guid
                        && aura.item_guid(ctx) == 0
                })
            {
                continue;
            }
            aura_apply(
                ctx,
                &effect,
                &header,
                character.guid,
                character.guid,
                character.guid,
                character.level,
                i32::from(rank) * effect.base_points,
                0,
            );
        }
    }
}
