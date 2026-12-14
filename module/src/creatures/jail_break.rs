//! Jail Break! in Blackrock Depths. Instance fields 38–41 also gate prisoner gossip.
use super::{
    eventai::{mobility::SummonDespawn, RelayFlagOperation},
    grark::Pause,
    ignatz::{self, IgnatzEscort, Route},
    presentation::{apply_relay_faction, apply_relay_npc_flags},
    SummonLocation,
};
use crate::encounter::{conditions, dungeons::dialogue};
use crate::{game_gameobject, game_world_entity, WorldEntity};
use lyracore_shared::constants::npc_flags::GOSSIP;
use spacetimedb::ReducerContext;

pub(super) const QUEST: u32 = 4322;
pub(super) const WINDSOR: u32 = 9023;
pub(super) const REGINALD: u32 = 9682;
pub(super) const DUGHAL: u32 = 9022;
pub(super) const TOBIAS: u32 = 9679;
const MAP: u32 = 230;
const EVENT: u32 = 38;
const FIRST_ESCAPE: u32 = 39;
const SUPPLY: u32 = 40;
const SECOND_ESCAPE: u32 = 41;
const STARTED: u32 = 1;
const FAILED: u32 = 2;
const DONE: u32 = 3;

// script_waypoint, indexed by pointid. Wait times are milliseconds after arrival.
const WINDSOR_PATH: Route = &[
    ((316.336, -225.528, -77.7258), 7000),
    ((316.336, -225.528, -77.7258), 2000),
    ((322.96, -207.13, -77.87), 0),
    ((281.05, -172.16, -75.12), 0),
    ((272.19, -139.14, -70.61), 0),
    ((283.62, -116.09, -70.21), 0),
    ((296.18, -94.3, -74.08), 0),
    ((294.57, -93.11, -74.08), 0),
    ((314.31, -74.31, -76.09), 0),
    ((360.22, -62.93, -66.77), 0),
    ((383.38, -69.4, -63.25), 0),
    ((389.99, -67.86, -62.57), 0),
    ((400.98, -72.01, -62.31), 0),
    ((404.22, -62.3, -63.5), 2300),
    ((404.22, -62.3, -63.5), 1500),
    ((407.65, -51.86, -63.96), 0),
    ((403.61, -51.71, -63.92), 1000),
    ((403.61, -51.71, -63.92), 2000),
    ((403.61, -51.71, -63.92), 1000),
    ((403.61, -51.71, -63.92), 0),
];
const DUGHAL_PATH: Route = &[
    ((280.42, -82.86, -77.12), 0),
    ((287.64, -87.01, -76.79), 0),
    ((354.63, -64.95, -67.53), 0),
];
const REGINALD_PATH: Route = &[
    ((403.61, -52.71, -63.92), 4000),
    ((403.61, -52.71, -63.92), 4000),
    ((406.33, -54.87, -63.95), 0),
    ((403.86, -73.88, -62.02), 0),
    ((557.03, -119.71, -61.83), 0),
    ((573.4, -124.39, -65.07), 0),
    ((593.91, -130.29, -69.25), 0),
    ((593.21, -132.16, -69.25), 0),
    ((593.21, -132.16, -69.25), 3000),
    ((622.81, -135.55, -71.92), 0),
    ((634.68, -151.29, -70.32), 0),
    ((635.06, -153.25, -70.32), 0),
    ((635.06, -153.25, -70.32), 3000),
    ((635.06, -153.25, -70.32), 1500),
    ((655.25, -172.39, -73.72), 0),
    ((654.79, -226.3, -83.06), 0),
    ((622.85, -268.85, -83.96), 0),
    ((579.45, -275.56, -80.44), 0),
    ((561.19, -266.85, -75.59), 0),
    ((547.91, -253.92, -70.34), 0),
    ((549.2, -252.4, -70.34), 0),
    ((549.2, -252.4, -70.34), 4000),
    ((555.33, -269.16, -74.4), 0),
    ((554.31, -270.88, -74.4), 0),
    ((554.31, -270.88, -74.4), 4000),
    ((536.1, -249.6, -67.47), 0),
    ((520.94, -216.65, -59.28), 0),
    ((505.99, -148.74, -62.17), 0),
    ((484.21, -56.24, -62.43), 0),
    ((470.39, -6.01, -70.1), 0),
    ((451.27, 30.85, -70.07), 0),
    ((452.45, 29.85, -70.37), 1500),
    ((452.45, 29.85, -70.37), 7000),
    ((452.45, 29.85, -70.37), 10000),
    ((451.27, 31.85, -70.07), 0),
];
const TOBIAS_PATH: Route = &[
    ((549.21, -281.07, -75.27), 0),
    ((554.39, -267.39, -73.68), 0),
    ((533.59, -249.38, -67.04), 0),
    ((519.44, -217.02, -59.34), 0),
    ((506.55, -153.49, -62.34), 0),
];

