use spacetimedb::{ReducerContext, Table};

use lyracore_package_delta::{
    is_package_gameobject_id, FieldValue, Operation, PrimaryKey, Table as ClaimTable, TracedRow,
    GAMEOBJECT_FAMILY,
};

use crate::world_rows::defaulted;
use crate::{game_gameobject, game_gameobject_template, game_gameobject_trap, GameObject};

use super::{check_insert_is_whole, claimed, insert_claimed, updated, ClaimOps};

pub(super) const OPS: ClaimOps = ClaimOps {
    name: GAMEOBJECT_FAMILY,
    in_package_range,
    row_is_present,
    check_references: Some(check_references),
    clear_package_range,
    write_row,
    after_write: Some(rebuild_go_colliders),
};

fn rebuild_go_colliders(ctx: &ReducerContext, _rows: &[TracedRow]) -> Result<(), String> {
    crate::go_collider::rebuild_go_colliders(ctx)
}

const GAMEOBJECT_GUID_SPAWN_MASK: u64 = 0xFFFF_FFFF_FFFF;

fn check_references(ctx: &ReducerContext, rows: &[TracedRow]) -> Result<(), String> {
    check_one_guid_per_spawn(rows)?;
    for row in rows {
        let entry = match row.key() {
            PrimaryKey::GameobjectTrap { entry } => entry,
            PrimaryKey::GameobjectSpawn { .. } => final_template_entry(ctx, row)?,
            PrimaryKey::GameobjectTemplate { .. } => continue,
            other => unreachable!("gameobjects reference check received {other}"),
        };
        if !template_exists_after_apply(ctx, rows, entry) {
            return Err(format!(
                "`{}` row {} references missing template entry {entry}",
                row.table(),
                row.key()
            ));
        }
    }
    Ok(())
}

fn check_one_guid_per_spawn(rows: &[TracedRow]) -> Result<(), String> {
    let claimed: Vec<&TracedRow> = rows
        .iter()
        .filter(|row| row.table() == ClaimTable::GameobjectSpawn)
        .collect();
    for (index, row) in claimed.iter().enumerate() {
        if let Some(twin) = claimed[index + 1..]
            .iter()
            .find(|other| other.row_id() == row.row_id())
        {
            return Err(format!(
                "`{}` rows {} and {} are one durable gameobject; a spawn belongs to one map",
                row.table(),
                row.key(),
                twin.key()
            ));
        }
    }
    Ok(())
}

fn final_template_entry(ctx: &ReducerContext, row: &TracedRow) -> Result<u32, String> {
    if let Some(FieldValue::U32(entry)) = row
        .fields()
        .get("template_entry")
        .map(|claimed| &claimed.value)
    {
        return Ok(*entry);
    }
    ctx.db
        .game_gameobject()
        .guid()
        .find(row.row_id())
        .map(|spawn| spawn.template_entry)
        .ok_or_else(|| {
            format!(
                "`{}` row {} vanished during preflight",
                row.table(),
                row.key()
            )
        })
}

fn template_exists_after_apply(ctx: &ReducerContext, rows: &[TracedRow], entry: u32) -> bool {
    if entry == 0 {
        return false;
    }
    if is_package_gameobject_id(entry) {
        return rows.iter().any(|row| {
            row.table() == ClaimTable::GameobjectTemplate
                && row.operation() == Operation::Insert
                && row.row_id() == u64::from(entry)
        });
    }
    ctx.db
        .game_gameobject_template()
        .entry()
        .find(entry)
        .is_some()
}

fn row_is_present(ctx: &ReducerContext, row: &TracedRow) -> bool {
    match row.table() {
        ClaimTable::GameobjectTemplate => ctx
            .db
            .game_gameobject_template()
            .entry()
            .find(row.row_id() as u32)
            .is_some(),
        ClaimTable::GameobjectTrap => ctx
            .db
            .game_gameobject_trap()
            .entry()
            .find(row.row_id() as u32)
            .is_some(),
        ClaimTable::GameobjectSpawn => ctx.db.game_gameobject().guid().find(row.row_id()).is_some(),
        other => unreachable!(
            "`check_claims_belong_to` refuses a non-gameobjects row before the gameobjects \
             family's dispatch runs, found {other}"
        ),
    }
}

fn in_package_range(row: &TracedRow) -> bool {
    match row.key() {
        PrimaryKey::GameobjectTemplate { entry } | PrimaryKey::GameobjectTrap { entry } => {
            is_package_gameobject_id(entry)
        }
        PrimaryKey::GameobjectSpawn { spawn_id, .. } => is_package_gameobject_id(spawn_id),
        _ => false,
    }
}

