// wow_dbc 0.3 omits build-5875 InterruptFlags at column 21 and realigns at column 120.

use anyhow::{bail, Context, Result};
use std::collections::BTreeSet;

#[derive(Default, Debug)]
pub(crate) struct Spell {
    pub(crate) id: u32,
    pub(crate) school: u32,
    pub(crate) dispel_type: u32,
    pub(crate) mechanic: u32,
    pub(crate) attributes: u32,
    pub(crate) attributes_ex1: u32,
    pub(crate) attributes_ex2: u32,
    pub(crate) attributes_ex3: u32,
    pub(crate) attributes_ex4: u32,
    pub(crate) damage_class: u32,
    pub(crate) shapeshift_mask: u32,
    pub(crate) shapeshift_exclude: u32,
    pub(crate) visual_id: u32,
    pub(crate) icon_id: u32,
    pub(crate) active_icon_id: u32,
    pub(crate) category: u32,
    pub(crate) targets: u32,
    pub(crate) target_creature_type: u32,
    pub(crate) caster_aura_state: u32,
    pub(crate) target_aura_state: u32,
    pub(crate) requires_spell_focus: u32,
    pub(crate) casting_time_index: u32,
    pub(crate) recovery_time: u32,
    pub(crate) category_recovery_time: u32,
    pub(crate) start_recovery_time: u32,
    pub(crate) start_recovery_category: u32,
    pub(crate) interrupt_flags: u32,
    pub(crate) aura_interrupt_flags: u32,
    pub(crate) channel_interrupt_flags: u32,
    pub(crate) prevention_type: u32,
    pub(crate) max_affected_targets: u32,
    pub(crate) speed: f32,
    pub(crate) proc_flags: u32,
    pub(crate) proc_chance: u32,
    pub(crate) proc_charges: u32,
    pub(crate) max_level: u32,
    pub(crate) spell_level: u32,
    pub(crate) duration: u32,
    pub(crate) power_type: u32,
    pub(crate) mana_cost: u32,
    pub(crate) base_level: u32,
    pub(crate) cost_per_level: u32,
    pub(crate) cost_percentage: u32,
    pub(crate) cost_per_second_per_level: u32,
    pub(crate) mana_per_second: u32,
    pub(crate) range: u32,
    pub(crate) stack_amount: u32,
    pub(crate) totem: [u32; 2],
    pub(crate) reagent: [i32; 8],
    pub(crate) reagent_count: [u32; 8],
    pub(crate) equipment: [u32; 3],
    pub(crate) effect: [i32; 3],
    pub(crate) effect_die_sides: [i32; 3],
    pub(crate) effect_base_dice: [u32; 3],
    pub(crate) effect_dice_per_level: [f32; 3],
    pub(crate) effect_real_points_per_level: [f32; 3],
    pub(crate) effect_base_points: [i32; 3],
    pub(crate) effect_mechanic: [u32; 3],
    pub(crate) implicit_target_a: [i32; 3],
    pub(crate) implicit_target_b: [i32; 3],
    pub(crate) effect_radius: [u32; 3],
    pub(crate) effect_aura: [u32; 3],
    pub(crate) effect_amplitude: [u32; 3],
    pub(crate) effect_multiple_values: [f32; 3],
    pub(crate) effect_chain_target: [u32; 3],
    pub(crate) effect_item_type: [u64; 3],
    pub(crate) effect_misc_value: [u32; 3],
    pub(crate) effect_trigger_spell: [u32; 3],
    pub(crate) effect_points_per_combo: [f32; 3],
    pub(crate) name: String,
    pub(crate) family_name: u32,
    pub(crate) family_flags: u64,
    pub(crate) custom_flags: u32,
    pub(crate) min_target_level: u32,
    pub(crate) max_target_level: u32,
    pub(crate) single_target_key: u64,
    pub(crate) bonus_coefficient: Option<[f32; 3]>,
    pub(crate) npc_guardian_entry: Option<u32>,
    pub(crate) follow_up_spell: Option<u32>,
    pub(crate) data_script: Option<lyracore_importer::spell_overrides::DataScript>,
}

