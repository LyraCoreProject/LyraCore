/// vmangos `ChannelInvite.MinLevel`: an invite from a lower level is ignored.
pub const INVITE_MIN_LEVEL: u32 = 10;

pub mod notice {
    pub const JOINED: u8 = 0x00;
    pub const LEFT: u8 = 0x01;
    pub const YOU_JOINED: u8 = 0x02;
    pub const YOU_LEFT: u8 = 0x03;
    pub const WRONG_PASSWORD: u8 = 0x04;
    pub const NOT_MEMBER: u8 = 0x05;
    pub const NOT_MODERATOR: u8 = 0x06;
    pub const PASSWORD_CHANGED: u8 = 0x07;
    pub const OWNER_CHANGED: u8 = 0x08;
    pub const PLAYER_NOT_FOUND: u8 = 0x09;
    pub const NOT_OWNER: u8 = 0x0A;
    pub const CHANNEL_OWNER: u8 = 0x0B;
    pub const MODE_CHANGE: u8 = 0x0C;
    pub const ANNOUNCEMENTS_ON: u8 = 0x0D;
    pub const ANNOUNCEMENTS_OFF: u8 = 0x0E;
    pub const MODERATION_ON: u8 = 0x0F;
    pub const MODERATION_OFF: u8 = 0x10;
    pub const MUTED: u8 = 0x11;
    pub const PLAYER_KICKED: u8 = 0x12;
    pub const BANNED: u8 = 0x13;
    pub const PLAYER_BANNED: u8 = 0x14;
    pub const PLAYER_UNBANNED: u8 = 0x15;
    pub const PLAYER_NOT_BANNED: u8 = 0x16;
    pub const PLAYER_ALREADY_MEMBER: u8 = 0x17;
    pub const INVITE: u8 = 0x18;
    pub const INVITE_WRONG_FACTION: u8 = 0x19;
    pub const WRONG_FACTION: u8 = 0x1A;
    pub const INVALID_NAME: u8 = 0x1B;
    pub const NOT_MODERATED: u8 = 0x1C;
    pub const PLAYER_INVITED: u8 = 0x1D;
    pub const PLAYER_INVITE_BANNED: u8 = 0x1E;
    pub const THROTTLED: u8 = 0x1F;
}

// gtker names 0x04 MODERATOR; vanilla uses 0x04 for VOICED.
pub mod member_flag {
    pub const OWNER: u8 = 0x01;
    pub const MODERATOR: u8 = 0x02;
    pub const VOICED: u8 = 0x04;
    pub const MUTED: u8 = 0x08;
}

pub mod channel_flag {
    pub const CUSTOM: u8 = 0x01;
    pub const TRADE: u8 = 0x04;
    pub const NOT_LFG: u8 = 0x08;
    pub const GENERAL: u8 = 0x10;
    pub const CITY: u8 = 0x20;
    pub const LFG: u8 = 0x40;
}

pub mod channel_op {
    pub const JOIN: u8 = 0;
    pub const LEAVE: u8 = 1;
    pub const PASSWORD: u8 = 2;
    pub const SET_OWNER: u8 = 3;
    pub const MODERATOR: u8 = 4;
    pub const UNMODERATOR: u8 = 5;
    pub const MUTE: u8 = 6;
    pub const UNMUTE: u8 = 7;
    pub const KICK: u8 = 8;
    pub const BAN: u8 = 9;
    pub const UNBAN: u8 = 10;
    pub const INVITE: u8 = 11;
    pub const ANNOUNCEMENTS: u8 = 12;
    pub const MODERATE: u8 = 13;
}

mod dbc_flag {
    pub const TRADE: u32 = 0x0_0008;
    pub const CITY_ONLY2: u32 = 0x0_0020;
    pub const LFG: u32 = 0x4_0000;
}

// Build 5875 carries no channel id on join; match the loaded ChatChannels patterns by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuiltinChannel {
    pub id: u32,
    pub dbc_flags: u32,
    // Pattern prefix before %s, or the complete unzoned name.
    pub prefix: &'static str,
    pub zoned: bool,
}

