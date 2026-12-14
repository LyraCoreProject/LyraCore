//! The World Source `conditions` table, read once per Import Family that gates rows by it.
//! The gossip family loads it as `game_gossip_condition`; loot, vendor, quest, AreaTrigger and
//! EventAI rows name a `condition_id` in that table.

use std::collections::BTreeMap;

use lyracore_shared::condition::{self, Condition, ConditionKind, Unavailable, WOW_PATCH};
use lyracore_shared::constants::gossip_condition;

use crate::dump::{gmo, parse_table};

pub(super) type Conditions = BTreeMap<u32, Condition>;

/// A duplicated source id; it fails every check.
const UNAVAILABLE: Condition = Condition {
    kind: ConditionKind::Unsupported(i32::MIN),
    values: [0; 4],
    flags: 0,
};

pub(super) fn read(dump: &(impl crate::dump::TableRows + ?Sized)) -> anyhow::Result<Conditions> {
    let mut conditions = BTreeMap::new();
    for row in parse_table(dump, "conditions")?.iter() {
        let id = row.number::<u32>("condition_entry")?;
        if id == 0 {
            continue;
        }
        let source_type = row.number::<i32>("type")?;
        let mut values = [0; 4];
        for (slot, value) in values.iter_mut().enumerate() {
            *value = row.number::<i32>(&format!("value{}", slot + 1))? as u32;
        }
        let mut condition = Condition {
            kind: ConditionKind::from_code(source_type),
            values,
            flags: row.number("flags")?,
        };
        if source_type == WOW_PATCH && condition.values[2..] == [0, 0] {
            let enabled =
                crate::source_selection::wow_patch(condition.values[0], condition.values[1])?;
            condition.kind = ConditionKind::Always;
            condition.values = [0; 4];
            condition.flags ^= u8::from(!enabled);
        }
        if conditions.insert(id, condition).is_some() {
            eprintln!("condition {id}: duplicate source id; unavailable");
            conditions.insert(id, UNAVAILABLE);
        }
    }
    Ok(conditions)
}

/// Why the graph under `id` fails every check, or `None` when the Module can answer it.
pub(super) fn unavailable(id: u32, conditions: &Conditions) -> Option<Unavailable> {
    condition::validate(id, |id| conditions.get(&id).copied()).err()
}

pub(super) fn rows_of(conditions: &Conditions) -> Vec<crate::load::Row> {
    conditions
        .iter()
        .map(|(&id, condition)| {
            let Condition {
                kind,
                values: [a, b, c, d],
                flags,
            } = *condition;
            crate::load::Row::new()
                .with("condition_id", id)
                .with("kind", kind.code())
                .with("value_1", a)
                .with("value_2", b)
                .with("value_3", c)
                .with("value_4", d)
                .with("flags", flags)
        })
        .collect()
}

