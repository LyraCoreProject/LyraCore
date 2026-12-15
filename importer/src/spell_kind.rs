use lyracore_shared::packing::power_type;
use lyracore_shared::spell::taxonomy::*;
use wow_world_base::vanilla::AuraMod;

pub fn instant_effect_to_kind(effect_id: i32) -> u8 {
    match effect_id {
        // Effect 9 (HEALTH_LEECH) also heals its caster; its `p1` carries the multiple.
        2 | 9 | 31 => E_DAMAGE,
        1 => E_INSTAKILL,
        72 => E_ADD_FARSIGHT,
        73 => E_SUMMON_POSSESSED,
        17 | 58 | 121 => E_WEAPON_STRIKE,
        10 => E_HEAL,
        67 => E_HEAL_MAX_HEALTH,
        30 => E_ENERGIZE,
        38 => E_DISPEL,
        64 => E_TRIGGER,
        63 => E_THREAT,
        114 => E_TAUNT,
        22 => E_PARRY,
        23 => E_BLOCK,
        24 => E_CREATE_ITEM,
        68 => E_INTERRUPT,
        55 => E_TAME_CREATURE,
        101 => E_FEED_PET,
        56 => E_SUMMON_PET,
        62 => E_POWER_BURN,
        83 => E_DUEL,     // Duel p0 carries the duel-flag GameObject entry.
        69 => E_DISTRACT, // Distract effect amounts use seconds.
        33 | 59 => E_OPEN_LOCK,
        99 => E_DISENCHANT,
        80 => E_ADD_COMBO,
        94 => E_SELF_RESURRECT,
        18 | 113 => E_RESURRECT,
        19 => E_ADD_EXTRA_ATTACKS,
        53 => E_ENCHANT_ITEM,
        54 => E_ENCHANT_ITEM_TEMPORARY,
        92 => E_ENCHANT_HELD_ITEM,
        50 => E_SUMMON_OBJECT,
        104 | 105 => E_PLACE_TRAP,
        85 => E_SUMMON_PLAYER,
        87..=90 => E_SUMMON_TOTEM,
        100 => E_INEBRIATE,
        36 => E_LEARN_SPELL,
        109 => E_REVIVE_PET,
        102 => E_DISMISS_PET,
        61 => E_SEND_EVENT,
        16 => E_QUEST_COMPLETE,
        98 => E_KNOCK_BACK,
        103 => E_REPUTATION,
        45 => E_ADD_HONOR,
        118 => E_SKILL,
        79 => E_SANCTUARY,
        _ => E_SCRIPTED,
    }
}

// Spell::OnSpellLaunch moves the caster toward a unit. The Module's charge
// always selects an enemy, so leave destination-only and neutral charges alone.
pub fn is_enemy_charge(effect: i32, target_a: i32, target_b: i32) -> bool {
    matches!((effect, target_a, target_b), (96, 6 | 53, 0))
}

pub fn correct_script_effect_kind(name: &str, kind: u8, aura: AuraMod) -> u8 {
    let Some(spell) = crate::spell_overrides::named(name) else {
        return kind;
    };
    if spell
        .script_kind_aura
        .is_some_and(|required| required != aura)
    {
        return kind;
    }
    if let Some((from, to)) = spell.kind_swap {
        if kind == from {
            return to;
        }
    }
    if !matches!(kind, E_SCRIPTED | A_FLAG | A_INERT) {
        return kind;
    }
    spell.script_kind.unwrap_or(kind)
}

