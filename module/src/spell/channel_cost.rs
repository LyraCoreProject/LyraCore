use std::collections::{BTreeSet, HashSet};

use spacetimedb::ReducerContext;

use super::control::end_channel;
use super::{CastRefusalReason, SpellCastEventKind};
use crate::{game_aura, game_spell, game_world_entity, Aura, Spell, SpellCastEvent};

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
            .filter(|spell| spell.channelled() && spell.cost_per_second > 0)
        else {
            continue;
        };
        if !charge_channel(ctx, caster_guid, &spell, now_micros) {
            ended.insert((caster_guid, spell_id));
        }
    }
    if !ended.is_empty() {
        due.retain(|aura| !ended.contains(&(aura.caster_guid, aura.spell_id)));
    }
}

/// False when the caster could not pay and the channel ended.
fn charge_channel(ctx: &ReducerContext, caster_guid: u64, spell: &Spell, now_micros: i64) -> bool {
    let entities = ctx.db.game_world_entity();
    let Some(mut caster) = entities.guid().find(caster_guid).filter(|c| !c.dead) else {
        return true;
    };
    // Deliberate Deviation `channel_target_pays_the_per_second_cost`: one payment per pass.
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
    for _ in &holders {
        if caster.spendable_power(spell.power_type) < spell.cost_per_second {
            caster.update(ctx);
            fizzle(ctx, caster_guid, spell.spell_id);
            return false;
        }
        caster.spend_power(spell.power_type, spell.cost_per_second);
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
