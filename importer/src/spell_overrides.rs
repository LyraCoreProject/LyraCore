//! Spell corrections the importer applies over the World Source and the client Spell.dbc.
//! Name-keyed entries cover every rank of that spell; id-keyed entries cover one spell.

use lyracore_shared::spell::taxonomy::*;
use wow_world_base::vanilla::AuraMod;

pub struct NamedSpell {
    pub name: &'static str,
    pub cast_flags: u32,
    pub channeled: bool,
    pub ranged_auto_repeat: bool,
    pub enters_combat: bool,
    /// Effect Kind for an effect the generic mapping leaves scripted, flag-only or inert.
    pub script_kind: Option<u8>,
    /// The kind corrections apply only to effects carrying this aura.
    pub script_kind_aura: Option<AuraMod>,
    /// Replaces the first kind with the second wherever the generic mapping produced it.
    pub kind_swap: Option<(u8, u8)>,
    /// Item entry for a create-item script effect that omits effect_item_type.
    pub created_item: Option<i32>,
    pub ally_target_as_enemy: bool,
    pub direct_damage_target: Option<u8>,
    /// The spell the vmangos script casts for the script effect this spell keeps as its own.
    pub collapsed_child: Option<u32>,
}

const NAMED: NamedSpell = NamedSpell {
    name: "",
    cast_flags: 0,
    channeled: false,
    ranged_auto_repeat: false,
    enters_combat: false,
    script_kind: None,
    script_kind_aura: None,
    kind_swap: None,
    created_item: None,
    ally_target_as_enemy: false,
    direct_damage_target: None,
    collapsed_child: None,
};

const fn script(name: &'static str, kind: u8) -> NamedSpell {
    NamedSpell {
        name,
        script_kind: Some(kind),
        ..NAMED
    }
}

const fn healthstone(name: &'static str, item: i32) -> NamedSpell {
    NamedSpell {
        name,
        script_kind: Some(E_CREATE_ITEM),
        created_item: Some(item),
        ..NAMED
    }
}

pub const NAMED_SPELLS: &[NamedSpell] = &[
    NamedSpell {
        name: "Backstab",
        cast_flags: CAST_FLAG_REQ_BEHIND | CAST_FLAG_REQ_DAGGER,
        script_kind: Some(E_ADD_COMBO),
        ..NAMED
    },
    NamedSpell {
        name: "Garrote",
        cast_flags: CAST_FLAG_REQ_BEHIND | CAST_FLAG_REQ_STEALTH,
        script_kind: Some(E_ADD_COMBO),
        ..NAMED
    },
    NamedSpell {
        name: "Ambush",
        cast_flags: CAST_FLAG_REQ_BEHIND,
        ..NAMED
    },
    NamedSpell {
        name: "Sap",
        cast_flags: CAST_FLAG_REQ_STEALTH | CAST_FLAG_INCAP_OPENER | CAST_FLAG_STEALTH_SAFE,
        ..NAMED
    },
    NamedSpell {
        name: "Pick Pocket",
        cast_flags: CAST_FLAG_STEALTH_SAFE,
        script_kind: Some(E_PICKPOCKET),
        ..NAMED
    },
    NamedSpell {
        name: "Distract",
        cast_flags: CAST_FLAG_STEALTH_SAFE,
        ..NAMED
    },
    NamedSpell {
        name: "Overpower",
        cast_flags: CAST_FLAG_REQ_OVERPOWER,
        ..NAMED
    },
    NamedSpell {
        name: "Revenge",
        cast_flags: CAST_FLAG_REQ_REVENGE,
        ..NAMED
    },
    NamedSpell {
        name: "Arcane Missiles",
        channeled: true,
        ..NAMED
    },
    NamedSpell {
        name: "Evocation",
        channeled: true,
        ..NAMED
    },
    NamedSpell {
        name: "Auto Shot",
        ranged_auto_repeat: true,
        ..NAMED
    },
    NamedSpell {
        name: "Shoot",
        ranged_auto_repeat: true,
        ..NAMED
    },
    NamedSpell {
        name: "Bloodrage",
        enters_combat: true,
        ..NAMED
    },
    // vmangos scripts Reckoning: crits taken stack up to four swings that follow the next swing.
    NamedSpell {
        name: "Reckoning",
        kind_swap: Some((E_ADD_EXTRA_ATTACKS, E_SCRIPTED)),
        ..NAMED
    },
    NamedSpell {
        name: "Stealth",
        script_kind: Some(A_STEALTH),
        script_kind_aura: Some(AuraMod::ModStealth),
        ..NAMED
    },
    NamedSpell {
        name: "Flamestrike",
        direct_damage_target: Some(T_AREA_ENEMY),
        ..NAMED
    },
    NamedSpell {
        name: "Slice and Dice",
        ally_target_as_enemy: true,
        ..NAMED
    },
    script("Holy Light", E_HEAL),
    // vmangos Spell::EffectScriptEffect heals Flash of Light through 19993.
    NamedSpell {
        name: "Flash of Light",
        script_kind: Some(E_HEAL),
        collapsed_child: Some(19993),
        ..NAMED
    },
    script("Life Tap", E_CONVERT_RESOURCE),
    script("Charge", E_CHARGE),
    script("Blink", E_BLINK),
    script("Seal of Righteousness", A_SEAL),
    script("Retaliation", A_RETALIATE),
    script("Judgement", E_JUDGEMENT),
    script("Sinister Strike", E_ADD_COMBO),
    script("Gouge", E_ADD_COMBO),
    script("Resurrection", E_RESURRECT),
    script("Redemption", E_RESURRECT),
    script("Rebirth", E_RESURRECT),
    script("Ancestral Spirit", E_RESURRECT),
    healthstone("Create Healthstone (Minor)", 5512),
    healthstone("Create Healthstone (Lesser)", 5511),
    healthstone("Create Healthstone", 5509),
    healthstone("Create Healthstone (Greater)", 5510),
    healthstone("Create Healthstone (Major)", 9421),
    script("Soulstone Resurrection", A_SELF_RESURRECT),
];

