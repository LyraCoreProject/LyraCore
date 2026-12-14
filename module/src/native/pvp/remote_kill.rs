//! A solo tagger can leave the map between first threat and death. A Group's
//! distance checks still run beside the victim, where the nearby members are.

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
    fn matches_session(&self, current: Option<u128>) -> bool {
        current == Some(self.connection)
    }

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
    if crate::peer::world_shard(ctx).is_some() {
        directory::require_world(ctx)?;
        let Some(player) = ctx.db.game_party_character().guid().find(kill.tagger) else {
            return Ok(());
        };
        // The directory follows a Transfer to its current holder. Never pay a
        // later login that reused the same Character.
        if kill.matches_session(Some(player.connection)) {
            if let Some(holder) = realm_party::current(ctx, &player) {
                peer_call::send(ctx, holder, &kill);
            }
        }
        return Ok(());
    }
    crate::peer::require_sender(ctx, crate::peer::realm_shard(ctx))?;
    let session = if kill.connection == 0 {
        package_actor::local(ctx, kill.tagger).ok().map(|_| 0)
    } else {
        world_session(ctx, kill.tagger).map(|session| session.connection_id.to_u128())
    };
    if !kill.matches_session(session)
        || !ctx
            .db
            .game_world_entity()
            .guid()
            .find(kill.tagger)
            .is_some_and(|unit| unit.is_player())
    {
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
        None,
        kill.share,
        kill.honorless,
    );
    Ok(())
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
        assert!(received.matches_session(Some(90)));
        assert!(!received.matches_session(Some(91)));
        assert!(!received.matches_session(None));
        assert!(answered(Outcome::Undelivered("offline".into())) == Answer::Resend);
        assert!(answered(Outcome::Accepted) == Answer::Settled);
    }
}
