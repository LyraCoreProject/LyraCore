mod mods;
mod scripts;

#[cfg(test)]
pub(crate) use mods::create_mod_tables;
pub(crate) use mods::SpellMods;

use anyhow::{ensure, Result};

use crate::dump::TableRows;
use crate::spell_dbc::Spell;
use crate::world_source::Row;

fn array<T: std::str::FromStr + Copy + Default, const N: usize>(
    row: &Row,
    prefix: &str,
) -> Result<[T; N]> {
    let mut values = [T::default(); N];
    for (index, value) in values.iter_mut().enumerate() {
        *value = row.number(&format!("{prefix}{}", index + 1))?;
    }
    Ok(values)
}

fn word(row: &Row, column: &str) -> Result<u32> {
    let value: i64 = row.number(column)?;
    ensure!(
        (i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&value),
        "spell_template.{column}: value exceeds 32 bits"
    );
    Ok(value as u32)
}

fn source_spell(row: &Row, script_name: &str) -> Result<Spell> {
    let family: u8 = row.number("spellFamilyName")?;
    let icon: u32 = row.number("spellIconId")?;
    let family_flags: u64 = row.number("spellFamilyFlags")?;
    let category = if family == 3
        && family_flags & 0x12000000 == 0
        && row.number::<u32>("effectApplyAuraName1")? == 5
        && row.number::<u32>("preventionType")? == 1
    {
        2
    } else if family == 10
        && family_flags & (0x0a000200 | 0x10000100) == 0
        && ((family_flags & 0x20180400 != 0 && row.number::<u32>("baseLevel")? != 0)
            || (icon == 561 && row.number::<u32>("spellVisual1")? == 5652))
    {
        1
    } else {
        0
    };

    let spell = Spell {
        npc_guardian_entry: guardian_entry(row)?,
        follow_up_spell: lyracore_importer::spell_overrides::script_follow_up(script_name),
        data_script: lyracore_importer::spell_overrides::data_script(script_name),
        icon_id: icon,
        active_icon_id: row.number("activeIconId")?,
        single_target_key: lyracore_shared::spell_custom::single_target_key(family, icon, category),
        custom_flags: row.number("customFlags")?,
        min_target_level: row.number("minTargetLevel")?,
        max_target_level: row.number("maxTargetLevel")?,
        bonus_coefficient: Some(array(row, "effectBonusCoefficient")?),
        id: row.number("entry")?,
        school: row.number("school")?,
        dispel_type: row.number("dispel")?,
        mechanic: row.number("mechanic")?,
        attributes: row.number("attributes")?,
        attributes_ex1: row.number("attributesEx")?,
        attributes_ex2: row.number("attributesEx2")?,
        attributes_ex3: row.number("attributesEx3")?,
        attributes_ex4: row.number("attributesEx4")?,
        damage_class: row.number("dmgClass")?,
        shapeshift_mask: row.number("stances")?,
        shapeshift_exclude: row.number("stancesNot")?,
        visual_id: row.number("spellVisual1")?,
        category: row.number("category")?,
        targets: row.number("targets")?,
        target_creature_type: row.number("targetCreatureType")?,
        caster_aura_state: row.number("casterAuraState")?,
        target_aura_state: row.number("targetAuraState")?,
        requires_spell_focus: row.number("requiresSpellFocus")?,
        casting_time_index: row.number("castingTimeIndex")?,
        recovery_time: row.number("recoveryTime")?,
        category_recovery_time: row.number("categoryRecoveryTime")?,
        start_recovery_time: row.number("startRecoveryTime")?,
        start_recovery_category: row.number("startRecoveryCategory")?,
        interrupt_flags: row.number("interruptFlags")?,
        aura_interrupt_flags: row.number("auraInterruptFlags")?,
        channel_interrupt_flags: row.number("channelInterruptFlags")?,
        prevention_type: row.number("preventionType")?,
        max_affected_targets: row.number("maxAffectedTargets")?,
        speed: row.number("speed")?,
        proc_flags: row.number("procFlags")?,
        proc_chance: row.number("procChance")?,
        proc_charges: row.number("procCharges")?,
        max_level: row.number("maxLevel")?,
        spell_level: row.number("spellLevel")?,
        duration: row.number("durationIndex")?,
        power_type: word(row, "powerType")?,
        mana_cost: row.number("manaCost")?,
        base_level: row.number("baseLevel")?,
        cost_per_level: row.number("manCostPerLevel")?,
        cost_percentage: row.number("manaCostPercentage")?,
        cost_per_second_per_level: row.number("manaPerSecondPerLevel")?,
        mana_per_second: row.number("manaPerSecond")?,
        range: row.number("rangeIndex")?,
        stack_amount: row.number("stackAmount")?,
        totem: array(row, "totem")?,
        reagent: array(row, "reagent")?,
        reagent_count: array(row, "reagentCount")?,
        equipment: [
            word(row, "equippedItemClass")?,
            word(row, "equippedItemSubClassMask")?,
            word(row, "equippedItemInventoryTypeMask")?,
        ],
        effect: array(row, "effect")?,
        effect_die_sides: array(row, "effectDieSides")?,
        effect_base_dice: array(row, "effectBaseDice")?,
        effect_dice_per_level: array(row, "effectDicePerLevel")?,
        effect_real_points_per_level: array(row, "effectRealPointsPerLevel")?,
        effect_base_points: array(row, "effectBasePoints")?,
        effect_mechanic: array(row, "effectMechanic")?,
        implicit_target_a: array(row, "effectImplicitTargetA")?,
        implicit_target_b: array(row, "effectImplicitTargetB")?,
        effect_radius: array(row, "effectRadiusIndex")?,
        effect_aura: array(row, "effectApplyAuraName")?,
        effect_amplitude: array(row, "effectAmplitude")?,
        effect_multiple_values: array(row, "effectMultipleValue")?,
        effect_chain_target: array(row, "effectChainTarget")?,
        effect_item_type: array(row, "effectItemType")?,
        effect_misc_value: array::<i32, 3>(row, "effectMiscValue")?.map(|n| n as u32),
        effect_trigger_spell: array(row, "effectTriggerSpell")?,
        effect_points_per_combo: array(row, "effectPointsPerComboPoint")?,
        name: row.text("name")?.into(),
        family_name: u32::from(family),
        family_flags,
    };
    ensure!(
        spell
            .effect_dice_per_level
            .iter()
            .chain(&spell.effect_real_points_per_level)
            .chain(&spell.effect_multiple_values)
            .chain(&spell.effect_points_per_combo)
            .chain(spell.bonus_coefficient.iter().flatten())
            .all(|v| v.is_finite()),
        "spell {}: non-finite effect magnitude",
        spell.id
    );
    ensure!(
        spell.speed.is_finite(),
        "spell {}: non-finite speed",
        spell.id
    );
    for (index, value) in spell.effect_item_type.iter().enumerate() {
        ensure!(
            spell.effect[index] != 24 || *value <= i32::MAX as u64,
            "spell {} effect {index}: item entry exceeds the Module's signed item parameter",
            spell.id
        );
    }
    Ok(spell)
}

