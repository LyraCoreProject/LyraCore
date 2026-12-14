// vmangos `GameEventMgr` spawn, creature data, quest and mail rules; read
// docs/schema.md#game-events first.

use std::collections::BTreeMap;

use spacetimedb::{
    log, reducer, table, ReducerContext, ScheduleAt, SpacetimeType, Table, TimeDuration,
};

mod darkmoon_faire;
mod invasions;
pub(crate) use invasions::{dragon_entry, invader_died, rift_population};
pub(crate) mod mail;
pub(crate) mod scourge;
pub(crate) mod war_effort;

/// One vmangos `game_event` row: its calendar on the Realm Clock.
#[table(accessor = game_event, index(accessor = by_holiday, btree(columns = [holiday_id])))]
pub struct GameEvent {
    #[primary_key]
    pub event_entry: u32,
    pub start_secs: i64,
    pub end_secs: i64,
    pub occurrence_mins: u32,
    pub length_mins: u32,
    // vmangos `hardcoded`: its script runs it; events without a script stay stopped.
    pub scripted: bool,
    // vmangos `disabled`, or left out of patch 1.12: nothing runs or stops it.
    pub disabled: bool,
    pub description: String,
    #[default(0u32)]
    pub holiday_id: u32,
}

/// A Game Event Link from vmangos `game_event_creature` or `game_event_gameobject`.
#[table(
    accessor = game_event_link,
    index(accessor = by_spawn, btree(columns = [spawn_guid])),
    index(accessor = by_event, btree(columns = [event_entry]))
)]
pub struct GameEventLink {
    #[primary_key]
    pub link_id: u64,
    // A creature spawn's source guid, or a world GameObject's guid or pool point guid.
    pub spawn_guid: u64,
    pub event_entry: u32,
    // A negative vmangos event id: the spawn shows while the event does not run.
    pub while_inactive: bool,
}

/// A top-level GameObject pool that rolls only while its Game Event runs.
#[table(accessor = game_event_pool, index(accessor = by_event, btree(columns = [event_entry])))]
pub struct GameEventPool {
    #[primary_key]
    pub pool_id: u32,
    pub event_entry: u32,
}

/// A quest from vmangos `game_event_quest`: its givers offer it only while its event runs.
#[table(accessor = game_event_quest)]
pub struct GameEventQuest {
    #[primary_key]
    pub quest_entry: u32,
    pub event_entry: u32,
}

/// A vmangos `game_event_creature_data` row: what a creature spawn becomes while its event runs.
#[table(
    accessor = game_event_creature_data,
    index(accessor = by_spawn, btree(columns = [spawn_guid])),
    index(accessor = by_event, btree(columns = [event_entry]))
)]
#[derive(Clone, Debug, PartialEq)]
pub struct GameEventCreatureData {
    #[primary_key]
    pub data_id: u64,
    // A creature spawn's source guid, as in `game_event_link`.
    pub spawn_guid: u64,
    pub event_entry: u32,
    // The creature template it takes; 0 keeps its own.
    pub creature_entry: u32,
    // The item entries its virtual equipment shows; all three 0 keep its own.
    pub main_hand: u32,
    pub off_hand: u32,
    pub ranged: u32,
    // Cast on itself as the event starts and taken off as it stops; 0 for none.
    pub start_spell: u32,
    // Cast on itself as the event stops; 0 for none.
    pub end_spell: u32,
    // An explicit model takes priority over the template. Zero leaves the choice to it.
    #[default(0)]
    pub display_id: u32,
    #[default(0)]
    pub alternate_display_id: u32,
    // Each choice is four little-endian u32s: weight, main hand, off hand, ranged.
    #[default(None::<Vec<u8>>)]
    pub equipment_choices: Option<Vec<u8>>,
}

fn equipment_options(bytes: &[u8]) -> impl Iterator<Item = (u32, [u32; 3])> + Clone + '_ {
    bytes.chunks_exact(16).map(|row| {
        let [weight, a, b, c] =
            std::array::from_fn(|i| u32::from_le_bytes(row[i * 4..i * 4 + 4].try_into().unwrap()));
        (weight, [a, b, c])
    })
}

fn pick_equipment(bytes: &[u8], draw: u64) -> Option<[u32; 3]> {
    let choices = equipment_options(bytes);
    let total: u64 = choices.clone().map(|(weight, _)| u64::from(weight)).sum();
    let mut roll = draw.checked_rem(total)?;
    for (weight, items) in choices {
        if roll < u64::from(weight) {
            return Some(items);
        }
        roll -= u64::from(weight);
    }
    None
}

impl GameEventCreatureData {
    fn fixed_equipment(&self) -> Option<[u32; 3]> {
        let items = [self.main_hand, self.off_hand, self.ranged];
        (items != [0; 3]).then_some(items)
    }

    pub(crate) fn equipment(&self, ctx: &ReducerContext) -> Option<[u32; 3]> {
        let choices = self.equipment_choices.as_deref().unwrap_or_default();
        if choices.is_empty() {
            self.fixed_equipment()
        } else {
            pick_equipment(choices, ctx.random())
        }
    }

    pub(crate) fn includes_equipment(&self, items: [u32; 3]) -> bool {
        self.fixed_equipment() == Some(items)
            || equipment_options(self.equipment_choices.as_deref().unwrap_or_default())
                .any(|(weight, choice)| weight > 0 && items == choice)
    }
}

#[test]
fn event_equipment_draws_weighted_whole_sets() {
    let bytes: Vec<_> = [3u32, 1, 2, 3, 0, 4, 5, 6, 1, 7, 8, 9]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    assert_eq!(pick_equipment(&bytes, 2), Some([1, 2, 3]));
    assert_eq!(pick_equipment(&bytes, 3), Some([7, 8, 9]));
    assert_eq!(pick_equipment(&bytes, 4), Some([1, 2, 3]));
    assert_eq!(pick_equipment(&bytes[16..32], 0), None);
}

/// The state an event's spawns are being brought to, and how far that has come.
#[table(accessor = game_event_status)]
#[derive(Clone, Debug, PartialEq)]
pub struct GameEventStatus {
    #[primary_key]
    pub event_entry: u32,
    pub state: GameEventState,
    // The lowest link, pool and creature data row not yet brought to `state`; the type's maximum
    // once all are.
    pub next_link_id: u64,
    pub next_pool_id: u32,
    #[default(u64::MAX)]
    pub next_creature_data_id: u64,
}

