use spacetimedb::{ReducerContext, Table};

use lyracore_package_delta::ids::PackageRange;
use lyracore_package_delta::{
    is_fixture_reserved_creature_id, is_package_cast_id, DeltaError, Operation, PrimaryKey,
    Table as ClaimTable, TracedRow, CAST_FAMILY,
};

use crate::world_rows::defaulted;
use crate::{
    game_creature_cast, game_creature_spell, game_creature_spell_list,
    game_creature_spell_list_slot,
};
use crate::{game_creature_template, game_spell};
use lyracore_package_delta::is_package_creature_id;

use super::{insert_claimed, missing_reference, updated, ClaimOps};

pub(super) const OPS: ClaimOps = ClaimOps {
    name: CAST_FAMILY,
    in_package_range,
    row_is_present,
    check_references: Some(check_references),
    clear_package_range,
    write_row,
    after_write: Some(check_lists),
};

// Links may precede their slots in a plan. Refuse the entire transaction
// if the completed list is missing or a slot does not match its packed key.
fn check_lists(ctx: &ReducerContext, rows: &[TracedRow]) -> Result<(), String> {
    for row in rows {
        match row.key() {
            PrimaryKey::CreatureSpellList { creature_entry } => {
                let link = ctx
                    .db
                    .game_creature_spell_list()
                    .creature_entry()
                    .find(creature_entry)
                    .ok_or("missing spell list link")?;
                if !crate::creatures::spell_list::list_exists(ctx, link.list_id) {
                    return Err(missing_reference(row, "list_id", link.list_id));
                }
            }
            PrimaryKey::CreatureSpellListSlot { id } => {
                let slot = ctx
                    .db
                    .game_creature_spell_list_slot()
                    .id()
                    .find(id)
                    .ok_or("missing spell list slot")?;
                crate::creatures::spell_list::validate_slot(&slot)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn check_references(ctx: &ReducerContext, rows: &[TracedRow]) -> Result<(), String> {
    for row in rows {
        if let PrimaryKey::CreatureSpellList { creature_entry } = row.key() {
            if ctx
                .db
                .game_creature_template()
                .entry()
                .find(creature_entry)
                .is_none()
            {
                return Err(missing_reference(row, "creature_entry", creature_entry));
            }
            continue;
        }
        if row.table() == ClaimTable::CreatureSpell {
            check_creature_spell_target(ctx, row)?;
        }

        let spell_id = final_u32(ctx, row, "spell_id")?;
        if spell_id == 0 || ctx.db.game_spell().spell_id().find(spell_id).is_none() {
            return Err(missing_reference(row, "spell_id", spell_id));
        }
    }
    Ok(())
}

fn check_creature_spell_target(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    let current = ctx
        .db
        .game_creature_spell()
        .id()
        .find(row.row_id())
        .map(|spell| spell.creature_entry);
    let final_entry = final_u32(ctx, row, "creature_entry")?;

    for entry in current.into_iter().chain([final_entry]) {
        if is_fixture_reserved_creature_id(entry) {
            return Err(fixture_creature_reference(row, entry));
        }
    }

    if final_entry == 0
        || ctx
            .db
            .game_creature_template()
            .entry()
            .find(final_entry)
            .is_none()
    {
        return Err(missing_reference(row, "creature_entry", final_entry));
    }
    Ok(())
}

fn final_u32(ctx: &ReducerContext, row: &TracedRow, field: &str) -> Result<u32, String> {
    super::final_u32(row, field, || match row.table() {
        ClaimTable::CreatureCast => ctx
            .db
            .game_creature_cast()
            .creature_entry()
            .find(creature_entry_of(row))
            .map(|cast| match field {
                "spell_id" => cast.spell_id,
                _ => 0,
            }),
        ClaimTable::CreatureSpell => {
            ctx.db
                .game_creature_spell()
                .id()
                .find(row.row_id())
                .map(|spell| match field {
                    "creature_entry" => spell.creature_entry,
                    "spell_id" => spell.spell_id,
                    _ => 0,
                })
        }
        ClaimTable::CreatureSpellListSlot => ctx
            .db
            .game_creature_spell_list_slot()
            .id()
            .find(row.row_id())
            .map(|slot| slot.spell_id),
        other => unreachable!("cast value lookup received {other}"),
    })
}

fn fixture_creature_reference(row: &TracedRow, entry: u32) -> String {
    format!(
        "`{}` row {} references {}",
        row.table(),
        row.key(),
        DeltaError::IdFixtureReserved {
            range: PackageRange::Creature,
            id: u64::from(entry),
        }
    )
}

fn row_is_present(ctx: &ReducerContext, row: &TracedRow) -> bool {
    match row.table() {
        ClaimTable::CreatureSpellList => ctx
            .db
            .game_creature_spell_list()
            .creature_entry()
            .find(creature_entry_of(row))
            .is_some(),
        ClaimTable::CreatureSpellListSlot => ctx
            .db
            .game_creature_spell_list_slot()
            .id()
            .find(row.row_id())
            .is_some(),
        ClaimTable::CreatureCast => ctx
            .db
            .game_creature_cast()
            .creature_entry()
            .find(creature_entry_of(row))
            .is_some(),
        ClaimTable::CreatureSpell => ctx
            .db
            .game_creature_spell()
            .id()
            .find(row.row_id())
            .is_some(),
        other => unreachable!(
            "`check_claims_belong_to` refuses a non-cast row before the casts family's dispatch \
             runs, found {other}"
        ),
    }
}

fn in_package_range(row: &TracedRow) -> bool {
    match row.key() {
        PrimaryKey::CreatureSpellList { creature_entry } => is_package_creature_id(creature_entry),
        PrimaryKey::CreatureSpell { id } | PrimaryKey::CreatureSpellListSlot { id } => {
            is_package_cast_id(id)
        }
        _ => false,
    }
}

fn clear_package_range(ctx: &ReducerContext) {
    let links = ctx.db.game_creature_spell_list();
    let stale: Vec<_> = links
        .iter()
        .map(|link| link.creature_entry)
        .filter(|&entry| is_package_creature_id(entry))
        .collect();
    for entry in stale {
        links.creature_entry().delete(entry);
    }
    let slots = ctx.db.game_creature_spell_list_slot();
    let stale: Vec<_> = slots
        .iter()
        .map(|slot| slot.id)
        .filter(|&id| is_package_cast_id(id))
        .collect();
    for id in stale {
        slots.id().delete(id);
    }
    let spells = ctx.db.game_creature_spell();
    let stale: Vec<u64> = spells
        .iter()
        .filter(|s| is_package_cast_id(s.id))
        .map(|s| s.id)
        .collect();
    for id in stale {
        spells.id().delete(id);
    }
}

fn write_row(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    match (row.table(), row.operation()) {
        (ClaimTable::CreatureSpellList, Operation::Insert) => {
            insert_claimed(
                &ctx.db.game_creature_spell_list(),
                row,
                &defaulted(creature_entry_of(row)),
            )?;
        }
        (ClaimTable::CreatureSpellList, Operation::Update) => {
            let links = ctx.db.game_creature_spell_list();
            links.creature_entry().update(updated(
                row,
                links.creature_entry().find(creature_entry_of(row)),
            )?);
        }
        (ClaimTable::CreatureSpellListSlot, Operation::Insert) => {
            insert_claimed(
                &ctx.db.game_creature_spell_list_slot(),
                row,
                &defaulted(row.row_id()),
            )?;
        }
        (ClaimTable::CreatureSpellListSlot, Operation::Update) => {
            let slots = ctx.db.game_creature_spell_list_slot();
            slots
                .id()
                .update(updated(row, slots.id().find(row.row_id()))?);
        }
        (ClaimTable::CreatureCast, Operation::Update) => {
            let casts = ctx.db.game_creature_cast();
            let stored = casts.creature_entry().find(creature_entry_of(row));
            casts.creature_entry().update(updated(row, stored)?);
        }
        (ClaimTable::CreatureCast, Operation::Insert) => unreachable!(
            "`check_inventable` refuses every insert on `game_creature_cast` before a `Claim` \
             can exist; see `DeltaError::InsertNotSupported`"
        ),
        (ClaimTable::CreatureSpell, Operation::Insert) => {
            insert_claimed(&ctx.db.game_creature_spell(), row, &defaulted(id_of(row)))?;
        }
        (ClaimTable::CreatureSpell, Operation::Update) => {
            let spells = ctx.db.game_creature_spell();
            spells
                .id()
                .update(updated(row, spells.id().find(id_of(row)))?);
        }
        (other, _) => unreachable!(
            "`check_claims_belong_to` refuses a non-cast row before the casts family's dispatch \
             runs, found {other}"
        ),
    }
    Ok(())
}

fn creature_entry_of(row: &TracedRow) -> u32 {
    let (PrimaryKey::CreatureCast { creature_entry }
    | PrimaryKey::CreatureSpellList { creature_entry }) = row.key()
    else {
        unreachable!(
            "`check_claims_belong_to` refuses a non-cast row before the casts family's dispatch runs"
        )
    };
    creature_entry
}

fn id_of(row: &TracedRow) -> u64 {
    match row.key() {
        PrimaryKey::CreatureSpell { id } => id,
        _ => unreachable!(
            "`check_claims_belong_to` refuses a non-cast row before the casts family's dispatch runs"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{
        artifact, creature_spell_claim, plan, PACKAGE_CREATURE_SPELL, REAL_CREATURE_SPELL,
    };
    use super::*;

    #[test]
    fn package_lists_claim_links_by_entry_and_slots_by_packed_id() {
        let plan = plan(&[artifact("example.lists", r#"
            {"table":"game_creature_spell_list","key":{"creature_entry":15000001},"operation":"insert","fields":{"list_id":{"type":"u32","value":1250000}}},
            {"table":"game_creature_spell_list_slot","key":{"id":10000000},"operation":"insert","fields":{
                "list_id":{"type":"u32","value":1250000},"slot":{"type":"u8","value":1},
                "spell_id":{"type":"u32","value":133},"probability":{"type":"u8","value":100},
                "cast_target":{"type":"u8","value":1},"target_param_1":{"type":"u32","value":0},
                "target_param_2":{"type":"u32","value":0},"cast_flags":{"type":"u16","value":0},
                "initial_min_ms":{"type":"u32","value":0},"initial_max_ms":{"type":"u32","value":0},
                "repeat_min_ms":{"type":"u32","value":1000},"repeat_max_ms":{"type":"u32","value":2000},
                "script_id":{"type":"u32","value":0}
            }}"#)]).unwrap();
        assert_eq!(plan.rows.len(), 2);
        assert!(plan.rows.iter().all(in_package_range));
        let slot = plan
            .rows
            .iter()
            .find(|row| row.table() == ClaimTable::CreatureSpellListSlot)
            .unwrap();
        let authored =
            super::super::claimed::<crate::CreatureSpellListSlot>(slot, &defaulted(slot.row_id()))
                .unwrap();
        crate::creatures::spell_list::validate_slot(&authored).unwrap();
        assert_eq!((authored.spell_id, authored.repeat_max_ms), (133, 2000));
    }

    #[test]
    fn tuning_a_package_creature_spell_no_enabled_package_inserts_is_refused() {
        let plan = plan(&[artifact(
            "example.tuner",
            &creature_spell_claim(
                PACKAGE_CREATURE_SPELL,
                "update",
                r#"{"priority":{"type":"u8","value":5}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(in_package_range(&plan.rows[0]));
    }

    #[test]
    fn tuning_a_real_creature_spell_row_is_not_an_uninvented_package_row() {
        let plan = plan(&[artifact(
            "example.tuner",
            &creature_spell_claim(
                REAL_CREATURE_SPELL,
                "update",
                r#"{"priority":{"type":"u8","value":5}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(!in_package_range(&plan.rows[0]));
    }
}
