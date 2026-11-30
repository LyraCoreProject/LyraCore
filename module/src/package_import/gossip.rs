use spacetimedb::{ReducerContext, Table};

use lyracore_package_delta::{
    is_package_gossip_id, Operation, Table as ClaimTable, TracedRow, GOSSIP_FAMILY,
};

use crate::game_creature_template;
use crate::world_rows::defaulted;
use crate::{
    game_gossip_menu, game_gossip_menu_profile, game_gossip_menu_profile_option,
    game_gossip_option, game_npc_text, game_npc_text_slot,
};

use super::{insert_claimed, missing_reference, updated, ClaimOps};

pub(super) const OPS: ClaimOps = ClaimOps {
    name: GOSSIP_FAMILY,
    in_package_range,
    row_is_present,
    check_references: Some(check_references),
    clear_package_range,
    write_row,
    after_write: None,
};

fn check_references(ctx: &ReducerContext, rows: &[TracedRow]) -> Result<(), String> {
    for row in rows {
        match row.table() {
            ClaimTable::GossipMenu | ClaimTable::GossipMenuProfile | ClaimTable::NpcTextSlot => {
                let text_id = final_u32(ctx, row, "text_id")?;
                if !npc_text_exists_after_apply(ctx, rows, text_id) {
                    return Err(missing_reference(row, "text_id", text_id));
                }
            }
            ClaimTable::GossipMenuProfileOption => {
                let menu_id = final_u32(ctx, row, "menu_id")?;
                if !menu_profile_exists_after_apply(ctx, rows, menu_id) {
                    return Err(missing_reference(row, "menu_id", menu_id));
                }
            }
            ClaimTable::GossipOption => {
                let entry = final_u32(ctx, row, "entry")?;
                if entry == 0
                    || ctx
                        .db
                        .game_creature_template()
                        .entry()
                        .find(entry)
                        .is_none()
                {
                    return Err(missing_reference(row, "entry", entry));
                }
            }
            ClaimTable::NpcText => {}
            other => unreachable!("gossip reference check received {other}"),
        }
    }
    Ok(())
}

fn npc_text_exists_after_apply(ctx: &ReducerContext, rows: &[TracedRow], text_id: u32) -> bool {
    if text_id == 0 {
        return false;
    }
    if is_package_gossip_id(u64::from(text_id)) {
        return rows.iter().any(|row| {
            row.table() == ClaimTable::NpcText
                && row.operation() == Operation::Insert
                && row.row_id() == u64::from(text_id)
        });
    }
    ctx.db.game_npc_text().text_id().find(text_id).is_some()
}

fn menu_profile_exists_after_apply(ctx: &ReducerContext, rows: &[TracedRow], menu_id: u32) -> bool {
    if menu_id == 0 {
        return false;
    }
    if is_package_gossip_id(u64::from(menu_id)) {
        return rows.iter().any(|row| {
            row.table() == ClaimTable::GossipMenuProfile
                && row.operation() == Operation::Insert
                && row.row_id() == u64::from(menu_id)
        });
    }
    ctx.db
        .game_gossip_menu_profile()
        .menu_id()
        .find(menu_id)
        .is_some()
}

fn final_u32(ctx: &ReducerContext, row: &TracedRow, field: &str) -> Result<u32, String> {
    super::final_u32(row, field, || {
        let id = row.row_id();
        match row.table() {
            ClaimTable::GossipMenu => ctx
                .db
                .game_gossip_menu()
                .entry()
                .find(id as u32)
                .map(|menu| menu.text_id),
            ClaimTable::GossipMenuProfile => ctx
                .db
                .game_gossip_menu_profile()
                .menu_id()
                .find(id as u32)
                .map(|profile| profile.text_id),
            ClaimTable::GossipMenuProfileOption => ctx
                .db
                .game_gossip_menu_profile_option()
                .row_id()
                .find(id as u32)
                .map(|option| option.menu_id),
            ClaimTable::GossipOption => ctx
                .db
                .game_gossip_option()
                .row_id()
                .find(id as u32)
                .map(|option| option.entry),
            ClaimTable::NpcTextSlot => ctx
                .db
                .game_npc_text_slot()
                .id()
                .find(id)
                .map(|slot| slot.text_id),
            other => unreachable!("gossip value lookup received {other}"),
        }
    })
}

fn row_is_present(ctx: &ReducerContext, row: &TracedRow) -> bool {
    let id = row.row_id();
    match row.table() {
        ClaimTable::GossipMenu => ctx.db.game_gossip_menu().entry().find(id as u32).is_some(),
        ClaimTable::GossipMenuProfile => ctx
            .db
            .game_gossip_menu_profile()
            .menu_id()
            .find(id as u32)
            .is_some(),
        ClaimTable::GossipMenuProfileOption => ctx
            .db
            .game_gossip_menu_profile_option()
            .row_id()
            .find(id as u32)
            .is_some(),
        ClaimTable::GossipOption => ctx
            .db
            .game_gossip_option()
            .row_id()
            .find(id as u32)
            .is_some(),
        ClaimTable::NpcText => ctx.db.game_npc_text().text_id().find(id as u32).is_some(),
        ClaimTable::NpcTextSlot => ctx.db.game_npc_text_slot().id().find(id).is_some(),
        other => unreachable!(
            "`check_claims_belong_to` refuses a non-gossip row before the gossip family's dispatch \
             runs, found {other}"
        ),
    }
}

