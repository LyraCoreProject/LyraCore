//! vmangos boss_chromaggus.cpp UpdateAI and boss_nefarian.cpp npc_corrupted_totemAI.
use super::TickScope;
use crate::{combat, game_world_entity, spell, threat, time, WorldEntity};
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

const MAP: u32 = 469;
const CHROMAGGUS: u32 = 14020;
const PERIOD_MS: u64 = 7_500;
const AFFLICTIONS: [u32; 5] = [23153, 23154, 23155, 23170, 23169];
const CONTROL: u32 = 23174;
const MUTATION_BUFFS: [u32; 2] = [23175, 23177];

pub(crate) fn prepare(ctx: &ReducerContext, unit: &mut WorldEntity) {
    roll_health(unit, |range| ctx.rng().gen_range(range));
}

// The constructor rolls once. Reset does not reroll or restore health.
fn roll_health(unit: &mut WorldEntity, roll: impl FnOnce(std::ops::RangeInclusive<u32>) -> u32) {
    if matches!(unit.entry, 14662..=14664 | 14666) {
        unit.max_health = roll(200..=2_000);
        unit.health = unit.max_health;
    }
}

#[table(accessor = game_brood_afflictions, index(accessor = by_due, btree(columns = [due_ms])))]
pub struct BroodAfflictions {
    #[primary_key]
    pub creature_guid: u64,
    #[unique]
    pub instance_id: u64,
    pub due_ms: u64,
}

crate::outside_table_catalog!(game_brood_afflictions);

fn boss(unit: &WorldEntity) -> bool {
    unit.entry == CHROMAGGUS && unit.map_id == MAP && unit.instance_id != 0 && !unit.is_player()
}

pub(crate) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if !boss(unit) || unit.dead {
        return;
    }
    let rows = ctx.db.game_brood_afflictions();
    if rows.creature_guid().find(unit.guid).is_none() {
        clear(ctx, unit.instance_id);
        rows.insert(BroodAfflictions {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            due_ms: time::now_ms(ctx) + PERIOD_MS,
        });
    }
}

pub(crate) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if boss(unit) {
        forget(ctx, unit.guid);
    }
}

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_brood_afflictions().creature_guid().delete(guid);
}

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db
        .game_brood_afflictions()
        .instance_id()
        .delete(instance);
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Mutate,
    Kill,
}

fn outcome(player: bool, held: impl Fn(u32) -> bool) -> Option<Outcome> {
    if !AFFLICTIONS.into_iter().all(held) {
        return None;
    }
    Some(if player {
        Outcome::Mutate
    } else {
        Outcome::Kill
    })
}

fn afflict(ctx: &ReducerContext, caster: &WorldEntity, target: u64, colour: u32) {
    if spell::has_aura(ctx, target, CONTROL) {
        return;
    }
    // UpdateAI checks the actual holders even if the triggered cast failed.
    let _ = spell::cast_triggered(ctx, caster.guid, colour, caster.level as u8, target);
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target)
        .filter(|u| !u.dead)
    else {
        return;
    };
    let held: Vec<_> = spell::auras_on(ctx, target)
        .filter(|a| AFFLICTIONS.contains(&a.spell_id))
        .collect();
    let Some(result) = outcome(unit.is_player(), |id| held.iter().any(|a| a.spell_id == id)) else {
        return;
    };
    spell::shed_auras(ctx, held);
    match result {
        Outcome::Mutate => {
            spell::cast::resolve::apply_script_auras(ctx, CONTROL, target, caster, false);
            for buff in MUTATION_BUFFS {
                spell::cast::resolve::apply_script_auras(ctx, buff, target, &unit, false);
            }
        }
        Outcome::Kill => {
            combat::kill_creature(ctx, target, Some(target));
        }
    }
}

pub(crate) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_brood_afflictions();
    for mut row in rows
        .by_due()
        .filter(..now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect::<Vec<_>>()
    {
        let guid = row.creature_guid;
        let Some(caster) = ctx.db.game_world_entity().guid().find(guid).filter(|u| {
            boss(u) && !u.dead && u.instance_id == row.instance_id && combat::is_engaged(ctx, guid)
        }) else {
            forget(ctx, guid);
            continue;
        };
        let mut targets = threat::ranked(ctx, guid);
        if targets.is_empty() {
            continue;
        }
        row.due_ms = now + PERIOD_MS;
        rows.creature_guid().update(row);

        // One colour per volley. The C++ loop redraws the bound at every check.
        let colour = AFFLICTIONS[ctx.rng().gen_range(0..AFFLICTIONS.len())];
        let mut attempts = 0;
        while !targets.is_empty() && attempts < ctx.rng().gen_range(11..=15) {
            let index = ctx.rng().gen_range(0..targets.len());
            let target = targets[index].0;
            afflict(ctx, &caster, target, colour);
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(target)
                .is_none_or(|u| u.dead)
            {
                targets.swap_remove(index);
            }
            attempts += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_colour_is_required_even_with_duplicate_effects() {
        for missing in AFFLICTIONS {
            let held = [23153, 23153, 23154, 23155, 23169, 23170, 23175];
            assert_eq!(
                outcome(true, |id| id != missing && held.contains(&id)),
                None
            );
        }
    }

    #[test]
    fn a_complete_set_mutates_only_players() {
        let held = [23170, 23169, 23153, 23153, 23155, 23154];
        assert_eq!(
            outcome(true, |id| held.contains(&id)),
            Some(Outcome::Mutate)
        );
        assert_eq!(outcome(false, |id| held.contains(&id)), Some(Outcome::Kill));
    }

    #[test]
    fn corrupted_totems_share_one_inclusive_roll_across_both_pools() {
        let mut unit = WorldEntity::blank(1, MAP, 7, [0.0; 4]);
        for entry in [14662, 14663, 14664, 14666] {
            unit.entry = entry;
            for hp in [200, 2_000] {
                roll_health(&mut unit, |range| {
                    assert_eq!(range, 200..=2_000);
                    hp
                });
                assert_eq!((unit.health, unit.max_health), (hp, hp));
            }
        }
        unit.entry = 14665;
        roll_health(&mut unit, |_| unreachable!());
    }
}