pub(crate) const GUARDIAN_COLUMNS: &[&str] = &[
    "entry",
    "script_name",
    "effect1",
    "effect2",
    "effect3",
    "effectImplicitTargetA1",
    "effectImplicitTargetB1",
    "effectRadiusIndex1",
    "effectMiscValue1",
    "effectMultipleValue1",
    "effectBasePoints1",
    "effectBaseDice1",
    "effectDieSides1",
    "effectDicePerLevel1",
    "effectRealPointsPerLevel1",
    "effectPointsPerComboPoint1",
];

pub(crate) fn npc_guardian_entry(row: &Row) -> Result<Option<u32>> {
    if row.number::<u32>("entry")? != 5200 {
        return Ok(None);
    }
    guardian_entry(row)
}

// Target dummies use a destination and one fixed guardian. EventAI's dependency
// walker still asks only for the NPC summon, which targets the caster's location.
pub(crate) fn dummy_entry(spell: u32) -> Option<u32> {
    Some(match spell {
        4071 => 2673,
        4072 => 2674,
        19805 => 12426,
        27661 => 16111,
        _ => return None,
    })
}

fn guardian_entry(row: &Row) -> Result<Option<u32>> {
    let spell = row.number::<u32>("entry")?;
    let companion = lyracore_shared::spell::companion_entry(spell);
    let (target, script) = if let Some(entry) = dummy_entry(spell) {
        if row.number::<u32>("effectMiscValue1")? != entry
            || row.number::<u32>("targets")? != 64
            || row.number::<u32>("category")? != 0
            || row.number::<u32>("durationIndex")? != 21
            || row.number::<i32>("effectBasePoints1")? != 0
        {
            return Ok(None);
        }
        (
            0,
            if spell == 27661 {
                ""
            } else {
                "spell_target_dummy"
            },
        )
    } else if let Some(expected) = companion {
        if row.number::<u32>("effectMiscValue1")? != expected
            || row.number::<u32>("targets")? != (if matches!(spell, 4100 | 21688) { 64 } else { 0 })
            || row.number::<u32>("category")? != (if spell == 13049 { 23 } else { 0 })
            || row.number::<i32>("effectBasePoints1")? != 0
            || row.number::<f32>("effectMultipleValue1")?
                != (match spell {
                    14642 => 100_000_000.0,
                    4052 | 4074 | 8209 => 1000.0,
                    13049 => 99999.0,
                    _ => 0.0,
                })
        {
            return Ok(None);
        }
        (
            match spell {
                16502 => 47,
                4100 | 21688 => 0,
                4052 | 4074 | 10837 | 11802 | 13258 | 19802 | 19804 | 27602 => 18,
                _ => 32,
            },
            "",
        )
    } else if spell == 5200 {
        (32, "")
    } else {
        return Ok(None);
    };
    let entry = row.number::<u32>("effectMiscValue1")?;
    Ok((row.text("script_name")? == script
        && (row.number::<u32>("effect1")? == 42
            || (script == "spell_target_dummy" && row.number::<u32>("effect1")? == 41))
        && row.number::<u32>("effect2")? == 0
        && row.number::<u32>("effect3")? == 0
        && row.number::<u32>("effectImplicitTargetA1")? == target
        && row.number::<u32>("effectImplicitTargetB1")? == 0
        && row.number::<u32>("effectRadiusIndex1")?
            == (match spell {
                16602 => 15,
                14642 => 8,
                _ => 0,
            })
        && (companion.is_some() || row.number::<f32>("effectMultipleValue1")? > 0.0)
        && (0..16).contains(&row.number::<i32>("effectBasePoints1")?)
        && row.number::<u32>("effectBaseDice1")? == 1
        && row.number::<u32>("effectDieSides1")? == 1
        && row.number::<f32>("effectDicePerLevel1")? == 0.0
        && row.number::<f32>("effectRealPointsPerLevel1")? == 0.0
        && row.number::<f32>("effectPointsPerComboPoint1")? == 0.0
        && (1..=i32::MAX as u32).contains(&entry)
        && !crate::eventai::fixture_id(entry))
    .then_some(entry))
}

