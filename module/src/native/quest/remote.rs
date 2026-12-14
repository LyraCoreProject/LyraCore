//! A confirmation follows both original sessions across World Ports. Only the
//! starter's World can check its quest log, and only the receiver's World can
//! consume the matching prompt and add the quest.
use super::super::{directory, peer_call, world_session};
use crate::peer::realm_shard;
use crate::quest::{self, share::QuestShare};
use spacetimedb::{ReducerContext, SpacetimeType};

#[derive(SpacetimeType)]
enum Action {
    Verify,
    Decision(bool),
    Answer(u8),
}

#[derive(SpacetimeType)]
pub(in crate::native) struct Message {
    starter: u64,
    starter_session: u128,
    receiver: u64,
    receiver_session: u128,
    quest: u32,
    offered: u64,
    action: Action,
}

impl peer_call::Call for Message {
    const KIND: peer_call::CallKind = peer_call::CallKind::QuestShare;
    fn subject(&self) -> String {
        format!(
            "quest {} from {} to {}",
            self.quest, self.starter, self.receiver
        )
    }
}

fn session(ctx: &ReducerContext, guid: u64) -> Option<u128> {
    world_session(ctx, guid).map(|s| s.connection_id.to_u128())
}

fn route(ctx: &ReducerContext, share: &QuestShare, action: Action) -> bool {
    let Some(realm) = realm_shard(ctx) else {
        return false;
    };
    let Some(receiver_session) = session(ctx, share.receiver_guid) else {
        return false;
    };
    if share.connection == 0 {
        return false;
    }
    peer_call::send(
        ctx,
        realm,
        &Message {
            starter: share.sharer_guid,
            starter_session: share.connection,
            receiver: share.receiver_guid,
            receiver_session,
            quest: share.quest_entry,
            offered: share.offered,
            action,
        },
    );
    true
}

pub(crate) fn verify(ctx: &ReducerContext, share: &QuestShare) -> bool {
    route(ctx, share, Action::Verify)
}

pub(crate) fn answer(ctx: &ReducerContext, share: &QuestShare, code: u8) -> bool {
    session(ctx, share.sharer_guid).is_none() && route(ctx, share, Action::Answer(code))
}

impl Message {
    fn endpoints(&self) -> [(u64, u128); 2] {
        let starter = (self.starter, self.starter_session);
        let receiver = (self.receiver, self.receiver_session);
        match self.action {
            Action::Decision(_) => [starter, receiver],
            _ => [receiver, starter],
        }
    }

    pub(in crate::native) fn apply(mut self, ctx: &ReducerContext) -> Result<(), String> {
        let [from, to] = self.endpoints();
        let Some(realm) = realm_shard(ctx) else {
            use directory::game_character_directory;
            directory::require_world(ctx)?;
            let world = |(guid, connection)| {
                let entry = ctx.db.game_character_directory().guid().find(guid)?;
                directory::current_world(ctx, entry.account_id, guid, connection)
            };
            if world(from) != Some(ctx.sender()) {
                return Ok(());
            }
            if let Some(destination) = world(to) {
                peer_call::send(ctx, destination, &self);
            } else if matches!(self.action, Action::Verify) {
                self.action = Action::Decision(false);
                peer_call::send(ctx, ctx.sender(), &self);
            }
            return Ok(());
        };
        crate::peer::require_sender(ctx, Some(realm))?;
        if session(ctx, to.0) != Some(to.1) {
            return Ok(());
        }
        match self.action {
            Action::Verify => {
                let flags = quest::quest_flags(ctx, self.quest);
                let eligible = !lyracore_shared::quest::shareable(flags)
                    || quest::quest_is_taken(ctx, self.starter, self.quest);
                self.action = Action::Decision(eligible);
                peer_call::send(ctx, realm, &self);
            }
            Action::Answer(code) => super::group_event(
                ctx,
                self.starter,
                lyracore_shared::quest::share_event_kind::QUEST_PUSH_RESULT,
                self.receiver,
                &code.to_string(),
            ),
            Action::Decision(eligible) => {
                let proof = (self.starter, self.starter_session, self.offered);
                if !eligible {
                    quest::share::discard_remote(ctx, self.receiver, self.quest, proof);
                } else if let Err(error) =
                    quest::share::confirm_party_accept(ctx, self.receiver, self.quest, Some(proof))
                {
                    if let Some(notice) = super::accept_notice(self.quest, &error) {
                        let packet = super::super::bounded(notice);
                        super::super::send_raw_to_character(
                            ctx,
                            self.receiver,
                            packet.opcode,
                            packet.body,
                        );
                    }
                }
            }
        }
        Ok(())
    }
}

#[test]
fn a_party_accept_checks_the_starters_session_then_returns_to_the_original_receiver() {
    let mut request = Message {
        starter: 1,
        starter_session: 11,
        receiver: 2,
        receiver_session: 22,
        quest: 123,
        offered: 7,
        action: Action::Verify,
    };
    assert_eq!(request.endpoints(), [(2, 22), (1, 11)]);
    request.action = Action::Decision(true);
    assert_eq!(request.endpoints(), [(1, 11), (2, 22)]);
    request.action = Action::Answer(3);
    assert_eq!(request.endpoints(), [(2, 22), (1, 11)]);
}
