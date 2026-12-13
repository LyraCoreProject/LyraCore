use spacetimedb::{ReducerContext, Table};

use lyracore_package_delta::{
    is_package_creature_id, FieldValue, Operation, PrimaryKey, Table as ClaimTable, TracedRow,
    CREATURE_FAMILY, MAX_CREATURE_GUID_COMPONENT,
};

use crate::time::timer_never;
use crate::world_rows::defaulted;
use crate::{game_creature_spawn, game_creature_template, game_spell, CreatureSpawn};

use super::{insert_claimed, updated, ClaimOps};

pub(super) const OPS: ClaimOps = ClaimOps {
    name: CREATURE_FAMILY,
    in_package_range,
    row_is_present,
    check_references: Some(check_references),
    clear_package_range,
    write_row,
    after_write: None,
};

fn check_references(ctx: &ReducerContext, rows: &[TracedRow]) -> Result<(), String> {
    check_one_guid_per_spawn(rows)?;
    for row in rows {
        match row.key() {
            PrimaryKey::CreatureSpawn { entry, .. } => {
                if !template_exists_after_apply(ctx, rows, entry) {
                    return Err(format!(
                        "`{}` row {} references missing entry {entry}",
                        row.table(),
                        row.key()
                    ));
                }
            }
            PrimaryKey::CreatureTemplate { .. } => {
                if let Some(FieldValue::U32(spell)) =
                    row.fields().get("trainer_spell").map(|field| &field.value)
                {
                    if *spell != 0 && ctx.db.game_spell().spell_id().find(*spell).is_none() {
                        return Err(super::missing_reference(row, "trainer_spell", *spell));
                    }
                }
                if matches!(
                    row.fields().get("trainer_race").map(|field| &field.value),
                    Some(FieldValue::U8(9..))
                ) {
                    return Err(format!("unsupported trainer_race on {}", row.key()));
                }
            }
            other => unreachable!("creatures reference check received {other}"),
        }
    }
    Ok(())
}

fn check_one_guid_per_spawn(rows: &[TracedRow]) -> Result<(), String> {
    let claimed: Vec<&TracedRow> = rows
        .iter()
        .filter(|row| row.table() == ClaimTable::CreatureSpawn)
        .collect();
    for (index, row) in claimed.iter().enumerate() {
        if let Some(twin) = claimed[index + 1..]
            .iter()
            .find(|other| other.row_id() == row.row_id())
        {
            return Err(format!(
                "`{}` rows {} and {} are one durable creature; a spawn belongs to one map",
                row.table(),
                row.key(),
                twin.key()
            ));
        }
    }
    Ok(())
}

fn template_exists_after_apply(ctx: &ReducerContext, rows: &[TracedRow], entry: u32) -> bool {
    if entry == 0 {
        return false;
    }
    if is_package_creature_id(entry) {
        return rows.iter().any(|row| {
            row.table() == ClaimTable::CreatureTemplate
                && row.operation() == Operation::Insert
                && row.row_id() == u64::from(entry)
        });
    }
    ctx.db
        .game_creature_template()
        .entry()
        .find(entry)
        .is_some()
}

fn row_is_present(ctx: &ReducerContext, row: &TracedRow) -> bool {
    match row.table() {
        ClaimTable::CreatureTemplate => ctx
            .db
            .game_creature_template()
            .entry()
            .find(row.row_id() as u32)
            .is_some(),
        ClaimTable::CreatureSpawn => ctx
            .db
            .game_creature_spawn()
            .guid()
            .find(row.row_id())
            .is_some(),
        other => unreachable!(
            "`check_claims_belong_to` refuses a non-creatures row before the creatures family's \
             dispatch runs, found {other}"
        ),
    }
}

fn in_package_range(row: &TracedRow) -> bool {
    match row.key() {
        PrimaryKey::CreatureTemplate { entry } => is_package_creature_id(entry),
        PrimaryKey::CreatureSpawn { spawn_id, .. } => is_package_creature_id(spawn_id),
        _ => false,
    }
}