const WORLD_DEFENSE_ID: u32 = 23;
// The Honor Rank byte, 0 or 5 to 18; 15 is the rank the client shows as 11.
const WORLD_DEFENSE_MIN_RANK: u8 = 15;
pub const GUILD_RECRUITMENT_ID: u32 = 25;

const BUILTIN_CHANNELS: [BuiltinChannel; 6] = [
    BuiltinChannel {
        id: 1,
        dbc_flags: 0x3,
        prefix: "General - ",
        zoned: true,
    },
    BuiltinChannel {
        id: 2,
        dbc_flags: 0x3B,
        prefix: "Trade - ",
        zoned: true,
    },
    BuiltinChannel {
        id: 22,
        dbc_flags: 0x1_0003,
        prefix: "LocalDefense - ",
        zoned: true,
    },
    BuiltinChannel {
        id: WORLD_DEFENSE_ID,
        dbc_flags: 0x1_0004,
        prefix: "WorldDefense",
        zoned: false,
    },
    BuiltinChannel {
        id: 24,
        dbc_flags: 0x0,
        prefix: "LookingForGroup",
        zoned: false,
    },
    BuiltinChannel {
        id: GUILD_RECRUITMENT_ID,
        dbc_flags: 0x2_0032,
        prefix: "GuildRecruitment - ",
        zoned: true,
    },
];

impl BuiltinChannel {
    pub fn wire_flags(self) -> u8 {
        let mut flags = channel_flag::GENERAL;
        if self.dbc_flags & dbc_flag::TRADE != 0 {
            flags |= channel_flag::TRADE;
        }
        if self.dbc_flags & dbc_flag::CITY_ONLY2 != 0 {
            flags |= channel_flag::CITY;
        }
        if self.dbc_flags & dbc_flag::LFG != 0 {
            flags |= channel_flag::LFG;
        } else {
            flags |= channel_flag::NOT_LFG;
        }
        flags
    }

    /// vmangos `Channel::Say`: only Honor Rank 15 and above speaks in WorldDefense.
    pub fn players_may_speak(self, honor_rank: u8) -> bool {
        self.id != WORLD_DEFENSE_ID || honor_rank >= WORLD_DEFENSE_MIN_RANK
    }
}

pub fn classify(name: &str) -> Option<BuiltinChannel> {
    classify_localized(name, |_| None)
}

pub fn builtin_by_id(id: u32) -> Option<BuiltinChannel> {
    BUILTIN_CHANNELS
        .into_iter()
        .find(|channel| channel.id == id)
}

/// ChatChannels.dbc patterns are searched by channel before locale.
pub fn classify_localized(
    name: &str,
    patterns: impl Fn(u32) -> Option<String>,
) -> Option<BuiltinChannel> {
    BUILTIN_CHANNELS.into_iter().find(|builtin| {
        name.contains(builtin.prefix)
            || patterns(builtin.id).is_some_and(|labels| {
                labels.lines().any(|pattern| {
                    let label = pattern.replacen("%s", "", 1);
                    !label.is_empty() && name.contains(&label)
                })
            })
    })
}

const MAX_NAME_CHARS: usize = 128;
const MAX_PASSWORD_CHARS: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelName {
    pub key: String,
    pub display: String,
}

impl ChannelName {
    pub fn normalize(raw: &str) -> Self {
        let mut display = String::with_capacity(raw.len());
        let mut in_gap = false;
        for c in raw.chars().take(MAX_NAME_CHARS) {
            if matches!(c, ' ' | '\t' | '\u{7}' | '\n') {
                if !in_gap {
                    display.push(' ');
                }
                in_gap = true;
            } else {
                display.push(c);
                in_gap = false;
            }
        }
        Self {
            key: display.to_lowercase(),
            display,
        }
    }
}

pub fn channel_name(raw: &str) -> Result<ChannelName, ChannelRefusal> {
    let name = ChannelName::normalize(raw);
    match name.display.chars().next() {
        Some(first) if !first.is_ascii() || first.is_ascii_alphabetic() => Ok(name),
        _ => Err(ChannelRefusal::InvalidName),
    }
}

