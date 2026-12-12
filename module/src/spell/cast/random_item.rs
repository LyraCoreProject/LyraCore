//! Item spell effects from vmangos Spell::EffectDummy, Spell::EffectScriptEffect and spell_item.cpp.
use lyracore_shared::spell::taxonomy::{E_RESURRECT, E_SCRIPTED, E_TRIGGER};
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
    ConsumeStack(u32),
    GrowTarget,
    SelfAura(u32),
    Kalimdor,
}

enum Participant {
    Caster,
    Target,
}

/// Each draw includes both endpoints. The Gadgetzan failure branch takes a second draw.
fn outcome(
    spell: u32,
    kind: u8,
    index: u8,
    has_item: bool,
    shifted: impl FnOnce() -> bool,
    player_gender: impl FnOnce(Participant) -> Option<u8>,
    mut roll: impl FnMut(u32) -> u32,
) -> Outcome {
    use Outcome::*;
    match (spell, kind, index) {
        // Each effect gets its own inclusive roll. On zero, run the ordinary trigger.
        (15712, E_TRIGGER, 1) if roll(30) != 0 => Nothing,
        (15712, E_TRIGGER, 2) | (6410, E_TRIGGER, 1) if roll(10) != 0 => Nothing,
        (8063 | 8213 | 16589, E_SCRIPTED, 0) => {
            let Some(gender) = player_gender(Participant::Caster) else {
                return Nothing;
            };
            SelfCast(match spell {
                8063 => [8064, 8065, 8066, 8067, 8068, 8070][roll(5) as usize],
                // Build 5875 offers only ninja and pirate.
                8213 => 8219 + 2 * roll(1) + u32::from(gender != 0),
                _ => match roll(9) {
                    0..=1 => 16595,
                    2..=3 => 16593,
                    _ => 16591,
                },
            })
        }
        (24930, E_SCRIPTED, _) => SelfCast(24924 + roll(3)),
        (26678, E_SCRIPTED, _) => {
            SelfCast([26668, 26670, 26671, 26672, 26673, 26674, 26675, 26676][roll(7) as usize])
        }
        (26004, E_SCRIPTED, _) => TargetSelfCast(26005),
        (26218, E_SCRIPTED, _) => match player_gender(Participant::Target) {
            Some(_) => Cast(26207 - roll(1)),
            None => Nothing,
        },
        (8897, E_SCRIPTED, _) => Cast(8893),
        (28352, E_SCRIPTED, _) => Cast(28342),
        (29284, E_SCRIPTED, 0) => Cast(24575),
        (29286, E_SCRIPTED, 0) => Cast(26464),
        (24590, E_SCRIPTED, _) => ConsumeStack(24575),
        (24660, E_SCRIPTED, _) => ConsumeStack(24659),
        (26465, E_SCRIPTED, _) => ConsumeStack(26464),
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
        |participant| {
            let guid = match participant {
                Participant::Caster => caster,
                Participant::Target => target,
            };
            let unit = ctx.db.game_world_entity().guid().find(guid)?;
            unit.is_player()
                .then(|| lyracore_shared::packing::unpack4(unit.unit_bytes_0).2)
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
        ConsumeStack(id) => {
            crate::spell::dispel::consume_stack(ctx, target, id);
            return true;
        }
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
        E_RESURRECT, E_SCRIPTED, E_TRIGGER,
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
                |_| Some(0),
                |max| {
                    assert_eq!(max + 1, total);
                    roll as u32
                },
            );
            assert_eq!(actual, action, "spell {spell}, roll {roll}");
        }
    }

    #[test]
    fn fish_and_elixir_use_player_only_self_casts() {
        distribution(
            8063,
            E_SCRIPTED,
            &[
                (1, SelfCast(8064)),
                (1, SelfCast(8065)),
                (1, SelfCast(8066)),
                (1, SelfCast(8067)),
                (1, SelfCast(8068)),
                (1, SelfCast(8070)),
            ],
        );
        distribution(
            8213,
            E_SCRIPTED,
            &[(1, SelfCast(8219)), (1, SelfCast(8221))],
        );
        distribution(
            16589,
            E_SCRIPTED,
            &[
                (2, SelfCast(16595)),
                (2, SelfCast(16593)),
                (6, SelfCast(16591)),
            ],
        );
        for (roll, child) in [(0, 8220), (1, 8222)] {
            assert_eq!(
                outcome(8213, E_SCRIPTED, 0, true, || false, |_| Some(1), |_| roll),
                SelfCast(child)
            );
        }
        for id in [8063, 8213, 16589] {
            assert_eq!(
                outcome(id, E_SCRIPTED, 0, true, || false, |_| None, |_| panic!()),
                Nothing
            );
            assert_eq!(
                outcome(id, E_SCRIPTED, 1, true, || false, |_| Some(0), |_| panic!()),
                Continue
            );
        }
    }

    #[test]
    fn boomerang_and_scorpid_triggers_require_independent_zero_rolls() {
        for (spell, index, max) in [(15712, 1, 30), (15712, 2, 10), (6410, 1, 10)] {
            for roll in 0..=max {
                assert_eq!(
                    outcome(
                        spell,
                        E_TRIGGER,
                        index,
                        true,
                        || false,
                        |_| None,
                        |limit| {
                            assert_eq!(limit, max);
                            roll
                        }
                    ),
                    if roll == 0 { Continue } else { Nothing }
                );
            }
        }
    }

    #[test]
    fn holiday_candy_and_mistletoe_choose_the_correct_caster() {
        distribution(
            24930,
            E_SCRIPTED,
            &[
                (1, SelfCast(24924)),
                (1, SelfCast(24925)),
                (1, SelfCast(24926)),
                (1, SelfCast(24927)),
            ],
        );
        distribution(
            26678,
            E_SCRIPTED,
            &[26668, 26670, 26671, 26672, 26673, 26674, 26675, 26676].map(|id| (1, SelfCast(id))),
        );
        distribution(26004, E_SCRIPTED, &[(1, TargetSelfCast(26005))]);
        distribution(26218, E_SCRIPTED, &[(1, Cast(26207)), (1, Cast(26206))]);
        assert_eq!(
            outcome(
                26218,
                E_SCRIPTED,
                0,
                false,
                || false,
                |who| {
                    assert!(matches!(who, super::Participant::Target));
                    None
                },
                |_| panic!()
            ),
            Nothing
        );
    }

    #[test]
    fn scripted_item_hits_trigger_or_spend_the_matching_aura() {
        for (spell, result) in [
            (8897, Cast(8893)),
            (28352, Cast(28342)),
            (29284, Cast(24575)),
            (29286, Cast(26464)),
            (24590, ConsumeStack(24575)),
            (24660, ConsumeStack(24659)),
            (26465, ConsumeStack(26464)),
        ] {
            assert_eq!(
                outcome(
                    spell,
                    E_SCRIPTED,
                    0,
                    false,
                    || false,
                    |_| None,
                    |_| panic!()
                ),
                result
            );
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
                outcome(
                    id,
                    E_RESURRECT,
                    index,
                    true,
                    || false,
                    |_| None,
                    |_| panic!()
                ),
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
        assert_eq!(
            outcome(13180, E_SCRIPTED, 0, true, || true, |_| None, |_| 1),
            Nothing
        );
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
                outcome(id, E_SCRIPTED, 0, false, || false, |_| None, |_| panic!()),
                Nothing
            );
            assert_eq!(
                outcome(id, E_SCRIPTED, 0, true, || false, |_| None, |_| 99),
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
                    |_| None,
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
