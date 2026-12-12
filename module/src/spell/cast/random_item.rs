//! vmangos Spell::EffectDummy and the effect-zero hooks in spell_item.cpp.
use lyracore_shared::spell::taxonomy::{E_RESURRECT, E_SCRIPTED};
use spacetimedb::{log, ReducerContext};

use super::resolve::{apply_spell_auras, cast_item_trigger, CastRequest};
use crate::conformance_rolls::{draw, RollStream};
use crate::spell::{rolls::integer_candidate, SpellCastEventKind};
use crate::{game_world_entity, SpellCastEvent, SpellEffect};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Outcome {
    Continue,
    Nothing,
    Cast(u32),
    SelfCast(u32),
    ExtraSelfCast(u32),
    TargetSelfCast(u32),
    Reverse(u32),
    ItemCast(u32),
    ItemSelfCast(u32),
    GrowTarget,
    SelfAura(u32),
    Kalimdor,
}

/// Each draw includes both endpoints. The Gadgetzan failure branch takes a second draw.
fn outcome(
    spell: u32,
    kind: u8,
    index: u8,
    has_item: bool,
    shifted: impl FnOnce() -> bool,
    mut roll: impl FnMut(u32) -> u32,
) -> Outcome {
    use Outcome::*;
    match (spell, kind, index) {
        (8342, E_RESURRECT, 0) if roll(99) < 67 => ItemSelfCast(8338),
        (22999, E_RESURRECT, 0) if roll(99) < 50 => ItemSelfCast(23055),
        (23442, _, 0) => match roll(119) {
            0..=69 => Continue,
            70..=99 => ExtraSelfCast(23445),
            _ => ExtraSelfCast(23449),
        },
        (8344, E_SCRIPTED, _) => match roll(2) {
            0 => Cast(8345),
            1 => Cast(8346),
            _ => TargetSelfCast(8599),
        },
        (13006, E_SCRIPTED, _) => match roll(99) {
            // Party areas centre on the user. A hostile explicit target would fail the ally gate.
            0..=4 => SelfCast(13004),
            5..=9 => SelfCast(13010),
            10..=11 => GrowTarget,
            12..=13 => SelfAura(13010),
            14..=15 => SelfAura(13004),
            _ => Cast(13003),
        },
        (13180, E_SCRIPTED, _) => match roll(5) {
            0 => Nothing,
            1 if shifted() => Nothing,
            1 => Reverse(13181),
            _ => Cast(13181),
        },
        (13120, E_SCRIPTED, _) => match roll(99) {
            0..=9 => Cast(16566),
            10..=19 => Cast(13119),
            _ => Cast(13099),
        },
        (14537, E_SCRIPTED, _) => match roll(99) {
            0..=24 => ItemCast(11921),
            25..=49 => ItemCast(13322),
            50..=69 => ItemCast(21179),
            70..=76 => ItemCast(13323),
            77..=79 => ItemSelfCast(13323),
            80..=94 => ItemCast(25189),
            _ => ItemSelfCast(14642),
        },
        (23074..=23076 | 23133 | 23134, E_SCRIPTED, _) if !has_item => Nothing,
        (23074, E_SCRIPTED, _) => ItemSelfCast(19804),
        (23075, E_SCRIPTED, _) => ItemSelfCast(12749),
        (23076, E_SCRIPTED, _) => ItemSelfCast(4073),
        (23133, E_SCRIPTED, _) => ItemSelfCast(13166),
        (23134, E_SCRIPTED, _) if roll(99) < 10 => Reverse(13261),
        (23134, E_SCRIPTED, _) => ItemSelfCast(13258),
        (23448, E_SCRIPTED, _) => match roll(119) {
            0..=19 => SelfCast(23444),
            20..=99 => SelfCast(23445),
            _ => Nothing,
        },
        (23453, E_SCRIPTED, _) => match roll(99) {
            0..=49 => SelfCast(23441),
            _ if roll(99) < 50 => SelfCast(23446),
            _ => Kalimdor,
        },
        _ => Continue,
    }
}

/// Returns whether the outcome replaces the base effect. Everlook still teleports on malfunction.
pub(super) fn apply(
    ctx: &ReducerContext,
    e: &SpellEffect,
    caster: u64,
    target: u64,
    level: u8,
    item: Option<u64>,
) -> bool {
    use Outcome::*;
    let result = outcome(
        e.spell_id,
        e.kind,
        e.effect_index,
        item.is_some(),
        || {
            ctx.db
                .game_world_entity()
                .guid()
                .find(caster)
                .is_none_or(|unit| unit.form() != 0)
        },
        |max| loop {
            if let Some(value) = integer_candidate(draw(ctx, RollStream::Caster(caster)), max) {
                break value;
            }
        },
    );
    let (from, to, spell, cast_item) = match result {
        Continue => return false,
        Nothing => return true,
        Cast(id) => (caster, target, id, None),
        SelfCast(id) | ExtraSelfCast(id) => (caster, caster, id, None),
        TargetSelfCast(id) => (target, target, id, None),
        Reverse(id) => (target, caster, id, None),
        ItemCast(id) => (caster, target, id, item),
        ItemSelfCast(id) => (caster, caster, id, item),
        GrowTarget | SelfAura(_) => {
            let (unit, id) = if let SelfAura(id) = result {
                (caster, id)
            } else {
                (target, 13004)
            };
            if let Some(recipient) = ctx.db.game_world_entity().guid().find(unit) {
                apply_spell_auras(ctx, id, unit, recipient.level as u8, 1);
                let launch = SpellCastEvent {
                    target_guid: unit,
                    ..SpellCastEvent::signal(ctx, caster, id, SpellCastEventKind::Go)
                };
                crate::native::spell::cast_launch(ctx, &launch, None, &[(unit, 0)], true);
            }
            return true;
        }
        Kalimdor => {
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(caster)
                .is_some_and(|unit| unit.is_player())
            {
                if let Err(err) =
                    crate::world::teleport(ctx, caster, 1, 0, [-7341.38, -3908.11, 150.7, 0.51])
                {
                    log::info!("Gadgetzan transporter teleport failed: {err}");
                }
            }
            return true;
        }
    };
    let level = if from == caster {
        level
    } else if let Some(unit) = ctx.db.game_world_entity().guid().find(from) {
        unit.level as u8
    } else {
        return true;
    };
    let request = CastRequest {
        cast_item,
        ..CastRequest::new(from, spell, level, to)
    };
    if let Err(err) = cast_item_trigger(ctx, &request) {
        log::info!(
            "item spell {} triggered {spell} which did not resolve: {err}",
            e.spell_id
        );
    }
    !matches!(result, ExtraSelfCast(_))
}