pub fn check_password(password: &str) -> Result<(), ChannelRefusal> {
    if password.chars().count() > MAX_PASSWORD_CHARS {
        Err(ChannelRefusal::WrongPassword)
    } else {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelRefusal {
    NotMember,
    WrongPassword,
    NotModerator,
    NotOwner,
    Muted,
    Banned,
    InvalidName,
    PlayerNotFound,
    PlayerNotBanned,
    PlayerAlreadyMember,
    InviteWrongFaction,
    PlayerInviteBanned,
    NotModerated,
}

impl ChannelRefusal {
    pub const ALL: [Self; 13] = [
        Self::NotMember,
        Self::WrongPassword,
        Self::NotModerator,
        Self::NotOwner,
        Self::Muted,
        Self::Banned,
        Self::InvalidName,
        Self::PlayerNotFound,
        Self::PlayerNotBanned,
        Self::PlayerAlreadyMember,
        Self::InviteWrongFaction,
        Self::PlayerInviteBanned,
        Self::NotModerated,
    ];

    pub fn as_tag(self) -> &'static str {
        match self {
            Self::NotMember => "chat:channel:not_member",
            Self::WrongPassword => "chat:channel:wrong_password",
            Self::NotModerator => "chat:channel:not_moderator",
            Self::NotOwner => "chat:channel:not_owner",
            Self::Muted => "chat:channel:muted",
            Self::Banned => "chat:channel:banned",
            Self::InvalidName => "chat:channel:invalid_name",
            Self::PlayerNotFound => "chat:channel:player_not_found",
            Self::PlayerNotBanned => "chat:channel:player_not_banned",
            Self::PlayerAlreadyMember => "chat:channel:player_already_member",
            Self::InviteWrongFaction => "chat:channel:invite_wrong_faction",
            Self::PlayerInviteBanned => "chat:channel:player_invite_banned",
            Self::NotModerated => "chat:channel:not_moderated",
        }
    }

    pub fn notice(self) -> u8 {
        match self {
            Self::NotMember => notice::NOT_MEMBER,
            Self::WrongPassword => notice::WRONG_PASSWORD,
            Self::NotModerator => notice::NOT_MODERATOR,
            Self::NotOwner => notice::NOT_OWNER,
            Self::Muted => notice::MUTED,
            Self::Banned => notice::BANNED,
            Self::InvalidName => notice::INVALID_NAME,
            Self::PlayerNotFound => notice::PLAYER_NOT_FOUND,
            Self::PlayerNotBanned => notice::PLAYER_NOT_BANNED,
            Self::PlayerAlreadyMember => notice::PLAYER_ALREADY_MEMBER,
            Self::InviteWrongFaction => notice::INVITE_WRONG_FACTION,
            Self::PlayerInviteBanned => notice::PLAYER_INVITE_BANNED,
            Self::NotModerated => notice::NOT_MODERATED,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_channel_classifies_with_its_wire_flags() {
        let rows = [
            ("General - Elwynn Forest", 1, 0x18),
            ("Trade - City", 2, 0x3C),
            ("LocalDefense - Durotar", 22, 0x18),
            ("WorldDefense", 23, 0x18),
            ("LookingForGroup", 24, 0x18),
            ("GuildRecruitment - City", 25, 0x38),
        ];
        for (name, id, wire_flags) in rows {
            let builtin = classify(name).unwrap_or_else(|| panic!("{name} is built-in"));
            assert_eq!(builtin.id, id, "{name}");
            assert_eq!(builtin.wire_flags(), wire_flags, "{name}");
        }
    }

    #[test]
    fn classification_matches_case_sensitive_substrings_in_table_order() {
        assert_eq!(classify("My General - x").unwrap().id, 1);
        assert_eq!(classify("WorldDefense - Ashenvale").unwrap().id, 23);
        assert_eq!(classify("LookingForGroups").unwrap().id, 24);
        assert_eq!(classify("Trade - General - x").unwrap().id, 1);
    }

    #[test]
    fn localized_patterns_keep_case_flags_and_channel_order() {
        let localized = |id| match id {
            2 => Some("\nHandel - %s\nCommerce - %s".to_string()),
            23 => Some("Défense".to_string()),
            _ => None,
        };
        let trade = classify_localized("My Commerce - Paris WorldDefense", localized).unwrap();
        assert_eq!(trade.id, 2);
        assert_eq!(
            trade.wire_flags(),
            classify("Trade - City").unwrap().wire_flags()
        );
        assert_eq!(classify_localized("commerce - Paris", localized), None);
        assert!(!classify_localized("Défense", localized)
            .unwrap()
            .players_may_speak(14));
    }

    #[test]
    fn world_defense_takes_speakers_from_honor_rank_15() {
        let world_defense = classify("WorldDefense").expect("WorldDefense is built-in");
        for (rank, speaks) in [(0, false), (14, false), (15, true), (18, true)] {
            assert_eq!(world_defense.players_may_speak(rank), speaks, "{rank}");
        }
        let trade = classify("Trade - City").expect("Trade is built-in");
        assert!(trade.players_may_speak(0));
    }

    #[test]
    fn near_misses_stay_custom() {
        for name in [
            "trade - city",
            "General",
            "Trade-City",
            "GENERAL - Westfall",
            "lookingforgroup",
            "LocalDefense",
            "Guild",
            "",
        ] {
            assert_eq!(classify(name), None, "{name:?}");
        }
    }

    #[test]
    fn a_name_keys_by_its_lowercase_spelling() {
        assert_eq!(
            channel_name("Trade - City"),
            Ok(ChannelName {
                key: "trade - city".to_string(),
                display: "Trade - City".to_string(),
            })
        );
    }

    #[test]
    fn invisible_runs_collapse_to_one_space() {
        assert_eq!(
            channel_name("Night\t\t Watch\u{7}\nCrew").map(|name| name.display),
            Ok("Night Watch Crew".to_string())
        );
    }

    #[test]
    fn a_name_is_capped_at_128_characters() {
        let long = "a".repeat(130);
        assert_eq!(
            channel_name(&long).map(|name| name.display.chars().count()),
            Ok(128)
        );
        let accented = "é".repeat(129);
        assert_eq!(
            ChannelName::normalize(&accented).display.chars().count(),
            128
        );
    }

    #[test]
    fn a_name_must_start_with_a_letter() {
        for name in ["1abc", " abc", "_abc", "-", ""] {
            assert_eq!(
                channel_name(name),
                Err(ChannelRefusal::InvalidName),
                "{name:?}"
            );
        }
        assert!(channel_name("Zed").is_ok());
        assert!(channel_name("Ärger").is_ok(), "non-ASCII passes");
    }

    #[test]
    fn a_password_over_128_characters_is_wrong() {
        assert_eq!(check_password(&"p".repeat(128)), Ok(()));
        assert_eq!(
            check_password(&"p".repeat(129)),
            Err(ChannelRefusal::WrongPassword)
        );
        assert_eq!(check_password(""), Ok(()));
    }

    #[test]
    fn each_refusal_renders_its_notice() {
        let expected = [
            (ChannelRefusal::NotMember, 0x05),
            (ChannelRefusal::WrongPassword, 0x04),
            (ChannelRefusal::NotModerator, 0x06),
            (ChannelRefusal::NotOwner, 0x0A),
            (ChannelRefusal::Muted, 0x11),
            (ChannelRefusal::Banned, 0x13),
            (ChannelRefusal::InvalidName, 0x1B),
            (ChannelRefusal::PlayerNotFound, 0x09),
            (ChannelRefusal::PlayerNotBanned, 0x16),
            (ChannelRefusal::PlayerAlreadyMember, 0x17),
            (ChannelRefusal::InviteWrongFaction, 0x19),
            (ChannelRefusal::PlayerInviteBanned, 0x1E),
            (ChannelRefusal::NotModerated, 0x1C),
        ];
        assert_eq!(expected.len(), ChannelRefusal::ALL.len());
        for (refusal, wire) in expected {
            assert_eq!(refusal.notice(), wire, "{refusal:?}");
        }
    }
}
