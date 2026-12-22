//! vmangos ScourgeInvasionEvent outdoor zones, MouthAI and world states.
use spacetimedb::{rand::Rng, reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

use super::{game_event, game_event_link, GameEventState, GameEventState::Active};
use crate::creatures::eventai::{mobility, SummonLocation};
use crate::game_world_entity;
use crate::saved_variable::{get, SavedVariable};

pub(crate) mod cities;

pub(super) const INVASION: u32 = 17;
const VICTORIES: u32 = 17000;
// Azshara, Blasted Lands, Burning Steppes, Eastern Plaguelands, Tanaris, Winterspring.
pub(crate) const REMAINING: [u32; 6] = [17092, 17093, 17095, 17094, 17091, 17090];
const ICONS: [u32; 6] = [2260, 2261, 2262, 2264, 2263, 2259];

// HardcodedEvents.cpp invasionPoints, indexed by local event 90..=95.
// The opening wave uses OnEnable order. Later passes use invasionPoints order.
const ZONES: [u32; 6] = [618, 440, 16, 4, 139, 46];
const OPENING: [u32; 6] = [91, 93, 94, 95, 90, 92];
const LAST_ZONE: u32 = 17001;

fn save(ctx: &ReducerContext, variable_id: u32, value: u32) {
    SavedVariable { variable_id, value }.save(ctx);
}

fn defer(ctx: &ReducerContext, zone: u32, now: u32) {
    save(
        ctx,
        VICTORIES + zone,
        now.saturating_add(ctx.rng().gen_range(2700..=3600)),
    );
}

pub(super) fn state(ctx: &ReducerContext, entry: u32) -> GameEventState {
    let wins = get(ctx, VICTORIES);
    if (90..=95).contains(&entry) {
        return super::active_if(wins < 150 && mouth(ctx, entry).is_some());
    }
    milestone(entry, wins)
}

#[derive(Debug, PartialEq)]
enum Attack {
    Wait,
    Defer,
    Start(u32),
}

fn attack(
    entry: u32,
    now: u32,
    due: u32,
    last: u32,
    active: usize,
    opening: bool,
    wins: u32,
) -> Attack {
    if now < due {
        return Attack::Wait;
    }
    if !opening && now > due && active >= 2 {
        return Attack::Defer;
    }
    if last == ZONES[(entry - 90) as usize] || (active >= 2 && wins > 0) {
        return Attack::Wait;
    }
    Attack::Start(if entry <= 91 { 3 } else { 2 })
}

// The Mouth stays in the zone between the last death and HandleActiveZone.
// Its next yell doubles as the indexed record of the active invasion.
#[table(accessor = game_invasion_mouth, scheduled(invasion_yell))]
pub struct InvasionMouth {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub event_entry: u32,
    pub creature_guid: u64,
}
crate::outside_table_catalog!(game_invasion_mouth);

const MOUTH: u32 = 16995;
const START: &[u32] = &[13121, 13125];
const END: &[u32] = &[13165, 13164, 13163];
const PERIODIC: &[u32] = &[13126, 13124, 13122, 13123];

// HardcodedEvents.cpp invasionPoints, in local event order.
const POSITIONS: [(u32, [f32; 4]); 6] = [
    (1, [7736.56, -4033.75, 696.327, 5.51524]),
    (1, [-8352.68, -3972.68, 10.0753, 2.14675]),
    (1, [3273.75, -4276.98, 125.509, 5.44543]),
    (0, [-11429.3, -3327.82, 7.73628, 1.0821]),
    (0, [2014.55, -4934.52, 73.9846, 0.0698132]),
    (0, [-8229.53, -1118.11, 144.012, 6.17846]),
];

fn mouth(ctx: &ReducerContext, entry: u32) -> Option<InvasionMouth> {
    ctx.db.game_invasion_mouth().event_entry().find(entry)
}

fn next_yell(ctx: &ReducerContext) -> ScheduleAt {
    let delay_ms = ctx.rng().gen_range(150_000i64..=3_600_000);
    let now = crate::time::now(ctx);
    let due = now
        .checked_add(TimeDuration::from_micros(delay_ms * 1000))
        .unwrap_or(now);
    crate::time::schedule_time(ctx, due)
}

fn schedule_yell(ctx: &ReducerContext, event_entry: u32, creature_guid: u64) {
    ctx.db.game_invasion_mouth().insert(InvasionMouth {
        scheduled_id: 0,
        scheduled_at: next_yell(ctx),
        event_entry,
        creature_guid,
    });
}

fn yell(ctx: &ReducerContext, guid: u64, lines: &[u32]) -> bool {
    if let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| u.entry == MOUTH && !u.dead)
    {
        let text = lines[ctx.rng().gen_range(0..lines.len())];
        crate::encounter::dungeons::dialogue::zone_yell(ctx, unit, text);
        return true;
    }
    false
}