pub(super) fn route(entry: u32, quest: u32) -> Option<(Route, u32)> {
    match (entry, quest) {
        (WINDSOR, QUEST) => Some((WINDSOR_PATH, 11)),
        (REGINALD, QUEST) => Some((REGINALD_PATH, 11)),
        (DUGHAL, QUEST) => Some((DUGHAL_PATH, 0)),
        (TOBIAS, QUEST) => Some((TOBIAS_PATH, 0)),
        _ => None,
    }
}

pub(super) fn start(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    if unit.map_id != MAP {
        return false;
    }
    let state = conditions::data(ctx, MAP, unit.instance_id, EVENT);
    if unit.entry == WINDSOR && state == Some(0) {
        conditions::set_jail_data(ctx, unit.instance_id, EVENT, STARTED);
        return true;
    }
    unit.entry != WINDSOR && state == Some(STARTED)
}

pub(super) fn free(ctx: &ReducerContext, prisoner: &WorldEntity, player: u64) {
    if prisoner.npc_flags & GOSSIP != 0
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(player)
            .is_some_and(|p| {
                p.is_player() && crate::helpers::in_same_partition(&p, MAP, prisoner.instance_id)
            })
    {
        ignatz::accept(ctx, prisoner.guid, player, prisoner.entry, QUEST);
    }
}

fn fails_group(entry: u32, quest: u32, same_life: bool) -> bool {
    same_life && quest == QUEST && matches!(entry, WINDSOR | REGINALD)
}

pub(super) fn died(ctx: &ReducerContext, entry: u32, actor: u64, instance: u64) {
    use super::ignatz::game_ignatz_escort;
    if ctx
        .db
        .game_ignatz_escort()
        .actor()
        .find(actor)
        .is_some_and(|row| {
            fails_group(
                entry,
                row.quest,
                row.life == super::current_life_seq(ctx, actor),
            )
        })
    {
        failed(ctx, instance);
        ignatz::died(ctx, actor);
    }
}

pub(super) fn failed(ctx: &ReducerContext, instance: u64) {
    if conditions::data(ctx, MAP, instance, EVENT) == Some(STARTED) {
        conditions::set_jail_data(ctx, instance, EVENT, FAILED);
    }
}

fn local(ctx: &ReducerContext, instance: u64, entry: u32) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(entry)
        .find(|u| crate::helpers::in_same_partition(u, MAP, instance) && !u.is_player())
}

// go_cell_doorAI::OnUse latches a separate signal for each door. The physical
// door can close again before the escort reaches the corresponding waypoint.
pub(crate) fn opened(ctx: &ReducerContext, door: &crate::GameObject) -> Result<(), String> {
    if door.map_id != MAP
        || door.instance_id == 0
        || !matches!(door.template_entry, 170561 | 170562 | 170566..=170569)
        || !crate::instance::run_is_live(ctx, door.instance_id, MAP)
    {
        return Ok(());
    }
    crate::encounter::set_encounter_data(ctx, door.instance_id, door.template_entry, 1)?;
    if door.template_entry == 170567 {
        if let Some(crest) = local(ctx, door.instance_id, 9680).filter(|npc| !npc.dead) {
            let at = crate::world::position(ctx, &crest);
            if (at.x - door.x).hypot(at.y - door.y).hypot(at.z - door.z) <= 50.0 {
                dialogue::say_by_guid(ctx, crest.guid, 5258);
            }
        }
    }
    Ok(())
}

