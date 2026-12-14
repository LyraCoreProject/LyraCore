//! The default World supplies the calendar and settings. The Realm waits for every
//! configured World, including empty ones, before calculating either faction's brackets.
use spacetimedb::{table, Identity, ReducerContext, SpacetimeType, Table};

use super::{directory, peer_call};
use crate::honor::{self, game_character_honor, Award, HonorConfig, Score};
use crate::peer::{realm_shard, require_sender, world_shard};

// A score is 37 bytes. Keep both directions well below the Peer Call ceiling.
const PAGE: usize = 1024;
const BUSY: &str = "honor maintenance is waiting for a transfer or an earlier pass";

#[derive(SpacetimeType)]
pub struct HonorWorld {
    world: Identity,
    ready: bool,
    remaining: Option<Vec<u32>>,
    paid: bool,
}

#[table(accessor = game_honor_round)]
pub struct HonorRound {
    #[primary_key]
    id: u8,
    round: u64,
    day: u32,
    config: HonorConfig,
    worlds: Vec<HonorWorld>,
}

// Temporary Realm input, discarded in the same transaction that queues the awards.
#[table(accessor = game_honor_scores)]
pub struct HonorScores {
    #[primary_key]
    #[auto_inc]
    id: u64,
    world: Identity,
    index: u32,
    scores: Vec<Score>,
}

// The World retains the last round number after payment to reject delayed duplicates.
#[table(accessor = game_honor_snapshot)]
pub struct HonorSnapshot {
    #[primary_key]
    id: u8,
    round: u64,
    day: u32,
    start: u32,
    force: bool,
    remaining: Option<Vec<u32>>,
}

crate::outside_table_catalog!(game_honor_round, game_honor_scores, game_honor_snapshot);

#[derive(SpacetimeType)]
pub(super) struct Title {
    race: u8,
    guid: u64,
}

#[derive(SpacetimeType)]
pub(super) struct Start {
    day: u32,
    config: HonorConfig,
    force: bool,
}

#[derive(SpacetimeType)]
pub(super) struct Prepare {
    round: u64,
    day: u32,
    start: u32,
    force: bool,
}

#[derive(SpacetimeType)]
pub(super) struct Scores {
    round: u64,
    index: u32,
    total: u32,
    scores: Vec<Score>,
}

#[derive(SpacetimeType)]
pub(super) struct Awards {
    round: u64,
    index: u32,
    awards: Vec<Award>,
    titles: Option<Vec<Title>>,
}

#[derive(SpacetimeType)]
pub(super) enum Message {
    Start(Start),
    Prepare(Prepare),
    Ready(u64),
    Collect(u64),
    Scores(Scores),
    Awards(Awards),
    Paid(u64),
}

impl peer_call::Call for Message {
    const KIND: peer_call::CallKind = peer_call::CallKind::Honor;

    fn subject(&self) -> String {
        match self {
            Self::Start(Start { day, .. }) => format!("honor day {day}"),
            Self::Prepare(Prepare { round, .. })
            | Self::Ready(round)
            | Self::Collect(round)
            | Self::Scores(Scores { round, .. })
            | Self::Awards(Awards { round, .. })
            | Self::Paid(round) => format!("honor round {round}"),
        }
    }
}

pub(crate) fn pending(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_honor_snapshot()
        .id()
        .find(0)
        .is_some_and(|state| {
            !finished(&state.remaining)
                && ctx
                    .db
                    .game_character_honor()
                    .character_guid()
                    .find(guid)
                    .is_some_and(|row| state.force || row.week_start_day <= state.start)
        })
}

pub(crate) fn request(ctx: &ReducerContext, day: u32, config: HonorConfig, force: bool) {
    if let Some(realm) = realm_shard(ctx) {
        peer_call::send(ctx, realm, &Message::Start(Start { day, config, force }));
    }
}

