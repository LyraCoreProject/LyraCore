pub(crate) mod remote_kill;

use lyracore_protocol::codec;
use lyracore_protocol::messages::vanilla::opcodes::ClientOpcodeMessage;
use spacetimedb::{ReducerContext, SpacetimeType};

use super::peer_call::{self, Answer, Outcome};

use super::Unhandled;

pub(super) fn receive(
    ctx: &ReducerContext,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    match message {
        ClientOpcodeMessage::CMSG_TOGGLE_PVP(request) => {
            super::available_entity(ctx, guid)?;
            crate::pvp::toggle(ctx, guid, request.set.map(|set| set.enable_pvp));
            Ok(())
        }
        ClientOpcodeMessage::MSG_INSPECT_HONOR_STATS(request) => {
            let inspector = super::available_entity(ctx, guid)?;
            inspect_honor(ctx, inspector, request.guid.guid());
            Ok(())
        }
        message => Err(Unhandled::Declined(message)),
    }
}

/// As vmangos `HandleInspectHonorStatsOpcode`, a refused inspect gets no answer.
fn inspect_honor(ctx: &ReducerContext, inspector: crate::WorldEntity, target_guid: u64) {
    let inspector_guid = inspector.guid;
    if crate::inspect::apply_inspect(ctx, inspector, target_guid).is_err() {
        return;
    }
    let (opcode, body) =
        codec::build_inspect_honor_stats(target_guid, &crate::honor::view(ctx, target_guid));
    super::send_raw_to_character(ctx, inspector_guid, opcode, body);
}

/// Sends a Character with a World Session its Honor tab; `honor` is not read without one.
pub(crate) fn honor_changed(
    ctx: &ReducerContext,
    guid: u64,
    honor: impl FnOnce() -> codec::HonorView,
) {
    let Some(owner) = super::world_session(ctx, guid) else {
        return;
    };
    // PLAYER_FIELD_BYTES holds the combo points beside the highest rank, so they go along.
    let bytes = super::logout::held_player_field_bytes(ctx, guid);
    let honor = codec::HonorView {
        action_bars: bytes.action_bars,
        stealthed: crate::spell::is_stealthed(ctx, guid),
        ..honor()
    };
    let (opcode, body) = codec::build_honor_values(guid, &honor, bytes);
    super::send_raw(ctx, owner.connection_id, opcode, body, false);
}

pub(crate) fn stealth_changed(ctx: &ReducerContext, guid: u64) {
    if let Some(owner) = super::world_session(ctx, guid) {
        let honor = crate::honor::view(ctx, guid);
        let (opcode, body) = codec::build_stealth_values(guid, &honor);
        super::send_raw(ctx, owner.connection_id, opcode, body, false);
    }
}

/// SMSG_PVP_CREDIT: the combat log line of one kill's honor.
pub(crate) fn credit(ctx: &ReducerContext, guid: u64, honor: i32, victim_guid: u64, rank: u8) {
    let (opcode, body) = codec::build_pvp_credit(honor, victim_guid, u32::from(rank));
    super::send_raw_to_character(ctx, guid, opcode, body);
}

/// World::SendZoneText sends system chat to both factions in the named zone.
pub(crate) fn zone_text(ctx: &ReducerContext, zone: u32, text: &str) {
    use super::game_native_player;
    use crate::game_world_entity;
    use lyracore_protocol::messages::vanilla::opcodes::ServerOpcodeMessage;
    let packet = super::bounded(ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(
        codec::build_gm_system_message(text.into()),
    )));
    for session in ctx.db.game_native_player().by_zone().filter(zone) {
        if ctx
            .db
            .game_world_entity()
            .guid()
            .find(session.character_guid)
            .is_some_and(|player| player.zone_id == zone)
        {
            super::send_raw(
                ctx,
                session.connection_id,
                packet.opcode,
                packet.body.clone(),
                false,
            );
        }
    }
}

