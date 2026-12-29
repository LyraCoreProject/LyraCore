//! vmangos WarEffortEvent and BuildWarEffortWorldStates.
use lyracore_shared::constants::npc_flags;
use lyracore_shared::faction::{team_for_race, TEAM_HORDE};
use spacetimedb::{reducer, table, ReducerContext, Table};

use super::{active_if, GameEventState};
use crate::saved_variable::{get, SavedVariable};
use crate::{game_quest_objective, game_world_entity, WorldEntity};

pub(super) const CAMPAIGN: u32 = 84;
const STAGE: u32 = 30050;
const TRANSITION: u32 = 30051;
const GONG: u32 = 30052;
const HIVE_REWARD: u32 = 30055;
const COMPLETE: u32 = 12;

// Alliance then Horde for each objective. Stock variable, current and goal states, goal.
const FACTION: [(u32, u32, u32, u32); 20] = [
    (3575, 2002, 2003, 28_000),
    (3576, 2005, 2006, 22_000),
    (12359, 2011, 2012, 24_000),
    (3860, 2008, 2009, 18_000),
    (8836, 2057, 2058, 20_000),
    (2447, 2021, 2020, 96_000),
    (3820, 2047, 2048, 33_000),
    (4625, 2050, 2051, 19_000),
    (2318, 2060, 2061, 180_000),
    (4234, 2066, 2067, 60_000),
    (2319, 2063, 2064, 110_000),
    (8170, 2073, 2074, 60_000),
    (12210, 2098, 2099, 20_000),
    (12209, 2095, 2096, 10_000),
    (5095, 2092, 2093, 14_000),
    (13935, 2105, 2106, 10_000),
    (1251, 2076, 2077, 800_000),
    (3530, 2079, 2080, 250_000),
    (6450, 2082, 2083, 600_000),
    (8544, 2085, 2086, 250_000),
];
// Item, Alliance stock variable (Horde follows), current states, goal state and goal.
const SHARED: [(u32, u32, u32, u32, u32, u32); 5] = [
    (2840, 30024, 1997, 2018, 1998, 90_000),
    (8831, 30026, 2053, 2054, 2055, 26_000),
    (4304, 30028, 2069, 2070, 2071, 80_000),
    (6887, 30030, 2101, 2102, 2103, 17_000),
    (14529, 30032, 2088, 2089, 2090, 400_000),
];

#[table(accessor = game_war_effort_contributions)]
pub struct WarEffortContributions {
    #[primary_key]
    pub id: u8,
    pub rate: f32,
    pub period_secs: u32,
}
crate::outside_table_catalog!(game_war_effort_contributions);

/// Rate.WarEffortResourceComplete is a fraction of each goal per period.
#[reducer]
pub fn set_war_effort_contributions(
    ctx: &ReducerContext,
    rate: f32,
    period_secs: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if !rate.is_finite() || rate < 0.0 {
        return Err("War Effort rate must be finite and nonnegative".into());
    }
    let settings = ctx.db.game_war_effort_contributions();
    settings.id().delete(0);
    settings.insert(WarEffortContributions {
        id: 0,
        rate,
        period_secs,
    });
    Ok(())
}

fn contribute(amount: u32, goal: u32, rate: f32) -> u32 {
    if amount >= goal {
        return amount;
    }
    amount.saturating_add((goal as f32 * rate) as u32).min(goal)
}

fn automatic_stock(ctx: &ReducerContext, now: u32) {
    const LAST: u32 = 30054;
    let settings = ctx
        .db
        .game_war_effort_contributions()
        .id()
        .find(0)
        .unwrap_or(WarEffortContributions {
            id: 0,
            rate: 0.0,
            period_secs: 86_400,
        });
    if now.saturating_sub(get(ctx, LAST)) <= settings.period_secs {
        return;
    }
    SavedVariable {
        variable_id: LAST,
        value: now,
    }
    .save(ctx);
    if settings.rate == 0.0 {
        return;
    }
    let faction = FACTION.into_iter().map(|(id, _, _, goal)| (id, goal));
    let shared = SHARED
        .into_iter()
        .flat_map(|(_, id, _, _, _, goal)| [(id, goal), (id + 1, goal)]);
    for (variable_id, goal) in faction.chain(shared) {
        let old = get(ctx, variable_id);
        let value = contribute(old, goal, settings.rate);
        if value != old {
            SavedVariable { variable_id, value }.save(ctx);
        }
    }
}