fn signalled(ctx: &ReducerContext, instance: u64, door: u32) -> bool {
    crate::encounter::get_encounter_data(ctx, instance, door) != 0
}

fn consume(ctx: &ReducerContext, instance: u64, door: u32) {
    let _ = crate::encounter::set_encounter_data(ctx, instance, door, 0);
}

fn object(ctx: &ReducerContext, instance: u64, entry: u32) -> Option<crate::GameObject> {
    ctx.db
        .game_gameobject()
        .by_template_scope()
        .filter((entry, MAP, instance))
        .next()
}

#[derive(Debug, PartialEq)]
enum Cue {
    Talk(u32),
    Free(u32, u32, u32),
    Signal(u32, u32),
    OpenSupply,
    RemoveCrate,
    Handoff,
    Credit,
}

fn cue(entry: u32, point: u8) -> Option<Cue> {
    use Cue::*;
    Some(match (entry, point) {
        (WINDSOR, 1) => Talk(5205),
        (WINDSOR, 7) => Free(DUGHAL, 170562, 5207),
        (DUGHAL, 0) => Talk(5210),
        (DUGHAL, 1) => Signal(FIRST_ESCAPE, STARTED),
        (DUGHAL, 2) => Signal(FIRST_ESCAPE, DONE),
        (WINDSOR, 12) => Signal(SUPPLY, STARTED),
        (WINDSOR, 14) => OpenSupply,
        (WINDSOR, 16) => Talk(5215),
        (WINDSOR, 18) => RemoveCrate,
        (WINDSOR, 19) => Handoff,
        (REGINALD, 0) => Talk(5216),
        (REGINALD, 1) => Talk(5217),
        (REGINALD, 8) => Talk(5223),
        (REGINALD, 12) => Talk(5225),
        (REGINALD, 13) => Talk(5227),
        (REGINALD, 21) => Talk(5229),
        (REGINALD, 23) => Free(TOBIAS, 170566, 5230),
        (TOBIAS, 0) => Talk(5218),
        (TOBIAS, 2) => Signal(SECOND_ESCAPE, STARTED),
        (TOBIAS, 4) => Signal(SECOND_ESCAPE, DONE),
        (REGINALD, 24) => Talk(5221),
        (REGINALD, 31) => Talk(5231),
        (REGINALD, 32) => Credit,
        _ => return None,
    })
}

pub(super) fn reached(ctx: &ReducerContext, unit: &WorldEntity, player: u64, point: u8) {
    let instance = unit.instance_id;
    if conditions::data(ctx, MAP, instance, EVENT) != Some(STARTED) {
        return;
    }
    let say = |text| {
        let target = if matches!(text, 5207 | 5210 | 5214 | 5216 | 5221) {
            player
        } else {
            0
        };
        ignatz::say_to(ctx, unit.guid, text, target);
    };
    match cue(unit.entry, point) {
        Some(Cue::Talk(text)) => say(text),
        Some(Cue::Free(entry, door, text)) => {
            if !signalled(ctx, instance, door) {
                say(text);
            }
            if let Some(npc) = local(ctx, instance, entry)
                .filter(|u| !u.dead && crate::world::distance_sq(ctx, unit, u) <= 200.0 * 200.0)
            {
                let _ = apply_relay_npc_flags(ctx, npc.guid, GOSSIP, RelayFlagOperation::Add);
            }
        }
        Some(Cue::Signal(field, state)) => {
            if field == SUPPLY {
                say(5214);
            }
            conditions::set_jail_data(ctx, instance, field, state);
        }
        Some(Cue::OpenSupply) => {
            use crate::gameobject::game_gameobject_template;
            if let Some(door) =
                object(ctx, instance, 170561).filter(|_| !signalled(ctx, instance, 170561))
            {
                if let Some(tmpl) = ctx
                    .db
                    .game_gameobject_template()
                    .entry()
                    .find(door.template_entry)
                {
                    crate::gameobject::use_door_or_button(ctx, door, &tmpl);
                }
            }
        }
        Some(Cue::RemoveCrate) => {
            if let Some(go) = object(ctx, instance, 166872) {
                let _ = crate::gameobject::despawn_from_relay(ctx, go.guid);
            }
        }
        Some(Cue::Handoff) => {
            let at = crate::world::position(ctx, unit);
            let location = SummonLocation {
                x: at.x,
                y: at.y,
                z: at.z,
                orientation: 3.6,
                lifetime_ms: 0,
                despawn: SummonDespawn::WithCorpse,
            };
            match super::place_temporary_summon(ctx, unit, REGINALD, location) {
                Ok(guid) => {
                    conditions::set_jail_data(ctx, instance, SUPPLY, DONE);
                    ignatz::accept(ctx, guid, player, REGINALD, QUEST);
                }
                Err(error) => {
                    spacetimedb::log::warn!("Jail Break handoff: {error}");
                    failed(ctx, instance);
                    crate::quest::fail_script_group(ctx, player, QUEST);
                }
            }
        }
        Some(Cue::Credit) => {
            say(5232);
            crate::quest::group_event_happened(ctx, player, unit, QUEST);
            conditions::set_jail_data(ctx, instance, EVENT, DONE);
        }
        None => {
            if unit.entry == REGINALD {
                if let Some((door, _, line)) = cell(point) {
                    if !signalled(ctx, instance, door) {
                        say(line);
                    }
                }
            }
        }
    }
}

