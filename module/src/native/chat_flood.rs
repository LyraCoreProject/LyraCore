use lyracore_protocol::messages::vanilla::{
    opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
    CMSG_MESSAGECHAT_ChatType, Language, SMSG_NOTIFICATION,
};
use spacetimedb::{ReducerContext, SpacetimeType};

use super::{game_native_world_connection, NativeWorldConnection};

#[derive(SpacetimeType, Default, Clone)]
pub struct ChatFlood {
    fast_until_micros: i64,
    fast_lines: u32,
    muted_until_micros: i64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rule {
    Counted,
    Whisper,
    RefusedWhileMuted,
    Free,
}

fn rule(message: &ClientOpcodeMessage) -> Rule {
    match message {
        ClientOpcodeMessage::CMSG_MESSAGECHAT(chat) => {
            if matches!(
                chat.chat_type,
                CMSG_MESSAGECHAT_ChatType::Afk | CMSG_MESSAGECHAT_ChatType::Dnd
            ) || chat.language == Language::Addon
            {
                Rule::Free
            } else if matches!(chat.chat_type, CMSG_MESSAGECHAT_ChatType::Whisper { .. }) {
                Rule::Whisper
            } else {
                Rule::Counted
            }
        }
        ClientOpcodeMessage::CMSG_TEXT_EMOTE(_) | ClientOpcodeMessage::CMSG_EMOTE(_) => {
            Rule::RefusedWhileMuted
        }
        _ => Rule::Free,
    }
}

#[derive(Clone, Copy)]
struct Limits {
    count: u32,
    delay: u32,
    mute: u32,
}

impl Limits {
    const DEFAULT: Self = Self {
        count: 10,
        delay: 1,
        mute: 10,
    };
    fn load(ctx: &ReducerContext) -> Self {
        use crate::realm_chat::level_setting;
        Self {
            count: level_setting(ctx, "ChatFlood.MessageCount", Self::DEFAULT.count),
            delay: level_setting(ctx, "ChatFlood.MessageDelay", Self::DEFAULT.delay),
            mute: level_setting(ctx, "ChatFlood.MuteTime", Self::DEFAULT.mute),
        }
    }
}

impl ChatFlood {
    fn remaining(&self, now_micros: i64) -> Option<i64> {
        (self.muted_until_micros > now_micros)
            .then(|| (self.muted_until_micros - now_micros + 999_999) / 1_000_000)
    }

    fn admit(
        &mut self,
        rule: Rule,
        now_micros: i64,
        limits: Limits,
        exempt: impl FnOnce() -> bool,
    ) -> Option<i64> {
        if rule == Rule::Free {
            return None;
        }
        // Whisper checks the mute after UpdateSpeakTime, even during a mute.
        if rule != Rule::Whisper {
            if let Some(seconds) = self.remaining(now_micros) {
                return Some(seconds);
            }
        }
        if matches!(rule, Rule::Counted | Rule::Whisper) && !exempt() {
            if now_micros < self.fast_until_micros {
                if limits.count == 0 {
                    return self.remaining(now_micros);
                }
                self.fast_lines += 1;
                if self.fast_lines >= limits.count {
                    self.muted_until_micros = self
                        .muted_until_micros
                        .max(now_micros.saturating_add(i64::from(limits.mute) * 1_000_000));
                    self.fast_lines = 0;
                }
            } else {
                self.fast_lines = 0;
            }
            self.fast_until_micros = now_micros.saturating_add(i64::from(limits.delay) * 1_000_000);
        }
        if rule == Rule::Whisper {
            return self.remaining(now_micros);
        }
        None
    }
}

// MasterPlayer::UpdateSpeakTime samples time(nullptr). Keep the persisted
// microsecond fields compatible while aligning each sample to its second.
fn flood_clock(micros: i64) -> i64 {
    micros.div_euclid(1_000_000).saturating_mul(1_000_000)
}

pub(super) fn judge(
    ctx: &ReducerContext,
    mut connection: NativeWorldConnection,
    speaker: &crate::WorldEntity,
    message: &ClientOpcodeMessage,
) -> Option<i64> {
    let rule = rule(message);
    if rule == Rule::Free {
        return None;
    }
    let flood = connection.chat_flood.get_or_insert_with(ChatFlood::default);
    let now = flood_clock(crate::time::now(ctx).to_micros_since_unix_epoch());
    let seconds = flood.admit(rule, now, Limits::load(ctx), || {
        crate::auth::is_game_master(ctx, speaker.guid)
    });
    if rule == Rule::Whisper || (rule == Rule::Counted && seconds.is_none()) {
        // The limiter belongs to the TCP connection and survives Character logout.
        ctx.db
            .game_native_world_connection()
            .connection_id()
            .update(connection);
    }
    seconds
}

// vmangos secsToTimeString keeps the trailing space when seconds are omitted.
fn wait_time(seconds: i64) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    for (value, unit) in [
        (seconds / 86400, "Day"),
        (seconds / 3600 % 24, "Hour"),
        (seconds / 60 % 60, "Minute"),
        (seconds % 60, "Second"),
    ] {
        if value != 0 || (unit == "Second" && text.is_empty()) {
            let plural = if value > 1 { "s" } else { "" };
            let end = if unit == "Second" { '.' } else { ' ' };
            write!(text, "{value} {unit}{plural}{end}").unwrap();
        }
    }
    text
}

