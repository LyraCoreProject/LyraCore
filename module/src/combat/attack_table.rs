use lyracore_shared::spell::taxonomy::SPELLMOD_OP_CRITICAL_CHANCE;
use spacetimedb::ReducerContext;

use crate::conformance_rolls::{draw, RollStream};
use crate::{
    game_creature_template, game_spell, game_spell_effect, Spell, SpellEffect, WorldEntity,
};

use super::folds::{
    effective_crit_percent, effective_ranged_crit_percent, equipped_shield_block,
    SPELL_ATTR_EX3_COMPLETELY_BLOCKED, SPELL_ATTR_NO_ACTIVE_DEFENSE,
};
use super::tables::{crushing_chance_bp, dodge_chance_bp, BLOCK_BP, PARRY_BP};

const BASE_MISS_BP: u32 = 500;
const MAX_MISS_PERCENT: f32 = 60.0;
const DUAL_WIELD_MISS_BP: u32 = BASE_MISS_BP + 1900;

// vmangos d9173eca SpellCaster.cpp:336-364, GetMeleeMissChance. Both white
// hands use the penalty, including a creature's virtual offhand weapon.
fn base_miss_bp(
    attack: AttackType,
    spell: Option<DeliveredSpell>,
    has_offhand: bool,
    physical_spell_active: impl FnOnce() -> bool,
) -> u32 {
    if attack != AttackType::Ranged && spell.is_none() && has_offhand && !physical_spell_active() {
        DUAL_WIELD_MISS_BP
    } else {
        BASE_MISS_BP
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AttackOutcome {
    Normal,
    Crit,
    Miss,
    Resist,
    Dodge,
    Parry,
    Glancing,
    Crushing,
    Block,
    /// The target is immune to the swing's school; no attack table is rolled.
    Immune,
    /// The target creature is returning home; no attack table is rolled.
    Evade,
}

impl AttackOutcome {
    /// The outcome code that `CombatEvent.hit_info` and `SpellCastEvent.swing_hit_info` store.
    pub(crate) fn wire(self) -> u8 {
        match self {
            Self::Normal => 0,
            Self::Crit => 1,
            Self::Miss => 2,
            Self::Dodge => 3,
            Self::Parry => 4,
            Self::Glancing => 5,
            Self::Crushing => 6,
            Self::Block => 7,
            Self::Immune => 8,
            Self::Evade => 9,
            Self::Resist => 10,
        }
    }

    pub(crate) fn is_avoided(self) -> bool {
        match self {
            Self::Miss | Self::Resist | Self::Dodge | Self::Parry | Self::Immune | Self::Evade => {
                true
            }
            Self::Normal | Self::Crit | Self::Glancing | Self::Crushing | Self::Block => false,
        }
    }

    /// Whether a delivered Spell takes none of its effects: avoided, or blocked whole by its table.
    pub(crate) fn refuses_spell(self) -> bool {
        self.is_avoided() || self == Self::Block
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttackType {
    Melee,
    OffHand,
    Ranged,
}

#[derive(Clone, Copy)]
pub(crate) struct DeliveredSpell {
    /// 0 for a queued strike without a Spell row.
    pub(crate) spell_id: u32,
    pub(crate) next_melee_swing: bool,
    pub(crate) always_hit: bool,
    pub(crate) cannot_crit: bool,
    /// A creature no player owns casts it, so its crit chance is 0.
    pub(crate) cast_by_unowned_creature: bool,
    pub(crate) no_active_defense: bool,
    /// SPELL_ATTR_EX3_COMPLETELY_BLOCKED: the table's block band refuses all its effects.
    pub(crate) completely_blocked: bool,
    /// Neither combat range nor a weapon spell: it rolls with the level's maximum skill.
    pub(crate) level_skill: bool,
    pub(crate) school_mask: u8,
}

impl DeliveredSpell {
    pub(crate) fn queued_strike(spell: Option<&Spell>) -> Self {
        Self::of(spell, true)
    }

    pub(crate) fn cast(spell: &Spell) -> Self {
        Self::of(Some(spell), false)
    }

    /// vmangos `SpellEntry::CanCrit`: a cast Spell crits only through an effect that deals or
    /// heals an amount.
    pub(crate) fn crits_through(self, effects: &[SpellEffect]) -> Self {
        Self {
            cannot_crit: self.cannot_crit || !crate::spell::has_crit_effect(effects),
            ..self
        }
    }

    fn of(spell: Option<&Spell>, next_melee_swing: bool) -> Self {
        let flags = spell.map_or(0, |spell| spell.cast_flags);
        Self {
            spell_id: spell.map_or(0, |spell| spell.spell_id),
            next_melee_swing,
            always_hit: flags & crate::spell::CAST_FLAG_ALWAYS_HIT != 0,
            cannot_crit: flags & crate::spell::CAST_FLAG_CANNOT_CRIT != 0,
            cast_by_unowned_creature: false,
            no_active_defense: spell
                .is_some_and(|spell| spell.attributes & SPELL_ATTR_NO_ACTIVE_DEFENSE != 0),
            completely_blocked: spell.is_some_and(|spell| {
                spell.attributes_ex_3 & SPELL_ATTR_EX3_COMPLETELY_BLOCKED != 0
            }),
            level_skill: flags & crate::spell::CAST_FLAG_LEVEL_SKILL != 0,
            school_mask: spell.map_or(0, |spell| spell.school_mask),
        }
    }

    // PaladinHammerOfWrathScript changes the crit source only. Keep the ranged hit table.
    fn uses_melee_crit(self) -> bool {
        crate::spell::bonuses::hammer_of_wrath(self.spell_id)
    }

    /// The spell as the attacker delivers it.
    fn cast_by(self, attacker: &WorldEntity) -> Self {
        Self {
            cast_by_unowned_creature: !attacker.crits_with_spells(),
            ..self
        }
    }
}

/// vmangos `RollMeleeOutcomeAgainst`: Hammer of Wrath rolls the maximum skill for its level.
fn rolled_skill(spell: Option<DeliveredSpell>, weapon: i32, maximum: i32) -> i32 {
    if spell.is_some_and(|spell| spell.level_skill) {
        maximum
    } else {
        weapon
    }
}

pub(crate) struct Skills {
    pub(crate) weapon: i32,
    /// The main-hand skill vmangos rolls a partial block with, whatever the swing's own weapon.
    pub(crate) block_weapon: i32,
    pub(crate) maximum: i32,
    pub(crate) defense: i32,
    pub(crate) defense_maximum: i32,
    pub(crate) target_level: u32,
    pub(crate) target_is_character: bool,
}

/// Chances before skill and facing adjustments, in basis points except for crit.
#[derive(Clone, Copy)]
pub(crate) struct BaseChances {
    pub(crate) miss: u32,
    pub(crate) mechanic_resist: u32,
    pub(crate) dodge: u32,
    pub(crate) parry: u32,
    pub(crate) block: u32,
    pub(crate) crit_percent: f32,
    pub(crate) school_crit_percent: f32,
    pub(crate) crushing: u32,
}

// vmangos d9173eca SpellAuraDefines.h:322-326. A_FLAG keeps the aura type in p1
// and the signed amount in percentage points.
#[derive(Default)]
struct TargetChances {
    hit: i32,
    crit: i32,
}

fn target_chances(
    attack: AttackType,
    spell: Option<DeliveredSpell>,
    auras: impl Iterator<Item = crate::modifiers::AuraAmount>,
) -> TargetChances {
    let hit = if attack == AttackType::Ranged {
        185
    } else {
        184
    };
    let crit =
        if attack == AttackType::Ranged && !spell.is_some_and(DeliveredSpell::uses_melee_crit) {
            188
        } else {
            187
        };
    let mut chances = TargetChances::default();
    for aura in auras.filter(|a| a.kind == lyracore_shared::spell::taxonomy::A_FLAG) {
        if aura.p1 == hit {
            chances.hit += aura.total() * 100;
        } else if aura.p1 == crit {
            chances.crit += aura.total() * 100;
        }
    }
    chances
}

pub(crate) struct AttackFacts {
    target_chances: TargetChances,
    pub(crate) skills: Skills,
    pub(crate) base: BaseChances,
    pub(crate) hit_bonus: i32,
    /// The attacker's summed flat and percent crit chance modifiers on the spell.
    pub(crate) crit_modifier: (i32, i32),
    pub(crate) attack_type: AttackType,
    pub(crate) spell: Option<DeliveredSpell>,
    pub(crate) attacker_is_creature: bool,
    pub(crate) attacker_can_glance: bool,
    pub(crate) target_faces_attacker: bool,
    /// vmangos `Unit::IsStandingUp`: the target stands or is dead.
    pub(crate) target_standing: bool,
    pub(crate) no_parry: bool,
    pub(crate) no_block: bool,
    pub(crate) nonphysical_creature_swing: bool,
}

/// Basis-point bands walked in field order; `partial_block` is rolled after the table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AttackTable {
    pub(crate) miss: u32,
    pub(crate) mechanic_resist: u32,
    pub(crate) dodge: u32,
    pub(crate) parry: u32,
    pub(crate) glancing: u32,
    pub(crate) block: u32,
    pub(crate) crit: u32,
    pub(crate) crushing: u32,
    pub(crate) partial_block: u32,
    /// Defense minus actual weapon skill for damage, independent of the glancing band cap.
    pub(super) glancing_difference: i32,
}

impl AttackTable {
    pub(crate) fn outcome(&self, roll: u32) -> AttackOutcome {
        if roll < self.miss {
            return AttackOutcome::Miss;
        }
        // RollMeleeOutcomeAgainst adds resistance to tmp, leaving sum at the miss threshold.
        if roll < self.miss + self.mechanic_resist {
            return AttackOutcome::Resist;
        }
        let bands = [
            (self.dodge, AttackOutcome::Dodge),
            (self.parry, AttackOutcome::Parry),
            (self.glancing, AttackOutcome::Glancing),
            (self.block, AttackOutcome::Block),
            (self.crit, AttackOutcome::Crit),
            (self.crushing, AttackOutcome::Crushing),
        ];
        let mut floor = self.miss;
        for (width, outcome) in bands {
            floor += width;
            if roll < floor {
                return outcome;
            }
        }
        AttackOutcome::Normal
    }
}

// vmangos RollMeleeOutcomeAgainst; docs/adr/0007-statistical-roll-conformance.md cites its lines.
pub(crate) fn attack_table(facts: &AttackFacts) -> AttackTable {
    let skills = &facts.skills;
    let base = facts.base;
    let melee = facts.attack_type != AttackType::Ranged;
    let swing = facts.spell.is_none_or(|spell| spell.next_melee_swing);
    let faced = facts.target_faces_attacker;
    let can_roll_block = faced && !facts.no_block;
    let can_block = melee && can_roll_block && !facts.nonphysical_creature_swing;

    let rolled = rolled_skill(facts.spell, skills.weapon, skills.maximum);
    let full = rolled - skills.defense;
    let difference = rolled - skills.defense_maximum;
    let block_difference = skills.block_weapon - skills.defense_maximum;
    let capped = rolled.min(skills.maximum) - skills.defense_maximum;
    let low_level = if !skills.target_is_character && skills.target_level < 10 {
        skills.target_level as f32 / 10.0
    } else {
        1.0
    };
    let avoidance_per_skill = if skills.target_is_character { 4 } else { 10 };
    let miss_per_skill = if skills.target_is_character {
        0.04
    } else if full < -10 {
        0.2
    } else {
        0.1
    };
    let hit_bonus = if full < -10 && facts.hit_bonus > 0 {
        facts.hit_bonus - 100
    } else {
        facts.hit_bonus
    };
    // SpellCaster.cpp:395-424 suppresses only the attacker's first point of hit.
    let miss = (base.miss as f32 / 100.0 - full as f32 * miss_per_skill) * low_level
        - hit_bonus as f32 / 100.0
        - facts.target_chances.hit as f32 / 100.0;
    let miss = (miss.clamp(0.0, MAX_MISS_PERCENT) * 100.0) as u32;
    let dodge =
        ((base.dodge as i32 - difference * avoidance_per_skill) as f32 * low_level).max(0.0) as u32;
    let parry = if base.parry > 0 {
        let parry_bonus = if skills.target_is_character {
            difference * 4
        } else {
            capped * if capped < -10 { 60 } else { 20 }
        };
        ((base.parry as i32 - parry_bonus) as f32 * low_level).max(0.0) as u32
    } else {
        0
    };
    let glancing =
        (1000 + (skills.defense - rolled.min(skills.maximum)) * 200).clamp(0, 4000) as u32;
    let block = |difference: i32| {
        if base.block == 0 {
            return 0;
        }
        let block = base.block as i32 - difference * avoidance_per_skill;
        let block = if skills.target_is_character {
            block
        } else {
            block.min(500)
        };
        (block as f32 * low_level).max(0.0) as u32
    };
    let weapon_difference = skills.weapon - skills.defense;
    let crit_bonus = if skills.target_is_character || weapon_difference > 0 {
        weapon_difference as f32 * 0.04
    } else {
        (skills.weapon.min(skills.maximum) - skills.defense) as f32 * 0.2
    };
    let crit = if facts
        .spell
        .is_some_and(|spell| spell.cast_by_unowned_creature)
    {
        0
    } else {
        // Unit.cpp:2579-2594 clamps after both target auras and skill.
        let crit =
            (base.crit_percent + facts.target_chances.crit as f32 / 100.0 + crit_bonus).max(0.0);
        // Unit.cpp:5300-5301 adds the school bonus after the defense floor.
        let percent =
            crate::spell::crit_chance_under(crit + base.school_crit_percent, facts.crit_modifier);
        (percent * 100.0) as u32
    };
    let can_crit = !facts.spell.is_some_and(|spell| spell.cannot_crit);

    let band = |open: bool, chance: u32| if open { chance } else { 0 };
    let defends = !facts.spell.is_some_and(|spell| spell.no_active_defense);
    let partial_block = band(
        can_roll_block
            && defends
            && !facts.spell.is_some_and(|spell| spell.completely_blocked)
            && (facts.spell.is_some() || !melee),
        block(block_difference),
    );
    // vmangos crits a sitting Character after the miss band, which is empty for it; a Spell's
    // crit chance against it is 100% (Unit::GetSpellCritChance).
    if can_crit
        && skills.target_is_character
        && !facts.target_standing
        && (crit > 0 || facts.attacker_is_creature || facts.spell.is_some())
    {
        return AttackTable {
            mechanic_resist: base.mechanic_resist,
            crit: 10_000,
            partial_block,
            ..AttackTable::default()
        };
    }
    AttackTable {
        mechanic_resist: base.mechanic_resist,
        miss: band(
            facts.target_standing && !facts.spell.is_some_and(|spell| spell.always_hit),
            miss,
        ),
        dodge: band(
            melee && defends && (faced || !skills.target_is_character),
            dodge,
        ),
        parry: band(melee && defends && faced && !facts.no_parry, parry),
        glancing: band(melee && swing && facts.attacker_can_glance, glancing),
        block: band(
            can_block && defends && facts.spell.is_none_or(|spell| spell.completely_blocked),
            block(difference),
        ),
        crit: band(can_crit, crit),
        crushing: band(melee && swing, base.crushing),
        glancing_difference: -weapon_difference,
        partial_block,
    }
}

/// Whether `target` faces `attacker`, where each unit is: two seeks.
pub(crate) fn target_faces(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
) -> bool {
    faces(
        crate::world::position(ctx, target),
        crate::world::position(ctx, attacker),
    )
}

pub(crate) fn faces(unit: crate::world::Position, other: crate::world::Position) -> bool {
    crate::geometry::is_facing(unit.x, unit.y, unit.orientation, other.x, other.y)
}

/// One weapon outcome: a swing draws from `RollStream::Swing`, a cast Spell from `Caster`.
pub(crate) fn roll_attack(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
    attack_type: AttackType,
    spell: Option<DeliveredSpell>,
    target_faces_attacker: bool,
) -> (AttackOutcome, AttackTable) {
    let table = attack_table_for(
        ctx,
        attacker,
        target,
        attack_type,
        spell,
        target_faces_attacker,
    );
    let stream = match spell {
        Some(spell) if !spell.next_melee_swing => RollStream::Caster(attacker.guid),
        _ => RollStream::Swing(attacker.guid),
    };
    (table.outcome(draw(ctx, stream) % 10_000), table)
}

pub(crate) fn attack_table_for(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
    attack_type: AttackType,
    spell: Option<DeliveredSpell>,
    target_faces_attacker: bool,
) -> AttackTable {
    use crate::creatures::catalogue::game_creature_defense;

    let target_is_character = target.is_player();
    let spell = spell.map(|spell| spell.cast_by(attacker));
    let maximum = crate::skill::skill_cap_for_level(crate::skill::level_for_opponent(
        ctx,
        attacker,
        target.level,
    ));
    let offhand = (attack_type != AttackType::Ranged && attacker.is_player() && spell.is_none())
        .then(|| {
            super::folds::weapon_profile_in_slot(
                ctx,
                attacker.guid,
                crate::items::equip_slot::OFFHAND,
            )
        })
        .flatten();
    let (weapon, crit) = match attack_type {
        AttackType::Melee => (
            crate::skill::effective_weapon_skill(ctx, attacker),
            effective_crit_percent(ctx, attacker),
        ),
        AttackType::OffHand if !attacker.is_player() => (
            crate::skill::effective_weapon_skill(ctx, attacker),
            effective_crit_percent(ctx, attacker),
        ),
        AttackType::OffHand => {
            let skill = offhand.map_or(0, |(_, _, _, subclass)| {
                let line = crate::skill::weapon_subclass_to_skill_line(subclass);
                crate::skill::skill_value(ctx, attacker.guid, line, false)
            });
            // Both hands use PLAYER_CRIT_PERCENTAGE, then adjust for the swinging weapon.
            (skill, effective_crit_percent(ctx, attacker))
        }
        AttackType::Ranged => (
            crate::skill::effective_ranged_weapon_skill(ctx, attacker),
            if spell.is_some_and(DeliveredSpell::uses_melee_crit) {
                effective_crit_percent(ctx, attacker)
            } else {
                effective_ranged_crit_percent(ctx, attacker)
            },
        ),
    };
    let weapon = if attacker.is_player() {
        weapon
    } else {
        maximum
    };
    let school_mask = match (spell, attack_type) {
        (Some(spell), _) => spell.school_mask,
        (None, AttackType::Ranged) => 1 << super::folds::ranged_school(ctx, attacker.guid),
        (None, AttackType::Melee | AttackType::OffHand) => 0,
    };
    let flags = (!target_is_character)
        .then(|| ctx.db.game_creature_defense().entry().find(target.entry))
        .flatten();
    let (dodge, parry, block) = defense_chances(ctx, target);
    let has_offhand = if attacker.is_player() {
        offhand.is_some() && !crate::form::combat_profile(ctx, attacker.guid).is_natural()
    } else {
        attack_type != AttackType::Ranged
            && spell.is_none()
            && crate::creatures::presentation::has_weapon(ctx, attacker.guid, true)
    };
    let miss = base_miss_bp(attack_type, spell, has_offhand, || {
        attacker.next_swing_spell != 0 || crate::spell::casting_physical_spell(ctx, attacker.guid)
    });
    let defense_maximum = crate::skill::skill_cap_for_level(crate::skill::level_for_opponent(
        ctx,
        target,
        attacker.level,
    )) as i32;
    let defense = if flags.as_ref().is_some_and(|flags| flags.no_defense) {
        0
    } else if target_is_character {
        crate::skill::defense_skill(ctx, target, attacker.is_player()) as i32
    } else {
        defense_maximum
    };
    let header = spell.and_then(|spell| ctx.db.game_spell().spell_id().find(spell.spell_id));
    attack_table(&AttackFacts {
        skills: Skills {
            weapon: weapon as i32,
            block_weapon: match attack_type {
                AttackType::Ranged if attacker.is_player() => {
                    crate::skill::effective_weapon_skill(ctx, attacker)
                }
                _ => weapon,
            } as i32,
            maximum: maximum as i32,
            defense,
            defense_maximum,
            target_level: target.level,
            target_is_character,
        },
        base: BaseChances {
            miss,
            mechanic_resist: header
                .as_ref()
                .filter(|hdr| hdr.mechanic != 0)
                .map_or(0, |hdr| {
                    crate::spell::mechanic_resistance_bp(
                        hdr.mechanic,
                        crate::spell::auras_on(ctx, target.guid),
                    )
                }),
            dodge,
            parry,
            block,
            crit_percent: crit,
            school_crit_percent: crate::spell::bonuses::school_crit(
                ctx,
                attacker.guid,
                school_mask,
            ),
            crushing: creature_crushing_bp(
                attacker,
                maximum as i32,
                defense,
                defense_maximum,
                || crate::creatures::guardian::is_guardian(ctx, attacker.guid),
            ),
        },
        target_chances: target_chances(
            attack_type,
            spell,
            crate::modifiers::aura_amounts(ctx, target.guid),
        ),
        hit_bonus: crate::modifiers::combat_field_bonus(
            ctx,
            attacker.guid,
            crate::spell::COMBAT_HIT,
        ) + crate::items::equipped_stat_bonus(
            ctx,
            attacker.guid,
            crate::items::EquipStat::Hit,
        ),
        crit_modifier: header.as_ref().map_or((0, 0), |hdr| {
            crate::spell::spell_mod(ctx, attacker.guid, SPELLMOD_OP_CRITICAL_CHANCE, hdr)
        }),
        attack_type,
        spell,
        attacker_is_creature: !attacker.is_player(),
        attacker_can_glance: character_controls(ctx, attacker) && !character_controls(ctx, target),
        target_faces_attacker,
        target_standing: target.is_standing_up(),
        no_parry: flags.as_ref().is_some_and(|flags| flags.no_parry),
        no_block: flags.as_ref().is_some_and(|flags| flags.no_block),
        nonphysical_creature_swing: !attacker.is_player()
            && attacker.melee_school_mask() != crate::spell::SCHOOL_MASK_PHYSICAL,
    })
}

pub(super) fn character_controls(_ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    controlled_by_character(unit)
}

// Unit.h:1232-1233 checks the direct GUID even when its owner is absent.
// Creature charm stores the charmer in owner_guid.
fn controlled_by_character(unit: &WorldEntity) -> bool {
    unit.is_player() || unit.has_character_owner()
}

fn creature_crushing_bp(
    attacker: &WorldEntity,
    maximum: i32,
    defense: i32,
    defense_maximum: i32,
    guardian: impl FnOnce() -> bool,
) -> u32 {
    use lyracore_shared::constants::creature_traits::{ALWAYS_CRUSH, NO_CRUSHING_BLOWS};

    if attacker.is_player()
        || attacker.has_trait(NO_CRUSHING_BLOWS)
        || crate::creatures::pet::is_pet(attacker.guid, attacker.owner_guid, guardian)
    {
        0
    } else if attacker.has_trait(ALWAYS_CRUSH) {
        // Crushing is the last band, after crit and all active defenses.
        10_000
    } else {
        crushing_chance_bp(maximum, defense, defense_maximum)
    }
}

fn learned_defense(ctx: &ReducerContext, guid: u64, kind: u8) -> bool {
    ctx.db
        .game_spell_effect()
        .by_kind()
        .filter(kind)
        .any(|effect| crate::spell::knows_active_spell(ctx, guid, effect.spell_id))
}

fn has_parry_weapon(ctx: &ReducerContext, guid: u64) -> bool {
    use crate::spell::chance_on_hit::{holds_weapon, weapon_in_slot};
    use lyracore_shared::constants::starter_item::MAINHAND_SLOT;

    let profile = crate::form::combat_profile(ctx, guid);
    [MAINHAND_SLOT, crate::items::equip_slot::OFFHAND]
        .into_iter()
        .any(|slot| {
            holds_weapon(profile, slot, || crate::spell::is_disarmed(ctx, guid))
                && weapon_in_slot(ctx, guid, slot).is_some()
        })
}

// Player::Update*Percentage checks learned abilities. Temporary attack-table
// restrictions (casting, facing, weapon and shield state) do not change these fields.
pub(crate) fn sheet_avoidance(
    ctx: &ReducerContext,
    target: &WorldEntity,
    agility: u32,
) -> (f32, f32, f32) {
    use crate::items::EquipStat;
    use crate::spell::{COMBAT_BLOCK, COMBAT_DODGE, COMBAT_PARRY};
    use lyracore_shared::spell::taxonomy::{E_BLOCK, E_PARRY};
    let delta = i64::from(crate::skill::effective_defense_skill(ctx, target))
        - i64::from(crate::skill::skill_cap_for_level(target.level));
    let bonus = |field, gear| {
        crate::modifiers::combat_field_bonus(ctx, target.guid, field)
            .saturating_add(crate::items::equipped_stat_bonus(ctx, target.guid, gear))
    };
    let learned = |kind, field, gear| {
        if learned_defense(ctx, target.guid, kind) {
            (5.0 + delta as f32 * 0.04 + bonus(field, gear) as f32 / 100.0).max(0.0)
        } else {
            0.0
        }
    };
    (
        super::tables::dodge_percent(
            agility,
            target.class(),
            crate::stats::dodge_per_agility_for(ctx, target.class(), target.level),
            delta,
            bonus(COMBAT_DODGE, EquipStat::Dodge),
        ),
        learned(E_PARRY, COMBAT_PARRY, EquipStat::Parry),
        learned(E_BLOCK, COMBAT_BLOCK, EquipStat::Block),
    )
}

// vmangos GetUnitDodgeChance, GetUnitParryChance and GetUnitBlockChance.
fn defense_chances(ctx: &ReducerContext, target: &WorldEntity) -> (u32, u32, u32) {
    use crate::items::EquipStat;
    use crate::spell::{COMBAT_BLOCK, COMBAT_DODGE, COMBAT_PARRY};
    use lyracore_shared::spell::taxonomy::{E_BLOCK, E_PARRY};

    let target_is_character = target.is_player();
    let totem = !target_is_character
        && ctx
            .db
            .game_creature_template()
            .entry()
            .find(target.entry)
            .is_some_and(|template| {
                template.creature_type == lyracore_shared::spell::taxonomy::TOTEM_TYPE
            });
    if totem
        || crate::spell::is_stunned(ctx, target.guid)
        || crate::spell::is_non_melee_spell_casting(ctx, target.guid)
    {
        return (0, 0, 0);
    }
    let bonus = |field, gear| {
        crate::modifiers::combat_field_bonus(ctx, target.guid, field)
            .saturating_add(crate::items::equipped_stat_bonus(ctx, target.guid, gear))
    };
    let defense_delta = if target_is_character {
        i64::from(crate::skill::effective_defense_skill(ctx, target))
            - i64::from(crate::skill::skill_cap_for_level(target.level))
    } else {
        0
    };
    let band = |base: u32, bonus: i32| {
        (i64::from(base) + i64::from(bonus) + defense_delta * 4).clamp(0, 10_000) as u32
    };
    let dodge_bonus = bonus(COMBAT_DODGE, EquipStat::Dodge);
    let dodge = if target_is_character {
        dodge_chance_bp(
            crate::modifiers::effective_stat(ctx, target, crate::spell::STAT_AGI),
            target.class(),
            crate::stats::dodge_per_agility_for(ctx, target.class(), target.level),
            defense_delta,
            dodge_bonus,
        )
    } else {
        band(500, dodge_bonus)
    };
    let parry = if !target_is_character
        || (learned_defense(ctx, target.guid, E_PARRY) && has_parry_weapon(ctx, target.guid))
    {
        band(PARRY_BP, bonus(COMBAT_PARRY, EquipStat::Parry))
    } else {
        0
    };
    let block = if !target_is_character
        || (target.unit_bytes_2 as u8 != lyracore_shared::constants::sheath_state::UNARMED
            && learned_defense(ctx, target.guid, E_BLOCK)
            && !crate::form::combat_profile(ctx, target.guid).is_natural()
            && equipped_shield_block(ctx, target) > 0)
    {
        band(BLOCK_BP, bonus(COMBAT_BLOCK, EquipStat::Block))
    } else {
        0
    };
    (dodge, parry, block)
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUEUED: DeliveredSpell = DeliveredSpell {
        spell_id: 0,
        next_melee_swing: true,
        always_hit: false,
        cannot_crit: false,
        cast_by_unowned_creature: false,
        no_active_defense: false,
        completely_blocked: false,
        level_skill: false,
        school_mask: 1,
    };
    const CAST: DeliveredSpell = DeliveredSpell {
        spell_id: 0,
        next_melee_swing: false,
        always_hit: false,
        cannot_crit: false,
        cast_by_unowned_creature: false,
        no_active_defense: false,
        completely_blocked: false,
        level_skill: false,
        school_mask: 1,
    };

    fn facts(weapon: i32, maximum: i32, defense: i32, level: u32, hit: i32) -> AttackFacts {
        AttackFacts {
            skills: Skills {
                weapon,
                block_weapon: weapon,
                maximum,
                defense,
                defense_maximum: level as i32 * 5,
                target_level: level,
                target_is_character: false,
            },
            base: BaseChances {
                miss: 500,
                mechanic_resist: 0,
                dodge: 500,
                parry: 500,
                block: 500,
                crit_percent: 5.0,
                school_crit_percent: 0.0,
                crushing: 0,
            },
            target_chances: TargetChances::default(),
            hit_bonus: hit,
            crit_modifier: (0, 0),
            attack_type: AttackType::Melee,
            spell: None,
            attacker_is_creature: false,
            attacker_can_glance: true,
            target_faces_attacker: true,
            target_standing: true,
            no_parry: false,
            no_block: false,
            nonphysical_creature_swing: false,
        }
    }

    fn level_60() -> AttackFacts {
        facts(300, 300, 300, 60, 0)
    }

    fn level_63() -> AttackFacts {
        facts(300, 300, 315, 63, 0)
    }

    // Every possible draw, in table order, with the remainder counted as normal.
    fn sweep(facts: &AttackFacts) -> [u32; 8] {
        let table = attack_table(facts);
        let mut counts = [0; 8];
        for roll in 0..10_000 {
            let index = match table.outcome(roll) {
                AttackOutcome::Miss => 0,
                AttackOutcome::Dodge => 1,
                AttackOutcome::Parry => 2,
                AttackOutcome::Glancing => 3,
                AttackOutcome::Block => 4,
                AttackOutcome::Crit => 5,
                AttackOutcome::Crushing => 6,
                AttackOutcome::Normal => 7,
                other => panic!("unexpected outcome {other:?} at {roll}"),
            };
            counts[index] += 1;
        }
        counts
    }

    fn skilled_attack(rank: u16, temporary: i16, permanent: i16) -> AttackFacts {
        let weapon = i32::from(crate::skill::skill_with_bonuses(rank, temporary, permanent));
        let mut attack = facts(weapon, 300, 315, 63, 0);
        attack.base.crit_percent =
            super::super::tables::sheet_crit_percent(100, 3, 60, Some(20.0), weapon, 300, 0);
        attack
    }

    #[test]
    fn skill_bonuses_change_hit_and_sheet_crit_but_leave_glancing_capped() {
        // SpellCaster.cpp:116-140, 390-400, 629-644. Crossing -10 restores +1% hit.
        let mut below = skilled_attack(300, 2, 2);
        below.hit_bonus = 100;
        assert_eq!(sweep(&below), [720, 610, 1400, 4000, 500, 215, 0, 2555]);
        let mut at = skilled_attack(300, 2, 3);
        at.hit_bonus = 100;
        assert_eq!(sweep(&at), [500, 600, 1400, 4000, 500, 219, 0, 2781]);
    }

    #[test]
    fn bow_and_crossbow_roll_their_own_ranks_and_bonuses() {
        use crate::skill::{skill_line, weapon_subclass_to_skill_line};
        let shoot = |subclass| {
            let mut shot = match weapon_subclass_to_skill_line(subclass) {
                skill_line::BOW => skilled_attack(290, 5, 0),
                skill_line::CROSSBOW => skilled_attack(300, 0, 5),
                line => panic!("unexpected skill {line}"),
            };
            shot.attack_type = AttackType::Ranged;
            sweep(&shot)
        };
        assert_eq!(shoot(2), [900, 0, 0, 0, 0, 80, 0, 9020]);
        assert_eq!(shoot(18), [600, 0, 0, 0, 0, 219, 0, 9181]);
    }

    #[test]
    fn only_character_controlled_attackers_glance_against_uncontrolled_creatures() {
        use lyracore_shared::{constants::type_mask::PLAYER_BIT, guid};
        let mut player = WorldEntity::blank(1, 0, 0, [0.0; 4]);
        player.type_mask |= PLAYER_BIT;
        let mut pet = WorldEntity::blank(guid::character_pet(1), 0, 0, [0.0; 4]);
        pet.owner_guid = player.guid;
        let wild = WorldEntity::blank(guid::creature(1, 2), 0, 0, [0.0; 4]);
        let mut summon = WorldEntity::blank(guid::creature(1, 3), 0, 0, [0.0; 4]);
        summon.owner_guid = pet.guid;
        // SpellCaster.cpp:548 checks the direct controller on both sides.
        let swing = |attacker: &WorldEntity, target: &WorldEntity| {
            let mut attack = level_60();
            attack.attacker_is_creature = !attacker.is_player();
            attack.attacker_can_glance =
                controlled_by_character(attacker) && !controlled_by_character(target);
            sweep(&attack)
        };
        let glances = [500, 500, 500, 1000, 500, 500, 0, 6500];
        let ordinary = [500, 500, 500, 0, 500, 500, 0, 7500];
        assert_eq!(swing(&player, &wild), glances);
        assert_eq!(swing(&pet, &wild), glances);
        assert_eq!(swing(&pet, &summon), glances);
        assert_eq!(swing(&summon, &wild), ordinary);
        assert_eq!(swing(&player, &pet), ordinary);
        assert_eq!(swing(&wild, &pet), ordinary);
    }

    #[test]
    fn target_hit_and_crit_auras_select_the_weapon_and_stack_after_hit_suppression() {
        use crate::modifiers::AuraAmount;
        use lyracore_shared::spell::taxonomy::A_FLAG;
        let aura = |p1, amount, stacks| AuraAmount {
            kind: A_FLAG,
            parameter: 0,
            p1,
            amount,
            stacks,
        };
        let auras = [
            aura(184, 1, 2),
            aura(185, -1, 1),
            aura(187, 3, 1),
            aura(188, -1, 1),
            aura(186, 100, 1), // spell hit
            AuraAmount {
                kind: 0,
                ..aura(184, 100, 1)
            },
        ];
        let roll = |attack_type, spell| {
            let mut attack = level_63();
            attack.attack_type = attack_type;
            attack.spell = spell;
            attack.target_chances = target_chances(attack_type, spell, auras.into_iter());
            sweep(&attack)
        };
        for hand in [AttackType::Melee, AttackType::OffHand] {
            assert_eq!(roll(hand, None), [600, 650, 1400, 4000, 500, 500, 0, 2350]);
        }
        assert_eq!(
            roll(AttackType::Ranged, None),
            [900, 0, 0, 0, 0, 100, 0, 9000]
        );
        let hammer = DeliveredSpell {
            spell_id: 24239,
            ..CAST
        };
        assert_eq!(
            roll(AttackType::Ranged, Some(hammer)),
            [900, 0, 0, 0, 0, 500, 0, 8600]
        );

        // A negative target modifier must survive until after the positive skill bonus.
        let mut skilled = facts(310, 300, 300, 60, 0);
        skilled.target_chances =
            target_chances(AttackType::Melee, None, [aura(187, -6, 1)].into_iter());
        assert_eq!(sweep(&skilled), [400, 400, 500, 1000, 400, 0, 0, 7300]);
    }

    fn bands(t: AttackTable) -> [u32; 8] {
        [
            t.miss,
            t.dodge,
            t.parry,
            t.glancing,
            t.block,
            t.crit,
            t.crushing,
            t.partial_block,
        ]
    }

    #[test]
    fn weapon_spell_resistance_overlaps_the_next_band_without_moving_it() {
        for attack_type in [AttackType::Melee, AttackType::Ranged] {
            let mut facts = level_60();
            facts.attack_type = attack_type;
            facts.spell = Some(CAST);
            facts.base.mechanic_resist = 300;
            let table = attack_table(&facts);
            let next = if attack_type == AttackType::Melee {
                AttackOutcome::Dodge
            } else {
                AttackOutcome::Crit
            };
            assert_eq!(table.outcome(499), AttackOutcome::Miss);
            assert_eq!(table.outcome(500), AttackOutcome::Resist);
            assert_eq!(table.outcome(799), AttackOutcome::Resist);
            assert_eq!(table.outcome(800), next);
            assert_ne!(table.outcome(1000), next);
        }
        assert!(AttackOutcome::Resist.refuses_spell());
    }

    #[test]
    fn the_table_walks_miss_dodge_parry_glancing_block_crit_crushing_then_hit() {
        let table = AttackTable {
            miss: 100,
            mechanic_resist: 0,
            dodge: 100,
            parry: 100,
            glancing: 100,
            block: 100,
            crit: 100,
            crushing: 100,
            partial_block: 5_000,
            glancing_difference: 0,
        };
        let walked = [0, 99, 100, 200, 300, 400, 500, 600, 700, 9_999].map(|r| table.outcome(r));
        assert_eq!(
            walked,
            [
                AttackOutcome::Miss,
                AttackOutcome::Miss,
                AttackOutcome::Dodge,
                AttackOutcome::Parry,
                AttackOutcome::Glancing,
                AttackOutcome::Block,
                AttackOutcome::Crit,
                AttackOutcome::Crushing,
                AttackOutcome::Normal,
                AttackOutcome::Normal,
            ]
        );
    }

    #[test]
    fn melee_miss_truncates_after_level_scaling_and_hit_suppression() {
        // SpellCaster.cpp:336-425,465. The level-nine result is 4.9499998%.
        for (skill, level, player, hit, expected) in [
            (40, 9, false, 0, 494),
            (45, 10, false, 0, 550),
            (300, 62, false, 100, 500),
            (299, 62, false, 100, 720),
            (300, 63, false, 100, 800),
            (300, 63, true, 100, 560),
            (303, 60, false, 0, 469),
            (307, 60, true, 0, 471),
            (300, 1, false, 0, 0),
            (5, 60, false, 0, 6000),
        ] {
            let mut attack = facts(skill, skill, level * 5, level as u32, hit);
            attack.skills.target_is_character = player;
            assert_eq!(
                attack_table(&attack).miss,
                expected,
                "skill {skill}, level {level}"
            );
        }
    }

    #[test]
    fn white_melee_intervals_follow_skill_caps_and_low_level_rules() {
        assert_eq!(
            bands(attack_table(&level_60())),
            [500, 500, 500, 1000, 500, 500, 0, 0]
        );
        assert_eq!(
            bands(attack_table(&level_63())),
            [800, 650, 1400, 4000, 500, 200, 0, 0]
        );
        let trained = attack_table(&facts(305, 300, 315, 63, 100));
        assert_eq!(
            [trained.miss, trained.parry, trained.glancing, trained.crit],
            [500, 1400, 4000, 200]
        );
        let low = attack_table(&facts(25, 25, 25, 5, 0));
        assert_eq!(
            [low.miss, low.dodge, low.parry, low.glancing, low.block],
            [250, 250, 250, 1000, 250]
        );
        assert_eq!(
            bands(attack_table(&facts(310, 300, 300, 60, 0))),
            [400, 400, 500, 1000, 400, 540, 0, 0]
        );
    }

    // SpellCaster.cpp:463, 534-565. Sweep urand(0,9999) with equal skills,
    // standing targets and 5% base defenses. Only a creature can dodge from behind.
    #[test]
    fn both_white_hands_sweep_every_front_and_rear_defense_band() {
        for hand in [AttackType::Melee, AttackType::OffHand] {
            for (player, front, rear) in [
                (
                    true,
                    [2400, 500, 500, 0, 500, 500, 0, 5600],
                    [2400, 0, 0, 0, 0, 500, 0, 7100],
                ),
                (
                    false,
                    [2400, 500, 500, 1000, 500, 500, 0, 4600],
                    [2400, 500, 0, 1000, 0, 500, 0, 5600],
                ),
            ] {
                let mut attack = level_60();
                attack.attack_type = hand;
                attack.base.miss = base_miss_bp(hand, None, true, || false);
                attack.skills.target_is_character = player;
                attack.attacker_can_glance = !player;
                assert_eq!(sweep(&attack), front);
                attack.target_faces_attacker = false;
                assert_eq!(sweep(&attack), rear);
            }
        }
    }

    // GetMeleeMissChance, SpellCaster.cpp:336-425. At -15 skill the 3%
    // surcharge applies before hit, and the first point of hit is ignored.
    #[test]
    fn dual_wield_adds_nineteen_points_only_to_unreserved_white_swings() {
        for hand in [AttackType::Melee, AttackType::OffHand] {
            let mut attack = level_63();
            attack.attack_type = hand;
            attack.hit_bonus = 300;
            attack.base.miss = base_miss_bp(hand, None, true, || false);
            assert_eq!(sweep(&attack)[0], 2500);
            attack.base.miss = base_miss_bp(hand, None, true, || true);
            assert_eq!(sweep(&attack)[0], 600);
            assert_eq!(base_miss_bp(hand, Some(QUEUED), true, || false), 500);
        }
        assert_eq!(base_miss_bp(AttackType::Ranged, None, true, || false), 500);
        assert_eq!(base_miss_bp(AttackType::Melee, None, false, || false), 500);
        let mut creature = level_60();
        creature.attacker_is_creature = true;
        creature.attacker_can_glance = false;
        creature.skills.target_is_character = true;
        creature.base.miss = base_miss_bp(AttackType::Melee, None, true, || false);
        assert_eq!(sweep(&creature)[0], 2400);
        creature.target_faces_attacker = false;
        assert_eq!(sweep(&creature), [2400, 0, 0, 0, 0, 500, 0, 7100]);
    }

    #[test]
    fn rear_offhand_rolls_keep_dual_wield_miss_and_skip_parry_and_block() {
        let mut off = level_63();
        off.attack_type = AttackType::OffHand;
        off.base.miss = DUAL_WIELD_MISS_BP;
        off.target_faces_attacker = false;
        let table = attack_table(&off);
        assert_eq!(bands(table), [2700, 650, 0, 4000, 0, 200, 0, 0]);
        assert_eq!(table.outcome(2699), AttackOutcome::Miss);
        assert_eq!(table.outcome(2700), AttackOutcome::Dodge);
        assert_eq!(table.outcome(3350), AttackOutcome::Glancing);
    }

    #[test]
    fn weapon_skill_bonus_crosses_the_ten_point_miss_threshold_for_ranged_attacks() {
        let mut shot = level_63();
        shot.attack_type = AttackType::Ranged;
        shot.hit_bonus = 100;
        shot.skills.weapon += 4;
        assert_eq!(attack_table(&shot).miss, 720);
        shot.skills.weapon += 1;
        let table = attack_table(&shot);
        assert_eq!(table.miss, 500);
        assert_eq!(table.crit, 200);
    }

    #[test]
    fn off_hand_bands_use_the_swinging_weapon_and_glancing_damage_uses_uncapped_skill() {
        let mut off = facts(310, 300, 300, 60, 0);
        off.attack_type = AttackType::OffHand;
        off.skills.block_weapon = 250;
        let table = attack_table(&off);
        assert_eq!([table.miss, table.dodge, table.block], [400, 400, 400]);
        assert_eq!(table.glancing, 1000);
        assert_eq!(table.glancing_difference, -10);
    }

    #[test]
    fn melee_crit_applies_defense_in_percent_before_truncating() {
        // Unit.cpp:2586-2594. Creature penalties cap weapon skill unless it beats defense.
        for (weapon, defense, player, expected) in [
            (300, 295, false, 520),
            (300, 300, false, 500),
            (300, 304, false, 419),
            (300, 310, false, 300),
            (305, 315, false, 200),
            (315, 315, false, 200),
            (316, 315, false, 504),
            (300, 325, false, 0),
            (300, 315, true, 440),
            (300, 320, true, 419),
        ] {
            let mut attack = facts(weapon, 300, defense, defense as u32 / 5, 0);
            attack.skills.target_is_character = player;
            assert_eq!(
                attack_table(&attack).crit,
                expected,
                "skill {weapon}, defense {defense}"
            );
        }
    }

    #[test]
    fn character_defenders_use_four_basis_points_per_skill() {
        let mut duel = facts(315, 315, 300, 60, 0);
        duel.skills.defense_maximum = 300;
        duel.skills.target_is_character = true;
        duel.attacker_can_glance = false;
        assert_eq!(
            bands(attack_table(&duel)),
            [440, 440, 440, 0, 440, 560, 0, 0]
        );
    }

    #[test]
    fn a_queued_strike_keeps_glancing_and_crushing_and_rolls_its_block_after_the_table() {
        let mut strike = level_63();
        strike.base.crushing = 1500;
        strike.spell = Some(QUEUED);
        assert_eq!(
            bands(attack_table(&strike)),
            [800, 650, 1400, 4000, 0, 200, 1500, 500]
        );
    }

    #[test]
    fn a_cast_melee_spell_neither_glances_nor_crushes_nor_blocks_in_the_table() {
        let mut cast = level_63();
        cast.base.crushing = 1500;
        cast.spell = Some(CAST);
        assert_eq!(
            bands(attack_table(&cast)),
            [800, 650, 1400, 0, 0, 200, 0, 500]
        );
    }

    #[test]
    fn an_always_hit_spell_cannot_miss_but_can_still_be_dodged() {
        let mut cast = level_63();
        cast.spell = Some(DeliveredSpell {
            always_hit: true,
            ..CAST
        });
        let table = attack_table(&cast);
        assert_eq!([table.miss, table.dodge], [0, 650]);
    }

    #[test]
    fn a_spell_with_no_active_defense_is_never_dodged_or_parried() {
        let mut cast = level_63();
        cast.spell = Some(DeliveredSpell {
            no_active_defense: true,
            ..CAST
        });
        let table = attack_table(&cast);
        assert_eq!([table.miss, table.dodge, table.parry], [800, 0, 0]);
        assert_eq!(table.partial_block, 0);
    }

    #[test]
    fn hammer_ranks_take_melee_crit_on_the_ranged_table() {
        for id in [24239, 24274, 24275] {
            assert!(DeliveredSpell::cast(&Spell::blank(id, "Hammer")).uses_melee_crit());
        }
        assert!(!DeliveredSpell::cast(&Spell::blank(75, "Auto Shot")).uses_melee_crit());
    }

    #[test]
    fn a_spell_that_is_no_weapon_spell_rolls_the_maximum_skill_for_its_level() {
        let hammer = Spell {
            cast_flags: crate::spell::CAST_FLAG_LEVEL_SKILL,
            ..Spell::blank(24239, "Hammer of Wrath")
        };
        let hammer = DeliveredSpell::cast(&hammer);
        assert!(hammer.level_skill);
        assert_eq!(rolled_skill(Some(hammer), 0, 300), 300);
        assert_eq!(rolled_skill(Some(CAST), 250, 300), 250);
        assert_eq!(rolled_skill(None, 250, 300), 250);
        let mut cast = facts(290, 300, 300, 60, 0);
        cast.spell = Some(hammer);
        let table = attack_table(&cast);
        assert_eq!([table.miss, table.dodge, table.crit], [500, 500, 300]);
    }

    #[test]
    fn weapon_spell_school_crit_survives_the_defense_floor() {
        for (level, expected) in [(64, 300), (65, 200), (66, 200)] {
            let mut attack = facts(300, 300, level * 5, level as u32, 0);
            attack.spell = Some(CAST);
            attack.base.school_crit_percent = 2.0;
            assert_eq!(attack_table(&attack).crit, expected);
        }
    }

    #[test]
    fn a_crit_chance_modifier_changes_a_spells_crit_band_after_the_skill_bonus() {
        let mut cold_blood = level_60();
        cold_blood.spell = Some(CAST);
        cold_blood.crit_modifier = (100, 0);
        assert_eq!(attack_table(&cold_blood).crit, 10_500);
        let mut percent = level_63();
        percent.spell = Some(CAST);
        percent.crit_modifier = (0, 50);
        assert_eq!(attack_table(&percent).crit, 300);
        let mut truncated = level_60();
        truncated.spell = Some(CAST);
        truncated.base.crit_percent = 5.25;
        truncated.crit_modifier = (0, 10);
        assert_eq!(
            attack_table(&truncated).crit,
            577,
            "5.775% truncates to 577 bp"
        );
    }

    #[test]
    fn a_creature_crits_with_a_spell_only_when_a_player_owns_it() {
        let creature = WorldEntity::blank(2, 0, 0, [0.0; 4]);
        assert!(CAST.cast_by(&creature).cast_by_unowned_creature);
        let pet = WorldEntity {
            owner_guid: 1,
            ..WorldEntity::blank(3, 0, 0, [0.0; 4])
        };
        assert!(!CAST.cast_by(&pet).cast_by_unowned_creature);
        let mut cast = level_63();
        cast.spell = Some(CAST.cast_by(&creature));
        assert_eq!(attack_table(&cast).crit, 0);
    }

    #[test]
    fn a_cannot_crit_spell_has_no_crit_band() {
        let mut strike = level_60();
        strike.spell = Some(DeliveredSpell {
            cannot_crit: true,
            ..QUEUED
        });
        assert_eq!(attack_table(&strike).crit, 0);
    }

    #[test]
    fn a_ranged_attack_rolls_only_miss_and_crit_before_its_partial_block() {
        let mut shot = level_63();
        shot.base.crushing = 1500;
        shot.attack_type = AttackType::Ranged;
        assert_eq!(bands(attack_table(&shot)), [800, 0, 0, 0, 0, 200, 0, 500]);
        shot.spell = Some(CAST);
        assert_eq!(bands(attack_table(&shot)), [800, 0, 0, 0, 0, 200, 0, 500]);
    }

    #[test]
    fn a_ranged_attack_blocks_only_a_target_that_faces_it_and_may_block() {
        for spell in [None, Some(CAST)] {
            let mut shot = level_60();
            shot.attack_type = AttackType::Ranged;
            shot.spell = spell;
            shot.target_faces_attacker = false;
            assert_eq!(attack_table(&shot).partial_block, 0);
            shot.target_faces_attacker = true;
            shot.no_block = true;
            assert_eq!(attack_table(&shot).partial_block, 0);
        }
    }

    #[test]
    fn a_ranged_swings_partial_block_follows_the_main_hand_skill() {
        let mut shot = level_60();
        shot.attack_type = AttackType::Ranged;
        shot.skills.target_is_character = true;
        shot.skills.weapon = 250;
        shot.skills.block_weapon = 310;
        // 500 - (310 - 300) * 4 basis points per skill; the 250 ranged skill is not used.
        assert_eq!(attack_table(&shot).partial_block, 460);
    }

    #[test]
    fn behind_a_creature_only_dodge_remains_and_behind_a_character_none_does() {
        let mut behind = level_60();
        behind.target_faces_attacker = false;
        let table = attack_table(&behind);
        assert_eq!([table.dodge, table.parry, table.block], [500, 0, 0]);
        behind.spell = Some(QUEUED);
        assert_eq!(attack_table(&behind).partial_block, 0);
        behind.skills.target_is_character = true;
        assert_eq!(attack_table(&behind).dodge, 0);
    }

    #[test]
    fn a_target_that_is_not_standing_is_never_missed() {
        for spell in [None, Some(QUEUED), Some(CAST)] {
            let mut sitting = level_63();
            sitting.target_standing = false;
            sitting.spell = spell;
            assert_eq!(attack_table(&sitting).miss, 0);
        }
    }

    const COMPLETELY_BLOCKED: DeliveredSpell = DeliveredSpell {
        completely_blocked: true,
        ..CAST
    };

    #[test]
    fn a_completely_blocked_spell_opens_the_block_band_of_a_facing_target() {
        let mut cast = level_63();
        cast.spell = Some(COMPLETELY_BLOCKED);
        assert_eq!(
            bands(attack_table(&cast)),
            [800, 650, 1400, 0, 500, 200, 0, 0]
        );
        cast.target_faces_attacker = false;
        assert_eq!(attack_table(&cast).block, 0);
    }

    #[test]
    fn a_completely_blocked_spell_keeps_its_block_band_closed_where_a_swing_cannot_block() {
        let closed = |change: fn(&mut AttackFacts)| {
            let mut cast = level_63();
            cast.spell = Some(COMPLETELY_BLOCKED);
            change(&mut cast);
            attack_table(&cast).block
        };
        assert_eq!(closed(|cast| cast.no_block = true), 0);
        assert_eq!(closed(|cast| cast.attack_type = AttackType::Ranged), 0);
        assert_eq!(
            closed(|cast| {
                cast.spell = Some(DeliveredSpell {
                    no_active_defense: true,
                    ..COMPLETELY_BLOCKED
                });
            }),
            0
        );
    }

    #[test]
    fn a_completely_blocked_spells_block_is_an_outcome_that_refuses_the_spell() {
        let mut cast = level_63();
        cast.spell = Some(COMPLETELY_BLOCKED);
        let table = attack_table(&cast);
        let block_floor = table.miss + table.dodge + table.parry;
        assert_eq!(table.outcome(block_floor), AttackOutcome::Block);
        assert!(AttackOutcome::Block.refuses_spell());
        assert!(
            !AttackOutcome::Block.is_avoided(),
            "a white swing's block still lands"
        );
    }

    fn sitting_character(attacker_crit: u32) -> AttackFacts {
        let mut sitting = level_60();
        sitting.skills.target_is_character = true;
        sitting.target_standing = false;
        sitting.base.crit_percent = attacker_crit as f32 / 100.0;
        sitting
    }

    #[test]
    fn every_swing_and_weapon_spell_crits_a_sitting_character() {
        for spell in [None, Some(QUEUED), Some(CAST), Some(COMPLETELY_BLOCKED)] {
            let mut sitting = sitting_character(500);
            sitting.spell = spell;
            let table = attack_table(&sitting);
            assert_eq!(bands(table)[..7], [0, 0, 0, 0, 0, 10_000, 0]);
            assert_eq!(table.outcome(9_999), AttackOutcome::Crit);
        }
    }

    #[test]
    fn a_sitting_character_is_crit_without_crit_chance_only_by_a_creature() {
        let mut player = sitting_character(0);
        player.skills.weapon = 290;
        assert_eq!(attack_table(&player).crit, 0);
        assert_eq!(attack_table(&player).outcome(9_999), AttackOutcome::Normal);
        player.spell = Some(CAST);
        assert_eq!(
            attack_table(&player).crit,
            10_000,
            "vmangos gives a weapon Spell 100% crit chance against a sitting Character"
        );
        let mut creature = sitting_character(0);
        creature.skills.weapon = 290;
        creature.attacker_is_creature = true;
        assert_eq!(attack_table(&creature).crit, 10_000);
        creature.spell = Some(DeliveredSpell {
            cast_by_unowned_creature: true,
            ..CAST
        });
        assert_eq!(
            attack_table(&creature).crit,
            10_000,
            "vmangos skips the crit chance test for a creature, whose spells have none"
        );
    }

    #[test]
    fn a_spell_that_cannot_crit_or_a_sitting_creature_is_not_crit_by_the_stand_state() {
        let mut sitting = sitting_character(500);
        sitting.attacker_is_creature = true;
        sitting.spell = Some(DeliveredSpell {
            cannot_crit: true,
            ..CAST
        });
        assert_eq!(attack_table(&sitting).crit, 0);
        let mut creature = sitting_character(500);
        creature.skills.target_is_character = false;
        let table = attack_table(&creature);
        assert_eq!([table.miss, table.crit], [0, 500]);
    }

    fn effect(kind: u8) -> SpellEffect {
        SpellEffect {
            kind,
            ..SpellEffect::blank(7386, 0)
        }
    }

    #[test]
    fn a_cast_spell_crits_only_through_an_effect_that_deals_or_heals_an_amount() {
        use crate::spell::{A_MOD_RESISTANCE, E_ADD_COMBO, E_DAMAGE, E_INTERRUPT, E_WEAPON_STRIKE};
        let sunder_armor = CAST.crits_through(&[effect(A_MOD_RESISTANCE), effect(E_ADD_COMBO)]);
        assert!(sunder_armor.cannot_crit);
        for crits in [E_DAMAGE, E_WEAPON_STRIKE] {
            assert!(
                !CAST
                    .crits_through(&[effect(E_INTERRUPT), effect(crits)])
                    .cannot_crit
            );
        }
        let flagged = DeliveredSpell {
            cannot_crit: true,
            ..CAST
        };
        assert!(flagged.crits_through(&[effect(E_DAMAGE)]).cannot_crit);
    }

    #[test]
    fn a_spell_without_a_crit_effect_has_no_crit_band_and_no_sitting_crit() {
        use crate::spell::A_MOD_RESISTANCE;
        let sunder_armor = CAST.crits_through(&[effect(A_MOD_RESISTANCE)]);
        let mut standing = level_60();
        standing.spell = Some(sunder_armor);
        assert_eq!(attack_table(&standing).crit, 0);
        let mut sitting = sitting_character(500);
        sitting.spell = Some(sunder_armor);
        let table = attack_table(&sitting);
        assert_eq!(table.crit, 0);
        assert!(table.dodge > 0, "it is still dodged: {table:?}");
    }

    #[test]
    fn a_sitting_characters_crit_keeps_a_spells_partial_block_after_the_table() {
        let mut sitting = sitting_character(500);
        sitting.spell = Some(CAST);
        assert_eq!(attack_table(&sitting).partial_block, 500);
    }

    #[test]
    fn a_creatures_nonphysical_swing_skips_the_table_block() {
        let mut swing = level_60();
        swing.nonphysical_creature_swing = true;
        assert_eq!(attack_table(&swing).block, 0);
        swing.spell = Some(QUEUED);
        assert_eq!(attack_table(&swing).partial_block, 500);
    }

    #[test]
    fn always_crush_takes_only_the_remaining_eligible_swing_rolls() {
        use lyracore_shared::constants::creature_traits::{ALWAYS_CRUSH, NO_CRUSHING_BLOWS};

        let mut creature = WorldEntity::blank(2, 0, 0, [0.0; 4]);
        creature.traits = ALWAYS_CRUSH;
        let mut swing = level_60();
        swing.attacker_can_glance = false;
        swing.base.crushing = creature_crushing_bp(&creature, 300, 300, 300, || false);
        let table = attack_table(&swing);
        assert_eq!(table.outcome(0), AttackOutcome::Miss);
        assert_eq!(table.outcome(1999), AttackOutcome::Block);
        assert_eq!(table.outcome(2499), AttackOutcome::Crit);
        assert_eq!(table.outcome(2500), AttackOutcome::Crushing);
        assert_eq!(table.outcome(9999), AttackOutcome::Crushing);
        swing.spell = Some(QUEUED);
        assert_eq!(attack_table(&swing).outcome(9999), AttackOutcome::Crushing);
        swing.spell = Some(CAST);
        assert_eq!(attack_table(&swing).crushing, 0);
        swing.spell = None;
        swing.attack_type = AttackType::Ranged;
        assert_eq!(attack_table(&swing).crushing, 0);
        creature.owner_guid = 1;
        assert_eq!(creature_crushing_bp(&creature, 315, 300, 300, || true), 0);
        assert_eq!(
            creature_crushing_bp(&creature, 315, 300, 300, || false),
            10_000
        );
        creature.traits |= NO_CRUSHING_BLOWS;
        assert_eq!(creature_crushing_bp(&creature, 315, 300, 300, || false), 0);
    }

    #[test]
    fn creature_flags_remove_parry_and_block() {
        let mut flagged = level_60();
        flagged.no_parry = true;
        flagged.no_block = true;
        let white = attack_table(&flagged);
        assert_eq!([white.parry, white.block], [0, 0]);
        flagged.spell = Some(QUEUED);
        assert_eq!(attack_table(&flagged).partial_block, 0);
    }

    #[test]
    fn the_wire_code_is_the_stored_outcome_value() {
        let outcomes = [
            AttackOutcome::Normal,
            AttackOutcome::Crit,
            AttackOutcome::Miss,
            AttackOutcome::Dodge,
            AttackOutcome::Parry,
            AttackOutcome::Glancing,
            AttackOutcome::Crushing,
            AttackOutcome::Block,
            AttackOutcome::Immune,
            AttackOutcome::Evade,
            AttackOutcome::Resist,
        ];
        assert_eq!(
            outcomes.map(AttackOutcome::wire),
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
        );
    }
}