pub fn named(name: &str) -> Option<&'static NamedSpell> {
    NAMED_SPELLS.iter().find(|spell| spell.name == name)
}

// vmangos SpellModMgr::LoadSpellMods widens Divine Favor to Holy Light, which heals directly.
const MODIFIER_MASKS: &[(u32, usize, u64)] = &[(20216, 0, 0x8020_2000)];

/// The family mask vmangos gives a spell modifier effect in place of its source mask.
pub fn modifier_mask(spell_id: u32, effect_index: usize) -> Option<u64> {
    MODIFIER_MASKS
        .iter()
        .find(|&&(spell, index, _)| (spell, index) == (spell_id, effect_index))
        .map(|&(_, _, mask)| mask)
}

/// The spell a vmangos spell script casts at each unit its spell hits, by script name.
const SCRIPT_FOLLOW_UPS: &[(&str, u32)] = &[
    ("spell_paladin_bubble", 25771),
    ("spell_first_aid", 11196),
    ("spell_priest_power_word_shield", 6788),
];

pub fn script_follow_up(script_name: &str) -> Option<u32> {
    SCRIPT_FOLLOW_UPS
        .iter()
        .find(|(name, _)| *name == script_name)
        .map(|&(_, spell)| spell)
}

/// A vmangos spell script whose effect the spell import writes as data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataScript {
    /// `PaladinJudgementOfCommandDummyScript`: effect 0 casts the spell its base points name.
    CastsBasePointsSpell,
    /// `PaladinJudgementOfCommandDamageScript`, carried as `CAST_FLAG_JUDGEMENT_OF_COMMAND`.
    JudgementOfCommandDamage,
}

const DATA_SCRIPTS: &[(&str, DataScript)] = &[
    (
        "spell_paladin_judgement_of_command_damage",
        DataScript::JudgementOfCommandDamage,
    ),
    (
        "spell_paladin_judgement_of_command_dummy",
        DataScript::CastsBasePointsSpell,
    ),
];

pub fn data_script(script_name: &str) -> Option<DataScript> {
    DATA_SCRIPTS
        .iter()
        .find(|(name, _)| *name == script_name)
        .map(|&(_, script)| script)
}

/// A dummy spell a channel's periodic trigger names, and the spell vmangos `Spell::EffectDummy`
/// casts for it at the channel target: Tame Beast (1515) triggers 13535, which casts 13481.
const CHANNEL_TARGET_CASTS: &[(u32, u32)] = &[(13535, 13481)];

/// The spell a channel's periodic trigger casts at the channel target in place of `dummy`.
pub fn channel_target_cast(dummy: u32) -> Option<u32> {
    CHANNEL_TARGET_CASTS
        .iter()
        .find(|&&(spell, _)| spell == dummy)
        .map(|&(_, cast)| cast)
}

/// A taming rod's channel and the spell vmangos `Aura::HandleAuraDummy` casts at the channel
/// target when that channel runs its course: the beast's charm and the rod quest's credit.
const TAMING_ROD_CASTS: &[(u32, u32)] = &[
    (19548, 19597),
    (19674, 19677),
    (19687, 19676),
    (19688, 19678),
    (19689, 19679),
    (19692, 19680),
    (19693, 19684),
    (19694, 19681),
    (19696, 19682),
    (19697, 19683),
    (19699, 19685),
    (19700, 19686),
];

/// The spell the taming rod channel `rod` casts at its target when the channel ends.
pub fn taming_rod_cast(rod: u32) -> Option<u32> {
    TAMING_ROD_CASTS
        .iter()
        .find(|&&(spell, _)| spell == rod)
        .map(|&(_, cast)| cast)
}

/// The spells a taming rod channel casts when it ends.
pub fn taming_rod_credit_spells() -> impl Iterator<Item = u32> {
    TAMING_ROD_CASTS.iter().map(|&(_, cast)| cast)
}

/// A spell whose vmangos script casts one spell at a friendly target and another at any other.
pub struct FriendOrFoeCast {
    pub spell: u32,
    pub friend: u32,
    pub foe: u32,
}