pub(super) fn wait_notice(seconds: i64) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_NOTIFICATION(Box::new(SMSG_NOTIFICATION {
        notification: format!(
            "You must wait {} before speaking again.",
            wait_time(seconds)
        ),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossing_a_second_boundary_resets_the_default_burst() {
        let mut flood = ChatFlood::default();
        let limits = Limits {
            count: 1,
            ..Limits::DEFAULT
        };
        for timestamp in [999_999, 1_000_000] {
            assert_eq!(
                flood.admit(Rule::Whisper, flood_clock(timestamp), limits, || false),
                None
            );
        }
        assert_eq!(
            flood.admit(Rule::Whisper, flood_clock(1_000_001), limits, || false),
            Some(10)
        );
    }

    #[test]
    fn mute_notices_use_reference_time_units() {
        assert_eq!(wait_time(1), "1 Second.");
        assert_eq!(wait_time(10), "10 Seconds.");
        assert_eq!(wait_time(120), "2 Minutes ");
        assert_eq!(wait_time(90061), "1 Day 1 Hour 1 Minute 1 Second.");
    }

    #[test]
    fn configured_flood_limits_can_disable_or_extend_the_burst() {
        let mut flood = ChatFlood::default();
        let limits = Limits {
            count: 1,
            delay: 3,
            mute: 70,
        };
        assert_eq!(flood.admit(Rule::Whisper, 0, limits, || false), None);
        assert_eq!(
            flood.admit(
                Rule::Whisper,
                1_000_000,
                Limits { count: 0, ..limits },
                || false
            ),
            None
        );
        assert_eq!(
            flood.admit(Rule::Whisper, 2_000_000, limits, || false),
            Some(70)
        );
        assert_eq!(
            flood.admit(
                Rule::Whisper,
                2_500_000,
                Limits { mute: 1, ..limits },
                || false
            ),
            Some(70)
        );
    }

    #[test]
    fn eleventh_fast_line_arms_ten_seconds_without_refusing_that_line() {
        let mut flood = ChatFlood::default();
        for i in 0..11 {
            assert_eq!(
                flood.admit(Rule::Counted, i * 10_000, Limits::DEFAULT, || false),
                None
            );
        }
        assert_eq!(
            flood.admit(Rule::Counted, 100_001, Limits::DEFAULT, || false),
            Some(10)
        );
        assert_eq!(
            flood.admit(Rule::RefusedWhileMuted, 10_099_999, Limits::DEFAULT, || {
                false
            }),
            Some(1)
        );
        assert_eq!(
            flood.admit(Rule::Counted, 10_100_000, Limits::DEFAULT, || false),
            None
        );
    }

    #[test]
    fn a_whisper_checks_the_mute_after_counting_even_during_a_mute() {
        let mut flood = ChatFlood::default();
        for i in 0..10 {
            assert_eq!(
                flood.admit(Rule::Whisper, i * 100_000, Limits::DEFAULT, || false),
                None
            );
        }
        assert_eq!(
            flood.admit(Rule::Whisper, 1_000_000, Limits::DEFAULT, || false),
            Some(10)
        );
        for i in 1..10 {
            assert!(flood
                .admit(
                    Rule::Whisper,
                    1_000_000 + i * 200_000,
                    Limits::DEFAULT,
                    || false
                )
                .is_some());
        }
        assert_eq!(
            flood.admit(Rule::Whisper, 3_000_000, Limits::DEFAULT, || false),
            Some(10)
        );
        assert_eq!(
            flood.admit(Rule::Counted, 11_000_000, Limits::DEFAULT, || false),
            Some(2)
        );
    }

    #[test]
    fn exempt_lines_pass_a_mute_without_extending_it() {
        let mut flood = ChatFlood {
            muted_until_micros: 20_000_000,
            ..Default::default()
        };
        assert_eq!(
            flood.admit(Rule::Free, 15_000_000, Limits::DEFAULT, || false),
            None
        );
        assert_eq!(
            flood.admit(Rule::Counted, 15_000_000, Limits::DEFAULT, || false),
            Some(5)
        );
        assert_eq!(
            flood.admit(Rule::Counted, 20_000_000, Limits::DEFAULT, || false),
            None
        );
    }

    #[test]
    fn a_full_second_between_lines_resets_the_burst() {
        let mut flood = ChatFlood::default();
        for i in 0..30 {
            assert_eq!(
                flood.admit(Rule::Counted, i * 1_000_000, Limits::DEFAULT, || false),
                None
            );
        }
    }

    #[test]
    fn gm_lines_do_not_arm_a_mute() {
        let mut flood = ChatFlood::default();
        for i in 0..30 {
            assert_eq!(
                flood.admit(Rule::Counted, i * 10_000, Limits::DEFAULT, || true),
                None
            );
        }
    }
}