/// Map::SendDefenseMessage reaches everyone on the Eastern Kingdoms map,
/// including players outside the tower event zones.
pub(crate) fn defense_message(ctx: &ReducerContext, zone: u32, text: u32) {
    use crate::{game_creature_ai_broadcast_text, game_world_entity};
    let Some(line) = ctx.db.game_creature_ai_broadcast_text().id().find(text) else {
        return;
    };
    for player in ctx.db.game_world_entity().by_entry().filter(0u32) {
        if player.is_player() && player.map_id == 0 && player.instance_id == 0 {
            let Some(session) = super::world_session(ctx, player.guid) else {
                continue;
            };
            let gender = (player.unit_bytes_0 >> 16) as u8;
            let localized = defense_line(text, session.locale, |key| {
                ctx.db.game_creature_ai_broadcast_text().id().find(key)
            });
            let body = defense_body(
                zone,
                localized.as_ref().unwrap_or(&line).text_for_gender(gender),
            );
            super::send_raw(ctx, session.connection_id, 0x033B, body, false);
        }
    }
}

fn defense_line<T>(id: u32, locale: u8, lookup: impl FnOnce(u32) -> Option<T>) -> Option<T> {
    lyracore_shared::chat::localized_broadcast_id(id, locale).and_then(lookup)
}

fn defense_body(zone: u32, text: &str) -> Vec<u8> {
    let mut body = Vec::with_capacity(9 + text.len());
    body.extend(zone.to_le_bytes());
    body.extend((text.len() as u32 + 1).to_le_bytes());
    body.extend(text.as_bytes());
    body.push(0);
    body
}

#[derive(SpacetimeType)]
pub(super) struct AreaAlert {
    area_id: u32,
    map_id: u32,
    instance_id: u64,
    tap_race: u8,
    sent_seconds: u64,
}

#[derive(SpacetimeType)]
pub(super) enum AlertCall {
    Request(AreaAlert),
    Announce(AreaAlert),
}

impl peer_call::Call for AlertCall {
    const KIND: peer_call::CallKind = peer_call::CallKind::AreaAlert;

    fn subject(&self) -> String {
        let (Self::Request(alert) | Self::Announce(alert)) = self;
        format!(
            "attack on area {} in map {} instance {}",
            alert.area_id, alert.map_id, alert.instance_id
        )
    }
}

impl AreaAlert {
    // Outages must not replay a stale warning to a later population of the map.
    fn current(&self, now: u64) -> bool {
        now.saturating_sub(self.sent_seconds) <= 10
    }

    /// Map::SendToPlayers filters by the opposing team across the whole map instance.
    fn broadcast(&self, ctx: &ReducerContext) {
        use crate::game_world_entity;
        for player in ctx.db.game_world_entity().by_entry().filter(0u32) {
            if receives_alert(self.map_id, self.instance_id, self.tap_race, &player) {
                // SMSG_ZONE_UNDER_ATTACK carries the raw AreaTable ID, including subzones.
                super::send_raw_to_character(
                    ctx,
                    player.guid,
                    0x0254,
                    self.area_id.to_le_bytes().to_vec(),
                );
            }
        }
    }
}

pub(crate) fn zone_under_attack(
    ctx: &ReducerContext,
    victim: &crate::WorldEntity,
    tap_race: u8,
    area_id: u32,
) {
    let alert = AreaAlert {
        area_id,
        map_id: victim.map_id,
        instance_id: victim.instance_id,
        tap_race,
        sent_seconds: crate::time::now_secs(ctx),
    };
    if let Some(realm) = crate::peer::realm_shard(ctx) {
        peer_call::send(ctx, realm, &AlertCall::Request(alert));
    } else if crate::combat::death::reserve_alert(ctx, area_id, alert.sent_seconds) {
        alert.broadcast(ctx);
    }
}

