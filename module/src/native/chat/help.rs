//! Look up a topic before filtering its children, as ShowHelpForCommand does.
//! This metadata only affects help output. It grants no execution privileges.
mod commands;

use super::{abbreviation, command_parts, NO_COMMAND, NO_HELP};
use spacetimedb::{reducer, table, ReducerContext, Table};

struct Command(&'static str, u8, &'static str, &'static [Command]);

#[table(accessor = game_chat_command_help)]
pub struct CommandHelp {
    #[primary_key]
    pub path: String,
    pub security: u8,
    pub help: String,
    pub permissions: u32,
}

#[table(accessor = game_chat_help_access)]
#[derive(Default)]
pub struct HelpAccess {
    #[primary_key]
    pub account_id: u64,
    pub granted: u32,
    pub banned: u32,
}

crate::outside_table_catalog!(game_chat_command_help, game_chat_help_access);

fn path(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_owned()
    } else if name.is_empty() {
        parent.to_owned()
    } else {
        format!("{parent} {name}")
    }
}

/// The command and rbac_command_permissions rows for one named leaf.
#[reducer]
pub fn set_chat_command_help(
    ctx: &ReducerContext,
    path: String,
    security: u8,
    help: String,
    permissions: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let mut children = commands::ROOT;
    for word in path.split(' ') {
        let entry = children
            .iter()
            .find(|cmd| !word.is_empty() && cmd.0 == word)
            .ok_or("unknown command")?;
        children = entry.3;
    }
    if !children.is_empty() && !children.iter().any(|cmd| cmd.0.is_empty()) {
        return Err("command requires a subcommand".into());
    }
    if security > 7 || help.contains('\0') {
        return Err("invalid command security or help".into());
    }
    let rows = ctx.db.game_chat_command_help();
    rows.path().delete(&path);
    rows.insert(CommandHelp {
        path,
        security,
        help,
        permissions,
    });
    Ok(())
}

/// The two rbac_account_permissions masks for command listings.
#[reducer]
pub fn set_chat_help_access(
    ctx: &ReducerContext,
    account_id: u64,
    granted: u32,
    banned: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let rows = ctx.db.game_chat_help_access();
    rows.account_id().delete(account_id);
    if granted != 0 || banned != 0 {
        rows.insert(HelpAccess {
            account_id,
            granted,
            banned,
        });
    }
    Ok(())
}

pub(super) fn reply(ctx: &ReducerContext, guid: u64, topic: &str) -> String {
    let Some(account) = crate::helpers::character_account(ctx, guid) else {
        return NO_COMMAND.into();
    };
    let rank = crate::auth::gm_level(ctx, account);
    let access = ctx
        .db
        .game_chat_help_access()
        .account_id()
        .find(account)
        .unwrap_or_default();
    let overrides = ctx.db.game_chat_command_help();
    let configured = overrides.count() != 0;
    render(topic, rank, &access, |key| {
        if configured {
            overrides.path().find(key)
        } else {
            None
        }
    })
}

fn render(
    mut topic: &str,
    rank: u8,
    access: &HelpAccess,
    lookup: impl Fn(&String) -> Option<CommandHelp>,
) -> String {
    let mut children = commands::ROOT;
    let mut parent = String::new();
    let mut title = "";
    let mut text = String::new();
    if !topic.is_empty() {
        loop {
            let (name, args) = command_parts(topic);
            let Some(cmd) = children
                .iter()
                .find(|cmd| cmd.0.is_empty() || abbreviation(name, cmd.0, 1))
            else {
                if parent.is_empty() {
                    return NO_COMMAND.into();
                }
                break;
            };
            if !cmd.0.is_empty() {
                title = cmd.0;
                parent = path(&parent, title);
                children = cmd.3;
            }
            text = if cmd.3.is_empty() {
                lookup(&parent).map_or_else(|| cmd.2.to_owned(), |row| row.help)
            } else {
                cmd.2.to_owned()
            };
            if cmd.3.is_empty() {
                break;
            }
            topic = args;
        }
    }

    let mut list = String::new();
    for Command(name, level, _, sub) in children {
        let row = if sub.is_empty() {
            lookup(&path(&parent, name))
        } else {
            None
        };
        let security = row.as_ref().map_or(*level, |row| row.security);
        let mask = row.map_or(0, |row| row.permissions);
        let visible = if rank >= security {
            access.banned & mask == 0
        } else {
            access.granted & mask != 0
        };
        if visible {
            list.push_str("\n    ");
            list.push_str(name);
            if !sub.is_empty() {
                list.push_str(" ...");
            }
        }
    }
    if !list.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        if parent.is_empty() {
            text.push_str("Commands available to you:");
        } else {
            text.push_str(&format!("Command {title} have subcommands:"));
        }
        text.push_str(&list);
    } else if text.is_empty() && !parent.is_empty() {
        text.push_str(NO_HELP);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_resolves_staff_topics_before_filtering_the_listing() {
        let stock = |topic| render(topic, 0, &HelpAccess::default(), |_| None);
        assert_eq!(stock("ticket close"), NO_HELP);
        assert_eq!(stock("ticket"), NO_HELP);
        assert_eq!(stock("ahbot reload"), "Reload table and config");
        assert_eq!(
            stock("a"),
            "Command account have subcommands:\n    cleardata\n    lock\n    password\n    "
        );
        assert_eq!(stock("g"), "Command gm have subcommands:\n    ingame");
        assert_eq!(stock("badcommand"), NO_COMMAND);
        for topic in ["a cl", "sa", "dis", "gm i", "m xp", "s mo", "ser in", "wr"] {
            assert_eq!(stock(topic), NO_HELP);
        }
        assert_eq!(stock(""), "Commands available to you:\n    account ...\n    gm ...\n    server ...\n    commands\n    dismount\n    help\n    save\n    start\n    unstuck\n    wr");
    }

    #[test]
    fn command_overrides_and_account_masks_only_filter_listings() {
        let row = |path: &String| {
            (path == "ticket close").then(|| CommandHelp {
                path: path.clone(),
                security: 3,
                help: "Close a ticket".into(),
                permissions: 4,
            })
        };
        let granted = HelpAccess {
            granted: 4,
            ..Default::default()
        };
        let banned = HelpAccess {
            banned: 4,
            ..Default::default()
        };
        assert_eq!(
            render("ticket", 0, &granted, row),
            "Command ticket have subcommands:\n    close"
        );
        assert!(!render("ticket", 3, &banned, row)
            .lines()
            .any(|line| line == "    close"));
        assert_eq!(render("ticket close", 3, &banned, row), "Close a ticket");
    }
}
