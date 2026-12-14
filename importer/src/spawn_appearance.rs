use super::*;

// Like template choices, these rows are replaced by the creatures import.
// Their packed source keys keep them out of the template roll.
pub(super) fn apply(
    spawns: &[CreatureSpawnRow],
    rests: &HashMap<u64, SpawnRest>,
    appearance: &SpawnAppearance,
    loads: &mut [TableLoad],
    findings: &mut Findings,
) {
    for &(guid, entry, ..) in spawns {
        let Some(rest) = rests.get(&guid) else {
            continue;
        };
        let key = || {
            crate::load::Row::new()
                .with("id", world_guid(entry, guid))
                .with("entry", entry)
                .with("weight", 0u32)
        };
        let display = rest.display_id;
        if display != 0 {
            if let Some(model) = appearance.models.get(&display) {
                let scale = appearance
                    .scales
                    .get(&display)
                    .copied()
                    .filter(|s| *s > 0.)
                    .unwrap_or(1.);
                let load = loads
                    .iter_mut()
                    .find(|l| l.table == "game_creature_display")
                    .unwrap();
                load.rows.push(
                    key()
                        .with("display_id", display)
                        .with("scale", scale)
                        .with("gender", model.gender)
                        .with("bounding_radius", model.bounding_radius),
                );
                if model.alternate != 0 && appearance.models.contains_key(&model.alternate) {
                    finding(findings, "creatures.addon-alternate-gender", guid);
                }
            } else {
                finding(findings, "creatures.addon-display", guid);
            }
        }
        let Some(id) = rest.equipment_id else {
            continue;
        };
        let [main, off, ranged] = match (id, appearance.choices.get(&id).map(Vec::as_slice)) {
            (0, _) => [0; 3],
            (_, Some([choice])) if choice.probability > 0 => choice.items,
            _ => {
                finding(findings, "creatures.addon-equipment", guid);
                continue;
            }
        };
        let load = loads
            .iter_mut()
            .find(|l| l.table == "game_creature_equipment")
            .unwrap();
        load.rows.push(
            key()
                .with("main_hand", main)
                .with("off_hand", off)
                .with("ranged", ranged),
        );
    }
}

#[cfg(test)]
mod checks {
    use super::*;
    use crate::load::Value;

    #[test]
    fn addon_model_uses_its_dbc_scale_and_gender_and_zero_equipment_clears_all_slots() {
        let source = tests::spawn_source(
            "INSERT INTO creature (guid,id) VALUES (1,5090042),(2,5090042),(3,5090042);",
            "INSERT INTO creature_addon (guid,display_id,equipment_id) VALUES (1,89,0),(2,0,80),(3,0,-1);
             INSERT INTO creature_display_info_addon (display_id,build,gender,display_id_other_gender,bounding_radius,combat_reach) VALUES (89,5875,1,0,0.5,1.5),(100,5875,0,0,1,1.5);
             INSERT INTO item_template (entry, inventory_type) VALUES (2711,13);
             INSERT INTO creature_equip_template (entry,item1) VALUES (80,2711);");
        let mut findings = Findings::new();
        let mut loads = Vec::new();
        let mut appearance = templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut findings,
        )
        .unwrap();
        appearance.scales.insert(89, 1.5);
        let rests = spawn_rests(&source, &HashSet::from([1, 2, 3]), &mut findings).unwrap();
        let spawns = [1, 2, 3].map(|id| (id, 5090042, 0., 0., 0., 0., 0, 300, 0));
        apply(&spawns, &rests, &appearance, &mut loads, &mut findings);
        assert!(findings.is_empty(), "{findings:?}");
        let displays = &loads
            .iter()
            .find(|l| l.table == "game_creature_display")
            .unwrap()
            .rows;
        assert_eq!(displays.len(), 2);
        assert_eq!(displays[1].get("display_id"), Some(&Value::Int(89)));
        assert_eq!(displays[1].get("scale"), Some(&Value::Float(1.5)));
        assert_eq!(displays[1].get("gender"), Some(&Value::Int(1)));
        let equipment = &loads
            .iter()
            .find(|l| l.table == "game_creature_equipment")
            .unwrap()
            .rows;
        assert_eq!(equipment.len(), 2);
        for column in ["main_hand", "off_hand", "ranged"] {
            assert_eq!(equipment[0].get(column), Some(&Value::Int(0)));
        }
        assert_eq!(equipment[1].get("main_hand"), Some(&Value::Int(2711)));
    }
}
