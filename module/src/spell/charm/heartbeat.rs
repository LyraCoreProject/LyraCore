//! vmangos `SpellAuraHolder::CalculateHeartBeat` and `SpellAuraHolder::Update` for a charm.

use lyracore_shared::spell::taxonomy::{A_FLAG, SPELLMOD_OP_RESIST_MISS_CHANCE};
use spacetimedb::ReducerContext;

use super::{charm_auras, game_charm, Charm};
use crate::spell::{rolls, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_BINARY};
use crate::{game_spell, Aura, Spell, WorldEntity};

/// vmangos gives these two the player-side heartbeat without the flag.
const GNOMISH_MIND_CONTROL_CAP: u32 = 13181;
const RECKLESS_CHARGE: u32 = 13327;
const SPELL_ATTR_HEARTBEAT_RESIST: u32 = 0x4000_0000;
/// vmangos rolls the creature-side heartbeat every 5 s and compares the player-side one on
/// every update.
const CREATURE_SIDE_MS: u32 = 5_000;
/// vmangos gives no heartbeat to an Aura of 10 s or less.
const MIN_DURATION_MS: u32 = 10_000;

fn spell_of(ctx: &ReducerContext, spell_id: u32) -> Option<Spell> {
    ctx.db.game_spell().spell_id().find(spell_id)
}

/// vmangos `m_maxDuration`: the Aura's own duration, after diminishing returns; zero for a
/// permanent Aura, which has no heartbeat.
fn duration_ms(aura: &Aura) -> u32 {
    let expires = aura.expires_at.to_micros_since_unix_epoch();
    if expires == i64::MAX {
        return 0;
    }
    let micros = expires.saturating_sub(aura.applied_at.to_micros_since_unix_epoch());
    u32::try_from(micros / 1_000).unwrap_or(u32::MAX)
}

fn has_player_side(spell: &Spell, duration_ms: u32) -> bool {
    spell.negative()
        && duration_ms > MIN_DURATION_MS
        && (spell.attributes & SPELL_ATTR_HEARTBEAT_RESIST != 0
            || matches!(spell.spell_id, GNOMISH_MIND_CONTROL_CAP | RECKLESS_CHARGE))
}

/// vmangos `SpellInternal::IsPvEHeartBeat` for a charm, which has no fear, root, confuse or
/// pacify effect: the flag alone.
fn has_creature_side(spell: &Spell, duration_ms: u32) -> bool {
    spell.negative()
        && duration_ms > MIN_DURATION_MS
        && spell.attributes & SPELL_ATTR_HEARTBEAT_RESIST != 0
}