#[reducer]
pub fn invasion_yell(ctx: &ReducerContext, timer: InvasionMouth) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    if !ctx
        .db
        .game_invasion_mouth()
        .scheduled_id()
        .delete(timer.scheduled_id)
    {
        return;
    }
    yell(ctx, timer.creature_guid, PERIODIC);
    schedule_yell(ctx, timer.event_entry, timer.creature_guid);
}

// City placements share event 17. They have independent clocks and never
// count as outdoor attacks or issue the zone start and victory messages.
#[table(accessor = game_capital_mouth, scheduled(capital_yell))]
pub struct CapitalMouth {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub creature_guid: u64,
}
crate::outside_table_catalog!(game_capital_mouth);

fn capital_link(entry: u32, inactive: bool) -> bool {
    entry == INVASION && !inactive
}

pub(crate) fn capital_spawn(ctx: &ReducerContext, unit: &crate::WorldEntity) {
    if unit.entry == MOUTH
        && !unit.dead
        && unit.instance_id == 0
        && ctx
            .db
            .game_event_link()
            .by_spawn()
            .filter(unit.guid)
            .any(|link| capital_link(link.event_entry, link.while_inactive))
    {
        schedule_capital(ctx, unit.guid);
    }
}

fn schedule_capital(ctx: &ReducerContext, creature_guid: u64) {
    ctx.db.game_capital_mouth().insert(CapitalMouth {
        scheduled_id: 0,
        scheduled_at: next_yell(ctx),
        creature_guid,
    });
}

pub(crate) fn forget_capital(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_capital_mouth().creature_guid().delete(guid);
}

#[reducer]
pub fn capital_yell(ctx: &ReducerContext, timer: CapitalMouth) {
    if !crate::time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_capital_mouth()
            .scheduled_id()
            .delete(timer.scheduled_id)
        || !super::running(ctx, INVASION)
    {
        return;
    }
    if yell(ctx, timer.creature_guid, PERIODIC) {
        schedule_capital(ctx, timer.creature_guid);
    }
}

#[test]
fn capital_mouths_only_announce_for_positive_invasion_links() {
    assert!(capital_link(17, false));
    assert!(!capital_link(17, true));
    assert!(!(90..=95).any(|event| capital_link(event, false)));
}

fn summon(ctx: &ReducerContext, entry: u32) -> bool {
    let (map, [x, y, z, orientation]) = POSITIONS[(entry - 90) as usize];
    let location = SummonLocation {
        x,
        y,
        z,
        orientation,
        lifetime_ms: 0,
        despawn: mobility::SummonDespawn::WithCorpse,
    };
    let Ok(guid) = mobility::place_delayed_summon(ctx, 0, map, 0, MOUTH, location) else {
        return false;
    };
    schedule_yell(ctx, entry, guid);
    true
}

fn remove(ctx: &ReducerContext, row: InvasionMouth) {
    ctx.db
        .game_invasion_mouth()
        .scheduled_id()
        .delete(row.scheduled_id);
    crate::creatures::despawn_creature_entity(ctx, row.creature_guid);
}

fn defended(remaining: u32, due: u32, now: u32) -> bool {
    remaining == 0 && due < now
}