fn collected(read: impl Fn(u32) -> u32) -> bool {
    FACTION.into_iter().all(|(id, _, _, goal)| read(id) >= goal)
        && SHARED
            .into_iter()
            .all(|(_, id, _, _, _, goal)| read(id) >= goal && read(id + 1) >= goal)
}

// HardcodedEvents.cpp warEffortStageEvents. Transport days accumulate.
fn required(entry: u32, stage: u32, rewards: u32) -> bool {
    match entry {
        CAMPAIGN => stage < COMPLETE,
        22 => stage <= 6,
        52 => stage <= COMPLETE,
        53 => (1..=COMPLETE).contains(&stage),
        54..=58 => (entry - 52..=11).contains(&stage),
        59 => stage == 10,
        61 => stage == 11,
        62..=64 => stage < COMPLETE && rewards & [1, 4, 2][(entry - 62) as usize] != 0,
        65 => (9..=11).contains(&stage),
        83 => stage <= 7,
        85 => (7..=11).contains(&stage),
        86 => stage == COMPLETE,
        _ => false,
    }
}

pub(super) fn state(ctx: &ReducerContext, entry: u32) -> GameEventState {
    let rewards = if (62..=64).contains(&entry) {
        get(ctx, HIVE_REWARD)
    } else {
        0
    };
    active_if(required(entry, get(ctx, STAGE), rewards))
}

fn ready(stage: u32, now: u32, changed: u32, gong: u32, stocked: impl FnOnce() -> bool) -> bool {
    let elapsed = now.saturating_sub(changed);
    match stage {
        0 => stocked(),
        1 => elapsed > 600,
        2..=6 => elapsed > 86_400,
        7 => gong != 0,
        8 => true,
        9 | 10 => elapsed > 14_400,
        11 => now.saturating_sub(gong) > 36_000,
        _ => false,
    }
}

pub(crate) fn gong_opened(ctx: &ReducerContext) {
    let now = crate::time::now_secs(ctx) as u32;
    SavedVariable {
        variable_id: GONG,
        value: now,
    }
    .save(ctx);
    if super::script_enabled(ctx, CAMPAIGN) {
        progress(ctx, now);
        super::reconcile(ctx);
    }
}

pub(super) fn progress(ctx: &ReducerContext, now: u32) {
    let stage = get(ctx, STAGE);
    let gong = get(ctx, GONG);
    if stage == 0 {
        automatic_stock(ctx, now);
    }
    if ready(stage, now, get(ctx, TRANSITION), gong, || {
        collected(|id| get(ctx, id))
    }) {
        if stage == 8 && gong == 0 {
            SavedVariable {
                variable_id: GONG,
                value: now,
            }
            .save(ctx);
        }
        match stage {
            8 => broadcast(ctx, 11432),
            11 => broadcast(ctx, 11649),
            _ => {}
        }
        for (variable_id, value) in [(STAGE, stage + 1), (TRANSITION, now)] {
            SavedVariable { variable_id, value }.save(ctx);
        }
    }
}

pub(super) fn waiting_for_gong(ctx: &ReducerContext) -> bool {
    matches!(get(ctx, STAGE), 7 | 8)
}

fn broadcast(ctx: &ReducerContext, id: u32) {
    use crate::{game_creature_ai_broadcast_text, native::game_native_player};
    use lyracore_protocol::codec::BattlegroundChat;
    let Some(line) = ctx.db.game_creature_ai_broadcast_text().id().find(id) else {
        return;
    };
    for player in ctx.db.game_native_player().iter() {
        let translated = lyracore_shared::chat::localized_broadcast_id(id, player.locale)
            .and_then(|key| ctx.db.game_creature_ai_broadcast_text().id().find(key));
        crate::native::battleground::chat(
            ctx,
            player.character_guid,
            BattlegroundChat::SystemNeutral,
            0,
            translated.as_ref().unwrap_or(&line).text_for_gender(0),
        );
    }
}

// world_event_wareffort.h, in SHARED order. Each category has two faction
// objectives per side and one shared objective with separate stock.
const PILES: [[[u32; 5]; 2]; 5] = [
    [
        [180780, 180781, 180782, 180783, 180784],
        [180839, 180840, 180841, 180842, 180843],
    ],
    [
        [180801, 180802, 180803, 180804, 180805],
        [180819, 180820, 180821, 180822, 180823],
    ],
    [
        [180692, 180693, 180694, 180695, 180696],
        [180813, 180814, 180815, 180816, 180817],
    ],
    [
        [180800, 180806, 180807, 180808, 180809],
        [180833, 180834, 180835, 180836, 180837],
    ],
    [
        [180674, 180675, 180676, 180677, 180678],
        [180827, 180828, 180829, 180830, 180831],
    ],
];