/// CalculateHeartBeat calls MagicSpellHitChance directly, even for a spell whose initial
/// hit check skips resistance. Only ALWAYS_HIT guarantees a zero miss chance here.
pub(super) fn at_landing(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    caster: &WorldEntity,
    aura: &Aura,
) -> (u32, u32) {
    let Some(spell) = spell_of(ctx, aura.spell_id) else {
        return (0, 0);
    };
    let duration = duration_ms(aura);
    if unit.is_player() {
        return if has_player_side(&spell, duration) {
            let draw = crate::conformance_rolls::draw(
                ctx,
                crate::conformance_rolls::RollStream::Target(unit.guid),
            );
            player_heartbeat(draw, duration, spell.duration_ms)
        } else {
            (0, 0)
        };
    }
    if !has_creature_side(&spell, duration) || spell.cast_flags & CAST_FLAG_ALWAYS_HIT != 0 {
        return (0, 0);
    }
    let caster_level = crate::skill::level_for_opponent(ctx, caster, unit.level);
    let target_level = crate::skill::level_for_opponent(ctx, unit, caster.level);
    let resistance = if spell.cast_flags & CAST_FLAG_BINARY != 0 {
        rolls::resistance_chance(
            crate::modifiers::resistance_bonus(ctx, unit.guid, spell.school_mask),
            caster.level,
            caster_level,
            target_level,
            false,
            false,
        )
    } else {
        0.0
    };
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
        crate::spell::spell_mod(ctx, guid, SPELLMOD_OP_RESIST_MISS_CHANCE, &spell)
    });
    let area = crate::spell::cast::is_area_spell(ctx, spell.spell_id);
    let victim_resist: i64 = crate::spell::auras_on(ctx, unit.guid)
        .filter(|a| a.eff_kind == A_FLAG)
        .map(|a| {
            victim_resistance(
                &spell,
                area,
                a.eff_p1,
                a.eff_p0,
                crate::modifiers::stacked_amount(a.amount, a.stacks),
            )
        })
        .sum();
    let caster_hit: i64 = crate::spell::auras_on(ctx, caster.guid)
        .filter(|a| a.eff_kind == A_FLAG && a.eff_p1 == 55)
        .map(|a| i64::from(crate::modifiers::stacked_amount(a.amount, a.stacks)))
        .sum();
    (
        creature_miss_bp(
            caster_level,
            target_level,
            modifiers,
            victim_resist - caster_hit,
            resistance,
        ),
        CREATURE_SIDE_MS,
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
    (flat, pct): (i32, i32),
    net_resist: i64,
    resistance: f32,
) -> u32 {
    let difference = i64::from(target) - i64::from(caster);
    // The level floor precedes spell modifiers. The 99% cap comes after binary resistance.
    let base = if difference < 3 {
        96 - difference
    } else {
        94 - (difference - 2) * 11
    };
    let hit = (base.max(22) as f32 + flat as f32) * (100.0 + pct as f32) / 100.0;
    let hit = (hit - net_resist as f32) * (1.0 - resistance);
    10_000 - ((hit * 100.0) as u32).clamp(100, 9900)
}

/// Characters run on world updates. Creatures roll every five seconds.
pub(super) fn arm(ctx: &ReducerContext, unit: &WorldEntity, charm: &Charm) {
    if unit.is_player() || charm.heartbeat_bp == 0 {
        return;
    }
    let period_ms = CREATURE_SIDE_MS;
    let now_micros = crate::time::now_micros(ctx) as i64;
    for mut aura in charm_auras(ctx, unit.guid) {
        if aura.period_ms != 0 {
            continue;
        }
        aura.period_ms = period_ms;
        aura.next_tick_micros = now_micros + i64::from(period_ms) * 1_000;
        aura.update(ctx);
    }
}

// rand_norm_f() * 100. A zero draw disables the check. Keep basis points for
// older readers, but compute the deadline before rounding the draw for storage.
fn player_heartbeat(raw: u32, duration: u32, full: u32) -> (u32, u32) {
    if raw == 0 {
        return (0, 0);
    }
    let percent = (raw as f32 / 4_294_967_296.0) * 100.0;
    let bp = f64::from(percent) * 100.0;
    (bp.ceil() as u32, break_deadline(bp, duration, full).max(1))
}

/// Invert SpellAuraHolder::Update's rising chance once, when the Aura lands. Its
/// 50% and 99% points are 12 and 15 seconds, both scaled by diminishing returns.
/// Later channel pushback changes expiry but does not change this rate.
fn player_break_ms(draw_bp: u32, duration: u32, full: u32) -> u32 {
    // Rows without a stored deadline used basis point bins.
    break_deadline(f64::from(draw_bp).min(9_999.5), duration, full)
}

fn break_deadline(draw: f64, duration: u32, full: u32) -> u32 {
    let scale = f64::from(duration) / f64::from(full.max(duration));
    let odds = draw / (10_000.0 - draw);
    let age = 12_000.0 + 3_000.0 * odds.ln() / 99.0_f64.ln();
    (age * scale).ceil() as u32
}