fn clear_package_range(ctx: &ReducerContext) {
    let spawns = ctx.db.game_creature_spawn();
    let package_guids: Vec<u64> = spawns
        .iter()
        .map(|spawn| spawn.guid)
        .filter(|guid| is_package_spawn_guid(*guid))
        .collect();
    for guid in package_guids {
        crate::instance::remove_spawn_copies(ctx, guid);
        crate::creatures::despawn_creature_entity(ctx, guid);
        crate::items::vendor_stock::forget(ctx, guid);
        spawns.guid().delete(guid);
    }

    let templates = ctx.db.game_creature_template();
    let package_entries: Vec<u32> = templates
        .iter()
        .map(|template| template.entry)
        .filter(|entry| is_package_creature_id(*entry))
        .collect();
    for entry in package_entries {
        templates.entry().delete(entry);
    }
}

fn is_package_spawn_guid(guid: u64) -> bool {
    is_package_creature_id((guid & u64::from(MAX_CREATURE_GUID_COMPONENT)) as u32)
}

fn write_row(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    match (row.table(), row.operation()) {
        (ClaimTable::CreatureTemplate, Operation::Insert) => {
            let entry = row.row_id() as u32;
            insert_claimed(&ctx.db.game_creature_template(), row, &defaulted(entry))?;
        }
        (ClaimTable::CreatureTemplate, Operation::Update) => {
            let templates = ctx.db.game_creature_template();
            let stored = templates.entry().find(row.row_id() as u32);
            templates.entry().update(updated(row, stored)?);
        }
        (ClaimTable::CreatureSpawn, Operation::Insert) => {
            insert_claimed(
                &ctx.db.game_creature_spawn(),
                row,
                &spawn_at(ctx, row.key()),
            )?;
        }
        (ClaimTable::CreatureSpawn, Operation::Update) => {
            let spawns = ctx.db.game_creature_spawn();
            let mut spawn = updated_spawn(row, spawns.guid().find(row.row_id()))?;
            spawn.respawn_at = crate::time::now(ctx);
            spawns.guid().update(spawn);
        }
        (other, _) => unreachable!(
            "`check_claims_belong_to` refuses a non-creatures row before the creatures family's \
             dispatch runs, found {other}"
        ),
    }
    if row.table() == ClaimTable::CreatureSpawn {
        crate::instance::remove_spawn_copies(ctx, row.row_id());
        crate::creatures::despawn_creature_entity(ctx, row.row_id());
    }
    Ok(())
}

/// A delta that retimes a spawn and names no range drops the spawn's.
fn updated_spawn(row: &TracedRow, stored: Option<CreatureSpawn>) -> Result<CreatureSpawn, String> {
    let was = stored.as_ref().map(|spawn| spawn.respawn_secs);
    let mut spawn = updated(row, stored)?;
    if !row.fields().contains_key("respawn_max_secs") && was != Some(spawn.respawn_secs) {
        spawn.respawn_max_secs = 0;
    }
    Ok(spawn)
}

/// A new spawn at its key's map and template, due to spawn now and never to despawn.
fn spawn_at(ctx: &ReducerContext, key: PrimaryKey) -> CreatureSpawn {
    let (map_id, entry) = match key {
        PrimaryKey::CreatureSpawn { map_id, entry, .. } => (map_id, entry),
        other => unreachable!("a creature spawn row carries a creature spawn key, found {other}"),
    };
    CreatureSpawn {
        entry,
        map_id,
        respawn_at: crate::time::now(ctx),
        despawn_at: timer_never(ctx),
        ..defaulted(key.row_id())
    }
}

#[cfg(test)]
mod tests {
    use super::super::claimed;
    use super::super::fixtures::{
        artifact, creature_spawn_claim, creature_template_claim, plan, PACKAGE_CREATURE,
        REAL_CREATURE, REAL_CREATURE_SPAWN, REAL_MAP, WHOLE_CREATURE_TEMPLATE_ROW,
    };
    use super::*;
    use crate::CreatureTemplate;

    const A_LEVEL: &str = r#"{"level":{"type":"u32","value":12}}"#;
    const A_POSITION: &str = r#"{"x":{"type":"f32","value":1.5}}"#;

    #[test]
    fn tuning_a_package_template_no_enabled_package_inserts_is_refused() {
        let plan = plan(&[artifact(
            "example.tuner",
            &creature_template_claim(PACKAGE_CREATURE, "update", A_LEVEL),
        )])
        .expect("plan builds");

        assert!(in_package_range(&plan.rows[0]));
    }