pub(super) fn progress(ctx: &ReducerContext, now: u32) {
    if !super::script_enabled(ctx, INVASION) {
        return;
    }
    let mut wins = get(ctx, VICTORIES);
    if wins >= 150 {
        return;
    }
    let mut last = get(ctx, LAST_ZONE);
    let mut mouths = [90, 91, 92, 93, 94, 95].map(|entry| mouth(ctx, entry));
    let mut active = mouths.iter().flatten().count();
    let opening = active == 0 && wins == 0;
    let order = if opening {
        OPENING
    } else {
        [90, 91, 92, 93, 94, 95]
    };
    for entry in order {
        let index = (entry - 90) as usize;
        let zone = ZONES[index];
        let remaining = get(ctx, VICTORIES + entry);
        let due = get(ctx, VICTORIES + zone);
        if let Some(row) = mouths[index].take() {
            if defended(remaining, due, now) {
                defer(ctx, zone, now);
                wins += 1;
                last = zone;
                save(ctx, VICTORIES, wins);
                save(ctx, LAST_ZONE, last);
                yell(ctx, row.creature_guid, END);
                remove(ctx, row);
                active -= 1;
            }
            continue;
        }
        if wins >= 150
            || ctx
                .db
                .game_event()
                .event_entry()
                .find(entry)
                .is_none_or(|row| row.length_mins == 0)
            || super::operator_hold(ctx, entry) == Some(false)
        {
            continue;
        }
        let action = if remaining > 0 {
            Attack::Start(remaining)
        } else {
            attack(entry, now, due, last, active, opening, wins)
        };
        match action {
            Attack::Wait => (),
            Attack::Defer => defer(ctx, zone, now),
            Attack::Start(count) => {
                if summon(ctx, entry) {
                    save(ctx, VICTORIES + entry, count);
                    active += 1;
                }
            }
        }
    }
}

// Each outdoor health spawn has exactly one positive local event link.
// Use the source placement, even when the helper is above the terrain.
pub(crate) fn necropolis_destroyed(ctx: &ReducerContext, source: u64) {
    let Some(link) = ctx
        .db
        .game_event_link()
        .by_spawn()
        .filter(source)
        .find(|link| !link.while_inactive && (90..=95).contains(&link.event_entry))
    else {
        return;
    };
    if !super::running(ctx, INVASION) || !super::running(ctx, link.event_entry) {
        return;
    }
    let key = VICTORIES + link.event_entry;
    let Some(left) = get(ctx, key).checked_sub(1) else {
        return;
    };
    save(ctx, key, left);
}

pub(super) fn zone_changed(ctx: &ReducerContext, entry: u32, active: bool) {
    crate::weather::invasion(ctx, ZONES[(entry - 90) as usize], active);
    if let Some(row) = mouth(ctx, entry) {
        if active {
            yell(ctx, row.creature_guid, START);
        } else {
            // A local Operator stop also cancels the pending yell.
            remove(ctx, row);
        }
    }
}

pub(crate) fn storm(ctx: &ReducerContext, zone: u32) -> bool {
    ZONES
        .iter()
        .position(|&id| id == zone)
        .is_some_and(|i| super::running(ctx, 90 + i as u32))
}

fn milestone(entry: u32, victories: u32) -> GameEventState {
    let running = match entry {
        INVASION => victories < 150,
        96 => (50..100).contains(&victories),
        97 => (100..150).contains(&victories),
        98 | 99 => victories >= 150,
        _ => false,
    };
    if running {
        Active
    } else {
        GameEventState::Inactive
    }
}

pub(crate) fn counters(read: impl Fn(u32) -> u32) -> impl Iterator<Item = (u32, i32)> + Clone {
    let victories = (2219, read(VICTORIES) as i32);
    let counts = REMAINING.map(|id| read(id) as i32);
    std::iter::once(victories).chain((2279..=2284).zip(counts))
}

fn world_states(read: impl Fn(u32) -> u32) -> Vec<(u32, i32)> {
    let mut states = Vec::with_capacity(13);
    let counts = counters(read);
    states.extend(
        ICONS.into_iter().zip(
            counts
                .clone()
                .skip(1)
                .map(|(_, count)| i32::from(count > 0)),
        ),
    );
    states.extend(counts);
    states
}

pub(crate) fn initial(ctx: &ReducerContext) -> Vec<(u32, i32)> {
    if super::running(ctx, INVASION) {
        world_states(|id| get(ctx, id))
    } else {
        Vec::new()
    }
}

/// Last counters sent to players. A pass can observe several saved variable writes at once.
#[table(accessor = game_invasion_update)]
pub struct InvasionUpdate {
    #[primary_key]
    pub event_entry: u32,
    pub counts: Vec<i32>,
}

crate::outside_table_catalog!(game_invasion_update);

fn counters_changed(previous: Option<&[i32]>, counts: &[i32]) -> bool {
    match previous {
        Some(old) => old != counts,
        None => counts.iter().any(|&value| value != 0),
    }
}

/// Replaces the summons of the last run. A zone event lasts as long as its Mouth has a row, so this
/// must come before the events are reconciled.
pub(super) fn restart(ctx: &ReducerContext) {
    cities::forget_attacks(ctx);
    for row in ctx.db.game_invasion_mouth().iter().collect::<Vec<_>>() {
        remove(ctx, row);
    }
    progress(ctx, crate::time::now_secs(ctx) as u32);
}