fn start_cell(opened: bool, living: usize, total: usize) -> bool {
    opened && living == total
}
// Reginald casts Windsor's Frenzy. Crest himself only speaks when the door opens.
fn battle_line(entry: u32) -> Option<u32> {
    match entry {
        9677 | 9681 => Some(5265),
        9678 | 9680 => Some(5249),
        _ => None,
    }
}

pub(super) fn aggro(ctx: &ReducerContext, reginald: &WorldEntity, target: u64) {
    let _ = crate::spell::cast_triggered(
        ctx,
        reginald.guid,
        15167,
        reginald.level as u8,
        reginald.guid,
    );
    if let Some(line) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target)
        .and_then(|u| battle_line(u.entry))
    {
        dialogue::say_by_guid(ctx, reginald.guid, line);
    }
}

fn cell(point: u8) -> Option<(u32, &'static [u32], u32)> {
    match point {
        7 => Some((170568, &[9681, 9677], 5222)),
        11 => Some((170569, &[9678], 5224)),
        20 => Some((170567, &[9680], 5228)),
        _ => None,
    }
}

// The scheduler advances next at arrival. A prisoner can finish between two polls.
fn waiting_for(entry: u32, next: u8) -> Option<u32> {
    match (entry, next) {
        (WINDSOR, 8) => Some(FIRST_ESCAPE),
        (REGINALD, 24) => Some(SECOND_ESCAPE),
        _ => None,
    }
}

