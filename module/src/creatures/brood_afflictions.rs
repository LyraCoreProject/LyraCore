//! vmangos boss_chromaggus.cpp UpdateAI and boss_nefarian.cpp npc_corrupted_totemAI.
use super::TickScope;
use crate::{
    combat::{self, reach::bounding_radius},
    game_melee_attack, game_world_entity, spell, threat, time, world, WorldEntity,
};
use lyracore_shared::constants::creature_traits;
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

const MAP: u32 = 469;
const FIRE_NOVA: u32 = 14662;
const ROOT: u32 = 17507;
const AVOIDANCE: u32 = 23198;
const PULSE_MS: u64 = 1000;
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
    if totem(unit.entry) {
        unit.traits |= creature_traits::SESSILE | creature_traits::NO_MELEE;
        unit.max_health = roll(200..=2_000);
        unit.health = unit.max_health;
    }
}

#[table(accessor = game_corrupted_totem, name = "volatile_game_corrupted_totem",
    index(accessor = by_due, btree(columns = [due_ms])),
    index(accessor = by_instance, btree(columns = [instance_id])))]
pub struct CorruptedTotem {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
}
crate::outside_table_catalog!(game_corrupted_totem);

fn totem(entry: u32) -> bool {
    matches!(entry, FIRE_NOVA | 14663 | 14664 | 14666)
}

fn buff(entry: u32) -> Option<(u32, Option<i32>)> {
    match entry {
        14663 => Some((10405, Some(-310))),
        14664 => Some((10461, Some(14_000))),
        14666 => Some((10612, None)),
        _ => None,
    }
}

fn ensure_root(ctx: &ReducerContext, unit: &WorldEntity) {
    if !spell::has_aura(ctx, unit.guid, ROOT) {
        spell::cast::resolve::apply_script_auras(ctx, ROOT, unit.guid, unit, false);
    }
}

pub(crate) fn reset_totem(ctx: &ReducerContext, unit: &WorldEntity) {
    if !totem(unit.entry) || unit.map_id != MAP || unit.instance_id == 0 || unit.dead {
        return;
    }
    let rows = ctx.db.game_corrupted_totem();
    rows.creature_guid().delete(unit.guid);
    rows.insert(CorruptedTotem {
        creature_guid: unit.guid,
        instance_id: unit.instance_id,
        due_ms: time::now_ms(ctx) + PULSE_MS,
    });
    ensure_root(ctx, unit);
    spell::cast::resolve::apply_script_auras(ctx, AVOIDANCE, unit.guid, unit, true);
}

// Only the inner aura test uses height. Beyond the outer grid search the ally is untouched.
fn aura_at(active: bool, horizontal_sq: f32, dz: f32, radii: f32) -> Option<bool> {
    (horizontal_sq < (55.0 + radii).powi(2))
        .then_some(active && horizontal_sq + dz * dz < (40.0 + radii).powi(2))
}

fn share_buff(ctx: &ReducerContext, unit: &WorldEntity, active: bool) {
    let Some((spell_id, amount)) = buff(unit.entry) else {
        return;
    };
    let at = world::position(ctx, unit);
    let radius = bounding_radius(ctx, unit);
    let search = 55.0 + radius + lyracore_shared::spatial::GRID_CELL_SIZE;
    for ally in crate::helpers::area_candidates(ctx, MAP, unit.instance_id, at.x, at.y, search)
        .into_iter()
        .filter(|a| !a.dead && matches!(a.entry, 11583 | 14605 | 14261..=14265 | 14302))
    {
        let pos = world::position(ctx, &ally);
        let horizontal = (pos.x - at.x).powi(2) + (pos.y - at.y).powi(2);
        let Some(grant) = aura_at(
            active,
            horizontal,
            pos.z - at.z,
            radius + bounding_radius(ctx, &ally),
        ) else {
            continue;
        };
        if grant == spell::has_aura(ctx, ally.guid, spell_id) {
            continue;
        }
        if !grant {
            spell::strip_spell_auras(ctx, ally.guid, &[spell_id]);
        } else if let Some(value) = amount {
            spell::apply_spell_auras_with_amount(ctx, spell_id, ally.guid, ally.level as u8, value);
        } else {
            spell::cast::resolve::apply_script_auras(ctx, spell_id, ally.guid, &ally, false);
        }
    }
}

pub(crate) fn totem_died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if !totem(death.entry) {
        return;
    }
    ctx.db
        .game_corrupted_totem()
        .creature_guid()
        .delete(death.creature_guid);
    if let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(death.creature_guid)
        .filter(|u| u.map_id == MAP && u.instance_id == death.instance_id && u.entry == death.entry)
    {
        share_buff(ctx, &unit, false);
    }
}

fn update_totems(ctx: &ReducerContext, scope: &TickScope, now: u64) {
    let rows = ctx.db.game_corrupted_totem();
    for mut row in rows
        .by_due()
        .filter(..now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect::<Vec<_>>()
    {
        let guid = row.creature_guid;
        let Some(unit) = ctx.db.game_world_entity().guid().find(guid).filter(|u| {
            !u.dead && u.map_id == MAP && u.instance_id == row.instance_id && totem(u.entry)
        }) else {
            rows.creature_guid().delete(guid);
            continue;
        };
        row.due_ms = now + PULSE_MS;
        rows.creature_guid().update(row);
        ensure_root(ctx, &unit);
        if ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .is_none()
        {
            continue;
        }
        if unit.entry == FIRE_NOVA {
            rows.creature_guid().delete(guid);
            spell::cast::resolve::apply_script_auras(ctx, 11311, guid, &unit, false);
            // DeleteLater queues removal after this update.
            let _ = super::eventai::mobility::force_despawn(ctx, guid, 1);
        } else {
            share_buff(ctx, &unit, true);
        }
    }
}

#[table(
    accessor = game_brood_afflictions,
    name = "volatile_game_brood_afflictions",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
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
    if totem(unit.entry) && unit.map_id == MAP && !unit.dead {
        let rows = ctx.db.game_corrupted_totem();
        if let Some(mut row) = rows.creature_guid().find(unit.guid) {
            row.due_ms = if unit.entry == FIRE_NOVA {
                0
            } else {
                time::now_ms(ctx) + PULSE_MS
            };
            rows.creature_guid().update(row);
            super::eventai::start_zone_combat(ctx, unit.guid);
        }
        return;
    }
    if !boss(unit) || unit.dead {
        return;
    }
    let rows = ctx.db.game_brood_afflictions();
    if rows.creature_guid().find(unit.guid).is_none() {
        rows.instance_id().delete(unit.instance_id);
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
    ctx.db.game_corrupted_totem().creature_guid().delete(guid);
}

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_corrupted_totem().by_instance().delete(instance);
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
    update_totems(ctx, scope, now);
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
        assert_eq!(buff(FIRE_NOVA), None);
        assert_eq!(buff(14663), Some((10405, Some(-310))));
        assert_eq!(buff(14664), Some((10461, Some(14_000))));
        assert_eq!(buff(14666), Some((10612, None)));
        assert_eq!(aura_at(true, 1600., 0., 1.), Some(true));
        assert_eq!(aura_at(true, 1600., 0., 0.), Some(false));
        assert_eq!(aura_at(true, 0., 41., 0.), Some(false));
        assert_eq!(aura_at(false, 0., 0., 0.), Some(false));
        assert_eq!(aura_at(false, 3025., 0., 0.), None);
        unit.entry = 14665;
        roll_health(&mut unit, |_| unreachable!());
    }
}
