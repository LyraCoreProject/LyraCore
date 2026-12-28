use spacetimedb::{ReducerContext, Table};

use lyracore_package_delta::{
    is_package_quest_id, FieldValue, Operation, PrimaryKey, Table as ClaimTable, TracedRow,
    QUEST_FAMILY,
};

use crate::quest::{
    game_quest_cast_objective, game_quest_flags, game_quest_objective, game_quest_reward_choice,
    game_quest_reward_item, game_quest_template, game_quest_text, QuestCastObjective,
    QuestObjective, QuestRewardChoice, QuestRewardItem,
};
use crate::world_rows::defaulted;
use crate::{
    game_creature_template, game_faction, game_gameobject_template, game_item_template, game_spell,
};

use super::{insert_claimed, missing_reference, updated, ClaimOps};

pub(super) const OPS: ClaimOps = ClaimOps {
    name: QUEST_FAMILY,
    in_package_range,
    row_is_present,
    check_references: Some(check_references),
    clear_package_range,
    write_row,
    after_write: None,
};

fn check_references(ctx: &ReducerContext, rows: &[TracedRow]) -> Result<(), String> {
    for row in rows {
        let quest_entry = row.key().quest_entry();
        if row.table() != ClaimTable::Quest && !quest_exists_after_apply(ctx, rows, quest_entry) {
            return Err(missing_reference(row, "quest_entry", quest_entry));
        }

        match row.table() {
            ClaimTable::Quest => {
                for field in ["prev_quest_id", "next_quest_id"] {
                    if let Some(entry) = claimed_u32(row, field) {
                        if entry != 0 && !quest_exists_after_apply(ctx, rows, entry) {
                            return Err(missing_reference(row, field, entry));
                        }
                    }
                }
                if let Some(entry) = claimed_u32(row, "src_item") {
                    if entry != 0 && !item_exists(ctx, entry) {
                        return Err(missing_reference(row, "src_item", entry));
                    }
                }
            }
            ClaimTable::QuestText | ClaimTable::QuestFlags => {}
            ClaimTable::QuestObjective => check_objective_reference(ctx, row)?,
            ClaimTable::QuestCastObjective => {
                if let Some(spell_id) = claimed_u32(row, "spell_id") {
                    if spell_id == 0 || ctx.db.game_spell().spell_id().find(spell_id).is_none() {
                        return Err(missing_reference(row, "spell_id", spell_id));
                    }
                }
            }
            ClaimTable::QuestRewardItem => {
                let PrimaryKey::QuestRewardItem { item_entry, .. } = row.key() else {
                    unreachable!("quest reward rows have quest reward keys")
                };
                if !item_exists(ctx, item_entry) {
                    return Err(missing_reference(row, "item_entry", item_entry));
                }
            }
            ClaimTable::QuestRewardChoice => {
                if let Some(item_entry) = claimed_u32(row, "item_entry") {
                    if !item_exists(ctx, item_entry) {
                        return Err(missing_reference(row, "item_entry", item_entry));
                    }
                }
            }
            other => unreachable!("quest reference check received {other}"),
        }
    }
    Ok(())
}

fn check_objective_reference(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    let current = if row.operation() == Operation::Update {
        ctx.db.game_quest_objective().id().find(row.row_id())
    } else {
        None
    };
    let kind = claimed_u8(row, "kind")
        .or_else(|| current.as_ref().map(|objective| objective.kind))
        .ok_or_else(|| format!("`{}` row {} has no objective kind", row.table(), row.key()))?;
    let target = claimed_u32(row, "target_entry")
        .or_else(|| current.as_ref().map(|objective| objective.target_entry))
        .ok_or_else(|| {
            format!(
                "`{}` row {} has no objective target",
                row.table(),
                row.key()
            )
        })?;

    let present = match kind {
        crate::quest::objective_kind::KILL_CREATURE => ctx
            .db
            .game_creature_template()
            .entry()
            .find(target)
            .is_some(),
        crate::quest::objective_kind::COLLECT_ITEM => item_exists(ctx, target),
        crate::quest::objective_kind::USE_GAMEOBJECT => ctx
            .db
            .game_gameobject_template()
            .entry()
            .find(target)
            .is_some(),
        crate::quest::objective_kind::EXPLORE_AREATRIGGER => target != 0,
        crate::quest::objective_kind::REPUTATION => ctx
            .db
            .game_faction()
            .faction_id()
            .find(target)
            .is_some_and(|faction| faction.reputation_index >= 0),
        _ => {
            return Err(format!(
                "`{}` row {} has unsupported objective kind {kind}",
                row.table(),
                row.key()
            ))
        }
    };
    if present {
        Ok(())
    } else {
        Err(missing_reference(row, "target_entry", target))
    }
}