fn start_round(
    ctx: &ReducerContext,
    day: u32,
    config: HonorConfig,
    force: bool,
) -> Result<(), String> {
    directory::require_world(ctx)?;
    if force && !cfg!(feature = "debug_reducers") {
        return Err("forced honor pass requires debug reducers".into());
    }
    if !force && world_shard(ctx) != Some(ctx.sender()) {
        return Ok(());
    }
    let start = config.week_start(day);
    let rounds = ctx.db.game_honor_round();
    if let Some(old) = rounds.id().find(0) {
        if !force && old.config.week_start(old.day) >= start {
            return Ok(());
        }
        if !old.worlds.iter().all(|world| world.paid) {
            return Err(BUSY.into());
        }
        rounds.id().delete(0);
    }
    let round = directory::revision(ctx);
    let worlds = directory::worlds(ctx)
        .into_iter()
        .map(|world| {
            peer_call::send(
                ctx,
                world,
                &Message::Prepare(Prepare {
                    round,
                    day,
                    start,
                    force,
                }),
            );
            HonorWorld {
                world,
                ready: false,
                remaining: None,
                paid: false,
            }
        })
        .collect();
    rounds.insert(HonorRound {
        id: 0,
        round,
        day,
        config,
        worlds,
    });
    Ok(())
}

fn finished(remaining: &Option<Vec<u32>>) -> bool {
    remaining.as_ref().is_some_and(Vec::is_empty)
}

fn all_reported(worlds: &[HonorWorld]) -> bool {
    worlds.iter().all(|world| finished(&world.remaining))
}

fn take_page(remaining: &mut Vec<u32>, index: u32) -> bool {
    let Some(position) = remaining.iter().position(|&page| page == index) else {
        return false;
    };
    remaining.swap_remove(position);
    true
}

fn page_count(len: usize) -> u32 {
    len.div_ceil(PAGE).max(1) as u32
}

fn prepare(
    ctx: &ReducerContext,
    round: u64,
    day: u32,
    start: u32,
    force: bool,
) -> Result<(), String> {
    require_sender(ctx, realm_shard(ctx))?;
    let snapshots = ctx.db.game_honor_snapshot();
    if let Some(old) = snapshots.id().find(0) {
        if old.round >= round {
            return Ok(());
        }
        if !finished(&old.remaining) {
            return Err(BUSY.into());
        }
    }
    // Drain departures before reporting Ready. Once ready, realm_result_pending
    // prevents a contender from leaving until every award on this World lands.
    if honor::transferring(ctx, start, force) {
        return Err(BUSY.into());
    }
    snapshots.id().delete(0);
    snapshots.insert(HonorSnapshot {
        id: 0,
        round,
        day,
        start,
        force,
        remaining: None,
    });
    peer_call::send(ctx, ctx.sender(), &Message::Ready(round));
    Ok(())
}

fn collect(ctx: &ReducerContext, round: u64) -> Result<(), String> {
    require_sender(ctx, realm_shard(ctx))?;
    let snapshots = ctx.db.game_honor_snapshot();
    let Some(mut state) = snapshots
        .id()
        .find(0)
        .filter(|s| s.round == round && s.remaining.is_none())
    else {
        return Ok(());
    };
    // An arrival from a World that prepared later may still be fenced here.
    if honor::transferring(ctx, state.start, state.force) {
        return Err(BUSY.into());
    }
    let scores = honor::snapshot(ctx, state.start, state.day, state.force);
    let total = page_count(scores.len());
    for index in 0..total {
        let offset = index as usize * PAGE;
        let scores = scores[offset..scores.len().min(offset + PAGE)].to_vec();
        peer_call::send(
            ctx,
            ctx.sender(),
            &Message::Scores(Scores {
                round,
                index,
                total,
                scores,
            }),
        );
    }
    state.remaining = Some((0..total).collect());
    snapshots.id().update(state);
    Ok(())
}

fn distribute(ctx: &ReducerContext, state: &HonorRound) {
    let pool = ctx.db.game_honor_scores();
    let pages = pool.iter().collect::<Vec<_>>();
    let scores = pages
        .iter()
        .flat_map(|page| page.scores.iter().copied())
        .collect::<Vec<_>>();
    let (awards, winners) = honor::rank_week(&scores, &state.config);
    for page in pages {
        let awards = page
            .scores
            .iter()
            .map(|score| awards[&score.guid()])
            .collect();
        let titles = (page.index == 0 && state.config.city_protector).then(|| {
            winners
                .iter()
                .map(|(&race, &(_, guid))| Title { race, guid })
                .collect()
        });
        peer_call::send(
            ctx,
            page.world,
            &Message::Awards(Awards {
                round: state.round,
                index: page.index,
                awards,
                titles,
            }),
        );
        pool.id().delete(page.id);
    }
}

