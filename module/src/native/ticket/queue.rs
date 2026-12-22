//! A World keeps the text and review. The Realm combines queue ages and routes
//! Operator actions to the World that owns the named Character.
use super::*;
use crate::native::{
    directory::{self, game_character_profile},
    peer_call,
};
use crate::peer::{realm_shard, require_sender, world_shard};
use spacetimedb::Identity;

#[derive(Clone, Copy, SpacetimeType, PartialEq, Eq, Debug)]
pub struct FirstTicket {
    created: u64,
    modified: u64,
}

#[derive(Clone, Default, SpacetimeType, PartialEq, Eq)]
pub struct Ages {
    first: Option<FirstTicket>,
    changed: u64,
}

impl Ages {
    fn include(&mut self, other: Self) {
        self.changed = self.changed.max(other.changed);
        self.first = self
            .first
            .into_iter()
            .chain(other.first)
            .min_by_key(|row| row.created);
    }
}

// On the Realm these are individual World reports. On a World the only
// remote row comes from its Realm and excludes that World's own tickets.
#[table(accessor = game_ticket_queue_ages)]
#[derive(Clone)]
pub struct Report {
    #[primary_key]
    source: Identity,
    revision: u64,
    ages: Ages,
}

#[table(accessor = game_ticket_queue_policy)]
#[derive(Clone)]
pub struct Policy {
    #[primary_key]
    id: u8,
    revision: u64,
    origin: Identity,
    enabled: bool,
    min_level: u32,
}

crate::outside_table_catalog!(game_ticket_queue_ages, game_ticket_queue_policy);

#[derive(SpacetimeType)]
pub(in crate::native) enum Message {
    Report(Report),
    Policy(Policy),
    Resolve(Resolution),
}

#[derive(SpacetimeType)]
pub(in crate::native) struct Resolution {
    guid: u64,
    name: String,
    operator: Identity,
    issued: u64,
    answer: Option<String>,
}

impl peer_call::Call for Message {
    const KIND: peer_call::CallKind = peer_call::CallKind::TicketQueue;

    fn subject(&self) -> String {
        match self {
            Self::Report(row) => format!("ticket ages {}", row.revision),
            Self::Policy(row) => format!("ticket policy {}", row.revision),
            Self::Resolve(Resolution { guid, .. }) => format!("resolve ticket for {guid}"),
        }
    }
}

fn local(ctx: &ReducerContext) -> Ages {
    Ages {
        first: oldest_open(ctx.db.game_gm_ticket().iter()).map(|ticket| FirstTicket {
            created: ticket.created_at_micros,
            modified: ticket.modified_at_micros,
        }),
        changed: system(ctx).last_change_micros,
    }
}

pub(super) fn timestamps(ctx: &ReducerContext) -> (Option<u64>, u64) {
    let mut ages = local(ctx);
    if let Some(report) =
        realm_shard(ctx).and_then(|realm| ctx.db.game_ticket_queue_ages().source().find(realm))
    {
        ages.include(report.ages);
    }
    (ages.first.map(|row| row.modified), ages.changed)
}

fn send_report(ctx: &ReducerContext, target: Identity, ages: Ages) {
    peer_call::send(
        ctx,
        target,
        &Message::Report(Report {
            source: ctx.database_identity(),
            revision: directory::revision(ctx),
            ages,
        }),
    );
}

pub(in crate::native) fn attach(ctx: &ReducerContext) {
    let ages = local(ctx);
    if ages.first.is_some() || ages.changed != 0 {
        publish(ctx);
    }
    if let Some(policy) = ctx.db.game_ticket_queue_policy().id().find(0) {
        if policy.origin == ctx.database_identity() {
            if let Some(realm) = realm_shard(ctx) {
                peer_call::send(ctx, realm, &Message::Policy(policy));
            }
        }
    }
}

pub(in crate::native) fn publish(ctx: &ReducerContext) {
    if let Some(realm) = realm_shard(ctx) {
        send_report(ctx, realm, local(ctx));
    }
}

/// A Shard Start calls this for its change of the queue. A report that still waits for the Realm
/// Shard is enough, because [`Message::answered`] sends the queue of then after it.
pub(super) fn publish_unless_waiting(ctx: &ReducerContext) {
    if !report_waits(ctx, |_| true) {
        publish(ctx);
    }
}

fn report_waits(ctx: &ReducerContext, with: impl Fn(&Ages) -> bool) -> bool {
    peer_call::unsettled::<Message>(ctx)
        .iter()
        .any(|(_, message)| matches!(message, Message::Report(row) if with(&row.ages)))
}

fn report_others(ctx: &ReducerContext, target: Identity) {
    let worlds = directory::worlds(ctx);
    let mut ages = Ages::default();
    for report in ctx.db.game_ticket_queue_ages().iter() {
        if report.source != target && worlds.contains(&report.source) {
            ages.include(report.ages);
        }
    }
    send_report(ctx, target, ages);
}