pub(super) fn follow(ctx: &ReducerContext, running: bool) {
    let updates = ctx.db.game_invasion_update();
    let previous = updates.event_entry().find(INVASION);
    if !running && previous.is_none() {
        return;
    }
    cities::follow(ctx, running);
    let states = world_states(|id| {
        if running || id == VICTORIES {
            get(ctx, id)
        } else {
            0
        }
    });
    let counts: Vec<_> = states[ICONS.len()..]
        .iter()
        .map(|&(_, value)| value)
        .collect();
    let changed = counters_changed(previous.as_ref().map(|old| old.counts.as_slice()), &counts);
    if !running {
        for (index, zone) in ZONES.into_iter().enumerate() {
            let entry = 90 + index as u32;
            if let Some(row) = mouth(ctx, entry) {
                remove(ctx, row);
            }
            save(ctx, VICTORIES + zone, crate::time::now_secs(ctx) as u32);
            save(ctx, VICTORIES + entry, 0);
        }
        updates.event_entry().delete(INVASION);
    } else if previous.is_none() || changed {
        let row = InvasionUpdate {
            event_entry: INVASION,
            counts,
        };
        if previous.is_some() {
            updates.event_entry().update(row);
        } else {
            updates.insert(row);
        }
    }
    if changed {
        crate::native::environment::broadcast_world_states(ctx, &states);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defense_requires_an_empty_zone_and_a_strictly_elapsed_attack_timer() {
        assert!(!defended(1, 49, 50));
        assert!(!defended(0, 51, 50));
        assert!(!defended(0, 50, 50));
        assert!(defended(0, 49, 50));
    }

    #[test]
    fn opening_wave_and_reinforcements_respect_capacity_and_cooldowns() {
        assert_eq!(
            OPENING.map(|event| attack(event, 50, 50, 0, 2, true, 0)),
            [
                Attack::Start(3),
                Attack::Start(2),
                Attack::Start(2),
                Attack::Start(2),
                Attack::Start(3),
                Attack::Start(2)
            ]
        );
        assert_eq!(attack(91, 50, 50, 440, 0, false, 1), Attack::Wait);
        assert_eq!(attack(91, 50, 51, 0, 1, false, 1), Attack::Wait);
        assert_eq!(attack(91, 50, 50, 0, 1, false, 1), Attack::Start(3));
        assert_eq!(attack(91, 50, 50, 0, 2, false, 1), Attack::Wait);
        assert_eq!(attack(91, 51, 50, 0, 2, false, 1), Attack::Defer);
    }

    #[test]
    fn only_a_change_to_victories_or_remaining_counts_broadcasts() {
        let empty = [0; 7];
        let attacked = [0, 0, 0, 2, 0, 0, 0];
        let defended = [1, 0, 0, 0, 0, 0, 0];
        assert!(!counters_changed(None, &empty));
        assert!(counters_changed(None, &attacked));
        assert!(!counters_changed(Some(&attacked), &attacked));
        assert!(counters_changed(Some(&attacked), &empty));
        assert!(counters_changed(Some(&empty), &defended));
    }

    #[test]
    fn victories_replace_each_milestone_and_finish_both_completion_events() {
        for (won, expected) in [
            (49, vec![17]),
            (50, vec![17, 96]),
            (99, vec![17, 96]),
            (100, vec![17, 97]),
            (149, vec![17, 97]),
            (150, vec![98, 99]),
            (151, vec![98, 99]),
        ] {
            let active: Vec<_> = [17, 96, 97, 98, 99]
                .into_iter()
                .filter(|&entry| milestone(entry, won) == Active)
                .collect();
            assert_eq!(active, expected);
        }
    }

    #[test]
    fn invasion_icons_and_counts_follow_player_packet_order() {
        let states = world_states(|id| match id {
            17000 => 51,
            17094 => 0,
            _ => id - 17089,
        });
        assert_eq!(
            states,
            [
                (2260, 1),
                (2261, 1),
                (2262, 1),
                (2264, 0),
                (2263, 1),
                (2259, 1),
                (2219, 51),
                (2279, 3),
                (2280, 4),
                (2281, 6),
                (2282, 0),
                (2283, 2),
                (2284, 1),
            ]
        );
    }
}