pub fn aura_mod_to_kind(aura: AuraMod) -> u8 {
    use AuraMod::*;
    match aura {
        PeriodicDamage | PeriodicLeech | PeriodicHealthFunnel | PeriodicDamagePercent => {
            A_PERIODIC_DAMAGE
        }
        PeriodicHeal | ObsModHealth => A_PERIODIC_HEAL,
        PeriodicEnergize | ObsModMana | PeriodicManaLeech | PowerBurnMana => A_PERIODIC_ENERGIZE,
        PeriodicTriggerSpell => E_TRIGGER,
        ProcTriggerSpell => A_PROC_TRIGGER,
        ProcTriggerDamage => A_PROC_DAMAGE,

        AddFlatModifier => A_SPELLMOD_FLAT,
        AddPctModifier => A_SPELLMOD_PCT,

        ModSkill | ModSkillTalent => A_MOD_SKILL,
        ModStat => A_MOD_STAT,
        ModPercentStat | ModTotalStatPercentage => A_MOD_STAT_PCT,

        ModResistance
        | ModBaseResistance
        | ModResistancePct
        | ModBaseResistancePct
        | ModResistanceExclusive
        | ModResistanceOfStatPercent => A_MOD_RESISTANCE,

        SplitDamageFlat => A_SPLIT_DAMAGE_FLAT,
        SchoolAbsorb | ManaShield => A_ABSORB,
        DamageShield => A_DAMAGE_SHIELD,
        ReflectSpellsSchool => A_REFLECT_SCHOOL,

        ModAttackPower | ModRangedAttackPower => A_MOD_COMBAT,
        ModAttackPowerPct | ModRangedAttackPowerPct => A_MOD_COMBAT,
        ModCritPercent | ModSpellCritChance => A_MOD_COMBAT,
        ModHitChance => A_MOD_COMBAT,
        ModDamageDone => A_MOD_DAMAGE_DONE_FLAT,
        ModDamageTaken => A_MOD_DAMAGE_TAKEN_FLAT,
        ModDamagePercentDone => A_MOD_DAMAGE_DONE_PCT,
        ModSpellCritChanceSchool => A_MOD_SCHOOL_CRIT,
        ModHealing => A_MOD_HEALING_TAKEN,
        ModHealingDone => A_MOD_HEALING,
        ModPowerCostSchool => A_MOD_POWER_COST_FLAT,
        ModPowerCostSchoolPct => A_MOD_POWER_COST_PCT,
        ModParryPercent | ModDodgePercent | ModBlockPercent | ModTotalThreat | ModThreat => {
            A_MOD_COMBAT
        }

        ModIncreaseSpeed | ModDecreaseSpeed | ModSpeedAlways | ModSpeedNotStack => A_MOD_SPEED,
        ModIncreaseMountedSpeed | ModMountedSpeedAlways | ModMountedSpeedNotStack => A_MOD_SPEED,
        ModIncreaseSwimSpeed => A_MOD_SPEED,
        ModAttackspeed
        | ModMeleeHaste
        | ModRangedHaste
        | ModRangedAmmoHaste
        | ModCastingSpeedNotStack => A_MOD_SPEED,

        ModDamagePercentTaken => A_MOD_DAMAGE_TAKEN,
        ModMeleeDamageTaken
        | ModMeleeDamageTakenPct
        | ModRangedDamageTaken
        | ModRangedDamageTakenPct => A_MOD_ATTACK_DAMAGE_TAKEN,

        ModIncreaseHealth
        | ModIncreaseEnergy
        | ModIncreaseHealthPercent
        | ModIncreaseEnergyPercent => A_MOD_HEALTH_POWER,

        ModStun => A_CONTROL,
        ModRoot => A_CONTROL,
        ModFear => A_CONTROL,
        ModConfuse => A_CONTROL,
        ModCharm | ModPossess | ModPossessPet | AoeCharm => A_CONTROL,

        SchoolImmunity | DamageImmunity | EffectImmunity | StateImmunity | MechanicImmunity
        | MechanicImmunityMask => A_IMMUNITY,

        ModRegenDuringCombat => A_COMBAT_HEALTH_REGEN_PCT,
        ModHealthRegenInCombat => A_MOD_HEALTH_REGEN,

        ModRegen => A_MOD_REGEN,
        ModHealthRegenPercent => A_MOD_HEALTH_REGEN_PCT,
        ModPowerRegen => A_MOD_POWER_REGEN,
        ModPowerRegenPercent => A_MOD_POWER_REGEN_PCT,
        ModManaRegenInterrupt => A_MANA_REGEN_INTERRUPT,

        ModDisarm => A_DISARM,
        Mounted => A_MOUNTED,
        Transform => A_TRANSFORM,
        ModDetectRange => A_MOD_DETECT_RANGE,

        ModOffhandDamagePct
        | ModShieldBlockvaluePct
        | ModSpellDamageOfStatPercent
        | ModSpellHealingOfStatPercent
        | ModHealingDonePercent
        | ModAttackerSpellCritChance
        | ReflectSpells
        | SplitDamagePct
        | SpellMagnet
        | Dummy
        | BindSight
        | ModTaunt
        | ModStealth
        | ModStealthDetect
        | AddTargetTrigger
        | ModSpellHitChance
        | ModHealingPct
        | ModStealthLevel
        | ModDetectedRange
        | ModInvisibility
        | ModInvisibilityDetection
        | ModShapeshift
        | DispelImmunity
        | TrackCreatures
        | TrackResources
        | ModScale
        | ModStalked
        | ModLanguage
        | FarSight
        | WaterBreathing
        | PreventsFleeing
        | ModUnattackable
        | InterruptRegen
        | Ghost
        | AurasVisible
        | WaterWalk
        | FeatherFall
        | Hover
        | SharePetTracking
        | Untrackable
        | SafeFall
        | Persuaded
        | RetainComboPoints
        | ModAttackerMeleeHitChance
        | ModAttackerRangedHitChance
        | ModAttackerMeleeCritChance
        | ModAttackerRangedCritChance
        | RangedAttackPowerAttackerBonus
        | ModMechanicResistance
        | ResistPushback
        | TrackStealthed
        | ModWaterBreathing
        | NoPvpCredit
        | Empathy
        | ModDebuffResistance
        | ModAttackerSpellHitChance
        | ModAoeAvoidance
        | FeignDeath
        | ModPacify
        | ModPacifySilence
        | ModSilence
        | SpiritOfRedemption
        | AllowChampionSpells
        | ModReputationGain
        | ModShieldBlockvalue
        | ModTargetResistance
        | ModFlatSpellDamageVersus
        | ModMeleeAttackPowerVersus
        | ModRangedAttackPowerVersus
        | ModDamageDoneCreature
        | ModDamageDoneVersus
        | ModFactionReputationGain
        | UseNormalMovementSpeed => A_FLAG,

        _ => A_INERT,
    }
}