fn receive(ctx: &ReducerContext, round: u64, message: Message) -> Result<(), String> {
    directory::require_world(ctx)?;
    let rounds = ctx.db.game_honor_round();
    let Some(mut state) = rounds.id().find(0).filter(|s| s.round == round) else {
        return Ok(());
    };
    let Some(world) = state
        .worlds
        .iter_mut()
        .find(|world| world.world == ctx.sender())
    else {
        return Err("world outside honor round".into());
    };
    match message {
        Message::Ready(_) if !world.ready => {
            world.ready = true;
            if state.worlds.iter().all(|world| world.ready) {
                for world in &state.worlds {
                    peer_call::send(ctx, world.world, &Message::Collect(round));
                }
            }
        }
        Message::Scores(Scores {
            index,
            total,
            scores,
            ..
        }) if world.ready => {
            if total == 0
                || index >= total
                || total > page_count(u32::MAX as usize)
                || scores.len() > PAGE
            {
                return Err("invalid honor page".into());
            }
            let remaining = world.remaining.get_or_insert_with(|| (0..total).collect());
            if !take_page(remaining, index) {
                return Ok(());
            }
            ctx.db.game_honor_scores().insert(HonorScores {
                id: 0,
                world: ctx.sender(),
                index,
                scores,
            });
            if all_reported(&state.worlds) {
                distribute(ctx, &state);
            }
        }
        Message::Paid(_) if finished(&world.remaining) => world.paid = true,
        _ => return Ok(()),
    }
    rounds.id().update(state);
    Ok(())
}

pub(super) fn apply(ctx: &ReducerContext, message: Message) -> Result<(), String> {
    match message {
        Message::Start(Start { day, config, force }) => start_round(ctx, day, config, force),
        Message::Prepare(Prepare {
            round,
            day,
            start,
            force,
        }) => prepare(ctx, round, day, start, force),
        Message::Collect(round) => collect(ctx, round),
        Message::Ready(round) | Message::Scores(Scores { round, .. }) | Message::Paid(round) => {
            receive(ctx, round, message)
        }
        Message::Awards(Awards {
            round,
            index,
            awards,
            titles,
        }) => {
            require_sender(ctx, realm_shard(ctx))?;
            let snapshots = ctx.db.game_honor_snapshot();
            let Some(mut state) = snapshots.id().find(0).filter(|s| s.round == round) else {
                return Ok(());
            };
            let Some(remaining) = &mut state.remaining else {
                return Ok(());
            };
            if !take_page(remaining, index) {
                return Ok(());
            }
            honor::pay(ctx, state.start, awards);
            if let Some(titles) = titles {
                honor::assign_city_titles(
                    ctx,
                    titles
                        .into_iter()
                        .map(|title| (title.race, (0, title.guid)))
                        .collect(),
                );
            }
            if remaining.is_empty() {
                peer_call::send(ctx, ctx.sender(), &Message::Paid(round));
            }
            snapshots.id().update(state);
            Ok(())
        }
    }
}

pub(super) fn answered(outcome: peer_call::Outcome) -> peer_call::Answer {
    use peer_call::{Answer, Outcome};
    match outcome {
        Outcome::Undelivered(_) => Answer::Resend,
        Outcome::Refused(reason) if reason == BUSY => Answer::Resend,
        _ => Answer::Settled,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_worlds_must_report_even_when_empty_and_pages_count_once_in_any_order() {
        let mut worlds =
            [Identity::ZERO, Identity::from_byte_array([1; 32])].map(|world| HonorWorld {
                world,
                ready: true,
                remaining: None,
                paid: false,
            });
        let pages = worlds[0]
            .remaining
            .insert((0..page_count(PAGE + 1)).collect());
        assert!(take_page(pages, 1));
        assert!(!take_page(pages, 1));
        assert!(!take_page(pages, 2));
        assert!(!pages.is_empty());
        assert!(take_page(pages, 0));
        assert!(!all_reported(&worlds));
        let empty = worlds[1].remaining.insert((0..page_count(0)).collect());
        assert!(take_page(empty, 0));
        assert!(all_reported(&worlds));
    }

    #[test]
    fn honor_waits_for_transfers_and_retries_only_uncommitted_calls() {
        use peer_call::{Answer, Outcome};
        assert!(answered(Outcome::Refused(BUSY.into())) == Answer::Resend);
        assert!(answered(Outcome::Undelivered("offline".into())) == Answer::Resend);
        assert!(answered(Outcome::Refused("wrong world".into())) == Answer::Settled);
        assert!(answered(Outcome::Accepted) == Answer::Settled);
    }
}
