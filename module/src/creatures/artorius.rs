//! vmangos d9173eca winterspring.cpp, npc_artoriusAI::BeginEvent and Transform.
use super::{
    eventai::{
        current_definition_revision, movement, DefaultMovement, HomePosition, IdleMovementIntent,
        MovementOperation, RelayFlagOperation,
    },
    presentation::{apply_relay_npc_flags, update_entry},
    rest::play_emote,
    solenor::ENTRY as SOLENOR,
    TickScope,
};
use crate::{game_world_entity, time, WorldEntity};
use lyracore_protocol::messages::vanilla::Emote;
use spacetimedb::{table, ReducerContext, Table};

pub(super) const AMIABLE: u32 = 14531;
const DOOMBRINGER: u32 = 14535;
const NELSON: u32 = 14536;
pub(crate) const FRANKLIN: u32 = 14529;
const KLINFRAN: u32 = 14534;

// Solenor, Artorius and Klinfran share the same reveal timers.
fn reveal(entry: u32) -> Option<(Emote, u32)> {
    match entry {
        AMIABLE => Some((Emote::OneshotRoar, DOOMBRINGER)),
        NELSON => Some((Emote::OneshotLaugh, SOLENOR)),
        FRANKLIN => Some((Emote::OneshotPoint, KLINFRAN)),
        _ => None,
    }
}

#[table(accessor = game_artorius_reveal, name = "volatile_game_artorius_reveal")]
pub struct ArtoriusReveal {
    #[primary_key]
    pub actor: u64,
    pub instance_id: u64,
    pub player: u64,
    pub started_ms: u64,
    pub roared: bool,
}
crate::outside_table_catalog!(game_artorius_reveal);

pub(crate) fn begin(ctx: &ReducerContext, npc: &WorldEntity, invoker: Option<u64>) {
    if npc.dead || reveal(npc.entry).is_none() {
        return;
    }
    let Some(player) = invoker
        .and_then(|guid| ctx.db.game_world_entity().guid().find(guid))
        .filter(|unit| unit.is_player())
    else {
        return;
    };
    movement::apply(
        ctx,
        npc.guid,
        current_definition_revision(ctx, npc.guid),
        MovementOperation::ReplaceIdle(IdleMovementIntent::Stationary),
    );
    let _ = apply_relay_npc_flags(ctx, npc.guid, npc.npc_flags, RelayFlagOperation::Remove);

    // Reset initializes the timers. Another BeginEvent only replaces the hunter.
    let rows = ctx.db.game_artorius_reveal();
    if let Some(mut row) = rows.actor().find(npc.guid) {
        row.player = player.guid;
        rows.actor().update(row);
    } else {
        rows.insert(ArtoriusReveal {
            actor: npc.guid,
            instance_id: npc.instance_id,
            player: player.guid,
            started_ms: time::now_ms(ctx),
            roared: false,
        });
    }
}

impl ArtoriusReveal {
    fn advance(&mut self, now: u64) -> (bool, bool) {
        let elapsed = now.saturating_sub(self.started_ms);
        let roar = !self.roared && elapsed >= 5000;
        self.roared |= roar;
        (roar, elapsed > 10000)
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let rows = ctx.db.game_artorius_reveal();
    let now = time::now_ms(ctx);
    for mut row in rows.iter().filter(|r| scope.owns(r.actor, r.instance_id)) {
        let (roar, transform) = row.advance(now);
        if !roar && !transform {
            continue;
        }
        let actor = row.actor;
        let Some((npc, (emote, demon))) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(actor)
            .filter(|unit| !unit.dead)
            .and_then(|unit| reveal(unit.entry).map(|pair| (unit, pair)))
        else {
            rows.actor().delete(actor);
            continue;
        };
        if roar {
            let _ = play_emote(ctx, npc, emote.as_int(), 0);
        }
        if !transform {
            rows.actor().update(row);
            continue;
        }
        // Doombringer's Reset clears the hunter even if the player has left.
        rows.actor().delete(actor);
        if update_entry(ctx, actor, demon).is_ok() {
            if demon == SOLENOR {
                super::solenor::reset(ctx, actor);
            }
            let revision = current_definition_revision(ctx, actor);
            movement::apply(
                ctx,
                actor,
                revision,
                MovementOperation::SetHome(HomePosition::Current),
            );
            movement::apply(
                ctx,
                actor,
                revision,
                MovementOperation::SetDefault(DefaultMovement {
                    idle: IdleMovementIntent::Stationary,
                    always_replace: true,
                }),
            );
        }
    }
}

pub(super) fn forget(ctx: &ReducerContext, actor: u64) {
    if reveal((lyracore_shared::guid::low(actor) >> 24) as u32).is_some() {
        ctx.db.game_artorius_reveal().actor().delete(actor);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn franklin_points_before_revealing_klinfran() {
        let (emote, entry) = reveal(14529).unwrap();
        assert_eq!(emote.as_int(), Emote::OneshotPoint.as_int());
        assert_eq!(entry, 14534);
        assert!(reveal(entry).is_none());
    }

    #[test]
    fn nelson_laughs_before_revealing_solenor() {
        let (emote, entry) = reveal(14536).unwrap();
        assert_eq!(emote.as_int(), Emote::OneshotLaugh.as_int());
        assert_eq!(entry, 14530);
        assert!(reveal(entry).is_none());
    }

    #[test]
    fn artorius_roars_once_at_five_seconds_and_transforms_strictly_after_ten() {
        let mut reveal = ArtoriusReveal {
            actor: 1,
            instance_id: 0,
            player: 2,
            started_ms: 100,
            roared: false,
        };
        assert_eq!(reveal.advance(5099), (false, false));
        assert_eq!(reveal.advance(5100), (true, false));
        assert_eq!(reveal.advance(10100), (false, false));
        assert_eq!(reveal.advance(10101), (false, true));
        reveal.roared = false;
        assert_eq!(reveal.advance(10101), (true, true));
    }
}