/// Scheduled events release Operator holds on restart. Script commands yield at the next calendar pass.
#[table(accessor = game_event_override)]
pub struct GameEventOverride {
    #[primary_key]
    pub event_entry: u32,
    pub running: bool,
    #[default(false)]
    pub until_next_pass: bool,
}

/// Event.Announce defaults to off. The singleton exists only while enabled.
#[table(accessor = game_event_announcements)]
pub struct GameEventAnnouncements {
    #[primary_key]
    pub id: u8,
}

#[reducer]
pub fn set_game_event_announcements(ctx: &ReducerContext, enabled: bool) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let setting = ctx.db.game_event_announcements();
    if !enabled {
        setting.id().delete(0u8);
    } else if setting.id().find(0u8).is_none() {
        setting.insert(GameEventAnnouncements { id: 0 });
    }
    Ok(())
}

#[table(accessor = game_event_schedule, scheduled(tick_game_events))]
pub struct GameEventSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
}

// Campaign loot delays count GameEventMgr updates, independent of the mail and spawn budget.
#[table(accessor = game_campaign_schedule, scheduled(tick_campaigns))]
pub struct CampaignSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
}

// No Package claims or reads Game Event rows.
crate::outside_table_catalog!(
    game_event,
    game_event_link,
    game_event_pool,
    game_event_quest,
    game_event_creature_data,
    game_event_status,
    game_event_override,
    game_event_announcements,
    game_event_schedule,
    game_campaign_schedule
);

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameEventState {
    Active,
    Inactive,
    /// Neither the calendar nor an Operator runs or stops it, so no spawn tied to it shows.
    Unscheduled,
}

// One pass a minute keeps each calendar boundary within a minute and corrects a missed one.
pub(crate) const GAME_EVENT_TICK_MICROS: i64 = 60_000_000;

// One pass changes at most this many spawns, pools and creatures and sends at most this many
// letters; the next pass carries on there.
pub(crate) const CHANGES_PER_PASS: usize = 500;

const DAY_SECS: i64 = 86_400;
const YEAR_MINS: u32 = 525_600;

/// When an event runs, as vmangos `CheckOneGameEvent` reads `game_event`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Occurrence {
    pub start_secs: i64,
    pub end_secs: i64,
    pub occurrence_mins: u32,
    pub length_mins: u32,
}

impl GameEvent {
    fn occurrence(&self) -> Occurrence {
        Occurrence {
            start_secs: self.start_secs,
            end_secs: self.end_secs,
            occurrence_mins: self.occurrence_mins,
            length_mins: self.length_mins,
        }
    }
}

impl GameEventStatus {
    fn settled(&self) -> bool {
        self.next_link_id == u64::MAX
            && self.next_pool_id == u32::MAX
            && self.next_creature_data_id == u64::MAX
    }
}

