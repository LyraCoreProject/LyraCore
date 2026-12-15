//! The victim's Shard decides eligibility, including remote members' Corpse reach.
//! A solo tagger gets the full kill. A remote Group member gets only reputation.

use spacetimedb::{ReducerContext, SpacetimeType};

use crate::native::{
    directory, package_actor,
    peer_call::{self, Answer, Outcome},
    realm_party::{self, game_party_character, PartyCharacter},
    world_session,
};
use crate::{game_creature_template, game_world_entity, WorldEntity};

pub(crate) fn report(ctx: &ReducerContext, guid: u64) -> Option<PartyCharacter> {
    crate::peer::realm_shard(ctx)?;
    ctx.db.game_party_character().guid().find(guid)
}

// A party notification follows the same login across transfers, independently
// of the distance and participation checks for XP and reputation.
#[derive(SpacetimeType)]
pub(in crate::native) struct KillLog {
    guid: u64,
    connection: u128,
    tap: u64,
    victim: u64,
}

impl peer_call::Call for KillLog {
    const KIND: peer_call::CallKind = peer_call::CallKind::KillLog;

    fn subject(&self) -> String {
        format!("kill log for {} on {}", self.guid, self.victim)
    }
}

pub(in crate::native) fn send_log(ctx: &ReducerContext, guid: u64, tap: u64, victim: u64) {
    let Some(realm) = crate::peer::realm_shard(ctx) else {
        return;
    };
    let Some(player) = report(ctx, guid).filter(|p| p.online && p.connection != 0) else {
        return;
    };
    peer_call::send(
        ctx,
        realm,
        &KillLog {
            guid,
            connection: player.connection,
            tap,
            victim,
        },
    );
}

pub(in crate::native) fn apply_log(ctx: &ReducerContext, call: KillLog) -> Result<(), String> {
    if at_holder(ctx, call.guid, call.connection, &call)? {
        crate::native::combat::kill_log(ctx, call.guid, call.tap, call.victim);
    }
    Ok(())
}

/// No body, Account or mutable table row travels. The destination reads the
/// same imported creature and reputation templates as the victim's Shard.
#[derive(SpacetimeType)]
pub(in crate::native) struct SoloKill {
    tagger: u64,
    connection: u128,
    victim: u64,
    entry: u32,
    level: u32,
    map_id: u32,
    instance_id: u64,
    traits: u32,
    no_kill_reward: bool,
    share: f32,
    honorless: bool,
}

impl peer_call::Call for SoloKill {
    const KIND: peer_call::CallKind = peer_call::CallKind::SoloKill;

    fn subject(&self) -> String {
        format!("kill of {} by tagger {}", self.victim, self.tagger)
    }
}

pub(crate) fn send(ctx: &ReducerContext, tagger: u64, victim: &WorldEntity, share: f32) {
    let Some(realm) = crate::peer::realm_shard(ctx) else {
        return;
    };
    let Some(player) = report(ctx, tagger).filter(|player| player.online) else {
        return;
    };
    peer_call::send(
        ctx,
        realm,
        &SoloKill {
            tagger,
            connection: player.connection,
            victim: victim.guid,
            entry: victim.entry,
            level: victim.level,
            map_id: victim.map_id,
            instance_id: victim.instance_id,
            traits: victim.traits,
            no_kill_reward: victim.no_kill_reward,
            share,
            honorless: crate::honor::has_no_pvp_credit(ctx, victim.guid),
        },
    );
}

impl SoloKill {
    fn victim(&self) -> WorldEntity {
        let mut victim = WorldEntity::blank(self.victim, self.map_id, self.instance_id, [0.0; 4]);
        victim.entry = self.entry;
        victim.level = self.level;
        victim.traits = self.traits;
        victim.no_kill_reward = self.no_kill_reward;
        victim
    }
}

pub(in crate::native) fn apply(ctx: &ReducerContext, kill: SoloKill) -> Result<(), String> {
    if !(kill.share > 0.0 && kill.share <= 1.0) {
        return Err("invalid kill damage share".into());
    }
    if !at_holder(ctx, kill.tagger, kill.connection, &kill)? {
        return Ok(());
    }
    let victim = kill.victim();
    let template = ctx.db.game_creature_template().entry().find(kill.entry);
    let entitlement = crate::loot::tag::DeathEntitlement::solo(kill.tagger);
    crate::reputation::reward_kill(ctx, &victim, &entitlement);
    crate::combat::death::award_tag_rewards(
        ctx,
        &victim,
        template.as_ref(),
        &entitlement,
        kill.share,
        kill.honorless,
    );
    Ok(())
}

fn matches_session(connection: u128, current: Option<u128>) -> bool {
    current == Some(connection)
}

