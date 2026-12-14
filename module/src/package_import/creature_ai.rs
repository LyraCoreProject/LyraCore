use std::collections::BTreeMap;

use spacetimedb::{ReducerContext, Table};

use lyracore_package_delta::{
    is_package_creature_ai_id, FieldValue, Operation, Table as ClaimTable, TracedRow,
    CREATURE_AI_FAMILY,
};

use crate::creatures::CreatureInstruction;
use crate::encounter::EncounterBinding;
use crate::quest::game_quest_event_requirement;
use crate::world_rows::defaulted;
use crate::{
    game_creature_ai_broadcast_text, game_creature_ai_definition, game_creature_ai_summon,
    game_quest_template, CreatureAiDefinition,
};

use super::{insert_claimed, updated, ClaimOps};

pub(super) const OPS: ClaimOps = ClaimOps {
    name: CREATURE_AI_FAMILY,
    in_package_range,
    row_is_present,
    check_references: Some(check_references),
    clear_package_range,
    write_row,
    after_write: None,
};

fn check_references(ctx: &ReducerContext, rows: &[TracedRow]) -> Result<(), String> {
    check_quests_exist(ctx, rows)?;
    check_encounter_ownership(ctx, rows)
}

fn check_quests_exist(ctx: &ReducerContext, rows: &[TracedRow]) -> Result<(), String> {
    for row in rows {
        if row.table() != ClaimTable::QuestEventRequirement {
            continue;
        }
        let quest_entry = final_quest_entry(ctx, row)?;
        if quest_entry == 0
            || ctx
                .db
                .game_quest_template()
                .entry()
                .find(quest_entry)
                .is_none()
        {
            return Err(format!(
                "`{}` row {} references missing quest_entry {quest_entry}",
                row.table(),
                row.key()
            ));
        }
    }
    Ok(())
}

fn final_quest_entry(ctx: &ReducerContext, row: &TracedRow) -> Result<u32, String> {
    if let Some(FieldValue::U32(value)) = row
        .fields()
        .get("quest_entry")
        .map(|claimed| &claimed.value)
    {
        return Ok(*value);
    }

    ctx.db
        .game_quest_event_requirement()
        .id()
        .find(row.row_id())
        .map(|requirement| requirement.quest_entry)
        .ok_or_else(|| {
            format!(
                "`{}` row {} vanished during preflight",
                row.table(),
                row.key()
            )
        })
}