pub(crate) fn read_spells(bytes: &[u8]) -> Result<Vec<Spell>> {
    if bytes.len() < 20 || &bytes[..4] != b"WDBC" {
        bail!("Spell.dbc has no WDBC header");
    }
    let header = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    let (count, fields, size, strings) = (header(4), header(8), header(12), header(16));
    if count == 0 {
        bail!("Spell.dbc contains no rows");
    }
    if fields != 173 || size != 692 {
        bail!("Spell.dbc requires the build 5875 layout: 173 fields, 692 bytes per row");
    }
    let records_end = count.checked_mul(size).and_then(|n| n.checked_add(20));
    if records_end.and_then(|n| n.checked_add(strings)) != Some(bytes.len()) {
        bail!("Spell.dbc record and string lengths do not match its header");
    }
    let records_end = records_end.unwrap();
    let strings = &bytes[records_end..];
    let mut ids = BTreeSet::new();
    bytes[20..records_end]
        .chunks_exact(size)
        .map(|row| {
            let column =
                |at: usize| u32::from_le_bytes(row[at * 4..at * 4 + 4].try_into().unwrap());
            let array = |at: usize| std::array::from_fn(|i| column(at + i));
            let id = column(0);
            if !ids.insert(id) {
                bail!("duplicate Spell.dbc row {id}");
            }
            let name = strings.get(column(120) as usize..).with_context(|| {
                format!("Spell.dbc row {id} name offset exceeds the string block")
            })?;
            let end = name
                .iter()
                .position(|&b| b == 0)
                .with_context(|| format!("Spell.dbc row {id} name has no terminator"))?;
            let name = std::str::from_utf8(&name[..end])
                .with_context(|| format!("Spell.dbc row {id} name is not UTF-8"))?;
            let spell = Spell {
                custom_flags: 0,
                min_target_level: 0,
                max_target_level: column(159),
                single_target_key: 0,
                bonus_coefficient: None,
                npc_guardian_entry: None,
                follow_up_spell: None,
                data_script: None,
                id: column(0),
                school: column(1),
                dispel_type: column(4),
                mechanic: column(5),
                attributes: column(6),
                attributes_ex1: column(7),
                attributes_ex2: column(8),
                attributes_ex3: column(9),
                attributes_ex4: column(10),
                damage_class: column(164),
                shapeshift_mask: column(11),
                shapeshift_exclude: column(12),
                visual_id: column(115),
                icon_id: column(117),
                active_icon_id: column(118),
                category: column(2),
                targets: column(13),
                target_creature_type: column(14),
                caster_aura_state: column(16),
                target_aura_state: column(17),
                requires_spell_focus: column(15),
                casting_time_index: column(18),
                recovery_time: column(19),
                category_recovery_time: column(20),
                start_recovery_time: column(158),
                start_recovery_category: column(157),
                interrupt_flags: column(21),
                aura_interrupt_flags: column(22),
                channel_interrupt_flags: column(23),
                prevention_type: column(165),
                max_affected_targets: column(163),
                speed: f32::from_bits(column(37)),
                proc_flags: column(24),
                proc_chance: column(25),
                proc_charges: column(26),
                max_level: column(27),
                spell_level: column(29),
                duration: column(30),
                power_type: column(31),
                mana_cost: column(32),
                base_level: column(28),
                cost_per_level: column(33),
                cost_percentage: column(156),
                cost_per_second_per_level: column(35),
                mana_per_second: column(34),
                range: column(36),
                stack_amount: column(39),
                totem: [column(40), column(41)],
                reagent: std::array::from_fn(|i| column(42 + i) as i32),
                reagent_count: std::array::from_fn(|i| column(50 + i)),
                equipment: array(58),
                effect: array(61).map(|n| n as i32),
                effect_die_sides: array(64).map(|n| n as i32),
                effect_base_dice: array(67),
                effect_dice_per_level: array(70).map(f32::from_bits),
                effect_real_points_per_level: array(73).map(f32::from_bits),
                effect_base_points: array(76).map(|n| n as i32),
                effect_mechanic: array(79),
                implicit_target_a: array(82).map(|n| n as i32),
                implicit_target_b: array(85).map(|n| n as i32),
                effect_radius: array(88),
                effect_aura: array(91),
                effect_amplitude: array(94),
                effect_multiple_values: array(97).map(f32::from_bits),
                effect_chain_target: array(100),
                effect_item_type: array(103).map(u64::from),
                effect_misc_value: array(106),
                effect_trigger_spell: array(109),
                effect_points_per_combo: array(112).map(f32::from_bits),
                name: name.to_owned(),
                family_name: column(160),
                family_flags: u64::from(column(161)) | (u64::from(column(162)) << 32),
            };
            if !spell.speed.is_finite() {
                bail!("Spell.dbc row {id} has a non-finite speed");
            }
            if spell
                .effect_dice_per_level
                .iter()
                .chain(&spell.effect_real_points_per_level)
                .chain(&spell.effect_multiple_values)
                .chain(&spell.effect_points_per_combo)
                .any(|n| !n.is_finite())
            {
                bail!("Spell.dbc row {id} contains a non-finite effect magnitude");
            }
            Ok(spell)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_spell() -> Vec<u8> {
        let mut bytes = b"WDBC".to_vec();
        for n in [1u32, 173, 692, 1] {
            bytes.extend_from_slice(&n.to_le_bytes());
        }
        bytes.resize(713, 0);
        bytes
    }

    #[test]
    fn both_spell_tools_precede_the_first_consumable_reagent() {
        let mut bytes = empty_spell();
        for (column, value) in [(40, 5060_u32), (41, 5956), (42, 123)] {
            let at = 20 + column * 4;
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        let spell = read_spells(&bytes).unwrap().remove(0);
        assert_eq!(spell.totem, [5060, 5956]);
        assert_eq!(spell.reagent[0], 123);
    }

    #[test]
    fn spell_roll_metadata_keeps_the_build_5875_columns() {
        let mut bytes = empty_spell();
        for (column, value) in [(9, 0x0004_0000_u32), (10, 1), (164, 1)] {
            let at = 20 + column * 4;
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        let spell = read_spells(&bytes).unwrap().remove(0);
        assert_eq!(spell.attributes_ex3, 0x0004_0000);
        assert_eq!(spell.attributes_ex4, 1);
        assert_eq!(spell.damage_class, 1);
    }

    #[test]
    fn malformed_layout_strings_and_magnitudes_return_errors() {
        let refusal = |bytes: &[u8]| read_spells(bytes).unwrap_err().to_string();
        for bytes in [vec![], vec![0; 20]] {
            assert_eq!(refusal(&bytes), "Spell.dbc has no WDBC header");
        }
        let layout = "Spell.dbc requires the build 5875 layout: 173 fields, 692 bytes per row";
        let lengths = "Spell.dbc record and string lengths do not match its header";
        for (at, value, reason) in [
            (4, u32::MAX, lengths),
            (8, 172, layout),
            (12, 688, layout),
            (16, 2, lengths),
            (
                20 + 120 * 4,
                2,
                "Spell.dbc row 0 name offset exceeds the string block",
            ),
            (
                20 + 73 * 4,
                f32::NAN.to_bits(),
                "Spell.dbc row 0 contains a non-finite effect magnitude",
            ),
        ] {
            let mut bytes = empty_spell();
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
            assert_eq!(refusal(&bytes), reason, "byte {at}");
        }
        let mut bytes = empty_spell();
        bytes[4..8].copy_from_slice(&0u32.to_le_bytes());
        bytes.truncate(21);
        assert!(read_spells(&bytes)
            .unwrap_err()
            .to_string()
            .contains("no rows"));
        let mut bytes = empty_spell();
        bytes[712] = b'x';
        assert_eq!(refusal(&bytes), "Spell.dbc row 0 name has no terminator");
        bytes[16..20].copy_from_slice(&2u32.to_le_bytes());
        bytes[712] = 0xff;
        bytes.push(0);
        assert_eq!(refusal(&bytes), "Spell.dbc row 0 name is not UTF-8");
    }

    #[test]
    fn duplicate_spell_ids_return_an_error() {
        let mut bytes = empty_spell();
        bytes[4..8].copy_from_slice(&2u32.to_le_bytes());
        bytes.resize(20 + 2 * 692 + 1, 0);
        assert!(read_spells(&bytes)
            .unwrap_err()
            .to_string()
            .contains("duplicate"));
    }
}
