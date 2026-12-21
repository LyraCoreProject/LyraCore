use super::NativePlayer;
use crate::world::Position;
use lyracore_protocol::{codec, messages::vanilla::opcodes::ServerOpcodeMessage};
use spacetimedb::ReducerContext;

fn packet_name(body: &[u8]) -> Option<&str> {
    let name = body.split(|byte| *byte == 0).next()?;
    (name.len() <= 12)
        .then(|| std::str::from_utf8(name).ok())
        .flatten()
}

pub(super) fn packet(ctx: &ReducerContext, player: &NativePlayer, body: &[u8]) {
    if let Some(name) = packet_name(body) {
        run(ctx, player, name);
    }
}

fn reply(ctx: &ReducerContext, guid: u64, text: &str) {
    let packet = super::bounded(ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(
        codec::build_gm_system_message(text.to_owned()),
    )));
    super::send_raw_to_character(ctx, guid, packet.opcode, packet.body);
}

fn allowed(security: u8) -> bool {
    // SEC_TICKETMASTER in the default command table.
    security >= 2
}

fn online_pose(from: Position, to: Position) -> [f32; 4] {
    let angle = (to.y - from.y)
        .atan2(to.x - from.x)
        .rem_euclid(std::f32::consts::TAU);
    [to.x, to.y, to.z + 5.0, angle]
}

pub(super) fn run(ctx: &ReducerContext, player: &NativePlayer, name: &str) {
    let guid = player.character_guid;
    let security = crate::auth::gm_level(ctx, player.account_id);
    if !allowed(security) {
        return reply(ctx, guid, "This command is not available to you.");
    }
    let Some(target) = crate::helpers::character_by_name(ctx, name.trim()) else {
        return reply(ctx, guid, "Player not found!");
    };
    if target.guid == guid {
        return reply(ctx, guid, "You can't teleport self to self!");
    }
    let Ok(caller) = crate::helpers::live_entity(ctx, guid) else {
        return;
    };
    let link = format!("|cffffffff|Hplayer:{}|h[{}]|h|r", target.name, target.name);
    let (map, instance, pose, status) = if let Ok(unit) =
        crate::helpers::live_entity(ctx, target.guid)
    {
        if crate::battleground::participates(ctx, target.guid)
            && caller.instance_id != unit.instance_id
        {
            return reply(ctx, guid, "This command is not available to you.");
        }
        if unit.instance_id != 0
            && crate::group::group_of(ctx, guid).is_some()
            && !crate::group::same_group(ctx, guid, target.guid)
        {
            return reply(
                ctx,
                guid,
                "You cannot go to the player's instance because you are in a party now.",
            );
        }
        let viewer = crate::auth::gm_level(ctx, target.account_id);
        if super::social::Listing::for_character(ctx, guid, security, u8::MAX).listed_for(viewer) {
            if let Some(source) = crate::helpers::character_by_guid(ctx, guid) {
                reply(
                    ctx,
                    target.guid,
                    &format!(
                        "|cffffffff|Hplayer:{}|h[{}]|h|r is appearing to your location.",
                        source.name, source.name
                    ),
                );
            }
        }
        (
            unit.map_id,
            unit.instance_id,
            online_pose(
                crate::world::position(ctx, &caller),
                crate::world::position(ctx, &unit),
            ),
            "online",
        )
    } else {
        (
            target.map_id,
            0,
            [
                target.x,
                target.y,
                target.z,
                crate::world::position(ctx, &caller).orientation,
            ],
            "offline",
        )
    };
    reply(
        ctx,
        guid,
        &format!("Appearing at {link}'s location ({status})."),
    );
    crate::taxi::end_flight(ctx, guid);
    let _ = crate::world::teleport(ctx, guid, map, instance, pose);
}

#[test]
fn teleport_to_unit_checks_the_name_and_ticketmaster_rank_before_appearing_above_the_target() {
    assert_eq!(packet_name(b"Abcdefghijkl\0tail"), Some("Abcdefghijkl"));
    assert_eq!(packet_name(b"Abcdefghijklm\0"), None);
    assert!(!allowed(0) && !allowed(1) && allowed(2) && allowed(3));
    let from = Position {
        x: 1.,
        y: 2.,
        z: 1.,
        orientation: 0.,
    };
    let to = Position {
        x: 1.,
        y: 3.,
        z: 4.,
        orientation: 1.,
    };
    assert_eq!(
        online_pose(from, to),
        [1., 3., 9., std::f32::consts::FRAC_PI_2]
    );
}
