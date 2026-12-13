//! instance_zulgurub::UpdateHakkarPowerStacks. Thekal uses field 6, skipping Ohgan.
use super::{key, living, upsert_state_row, ENCOUNTER_DONE};
use crate::{encounter::get_encounter_data, spell, WorldEntity};
use spacetimedb::ReducerContext;

pub(crate) mod creatures;

pub(crate) const MAP: u32 = 309;
const HAKKAR: u32 = 14834;
const POWER: u32 = 24692;
const PRIESTS: [(u32, u32); 5] = [(14515, 1), (14517, 2), (14507, 3), (14510, 4), (14509, 6)];
// Thekal's EventAI notification also writes the raw field through conditions::record.
const DONE: u32 = 3;

pub(super) fn encounter(entry: u32) -> Option<u32> {
    PRIESTS
        .iter()
        .find(|&&(npc, _)| npc == entry)
        .map(|&(_, field)| key(MAP, field))
}

fn needed(mut data: impl FnMut(u32) -> u32) -> u8 {
    PRIESTS
        .iter()
        .filter(|&&(_, field)| data(key(MAP, field)) != DONE)
        .count() as u8
}

fn refresh(ctx: &ReducerContext, source: &WorldEntity) {
    let Some(boss) = living(ctx, source, HAKKAR) else {
        return;
    };
    let stacks = needed(|id| get_encounter_data(ctx, boss.instance_id, id));
    let rows: Vec<_> = spell::auras_on(ctx, boss.guid)
        .filter(|a| a.spell_id == POWER)
        .collect();
    if stacks == 0 {
        spell::shed_auras(ctx, rows);
    } else if rows.is_empty() {
        for _ in 0..stacks {
            spell::cast::resolve::apply_script_auras(ctx, POWER, boss.guid, &boss, true);
        }
    } else {
        for mut row in rows {
            if row.stacks != stacks {
                row.stacks = stacks;
                let projections = spell::AuraProjections::of(POWER, row.eff_kind, row.eff_p0);
                row.update(ctx);
                projections.refresh(ctx, boss.guid);
            }
        }
    }
}

pub(super) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    creatures::created(ctx, unit);
    if unit.entry == HAKKAR || encounter(unit.entry).is_some() {
        refresh(ctx, unit);
    }
}

pub(super) fn died(ctx: &ReducerContext, boss: &WorldEntity, id: u32) {
    upsert_state_row(ctx, boss.instance_id, id, ENCOUNTER_DONE, DONE);
    refresh(ctx, boss);
}

#[test]
fn hakkar_counts_unfinished_priests_only() {
    let mut finished = vec![key(MAP, 5)];
    for (i, entry) in [14509, 14517, 14507, 14510, 14515].into_iter().enumerate() {
        assert_eq!(
            needed(|id| if finished.contains(&id) { DONE } else { 2 }),
            5 - i as u8
        );
        finished.push(encounter(entry).unwrap());
    }
    assert_eq!(
        needed(|id| if finished.contains(&id) { DONE } else { 0 }),
        0
    );
    for entry in [11347, 11348, 11391, HAKKAR] {
        assert_eq!(encounter(entry), None);
    }
}
