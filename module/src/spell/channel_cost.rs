use std::collections::{BTreeSet, HashSet};

use spacetimedb::ReducerContext;

use super::control::end_channel_reporting;
use super::scheduler::is_periodic_effect;
use super::CastRefusalReason;
use crate::{game_aura, game_spell, game_world_entity, Aura, Spell};

// vmangos SPELL_ATTR_EX2_NO_TARGET_PER_SECOND_COSTS, kept in `attributes_ex_2`.
const SPELL_ATTR_EX2_NO_TARGET_PER_SECOND_COSTS: u32 = 0x800;

const SECOND_MICROS: i64 = 1_000_000;

/// Drops from `due` the channels that could not pay (docs/schema.md#channel-per-second-cost).
pub(super) fn charge_per_second_costs(ctx: &ReducerContext, due: &mut Vec<Aura>, now_micros: i64) {
    let channels: BTreeSet<(u64, u32)> = due
        .iter()
        .map(|aura| (aura.caster_guid, aura.spell_id))
        .collect();
    let mut ended = HashSet::new();
    for (caster_guid, spell_id) in channels {
        let Some(spell) = ctx
            .db
            .game_spell()
            .spell_id()
            .find(spell_id)
            .filter(|spell| {
                spell.channelled()
                    && (spell.cost_per_second > 0 || spell.cost_per_second_per_level > 0)
            })
        else {
            continue;
        };
        if !pays_now(ctx, due.as_slice(), caster_guid, spell_id) {
            continue;
        }
        if !charge_channel(ctx, caster_guid, &spell, now_micros) {
            ended.insert((caster_guid, spell_id));
        }
    }
    if !ended.is_empty() {
        due.retain(|aura| !ended.contains(&(aura.caster_guid, aura.spell_id)));
    }
}

/// A channel whose periodic effect ticks once a second pays at that tick; any other channel pays at
/// each Aura pass that finds one of its other Auras due.
fn pays_now(ctx: &ReducerContext, due: &[Aura], caster_guid: u64, spell_id: u32) -> bool {
    let of_channel = |aura: &Aura| aura.caster_guid == caster_guid && aura.spell_id == spell_id;
    let pays_on_tick = |aura: &Aura| {
        of_channel(aura)
            && is_periodic_effect(aura)
            && i64::from(aura.period_ms) * 1_000 == SECOND_MICROS
    };
    if due.iter().any(&pays_on_tick) {
        return true;
    }
    due.iter()
        .any(|aura| of_channel(aura) && !is_periodic_effect(aura))
        && !ctx
            .db
            .game_aura()
            .by_caster()
            .filter(caster_guid)
            .any(|aura| pays_on_tick(&aura))
}

/// False when the caster could not pay and the channel ended.
fn charge_channel(ctx: &ReducerContext, caster_guid: u64, spell: &Spell, now_micros: i64) -> bool {
    let entities = ctx.db.game_world_entity();
    let Some(mut caster) = entities.guid().find(caster_guid).filter(|c| !c.dead) else {
        return true;
    };
    // Deliberate Deviation `channel_target_pays_the_per_second_cost`: one payment per charge.
    let channel_target_only =
        spell.attributes_ex_2 & SPELL_ATTR_EX2_NO_TARGET_PER_SECOND_COSTS != 0;
    let holders: BTreeSet<u64> = ctx
        .db
        .game_aura()
        .by_caster()
        .filter(caster_guid)
        .filter(|aura| {
            aura.spell_id == spell.spell_id
                && now_micros - aura.applied_at.to_micros_since_unix_epoch() >= SECOND_MICROS
                && (!channel_target_only || aura.target_guid == channel_target(aura))
        })
        .map(|aura| aura.target_guid)
        .filter(|&guid| entities.guid().find(guid).is_some_and(|unit| !unit.dead))
        .collect();
    let cost = spell
        .cost_per_second
        .wrapping_add(spell.cost_per_second_per_level.wrapping_mul(caster.level));
    for _ in &holders {
        if caster.spendable_power(spell.power_type) < cost {
            caster.update(ctx);
            fizzle(ctx, caster_guid, spell.spell_id);
            return false;
        }
        caster.spend_power(spell.power_type, cost);
    }
    if !holders.is_empty() {
        caster.update(ctx);
    }
    true
}

fn channel_target(aura: &Aura) -> u64 {
    if aura.channel_target == 0 {
        aura.caster_guid
    } else {
        aura.channel_target
    }
}

fn fizzle(ctx: &ReducerContext, caster_guid: u64, spell_id: u32) {
    end_channel_reporting(ctx, caster_guid, spell_id, Some(CastRefusalReason::Fizzle));
}