pub(crate) fn read(source: &impl TableRows) -> Result<(Vec<Spell>, serde_json::Value)> {
    let mut scripts = Vec::new();
    let mut spells = Vec::new();
    let mut guardian_shapes = Vec::new();
    let columns = [
        "spellIconId",
        "activeIconId",
        "baseLevel",
        "spellVisual1",
        "preventionType",
        "customFlags",
        "minTargetLevel",
        "maxTargetLevel",
        "effectBonusCoefficient1",
        "effectBonusCoefficient2",
        "effectBonusCoefficient3",
        "attributes",
        "attributesEx",
        "attributesEx2",
        "attributesEx3",
        "attributesEx4",
        "dmgClass",
        "interruptFlags",
        "auraInterruptFlags",
        "channelInterruptFlags",
        "maxAffectedTargets",
        "castingTimeIndex",
        "categoryRecoveryTime",
        "category",
        "dispel",
        "durationIndex",
        "effect1",
        "effect2",
        "effect3",
        "effectAmplitude1",
        "effectAmplitude2",
        "effectAmplitude3",
        "effectApplyAuraName1",
        "effectApplyAuraName2",
        "effectApplyAuraName3",
        "effectBaseDice1",
        "effectBaseDice2",
        "effectBaseDice3",
        "effectBasePoints1",
        "effectBasePoints2",
        "effectBasePoints3",
        "effectChainTarget1",
        "effectChainTarget2",
        "effectChainTarget3",
        "effectDicePerLevel1",
        "effectDicePerLevel2",
        "effectDicePerLevel3",
        "effectDieSides1",
        "effectDieSides2",
        "effectDieSides3",
        "effectImplicitTargetA1",
        "effectImplicitTargetA2",
        "effectImplicitTargetA3",
        "effectImplicitTargetB1",
        "effectImplicitTargetB2",
        "effectImplicitTargetB3",
        "effectItemType1",
        "effectItemType2",
        "effectItemType3",
        "effectMechanic1",
        "effectMechanic2",
        "effectMechanic3",
        "effectMiscValue1",
        "effectMiscValue2",
        "effectMiscValue3",
        "effectMultipleValue1",
        "effectMultipleValue2",
        "effectMultipleValue3",
        "effectPointsPerComboPoint1",
        "effectPointsPerComboPoint2",
        "effectPointsPerComboPoint3",
        "effectRadiusIndex1",
        "effectRadiusIndex2",
        "effectRadiusIndex3",
        "effectRealPointsPerLevel1",
        "effectRealPointsPerLevel2",
        "effectRealPointsPerLevel3",
        "effectTriggerSpell1",
        "effectTriggerSpell2",
        "effectTriggerSpell3",
        "entry",
        "equippedItemClass",
        "equippedItemInventoryTypeMask",
        "equippedItemSubClassMask",
        "manCostPerLevel",
        "manaCost",
        "manaCostPercentage",
        "manaPerSecond",
        "manaPerSecondPerLevel",
        "maxLevel",
        "mechanic",
        "name",
        "powerType",
        "procChance",
        "procCharges",
        "procFlags",
        "rangeIndex",
        "reagent1",
        "reagent2",
        "reagent3",
        "reagent4",
        "reagent5",
        "reagent6",
        "reagent7",
        "reagent8",
        "reagentCount1",
        "reagentCount2",
        "reagentCount3",
        "reagentCount4",
        "reagentCount5",
        "reagentCount6",
        "reagentCount7",
        "reagentCount8",
        "recoveryTime",
        "requiresSpellFocus",
        "school",
        "script_name",
        "speed",
        "spellFamilyFlags",
        "spellFamilyName",
        "spellLevel",
        "stackAmount",
        "stances",
        "stancesNot",
        "startRecoveryCategory",
        "startRecoveryTime",
        "targets",
        "targetCreatureType",
        "casterAuraState",
        "targetAuraState",
        "totem1",
        "totem2",
    ];
    let templates = source.columns("spell_template", &columns)?;
    for row in templates.iter() {
        let script_name = row.optional_text("script_name")?.unwrap_or_default();
        let spell = source_spell(row, script_name)?;
        if (spell.id == 5200
            || lyracore_shared::spell::companion_entry(spell.id).is_some()
            || dummy_entry(spell.id).is_some())
            && spell.npc_guardian_entry.is_none()
        {
            guardian_shapes.push(spell.id);
        }
        ensure!(
            spell.custom_flags & !lyracore_shared::spell_custom::KNOWN == 0,
            "spell {}: unknown customFlags bits",
            spell.id
        );
        if spell.follow_up_spell.is_none()
            && spell.data_script.is_none()
            && !script_name.is_empty()
            && spell.npc_guardian_entry.is_none()
            && !scripts::handled_by_id(script_name, spell.id)
            && !(script_name == "spell_rogue_vanish"
                && matches!(spell.id, 1856 | 1857 | 27617)
                && spell.effect[1] == 64
                && spell.effect_trigger_spell[1] == 18461)
            && !lyracore_importer::spell_overrides::is_friend_or_foe_script(script_name)
        {
            scripts.push(spell.id);
        }
        spells.push(spell);
    }
    let manifest = serde_json::json!({"format_version":1,"source":"vmangos","family":"spell","patch":crate::source_selection::PATCH,"client_build":crate::source_selection::CLIENT_BUILD,"findings":[
        {"code":"spells.script","classification":"unsupported","occurrences":scripts.len(),"source_ids":scripts},
        {"code":"spells.npc-guardian-shape","classification":"unsupported","occurrences":guardian_shapes.len(),"source_ids":guardian_shapes}
    ]});
    Ok((spells, manifest))
}

