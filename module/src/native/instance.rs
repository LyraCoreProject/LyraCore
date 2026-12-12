use lyracore_protocol::codec;
use lyracore_protocol::messages::vanilla::{
    opcodes::ServerOpcodeMessage, Map, RaidInfo, RaidInstanceMessage, TransferAbortReason,
    SMSG_INSTANCE_SAVE_CREATED, SMSG_RAID_INSTANCE_INFO, SMSG_RAID_INSTANCE_MESSAGE,
};
use spacetimedb::{ConnectionId, ReducerContext, ScheduleAt};

use crate::{game_instance_removal, game_world_entity, InstanceRemoval};

fn remaining_ms(due: ScheduleAt, now: i64) -> u32 {
    let ScheduleAt::Time(at) = due else {
        return 0;
    };
    let micros = at.to_micros_since_unix_epoch().saturating_sub(now).max(0) as u64;
    micros.div_ceil(1000).min(u64::from(u32::MAX)) as u32
}

pub(crate) fn removal_changed(ctx: &ReducerContext, guid: u64, row: Option<&InstanceRemoval>) {
    let timer = row.map_or(0, |row| {
        remaining_ms(
            match row.scheduled_at {
                ScheduleAt::Time(at) => ScheduleAt::Time(crate::time::scheduled_time(ctx, at)),
                interval => interval,
            },
            crate::time::now(ctx).to_micros_since_unix_epoch(),
        )
    });
    let (opcode, body) = codec::build_raid_group_only(timer);
    super::send_raw_to_character(ctx, guid, opcode, body);
}

pub(crate) fn raid_group_required(ctx: &ReducerContext, guid: u64) {
    let (opcode, body) = codec::build_raid_group_required();
    super::send_raw_to_character(ctx, guid, opcode, body);
}

/// A World Port into a raid map also shows the time to its Raid Reset, as vmangos
/// `WorldSession::HandleMoveWorldportAckOpcode` does.
pub(super) fn replay(ctx: &ReducerContext, guid: u64, entry: crate::character::WorldEntry) {
    let row = ctx.db.game_instance_removal().character_guid().find(guid);
    if entry == crate::character::WorldEntry::Login || row.is_some() {
        removal_changed(ctx, guid, row.as_ref());
    }
    if entry != crate::character::WorldEntry::WorldPort {
        return;
    }
    let Some(map_id) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .map(|entity| entity.map_id)
    else {
        return;
    };
    if let Some(seconds) = crate::raid_lockout::seconds_to_reset(ctx, map_id) {
        raid_reset_warning(ctx, guid, map_id, seconds);
    }
}

/// vmangos `Player::SendInstanceResetWarning` picks the message by the time left.
fn reset_message(seconds: u32) -> RaidInstanceMessage {
    match seconds {
        3_601.. => RaidInstanceMessage::Welcome,
        901..=3_600 => RaidInstanceMessage::WarningHours,
        301..=900 => RaidInstanceMessage::WarningMin,
        _ => RaidInstanceMessage::WarningMinSoon,
    }
}

pub(crate) fn raid_reset_warning(ctx: &ReducerContext, guid: u64, map_id: u32, seconds: u32) {
    let Ok(map) = Map::try_from(map_id) else {
        return;
    };
    super::send_to_character(
        ctx,
        guid,
        ServerOpcodeMessage::SMSG_RAID_INSTANCE_MESSAGE(Box::new(SMSG_RAID_INSTANCE_MESSAGE {
            message_type: reset_message(seconds),
            map,
            time_left: seconds,
        })),
        super::EncodeFailure::Panic,
    );
}

pub(crate) fn instance_save_created(ctx: &ReducerContext, guid: u64) {
    super::send_to_character(
        ctx,
        guid,
        ServerOpcodeMessage::SMSG_INSTANCE_SAVE_CREATED(SMSG_INSTANCE_SAVE_CREATED { unknown: 0 }),
        super::EncodeFailure::Panic,
    );
}

/// vmangos `DungeonMap::CanEnter` sends `TRANSFER_ABORT_MAX_PLAYERS` for a full run.
pub(crate) fn instance_full(ctx: &ReducerContext, guid: u64) {
    let (opcode, body) = codec::build_transfer_aborted(TransferAbortReason::IsFull);
    super::send_raw_to_character(ctx, guid, opcode, body);
}

/// Player::SendNewWorld follows the destination with the Character's permanent Raid Lockouts.
pub(super) fn saved_instances(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
) -> Result<(), String> {
    let saves = crate::raid_lockout::raid_info(ctx, guid);
    // Build 5875 SMSG_UPDATE_INSTANCE_OWNERSHIP carries a 32-bit boolean.
    super::send_raw(
        ctx,
        connection,
        0x032b,
        u32::from(!saves.is_empty()).to_le_bytes().to_vec(),
        false,
    );
    for (map_id, _, _) in saves {
        let map = Map::try_from(map_id).map_err(|_| format!("invalid raid map {map_id}"))?;
        super::send(
            ctx,
            connection,
            ServerOpcodeMessage::SMSG_UPDATE_LAST_INSTANCE(
                lyracore_protocol::messages::vanilla::SMSG_UPDATE_LAST_INSTANCE { map },
            ),
            false,
        )?;
    }
    Ok(())
}

/// vmangos `Player::SendRaidInfo`.
pub(super) fn raid_info(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
) -> Result<(), String> {
    let raid_infos = crate::raid_lockout::raid_info(ctx, guid)
        .into_iter()
        .filter_map(|(map_id, seconds, instance_id)| {
            Some(RaidInfo {
                map: Map::try_from(map_id).ok()?,
                reset_time: seconds,
                instance_id: u32::try_from(instance_id).ok()?,
            })
        })
        .collect();
    super::send(
        ctx,
        connection,
        ServerOpcodeMessage::SMSG_RAID_INSTANCE_INFO(Box::new(SMSG_RAID_INSTANCE_INFO {
            raid_infos,
        })),
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use spacetimedb::Timestamp;

    #[test]
    fn a_reset_warning_names_the_hour_the_minutes_or_the_last_minutes() {
        assert_eq!(reset_message(3_601), RaidInstanceMessage::Welcome);
        assert_eq!(reset_message(3_600), RaidInstanceMessage::WarningHours);
        assert_eq!(reset_message(901), RaidInstanceMessage::WarningHours);
        assert_eq!(reset_message(900), RaidInstanceMessage::WarningMin);
        assert_eq!(reset_message(301), RaidInstanceMessage::WarningMin);
        assert_eq!(reset_message(300), RaidInstanceMessage::WarningMinSoon);
        assert_eq!(reset_message(0), RaidInstanceMessage::WarningMinSoon);
    }

    #[test]
    fn countdown_rounds_up_and_clears_at_its_deadline() {
        let due = ScheduleAt::Time(Timestamp::from_micros_since_unix_epoch(60_000_000));
        assert_eq!(remaining_ms(due, 0), 60_000);
        assert_eq!(remaining_ms(due, 59_998_999), 2);
        assert_eq!(remaining_ms(due, 59_999_999), 1);
        assert_eq!(remaining_ms(due, 60_000_000), 0);
        assert_eq!(remaining_ms(due, i64::MAX), 0);
        assert_eq!(remaining_ms(due, i64::MIN), u32::MAX);
    }
}