fn quest_exists_after_apply(ctx: &ReducerContext, rows: &[TracedRow], entry: u32) -> bool {
    if is_package_quest_id(entry) {
        rows.iter().any(|row| {
            row.table() == ClaimTable::Quest
                && row.operation() == Operation::Insert
                && row.key().quest_entry() == entry
        })
    } else {
        ctx.db.game_quest_template().entry().find(entry).is_some()
    }
}

fn item_exists(ctx: &ReducerContext, entry: u32) -> bool {
    entry != 0 && ctx.db.game_item_template().entry().find(entry).is_some()
}

fn claimed_u32(row: &TracedRow, field: &str) -> Option<u32> {
    match row.fields().get(field).map(|claimed| &claimed.value) {
        Some(FieldValue::U32(value)) => Some(*value),
        _ => None,
    }
}

fn claimed_u8(row: &TracedRow, field: &str) -> Option<u8> {
    match row.fields().get(field).map(|claimed| &claimed.value) {
        Some(FieldValue::U8(value)) => Some(*value),
        _ => None,
    }
}

fn row_is_present(ctx: &ReducerContext, row: &TracedRow) -> bool {
    match row.table() {
        ClaimTable::Quest => ctx
            .db
            .game_quest_template()
            .entry()
            .find(row.key().quest_entry())
            .is_some(),
        ClaimTable::QuestText => ctx
            .db
            .game_quest_text()
            .quest_entry()
            .find(row.key().quest_entry())
            .is_some(),
        ClaimTable::QuestFlags => ctx
            .db
            .game_quest_flags()
            .quest_entry()
            .find(row.key().quest_entry())
            .is_some(),
        ClaimTable::QuestObjective => ctx
            .db
            .game_quest_objective()
            .id()
            .find(row.row_id())
            .is_some(),
        ClaimTable::QuestCastObjective => ctx
            .db
            .game_quest_cast_objective()
            .id()
            .find(row.row_id())
            .is_some(),
        ClaimTable::QuestRewardItem => ctx
            .db
            .game_quest_reward_item()
            .id()
            .find(row.row_id())
            .is_some(),
        ClaimTable::QuestRewardChoice => ctx
            .db
            .game_quest_reward_choice()
            .id()
            .find(row.row_id())
            .is_some(),
        other => unreachable!(
            "`check_claims_belong_to` refuses a non-quest row before the quest family's dispatch \
             runs, found {other}"
        ),
    }
}

fn in_package_range(row: &TracedRow) -> bool {
    is_package_quest_id(row.key().quest_entry())
}

fn clear_package_range(ctx: &ReducerContext) {
    crate::quest::reward_casts::forget();
    let templates = ctx.db.game_quest_template();
    let stale_templates: Vec<u32> = templates
        .iter()
        .filter(|q| is_package_quest_id(q.entry))
        .map(|q| q.entry)
        .collect();
    for entry in stale_templates {
        templates.entry().delete(entry);
    }

    let texts = ctx.db.game_quest_text();
    let stale_texts: Vec<u32> = texts
        .iter()
        .filter(|t| is_package_quest_id(t.quest_entry))
        .map(|t| t.quest_entry)
        .collect();
    for quest_entry in stale_texts {
        texts.quest_entry().delete(quest_entry);
    }

    let flags = ctx.db.game_quest_flags();
    let stale_flags: Vec<u32> = flags
        .iter()
        .filter(|f| is_package_quest_id(f.quest_entry))
        .map(|f| f.quest_entry)
        .collect();
    for quest_entry in stale_flags {
        flags.quest_entry().delete(quest_entry);
    }

    let objectives = ctx.db.game_quest_objective();
    let stale_objectives: Vec<u64> = objectives
        .iter()
        .filter(|o| is_package_quest_id(o.quest_entry))
        .map(|o| o.id)
        .collect();
    for id in stale_objectives {
        objectives.id().delete(id);
    }

    let cast_objectives = ctx.db.game_quest_cast_objective();
    let stale_cast_objectives: Vec<u64> = cast_objectives
        .iter()
        .filter(|o| is_package_quest_id(o.quest_entry))
        .map(|o| o.id)
        .collect();
    for id in stale_cast_objectives {
        cast_objectives.id().delete(id);
    }

    let reward_items = ctx.db.game_quest_reward_item();
    let stale_reward_items: Vec<u64> = reward_items
        .iter()
        .filter(|r| is_package_quest_id(r.quest_entry))
        .map(|r| r.id)
        .collect();
    for id in stale_reward_items {
        reward_items.id().delete(id);
    }

    let reward_choices = ctx.db.game_quest_reward_choice();
    let stale_reward_choices: Vec<u64> = reward_choices
        .iter()
        .filter(|r| is_package_quest_id(r.quest_entry))
        .map(|r| r.id)
        .collect();
    for id in stale_reward_choices {
        reward_choices.id().delete(id);
    }
}