pub fn resistance_layer(aura: AuraMod) -> i32 {
    match aura {
        AuraMod::ModBaseResistance => RESISTANCE_BASE_VALUE,
        AuraMod::ModBaseResistancePct => RESISTANCE_BASE_PCT,
        AuraMod::ModResistancePct => RESISTANCE_TOTAL_PCT,
        AuraMod::ModResistanceExclusive => RESISTANCE_EXCLUSIVE,
        AuraMod::ModResistanceOfStatPercent => RESISTANCE_INTELLECT_PCT,
        _ => RESISTANCE_TOTAL_VALUE,
    }
}

pub fn equip_aura_supported(aura: u32, misc: u32, equipment: [u32; 3]) -> bool {
    use AuraMod::*;
    match AuraMod::from_int(aura).ok() {
        Some(ModSkill | ModSkillTalent) => misc > 0 && misc <= u16::MAX.into(),
        Some(ModStat) => misc <= 4 || misc == u32::MAX,
        Some(
            ModResistance
            | ModDamageDone
            | ModDamageTaken
            | ModSpellCritChanceSchool
            | ModTargetResistance,
        ) => misc != 0 && misc & !0x7f == 0,
        Some(
            ModFlatSpellDamageVersus
            | ModDamageDoneCreature
            | ModDamageDoneVersus
            | ModMeleeAttackPowerVersus
            | ModRangedAttackPowerVersus,
        ) => misc != 0,
        Some(ModCritPercent) => equipment[0] == u32::MAX || equipment[0] == 2,
        Some(ModParryPercent) => equipment[0] == u32::MAX,
        Some(TrackResources) => (1..=32).contains(&misc),
        Some(Transform) => true,
        Some(ModPowerRegen) => misc == 0,
        Some(
            ModHitChance
            | ModThreat
            | ModDodgePercent
            | ModBlockPercent
            | ModSpellHitChance
            | WaterBreathing
            | ModShieldBlockvalue
            | MechanicImmunity
            | ModStealthDetect
            | ModStealthLevel
            | ModInvisibilityDetection
            | ModMechanicResistance
            | SafeFall
            | ModMeleeHaste
            | ModRangedHaste
            | ModRangedAmmoHaste
            | ModIncreaseSpeed
            | ModMountedSpeedAlways
            | ModIncreaseSwimSpeed
            | ModAttackPower
            | ModRangedAttackPower
            | ModHealingDone
            | ModSpellCritChance
            | ModHealthRegenInCombat
            | ModRegen
            | ModHealthRegenPercent
            | ModRegenDuringCombat
            | ModManaRegenInterrupt
            | DamageShield,
        ) => true,
        _ => false,
    }
}

