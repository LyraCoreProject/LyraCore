//! What a submitted slash line means: [`parse_line`] resolves it through the boot-built command
//! table ([`super::super::commands`], the shipped `GlobalStrings.lua` aliases) into a
//! [`ParsedChat`] for [`super`] to execute. A typed line reaches it only through the dev
//! instruments' `SlashCmdList` rows (dev builds), once the stock `ChatEdit_ParseText` finds no
//! built-in; a probe's line reaches it directly.

use crate::ui_chat::commands::{Command, DevCmd, SlashCommands, SlashIndex};

/// What a trimmed slash line resolves to.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::ui_chat) enum ParsedChat {
    /// `/r [text]`: reply to the last tell.
    Reply { text: String },
    /// `/join <name> [password]`.
    Join { name: String, password: String },
    /// `/leave <name>`.
    Leave { name: String },
    /// `/chatlist <name>`: the channel's member roster.
    ChatList { name: String },
    /// An `EmotesText` command (`/wave` is 101), sent as `CMSG_TEXT_EMOTE` at the selection.
    TextEmote { text_id: u32, arg: Option<String> },
    // …
    /// A slash line matching neither a command nor an `EmotesText` name.
    Unknown,
}

/// Parse a trimmed slash line through the boot-built command table; a line with no slash is
/// [`ParsedChat::Unknown`]. The split is `ChatEdit_ParseText`'s (`ChatFrame.lua:2099-2105`): the
/// command is the first word and the argument the rest, so `/wave Bob` is `/wave` with an argument.
pub(in crate::ui_chat) fn parse_line(table: &SlashCommands, line: &str) -> ParsedChat {
    let Some(rest) = line.strip_prefix('/') else {
        return ParsedChat::Unknown;
    };
    let rest = rest.trim();
    let (cmd, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let args = args.trim();
    match table.lookup(cmd) {
        Some(Command::Slash(index)) => slash_command(index, args),
        // The alias table did the `DoEmote(token)` resolve at boot: `/lol` arrives as LAUGH's id.
        Some(Command::Emote { text_id }) => ParsedChat::TextEmote {
            text_id,
            arg: (!args.is_empty()).then(|| args.to_string()),
        },
        Some(Command::Dev(dev)) => dev_command(dev, args),
        // `HELP_TEXT_SIMPLE`'s case, after the drain offers the line to `SlashCmdList`.
        None => ParsedChat::Unknown,
    }
}