fn write_row(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    let id = row.row_id();
    match (row.table(), row.operation()) {
        (ClaimTable::Quest, Operation::Insert) => {
            let entry = row.key().quest_entry();
            insert_claimed(&ctx.db.game_quest_template(), row, &defaulted(entry))?;
        }
        (ClaimTable::Quest, Operation::Update) => {
            let templates = ctx.db.game_quest_template();
            let stored = templates.entry().find(row.key().quest_entry());
            templates.entry().update(updated(row, stored)?);
        }
        (ClaimTable::QuestText, Operation::Insert) => {
            let quest_entry = row.key().quest_entry();
            insert_claimed(&ctx.db.game_quest_text(), row, &defaulted(quest_entry))?;
        }
        (ClaimTable::QuestText, Operation::Update) => {
            let texts = ctx.db.game_quest_text();
            let stored = texts.quest_entry().find(row.key().quest_entry());
            texts.quest_entry().update(updated(row, stored)?);
        }
        (ClaimTable::QuestFlags, Operation::Insert) => {
            let quest_entry = row.key().quest_entry();
            insert_claimed(&ctx.db.game_quest_flags(), row, &defaulted(quest_entry))?;
        }
        (ClaimTable::QuestFlags, Operation::Update) => {
            let flag_rows = ctx.db.game_quest_flags();
            let stored = flag_rows.quest_entry().find(row.key().quest_entry());
            flag_rows.quest_entry().update(updated(row, stored)?);
        }
        (ClaimTable::QuestObjective, Operation::Insert) => {
            insert_claimed(&ctx.db.game_quest_objective(), row, &objective_at(row))?;
        }
        (ClaimTable::QuestObjective, Operation::Update) => {
            let objectives = ctx.db.game_quest_objective();
            objectives
                .id()
                .update(updated(row, objectives.id().find(id))?);
        }
        (ClaimTable::QuestCastObjective, Operation::Insert) => {
            let cast_objective = cast_objective_at(row);
            insert_claimed(&ctx.db.game_quest_cast_objective(), row, &cast_objective)?;
        }
        (ClaimTable::QuestCastObjective, Operation::Update) => {
            let cast_objectives = ctx.db.game_quest_cast_objective();
            cast_objectives
                .id()
                .update(updated(row, cast_objectives.id().find(id))?);
        }
        (ClaimTable::QuestRewardItem, Operation::Insert) => {
            insert_claimed(&ctx.db.game_quest_reward_item(), row, &reward_item_at(row))?;
        }
        (ClaimTable::QuestRewardItem, Operation::Update) => {
            let reward_items = ctx.db.game_quest_reward_item();
            reward_items
                .id()
                .update(updated(row, reward_items.id().find(id))?);
        }
        (ClaimTable::QuestRewardChoice, Operation::Insert) => {
            insert_claimed(
                &ctx.db.game_quest_reward_choice(),
                row,
                &reward_choice_at(row),
            )?;
        }
        (ClaimTable::QuestRewardChoice, Operation::Update) => {
            let reward_choices = ctx.db.game_quest_reward_choice();
            reward_choices
                .id()
                .update(updated(row, reward_choices.id().find(id))?);
        }
        (other, _) => unreachable!(
            "`check_claims_belong_to` refuses a non-quest row before the quest family's dispatch \
             runs, found {other}"
        ),
    }
    Ok(())
}

fn objective_at(row: &TracedRow) -> QuestObjective {
    let (quest_entry, obj_index) = objective_of(row);
    QuestObjective {
        quest_entry,
        obj_index,
        ..defaulted(row.row_id())
    }
}

fn cast_objective_at(row: &TracedRow) -> QuestCastObjective {
    let (quest_entry, obj_index) = objective_of(row);
    QuestCastObjective {
        quest_entry,
        obj_index,
        ..defaulted(row.row_id())
    }
}