fn is_leap_year(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// The 29 Februaries from `start_secs` up to `now_secs`, which a yearly event skips over to keep
/// its calendar date; the deliberate deviations in `conformance/features/world/game_events.toml`.
fn leap_days(start_secs: i64, now_secs: i64) -> i64 {
    let year_of =
        |secs: i64| lyracore_shared::calendar::civil_from_days(secs.div_euclid(DAY_SECS)).0;
    (year_of(start_secs)..=year_of(now_secs))
        .filter(|&year| is_leap_year(year))
        .map(|year| lyracore_shared::calendar::days_from_civil(year, 2, 29) * DAY_SECS)
        .filter(|&leap_day| start_secs <= leap_day && leap_day < now_secs)
        .count() as i64
}

/// Whether the calendar runs the event at `now_secs`: inside its start and end, within its length
/// of the latest occurrence.
pub(crate) fn in_window(occurrence: Occurrence, now_secs: i64) -> bool {
    let Occurrence {
        start_secs,
        end_secs,
        occurrence_mins,
        length_mins,
    } = occurrence;
    if occurrence_mins == 0 || length_mins == 0 || now_secs < start_secs || now_secs >= end_secs {
        return false;
    }
    let skipped = if occurrence_mins == YEAR_MINS && length_mins < YEAR_MINS {
        leap_days(start_secs, now_secs) * DAY_SECS
    } else {
        0
    };
    (now_secs - start_secs - skipped).rem_euclid(i64::from(occurrence_mins) * 60)
        < i64::from(length_mins) * 60
}

/// vmangos `GameEventMgr::Update`: a disabled or zero-length event is not checked, a scripted
/// one follows its script or stays stopped without one, and an Operator's start or stop wins.
pub(crate) fn event_state(
    event: Option<&GameEvent>,
    running: Option<bool>,
    now_secs: i64,
) -> GameEventState {
    let Some(event) = event.filter(|event| event.length_mins > 0) else {
        return GameEventState::Unscheduled;
    };
    match running {
        Some(true) => GameEventState::Active,
        Some(false) => GameEventState::Inactive,
        None if event.disabled => GameEventState::Unscheduled,
        None if event.scripted => {
            darkmoon_faire::state(event.event_entry, now_secs).unwrap_or(GameEventState::Inactive)
        }
        None if in_window(event.occurrence(), now_secs) => GameEventState::Active,
        None => GameEventState::Inactive,
    }
}

/// Whether a spawn shows, from each of its links' `while_inactive` and event state. One running
/// event of its plain links is enough; every event it shows without must be stopped.
pub(crate) fn shows_for(links: impl IntoIterator<Item = (bool, GameEventState)>) -> bool {
    let mut needs_running = false;
    let mut running = false;
    for (while_inactive, state) in links {
        if while_inactive {
            if state != GameEventState::Inactive {
                return false;
            }
        } else {
            needs_running = true;
            running |= state == GameEventState::Active;
        }
    }
    !needs_running || running
}

/// A new state restarts links and pools. Creature data follows starts and stops only:
/// vmangos initializes an inactive event by spawning its negative links. Switching between
/// inactive and unscheduled must also keep the cursor of any unfinished stop.
fn retarget(
    status: Option<GameEventStatus>,
    event_entry: u32,
    state: GameEventState,
    started: bool,
) -> GameEventStatus {
    let next_creature_data_id = match status {
        Some(status) if status.state == state => return status,
        _ if state == GameEventState::Active || started => 0,
        Some(status) => status.next_creature_data_id,
        None => u64::MAX,
    };
    GameEventStatus {
        event_entry,
        state,
        next_link_id: 0,
        next_pool_id: 0,
        next_creature_data_id,
    }
}

/// The part of a pass's budget each of `pending` events gets first, so one large event cannot
/// hold back the others; what is left goes to them in order.
fn fair_share(budget: usize, pending: usize) -> usize {
    (budget / pending.max(1)).max(1)
}

fn state_of(ctx: &ReducerContext, event_entry: u32, now_secs: i64) -> GameEventState {
    let Some(event) = ctx.db.game_event().event_entry().find(event_entry) else {
        return GameEventState::Unscheduled;
    };
    resolved_state(ctx, &event, now_secs)
}

fn operator_hold(ctx: &ReducerContext, entry: u32) -> Option<bool> {
    ctx.db
        .game_event_override()
        .event_entry()
        .find(entry)
        .map(|row| row.running)
}

fn active_if(running: bool) -> GameEventState {
    if running {
        GameEventState::Active
    } else {
        GameEventState::Inactive
    }
}

fn script_enabled(ctx: &ReducerContext, entry: u32) -> bool {
    ctx.db
        .game_event()
        .event_entry()
        .find(entry)
        .is_some_and(|row| {
            row.length_mins > 0
                && operator_hold(ctx, entry).unwrap_or(row.scripted && !row.disabled)
        })
}

// FireworksShow and ToastingGoblets use the Realm Clock's UTC hour.
fn celebration(entry: u32, now: i64, active: impl Fn(u32) -> bool) -> bool {
    let hour = now.rem_euclid(DAY_SECS) / 3600;
    let minute = now.rem_euclid(3600) / 60;
    if (7..18).contains(&hour) {
        return false;
    }
    match entry {
        6 => minute < 10 && [34, 38, 41, 42].into_iter().any(active),
        39 => (10..=20).contains(&minute) && (active(34) || active(38)),
        _ => false,
    }
}

fn resolved_state(ctx: &ReducerContext, event: &GameEvent, now: i64) -> GameEventState {
    let entry = event.event_entry;
    let forced = operator_hold(ctx, entry);
    let scheduled = event_state(Some(event), forced, now);
    if event.length_mins == 0 || forced == Some(false) {
        return scheduled;
    }
    // Completion ends these campaigns even after an Operator start.
    let enabled = forced == Some(true) || (event.scripted && !event.disabled);
    match entry {
        scourge::INVASION if enabled => scourge::state(ctx, entry),
        war_effort::CAMPAIGN if enabled => war_effort::state(ctx, entry),
        _ if forced.is_some() => scheduled,
        crate::creatures::festival::MINIONS if enabled => {
            active_if(crate::creatures::festival::minions_active(ctx))
        }
        6 | 39 if enabled => active_if(celebration(entry, now, |id| running(ctx, id))),
        13 | 66 if enabled => active_if(invasions::due(ctx, entry, now)),
        68..=75 if running(ctx, 13) => invasions::element(ctx, entry),
        90..=99 if script_enabled(ctx, scourge::INVASION) => scourge::state(ctx, entry),
        22 | 52..=65 | 83 | 85 | 86 if script_enabled(ctx, war_effort::CAMPAIGN) => {
            war_effort::state(ctx, entry)
        }
        _ => scheduled,
    }
}

// vMaNGOS d9173eca GameEventMgr::StartEvent/StopEvent, lines 72-113.
// Stop backs up by minutes. The end repair adds the raw length in seconds.
fn overwrite_window(event: &mut GameEvent, start: bool, now: i64) {
    let length = i64::from(event.length_mins);
    event.start_secs = if start { now } else { now - length * 60 };
    if event.end_secs <= event.start_secs {
        event.end_secs = event.start_secs + length;
    }
}

pub(crate) fn script_event(
    ctx: &ReducerContext,
    event_entry: u32,
    start: bool,
    overwrite: bool,
) -> Result<(), String> {
    let events = ctx.db.game_event();
    let mut event = events
        .event_entry()
        .find(event_entry)
        .filter(|row| row.length_mins > 0)
        .ok_or_else(|| format!("unknown or zero-length game event {event_entry}"))?;
    if overwrite {
        overwrite_window(&mut event, start, crate::time::now_secs(ctx) as i64);
        events.event_entry().update(event);
    }
    let overrides = ctx.db.game_event_override();
    if overrides
        .event_entry()
        .find(event_entry)
        .is_none_or(|row| row.until_next_pass)
    {
        overrides.event_entry().delete(event_entry);
        overrides.insert(GameEventOverride {
            event_entry,
            running: start,
            until_next_pass: true,
        });
    }
    reconcile(ctx);
    Ok(())
}

fn clear_script_commands(ctx: &ReducerContext) {
    let overrides = ctx.db.game_event_override();
    for row in overrides
        .iter()
        .filter(|row| row.until_next_pass)
        .collect::<Vec<_>>()
    {
        overrides.event_entry().delete(row.event_entry);
    }
}

fn progress(ctx: &ReducerContext) {
    let now = crate::time::now_secs(ctx) as u32;
    if script_enabled(ctx, war_effort::CAMPAIGN) {
        war_effort::progress(ctx, now);
    }
    scourge::progress(ctx, now);
    invasions::progress(ctx, now);
}

/// vmangos `GameEventMgr::IsActiveEvent`, which `CONDITION_ACTIVE_GAME_EVENT` reads.
pub(crate) fn running(ctx: &ReducerContext, event_entry: u32) -> bool {
    state_of(ctx, event_entry, crate::time::now_secs(ctx) as i64) == GameEventState::Active
}

/// vmangos `GameEventMgr::IsActiveHoliday` checks all events for the holiday.
pub(crate) fn holiday_running(ctx: &ReducerContext, holiday_id: u32) -> bool {
    holiday_id != 0
        && ctx
            .db
            .game_event()
            .by_holiday()
            .filter(holiday_id)
            .any(|event| running(ctx, event.event_entry))
}

/// vmangos `Quest::IsActive`: whether givers offer `quest_entry` now.
pub(crate) fn quest_offered(ctx: &ReducerContext, quest_entry: u32) -> bool {
    if quest_entry == crate::creatures::riggle::QUEST && !crate::creatures::riggle::open(ctx) {
        return false;
    }
    use crate::quest::game_quest_acceptance;
    if ctx
        .db
        .game_quest_acceptance()
        .quest_entry()
        .find(quest_entry)
        .is_some_and(|rule| rule.disabled)
    {
        return false;
    }
    ctx.db
        .game_event_quest()
        .quest_entry()
        .find(quest_entry)
        .is_none_or(|quest| running(ctx, quest.event_entry))
}

/// Whether any Game Event Link exists; until the `events` family is imported, none does.
pub(crate) fn links_exist(ctx: &ReducerContext) -> bool {
    ctx.db.game_event_link().count() > 0
}

/// The link's `while_inactive` and event state, as the spawn's visibility reads them. Only an
/// event's start excludes a pool member (vmangos `PoolObject::exclude`) and an Unscheduled event
/// never starts, so a pool member's absence link to one reads as stopped.
fn link_state(
    ctx: &ReducerContext,
    link: &GameEventLink,
    state: GameEventState,
) -> (bool, GameEventState) {
    let never_excluded = link.while_inactive
        && state == GameEventState::Unscheduled
        && (crate::gameobject::pool_point_id_of(link.spawn_guid).is_some()
            || crate::creatures::population::is_pool_member(ctx, link.spawn_guid));
    let state = if never_excluded {
        GameEventState::Inactive
    } else {
        state
    };
    (link.while_inactive, state)
}

/// Whether the creature spawn source or world GameObject `spawn_guid` shows now.
pub(crate) fn spawn_shows(ctx: &ReducerContext, spawn_guid: u64) -> bool {
    let now = crate::time::now_secs(ctx) as i64;
    shows_for(
        ctx.db
            .game_event_link()
            .by_spawn()
            .filter(spawn_guid)
            .map(|link| link_state(ctx, &link, state_of(ctx, link.event_entry, now))),
    )
}

/// Whether the spawn's links of one sign let it show now.
fn links_show(ctx: &ReducerContext, spawn_guid: u64, while_inactive: bool) -> bool {
    let now = crate::time::now_secs(ctx) as i64;
    shows_for(
        ctx.db
            .game_event_link()
            .by_spawn()
            .filter(spawn_guid)
            .filter(|link| link.while_inactive == while_inactive)
            .map(|link| link_state(ctx, &link, state_of(ctx, link.event_entry, now))),
    )
}

/// vmangos `PoolManager::SetExcludeObject`: an event the pool member shows without is running.
pub(crate) fn kept_out_of_pools(ctx: &ReducerContext, spawn_guid: u64) -> bool {
    !links_show(ctx, spawn_guid, true)
}

/// Whether the event that gates the creature pool member's whole pool does not run.
pub(crate) fn pool_event_stopped(ctx: &ReducerContext, spawn_guid: u64) -> bool {
    !links_show(ctx, spawn_guid, false)
}

/// Whether the top-level GameObject pool `pool_id` may roll now.
pub(crate) fn pool_shows(ctx: &ReducerContext, pool_id: u32) -> bool {
    let now = crate::time::now_secs(ctx) as i64;
    ctx.db
        .game_event_pool()
        .pool_id()
        .find(pool_id)
        .is_none_or(|pool| state_of(ctx, pool.event_entry, now) == GameEventState::Active)
}

/// The data rows of the creature spawn's running events, in the order they apply.
fn worn_data(
    ctx: &ReducerContext,
    spawn_guid: u64,
    state: impl Fn(u32) -> GameEventState,
) -> Vec<GameEventCreatureData> {
    let mut worn: Vec<GameEventCreatureData> = ctx
        .db
        .game_event_creature_data()
        .by_spawn()
        .filter(spawn_guid)
        .filter(|data| state(data.event_entry) == GameEventState::Active)
        .collect();
    worn.sort_unstable_by_key(|data| data.data_id);
    worn
}

/// vmangos `GetCreatureUpdateDataForActiveEvent`: the data rows the creature spawn source
/// `spawn_guid` wears now; see the deliberate deviations in
/// `conformance/features/world/game_events.toml`.
pub(crate) fn creature_data_worn(
    ctx: &ReducerContext,
    spawn_guid: u64,
) -> Vec<GameEventCreatureData> {
    let now = crate::time::now_secs(ctx) as i64;
    worn_data(ctx, spawn_guid, |event_entry| {
        state_of(ctx, event_entry, now)
    })
}

/// Every event's state at one instant.
struct Calendar {
    states: BTreeMap<u32, GameEventState>,
}

impl Calendar {
    fn load(ctx: &ReducerContext) -> Self {
        let now = crate::time::now_secs(ctx) as i64;
        let mut next = DAY_SECS;
        let states = ctx
            .db
            .game_event()
            .iter()
            .map(|event| {
                next = next.min(next_check(&event, now));
                (event.event_entry, resolved_state(ctx, &event, now))
            })
            .collect();
        schedule_campaigns(ctx, next);
        Self { states }
    }

    fn state(&self, event_entry: u32) -> GameEventState {
        self.states
            .get(&event_entry)
            .copied()
            .unwrap_or(GameEventState::Unscheduled)
    }

    fn spawn_shows(&self, ctx: &ReducerContext, spawn_guid: u64) -> bool {
        shows_for(
            ctx.db
                .game_event_link()
                .by_spawn()
                .filter(spawn_guid)
                .map(|link| link_state(ctx, &link, self.state(link.event_entry))),
        )
    }
}

fn announce_start(ctx: &ReducerContext, event_entry: u32, recipients: &mut Option<Vec<u64>>) {
    if let Some(event) = ctx.db.game_event().event_entry().find(event_entry) {
        let players =
            recipients.get_or_insert_with(|| crate::native::world_session_characters(ctx));
        for &guid in players.iter() {
            let _ = crate::chat::emit_system_message(ctx, guid, event.description.clone());
        }
    }
}

/// Queues the mail of each event that started and sends a budget of the queued letters, then brings
/// the spawns, pools and creature data of every event whose state is not yet applied toward that
/// state, through the spawn lifecycle; docs/schema.md#game-events.
pub(crate) fn reconcile(ctx: &ReducerContext) {
    reconcile_within(ctx, CHANGES_PER_PASS, Pass::Ordinary);
}

fn release_on_restart(event: Option<&GameEvent>) -> bool {
    event.is_some_and(|event| !event.scripted)
}

/// The previous start markers suppress duplicate mail, even when a resumed event announces.
pub(crate) fn restart(ctx: &ReducerContext) {
    crate::native::realm_events::restart(ctx);
    let overrides = ctx.db.game_event_override();
    for row in overrides.iter().collect::<Vec<_>>() {
        let event = ctx.db.game_event().event_entry().find(row.event_entry);
        if release_on_restart(event.as_ref()) {
            overrides.event_entry().delete(row.event_entry);
        }
    }
    reconcile_within(ctx, CHANGES_PER_PASS, Pass::Restart);
}

fn announces(state: GameEventState, was_running: bool, restarting: bool) -> bool {
    state == GameEventState::Active && (restarting || !was_running)
}

#[derive(PartialEq)]
enum Pass {
    Ordinary,
    Restart,
    Campaign,
}

fn reconcile_within(ctx: &ReducerContext, mut budget: usize, pass: Pass) {
    let calendar = Calendar::load(ctx);
    scourge::follow(
        ctx,
        calendar.state(scourge::INVASION) == GameEventState::Active,
    );
    let announce = ctx.db.game_event_announcements().id().find(0u8).is_some();
    let mut recipients = None;
    let statuses = ctx.db.game_event_status();
    let mut pending = Vec::new();
    for (&event_entry, &state) in &calendar.states {
        if pass == Pass::Campaign
            && !matches!(event_entry, 13 | 17 | 22 | 52..=66 | 68..=75 | 83..=86 | 90..=99)
        {
            continue;
        }
        let was_running = mail::follow(ctx, event_entry, state);
        if (90..=95).contains(&event_entry) && was_running != (state == GameEventState::Active) {
            scourge::zone_changed(ctx, event_entry, !was_running);
        }
        if announce && announces(state, was_running, pass == Pass::Restart) {
            announce_start(ctx, event_entry, &mut recipients);
        }
        let status = retarget(
            statuses.event_entry().find(event_entry),
            event_entry,
            state,
            was_running,
        );
        if !status.settled() {
            pending.push(status);
        }
    }
    if pass != Pass::Campaign {
        mail::deliver(ctx, budget);
    }
    let share = fair_share(budget, pending.len());
    for round_share in [Some(share), None] {
        for status in &mut pending {
            if status.settled() || budget == 0 {
                continue;
            }
            let mut allowance = round_share.map_or(budget, |share| share.min(budget));
            let granted = allowance;
            advance(ctx, &calendar, status, &mut allowance);
            budget -= granted - allowance;
        }
    }
    for status in pending {
        if !status.settled() {
            log::info!(
                "game events: event {} continues toward {:?} on the next pass",
                status.event_entry,
                status.state
            );
        }
        if statuses.event_entry().find(status.event_entry).is_some() {
            statuses.event_entry().update(status);
        } else {
            statuses.insert(status);
        }
    }
}

/// The objects running Instances copied from world spawn `spawn_guid`.
fn gameobject_copies(ctx: &ReducerContext, spawn_guid: u64) -> Vec<u64> {
    use crate::gameobject::game_gameobject_copy;
    ctx.db
        .game_gameobject_copy()
        .by_source()
        .filter(spawn_guid)
        .map(|copy| copy.guid)
        .collect()
}

/// Brings the event's links, then its pools, then its creature data rows, from the status cursors
/// toward its state, until `budget` changes are spent.
fn advance(
    ctx: &ReducerContext,
    calendar: &Calendar,
    status: &mut GameEventStatus,
    budget: &mut usize,
) {
    if status.next_link_id != u64::MAX {
        let from = status.next_link_id;
        let mut links: Vec<(u64, u64)> = ctx
            .db
            .game_event_link()
            .by_event()
            .filter(status.event_entry)
            .filter(|link| link.link_id >= from)
            .map(|link| (link.link_id, link.spawn_guid))
            .collect();
        links.sort_unstable();
        for (link_id, spawn_guid) in links {
            if *budget == 0 {
                status.next_link_id = link_id;
                return;
            }
            let shows = calendar.spawn_shows(ctx, spawn_guid);
            let changed = if crate::gameobject::is_gameobject_guid(spawn_guid) {
                // vmangos GameObject::SpawnInMaps reaches every map that holds the spawn, so a
                // running Instance's copies follow the event as the world spawn does.
                std::iter::once(spawn_guid)
                    .chain(gameobject_copies(ctx, spawn_guid))
                    .filter(|&guid| crate::gameobject::show_for_events(ctx, guid, shows))
                    .count()
            } else {
                crate::creatures::show_spawn_for_events(ctx, spawn_guid, shows)
            };
            *budget = budget.saturating_sub(changed);
        }
        status.next_link_id = u64::MAX;
    }
    if status.next_pool_id != u32::MAX {
        let from = status.next_pool_id;
        let mut pools: Vec<u32> = ctx
            .db
            .game_event_pool()
            .by_event()
            .filter(status.event_entry)
            .map(|pool| pool.pool_id)
            .filter(|&pool_id| pool_id >= from)
            .collect();
        pools.sort_unstable();
        let shows = calendar.state(status.event_entry) == GameEventState::Active;
        for pool_id in pools {
            if *budget == 0 {
                status.next_pool_id = pool_id;
                return;
            }
            *budget =
                budget.saturating_sub(crate::gameobject::show_event_pool(ctx, pool_id, shows));
        }
        status.next_pool_id = u32::MAX;
    }
    if status.next_creature_data_id != u64::MAX {
        let from = status.next_creature_data_id;
        let mut rows: Vec<GameEventCreatureData> = ctx
            .db
            .game_event_creature_data()
            .by_event()
            .filter(status.event_entry)
            .filter(|data| data.data_id >= from)
            .collect();
        rows.sort_unstable_by_key(|data| data.data_id);
        let running = calendar.state(status.event_entry) == GameEventState::Active;
        for data in rows {
            if *budget == 0 {
                status.next_creature_data_id = data.data_id;
                return;
            }
            let worn = worn_data(ctx, data.spawn_guid, |event_entry| {
                calendar.state(event_entry)
            });
            let changed = crate::creatures::event_data::follow_event(ctx, &data, running, &worn);
            *budget = budget.saturating_sub(changed);
        }
        status.next_creature_data_id = u64::MAX;
    }
}

// GameEventMgr::NextCheck, in seconds. Each hardcoded event shares the earliest
// requested delay, including calendar boundaries, plus one second in Update.
fn next_check(event: &GameEvent, now: i64) -> i64 {
    if event.disabled
        || event.scripted
        || event.occurrence_mins == 0
        || event.length_mins == 0
        || now > event.end_secs
    {
        return DAY_SECS;
    }
    if event.start_secs > now {
        return event.start_secs - now;
    }
    let skipped = if event.occurrence_mins == YEAR_MINS && event.length_mins < YEAR_MINS {
        leap_days(event.start_secs, now) * DAY_SECS
    } else {
        0
    };
    let period = i64::from(event.occurrence_mins) * 60;
    let length = i64::from(event.length_mins) * 60;
    let elapsed = (now - event.start_secs - skipped).rem_euclid(period);
    let boundary = if elapsed < length { length } else { period };
    (boundary - elapsed).min(event.end_secs - now)
}

fn campaign_delay(scourge: bool, gong: bool, calendar: i64) -> i64 {
    let max = if gong {
        10
    } else if scourge {
        20
    } else {
        DAY_SECS
    };
    calendar.min(max) + 1
}

fn schedule_campaigns(ctx: &ReducerContext, next: i64) {
    let timers = ctx.db.game_campaign_schedule();
    let previous = timers.iter().next();
    let scourge = script_enabled(ctx, scourge::INVASION);
    let war = script_enabled(ctx, war_effort::CAMPAIGN);
    if !scourge && !war && !script_enabled(ctx, 13) && !script_enabled(ctx, 66) {
        if let Some(row) = previous {
            timers.scheduled_id().delete(row.scheduled_id);
        }
        return;
    }
    let now = crate::time::now(ctx);
    let delay = campaign_delay(scourge, war && war_effort::waiting_for_gong(ctx), next);
    let due = now + TimeDuration::from_micros(delay * 1_000_000);
    if let Some(row) = previous {
        if let ScheduleAt::Time(at) = row.scheduled_at {
            if crate::time::scheduled_time(ctx, at) <= due {
                return;
            }
        }
        timers.scheduled_id().delete(row.scheduled_id);
    }
    timers.insert(CampaignSchedule {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, due),
    });
}

