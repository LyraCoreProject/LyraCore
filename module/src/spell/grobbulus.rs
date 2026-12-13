//! boss_grobbulus.cpp — Mutating Injection and the growing Poison Cloud.
use spacetimedb::ReducerContext;

use super::{auras_on, scripted_aura, tables::Shed};
use crate::Aura;

const INJECTION: u32 = 28169;
const EXPLOSION: u32 = 28206;
const CLOUD: u32 = 28240;
const CLOUD_AURA: u32 = 28158;
const POISON: u32 = 28241;

pub(super) fn removed(ctx: &ReducerContext, aura: &Aura, cause: Shed) {
    if aura.spell_id == INJECTION {
        injection(
            aura.caster_guid,
            aura.target_guid,
            cause,
            |caster, target, spell, source| {
                scripted_aura::cast(ctx, caster, target, spell, source);
            },
        );
    }
}

fn injection(
    caster: u64,
    target: u64,
    cause: Shed,
    mut cast: impl FnMut(u64, u64, u32, Option<u32>),
) {
    // Only the explosion loses its triggering aura on dispel. Each cast looks
    // up its own caster so the cloud still spawns if Grobbulus is gone.
    cast(
        caster,
        target,
        EXPLOSION,
        (cause != Shed::Dispel).then_some(INJECTION),
    );
    cast(target, target, CLOUD, Some(INJECTION));
}

// The dispel path casts the same spell without its triggering aura.
pub(super) fn explosion_points(spell: u32, index: u8, points: i32, aura_triggered: bool) -> i32 {
    if spell != EXPLOSION || index != 0 {
        return points;
    }
    if aura_triggered {
        (points as f32 * 1.5) as i32
    } else {
        (points as f32 / 1.5) as i32
    }
}

pub(super) fn poison_radius(ctx: &ReducerContext, caster: u64, spell: u32, radius: f32) -> f32 {
    if spell != POISON {
        return radius;
    }
    let Some(aura) = auras_on(ctx, caster).find(|a| a.spell_id == CLOUD_AURA) else {
        return radius;
    };
    let start = aura.applied_at.to_micros_since_unix_epoch();
    let end = aura.expires_at.to_micros_since_unix_epoch();
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    cloud_radius(start, end, now).unwrap_or(radius)
}

fn cloud_radius(start: i64, end: i64, now: i64) -> Option<f32> {
    if end <= start || end == i64::MAX {
        return None;
    }
    let elapsed = now.clamp(start, end).abs_diff(start);
    Some(2.0 + 18.0 * elapsed as f32 / end.abs_diff(start) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutagen_scales_only_the_first_damage_effect_before_mitigation() {
        assert_eq!(explosion_points(EXPLOSION, 0, 3001, true), 4501);
        assert_eq!(explosion_points(EXPLOSION, 0, 3001, false), 2000);
        assert_eq!(explosion_points(EXPLOSION, 1, 3001, true), 3001);
        assert_eq!(explosion_points(POISON, 0, 3001, false), 3001);
    }

    #[test]
    fn injection_removal_explodes_then_summons_even_when_dispelled() {
        for (cause, source) in [
            (Shed::Expiry, Some(28169)),
            (Shed::Death, Some(28169)),
            (Shed::Dispel, None),
        ] {
            let mut casts = Vec::new();
            injection(11, 22, cause, |caster, target, spell, aura| {
                casts.push((caster, target, spell, aura));
            });
            assert_eq!(
                casts,
                [(11, 22, 28206, source), (22, 22, 28240, Some(28169))]
            );
        }
    }

    #[test]
    fn poison_grows_with_the_cloud_aura_only() {
        let start = 9_000_000;
        let end = start + 60_000_000;
        assert_eq!(cloud_radius(start, end, start), Some(2.0));
        assert_eq!(cloud_radius(start, end, start + 30_000_000), Some(11.0));
        assert_eq!(cloud_radius(start, end, end), Some(20.0));
        assert_eq!(cloud_radius(start, end, end + 1_000_000), Some(20.0));
        assert_eq!(cloud_radius(start, start, start), None);
        assert_eq!(cloud_radius(start, i64::MAX, end), None);
    }
}
