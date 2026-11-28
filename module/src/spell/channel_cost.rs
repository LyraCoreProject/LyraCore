use std::collections::HashSet;

use spacetimedb::ReducerContext;

use super::control::end_channel;
use super::tables::AURA_PASS_MICROS;
use super::{CastRefusalReason, SpellCastEventKind};
use crate::{game_spell, game_world_entity, Aura, Spell, SpellCastEvent};

// vmangos SPELL_ATTR_EX2_NO_TARGET_PER_SECOND_COSTS, kept in `attributes_ex_2`.
const SPELL_ATTR_EX2_NO_TARGET_PER_SECOND_COSTS: u32 = 0x800;

const SECOND_MICROS: i64 = 1_000_000;

/// Drops from `due` the channels that could not pay (docs/schema.md#channel-per-second-cost).
pub(super) fn charge_per_second_costs(ctx: &ReducerContext, due: &mut Vec<Aura>, now_micros: i64) {
    let mut holders = HashSet::new();
    let mut ended = HashSet::new();
    for aura in due.iter() {
        let seconds = seconds_reached(aura, now_micros);
        let channel = (aura.caster_guid, aura.spell_id);
        if seconds <= 0 || ended.contains(&channel) || !holders.insert((channel, aura.target_guid))
        {
            continue;
        }
        let Some(spell) = ctx
            .db
            .game_spell()
            .spell_id()
            .find(aura.spell_id)
            .filter(|spell| spell.channelled() && spell.cost_per_second > 0)
        else {
            continue;
        };
        if !pay(ctx, aura, &spell, seconds) {
            ended.insert(channel);
        }
    }
    if !ended.is_empty() {
        due.retain(|aura| !ended.contains(&(aura.caster_guid, aura.spell_id)));
    }
}

/// Whole seconds of the Aura's age this pass reaches, a pass covering `AURA_PASS_MICROS`.
fn seconds_reached(aura: &Aura, now_micros: i64) -> i64 {
    let age = now_micros - aura.applied_at.to_micros_since_unix_epoch();
    let age_at_last_pass = (age - AURA_PASS_MICROS).max(0);
    age.div_euclid(SECOND_MICROS) - age_at_last_pass.div_euclid(SECOND_MICROS)
}

/// False when the caster could not pay and the channel ended.
fn pay(ctx: &ReducerContext, aura: &Aura, spell: &Spell, seconds: i64) -> bool {
    let entities = ctx.db.game_world_entity();
    let (Some(mut caster), Some(holder)) = (
        entities.guid().find(aura.caster_guid),
        entities.guid().find(aura.target_guid),
    ) else {
        return true;
    };
    // vmangos charges such a spell only for a unit whose target is the caster.
    if caster.dead
        || holder.dead
        || (spell.attributes_ex_2 & SPELL_ATTR_EX2_NO_TARGET_PER_SECOND_COSTS != 0
            && holder.target_guid != caster.guid)
    {
        return true;
    }
    let caster_guid = caster.guid;
    for _ in 0..seconds {
        if caster.spendable_power(spell.power_type) < spell.cost_per_second {
            caster.update(ctx);
            fizzle(ctx, caster_guid, spell.spell_id);
            return false;
        }
        caster.spend_power(spell.power_type, spell.cost_per_second);
    }
    caster.update(ctx);
    true
}

fn fizzle(ctx: &ReducerContext, caster_guid: u64, spell_id: u32) {
    end_channel(ctx, caster_guid, spell_id);
    SpellCastEvent::insert(
        ctx,
        SpellCastEvent {
            is_interrupted: true,
            failure_reason: CastRefusalReason::Fizzle.failure_code(),
            ..SpellCastEvent::signal(ctx, caster_guid, spell_id, SpellCastEventKind::Interrupt)
        },
    );
}