fn in_package_range(row: &TracedRow) -> bool {
    row.table() != ClaimTable::GossipMenu && is_package_gossip_id(row.row_id())
}

fn clear_package_range(ctx: &ReducerContext) {
    let profiles = ctx.db.game_gossip_menu_profile();
    for menu_id in package_keys(profiles.iter().map(|row| u64::from(row.menu_id))) {
        profiles.menu_id().delete(menu_id as u32);
    }

    let profile_options = ctx.db.game_gossip_menu_profile_option();
    for row_id in package_keys(profile_options.iter().map(|row| u64::from(row.row_id))) {
        profile_options.row_id().delete(row_id as u32);
    }

    let options = ctx.db.game_gossip_option();
    for row_id in package_keys(options.iter().map(|row| u64::from(row.row_id))) {
        options.row_id().delete(row_id as u32);
    }

    let slots = ctx.db.game_npc_text_slot();
    for id in package_keys(slots.iter().map(|row| row.id)) {
        slots.id().delete(id);
    }

    // Clear greeting slots before the bodies they reference.
    let texts = ctx.db.game_npc_text();
    for text_id in package_keys(texts.iter().map(|row| u64::from(row.text_id))) {
        texts.text_id().delete(text_id as u32);
    }
}

fn package_keys(keys: impl Iterator<Item = u64>) -> Vec<u64> {
    keys.filter(|key| is_package_gossip_id(*key)).collect()
}

fn write_row(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    match row.operation() {
        Operation::Insert => insert_row(ctx, row),
        Operation::Update => update_row(ctx, row),
    }
}

fn insert_row(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    let id = row.row_id();
    match row.table() {
        ClaimTable::GossipMenuProfile => {
            insert_claimed(
                &ctx.db.game_gossip_menu_profile(),
                row,
                &defaulted(id as u32),
            )?;
        }
        ClaimTable::GossipMenuProfileOption => {
            let options = ctx.db.game_gossip_menu_profile_option();
            insert_claimed(&options, row, &defaulted(id as u32))?;
        }
        ClaimTable::GossipOption => {
            insert_claimed(&ctx.db.game_gossip_option(), row, &defaulted(id as u32))?;
        }
        ClaimTable::NpcText => {
            insert_claimed(&ctx.db.game_npc_text(), row, &defaulted(id as u32))?;
        }
        ClaimTable::NpcTextSlot => {
            insert_claimed(&ctx.db.game_npc_text_slot(), row, &defaulted(id))?;
        }
        ClaimTable::GossipMenu => unreachable!(
            "`check_inventable` refuses every insert on `game_gossip_menu` before a `Claim` can \
             exist; see `DeltaError::InsertNotSupported`"
        ),
        other => unreachable!(
            "`check_claims_belong_to` refuses a non-gossip row before the gossip family's dispatch \
             runs, found {other}"
        ),
    }
    Ok(())
}

fn update_row(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    let id = row.row_id();
    match row.table() {
        ClaimTable::GossipMenu => {
            let menus = ctx.db.game_gossip_menu();
            menus
                .entry()
                .update(updated(row, menus.entry().find(id as u32))?);
        }
        ClaimTable::GossipMenuProfile => {
            let profiles = ctx.db.game_gossip_menu_profile();
            let stored = profiles.menu_id().find(id as u32);
            profiles.menu_id().update(updated(row, stored)?);
        }
        ClaimTable::GossipMenuProfileOption => {
            let options = ctx.db.game_gossip_menu_profile_option();
            let stored = options.row_id().find(id as u32);
            options.row_id().update(updated(row, stored)?);
        }
        ClaimTable::GossipOption => {
            let options = ctx.db.game_gossip_option();
            let stored = options.row_id().find(id as u32);
            options.row_id().update(updated(row, stored)?);
        }
        ClaimTable::NpcText => {
            let texts = ctx.db.game_npc_text();
            texts
                .text_id()
                .update(updated(row, texts.text_id().find(id as u32))?);
        }
        ClaimTable::NpcTextSlot => {
            let slots = ctx.db.game_npc_text_slot();
            slots.id().update(updated(row, slots.id().find(id))?);
        }
        other => unreachable!(
            "`check_claims_belong_to` refuses a non-gossip row before the gossip family's dispatch \
             runs, found {other}"
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{artifact, npc_text_claim, plan, PACKAGE_GOSSIP, REAL_NPC_TEXT};
    use super::*;

    #[test]
    fn tuning_a_package_npc_text_no_enabled_package_inserts_is_refused() {
        let plan = plan(&[artifact(
            "example.tuner",
            &npc_text_claim(
                PACKAGE_GOSSIP as u32,
                "update",
                r#"{"text":{"type":"string","value":"Hail."}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(in_package_range(&plan.rows[0]));
    }

    #[test]
    fn tuning_a_real_npc_text_row_is_not_an_uninvented_package_row() {
        let plan = plan(&[artifact(
            "example.tuner",
            &npc_text_claim(
                REAL_NPC_TEXT,
                "update",
                r#"{"text":{"type":"string","value":"Hail."}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(!in_package_range(&plan.rows[0]));
    }
}