fn clear_package_range(ctx: &ReducerContext) {
    let spawns = ctx.db.game_gameobject();
    let package_guids: Vec<u64> = spawns
        .iter()
        .map(|spawn| spawn.guid)
        .filter(|guid| is_package_spawn_guid(*guid))
        .collect();
    for guid in package_guids {
        crate::GameObject::delete(ctx, guid);
    }

    let traps = ctx.db.game_gameobject_trap();
    let package_traps: Vec<u32> = traps
        .iter()
        .map(|trap| trap.entry)
        .filter(|entry| is_package_gameobject_id(*entry))
        .collect();
    for entry in package_traps {
        traps.entry().delete(entry);
    }

    let templates = ctx.db.game_gameobject_template();
    let package_entries: Vec<u32> = templates
        .iter()
        .map(|template| template.entry)
        .filter(|entry| is_package_gameobject_id(*entry))
        .collect();
    for entry in package_entries {
        templates.entry().delete(entry);
        crate::gameobject::refresh_wide_traps(ctx, entry);
    }
}

fn is_package_spawn_guid(guid: u64) -> bool {
    u32::try_from(guid & GAMEOBJECT_GUID_SPAWN_MASK).is_ok_and(is_package_gameobject_id)
}

fn write_row(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    match (row.table(), row.operation()) {
        (ClaimTable::GameobjectTemplate, Operation::Insert) => {
            let entry = row.row_id() as u32;
            insert_claimed(&ctx.db.game_gameobject_template(), row, &defaulted(entry))?;
            crate::gameobject::refresh_wide_traps(ctx, entry);
        }
        (ClaimTable::GameobjectTemplate, Operation::Update) => {
            let templates = ctx.db.game_gameobject_template();
            let stored = templates.entry().find(row.row_id() as u32);
            templates.entry().update(updated(row, stored)?);
            crate::gameobject::refresh_wide_traps(ctx, row.row_id() as u32);
        }
        (ClaimTable::GameobjectTrap, Operation::Insert) => {
            let entry = row.row_id() as u32;
            insert_claimed(&ctx.db.game_gameobject_trap(), row, &defaulted(entry))?;
        }
        (ClaimTable::GameobjectTrap, Operation::Update) => {
            let traps = ctx.db.game_gameobject_trap();
            let stored = traps.entry().find(row.row_id() as u32);
            traps.entry().update(updated(row, stored)?);
        }
        (ClaimTable::GameobjectSpawn, Operation::Insert) => {
            check_insert_is_whole(row)?;
            let mut spawn = claimed(row, &spawn_at(ctx, row.key()))?;
            spawn.despawned |= !crate::game_events::spawn_shows(ctx, spawn.guid);
            spawn
                .try_insert(ctx)
                .map_err(|e| format!("`{}` row {} did not insert: {e}", row.table(), row.key()))?;
        }
        (ClaimTable::GameobjectSpawn, Operation::Update) => {
            let stored = ctx.db.game_gameobject().guid().find(row.row_id());
            updated(row, stored)?.update(ctx);
        }
        (other, _) => unreachable!(
            "`check_claims_belong_to` refuses a non-gameobjects row before the gameobjects \
             family's dispatch runs, found {other}"
        ),
    }
    Ok(())
}

/// A new object on its key's map, created now.
fn spawn_at(ctx: &ReducerContext, key: PrimaryKey) -> GameObject {
    let map_id = match key {
        PrimaryKey::GameobjectSpawn { map_id, .. } => map_id,
        other => {
            unreachable!("a gameobject spawn row carries a gameobject spawn key, found {other}")
        }
    };
    GameObject {
        map_id,
        created_at: crate::time::now(ctx),
        ..defaulted(key.row_id())
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{
        artifact, gameobject_spawn_claim, gameobject_template_claim, plan, PACKAGE_GAMEOBJECT,
        REAL_GAMEOBJECT_SPAWN,
    };
    use super::*;

    const A_NAME: &str = r#"{"name":{"type":"string","value":"Kindled Cache"}}"#;
    const A_POSITION: &str = r#"{"x":{"type":"f32","value":1.5}}"#;

    #[test]
    fn tuning_a_package_template_no_enabled_package_inserts_is_refused() {
        let plan = plan(&[artifact(
            "example.tuner",
            &gameobject_template_claim(PACKAGE_GAMEOBJECT, "update", A_NAME),
        )])
        .expect("plan builds");

        assert!(in_package_range(&plan.rows[0]));
    }

    #[test]
    fn one_spawn_claimed_on_two_maps_is_refused() {
        let plan = plan(&[
            artifact(
                "example.here",
                &gameobject_spawn_claim(0, REAL_GAMEOBJECT_SPAWN, "update", A_POSITION),
            ),
            artifact(
                "example.there",
                &gameobject_spawn_claim(
                    1,
                    REAL_GAMEOBJECT_SPAWN,
                    "update",
                    r#"{"y":{"type":"f32","value":2.5}}"#,
                ),
            ),
        ])
        .expect("plan builds");

        let refusal = check_one_guid_per_spawn(&plan.rows).expect_err("the plan is refused");

        assert!(refusal.contains("one durable gameobject"), "{refusal}");
    }

    #[test]
    fn a_package_spawn_guid_is_recognised_by_its_spawn_identifier() {
        let package = lyracore_package_delta::packed_gameobject_spawn_guid(PACKAGE_GAMEOBJECT);
        let imported = lyracore_package_delta::packed_gameobject_spawn_guid(REAL_GAMEOBJECT_SPAWN);

        assert!(is_package_spawn_guid(package));
        assert!(!is_package_spawn_guid(imported));
    }
}