pub(super) fn apply_alert(ctx: &ReducerContext, call: AlertCall) -> Result<(), String> {
    let now = crate::time::now_secs(ctx);
    match call {
        AlertCall::Request(alert) => {
            super::directory::require_world(ctx)?;
            if alert.current(now)
                && crate::combat::death::reserve_alert(ctx, alert.area_id, alert.sent_seconds)
            {
                peer_call::send(ctx, ctx.sender(), &AlertCall::Announce(alert));
            }
        }
        AlertCall::Announce(alert) => {
            crate::peer::require_sender(ctx, crate::peer::realm_shard(ctx))?;
            if alert.current(now) {
                alert.broadcast(ctx);
            }
        }
    }
    Ok(())
}

pub(super) fn alert_answered(ctx: &ReducerContext, call: AlertCall, outcome: Outcome) -> Answer {
    let (AlertCall::Request(alert) | AlertCall::Announce(alert)) = call;
    alert_answer(&alert, outcome, crate::time::now_secs(ctx))
}

fn alert_answer(alert: &AreaAlert, outcome: Outcome, now: u64) -> Answer {
    if matches!(outcome, Outcome::Undelivered(_)) && alert.current(now) {
        Answer::Resend
    } else {
        Answer::Settled
    }
}

fn receives_alert(
    map_id: u32,
    instance_id: u64,
    tap_race: u8,
    player: &crate::WorldEntity,
) -> bool {
    use lyracore_shared::faction::team_for_race;
    player.is_player()
        && player.map_id == map_id
        && player.instance_id == instance_id
        && team_for_race(player.race()) != team_for_race(tap_race)
}

#[cfg(test)]
mod tests {
    use super::receives_alert;
    use crate::WorldEntity;

    #[test]
    fn tower_defense_uses_the_session_locale_with_default_fallback() {
        let key = lyracore_shared::chat::localized_broadcast_id(13629, 3).unwrap();
        let line = |locale| {
            super::defense_line(13629, locale, |id| (id == key).then_some("Turm"))
                .unwrap_or("Tower")
        };
        assert_eq!(line(3), "Turm");
        assert_eq!(line(0), "Tower");
        assert_eq!(line(2), "Tower");
    }

    #[test]
    fn defense_length_includes_the_terminator_and_counts_utf8_bytes() {
        assert_eq!(
            super::defense_body(139, "é!"),
            [139, 0, 0, 0, 4, 0, 0, 0, 0xc3, 0xa9, 33, 0]
        );
    }

    #[test]
    fn a_realm_alert_only_retries_while_the_original_warning_is_current() {
        use super::{alert_answer, Answer, AreaAlert, Outcome};
        let alert = AreaAlert {
            area_id: 7,
            map_id: 1,
            instance_id: 42,
            tap_race: 1,
            sent_seconds: 100,
        };
        let unavailable = || Outcome::Undelivered("offline".into());
        assert!(alert_answer(&alert, unavailable(), 110) == Answer::Resend);
        assert!(alert_answer(&alert, unavailable(), 111) == Answer::Settled);
        assert!(alert_answer(&alert, Outcome::Accepted, 101) == Answer::Settled);
        assert!(
            alert_answer(&alert, Outcome::Refused("wrong world".into()), 101) == Answer::Settled
        );
    }

    #[test]
    fn the_opposing_team_receives_the_alert_across_the_same_map_instance() {
        let mut player = WorldEntity::blank(2, 1, 42, [3000.0, 0.0, 0.0, 0.0]);
        player.type_mask = lyracore_shared::constants::type_mask::PLAYER_BIT;
        player.unit_bytes_0 = 2; // Orc
        assert!(receives_alert(1, 42, 1, &player));
        assert!(!receives_alert(1, 42, 6, &player));
        player.instance_id = 43;
        assert!(!receives_alert(1, 42, 1, &player));
        player.instance_id = 42;
        player.map_id = 0;
        assert!(!receives_alert(1, 42, 1, &player));
    }
}