fn tiers(category: usize, team: usize, transport: Option<u32>, read: impl Fn(u32) -> u32) -> usize {
    if let Some(day) = transport {
        return (59 - day) as usize;
    }
    let (_, shared, _, _, _, mut goal) = SHARED[category];
    let mut stock = read(shared + team as u32);
    for index in [category * 4 + team, category * 4 + team + 2] {
        let (variable, _, _, required) = FACTION[index];
        goal += required;
        stock = stock.saturating_add(read(variable));
    }
    (0..5u32)
        .filter(|&i| stock >= goal - i * (goal / 5))
        .count()
}

fn transport_day(ctx: &ReducerContext) -> Option<u32> {
    (54..=58).rev().find(|&entry| super::running(ctx, entry))
}

pub(super) fn update_collectors(ctx: &ReducerContext) {
    const COLLECTORS: [u32; 30] = [
        15383, 15459, 15437, 15512, 15450, 15522, 15457, 15534, 15453, 15532, 15431, 15432, 15445,
        15434, 15446, 15448, 15456, 15455, 15451, 15452, 15460, 15469, 15477, 15508, 15515, 15525,
        15533, 15535, 15528, 15529,
    ];
    let transport = transport_day(ctx);
    let mut piles = Piles::default();
    for entry in COLLECTORS {
        let Some((item, _)) = lyracore_shared::gossip::collector(entry) else {
            continue;
        };
        for mut npc in ctx
            .db
            .game_world_entity()
            .by_entry()
            .filter(entry)
            .filter(|npc| !npc.dead)
        {
            update_piles(ctx, &npc, item, transport, &mut piles);
            if npc.npc_flags & npc_flags::QUESTGIVER != 0 && close_if_supplied(ctx, &mut npc, item)
            {
                npc.update(ctx);
            }
        }
    }
}

#[derive(Default)]
struct Piles {
    levels: [[Option<usize>; 2]; SHARED.len()],
    objects: std::collections::HashMap<(u32, u32, u64), Vec<crate::gameobject::GameObject>>,
}

fn update_piles(
    ctx: &ReducerContext,
    npc: &WorldEntity,
    item: u32,
    transport: Option<u32>,
    piles: &mut Piles,
) {
    use crate::game_gameobject;
    let category = SHARED
        .iter()
        .position(|row| row.0 == item)
        .or_else(|| FACTION.iter().position(|row| row.0 == item).map(|i| i / 4));
    let Some(category) = category else { return };
    let team = usize::from(!matches!(npc.faction_template, 12 | 55 | 80 | 875));
    let count = *piles.levels[category][team]
        .get_or_insert_with(|| tiers(category, team, transport, |id| get(ctx, id)));
    let at = crate::world::position(ctx, npc);
    for (i, entry) in PILES[category][team].into_iter().enumerate() {
        let key = (entry, npc.map_id, npc.instance_id);
        let pile = piles
            .objects
            .entry(key)
            .or_insert_with(|| {
                ctx.db
                    .game_gameobject()
                    .by_template_scope()
                    .filter(key)
                    .collect()
            })
            .iter()
            .filter_map(|go| {
                let distance =
                    (go.x - at.x).powi(2) + (go.y - at.y).powi(2) + (go.z - at.z).powi(2);
                (distance <= 50.0 * 50.0).then_some((distance, go))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.guid.cmp(&b.1.guid)));
        let Some((_, go)) = pile else { continue };
        if i < count && go.despawned {
            let spawn = crate::gameobject::spawn_guid_of(ctx, go);
            if crate::gameobject::summon_from_relay(
                ctx,
                (go.map_id, go.instance_id),
                spawn,
                1_209_600,
            )
            .is_err()
                && super::spawn_shows(ctx, spawn)
            {
                crate::gameobject::show_for_events(ctx, go.guid, true);
            }
        } else if i >= count && !go.despawned {
            crate::gameobject::show_for_events(ctx, go.guid, false);
        } else {
            continue;
        }
        *piles = Piles::default();
    }
}

