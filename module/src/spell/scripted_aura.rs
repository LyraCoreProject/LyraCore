//! SpellAuras.cpp dummy effects and SpellAuraHolder::HandleCastOnAuraRemoval.
use lyracore_shared::constants::unit_flags;
use spacetimedb::{log, ReducerContext};

use super::{auras_on, cast_aura_triggered, cast_triggered, shed_auras, tables::Shed, A_FLAG};
use crate::{game_world_entity, Aura, WorldEntity};

fn cast(ctx: &ReducerContext, caster: u64, target: u64, child: u32, source: Option<u32>) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(caster) else {
        return;
    };
    let level = unit.level as u8;
    let result = match source {
        Some(parent) => {
            cast_aura_triggered(ctx, parent, caster, child, level, target, 0).map_err(String::from)
        }
        None => cast_triggered(ctx, caster, child, level, target),
    };
    if let Err(err) = result {
        log::info!("aura child {child} from {caster} to {target} failed: {err}");
    }
}

fn clear(ctx: &ReducerContext, target: u64, spell: u32) {
    let rows = auras_on(ctx, target)
        .filter(|a| a.spell_id == spell)
        .collect();
    shed_auras(ctx, rows);
}

fn linked_child(spell: u32) -> Option<u32> {
    match spell {
        24658 => Some(24659),
        24661 => Some(24662),
        _ => None,
    }
}

/// The trinket stacks and the two effects of Hex of Jammal'an share display
/// names with their companions, but are independent spell holders.
pub(super) fn companions(a: u32, b: u32) -> bool {
    let pair = (a.min(b), a.max(b));
    pair == (12480, 12483) || linked_child(pair.0) == Some(pair.1)
}

fn stoneform(unit: &mut WorldEntity, apply: bool) {
    // MAX_UNIT_STAND_STATE, including the out-of-range visual used by the gargoyle.
    unit.unit_bytes_1 = (unit.unit_bytes_1 & !0xff) | if apply { 10 } else { 0 };
    if apply {
        unit.unit_flags |= unit_flags::NOT_SELECTABLE;
    } else {
        unit.unit_flags &= !unit_flags::NOT_SELECTABLE;
    }
}

fn next_phase(phase: u8) -> u8 {
    // SCRIPT_COMMAND_SET_PHASE refuses a phase outside the 32-bit mask.
    if phase < 31 {
        phase + 1
    } else {
        phase
    }
}

fn dance(spell: u32, player: bool, combat: bool) -> bool {
    matches!(spell, 24984 | 25165) || (spell == 6758 && player && !combat)
}