pub(super) fn pause(ctx: &ReducerContext, unit: &WorldEntity, row: &mut IgnatzEscort) -> Pause {
    let instance = unit.instance_id;
    if let Some(field) = waiting_for(unit.entry, row.next) {
        if field == FIRST_ESCAPE
            && conditions::data(ctx, MAP, instance, field) == Some(0)
            && signalled(ctx, instance, 170562)
        {
            dialogue::say_by_guid(ctx, unit.guid, 5230);
            consume(ctx, instance, 170562);
        }
        if !matches!(
            conditions::data(ctx, MAP, instance, field),
            Some(STARTED | DONE)
        ) {
            return Pause::Wait(500);
        }
        if field == FIRST_ESCAPE && row.elapsed_ms == 0 {
            ignatz::say_to(ctx, unit.guid, 5213, row.player);
        }
    }
    if unit.entry != REGINALD {
        return Pause::Walking;
    }
    let Some((door, entries, _)) = row.next.checked_sub(1).and_then(cell) else {
        return Pause::Walking;
    };
    if row.summons.is_none() {
        let Some(actors) = entries
            .iter()
            .map(|&entry| local(ctx, instance, entry))
            .collect::<Option<Vec<_>>>()
        else {
            return Pause::Wait(500);
        };
        let living = actors.iter().filter(|npc| !npc.dead).count();
        if living == 0 {
            return Pause::Walking;
        }
        if !start_cell(signalled(ctx, instance, door), living, entries.len()) {
            return Pause::Wait(500);
        }
        consume(ctx, instance, door);
        for npc in &actors {
            let _ = apply_relay_faction(ctx, npc.guid, 54, false);
            crate::combat::arm_creature_engagement(ctx, npc.guid, unit.guid, false);
            match npc.entry {
                9677 => dialogue::say_by_guid(ctx, npc.guid, 5199),
                9678 => dialogue::say_by_guid(ctx, npc.guid, 5203),
                _ => {}
            }
        }
        row.summons = Some(actors.iter().map(|npc| npc.guid).collect());
    }
    if row.summons.iter().flatten().any(|&guid| {
        ctx.db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|npc| !npc.dead)
    }) {
        return Pause::Wait(500);
    }
    Pause::Walking
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_cell_waits_for_its_own_signal_and_all_its_prisoners() {
        for (point, opened) in [(7, 170568), (11, 170569), (20, 170567)] {
            let (door, prisoners, _) = cell(point).unwrap();
            let total = prisoners.len();
            assert!(!start_cell(false, total, total));
            assert!(!start_cell(door == opened, total - 1, total));
            assert!(start_cell(door == opened, total, total));
        }
    }
    #[test]
    fn crest_killer_draws_reginalds_frenzy_line_in_the_last_cell() {
        assert_eq!(cell(20), Some((170567, &[9680][..], 5228)));
        assert_eq!(battle_line(9680), Some(5249));
        assert_eq!(battle_line(9682), None);
    }

    #[test]
    fn accepting_jail_break_routes_windsor_through_the_supply_room_to_reginald() {
        assert!(route(WINDSOR, QUEST + 1).is_none());
        let (first, faction) = route(WINDSOR, QUEST).unwrap();
        assert_eq!((first.len(), faction), (20, 11));
        assert_eq!(cue(WINDSOR, 12), Some(Cue::Signal(SUPPLY, STARTED)));
        assert_eq!(cue(WINDSOR, 14), Some(Cue::OpenSupply));
        assert_eq!(cue(WINDSOR, 18), Some(Cue::RemoveCrate));
        assert_eq!(cue(WINDSOR, 19), Some(Cue::Handoff));
        let (second, faction) = route(REGINALD, QUEST).unwrap();
        assert_eq!((second.len(), faction), (35, 11));
        assert_eq!(first[19].0 .0, second[0].0 .0);
        assert_eq!(first[19].0 .2, second[0].0 .2);
    }

    #[test]
    fn dughal_and_tobias_release_only_their_own_windsor_at_the_escape_point() {
        for (escort, pause, prisoner, point, field) in [
            (WINDSOR, 7, DUGHAL, 1, FIRST_ESCAPE),
            (REGINALD, 23, TOBIAS, 2, SECOND_ESCAPE),
        ] {
            assert!(matches!(cue(escort, pause), Some(Cue::Free(id, _, _)) if id == prisoner));
            assert_eq!(waiting_for(escort, pause + 1), Some(field));
            assert_eq!(waiting_for(escort, pause + 2), None);
            assert_ne!(cue(prisoner, point - 1), Some(Cue::Signal(field, STARTED)));
            assert_eq!(cue(prisoner, point), Some(Cue::Signal(field, STARTED)));
            let (path, _) = route(prisoner, QUEST).unwrap();
            assert_eq!(
                cue(prisoner, path.len() as u8 - 1),
                Some(Cue::Signal(field, DONE))
            );
        }
    }

    #[test]
    fn reginald_clears_three_cells_before_credit_and_only_the_current_escort_fails_on_death() {
        assert_eq!(cell(7), Some((170568, &[9681, 9677][..], 5222)));
        assert_eq!(cell(11), Some((170569, &[9678][..], 5224)));
        assert_eq!(cell(20), Some((170567, &[9680][..], 5228)));
        assert_eq!(cell(23), None);
        let credits: Vec<_> = (0..REGINALD_PATH.len() as u8)
            .filter(|&point| cue(REGINALD, point) == Some(Cue::Credit))
            .collect();
        assert_eq!(credits, [32]);
        assert!(fails_group(REGINALD, QUEST, true));
        assert!(fails_group(WINDSOR, QUEST, true));
        assert!(!fails_group(REGINALD, QUEST, false));
        assert!(!fails_group(TOBIAS, QUEST, true));
    }
}