pub(crate) fn append(ctx: &ReducerContext, states: &mut Vec<(u32, i32)>) {
    if super::running(ctx, CAMPAIGN) {
        use crate::saved_variable::game_saved_variable;
        // One small set of saved counters supplies all thirty objectives in this packet.
        let stock: std::collections::BTreeMap<_, _> = ctx
            .db
            .game_saved_variable()
            .iter()
            .map(|row| (row.variable_id, row.value))
            .collect();
        objectives(
            states,
            |variable| stock.get(&variable).copied().unwrap_or_default(),
            |event| super::running(ctx, event),
        );
    }
}

/// Current world state, stock and goal for one collector. Shared stock belongs
/// to the collector's faction, while the greeting follows the visiting player.
pub(crate) fn collector_stock(
    ctx: &ReducerContext,
    item: u32,
    faction: u32,
) -> Option<(u32, u32, u32)> {
    let horde = !matches!(faction, 12 | 55 | 80 | 875);
    let (variable, state, goal) = objective(item, horde)?;
    Some((state, get(ctx, variable), goal))
}

fn objective(item: u32, horde: bool) -> Option<(u32, u32, u32)> {
    if let Some((_, variable, alliance_state, horde_state, _, goal)) =
        SHARED.into_iter().find(|row| row.0 == item)
    {
        return Some(if horde {
            (variable + 1, horde_state, goal)
        } else {
            (variable, alliance_state, goal)
        });
    }
    let (_, state, _, goal) = FACTION.into_iter().find(|row| row.0 == item)?;
    Some((item, state, goal))
}

pub(crate) fn prepare_collector(ctx: &ReducerContext, npc: &mut WorldEntity) {
    if let Some((item, _)) = lyracore_shared::gossip::collector(npc.entry) {
        // npc_AQwar_collectorAI starts with a zero timer before its minute cadence.
        update_piles(ctx, npc, item, transport_day(ctx), &mut Piles::default());
        close_if_supplied(ctx, npc, item);
    }
}

fn close_if_supplied(ctx: &ReducerContext, npc: &mut WorldEntity, item: u32) -> bool {
    let reached = collector_stock(ctx, item, npc.faction_template)
        .is_some_and(|(_, stock, goal)| stock >= goal);
    if reached {
        npc.npc_flags &= !npc_flags::QUESTGIVER;
    }
    reached
}

/// QuestComplete_npc_AQwar_collector handles the end script after a successful reward.
pub(crate) fn reward_collector(
    ctx: &ReducerContext,
    entry: u32,
    giver: u64,
    character: u64,
    quest: u32,
) -> bool {
    let Some((item, _)) = lyracore_shared::gossip::collector(entry) else {
        return false;
    };
    let Some(first) = ctx
        .db
        .game_quest_objective()
        .by_quest()
        .filter(&quest)
        .filter(|row| row.kind == lyracore_shared::quest::objective_kind::COLLECT_ITEM)
        .min_by_key(|row| row.obj_index)
    else {
        return false;
    };
    if first.target_entry != item || first.required_count == 0 {
        return false;
    }
    let entities = ctx.db.game_world_entity();
    let Some(player) = entities.guid().find(character) else {
        return false;
    };
    let Some(mut npc) = entities.guid().find(giver) else {
        return false;
    };
    // The player contributes to their own team. The NPC checks its team's total.
    let Some((variable_id, _, _)) = objective(item, team_for_race(player.race()) == TEAM_HORDE)
    else {
        return false;
    };
    SavedVariable {
        variable_id,
        value: get(ctx, variable_id).wrapping_add(first.required_count),
    }
    .save(ctx);
    let flags = npc.npc_flags;
    if close_if_supplied(ctx, &mut npc, item) {
        if npc.npc_flags != flags {
            npc = npc.update(ctx);
        }
        const EMOTE_ONESHOT_CHEER: u32 = 4;
        let _ = crate::creatures::rest::play_emote(ctx, npc, EMOTE_ONESHOT_CHEER, 0);
    }
    true
}