#[cfg(test)]
pub(crate) fn fixture() -> crate::world_source::WorldSource {
    let connection = rusqlite::Connection::open_in_memory().unwrap();
    create_mod_tables(&connection);
    let mut columns = "customFlags minTargetLevel maxTargetLevel spellIconId activeIconId baseLevel spellVisual1 preventionType school dispel mechanic attributes attributesEx attributesEx2 attributesEx3 attributesEx4 dmgClass stances stancesNot category targets targetCreatureType casterAuraState targetAuraState requiresSpellFocus castingTimeIndex recoveryTime categoryRecoveryTime startRecoveryCategory startRecoveryTime interruptFlags auraInterruptFlags channelInterruptFlags maxAffectedTargets speed procFlags procChance procCharges maxLevel spellLevel durationIndex powerType manaCost manCostPerLevel manaCostPercentage manaPerSecond manaPerSecondPerLevel rangeIndex stackAmount totem1 totem2 equippedItemClass equippedItemSubClassMask equippedItemInventoryTypeMask spellFamilyName spellFamilyFlags".split_whitespace().map(str::to_owned).collect::<Vec<_>>();
    for prefix in [
        "effectBonusCoefficient",
        "effect",
        "effectDieSides",
        "effectBaseDice",
        "effectDicePerLevel",
        "effectRealPointsPerLevel",
        "effectBasePoints",
        "effectMechanic",
        "effectImplicitTargetA",
        "effectImplicitTargetB",
        "effectRadiusIndex",
        "effectApplyAuraName",
        "effectAmplitude",
        "effectMultipleValue",
        "effectChainTarget",
        "effectItemType",
        "effectMiscValue",
        "effectTriggerSpell",
        "effectPointsPerComboPoint",
    ] {
        for n in 1..=3 {
            columns.push(format!("{prefix}{n}"));
        }
    }
    for n in 1..=8 {
        columns.push(format!("reagent{n}"));
        columns.push(format!("reagentCount{n}"));
    }
    let declarations = columns
        .iter()
        .map(|c| format!("{c} NUMERIC NOT NULL DEFAULT 0"))
        .collect::<Vec<_>>()
        .join(",");
    connection.execute_batch(&format!("CREATE TABLE spell_template (entry INTEGER,build INTEGER,name TEXT,script_name TEXT DEFAULT '',{declarations},PRIMARY KEY(entry,build));
        INSERT INTO spell_template (entry,build,name,effect1,effectBasePoints1) VALUES (10,4222,'Old',2,1),(10,5875,'Selected',2,19),(10,6000,'Future',2,99);
        UPDATE spell_template SET school=4,spellLevel=7,baseLevel=3,manCostPerLevel=4,manaCostPercentage=12,manaPerSecond=5,manaPerSecondPerLevel=2,castingTimeIndex=1,rangeIndex=1,durationIndex=1,effectDieSides1=1,effectRealPointsPerLevel1=1.25,totem1=5060,totem2=5956,reagent1=123,reagentCount1=2,powerType=-2,script_name='fixture_script',effect2=6,effectApplyAuraName2=107,effectItemType2=4294967297 WHERE build=5875;")).unwrap();
    crate::world_source::WorldSource::fixture(connection)
}

#[cfg(test)]
pub(crate) fn guardian_fixture() -> crate::world_source::WorldSource {
    let source = fixture();
    let connection = source.fixture_connection();
    connection.execute_batch("INSERT INTO spell_template (entry,build,name,effect1,effectMiscValue1,effectImplicitTargetA1,effectMultipleValue1,effectBasePoints1,effectBaseDice1,effectDieSides1,castingTimeIndex,rangeIndex,durationIndex) VALUES (5200,4222,'Guardian fixture',42,636,32,1000,1,1,1,1,1,1)").unwrap();
    source
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spell_mods_precede_target_keys_and_preserve_unset_fields() {
        let source = fixture();
        source
            .fixture_connection()
            .execute_batch(
                "
            UPDATE spell_template SET manaCost=50, customFlags=4, spellFamilyFlags=1024;
            INSERT INTO spell_mod (Id, SpellFamilyName, SpellIconID, manaCost, EquippedItemClass)
                VALUES (10,10,561,0,-2),(11,3,1,10,2);
            INSERT INTO spell_effect_mod (Id, EffectIndex, Effect) VALUES (11,0,10);
        ",
            )
            .unwrap();
        let (spells, _) = read(&source).unwrap();
        assert_eq!(spells.len(), 1);
        let spell = &spells[0];
        assert_eq!(spell.name, "Selected");
        assert_eq!(spell.mana_cost, 0);
        assert_eq!(spell.custom_flags, 4);
        assert_eq!(spell.family_flags, 1024);
        assert_eq!(spell.equipment[0], (-2_i32) as u32);
        assert_eq!(
            spell.single_target_key,
            lyracore_shared::spell_custom::single_target_key(10, 561, 1)
        );
    }

    #[test]
    fn spell_mod_creates_missing_templates_before_effects_and_proc_catalogue() {
        let source = fixture();
        source
            .fixture_connection()
            .execute_batch(
                "
            INSERT INTO spell_mod (Id,procChance) VALUES (2,50),(5,-1),(11,100);
            INSERT INTO spell_effect_mod (Id,EffectIndex,Effect,EffectApplyAuraName,EffectMiscValue)
                VALUES (2,0,10,0,0),(2,1,6,42,0),(3,0,6,42,0),(11,0,6,42,0);
        ",
            )
            .unwrap();
        let (spells, _) = read(&source).unwrap();
        assert_eq!(spells.len(), 3);
        let custom = spells.iter().find(|s| s.id == 2).unwrap();
        assert_eq!(custom.name, "CustomSpell");
        assert_eq!(custom.range, 1);
        assert_eq!(custom.equipment, [u32::MAX, 0, 0]);
        assert_eq!(custom.proc_chance, 50);
        assert_eq!(custom.effect, [10, 6, 0]);
        assert_eq!(spells.iter().find(|s| s.id == 5).unwrap().effect, [0; 3]);
        let catalogue = crate::spell::source_catalogue(&source).unwrap();
        assert_eq!(catalogue.ids, [2, 5, 10].into_iter().collect());
        assert_eq!(catalogue.proc_effects[&2], [1]);
    }

    #[test]
    fn effect_mods_use_zero_based_slots_and_feed_the_proc_catalogue() {
        let source = fixture();
        source.fixture_connection().execute_batch("
            INSERT INTO spell_mod (Id, SpellFamilyFlags, Custom) VALUES (10,17179869184,1);
            INSERT INTO spell_effect_mod (Id,EffectIndex,Effect,EffectApplyAuraName,EffectBasePoints,
                EffectMiscValue,EffectItemType,EffectMultipleValue,EffectRealPointsPerLevel)
                VALUES (10,0,0,0,-1,-1,-1,-1,0),(10,2,6,42,-100,-2,4294967297,0.5,-1),
                       (10,3,10,0,1,1,0,1,1);
        ").unwrap();
        let (spells, _) = read(&source).unwrap();
        let spell = &spells[0];
        assert_eq!(spell.family_flags, 1_u64 << 34);
        assert_eq!(spell.custom_flags, 1);
        assert_eq!(spell.effect, [0, 6, 6]);
        assert_eq!(spell.effect_base_points, [19, 0, -100]);
        assert_eq!(spell.effect_real_points_per_level[0], 0.0);
        assert_eq!(spell.effect_misc_value[2], (-2_i32) as u32);
        assert_eq!(
            spell.effect_item_type,
            [0_u64, 4_294_967_297, 4_294_967_297]
        );
        assert_eq!(spell.effect_multiple_values[2], 0.5);
        assert_eq!(
            crate::spell::source_catalogue(&source)
                .unwrap()
                .proc_effects[&10],
            [2]
        );
    }

    #[test]
    fn holy_light_and_seal_of_command_use_the_world_mods() {
        let source = fixture();
        source.fixture_connection().execute_batch("
            DELETE FROM spell_template;
            INSERT INTO spell_template (entry,build,name,effect1,speed) VALUES
                (635,4222,'Holy Light',77,0),(1543,5302,'Flare',27,5),(20424,5875,'Seal of Command',31,0);
            INSERT INTO spell_effect_mod (Id,EffectIndex,Effect,EffectMiscValue) VALUES (635,0,10,0);
            INSERT INTO spell_mod (Id,SpellFamilyName) VALUES (20424,10);
        ").unwrap();
        let (spells, _) = read(&source).unwrap();
        let spell = |id| spells.iter().find(|s| s.id == id).unwrap();
        assert_eq!(spell(635).effect[0], 10);
        assert_eq!(spell(1543).speed, 0.0);
        assert_eq!(spell(20424).family_name, 10);
        assert_eq!(spell(20424).speed, 10.0);
    }

    #[test]
    fn a_bubble_script_names_forbearance_as_its_follow_up_and_is_no_script_finding() {
        let source = fixture();
        source
            .fixture_connection()
            .execute_batch("UPDATE spell_template SET script_name='spell_paladin_bubble'")
            .unwrap();
        let (spells, manifest) = read(&source).unwrap();
        assert_eq!(spells[0].follow_up_spell, Some(25771));
        assert_eq!(
            manifest["findings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|finding| finding["code"] == "spells.script")
                .unwrap()["source_ids"],
            serde_json::json!([])
        );
    }

    #[test]
    fn vanish_is_supported_only_with_its_second_purge_trigger() {
        for (trigger, expected) in [(18461, vec![]), (11327, vec![1856])] {
            let source = fixture();
            source
                .fixture_connection()
                .execute_batch(&format!(
                    "UPDATE spell_template SET entry=1856, script_name='spell_rogue_vanish',
                 effect2=64, effectApplyAuraName2=0, effectTriggerSpell2={trigger}"
                ))
                .unwrap();
            let (_, manifest) = read(&source).unwrap();
            let scripts = manifest["findings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|finding| finding["code"] == "spells.script")
                .unwrap();
            assert_eq!(scripts["source_ids"], serde_json::json!(expected));
        }
    }

    #[test]
    fn the_holy_shock_script_is_no_script_finding_and_another_script_on_its_spell_is() {
        let finding = |script: &str| {
            let source = fixture();
            source
                .fixture_connection()
                .execute_batch(&format!(
                    "UPDATE spell_template SET entry=20473, script_name='{script}'"
                ))
                .unwrap();
            let (_, manifest) = read(&source).unwrap();
            manifest["findings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|finding| finding["code"] == "spells.script")
                .unwrap()["source_ids"]
                .clone()
        };
        assert_eq!(finding("spell_paladin_holy_shock"), serde_json::json!([]));
        assert_eq!(finding("spell_paladin_other"), serde_json::json!([20473]));
    }

    #[test]
    fn battle_chicken_uses_the_guardian_override_instead_of_the_base_totem() {
        let source = guardian_fixture();
        source.fixture_connection().execute_batch(
            "UPDATE spell_template SET entry=13166,effect1=74,effectMiscValue1=8836,
             effectImplicitTargetA1=18,effectMultipleValue1=0,effectBasePoints1=799 WHERE entry=5200;
             INSERT INTO spell_effect_mod (Id,EffectIndex,Effect,EffectImplicitTargetA,EffectBasePoints)
             VALUES (13166,0,42,32,0);"
        ).unwrap();
        let spells = read(&source).unwrap().0;
        let chicken = spells.iter().find(|s| s.id == 13166).unwrap();
        assert_eq!(chicken.npc_guardian_entry, Some(8836));
        assert_eq!(chicken.effect_base_points[0], 0);
    }

    #[test]
    fn item_guardians_require_the_matching_dummy_spell_script_and_destination() {
        for (id, entry, script) in [
            (4071, 2673, "spell_target_dummy"),
            (4072, 2674, "spell_target_dummy"),
            (19805, 12426, "spell_target_dummy"),
            (27661, 16111, ""),
        ] {
            let source = guardian_fixture();
            let db = source.fixture_connection();
            db.execute_batch(&format!(
                "UPDATE spell_template SET entry={id}, effectMiscValue1={entry},
                 effectImplicitTargetA1=0, targets=64, durationIndex=21, effectBasePoints1=0, script_name='{script}' WHERE entry=5200"
            )).unwrap();
            let summon = || {
                read(&source)
                    .unwrap()
                    .0
                    .into_iter()
                    .find(|s| s.id == id)
                    .unwrap()
                    .npc_guardian_entry
            };
            assert_eq!(summon(), Some(entry));
            if !script.is_empty() {
                db.execute_batch(&format!(
                    "UPDATE spell_template SET effect1=41 WHERE entry={id}"
                ))
                .unwrap();
                assert_eq!(summon(), Some(entry));
            }
            for change in [
                "targets=0",
                "targets=64,script_name='unknown'",
                "effectMiscValue1=636,script_name=''",
            ] {
                db.execute_batch(&format!(
                    "UPDATE spell_template SET {change} WHERE entry={id}"
                ))
                .unwrap();
                assert_eq!(summon(), None);
            }
        }
    }

    #[test]
    fn guardian_mapping_refuses_player_level_radius_and_script_variants() {
        for update in [
            "effectMultipleValue1=0",
            "effectRadiusIndex1=1",
            "script_name='fixture'",
            "effectImplicitTargetA1=6",
            "effect2=42",
            "effectBasePoints1=16",
            "effectRealPointsPerLevel1=1",
            "effectMiscValue1=5099001",
        ] {
            let source = guardian_fixture();
            let connection = source.fixture_connection();
            connection
                .execute_batch(&format!(
                    "UPDATE spell_template SET {update} WHERE entry=5200"
                ))
                .unwrap();
            let (spells, manifest) = read(&source).unwrap();
            assert!(
                spells
                    .iter()
                    .find(|spell| spell.id == 5200)
                    .unwrap()
                    .npc_guardian_entry
                    .is_none(),
                "{update}"
            );
            assert_eq!(
                manifest["findings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|finding| finding["code"] == "spells.npc-guardian-shape")
                    .unwrap()["source_ids"],
                serde_json::json!([5200])
            );
        }
    }

    #[test]
    fn seals_and_blessings_do_not_displace_judgements_on_another_target() {
        use lyracore_shared::spell_custom::single_target_conflicts;
        let source = fixture();
        let connection = source.fixture_connection();
        connection.execute_batch("UPDATE spell_template SET spellFamilyName=10, spellFamilyFlags=1024, baseLevel=1, spellIconId=10").unwrap();
        let judgement = read(&source).unwrap().0[0].single_target_key;
        for earlier_category in [0x0a000200u64, 0x10000100] {
            connection
                .execute_batch(&format!(
                    "UPDATE spell_template SET spellFamilyFlags={}, spellIconId=11",
                    earlier_category | 1024
                ))
                .unwrap();
            let key = read(&source).unwrap().0[0].single_target_key;
            assert!(!single_target_conflicts(judgement, key));
        }
        connection
            .execute_batch("UPDATE spell_template SET spellFamilyFlags=1024, spellIconId=12")
            .unwrap();
        assert!(single_target_conflicts(
            judgement,
            read(&source).unwrap().0[0].single_target_key
        ));
    }

    #[test]
    fn selected_named_spell_rows_keep_signed_values_and_wide_masks_and_report_scripts() {
        let (spells, manifest) = read(&fixture()).unwrap();
        assert_eq!(spells.len(), 1);
        let spell = &spells[0];
        assert_eq!(spell.name, "Selected");
        assert_eq!(spell.effect_base_points, [19, 0, 0]);
        assert_eq!(spell.power_type, u32::MAX - 1);
        assert_eq!(spell.base_level, 3);
        assert_eq!(spell.cost_per_level, 4);
        assert_eq!(spell.cost_percentage, 12);
        assert_eq!(spell.mana_per_second, 5);
        assert_eq!(spell.cost_per_second_per_level, 2);
        assert_eq!(spell.totem, [5060, 5956]);
        assert_eq!(spell.reagent[0], 123);
        assert_eq!(spell.effect_item_type[1], 4_294_967_297);
        assert_eq!(
            manifest["findings"][0]["source_ids"],
            serde_json::json!([10])
        );
        assert!(manifest["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|finding| finding["code"] != "spells.modifier-high-mask"));
    }

    #[test]
    fn spell_roll_fields_are_selected_from_the_source() {
        let source = fixture();
        let connection = source.fixture_connection();
        connection.execute_batch("UPDATE spell_template SET attributesEx2=536870912,attributesEx3=262144,attributesEx4=1,dmgClass=1 WHERE build=5875").unwrap();
        let (spells, _) = read(&source).unwrap();
        let spell = &spells[0];
        assert_eq!(spell.attributes_ex2, 0x2000_0000);
        assert_eq!(spell.attributes_ex3, 0x0004_0000);
        assert_eq!(spell.attributes_ex4, 1);
        assert_eq!(spell.damage_class, 1);
    }

    #[test]
    fn source_behavior_fields_are_checked_and_unknown_bits_are_refused() {
        let source = fixture();
        let connection = source.fixture_connection();
        connection.execute("UPDATE spell_template SET customFlags=1024,minTargetLevel=8,maxTargetLevel=70,effectBonusCoefficient1=0.5,effectBonusCoefficient2=-1,effectBonusCoefficient3=0 WHERE build=5875", []).unwrap();
        let (spells, _) = read(&source).unwrap();
        assert_eq!(spells[0].custom_flags, 1024);
        assert_eq!(spells[0].min_target_level, 8);
        assert_eq!(spells[0].max_target_level, 70);
        assert_eq!(spells[0].bonus_coefficient, Some([0.5, -1.0, 0.0]));
        connection
            .execute(
                "UPDATE spell_template SET customFlags=16384 WHERE build=5875",
                [],
            )
            .unwrap();
        assert!(read(&source)
            .unwrap_err()
            .to_string()
            .contains("unknown customFlags"));
        connection.execute("UPDATE spell_template SET customFlags=0,effectBonusCoefficient1=1e40 WHERE build=5875", []).unwrap();
        assert!(read(&source)
            .unwrap_err()
            .to_string()
            .contains("non-finite"));
    }

    #[test]
    fn drain_lifes_interrupt_fields_reach_the_source_spell() {
        let source = fixture();
        source
            .fixture_connection()
            .execute_batch(
                "UPDATE spell_template SET interruptFlags=15, channelInterruptFlags=31756, \
                 preventionType=1 WHERE build=5875",
            )
            .unwrap();
        let (spells, _) = read(&source).unwrap();
        assert_eq!(
            (
                spells[0].interrupt_flags,
                spells[0].channel_interrupt_flags,
                spells[0].prevention_type
            ),
            (0x0F, 0x7C0C, 1)
        );
    }

    #[test]
    fn a_spells_max_affected_targets_reaches_the_source_spell() {
        let source = fixture();
        source
            .fixture_connection()
            .execute_batch("UPDATE spell_template SET maxAffectedTargets=3 WHERE build=5875")
            .unwrap();
        let (spells, _) = read(&source).unwrap();
        assert_eq!(spells[0].max_affected_targets, 3);
    }

    #[test]
    fn a_spells_speed_reaches_the_source_spell() {
        let source = fixture();
        source
            .fixture_connection()
            .execute_batch("UPDATE spell_template SET speed=20.0 WHERE build=5875")
            .unwrap();
        let (spells, _) = read(&source).unwrap();
        assert_eq!(spells[0].speed, 20.0);
    }

    #[test]
    fn invalid_or_missing_source_fields_fail_with_the_column_name() {
        let source = fixture();
        let connection = source.fixture_connection();
        connection
            .execute(
                "UPDATE spell_template SET manaCost='bad' WHERE build=5875",
                [],
            )
            .unwrap();
        assert!(read(&source)
            .unwrap_err()
            .to_string()
            .contains("spell_template.manaCost"));
        connection
            .execute(
                "ALTER TABLE spell_template RENAME COLUMN manaCost TO missing",
                [],
            )
            .unwrap();
        assert!(read(&source)
            .unwrap_err()
            .to_string()
            .contains("spell_template.manaCost"));
    }
}