fn at_holder(
    ctx: &ReducerContext,
    guid: u64,
    connection: u128,
    call: &impl peer_call::Call,
) -> Result<bool, String> {
    if crate::peer::world_shard(ctx).is_some() {
        directory::require_world(ctx)?;
        let Some(player) = ctx.db.game_party_character().guid().find(guid) else {
            return Ok(false);
        };
        // The directory follows a Transfer to its current holder. Never pay a
        // later login that reused the same Character.
        if connection == player.connection {
            if let Some(holder) = realm_party::current(ctx, &player) {
                peer_call::send(ctx, holder, call);
            }
        }
        return Ok(false);
    }
    crate::peer::require_sender(ctx, crate::peer::realm_shard(ctx))?;
    let session = if connection == 0 {
        package_actor::local(ctx, guid).ok().map(|_| 0)
    } else {
        world_session(ctx, guid).map(|session| session.connection_id.to_u128())
    };
    if !matches_session(connection, session)
        || !ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|unit| unit.is_player())
    {
        return Ok(false);
    }
    Ok(true)
}

/// The victim's Shard checked Corpse reach or counted the surviving squad.
/// Only the Character's holder can read its reputation, level and auras.
#[derive(SpacetimeType, Debug, PartialEq, Clone, Copy)]
pub(crate) enum ReputationReward {
    Kill(KillReward),
    Rajaxx(RajaxxReward),
}

#[derive(SpacetimeType, Debug, PartialEq, Clone, Copy)]
pub(crate) struct KillReward {
    pub entry: u32,
    pub level: u32,
}

#[derive(SpacetimeType, Debug, PartialEq, Clone, Copy)]
pub(crate) struct RajaxxReward {
    pub base: i32,
    pub helper: i32,
    pub survivors: u32,
}

#[derive(SpacetimeType)]
pub(in crate::native) struct GroupReputation {
    guid: u64,
    connection: u128,
    reward: ReputationReward,
}

impl peer_call::Call for GroupReputation {
    const KIND: peer_call::CallKind = peer_call::CallKind::GroupReputation;

    fn subject(&self) -> String {
        format!("group reputation for {}", self.guid)
    }
}

pub(crate) fn send_reputation(ctx: &ReducerContext, guid: u64, reward: ReputationReward) {
    let Some(realm) = crate::peer::realm_shard(ctx) else {
        return;
    };
    let Some(player) = report(ctx, guid).filter(|p| p.online) else {
        return;
    };
    peer_call::send(
        ctx,
        realm,
        &GroupReputation {
            guid,
            connection: player.connection,
            reward,
        },
    );
}

pub(in crate::native) fn apply_reputation(
    ctx: &ReducerContext,
    call: GroupReputation,
) -> Result<(), String> {
    if at_holder(ctx, call.guid, call.connection, &call)? {
        crate::reputation::pay_group_member(ctx, call.guid, call.reward);
    }
    Ok(())
}

#[test]
fn a_remote_corpse_routes_only_kill_reputation_to_its_session() {
    use crate::loot::tag::{DeathEntitlement, FallenMember, FallenReach};
    use peer_call::Call;
    let entitlement = DeathEntitlement {
        tagger_guid: 12,
        group_id: Some(1),
        recipients: vec![12],
        fallen: vec![FallenMember {
            guid: 18,
            reach: FallenReach::Corpse,
        }],
    };
    assert!(entitlement.pays());
    assert_eq!(entitlement.quest_credited(), [12]);
    let call = GroupReputation {
        guid: entitlement.fallen_guids().next().unwrap(),
        connection: 42,
        reward: ReputationReward::Kill(KillReward {
            entry: 123,
            level: 56,
        }),
    };
    let bytes = spacetimedb::sats::bsatn::to_vec(&call).unwrap();
    let received: GroupReputation = peer_call::decode(&bytes).unwrap();
    assert_eq!((received.guid, received.connection), (18, 42));
    assert_eq!(received.reward, call.reward);
    assert!(matches_session(received.connection, Some(42)));
    assert!(!matches_session(received.connection, Some(43)));
    assert_ne!(GroupReputation::KIND as u16, SoloKill::KIND as u16);
}

pub(in crate::native) fn answered(outcome: Outcome) -> Answer {
    match outcome {
        Outcome::Undelivered(_) => Answer::Resend,
        Outcome::Accepted | Outcome::Refused(_) | Outcome::Abandoned(_) => Answer::Settled,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_kill_preserves_the_victim_and_excludes_a_later_login() {
        let kill = SoloKill {
            tagger: 111,
            connection: 90,
            victim: 222,
            entry: 456,
            level: 52,
            map_id: 36,
            instance_id: 7,
            traits: 0,
            no_kill_reward: true,
            share: 0.75,
            honorless: true,
        };
        let bytes = spacetimedb::sats::bsatn::to_vec(&kill).unwrap();
        let received: SoloKill = peer_call::decode(&bytes).unwrap();
        let victim = received.victim();
        assert_eq!((victim.guid, victim.entry, victim.level), (222, 456, 52));
        assert_eq!((victim.map_id, victim.instance_id), (36, 7));
        assert_eq!(victim.traits, kill.traits);
        assert!(victim.no_kill_reward);
        assert!(received.honorless && received.share == 0.75);
        assert!(matches_session(received.connection, Some(90)));
        assert!(!matches_session(received.connection, Some(91)));
        assert!(!matches_session(received.connection, None));
        assert!(answered(Outcome::Undelivered("offline".into())) == Answer::Resend);
        assert!(answered(Outcome::Accepted) == Answer::Settled);
    }
}