fn check_encounter_ownership(ctx: &ReducerContext, rows: &[TracedRow]) -> Result<(), String> {
    let claims_catalogue_row = rows.iter().any(|row| {
        matches!(
            row.table(),
            ClaimTable::CreatureAiBroadcastText | ClaimTable::CreatureAiSummon
        )
    });
    if !claims_catalogue_row {
        return Ok(());
    }

    let owned = encounter_owned_rows(ctx);
    for row in rows {
        let key = match row.table() {
            ClaimTable::CreatureAiBroadcastText => OwnedRow::BroadcastText(row.row_id() as u32),
            ClaimTable::CreatureAiSummon => OwnedRow::Summon(row.row_id() as u32),
            ClaimTable::QuestEventRequirement => continue,
            other => unreachable!(
                "`check_claims_belong_to` refuses a non-creature-ai row before this family's \
                 dispatch runs, found {other}"
            ),
        };
        if let Some(owner) = owned.get(&key) {
            return Err(format!(
                "`{}` row {} is part of {}'s EventAI, which the Encounter Binding {:?} owns; \
                 that encounter's Package decides its fight",
                row.table(),
                row.key(),
                owner.creature,
                owner.binding
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum OwnedRow {
    BroadcastText(u32),
    Summon(u32),
}

#[derive(Debug, Clone)]
struct EncounterOwner {
    creature: String,
    binding: EncounterBinding,
}

fn encounter_owned_rows(ctx: &ReducerContext) -> BTreeMap<OwnedRow, EncounterOwner> {
    let mut owned = BTreeMap::new();
    for definition in ctx.db.game_creature_ai_definition().iter() {
        let Some(binding) = notified_binding(&definition) else {
            continue;
        };
        let owner = EncounterOwner {
            creature: subject_of(&definition),
            binding,
        };
        for instruction in definition.rules.iter().flat_map(|rule| &rule.instructions) {
            match instruction {
                CreatureInstruction::Speak(speak) => {
                    for id in &speak.broadcast_ids {
                        owned.insert(OwnedRow::BroadcastText(*id), owner.clone());
                    }
                }
                CreatureInstruction::Summon(summon) => {
                    owned.insert(OwnedRow::Summon(summon.summon_location_id), owner.clone());
                }
                CreatureInstruction::LimitedSummon(rule) => {
                    owned.insert(
                        OwnedRow::Summon(rule.summon.summon_location_id),
                        owner.clone(),
                    );
                }
                CreatureInstruction::RunningSummon(rule)
                | CreatureInstruction::ScriptedSummon(rule) => {
                    owned.insert(
                        OwnedRow::Summon(rule.summon.summon_location_id),
                        owner.clone(),
                    );
                }
                CreatureInstruction::RuledSummon(summon) => {
                    owned.insert(OwnedRow::Summon(summon.summon_location_id), owner.clone());
                }
                _ => {}
            }
        }
    }
    owned
}

fn notified_binding(definition: &CreatureAiDefinition) -> Option<EncounterBinding> {
    definition
        .rules
        .iter()
        .flat_map(|rule| &rule.instructions)
        .find_map(|instruction| match instruction {
            CreatureInstruction::NotifyEncounter(notify) => Some(notify.binding),
            _ => None,
        })
}

fn subject_of(definition: &CreatureAiDefinition) -> String {
    if definition.creature_entry == 0 {
        format!("creature guid {}", definition.creature_guid)
    } else {
        format!("creature {}", definition.creature_entry)
    }
}

fn in_package_range(row: &TracedRow) -> bool {
    is_package_creature_ai_id(row.row_id())
}

fn row_is_present(ctx: &ReducerContext, row: &TracedRow) -> bool {
    match row.table() {
        ClaimTable::CreatureAiBroadcastText => ctx
            .db
            .game_creature_ai_broadcast_text()
            .id()
            .find(row.row_id() as u32)
            .is_some(),
        ClaimTable::CreatureAiSummon => ctx
            .db
            .game_creature_ai_summon()
            .id()
            .find(row.row_id() as u32)
            .is_some(),
        ClaimTable::QuestEventRequirement => ctx
            .db
            .game_quest_event_requirement()
            .id()
            .find(row.row_id())
            .is_some(),
        other => unreachable!(
            "`check_claims_belong_to` refuses a non-creature-ai row before this family's dispatch \
             runs, found {other}"
        ),
    }
}

fn clear_package_range(ctx: &ReducerContext) {
    let texts = ctx.db.game_creature_ai_broadcast_text();
    let stale: Vec<u32> = texts
        .iter()
        .map(|text| text.id)
        .filter(|id| is_package_creature_ai_id(u64::from(*id)))
        .collect();
    for id in stale {
        texts.id().delete(id);
    }

    let summons = ctx.db.game_creature_ai_summon();
    let stale: Vec<u32> = summons
        .iter()
        .map(|summon| summon.id)
        .filter(|id| is_package_creature_ai_id(u64::from(*id)))
        .collect();
    for id in stale {
        summons.id().delete(id);
    }

    let requirements = ctx.db.game_quest_event_requirement();
    let stale: Vec<u64> = requirements
        .iter()
        .map(|requirement| requirement.id)
        .filter(|id| is_package_creature_ai_id(*id))
        .collect();
    for id in stale {
        requirements.id().delete(id);
    }
}

fn write_row(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    let id = row.row_id();
    match (row.table(), row.operation()) {
        (ClaimTable::CreatureAiBroadcastText, Operation::Insert) => {
            let texts = ctx.db.game_creature_ai_broadcast_text();
            insert_claimed(&texts, row, &defaulted(id as u32))?;
        }
        (ClaimTable::CreatureAiBroadcastText, Operation::Update) => {
            let texts = ctx.db.game_creature_ai_broadcast_text();
            texts.id().update(updated(row, texts.id().find(id as u32))?);
        }
        (ClaimTable::CreatureAiSummon, Operation::Insert) => {
            insert_claimed(
                &ctx.db.game_creature_ai_summon(),
                row,
                &defaulted(id as u32),
            )?;
        }
        (ClaimTable::CreatureAiSummon, Operation::Update) => {
            let summons = ctx.db.game_creature_ai_summon();
            summons
                .id()
                .update(updated(row, summons.id().find(id as u32))?);
        }
        (ClaimTable::QuestEventRequirement, Operation::Insert) => {
            insert_claimed(&ctx.db.game_quest_event_requirement(), row, &defaulted(id))?;
        }
        (ClaimTable::QuestEventRequirement, Operation::Update) => {
            let requirements = ctx.db.game_quest_event_requirement();
            requirements
                .id()
                .update(updated(row, requirements.id().find(id))?);
        }
        (other, _) => unreachable!(
            "`check_claims_belong_to` refuses a non-creature-ai row before this family's dispatch \
             runs, found {other}"
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{
        artifact, broadcast_text_claim, plan, PACKAGE_BROADCAST_TEXT, REAL_BROADCAST_TEXT,
    };
    use super::*;

    #[test]
    fn tuning_a_package_broadcast_text_no_enabled_package_inserts_is_refused() {
        let plan = plan(&[artifact(
            "example.tuner",
            &broadcast_text_claim(
                PACKAGE_BROADCAST_TEXT,
                "update",
                r#"{"chat_type":{"type":"u8","value":1}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(is_package_creature_ai_id(plan.rows[0].row_id()));
    }

    #[test]
    fn tuning_an_imported_broadcast_text_is_not_an_uninvented_package_row() {
        let plan = plan(&[artifact(
            "example.tuner",
            &broadcast_text_claim(
                REAL_BROADCAST_TEXT,
                "update",
                r#"{"chat_type":{"type":"u8","value":1}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(!is_package_creature_ai_id(plan.rows[0].row_id()));
    }
}