/// Channel range checks can wake the Aura between heartbeats. Only the first pass
/// reaching the deadline gets a roll, even if the scheduler skipped overdue ticks.
pub(super) fn due(ctx: &ReducerContext, charm: &Charm, aura: &Aura) -> Option<u32> {
    if charm.heartbeat_bp == 0 {
        return None;
    }
    let elapsed_ms = crate::time::now(ctx)
        .duration_since(aura.applied_at)
        .map_or(0, |elapsed| elapsed.as_millis() as u32);
    // Before deadlines were stored, only a Character draw could be nonzero.
    let deadline = if charm.heartbeat_due_ms == 0 {
        let duration = duration_ms(aura);
        let full = spell_of(ctx, aura.spell_id).map_or(duration, |spell| spell.duration_ms);
        player_break_ms(charm.heartbeat_bp, duration, full)
    } else {
        charm.heartbeat_due_ms
    };
    (elapsed_ms >= deadline).then_some(elapsed_ms)
}

pub(super) fn creature_breaks(ctx: &ReducerContext, mut charm: Charm, elapsed_ms: u32) -> bool {
    if rolls::integer_roll(ctx, charm.charmed_guid, 10_000) < charm.heartbeat_bp {
        return true;
    }
    charm.heartbeat_due_ms = (elapsed_ms / CREATURE_SIDE_MS + 1).saturating_mul(CREATURE_SIDE_MS);
    ctx.db.game_charm().charmed_guid().update(charm);
    false
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn player_heartbeat_preserves_the_draw_inside_a_basis_point() {
        let sample = |raw| player_heartbeat(raw, 60_000, 60_000);
        assert_eq!(sample(0), (0, 0));
        assert_eq!(sample(1 << 31), (5000, 12_000));
        let (bp, early) = sample(10_000);
        let (later_bp, late) = sample(100_000);
        assert_eq!((bp, later_bp), (1, 1));
        assert!(early < late);
    }

    #[test]
    fn the_player_side_chance_is_half_at_twelve_seconds_and_all_but_one_percent_at_fifteen() {
        let age = |draw| player_break_ms(draw, 60_000, 60_000);
        assert_eq!(age(5_000), 12_000);
        assert_eq!(age(9_900), 15_000);
        assert_eq!(age(100), 9_000);
        assert!(age(1) > 0);
        assert!(age(10_000) > age(9_999));
    }

    #[test]
    fn diminishing_returns_shorten_both_points_of_the_heartbeat_curve() {
        for factor in [1, 2, 4] {
            let age = |draw| player_break_ms(draw, 60_000 / factor, 60_000);
            assert_eq!(age(5_000), 12_000 / factor);
            assert_eq!(age(9_900), 15_000 / factor);
        }
    }

    #[test]
    fn a_heartbeat_needs_more_than_ten_seconds_and_the_flag_or_one_of_two_spells() {
        let spell = |spell_id, attributes| Spell {
            attributes,
            is_negative: true,
            ..Spell::blank(spell_id, "Fixture")
        };
        let flagged = spell(1098, SPELL_ATTR_HEARTBEAT_RESIST);
        let positive = Spell {
            is_negative: false,
            ..spell(1002, SPELL_ATTR_HEARTBEAT_RESIST)
        };
        assert!(!has_player_side(&positive, 60_000));
        assert!(!has_creature_side(&positive, 60_000));
        assert!(has_player_side(&flagged, 300_000));
        assert!(!has_player_side(&flagged, 10_000));
        assert!(!has_player_side(&spell(1098, 0), 300_000));
        assert!(has_player_side(&spell(GNOMISH_MIND_CONTROL_CAP, 0), 20_000));
        assert!(has_player_side(&spell(RECKLESS_CHARGE, 0), 30_000));
        assert!(!has_creature_side(
            &spell(GNOMISH_MIND_CONTROL_CAP, 0),
            20_000
        ));
        assert!(has_creature_side(&flagged, 300_000));
        assert!(!has_creature_side(&flagged, 10_000));
    }
}
