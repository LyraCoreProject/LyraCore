use super::*;

// Both Blackrock Spire placements may roll either template. Keep the fixed
// addon on the authored spawn so neither template's normal odds change.
pub(super) fn scarshield(
    spawns: &[CreatureSpawnRow],
    rests: &HashMap<u64, SpawnRest>,
    choices: &EquipmentChoices,
    loads: &mut [TableLoad],
    findings: &mut Findings,
) {
    let Some(load) = loads
        .iter_mut()
        .find(|l| l.table == "game_creature_equipment")
    else {
        return;
    };
    for &(guid, entry, ..) in spawns {
        if !matches!(entry, 9097 | 9098) {
            continue;
        }
        let Some(id) = rests.get(&guid).and_then(|rest| rest.equipment_id) else {
            continue;
        };
        let Some([choice]) = choices.get(&id).map(Vec::as_slice) else {
            continue;
        };
        if choice.probability == 0 {
            continue;
        }
        let [main, off, ranged] = choice.items;
        load.rows.push(
            crate::load::Row::new()
                .with("id", world_guid(entry, guid))
                .with("entry", entry)
                .with("weight", 0u32)
                .with("main_hand", main)
                .with("off_hand", off)
                .with("ranged", ranged),
        );
        if let Some(missing) = findings.get_mut("creatures.addon-equipment") {
            missing.remove(&guid.to_string());
            if missing.is_empty() {
                findings.remove("creatures.addon-equipment");
            }
        }
    }
}