#[reducer]
pub fn tick_campaigns(ctx: &ReducerContext, schedule: CampaignSchedule) {
    if !crate::time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_campaign_schedule()
            .scheduled_id()
            .delete(schedule.scheduled_id)
    {
        return;
    }
    progress(ctx);
    reconcile_within(ctx, CHANGES_PER_PASS, Pass::Campaign);
}

#[reducer]
pub fn tick_game_events(ctx: &ReducerContext, _schedule: GameEventSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    clear_script_commands(ctx);
    if ctx.db.game_campaign_schedule().count() == 0 {
        progress(ctx);
    }
    if script_enabled(ctx, war_effort::CAMPAIGN) {
        war_effort::update_collectors(ctx);
    }
    reconcile(ctx);
}

pub(crate) fn rearm_schedule(ctx: &ReducerContext) {
    let schedule = ctx.db.game_event_schedule();
    let stale: Vec<u64> = schedule.iter().map(|row| row.scheduled_id).collect();
    for scheduled_id in stale {
        schedule.scheduled_id().delete(scheduled_id);
    }
    schedule.insert(GameEventSchedule {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_interval(
            ctx,
            TimeDuration::from_micros(GAME_EVENT_TICK_MICROS),
        ),
    });
}

pub(crate) fn set_override(ctx: &ReducerContext, event_entry: u32, running: Option<bool>) {
    let overrides = ctx.db.game_event_override();
    overrides.event_entry().delete(event_entry);
    if let Some(running) = running {
        overrides.insert(GameEventOverride {
            event_entry,
            running,
            until_next_pass: false,
        });
    }
}