pub(super) fn applied(ctx: &ReducerContext, spell: u32, caster: u64, target: u64) {
    let units = ctx.db.game_world_entity();
    match spell {
        6758 | 24984 | 25165 => {
            if let Some(unit) = units.guid().find(target) {
                if dance(
                    spell,
                    unit.is_player(),
                    unit.unit_flags & unit_flags::IN_COMBAT != 0,
                ) {
                    let _ = crate::creatures::rest::play_emote(ctx, unit, 10, 0);
                }
            }
        }
        11920 if units.guid().find(caster).is_some_and(|u| !u.is_player()) => {
            crate::threat::scale_selected_threat(
                ctx,
                crate::threat::ScaleSelectedThreat {
                    creature_guid: caster,
                    source_guid: target,
                    percent: -50,
                },
            );
        }
        12623
            if units
                .guid()
                .find(target)
                .is_some_and(|u| crate::creatures::eventai::runs_eventai(ctx, &u)) =>
        {
            crate::creatures::eventai::mobility::change_state(ctx, target, |state| {
                state.phase = next_phase(state.phase);
            });
        }
        13139 => {
            cast(ctx, caster, caster, 13138, Some(spell));
            clear(ctx, caster, spell);
        }
        13910 => {
            if let Some(player) = units.guid().find(target).filter(|unit| unit.is_player()) {
                super::cast::start_self(ctx, &player, 13909);
            }
        }
        22646 => cast(ctx, caster, caster, 13360, None),
        26234 => {
            cast(ctx, caster, caster, 21107, None);
            cast(ctx, caster, caster, 21859, None);
            clear(ctx, caster, spell);
        }
        29153 => {
            if let Some(mut unit) = units.guid().find(target) {
                stoneform(&mut unit, true);
                unit.update(ctx);
            }
        }
        _ => {
            if let Some(child) = linked_child(spell) {
                cast(ctx, caster, target, child, None);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Removal {
    Sleep,
    Sting,
    Itch(u32),
    Shake,
    Hex,
    Clear(u32),
    Stand,
}

fn removal(spell: u32, cause: Shed) -> Option<Removal> {
    match spell {
        24002 | 24003 if cause == Shed::Expiry => Some(Removal::Sleep),
        26180 if cause == Shed::Dispel => Some(Removal::Sting),
        25185 if cause == Shed::Expiry => Some(Removal::Itch(25187)),
        26077 if cause == Shed::Expiry => Some(Removal::Itch(26078)),
        12774 if cause != Shed::Death => Some(Removal::Shake),
        12479 => Some(Removal::Hex),
        29153 => Some(Removal::Stand),
        _ => linked_child(spell).map(Removal::Clear),
    }
}

pub(super) fn removed(ctx: &ReducerContext, aura: &Aura, cause: Shed) {
    let Some(action) = removal(aura.spell_id, cause) else {
        return;
    };
    let caster = aura.caster_guid;
    let target = aura.target_guid;
    // A holder can contain several effects. Cast only after its last row is gone.
    if auras_on(ctx, target).any(|a| a.spell_id == aura.spell_id && a.caster_guid == caster) {
        return;
    }
    let units = ctx.db.game_world_entity();
    match action {
        Removal::Sleep => cast(ctx, target, target, 24004, None),
        Removal::Sting => {
            let source = if units.guid().find(caster).is_some() {
                caster
            } else {
                target
            };
            cast(ctx, source, target, 26233, None);
        }
        Removal::Itch(child) => cast(ctx, caster, target, child, None),
        Removal::Shake => cast(ctx, caster, caster, 12816, None),
        Removal::Hex => {
            for child in [12480, 12483] {
                cast(ctx, caster, target, child, Some(aura.spell_id));
            }
        }
        Removal::Clear(child) => clear(ctx, target, child),
        Removal::Stand => {
            if let Some(mut unit) = units.guid().find(target) {
                stoneform(&mut unit, false);
                unit.update(ctx);
            }
        }
    }
}

pub(super) fn period(spell: u32, kind: u8, index: u8) -> Option<u32> {
    match (spell, kind, index) {
        (6946 | 7057 | 16336, A_FLAG, 0) => Some(5000),
        (8067, A_FLAG, _) => Some(10000),
        (24596, A_FLAG, _) => Some(1000),
        _ => None,
    }
}

pub(super) fn periodic(aura: &Aura) -> bool {
    // The low two bits of the packed spell effect key hold its index.
    period(aura.spell_id, aura.eff_kind, (aura.effect_id & 3) as u8).is_some()
}

fn periodic_child(spell: u32, combat: bool, mut roll: impl FnMut(u32) -> u32) -> Option<u32> {
    match spell {
        24596 if combat => match roll(99) {
            0..=6 => Some(8379),
            7..=13 => Some(6869),
            _ => None,
        },
        6946 | 7057 | 16336 if roll(99) < 5 => Some(match spell {
            6946 => 6945,
            7057 => 7067,
            _ => 16335 - roll(1),
        }),
        _ => None,
    }
}

fn party_emote(moving: bool, roll: impl FnOnce(u32) -> u32) -> u32 {
    [21, 4, 19, 11, 94][roll(if moving { 3 } else { 4 }) as usize]
}

pub(super) fn tick(ctx: &ReducerContext, aura: &Aura) {
    use crate::creatures::tick::game_creature_spline;

    let target = aura.target_guid;
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target)
        .filter(|u| !u.dead)
    else {
        return;
    };
    let roll = |max| super::rolls::integer_roll(ctx, target, max);
    if aura.spell_id == 8067 {
        let moving = unit.movement_flags & lyracore_shared::movement_flags::MASK_MOVING != 0
            || crate::world::leg_in_flight(
                &unit,
                ctx.db.game_creature_spline().guid().find(target).as_ref(),
                crate::time::now_micros(ctx),
            );
        let _ = crate::creatures::rest::play_emote(ctx, unit, party_emote(moving, roll), 0);
        return;
    }
    let combat = unit.unit_flags & unit_flags::IN_COMBAT != 0;
    if let Some(child) = periodic_child(aura.spell_id, combat, roll) {
        let source = matches!(aura.spell_id, 6946 | 24596).then_some(aura.spell_id);
        cast(ctx, target, target, child, source);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_dispel_and_death_choose_distinct_removal_casts() {
        for cause in [
            Shed::Expiry,
            Shed::Dispel,
            Shed::Death,
            Shed::Removal,
            Shed::EndingChannel,
            Shed::BeforeProjection,
        ] {
            for poison in [24002, 24003] {
                assert_eq!(
                    removal(poison, cause),
                    (cause == Shed::Expiry).then_some(Removal::Sleep)
                );
            }
            for (spell, child) in [(25185, 25187), (26077, 26078)] {
                assert_eq!(
                    removal(spell, cause),
                    (cause == Shed::Expiry).then_some(Removal::Itch(child))
                );
            }
            assert_eq!(
                removal(26180, cause),
                (cause == Shed::Dispel).then_some(Removal::Sting)
            );
            assert_eq!(removal(12479, cause), Some(Removal::Hex));
            assert_eq!(
                removal(12774, cause),
                (cause != Shed::Death).then_some(Removal::Shake)
            );
        }
    }

    #[test]
    fn periodic_curses_roll_once_before_choosing_a_phantom() {
        for (spell, child) in [(6946, 6945), (7057, 7067), (16336, 16335)] {
            assert_eq!(period(spell, A_FLAG, 0), Some(5000));
            assert_eq!(period(spell, A_FLAG, 1), None);
            for first in 0..100 {
                let mut draws = vec![99];
                if spell == 16336 && first < 5 {
                    draws.insert(0, 1);
                }
                let result = periodic_child(spell, false, |max| {
                    assert_eq!(draws.pop(), Some(max));
                    if max == 99 {
                        first
                    } else {
                        0
                    }
                });
                assert!(draws.is_empty());
                assert_eq!(result, (first < 5).then_some(child));
            }
        }
        assert_eq!(periodic_child(16336, true, |_| 1), Some(16334));
    }

    #[test]
    fn venom_uses_one_combat_roll_and_party_time_dances_only_at_rest() {
        assert_eq!(period(24596, A_FLAG, 0), Some(1000));
        assert_eq!(period(8067, A_FLAG, 0), Some(10000));
        assert_eq!(periodic_child(24596, false, |_| panic!()), None);
        for roll in 0..100 {
            let mut draws = 0;
            let result = periodic_child(24596, true, |max| {
                assert_eq!(max, 99);
                draws += 1;
                roll
            });
            assert_eq!(draws, 1);
            assert_eq!(
                result,
                [Some(8379), Some(6869), None][(roll / 7).min(2) as usize]
            );
        }
        for moving in [true, false] {
            let max = if moving { 3 } else { 4 };
            for index in 0..=max {
                assert_eq!(
                    party_emote(moving, |limit| {
                        assert_eq!(limit, max);
                        index
                    }),
                    [21, 4, 19, 11, 94][index as usize]
                );
            }
        }
    }

    #[test]
    fn stoneform_changes_only_the_stand_byte_and_selectability() {
        let mut unit = WorldEntity::blank(1, 0, 0, [0.; 4]);
        unit.unit_bytes_1 = 0x12345607;
        unit.unit_flags = unit_flags::IN_COMBAT;
        stoneform(&mut unit, true);
        assert_eq!(unit.unit_bytes_1, 0x1234560a);
        assert_eq!(
            unit.unit_flags,
            unit_flags::IN_COMBAT | unit_flags::NOT_SELECTABLE
        );
        stoneform(&mut unit, false);
        assert_eq!(unit.unit_bytes_1, 0x12345600);
        assert_eq!(unit.unit_flags, unit_flags::IN_COMBAT);
    }

    #[test]
    fn suppression_stops_at_the_last_phase_and_only_party_fever_checks_combat() {
        assert_eq!(next_phase(0), 1);
        assert_eq!(next_phase(30), 31);
        assert_eq!(next_phase(31), 31);
        assert!(dance(6758, true, false));
        assert!(!dance(6758, false, false));
        assert!(!dance(6758, true, true));
        assert!(dance(24984, false, true));
        assert!(dance(25165, false, true));
    }
}
