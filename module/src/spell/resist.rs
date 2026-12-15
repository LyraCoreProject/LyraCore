use lyracore_shared::spell::taxonomy::{
    A_FLAG, CAST_FLAG_BINARY, CAST_FLAG_IGNORE_RESISTANCES, RESIST_ARMOR,
    SPELLMOD_OP_RESIST_MISS_CHANCE,
};
use spacetimedb::ReducerContext;

use crate::{game_spell, game_world_entity, Spell, WorldEntity};

// SpellCaster::GetSpellResistChance applies penetration before level resistance. A
// nonnegative school resistance cannot become a vulnerability from penetration.
fn penetrated(base: i32, modifier: i32) -> i32 {
    let result = base.saturating_add(modifier);
    if base >= 0 {
        result.max(0)
    } else {
        result
    }
}

fn penetration(ctx: &ReducerContext, caster: u64, school: u8) -> i32 {
    crate::modifiers::aura_total(ctx, caster, |a| {
        a.eff_kind == super::A_FLAG && a.eff_p1 == 123 && a.eff_p0 & i32::from(school) != 0
    })
}

pub(super) fn resistance_against(
    ctx: &ReducerContext,
    caster: u64,
    target: Option<&crate::WorldEntity>,
    school: u8,
) -> i32 {
    penetrated(
        target.map_or(0, |unit| {
            crate::modifiers::resistance_bonus(ctx, unit, school)
        }),
        penetration(ctx, caster, school),
    )
}

pub(crate) fn armor_against(ctx: &ReducerContext, caster: u64, target: &crate::WorldEntity) -> u32 {
    crate::modifiers::effective_armor(ctx, target).saturating_add_signed(penetration(
        ctx,
        caster,
        RESIST_ARMOR,
    ))
}

#[test]
fn penetration_does_not_create_a_vulnerability_but_can_deepen_one() {
    assert_eq!(penetrated(10, -30), 0);
    assert_eq!(penetrated(50, -30), 20);
    assert_eq!(penetrated(-5, -30), -35);
}

pub(crate) fn apply_resistance(
    ctx: &ReducerContext,
    target_guid: u64,
    caster_guid: u64,
    school_mask: u8,
    dmg: i32,
    spell_id: u32,
) -> i32 {
    let caster_level = ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster_guid)
        .map(|c| c.level)
        .unwrap_or(0);
    resist_magic_damage(
        ctx,
        target_guid,
        school_mask,
        (caster_guid, caster_level),
        dmg,
        spell_id,
        false,
    )
}

pub(crate) fn resist_magic_damage(
    ctx: &ReducerContext,
    target_guid: u64,
    school_mask: u8,
    caster: (u64, u32),
    dmg: i32,
    spell_id: u32,
    periodic: bool,
) -> i32 {
    if dmg <= 0 {
        return dmg;
    }
    let (quarters, dither) =
        resistance_roll(ctx, target_guid, school_mask, caster, spell_id, periodic);
    super::rolls::damage_after_resistance(dmg, quarters, dither)
}

pub(super) fn opponent_levels(
    ctx: &ReducerContext,
    caster: Option<&WorldEntity>,
    level: u32,
    target: Option<&crate::WorldEntity>,
) -> (u32, u32) {
    let Some(unit) = target else {
        return (level, level);
    };
    let caster_level = caster
        .filter(|caster| !caster.is_player())
        .map_or(level, |caster| {
            crate::skill::level_for_opponent(ctx, caster, unit.level)
        });
    (
        caster_level,
        crate::skill::level_for_opponent(ctx, unit, level),
    )
}

pub(super) fn resistance_roll(
    ctx: &ReducerContext,
    target_guid: u64,
    school_mask: u8,
    caster: (u64, u32),
    spell_id: u32,
    periodic: bool,
) -> (i8, u32) {
    if school_mask == 0 || school_mask & RESIST_ARMOR != 0 {
        return (0, 0);
    }
    let flags = ctx
        .db
        .game_spell()
        .spell_id()
        .find(spell_id)
        .map_or(0, |spell| spell.cast_flags);
    if flags & CAST_FLAG_IGNORE_RESISTANCES != 0 {
        return (0, 0);
    }
    let target = ctx.db.game_world_entity().guid().find(target_guid);
    let (guid, level) = caster;
    let caster = ctx.db.game_world_entity().guid().find(guid);
    let (caster_level, target_level) =
        opponent_levels(ctx, caster.as_ref(), level, target.as_ref());
    let chance = super::rolls::resistance_chance(
        resistance_against(ctx, guid, target.as_ref(), school_mask),
        level,
        caster_level,
        target_level,
        target.as_ref().is_some_and(|target| target.is_player()),
        true,
    );
    if flags & CAST_FLAG_BINARY != 0 && chance >= 0.0 {
        return (0, 0);
    }
    let periodic = periodic && !matches!(spell_id, 23461 | 24818 | 25812 | 28531);
    let roll = super::rolls::integer_roll(ctx, target_guid, 99);
    let quarters = super::rolls::resistance_quarters(chance, periodic, roll);
    let dither = crate::conformance_rolls::draw(
        ctx,
        crate::conformance_rolls::RollStream::Target(target_guid),
    );
    (quarters, dither)
}