fn hold(ctx: &ReducerContext, event_entry: u32, running: bool) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let Some(event) = ctx.db.game_event().event_entry().find(event_entry) else {
        return Err(format!("game event {event_entry} does not exist"));
    };
    if event.length_mins == 0 {
        return Err(format!("game event {event_entry} has zero length"));
    }
    set_override(ctx, event_entry, Some(running));
    crate::native::realm_events::publish(ctx, event_entry, Some(running), event.scripted);
    reconcile(ctx);
    Ok(())
}

/// Runs the event until `debug_event_clear` or a scheduled event’s restart.
#[reducer]
pub fn debug_event_start(ctx: &ReducerContext, event_entry: u32) -> Result<(), String> {
    hold(ctx, event_entry, true)
}

/// Stops the event until `debug_event_clear` or a scheduled event’s restart.
#[reducer]
pub fn debug_event_stop(ctx: &ReducerContext, event_entry: u32) -> Result<(), String> {
    hold(ctx, event_entry, false)
}

/// Hands the event back to its calendar; it also clears a hold on an event an import removed.
#[reducer]
pub fn debug_event_clear(ctx: &ReducerContext, event_entry: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let overrides = ctx.db.game_event_override();
    if overrides
        .event_entry()
        .find(event_entry)
        .is_none_or(|row| row.until_next_pass)
    {
        return Err(format!("game event {event_entry} has no Operator hold"));
    }
    set_override(ctx, event_entry, None);
    crate::native::realm_events::publish(ctx, event_entry, None, false);
    reconcile(ctx);
    Ok(())
}

