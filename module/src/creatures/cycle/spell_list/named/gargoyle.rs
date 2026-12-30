//! vmangos instance_naxxramas.cpp, mob_naxxramasGarboyleAI.
use super::{cast, retry, rolled, Action, ListCaster, ListTimers, Named, SpellListSink};
use crate::creatures::cycle::{dist_sq, AggroTarget, EngageSink, Sensor};
use crate::{game_creature_spawn, spell, WorldEntity};
use lyracore_shared::creature_spell_list::{cast_flag, SlotTarget::Caster};
use spacetimedb::ReducerContext;

pub(in crate::creatures) const STONESKIN: u32 = 16168;
const VISUAL: u32 = 29153;
const FIRST_PATROL: u64 = lyracore_shared::guid::creature(STONESKIN, 88095);
const SKIN: Action = retry(28995, Caster, (0, 0), (0, 0)).flags(cast_flag::AURA_NOT_PRESENT);
const VOLLEY: Action = retry(29325, Caster, (2800, 6500), (8000, 8000));

pub(super) fn actions(entry: u32) -> Option<&'static [Action]> {
    match entry {
        STONESKIN | 16446 => Some(&[SKIN, VOLLEY]),
        _ => None,
    }
}

fn home_spells(entry: u32, movement: u8, spawned: bool) -> &'static [u32] {
    match (entry, movement, spawned) {
        (STONESKIN, 0, true) => &[VISUAL, 18950],
        (STONESKIN, 0, false) => &[VISUAL],
        _ => &[],
    }
}

pub(in crate::creatures) fn at_home(ctx: &ReducerContext, unit: &WorldEntity, spawned: bool) {
    if unit.entry != STONESKIN {
        return;
    }
    let Some(spawn) = ctx.db.game_creature_spawn().guid().find(unit.guid) else {
        return;
    };
    for &id in home_spells(unit.entry, spawn.movement_type, spawned) {
        let _ = spell::cast_triggered(ctx, unit.guid, id, unit.level as u8, unit.guid);
    }
}

pub(in crate::creatures) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == STONESKIN {
        let visual = spell::auras_on(ctx, unit.guid)
            .filter(|a| a.spell_id == VISUAL)
            .collect();
        spell::shed_auras(ctx, visual);
    }
}

pub(in crate::creatures) fn in_stoneform(ctx: &ReducerContext, guid: u64) -> bool {
    spell::has_aura(ctx, guid, VISUAL)
}

pub(in crate::creatures) fn can_wake(ctx: &ReducerContext, guid: u64) -> bool {
    // Feign Death and Mod Unattackable.
    !spell::auras_on(ctx, guid).any(|a| {
        a.eff_kind == lyracore_shared::spell::taxonomy::A_FLAG && matches!(a.eff_p1 & 0xff, 66 | 93)
    })
}

pub(in crate::creatures::cycle) fn notice(
    w: &impl EngageSink,
    s: &Sensor,
    targets: &[&AggroTarget],
) -> Option<u64> {
    if s.victim.is_some() || s.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0 {
        return None;
    }
    let reach = 17.0 + w.sensor_radius(s.guid);
    targets
        .iter()
        .filter(|p| p.is_player && p.map_id == s.map_id && p.instance_id == s.instance_id)
        .filter_map(|p| {
            let d2 = dist_sq(s.at, p.at);
            (d2 < (reach + p.bounding_radius).powi(2)
                && w.can_wake_gargoyle(p.guid)
                && w.line_of_sight(s.guid, Some(s.at), p.guid, p.at))
            .then_some((d2, p.guid))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
        .map(|(_, guid)| guid)
}

pub(in crate::creatures) fn inside_wing(x: f32, y: f32) -> bool {
    let (ax, ay) = (2971.66, -3481.36);
    (2958.53 - ax) * (y - ay) - (-3468.17 - ay) * (x - ax) > 0.0
}

pub(super) fn update<W: SpellListSink>(
    named: Named,
    w: &mut W,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) {
    if timers.ready_ms.len() != 1 {
        // Resolve the original DB spawn in this instance once per engagement.
        let skip = named.entry == STONESKIN
            && w.list_spawn(caster.guid, FIRST_PATROL) == Some(caster.guid);
        timers.ready_ms = vec![if skip {
            u64::MAX
        } else {
            now + rolled(w, VOLLEY.slot.initial_ms)
        }];
    }
    if crate::creatures::ai::hp_pct_below(named.health, named.max_health, 30)
        && cast(w, caster, SKIN, timers, now)
    {
        let triggered = SKIN.flags(cast_flag::TRIGGERED);
        let _ = w.start_list_cast(caster, &triggered.slot, caster.guid, now);
        w.list_text(caster.guid, 10755);
    }
    if now > timers.ready_ms[0] {
        if w.list_caster_is_casting(caster.guid) {
            // The source subtracts diff from its uint32 countdown even when overdue while casting.
            timers.ready_ms[0] += 1_u64 << 32;
        } else if cast(w, caster, VOLLEY, timers, now) {
            timers.ready_ms[0] = now + rolled(w, VOLLEY.slot.repeat_ms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_idle_stoneskins_sleep_and_detection_is_spawn_only() {
        assert_eq!(home_spells(16168, 0, true), &[29153, 18950]);
        assert_eq!(home_spells(16168, 0, false), &[29153]);
        for spawned in [true, false] {
            assert!(home_spells(16168, 2, spawned).is_empty());
            assert!(home_spells(16446, 0, spawned).is_empty());
        }
    }

    #[test]
    fn the_entrance_line_and_the_far_side_are_outside() {
        assert!(inside_wing(2873.97, -3510.78));
        assert!(inside_wing(3229.28, -3907.97));
        assert!(!inside_wing(2971.66, -3481.36));
        assert!(!inside_wing(2972.0, -3481.0));
    }
}