fn objectives(
    states: &mut Vec<(u32, i32)>,
    stock: impl Fn(u32) -> u32,
    active: impl Fn(u32) -> bool,
) {
    for (variable, current, required, goal) in FACTION {
        states.extend([(current, stock(variable) as i32), (required, goal as i32)]);
    }
    for (_, variable, alliance, horde, required, goal) in SHARED {
        states.extend([
            (alliance, stock(variable) as i32),
            (horde, stock(variable + 1) as i32),
            (required, goal as i32),
        ]);
    }
    if let Some(event) = (54..=58).rev().find(|&event| active(event)) {
        states.push((2113, (59 - event) as i32));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_stock_caps_each_goal_and_piles_follow_the_latest_transport_day() {
        assert_eq!(contribute(90, 100, 0.25), 100);
        assert_eq!(contribute(110, 100, 0.25), 110);
        assert_eq!(contribute(0, 99, 0.1), 9);
        assert_eq!(
            tiers(0, 0, None, |id| if id == 30024 { 28_400 } else { 0 }),
            1
        );
        assert_eq!(
            tiers(0, 1, None, |id| if id == 30024 { 28_400 } else { 0 }),
            0
        );
        assert_eq!(tiers(3, 1, Some(54), |_| 0), 5);
        assert_eq!(tiers(3, 1, Some(58), |_| u32::MAX), 1);
    }

    #[test]
    fn only_shared_supplies_use_separate_team_counters() {
        for (item, variable, alliance, horde, _, goal) in SHARED {
            assert_eq!(objective(item, false), Some((variable, alliance, goal)));
            assert_eq!(objective(item, true), Some((variable + 1, horde, goal)));
        }
        for (item, state, _, goal) in FACTION {
            for horde in [true, false] {
                assert_eq!(objective(item, horde), Some((item, state, goal)));
            }
        }
    }

    #[test]
    fn both_factions_must_finish_before_the_five_transport_days() {
        assert!(!collected(|id| if id == 30033 {
            399_999
        } else {
            u32::MAX
        }));
        assert!(collected(|_| u32::MAX));
        for (stage, delay) in [(1, 600), (2, 86400), (6, 86400), (9, 14400), (10, 14400)] {
            assert!(!ready(stage, delay + 5, 5, 0, || unreachable!()));
            assert!(ready(stage, delay + 6, 5, 0, || unreachable!()));
        }
        for stage in 2..=6 {
            assert_eq!(
                (54..=58).filter(|&id| required(id, stage, 0)).count() as u32,
                stage - 1
            );
        }
    }

    #[test]
    fn the_gong_opens_the_gate_and_times_the_end_of_battle() {
        assert!(!ready(7, 100, 0, 0, || false));
        assert!(ready(7, 100, 0, 100, || false));
        assert!(required(83, 7, 0));
        assert!(!required(83, 8, 0));
        assert!(required(64, 9, 2));
        assert!(!required(63, 9, 2));
        assert!(!ready(11, 36100, 30000, 100, || false));
        assert!(ready(11, 36101, 30000, 100, || false));
        assert_eq!(
            (1..=86)
                .filter(|&id| required(id, 12, 7))
                .collect::<Vec<_>>(),
            [52, 53, 86]
        );
    }

    #[test]
    fn warsong_keeps_its_seven_states_before_the_war_effort_objectives() {
        let mut states = vec![
            (1581, 0),
            (1582, 0),
            (1545, 0),
            (1546, 0),
            (1601, 3),
            (2339, 1),
            (2338, 1),
        ];
        objectives(&mut states, |_| 0, |_| false);
        let (_, packet) =
            lyracore_protocol::codec::build_initial_world_states(489, 3277, &[], &states);
        assert_eq!(&packet[8..10], &171u16.to_le_bytes());
        let state = |i: usize| &packet[10 + i * 8..14 + i * 8];
        assert_eq!(state(115), &2338u32.to_le_bytes());
        assert_eq!(state(116), &2002u32.to_le_bytes());
        assert_eq!(state(170), &2090u32.to_le_bytes());
    }

    #[test]
    fn faction_and_shared_stock_precede_the_latest_transport_day() {
        let mut states = vec![(1581, 2)];
        objectives(&mut states, |id| id, |_| false);
        assert_eq!(states.len(), 56);
        assert_eq!(
            &states[..5],
            &[
                (1581, 2),
                (2002, 3575),
                (2003, 28000),
                (2005, 3576),
                (2006, 22000)
            ]
        );
        assert_eq!(
            &states[41..44],
            &[(1997, 30024), (2018, 30025), (1998, 90000)]
        );
        assert_eq!(states.last(), Some(&(2090, 400000)));
        for day in 1..=5 {
            states.clear();
            objectives(&mut states, |_| 0, |event| event <= 53 + day);
            assert_eq!(states.len(), 56);
            assert_eq!(states.last(), Some(&(2113, 6 - day as i32)));
        }
    }
}
