//! The operator owns process shutdown. These timers only notify online players.
use lyracore_protocol::{
    codec,
    messages::vanilla::{opcodes::ServerOpcodeMessage, ServerMessageType, SMSG_SERVER_MESSAGE},
    world::Packet,
};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

use super::game_native_player;
use crate::{helpers::require_operator, time};

#[table(
    accessor = game_server_countdown,
    name = "volatile_game_server_countdown",
    scheduled(tick_server_countdown),
)]
pub struct ServerCountdown {
    #[primary_key]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub deadline_secs: u64,
    pub restart: bool,
    pub idle: bool,
}

fn countdown_due(left: u64) -> bool {
    match left {
        0 => false,
        1..10 => true,
        10..30 => left.is_multiple_of(5),
        30..300 => left.is_multiple_of(60),
        300..1800 => left.is_multiple_of(300),
        1800..43200 => left.is_multiple_of(3600),
        _ => left > 43200 && left.is_multiple_of(43200),
    }
}

fn remaining(seconds: u64) -> String {
    let mut text = String::new();
    for (count, unit) in [
        (seconds / 86400, "Day"),
        (seconds / 3600 % 24, "Hour"),
        (seconds / 60 % 60, "Minute"),
        (seconds % 60, "Second"),
    ] {
        if count == 0 {
            continue;
        }
        text.push_str(&format!("{count} {unit}"));
        if count != 1 {
            text.push('s');
        }
        text.push(if unit == "Second" { '.' } else { ' ' });
    }
    text
}

fn notice(restart: bool, left: Option<u64>) -> Packet {
    use ServerMessageType::*;
    let message_type = match (restart, left) {
        (false, Some(_)) => ShutdownTime,
        (true, Some(_)) => RestartTime,
        (false, None) => ShutdownCancelled,
        (true, None) => RestartCancelled,
    };
    super::bounded(ServerOpcodeMessage::SMSG_SERVER_MESSAGE(Box::new(
        SMSG_SERVER_MESSAGE {
            message_type,
            message: left.map(remaining).unwrap_or_default(),
        },
    )))
}

fn broadcast(ctx: &ReducerContext, packet: Packet) {
    for player in ctx.db.game_native_player().iter() {
        super::send_raw(
            ctx,
            player.connection_id,
            packet.opcode,
            packet.body.clone(),
            false,
        );
    }
}

pub(super) fn on_login(ctx: &ReducerContext, guid: u64) {
    if let Some(row) = ctx.db.game_server_countdown().id().find(0) {
        let left = row.deadline_secs.saturating_sub(time::now_secs(ctx));
        if !row.idle && left > 0 {
            let packet = notice(row.restart, Some(left));
            super::send_raw_to_character(ctx, guid, packet.opcode, packet.body);
        }
    }
}

/// Zero cancels the current countdown, using its original shutdown mode.
#[reducer]
pub fn gw_server_countdown(
    ctx: &ReducerContext,
    seconds: u32,
    restart: bool,
    idle: bool,
) -> Result<(), String> {
    require_operator(ctx)?;
    let rows = ctx.db.game_server_countdown();
    if let Some(old) = rows.id().find(0) {
        rows.id().delete(0);
        if seconds == 0 && old.deadline_secs > time::now_secs(ctx) {
            broadcast(ctx, notice(old.restart, None));
        }
    }
    if seconds != 0 {
        rows.insert(ServerCountdown {
            id: 0,
            scheduled_at: time::schedule_interval(ctx, TimeDuration::from_micros(1_000_000)),
            deadline_secs: time::now_secs(ctx) + u64::from(seconds),
            restart,
            idle,
        });
        if !idle {
            broadcast(ctx, notice(restart, Some(u64::from(seconds))));
        }
    }
    Ok(())
}

#[reducer]
pub fn tick_server_countdown(ctx: &ReducerContext, row: ServerCountdown) {
    if !time::scheduler_authorized(ctx) {
        return;
    }
    let left = row.deadline_secs.saturating_sub(time::now_secs(ctx));
    if left == 0 {
        ctx.db.game_server_countdown().id().delete(row.id);
    } else if !row.idle && countdown_due(left) {
        broadcast(ctx, notice(row.restart, Some(left)));
    }
}

#[table(accessor = game_auto_broadcast, scheduled(tick_auto_broadcast))]
pub struct AutoBroadcast {
    #[primary_key]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub messages: Vec<Vec<String>>,
}

/// Each message has base text at index zero followed by optional DBC locale translations.
/// An empty list disables automatic announcements.
#[reducer]
pub fn gw_auto_broadcast(
    ctx: &ReducerContext,
    seconds: u32,
    messages: Vec<Vec<String>>,
) -> Result<(), String> {
    require_operator(ctx)?;
    if !messages.is_empty() && !(1..=63_072_000).contains(&seconds) {
        return Err("announcement interval must be between one second and two years".into());
    }
    for translations in &messages {
        if translations.first().is_none_or(String::is_empty)
            || translations.len() > 9
            || translations
                .iter()
                .any(|text| text.contains('\0') || text.lines().any(|line| line.len() > 255))
        {
            return Err("announcement needs base text and up to eight translations with lines of at most 255 bytes".into());
        }
    }
    let rows = ctx.db.game_auto_broadcast();
    rows.id().delete(0);
    if !messages.is_empty() {
        rows.insert(AutoBroadcast {
            id: 0,
            scheduled_at: time::schedule_interval(
                ctx,
                TimeDuration::from_micros(i64::from(seconds) * 1_000_000),
            ),
            messages,
        });
    }
    Ok(())
}

fn localized(translations: &[String], locale: u8) -> &str {
    translations
        .get(usize::from(locale))
        .filter(|text| !text.is_empty())
        .unwrap_or(&translations[0])
}

#[reducer]
pub fn tick_auto_broadcast(ctx: &ReducerContext, row: AutoBroadcast) {
    if !time::scheduler_authorized(ctx) || row.messages.is_empty() {
        return;
    }
    let selected = &row.messages[ctx.random::<u32>() as usize % row.messages.len()];
    for player in ctx.db.game_native_player().iter() {
        let locale = player.locale;
        for line in localized(selected, locale)
            .lines()
            .filter(|line| !line.is_empty())
        {
            let message = codec::build_gm_system_message(line.into());
            let packet = super::bounded(ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(message)));
            super::send_raw(ctx, player.connection_id, packet.opcode, packet.body, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_countdown_uses_reference_intervals_and_distinct_cancellations() {
        for left in [1, 9, 10, 25, 60, 300, 3600, 86400] {
            assert!(countdown_due(left));
        }
        for left in [0, 11, 30, 301, 1800, 43200] {
            assert!(!countdown_due(left));
        }
        let packet = notice(true, Some(3662));
        assert_eq!(packet.opcode, 0x291);
        assert_eq!(packet.body, b"\x02\0\0\x001 Hour 1 Minute 2 Seconds.\0");
        assert_eq!(notice(false, Some(5)).body[0], 1);
        assert_eq!(notice(false, None).body, [4, 0, 0, 0, 0]);
        assert_eq!(notice(true, None).body, [5, 0, 0, 0, 0]);
    }

    #[test]
    fn automatic_announcements_use_each_viewers_translation_or_base_text() {
        let text = ["Hello".into(), String::new(), "Bonjour".into()];
        assert_eq!(localized(&text, 2), "Bonjour");
        assert_eq!(localized(&text, 1), "Hello");
        assert_eq!(localized(&text, 8), "Hello");
    }
}