// MagicSpellHitChance is shared by the initial hit roll and a creature charm heartbeat.
pub(super) fn creature_magic_miss(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    unit: &WorldEntity,
    spell: &Spell,
    caster_level: u32,
    target_level: u32,
    resistance: f32,
) -> u32 {
    // Unit::GetSpellModOwner also gives pets and totems their player's spell modifiers.
    let owner = if caster.is_player() {
        Some(caster.guid)
    } else if caster.has_character_owner()
        && (crate::combat::is_totem(ctx, caster)
            || crate::creatures::pet::is_pet(caster.guid, caster.owner_guid, || {
                crate::creatures::guardian::is_guardian(ctx, caster.guid)
            }))
    {
        Some(caster.owner_guid)
    } else {
        None
    };
    let modifiers = owner.map_or((0, 0), |guid| {
        crate::spell::spell_mod(ctx, guid, SPELLMOD_OP_RESIST_MISS_CHANCE, spell)
    });
    let mut area = None;
    let victim_resist: i64 = crate::spell::auras_on(ctx, unit.guid)
        .filter(|a| a.eff_kind == A_FLAG)
        .map(|a| {
            victim_resistance(
                spell,
                a.eff_p1 == 160
                    && *area.get_or_insert_with(|| {
                        crate::spell::cast::is_area_spell(ctx, spell.spell_id)
                    }),
                a.eff_p1,
                a.eff_p0,
                crate::modifiers::stacked_amount(a.amount, a.stacks),
            )
        })
        .sum();
    let caster_hit = super::bonuses::spell_hit_percent(ctx, caster.guid);
    creature_miss_bp(
        caster_level,
        target_level,
        modifiers,
        victim_resist - caster_hit,
        resistance,
    )
}

// MagicSpellHitChance keeps signed modifiers until the final clamp.
fn victim_resistance(spell: &Spell, area: bool, aura: i32, misc: i32, amount: i32) -> i64 {
    match aura {
        186 if misc & i32::from(spell.school_mask) != 0 => -i64::from(amount),
        160 if area => i64::from(amount),
        117 if spell.mechanic != 0 && misc == i32::from(spell.mechanic) => i64::from(amount),
        178 if misc == i32::from(spell.dispel_type) => i64::from(amount),
        _ => 0,
    }
}

fn creature_miss_bp(
    caster: u32,
    target: u32,
    modifiers: (i32, i32),
    net_resist: i64,
    resistance: f32,
) -> u32 {
    super::rolls::magic_miss_with_modifiers(
        caster, target, false, resistance, net_resist, modifiers,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arcane_focus_and_avoidance_modify_creature_hit_before_binary_resistance() {
        let spell = Spell::blank(1449, "Arcane Explosion");
        let avoidance = victim_resistance(&spell, true, 160, 0, 25);
        // Equal levels give 96% hit. Arcane Focus adds 2, Avoidance removes 25.
        assert_eq!(creature_miss_bp(60, 60, (2, 0), avoidance, 0.0), 2700);
        assert_eq!(creature_miss_bp(60, 60, (2, 0), avoidance, 0.5), 6350);
        assert_eq!(creature_miss_bp(60, 60, (2, 0), 0, 0.0), 200);
    }

    #[test]
    fn heartbeat_matches_school_area_and_dispel_before_binary_resistance() {
        let spell = Spell {
            school_mask: 32,
            dispel_type: 1,
            ..Spell::blank(605, "Mind Control")
        };
        let resist = |area, aura, misc| victim_resistance(&spell, area, aura, misc, 5);
        assert_eq!(resist(false, 186, 36), -5);
        assert_eq!(resist(false, 186, 4), 0);
        assert_eq!(resist(false, 160, 0), 0);
        assert_eq!(resist(true, 160, 0), 5);
        assert_eq!(resist(false, 178, 2), 0);
        assert_eq!(resist(false, 178, 1), 5);
        let net = resist(true, 160, 0) + resist(true, 178, 1) - 4;
        assert_eq!(creature_miss_bp(60, 60, (0, 0), net, 0.5), 5500);
    }

    #[test]
    fn creature_heartbeat_applies_hit_modifiers_before_resistance_and_caps_last() {
        assert_eq!(creature_miss_bp(60, 63, (5, 0), 10, 0.5), 6100);
        assert_eq!(creature_miss_bp(1, 60, (3, 20), -5, 0.0), 6500);
        assert_eq!(creature_miss_bp(60, 1, (0, 0), 0, 0.5), 2250);
        assert_eq!(creature_miss_bp(60, 60, (0, 0), 110, 0.0), 9900);
    }
}