fn objective_of(row: &TracedRow) -> (u32, u8) {
    match row.key() {
        PrimaryKey::QuestObjective {
            quest_entry,
            obj_index,
        }
        | PrimaryKey::QuestCastObjective {
            quest_entry,
            obj_index,
        } => (quest_entry, obj_index),
        other => unreachable!("an objective row carries an objective key, found {other}"),
    }
}

fn reward_item_at(row: &TracedRow) -> QuestRewardItem {
    let PrimaryKey::QuestRewardItem {
        quest_entry,
        item_entry,
    } = row.key()
    else {
        unreachable!("a `game_quest_reward_item` row carries a reward item key")
    };
    QuestRewardItem {
        quest_entry,
        item_entry,
        ..defaulted(row.row_id())
    }
}

fn reward_choice_at(row: &TracedRow) -> QuestRewardChoice {
    let PrimaryKey::QuestRewardChoice {
        quest_entry,
        choice_index,
    } = row.key()
    else {
        unreachable!("a `game_quest_reward_choice` row carries a reward choice key")
    };
    QuestRewardChoice {
        quest_entry,
        choice_index,
        ..defaulted(row.row_id())
    }
}

#[cfg(test)]
mod tests {
    use super::super::claimed;
    use super::super::fixtures::{
        artifact, plan, quest_claim, quest_flags_claim, quest_objective_claim,
        quest_reward_item_claim, PACKAGE_QUEST, REAL_QUEST,
    };
    use super::*;

    #[test]
    fn tuning_a_package_quest_is_an_uninvented_package_row() {
        let plan = plan(&[artifact(
            "example.tuner",
            &quest_claim(
                PACKAGE_QUEST,
                "update",
                r#"{"reward_money":{"type":"u32","value":100}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(in_package_range(&plan.rows[0]));
    }

    #[test]
    fn tuning_a_base_quest_is_not_an_uninvented_package_row() {
        let plan = plan(&[artifact(
            "example.tuner",
            &quest_claim(
                REAL_QUEST,
                "update",
                r#"{"reward_money":{"type":"u32","value":100}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(!in_package_range(&plan.rows[0]));
    }

    #[test]
    fn tuning_a_package_quests_flags_is_an_uninvented_package_row() {
        let plan = plan(&[artifact(
            "example.tuner",
            &quest_flags_claim(
                PACKAGE_QUEST,
                "update",
                r#"{"flags":{"type":"u32","value":8}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(in_package_range(&plan.rows[0]));
    }

    #[test]
    fn tuning_a_base_quests_flags_is_not_an_uninvented_package_row() {
        let plan = plan(&[artifact(
            "example.tuner",
            &quest_flags_claim(
                REAL_QUEST,
                "update",
                r#"{"flags":{"type":"u32","value":8}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(!in_package_range(&plan.rows[0]));
    }

    #[test]
    fn an_inserted_objective_derives_its_packed_key_from_the_quest_and_the_slot() {
        let plan = plan(&[artifact(
            "example.bolt",
            &quest_objective_claim(
                PACKAGE_QUEST,
                2,
                "insert",
                r#"{"kind":{"type":"u8","value":0},"target_entry":{"type":"u32","value":6},"required_count":{"type":"u32","value":5}}"#,
            ),
        )])
        .expect("plan builds");

        let objective: QuestObjective =
            claimed(&plan.rows[0], &objective_at(&plan.rows[0])).expect("row builds");

        assert_eq!(objective.id, 0x7a12_0102);
        assert_eq!(objective.quest_entry, PACKAGE_QUEST);
        assert_eq!(objective.obj_index, 2);
        assert_eq!(objective.target_entry, 6);
        assert_eq!(objective.required_count, 5);
    }

    #[test]
    fn an_inserted_reward_item_derives_its_packed_key_from_the_quest_and_the_item() {
        let plan = plan(&[artifact(
            "example.bolt",
            &quest_reward_item_claim(
                PACKAGE_QUEST,
                25,
                "insert",
                r#"{"count":{"type":"u32","value":1}}"#,
            ),
        )])
        .expect("plan builds");

        let reward_item: QuestRewardItem =
            claimed(&plan.rows[0], &reward_item_at(&plan.rows[0])).expect("row builds");

        assert_eq!(reward_item.id, 0x007a_1201_0000_0019);
        assert_eq!(reward_item.quest_entry, PACKAGE_QUEST);
        assert_eq!(reward_item.item_entry, 25);
        assert_eq!(reward_item.count, 1);
    }
}