/// Runs one pass that changes at most `budget` spawns, pools and creatures and sends at most
/// `budget` letters.
#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_run_game_event_pass(ctx: &ReducerContext, budget: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    clear_script_commands(ctx);
    progress(ctx);
    reconcile_within(ctx, budget as usize, Pass::Ordinary);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: i64 = 60;
    const HOUR: i64 = 3_600;

    #[test]
    fn fireworks_yield_to_new_year_goblets_only_during_night_hours() {
        for holiday in [34, 38, 41, 42] {
            let runs = |entry, hour: i64, minute: i64| {
                celebration(entry, hour * 3600 + minute * 60, |id| id == holiday)
            };
            for hour in [0, 6, 18, 23] {
                assert!(runs(6, hour, 9));
                assert!(!runs(6, hour, 10));
                assert!(!runs(39, hour, 9));
                for minute in [10, 20] {
                    assert_eq!(runs(39, hour, minute), holiday <= 38);
                }
                assert!(!runs(39, hour, 21));
            }
            for hour in [7, 17] {
                assert!(!runs(6, hour, 0));
                assert!(!runs(39, hour, 10));
            }
        }
        assert!(!celebration(6, 0, |_| false));
    }

    fn yearly(start_secs: i64, length_mins: u32) -> Occurrence {
        Occurrence {
            start_secs,
            end_secs: 2_145_916_800,
            occurrence_mins: YEAR_MINS,
            length_mins,
        }
    }

    fn event(scripted: bool, disabled: bool, occurrence: Occurrence) -> GameEvent {
        GameEvent {
            event_entry: 7,
            start_secs: occurrence.start_secs,
            end_secs: occurrence.end_secs,
            occurrence_mins: occurrence.occurrence_mins,
            length_mins: occurrence.length_mins,
            scripted,
            disabled,
            description: String::new(),
            holiday_id: 0,
        }
    }

    // 2020-01-02 21:00 UTC, vmangos "Night": every 1440 minutes for 720.
    const NIGHT_START: i64 = 1_577_998_800;

    fn night() -> Occurrence {
        Occurrence {
            start_secs: NIGHT_START,
            end_secs: 2_145_916_800,
            occurrence_mins: 1_440,
            length_mins: 720,
        }
    }

    #[test]
    fn script_overwrite_moves_the_start_and_repairs_an_expired_end() {
        let mut e = event(false, false, night());
        let now = NIGHT_START + 100;
        let end = e.end_secs;
        overwrite_window(&mut e, true, now);
        assert_eq!((e.start_secs, e.end_secs), (now, end));
        assert!(in_window(e.occurrence(), now));
        overwrite_window(&mut e, false, now);
        assert_eq!(e.start_secs, now - 720 * 60);
        assert!(!in_window(e.occurrence(), now));
        overwrite_window(&mut e, true, end);
        assert_eq!(e.end_secs, end + 720);
    }

    #[test]
    fn campaigns_take_the_shortest_script_or_calendar_delay_plus_one_second() {
        let calendar = event(false, false, night());
        assert_eq!(campaign_delay(true, false, 60), 21);
        assert_eq!(campaign_delay(true, true, 60), 11);
        assert_eq!(campaign_delay(false, false, DAY_SECS), DAY_SECS + 1);
        assert_eq!(
            campaign_delay(true, true, next_check(&calendar, NIGHT_START - 3)),
            4
        );
        assert_eq!(next_check(&calendar, NIGHT_START + 12 * HOUR - 1), 1);
        assert_eq!(next_check(&calendar, NIGHT_START + 12 * HOUR), 12 * HOUR);
    }

    #[test]
    fn a_repeating_event_runs_for_its_length_from_each_occurrence() {
        // 2026-11-25 21:00 UTC opens a night and 2026-11-26 09:00 UTC closes it.
        let opens = 1_795_640_400;
        let closes = 1_795_683_600;
        assert!(!in_window(night(), opens - MINUTE));
        assert!(in_window(night(), opens));
        assert!(in_window(night(), closes - 1));
        assert!(!in_window(night(), closes));
    }

    #[test]
    fn an_event_runs_neither_before_its_start_nor_from_its_end() {
        let ended = Occurrence {
            end_secs: NIGHT_START + 2 * 24 * HOUR,
            ..night()
        };
        assert!(!in_window(ended, NIGHT_START - 1));
        assert!(in_window(ended, NIGHT_START + 24 * HOUR));
        assert!(!in_window(ended, NIGHT_START + 2 * 24 * HOUR));
    }

    #[test]
    fn an_event_with_no_length_or_no_occurrence_never_runs() {
        for occurrence in [
            Occurrence {
                length_mins: 0,
                ..night()
            },
            Occurrence {
                occurrence_mins: 0,
                ..night()
            },
        ] {
            assert!(!in_window(occurrence, NIGHT_START + MINUTE));
        }
    }

    #[test]
    fn a_yearly_event_comes_back_on_its_calendar_date_after_a_leap_day() {
        // 2021-03-01 00:00 UTC for one day; 2024 has a 29 February before the date comes back.
        let festival = yearly(1_614_556_800, 1_440);
        let leap_day_noon = 1_709_208_000;
        let first_of_march_2024 = 1_709_251_200;
        assert!(!in_window(festival, leap_day_noon));
        assert!(in_window(festival, first_of_march_2024));
        assert!(in_window(festival, first_of_march_2024 + 23 * HOUR));
        assert!(!in_window(festival, first_of_march_2024 + 24 * HOUR));
    }

    #[test]
    fn a_yearly_event_skips_no_leap_day_before_its_start() {
        // 2020-06-21 20:00 UTC, vmangos Midsummer, comes back 2026-06-21 20:00 UTC.
        let midsummer = yearly(1_592_769_600, 20_160);
        let back = 1_782_072_000;
        assert!(!in_window(midsummer, back - 1));
        assert!(in_window(midsummer, back));
    }

    #[test]
    fn the_calendar_runs_a_scheduled_event_and_keeps_a_scripted_one_stopped() {
        use GameEventState::*;
        let inside = NIGHT_START + MINUTE;
        let outside = NIGHT_START + 13 * HOUR;
        let scheduled = event(false, false, night());
        assert_eq!(event_state(Some(&scheduled), None, inside), Active);
        assert_eq!(event_state(Some(&scheduled), None, outside), Inactive);
        let scripted = event(true, false, night());
        assert_eq!(event_state(Some(&scripted), None, inside), Inactive);
    }

    #[test]
    fn the_darkmoon_faire_runs_on_its_schedule_without_an_operator() {
        use lyracore_shared::game_event::{DARKMOON_FAIRE_ELWYNN, DARKMOON_FAIRE_MULGORE};
        // 2026-12-07 12:00 UTC, the Faire's first day in Elwynn.
        let faire_day = 1_796_644_800;
        let faire = |event_entry| GameEvent {
            event_entry,
            ..event(true, false, night())
        };
        let elwynn = faire(DARKMOON_FAIRE_ELWYNN);
        let mulgore = faire(DARKMOON_FAIRE_MULGORE);
        assert_eq!(
            event_state(Some(&elwynn), None, faire_day),
            GameEventState::Active
        );
        assert_eq!(
            event_state(Some(&mulgore), None, faire_day),
            GameEventState::Inactive
        );
        assert_eq!(
            event_state(Some(&elwynn), Some(false), faire_day),
            GameEventState::Inactive
        );
    }

    #[test]
    fn a_disabled_missing_or_zero_length_event_is_unscheduled() {
        let inside = NIGHT_START + MINUTE;
        let disabled = event(true, true, night());
        let empty = event(
            false,
            false,
            Occurrence {
                length_mins: 0,
                ..night()
            },
        );
        for running in [Some(true), Some(false)] {
            assert_eq!(
                event_state(Some(&empty), running, inside),
                GameEventState::Unscheduled
            );
        }
        for definition in [Some(&disabled), Some(&empty), None] {
            assert_eq!(
                event_state(definition, None, inside),
                GameEventState::Unscheduled
            );
        }
    }

    #[test]
    fn restart_returns_forced_starts_and_stops_to_the_calendar() {
        let scheduled = event(false, false, night());
        let scripted = event(true, false, night());
        assert!(!release_on_restart(Some(&scripted)));
        for (now, forced, expected) in [
            (NIGHT_START - 1, true, GameEventState::Inactive),
            (NIGHT_START, false, GameEventState::Active),
        ] {
            let retained = (!release_on_restart(Some(&scheduled))).then_some(forced);
            assert_eq!(event_state(Some(&scheduled), retained, now), expected);
        }
    }

    #[test]
    fn a_resumed_event_announces_once_at_restart() {
        use GameEventState::*;
        assert!(announces(Active, false, false));
        assert!(announces(Active, true, true));
        assert!(!announces(Active, true, false));
        assert!(!announces(Inactive, true, true));
        assert!(!announces(Unscheduled, false, true));
    }

    #[test]
    fn an_operator_start_or_stop_holds_over_the_calendar() {
        use GameEventState::*;
        let outside = NIGHT_START + 13 * HOUR;
        let inside = NIGHT_START + MINUTE;
        let scheduled = event(false, false, night());
        let disabled = event(true, true, night());
        assert_eq!(event_state(Some(&scheduled), Some(true), outside), Active);
        assert_eq!(event_state(Some(&scheduled), Some(false), inside), Inactive);
        assert_eq!(event_state(Some(&disabled), Some(true), outside), Active);
        assert_eq!(event_state(None, Some(true), inside), Unscheduled);
    }

    fn status(state: GameEventState, next_link_id: u64) -> GameEventStatus {
        GameEventStatus {
            event_entry: 7,
            state,
            next_link_id,
            next_pool_id: 0,
            next_creature_data_id: 0,
        }
    }

    #[test]
    fn a_state_change_part_way_through_starts_again_from_the_first_link() {
        let halfway = status(GameEventState::Active, 501);
        assert_eq!(
            retarget(Some(halfway), 7, GameEventState::Inactive, true),
            status(GameEventState::Inactive, 0)
        );
    }

    #[test]
    fn work_toward_an_unchanged_state_keeps_its_progress() {
        let halfway = status(GameEventState::Active, 501);
        assert_eq!(
            retarget(Some(halfway.clone()), 7, GameEventState::Active, true),
            halfway
        );
        assert_eq!(
            retarget(None, 7, GameEventState::Active, false),
            status(GameEventState::Active, 0)
        );
    }

    #[test]
    fn only_a_real_stop_applies_creature_data_after_an_import() {
        use GameEventState::*;
        for state in [Inactive, Unscheduled] {
            let initial = retarget(None, 7, state, false);
            assert_eq!(initial.next_link_id, 0);
            assert_eq!(initial.next_creature_data_id, u64::MAX);
            assert_eq!(retarget(None, 7, state, true).next_creature_data_id, 0);
        }
    }

    #[test]
    fn disabling_a_stopped_event_does_not_repeat_its_end_spells() {
        use GameEventState::*;
        for cursor in [501, u64::MAX] {
            let mut stop = status(Inactive, u64::MAX);
            stop.next_creature_data_id = cursor;
            let disabled = retarget(Some(stop), 7, Unscheduled, false);
            assert_eq!(disabled.next_link_id, 0);
            assert_eq!(disabled.next_creature_data_id, cursor);
        }
    }

    #[test]
    fn every_pending_event_gets_a_share_of_the_pass() {
        assert_eq!(fair_share(500, 4), 125);
        assert_eq!(fair_share(500, 0), 500);
        assert_eq!(fair_share(3, 10), 1);
    }

    #[test]
    fn a_spawn_without_links_always_shows() {
        assert!(shows_for([]));
    }

    #[test]
    fn a_linked_spawn_shows_only_while_its_event_runs() {
        use GameEventState::*;
        assert!(shows_for([(false, Active)]));
        assert!(!shows_for([(false, Inactive)]));
        assert!(!shows_for([(false, Unscheduled)]));
    }

    #[test]
    fn a_negative_link_shows_only_while_its_event_is_stopped() {
        use GameEventState::*;
        assert!(shows_for([(true, Inactive)]));
        assert!(!shows_for([(true, Active)]));
        assert!(!shows_for([(true, Unscheduled)]));
    }

    #[test]
    fn a_spawn_of_several_events_needs_one_running_and_none_it_hides_for() {
        use GameEventState::*;
        assert!(shows_for([(false, Inactive), (false, Active)]));
        assert!(!shows_for([(true, Inactive), (true, Active)]));
        assert!(!shows_for([(false, Active), (true, Active)]));
        assert!(shows_for([(false, Active), (true, Inactive)]));
    }
}