pub fn effect_kind_by_misc_value(effect_id: i32, misc: u32) -> Option<u8> {
    match (effect_id, misc) {
        (97, 1..) => Some(E_SUMMON_CRITTER),
        (108, 1..=32) => Some(E_DISMOUNT),
        (8, m) if m == u32::from(power_type::MANA) => Some(E_DRAIN_MANA),
        (8, m) if m == u32::from(power_type::HAPPINESS) => Some(E_DRAIN_HAPPINESS),
        _ => None,
    }
}

#[derive(serde::Deserialize)]
pub struct EffectSlot {
    pub effect: i32,
    pub aura: u32,
    pub target_a: i32,
    pub target_b: i32,
    pub misc: i32,
}

pub fn supported_effect(name: &str, slot: &EffectSlot) -> bool {
    let aura = AuraMod::from_int(slot.aura).unwrap_or_default();
    let kind = if matches!(slot.effect, 6 | 27 | 35 | 119) || slot.aura != 0 {
        aura_mod_to_kind(aura)
    } else if is_enemy_charge(slot.effect, slot.target_a, slot.target_b) {
        E_CHARGE
    } else if slot.effect == 5 && (slot.target_a == 9 || slot.target_b == 9) {
        E_RECALL_HOME
    } else if slot.effect == 5 && (slot.target_b == 17 || (slot.target_a, slot.target_b) == (17, 7))
    {
        E_TELEPORT_UNITS
    } else {
        instant_effect_to_kind(slot.effect)
    };
    let kind = correct_script_effect_kind(name, kind, aura);
    !matches!(
        effect_kind_by_misc_value(slot.effect, slot.misc as u32).unwrap_or(kind),
        E_SCRIPTED | A_INERT
    )
}

#[cfg(test)]
mod tests {
    use super::{supported_effect, EffectSlot};

    #[test]
    fn learned_defenses_have_distinct_effects() {
        assert_eq!(super::instant_effect_to_kind(22), super::E_PARRY);
        assert_eq!(super::instant_effect_to_kind(23), super::E_BLOCK);
    }

    #[test]
    fn health_leech_and_sanctuary_have_module_kinds() {
        assert_eq!(super::instant_effect_to_kind(9), super::E_DAMAGE);
        assert_eq!(super::instant_effect_to_kind(79), super::E_SANCTUARY);
    }

    fn slot(effect: i32, aura: u32, target_b: i32, misc: i32) -> EffectSlot {
        EffectSlot {
            effect,
            aura,
            target_a: 0,
            target_b,
            misc,
        }
    }

    #[test]
    fn charge_support_requires_an_enemy_unit() {
        let mut charge = slot(96, 0, 0, 0);
        for target in [6, 25, 53] {
            charge.target_a = target;
            assert_eq!(
                supported_effect("Stinger Charge", &charge),
                matches!(target, 6 | 53)
            );
        }
    }

    #[test]
    fn support_uses_importer_overrides_and_leaves_unknown_kinds_open() {
        assert!(supported_effect("Other", &slot(17, 0, 0, 0)));
        assert!(supported_effect("Other", &slot(5, 0, 9, 0)));
        assert!(supported_effect("Other", &slot(108, 0, 0, 21)));
        assert!(supported_effect("Other", &slot(8, 0, 0, 4)));
        assert!(supported_effect("Stealth", &slot(6, 16, 0, 0)));
        assert!(supported_effect("Other", &slot(6, 143, 0, 126)));
        assert!(supported_effect("Other", &slot(6, 182, 0, 1)));
        assert!(supported_effect("Insight", &slot(6, 73, 0, 0x7e)));
        assert!(supported_effect("Other", &slot(6, 72, 0, 0x7f)));
        assert!(!supported_effect("Stealth", &slot(3, 0, 0, 0)));
        assert!(!supported_effect("Other", &slot(6, 999, 0, 0)));
        assert!(supported_effect("Other", &slot(108, 0, 0, 1)));
        assert!(supported_effect("Other", &slot(8, 0, 0, 0)));
    }
}
