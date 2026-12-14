//! Operator holds propagate through the Realm Shard. Keep the last revision even after a
//! clear so an old Peer Call retry cannot reapply a hold.
use spacetimedb::{table, Identity, ReducerContext, SpacetimeType, Table};

use super::{directory, peer_call};
use crate::game_events::{mail::GameEventMail, CHANGES_PER_PASS};
use crate::peer::{realm_shard, require_sender, world_shard};

#[table(accessor = game_event_decision)]
#[derive(Clone)]
pub struct EventDecision {
    #[primary_key]
    pub event_entry: u32,
    pub revision: u64,
    pub origin: Identity,
    pub running: Option<bool>,
    pub scripted: bool,
}

crate::outside_table_catalog!(game_event_decision);

#[derive(SpacetimeType)]
pub(super) enum Message {
    Hold(EventDecision),
    StartMail(GameEventMail),
    Letter(EventLetter),
}

#[derive(SpacetimeType)]
pub(super) struct EventLetter {
    mail: GameEventMail,
    recipient: u64,
}

impl peer_call::Call for Message {
    const KIND: peer_call::CallKind = peer_call::CallKind::GameEvent;

    fn subject(&self) -> String {
        match self {
            Self::StartMail(mail) => format!("event {} mailing {}", mail.event_entry, mail.id),
            Self::Letter(EventLetter { mail, recipient }) => {
                format!("event {} letter to {recipient}", mail.event_entry)
            }
            Self::Hold(row) => format!("event {} revision {}", row.event_entry, row.revision),
        }
    }
}

fn newer(row: &EventDecision, previous: &EventDecision) -> bool {
    (row.revision, row.origin) > (previous.revision, previous.origin)
}

fn save(ctx: &ReducerContext, row: &EventDecision) {
    let decisions = ctx.db.game_event_decision();
    decisions.event_entry().delete(row.event_entry);
    decisions.insert(row.clone());
}

fn broadcast(ctx: &ReducerContext, row: EventDecision) {
    let message = Message::Hold(row);
    for world in directory::worlds(ctx) {
        peer_call::send(ctx, world, &message);
    }
}

/// Called only for local Operator commands, never for a script's temporary override.
pub(crate) fn publish(
    ctx: &ReducerContext,
    event_entry: u32,
    running: Option<bool>,
    scripted: bool,
) {
    if crate::peer::role(ctx).is_none() {
        return;
    }
    let row = EventDecision {
        event_entry,
        revision: directory::revision(ctx),
        origin: ctx.database_identity(),
        running,
        scripted,
    };
    save(ctx, &row);
    if let Some(realm) = realm_shard(ctx) {
        peer_call::send(ctx, realm, &Message::Hold(row));
    } else {
        broadcast(ctx, row);
    }
}

pub(super) fn replay(ctx: &ReducerContext, world: Identity) {
    for row in ctx.db.game_event_decision().iter() {
        peer_call::send(ctx, world, &Message::Hold(row));
    }
}

pub(crate) fn restart(ctx: &ReducerContext) {
    if crate::peer::role(ctx).is_some() {
        // A Realm Shard need not have imported the World Shards' event catalogue.
        for row in ctx.db.game_event_decision().iter().collect::<Vec<_>>() {
            if !row.scripted && row.running.is_some() {
                publish(ctx, row.event_entry, None, false);
                crate::game_events::set_override(ctx, row.event_entry, None);
            }
        }
    }
}

pub(super) fn apply(ctx: &ReducerContext, message: Message) -> Result<(), String> {
    match message {
        Message::StartMail(mail) => {
            directory::require_world(ctx)?;
            // The default World Shard follows the calendar even when the Realm has no
            // world content. Other worlds can cross this boundary at different times.
            if world_shard(ctx) == Some(ctx.sender()) {
                enqueue(ctx, mail);
            }
            Ok(())
        }
        Message::Letter(EventLetter { mail, recipient }) => {
            require_sender(ctx, realm_shard(ctx))?;
            crate::game_events::mail::receive(ctx, mail, recipient)
        }
        Message::Hold(row) => {
            let authority = world_shard(ctx).is_some();
            if authority {
                directory::require_world(ctx)?;
                if row.origin != ctx.sender() {
                    return Err("event decision origin differs from sender".into());
                }
            } else {
                require_sender(ctx, realm_shard(ctx))?;
            }
            let previous = ctx
                .db
                .game_event_decision()
                .event_entry()
                .find(row.event_entry);
            if let Some(previous) = previous.filter(|previous| !newer(&row, previous)) {
                if authority {
                    peer_call::send(ctx, ctx.sender(), &Message::Hold(previous));
                }
                return Ok(());
            }
            directory::observe_revision(ctx, row.revision);
            save(ctx, &row);
            crate::game_events::set_override(ctx, row.event_entry, row.running);
            if authority {
                broadcast(ctx, row);
            }
            crate::game_events::reconcile(ctx);
            Ok(())
        }
    }
}

/// One immutable slice of the Realm directory at start. A transfer changes its routing,
/// never its membership. Keep the slices bounded even on a large Realm.
#[table(accessor = game_event_distribution, index(accessor = by_age, btree(columns = [id, cursor])))]
pub struct EventDistribution {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub cursor: u32,
    pub mail: GameEventMail,
    pub recipients: Vec<u64>,
}