    #[test]
    fn a_package_spawn_of_a_real_creature_is_judged_on_its_spawn_identifier() {
        let package_spawn = plan(&[artifact(
            "example.placer",
            &creature_spawn_claim(
                REAL_MAP,
                REAL_CREATURE,
                PACKAGE_CREATURE,
                "update",
                A_POSITION,
            ),
        )])
        .expect("plan builds");
        let real_spawn = plan(&[artifact(
            "example.placer",
            &creature_spawn_claim(
                REAL_MAP,
                REAL_CREATURE,
                REAL_CREATURE_SPAWN,
                "update",
                A_POSITION,
            ),
        )])
        .expect("plan builds");

        assert!(in_package_range(&package_spawn.rows[0]));
        assert!(!in_package_range(&real_spawn.rows[0]));
    }

    #[test]
    fn one_spawn_claimed_on_two_maps_is_refused() {
        let plan = plan(&[
            artifact(
                "example.here",
                &creature_spawn_claim(0, REAL_CREATURE, REAL_CREATURE_SPAWN, "update", A_POSITION),
            ),
            artifact(
                "example.there",
                &creature_spawn_claim(
                    1,
                    REAL_CREATURE,
                    REAL_CREATURE_SPAWN,
                    "update",
                    r#"{"y":{"type":"f32","value":2.5}}"#,
                ),
            ),
        ])
        .expect("plan builds");

        let refusal = check_one_guid_per_spawn(&plan.rows).expect_err("the plan is refused");

        assert!(refusal.contains("one durable creature"), "{refusal}");
    }

    #[test]
    fn two_spawns_of_one_template_on_one_map_are_two_rows() {
        let plan = plan(&[artifact(
            "example.pair",
            &format!(
                "{},{}",
                creature_spawn_claim(REAL_MAP, REAL_CREATURE, 15_000_001, "update", A_POSITION),
                creature_spawn_claim(REAL_MAP, REAL_CREATURE, 15_000_002, "update", A_POSITION),
            ),
        )])
        .expect("plan builds");

        check_one_guid_per_spawn(&plan.rows).expect("two spawn points are two rows");
    }

    #[test]
    fn an_inserted_template_carries_every_claimed_value_onto_the_row() {
        let plan = plan(&[artifact(
            "example.bolt",
            &creature_template_claim(PACKAGE_CREATURE, "insert", WHOLE_CREATURE_TEMPLATE_ROW),
        )])
        .expect("plan builds");

        let template: CreatureTemplate =
            claimed(&plan.rows[0], &defaulted(PACKAGE_CREATURE)).expect("row builds");

        assert_eq!(template.name, "Kindled Sentinel");
        assert_eq!(template.level, 12);
        assert_eq!(template.armor, 120);
    }

    #[test]
    fn a_delta_that_retimes_a_spawn_drops_its_range() {
        let retime = |fields| {
            let plan = plan(&[artifact(
                "example.retimer",
                &creature_spawn_claim(
                    REAL_MAP,
                    REAL_CREATURE,
                    REAL_CREATURE_SPAWN,
                    "update",
                    fields,
                ),
            )])
            .expect("plan builds");
            let stored = CreatureSpawn {
                respawn_secs: 300,
                respawn_max_secs: 600,
                ..defaulted(plan.rows[0].row_id())
            };
            let spawn = updated_spawn(&plan.rows[0], Some(stored)).expect("row builds");
            (spawn.respawn_secs, spawn.respawn_max_secs)
        };

        assert_eq!(
            retime(r#"{"respawn_secs":{"type":"u32","value":120}}"#),
            (120, 0)
        );
        assert_eq!(retime(A_POSITION), (300, 600));
        assert_eq!(
            retime(
                r#"{"respawn_secs":{"type":"u32","value":120},"respawn_max_secs":{"type":"u32","value":180}}"#
            ),
            (120, 180)
        );
    }

    #[test]
    fn a_package_spawn_guid_is_recognised_by_its_spawn_identifier() {
        let package =
            lyracore_package_delta::packed_creature_spawn_guid(REAL_CREATURE, PACKAGE_CREATURE);
        let imported =
            lyracore_package_delta::packed_creature_spawn_guid(REAL_CREATURE, REAL_CREATURE_SPAWN);

        assert!(is_package_spawn_guid(package));
        assert!(!is_package_spawn_guid(imported));
    }
}