const FRIEND_OR_FOE_SCRIPT: &str = "spell_paladin_holy_shock";

pub fn is_friend_or_foe_script(script_name: &str) -> bool {
    script_name == FRIEND_OR_FOE_SCRIPT
}

/// Holy Shock heals a friend and hurts an enemy.
const FRIEND_OR_FOE_CASTS: &[FriendOrFoeCast] = &[
    FriendOrFoeCast {
        spell: 20473,
        friend: 25914,
        foe: 25912,
    },
    FriendOrFoeCast {
        spell: 20929,
        friend: 25913,
        foe: 25911,
    },
    FriendOrFoeCast {
        spell: 20930,
        friend: 25903,
        foe: 25902,
    },
];

pub fn friend_or_foe_cast(spell_id: u32) -> Option<&'static FriendOrFoeCast> {
    FRIEND_OR_FOE_CASTS
        .iter()
        .find(|cast| cast.spell == spell_id)
}

pub struct SpellIdOverride {
    pub ids: &'static [u32],
    pub name: &'static str,
    /// Mechanic for the control aura instead of the aura's own.
    pub control_mechanic: Option<i32>,
    /// Flat Seal damage on a synthetic effect in the first free slot.
    pub seal_damage: Option<i32>,
}

pub const SPELL_ID_OVERRIDES: &[SpellIdOverride] = &[
    SpellIdOverride {
        ids: &[1776, 1777, 8629, 11285, 11286],
        name: "Gouge",
        control_mechanic: Some(M_POLY),
        seal_damage: None,
    },
    // The client Dummy magnitude names a spell; the curated Seal marker needs flat damage.
    SpellIdOverride {
        ids: &[21082],
        name: "Seal of the Crusader",
        control_mechanic: None,
        seal_damage: Some(20),
    },
];

pub fn by_id(id: u32, name: &str) -> Option<&'static SpellIdOverride> {
    SPELL_ID_OVERRIDES
        .iter()
        .find(|spell| spell.ids.contains(&id) && spell.name == name)
}

pub struct BindingSummon {
    pub spell: u32,
    pub effect: i32,
    pub event: u32,
    pub focus: u32,
    pub creature: i32,
}

/// Binding summons whose source effect sends an event instead of summoning the creature.
pub const BINDING_SUMMONS: &[BindingSummon] = &[
    BindingSummon {
        spell: 7728,
        effect: 61,
        event: 1131,
        focus: 83,
        creature: 5676,
    },
    BindingSummon {
        spell: 8674,
        effect: 61,
        event: 1134,
        focus: 83,
        creature: 5677,
    },
];
pub const BINDING_SUMMON_DURATION_MS: u32 = 360_000;
pub const BINDING_SUMMON_COOLDOWN_MS: u32 = 180_000;

pub fn binding_summon(spell: u32, effect: i32, event: u32, focus: u32) -> Option<i32> {
    BINDING_SUMMONS
        .iter()
        .find(|binding| {
            (binding.spell, binding.effect, binding.event, binding.focus)
                == (spell, effect, event, focus)
        })
        .map(|binding| binding.creature)
}

/// Soulstone aura spell to the resurrection option spell it offers.
pub const SOULSTONE_OPTIONS: &[(u32, i32)] = &[
    (20707, 3026),
    (20762, 20758),
    (20763, 20759),
    (20764, 20760),
    (20765, 20761),
];

/// Spells whose effect 0 is the fishing marker.
pub const FISHING_MARKERS: &[u32] = &[7620, 7731, 7732];

/// Spells that roll as binary whatever their effects.
pub const BINARY_SPELLS: &[u32] = &[26143, 26478];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tame_beasts_periodic_dummy_resolves_to_the_tame_it_casts_and_no_other_spell_does() {
        assert_eq!(channel_target_cast(13535), Some(13481));
        assert_eq!(channel_target_cast(1515), None);
        assert_eq!(channel_target_cast(13481), None);
    }

    #[test]
    fn a_taming_rod_resolves_to_the_spell_its_channel_end_casts_and_no_other_spell_does() {
        // vmangos SpellAuras.cpp: Tame Ice Claw Bear 19548 casts 19597 at the bear.
        assert_eq!(taming_rod_cast(19548), Some(19597));
        assert_eq!(taming_rod_cast(19700), Some(19686));
        assert_eq!(taming_rod_cast(19597), None);
        assert_eq!(taming_rod_cast(1515), None);
        assert_eq!(taming_rod_credit_spells().count(), 12);
    }

    #[test]
    fn each_spell_name_and_id_has_one_entry() {
        let mut names: Vec<_> = NAMED_SPELLS.iter().map(|spell| spell.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), NAMED_SPELLS.len());
        let mut ids: Vec<_> = SPELL_ID_OVERRIDES
            .iter()
            .flat_map(|spell| spell.ids.iter().copied())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(
            ids.len(),
            SPELL_ID_OVERRIDES
                .iter()
                .map(|spell| spell.ids.len())
                .sum::<usize>()
        );
    }
}
