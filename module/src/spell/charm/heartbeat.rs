//! vmangos `SpellAuraHolder::CalculateHeartBeat` and `SpellAuraHolder::Update` for a charm.

use spacetimedb::ReducerContext;

use super::{charm_auras, Charm, Hold};
use crate::{game_spell, Aura, Spell, WorldEntity};

/// vmangos gives these two the player-side heartbeat without the flag.
const GNOMISH_MIND_CONTROL_CAP: u32 = 13181;
const RECKLESS_CHARGE: u32 = 13327;
const SPELL_ATTR_HEARTBEAT_RESIST: u32 = 0x4000_0000;
/// vmangos rolls the creature-side heartbeat every 5 s and compares the player-side one on
/// every update; the Module compares it every second.
const CREATURE_SIDE_MS: u32 = 5_000;
const PLAYER_SIDE_MS: u32 = 1_000;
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
    duration_ms > MIN_DURATION_MS
        && (spell.attributes & SPELL_ATTR_HEARTBEAT_RESIST != 0
            || matches!(spell.spell_id, GNOMISH_MIND_CONTROL_CAP | RECKLESS_CHARGE))
}

/// vmangos `SpellInternal::IsPvEHeartBeat` for a charm, which has no fear, root, confuse or
/// pacify effect: the flag alone.
fn has_creature_side(spell: &Spell, duration_ms: u32) -> bool {
    duration_ms > MIN_DURATION_MS && spell.attributes & SPELL_ATTR_HEARTBEAT_RESIST != 0
}

/// vmangos draws the player-side value when the target is a Character or answers to one: one
/// draw of 1 to 10,000 that the rising break chance is compared with while the Aura lasts.
pub(super) fn player_side_draw(ctx: &ReducerContext, unit: &WorldEntity, aura: &Aura) -> u32 {
    let answers_to_a_character = unit.is_player() || unit.has_character_owner();
    let duration_ms = duration_ms(aura);
    if answers_to_a_character
        && spell_of(ctx, aura.spell_id).is_some_and(|s| has_player_side(&s, duration_ms))
    {
        crate::spell::rolls::integer_roll(ctx, unit.guid, 9_999) + 1
    } else {
        0
    }
}

/// The tick period a charm Aura needs: its heartbeat's, or the charmed Character's next action.
fn period_ms(ctx: &ReducerContext, unit: &WorldEntity, charm: &Charm, aura: &Aura) -> Option<u32> {
    if charm.heartbeat_bp != 0 || (unit.is_player() && Hold::of_row(charm) == Hold::Charm) {
        return Some(PLAYER_SIDE_MS);
    }
    let duration_ms = duration_ms(aura);
    (!unit.is_player()
        && spell_of(ctx, aura.spell_id).is_some_and(|s| has_creature_side(&s, duration_ms)))
    .then_some(CREATURE_SIDE_MS)
}

/// Makes the charm Aura tick, so `breaks` and the charmed Character's action run on each tick.
pub(super) fn arm(ctx: &ReducerContext, unit: &WorldEntity, charm: &Charm) {
    let now_micros = crate::time::now_micros(ctx) as i64;
    for mut aura in charm_auras(ctx, unit.guid) {
        if aura.period_ms != 0 {
            continue;
        }
        if let Some(period_ms) = period_ms(ctx, unit, charm, &aura) {
            aura.period_ms = period_ms;
            aura.next_tick_micros = now_micros + i64::from(period_ms) * 1_000;
            aura.update(ctx);
        }
    }
}

/// vmangos `SpellAuraHolder::Update`: the player-side break chance in hundredths of a percent,
/// half at 12 s and all but one percent at 15 s.
fn player_side_chance_bp(elapsed_ms: i64) -> u32 {
    const AVERAGE_BREAK_SECS: f64 = 12.0;
    const MAX_BREAK_SECS: f64 = 15.0;
    let coefficient = (99.0f64).ln() / (MAX_BREAK_SECS - AVERAGE_BREAK_SECS);
    let elapsed = elapsed_ms as f64 / 1_000.0;
    (10_000.0 / (1.0 + (coefficient * (AVERAGE_BREAK_SECS - elapsed)).exp())).round() as u32
}

/// Whether the ticking charm Aura breaks now: the player-side value is compared, the
/// creature-side one rolls the spell's miss chance.
pub(super) fn breaks(ctx: &ReducerContext, charm: &Charm, aura: &Aura, unit: &WorldEntity) -> bool {
    if charm.heartbeat_bp != 0 {
        let elapsed_ms = crate::time::now(ctx)
            .duration_since(aura.applied_at)
            .map_or(0, |elapsed| elapsed.as_millis() as i64);
        return charm.heartbeat_bp <= player_side_chance_bp(elapsed_ms);
    }
    !unit.is_player()
        && spell_of(ctx, aura.spell_id).is_some_and(|spell| {
            has_creature_side(&spell, duration_ms(aura))
                && crate::spell::cast::spell_misses(ctx, aura.level, unit.guid, &spell)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_player_side_chance_is_half_at_twelve_seconds_and_all_but_one_percent_at_fifteen() {
        assert_eq!(player_side_chance_bp(0), 0);
        assert_eq!(player_side_chance_bp(12_000), 5_000);
        assert_eq!(player_side_chance_bp(15_000), 9_900);
        assert_eq!(player_side_chance_bp(9_000), 100);
    }

    #[test]
    fn a_heartbeat_needs_more_than_ten_seconds_and_the_flag_or_one_of_two_spells() {
        let spell = |spell_id, attributes| Spell {
            attributes,
            ..Spell::blank(spell_id, "Fixture")
        };
        let flagged = spell(1098, SPELL_ATTR_HEARTBEAT_RESIST);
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