pub(in crate::native) fn replay(ctx: &ReducerContext, world: Identity) {
    if ctx.db.game_ticket_queue_ages().iter().next().is_some() {
        report_others(ctx, world);
    }
    if let Some(policy) = ctx.db.game_ticket_queue_policy().id().find(0) {
        peer_call::send(ctx, world, &Message::Policy(policy));
    }
}

pub(super) fn configure(ctx: &ReducerContext, enabled: bool, min_level: u32) {
    install(
        ctx,
        Policy {
            id: 0,
            revision: directory::revision(ctx),
            origin: ctx.database_identity(),
            enabled,
            min_level,
        },
    );
}

fn install(ctx: &ReducerContext, row: Policy) {
    let policies = ctx.db.game_ticket_queue_policy();
    if let Some(previous) = policies.id().find(0) {
        if (previous.revision, previous.origin) >= (row.revision, row.origin) {
            if world_shard(ctx).is_some() {
                peer_call::send(ctx, ctx.sender(), &Message::Policy(previous));
            }
            return;
        }
    }
    directory::observe_revision(ctx, row.revision);
    save_system(
        ctx,
        GmTicketSystem {
            enabled: row.enabled,
            min_level: row.min_level,
            ..system(ctx)
        },
    );
    policies.id().delete(0);
    policies.insert(row.clone());
    if let Some(realm) = realm_shard(ctx) {
        if row.origin == ctx.database_identity() {
            peer_call::send(ctx, realm, &Message::Policy(row));
        }
    } else {
        for world in directory::worlds(ctx) {
            peer_call::send(ctx, world, &Message::Policy(row.clone()));
        }
    }
}

pub(super) fn resolve(
    ctx: &ReducerContext,
    name: String,
    answer: Option<String>,
) -> Result<(), String> {
    if world_shard(ctx).is_none() {
        let ticket = open_ticket(ctx, &name)?;
        finish(ctx, ticket, ctx.sender(), answer);
        return Ok(());
    }
    let profile = ctx
        .db
        .game_character_profile()
        .iter()
        .find(|profile| !profile.deleted && profile.name.eq_ignore_ascii_case(&name))
        .ok_or_else(|| format!("no player named {name}"))?;
    let world = directory::character_world(ctx, profile.account_id, profile.guid)
        .ok_or_else(|| format!("no World for {name}"))?;
    peer_call::send(
        ctx,
        world,
        &Message::Resolve(Resolution {
            guid: profile.guid,
            name,
            operator: ctx.sender(),
            issued: crate::time::now_micros(ctx),
            answer,
        }),
    );
    Ok(())
}

impl Message {
    pub(in crate::native) fn answered(
        self,
        ctx: &ReducerContext,
        outcome: peer_call::Outcome,
    ) -> peer_call::Answer {
        if matches!(outcome, peer_call::Outcome::Undelivered(_)) {
            return peer_call::Answer::Resend;
        }
        if let Self::Report(row) = self {
            let ages = local(ctx);
            if row.ages != ages && !report_waits(ctx, |waiting| *waiting == ages) {
                publish(ctx);
            }
        }
        peer_call::Answer::Settled
    }

    pub(in crate::native) fn apply(self, ctx: &ReducerContext) -> Result<(), String> {
        let authority = world_shard(ctx).is_some();
        if authority {
            directory::require_world(ctx)?;
        } else {
            require_sender(ctx, realm_shard(ctx))?;
        }
        match self {
            Self::Resolve(Resolution {
                guid,
                name,
                operator,
                issued,
                answer,
            }) => {
                if authority {
                    return Err("only the Realm can dispatch ticket actions".into());
                }
                let ticket = open_ticket(ctx, &name)?;
                if ticket.character_guid != guid || ticket.created_at_micros > issued {
                    return Err("ticket owner or submission changed".into());
                }
                finish(ctx, ticket, operator, answer);
            }
            Self::Policy(row) => {
                if row.id != 0 || (authority && row.origin != ctx.sender()) {
                    return Err("invalid ticket policy origin".into());
                }
                install(ctx, row);
            }
            Self::Report(row) => {
                if row.source != ctx.sender() {
                    return Err("invalid ticket report source".into());
                }
                let reports = ctx.db.game_ticket_queue_ages();
                if reports
                    .source()
                    .find(row.source)
                    .is_some_and(|old| old.revision >= row.revision)
                {
                    return Ok(());
                }
                let source = row.source;
                reports.source().delete(source);
                reports.insert(row);
                if authority {
                    for world in directory::worlds(ctx) {
                        if world != source {
                            report_others(ctx, world);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

#[test]
fn queue_uses_the_first_submissions_edit_time_and_latest_change_across_worlds() {
    let mut ages = Ages {
        first: Some(FirstTicket {
            created: 3,
            modified: 4,
        }),
        changed: 8,
    };
    ages.include(Ages {
        first: Some(FirstTicket {
            created: 1,
            modified: 6,
        }),
        changed: 2,
    });
    ages.include(Ages {
        first: None,
        changed: 10,
    });
    assert_eq!(ages.first.unwrap().modified, 6);
    assert_eq!(ages.changed, 10);
}