pub(super) fn resolve(
    row: &crate::world_source::Row,
    conditions: &Conditions,
) -> anyhow::Result<(u32, u32, u32)> {
    let menu_id = row.numeric_text(gmo::MENU_ID)?;
    let option_id = row.numeric_text(gmo::ID)?;
    let diagnostic = |reason: &str| {
        eprintln!(
            "gossip menu {} option {}: {reason}; unavailable",
            menu_id, option_id,
        )
    };
    let Ok(id) = row.numeric_text(gmo::CONDITION_ID)?.parse::<u32>() else {
        diagnostic("invalid condition reference");
        return Ok((gossip_condition::NEVER, 0, 0));
    };
    if id == 0 {
        return Ok((gossip_condition::NONE, 0, 0));
    }
    if let Some(reason) = unavailable(id, conditions) {
        diagnostic(&format!("condition {id}: {reason:?}"));
    }
    Ok((gossip_condition::REFERENCE, id, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conditions(sql: &str) -> crate::world_source::WorldSource {
        crate::world_source::fixture_sql(&format!(
            "CREATE TABLE conditions (condition_entry INTEGER, type INTEGER, value1 INTEGER DEFAULT 0,
                value2 INTEGER DEFAULT 0, value3 INTEGER DEFAULT 0, value4 INTEGER DEFAULT 0,
                flags INTEGER DEFAULT 0); {sql}"
        ))
    }

    #[test]
    fn quest_conditions_accept_map_events_and_both_aurius_states() {
        let rows = read(&conditions(
            "INSERT INTO conditions VALUES
             (4463,36,4463,0,0,0,0),(4481,36,4481,0,0,0,0),(4482,36,4482,0,0,0,0),
             (4483,36,4483,0,0,0,0),(4484,36,4484,0,0,0,0),
             (3755,34,7,0,0,0,0),(3757,34,7,2,0,0,0);",
        ))
        .unwrap();
        for id in [4463, 4481, 4482, 4483, 4484] {
            assert_eq!(unavailable(id, &rows), None);
            assert_eq!(rows[&id].kind, ConditionKind::MapEventActive);
            assert_eq!(rows[&id].values[0], id);
        }
        for (id, state) in [(3755, 0), (3757, 2)] {
            assert_eq!(unavailable(id, &rows), None);
            assert_eq!(rows[&id].kind, ConditionKind::InstanceData);
            assert_eq!(rows[&id].values, [7, state, 0, 0]);
        }
    }

    #[test]
    fn compound_operands_and_reverse_flags_survive_import() {
        let rows = read(&conditions("INSERT INTO `conditions` (`condition_entry`, `type`, `value1`, `value2`, `value3`, `value4`, `flags`) VALUES (501,-2,502,503,504,505,1),(502,15,20,1,0,0,0),(503,6,469,0,0,0,0),(504,14,1,128,0,0,0),(505,8,777,0,0,0,0);")).unwrap();
        assert_eq!(
            rows[&501],
            Condition {
                kind: ConditionKind::Any,
                values: [502, 503, 504, 505],
                flags: 1
            }
        );
        assert_eq!(rows[&504].values, [1, 128, 0, 0]);
        assert_eq!(
            rows_of(&rows)[0].text(),
            "condition_id=501,kind=-2,value_1=502,value_2=503,value_3=504,value_4=505,flags=1"
        );
    }

    #[test]
    fn nearby_conditions_keep_search_operands_and_validate_inside_compounds() {
        let rows = read(&conditions(
            "INSERT INTO conditions VALUES
            (1,-1,2,3,4,0,0),(2,20,500,10,1,1,3),(3,21,600,0,0,0,0),
            (4,56,2,25,0,0,0),(5,56,3,25,0,0,1);",
        ))
        .unwrap();
        assert_eq!(unavailable(1, &rows), None);
        assert_eq!(unavailable(5, &rows), Some(Unavailable::Operands(56)));
        assert_eq!(
            rows_of(&rows)[1].text(),
            "condition_id=2,kind=20,value_1=500,value_2=10,value_3=1,value_4=1,flags=3"
        );
    }

    #[test]
    fn every_kind_keeps_its_code_and_signed_values() {
        let rows = read(&conditions("INSERT INTO `conditions` (`condition_entry`, `type`, `value1`, `value2`, `value3`, `value4`) VALUES (1,54,-100,-2,5,30),(2,99,9,1,0,0),(3,1,1234,-1,0,0);")).unwrap();
        assert_eq!(rows[&1].kind, ConditionKind::DistanceToPosition);
        assert_eq!(rows[&1].values, [-100i32 as u32, -2i32 as u32, 5, 30]);
        assert_eq!(rows[&2].kind, ConditionKind::Unsupported(99));
        assert_eq!(rows[&2].values, [9, 1, 0, 0]);
        assert_eq!(unavailable(1, &rows), None);
        assert_eq!(unavailable(2, &rows), Some(Unavailable::Unsupported(99)));
        assert_eq!(unavailable(3, &rows), None);
    }

    #[test]
    fn non_numeric_operands_fail_the_read() {
        let error = read(&conditions("INSERT INTO `conditions` (`condition_entry`, `type`, `value1`, `value2`) VALUES (1,9,777,'bad');")).unwrap_err();
        assert!(error.to_string().contains("conditions.value2"));
    }

    #[test]
    fn duplicate_and_unresolvable_source_rows_stay_unavailable() {
        let rows = read(&conditions("INSERT INTO `conditions` (`condition_entry`, `type`, `value1`, `value2`) VALUES (1,99,777,0),(2,0,0,0),(2,0,0,0),(3,-3,1,0),(4,-3,2,0),(5,-3,6,0),(6,-3,5,0);")).unwrap();
        for (id, reason) in [
            (1, Unavailable::Unsupported(99)),
            (2, Unavailable::Unsupported(i32::MIN)),
            (3, Unavailable::Unsupported(99)),
            (4, Unavailable::Unsupported(i32::MIN)),
            (5, Unavailable::Cycle(5)),
            (6, Unavailable::Cycle(6)),
        ] {
            assert_eq!(unavailable(id, &rows), Some(reason));
        }
    }
}