crate::outside_table_catalog!(game_event_distribution);

pub(crate) fn start_mailing(ctx: &ReducerContext, mail: GameEventMail) {
    if let Some(realm) = realm_shard(ctx) {
        peer_call::send(ctx, realm, &Message::StartMail(mail));
    }
}

fn queue(ctx: &ReducerContext, mail: GameEventMail, recipients: Vec<u64>) {
    ctx.db.game_event_distribution().insert(EventDistribution {
        id: 0,
        cursor: 0,
        mail,
        recipients,
    });
}

fn enqueue(ctx: &ReducerContext, mail: GameEventMail) {
    use directory::game_character_directory;
    let directory = ctx.db.game_character_directory();
    let order = directory.replay_order();
    let mut recipients = order.filter(0u64..).map(|entry| entry.guid);
    loop {
        let batch: Vec<_> = recipients.by_ref().take(CHANGES_PER_PASS).collect();
        if batch.is_empty() {
            break;
        }
        queue(ctx, mail.clone(), batch);
    }
}

impl EventDistribution {
    // Only membership is fixed at start. Resolve each destination on its turn, even after
    // another batch went out or a transfer refused the previous attempt.
    fn dispatch(&mut self, budget: &mut usize, mut route: impl FnMut(u64, &GameEventMail)) -> bool {
        for &recipient in self
            .recipients
            .iter()
            .skip(self.cursor as usize)
            .take(*budget)
        {
            route(recipient, &self.mail);
            self.cursor += 1;
            *budget -= 1;
        }
        self.cursor as usize == self.recipients.len()
    }
}

pub(crate) fn deliver(ctx: &ReducerContext, budget: &mut usize) {
    use directory::game_character_directory;
    let pending = ctx.db.game_event_distribution();
    let directory = ctx.db.game_character_directory();
    while *budget > 0 {
        let Some(mut row) = pending.by_age().filter(0u64..).next() else {
            break;
        };
        let done = row.dispatch(budget, |recipient, mail| {
            if let Some(entry) = directory.guid().find(recipient) {
                peer_call::send(
                    ctx,
                    entry.world,
                    &Message::Letter(EventLetter {
                        mail: mail.clone(),
                        recipient,
                    }),
                );
            }
        });
        if done {
            pending.id().delete(row.id);
        } else {
            pending.id().update(row);
        }
    }
}

fn retry_letter(outcome: &peer_call::Outcome) -> bool {
    matches!(
        outcome,
        peer_call::Outcome::Refused(_) | peer_call::Outcome::Undelivered(_)
    )
}

pub(super) fn answered(
    ctx: &ReducerContext,
    message: Message,
    outcome: peer_call::Outcome,
) -> peer_call::Answer {
    if let Message::Letter(EventLetter { mail, recipient }) = message {
        // Only Accepted committed. Even an undelivered call can now belong on another world.
        if retry_letter(&outcome) {
            queue(ctx, mail, vec![recipient]);
        }
        return peer_call::Answer::Settled;
    }
    match outcome {
        peer_call::Outcome::Undelivered(_) => peer_call::Answer::Resend,
        _ => peer_call::Answer::Settled,
    }
}

#[test]
fn a_transfer_refusal_reroutes_the_letter_until_one_world_accepts() {
    use peer_call::Outcome::*;
    let mut row = EventDistribution {
        id: 1,
        cursor: 0,
        recipients: vec![11, 12],
        mail: GameEventMail {
            id: 5,
            event_entry: 7,
            race_mask: 1,
            quest_entry: 0,
            mail_template_id: 8,
            sender_entry: 9,
        },
    };
    let mut worlds = std::collections::BTreeMap::from([(11, 1), (12, 1)]);
    let mut sent = Vec::new();
    let mut budget = 1;
    assert!(!row.dispatch(&mut budget, |guid, _| sent.push((guid, worlds[&guid]))));
    assert_eq!(budget, 0);
    worlds.insert(12, 2);
    worlds.insert(13, 2);
    budget = 5;
    assert!(row.dispatch(&mut budget, |guid, _| sent.push((guid, worlds[&guid]))));
    assert_eq!(sent, [(11, 1), (12, 2)]);
    assert_eq!(budget, 4);
    assert!(retry_letter(&Refused("transfer".into())));
    assert!(retry_letter(&Undelivered("old world".into())));
    assert!(!retry_letter(&Accepted));
    assert!(!retry_letter(&Abandoned(peer_call::Abandonment::NeverRan)));
}

#[test]
fn a_clear_fences_delayed_starts_and_breaks_simultaneous_holds_consistently() {
    let mut row = EventDecision {
        event_entry: 8,
        revision: 4,
        origin: Identity::ZERO,
        running: Some(true),
        scripted: false,
    };
    let mut clear = row.clone();
    clear.running = None;
    clear.revision += 1;
    assert!(newer(&clear, &row));
    assert!(!newer(&row, &clear));
    assert!(!newer(&clear, &clear));
    row.revision = clear.revision;
    row.origin = Identity::from_byte_array([1; 32]);
    assert_ne!(newer(&row, &clear), newer(&clear, &row));
}
