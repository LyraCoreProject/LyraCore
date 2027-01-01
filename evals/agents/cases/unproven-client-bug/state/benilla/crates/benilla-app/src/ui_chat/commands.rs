//! The slash-command table: every `/command` the client answers, keyed by the aliases the
//! player's own strings define, read off the UI VM's globals the way `ChatEdit_ParseText` walks
//! them (`ChatFrame.lua:2164-2200`): `SLASH_<INDEX><n>` for the actions, `EMOTE<i>_CMD<j>` →
//! `EMOTE<i>_TOKEN` for the emotes. An action wins over an emote alias of the same name, as the
//! reference tries `SlashCmdList` first; benilla's dev instruments, literals, go in after both.
//! benilla's player commands (`/reload`, `/errors`) are its layer's `SlashCmdList` rows, which a
//! line this table does not know reaches through the drain's unknown-command arm.

use std::collections::HashMap;

use bevy::prelude::*;

/// A command benilla implements, named by its `SlashCmdList` index, the `SLASH_<INDEX><n>` prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlashIndex {
    Reply,
    Join,
    Leave,
    ListChannel,
    ChatAfk,
    ChatDnd,
    Random,
    Played,
    Help,
    Logout,
    Quit,
    Invite,
    Uninvite,
    Promote,
    Duel,
    DuelCancel,
    Pvp,
    Who,
    Friends,
    RemoveFriend,
    Ignore,
    Unignore,
    Trade,
    Inspect,
    Script,
    LootFfa,
    LootRoundRobin,
    LootMaster,
    Target,
    Assist,
    Follow,
    /// `/cast <name>`: the reference's handler calls `CastSpellByName(msg)` (`ChatFrame.lua:1120`).
    Cast,
    /// `/macro`, `/m`: the reference's `ShowMacroFrame()`.
    MacroUi,
    /// `/macrohelp`: the reference's five-line help text.
    MacroHelp,
    /// `/console <line>`: `ConsoleExec(msg)`, as the reference's handler (`ChatFrame.lua:671`).
    Console,
}

}

// …
impl SlashCommands {
    /// Resolve a typed command (no leading `/`, any case).
    pub(crate) fn lookup(&self, cmd: &str) -> Option<Command> {
        self.by_alias.get(&cmd.to_ascii_lowercase()).copied()
    }
    // …
}