#[cfg(test)]
mod tests {
    use super::{
        outcome,
        Outcome::{self, *},
        E_RESURRECT, E_SCRIPTED,
    };

    fn distribution(spell: u32, kind: u8, chances: &[(u32, Outcome)]) {
        let total: u32 = chances.iter().map(|&(count, _)| count).sum();
        let expected = chances
            .iter()
            .flat_map(|&(count, action)| std::iter::repeat_n(action, count as usize));
        for (roll, action) in expected.enumerate() {
            let actual = outcome(
                spell,
                kind,
                0,
                true,
                || false,
                |max| {
                    assert_eq!(max + 1, total);
                    roll as u32
                },
            );
            assert_eq!(actual, action, "spell {spell}, roll {roll}");
        }
    }

    #[test]
    fn only_failed_cables_replace_resurrection() {
        distribution(
            8342,
            E_RESURRECT,
            &[(67, ItemSelfCast(8338)), (33, Continue)],
        );
        distribution(
            22999,
            E_RESURRECT,
            &[(50, ItemSelfCast(23055)), (50, Continue)],
        );
        for (id, index) in [(8342, 1), (22999, 2), (2006, 0)] {
            assert_eq!(
                outcome(id, E_RESURRECT, index, true, || false, |_| panic!()),
                Continue
            );
        }
    }

    #[test]
    fn control_backfires_change_the_caster_and_shifting_prevents_reversal() {
        distribution(
            8344,
            E_SCRIPTED,
            &[(1, Cast(8345)), (1, Cast(8346)), (1, TargetSelfCast(8599))],
        );
        distribution(
            13180,
            E_SCRIPTED,
            &[(1, Nothing), (1, Reverse(13181)), (4, Cast(13181))],
        );
        assert_eq!(outcome(13180, E_SCRIPTED, 0, true, || true, |_| 1), Nothing);
        distribution(
            13120,
            E_SCRIPTED,
            &[(10, Cast(16566)), (10, Cast(13119)), (80, Cast(13099))],
        );
    }

    #[test]
    fn shrink_ray_distinguishes_single_auras_from_party_casts() {
        distribution(
            13006,
            E_SCRIPTED,
            &[
                (5, SelfCast(13004)),
                (5, SelfCast(13010)),
                (2, GrowTarget),
                (2, SelfAura(13010)),
                (2, SelfAura(13004)),
                (84, Cast(13003)),
            ],
        );
    }

    #[test]
    fn six_demon_bag_keeps_the_item_for_both_targets() {
        distribution(
            14537,
            E_SCRIPTED,
            &[
                (25, ItemCast(11921)),
                (25, ItemCast(13322)),
                (20, ItemCast(21179)),
                (7, ItemCast(13323)),
                (3, ItemSelfCast(13323)),
                (15, ItemCast(25189)),
                (5, ItemSelfCast(14642)),
            ],
        );
    }

    #[test]
    fn mechanical_summons_require_the_item_and_only_the_bomb_can_backfire() {
        for (id, child) in [
            (23074, 19804),
            (23075, 12749),
            (23076, 4073),
            (23133, 13166),
            (23134, 13258),
        ] {
            assert_eq!(
                outcome(id, E_SCRIPTED, 0, false, || false, |_| panic!()),
                Nothing
            );
            assert_eq!(
                outcome(id, E_SCRIPTED, 0, true, || false, |_| 99),
                ItemSelfCast(child)
            );
        }
        distribution(
            23134,
            E_SCRIPTED,
            &[(10, Reverse(13261)), (90, ItemSelfCast(13258))],
        );
    }

    #[test]
    fn everlook_adds_a_cast_and_gadgetzan_rerolls_only_on_failure() {
        use lyracore_shared::spell::taxonomy::E_TELEPORT_UNITS;
        distribution(
            23442,
            E_TELEPORT_UNITS,
            &[
                (70, Continue),
                (30, ExtraSelfCast(23445)),
                (20, ExtraSelfCast(23449)),
            ],
        );
        distribution(
            23448,
            E_SCRIPTED,
            &[(20, SelfCast(23444)), (80, SelfCast(23445)), (20, Nothing)],
        );
        for (first, second, expected) in [
            (49, None, SelfCast(23441)),
            (50, Some(49), SelfCast(23446)),
            (50, Some(50), Kalimdor),
        ] {
            let mut rolls = [Some(first), second].into_iter().flatten();
            assert_eq!(
                outcome(
                    23453,
                    E_SCRIPTED,
                    0,
                    true,
                    || false,
                    |max| {
                        assert_eq!(max, 99);
                        rolls.next().unwrap()
                    }
                ),
                expected
            );
            assert_eq!(rolls.next(), None);
        }
    }
}
