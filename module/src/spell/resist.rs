use lyracore_shared::spell::taxonomy::{
    CAST_FLAG_BINARY, CAST_FLAG_IGNORE_RESISTANCES, RESIST_ARMOR,
};
use spacetimedb::ReducerContext;

use crate::{game_spell, game_world_entity};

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
    caster_guid: u64,
    level: u32,
    target: Option<&crate::WorldEntity>,
) -> (u32, u32) {
    let Some(unit) = target else {
        return (level, level);
    };
    let caster_level = ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster_guid)
        .filter(|caster| !caster.is_player())
        .map_or(level, |caster| {
            crate::skill::level_for_opponent(ctx, &caster, unit.level)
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
    let (caster_level, target_level) = opponent_levels(ctx, guid, level, target.as_ref());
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
