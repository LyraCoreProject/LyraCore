use super::*;

pub(super) fn translated(ctx: &ReducerContext, locale: u8, id: u32, english: &str) -> String {
    let mut text = english.to_owned();
    crate::native::locale::apply(
        ctx,
        locale,
        lyracore_shared::constants::localized_text::SYSTEM,
        id,
        &mut text,
    );
    text
}

fn time_string(seconds: u64) -> String {
    let mut text = String::new();
    for (n, unit) in [
        (seconds / 86400, "Day"),
        (seconds / 3600 % 24, "Hour"),
        (seconds / 60 % 60, "Minute"),
        (seconds % 60, "Second"),
    ] {
        if n == 0 && !(seconds == 0 && unit == "Second") {
            continue;
        }
        text.push_str(&format!(
            "{n} {unit}{}{}",
            if n > 1 { "s" } else { "" },
            if unit == "Second" { "." } else { " " }
        ));
    }
    text
}

pub(super) fn server(ctx: &ReducerContext, guid: u64) -> String {
    let (online, queued, max_online, max_queued, uptime) =
        crate::native::admission::statistics(ctx);
    let locale = crate::native::locale::viewer(ctx, guid);
    let time =
        translated(ctx, locale, 13, "Server uptime: %s").replacen("%s", &time_string(uptime), 1);
    let revision = option_env!("LYRACORE_REVISION").unwrap_or(env!("CARGO_PKG_VERSION"));
    format!("Core revision: LyraCore {revision}\nPlayers online: {online} ({queued} queued). Max online: {max_online} ({max_queued} queued).\n{time}")
}

pub(super) fn staff(ctx: &ReducerContext, guid: u64) -> String {
    let Some(viewer) = crate::native::world_session(ctx, guid) else {
        return String::new();
    };
    let level = crate::auth::gm_level(ctx, viewer.account_id);
    let limit = crate::realm_chat::level_setting(ctx, "GM.InGMList.Level", 6).min(255) as u8;
    let mut names = Vec::new();
    for player in ctx.db.game_native_player().iter() {
        let security = crate::auth::gm_level(ctx, player.account_id);
        if security == 0
            || security > limit
            || !crate::native::social::Listing::for_character(
                ctx,
                player.character_guid,
                security,
                limit,
            )
            .listed_for(level)
        {
            continue;
        }
        let Some(character) = crate::helpers::character_by_guid(ctx, player.character_guid) else {
            continue;
        };
        let name = character.name;
        let accepts = if accepts_whispers(ctx, player.character_guid) {
            translated(ctx, viewer.locale, 63, "Accepts whispers")
        } else {
            translated(ctx, viewer.locale, 64, "Doesn't accept whispers")
        };
        names.push(format!(
            "|cffffffff|Hplayer:{name}|h[{name}]|h|r - {accepts}"
        ));
    }
    if names.is_empty() {
        return translated(
            ctx,
            viewer.locale,
            17,
            "There are no GMs currently logged in on this server.",
        );
    }
    names.sort_unstable();
    let header = translated(
        ctx,
        viewer.locale,
        16,
        "There are the following active GMs on this server:",
    );
    format!("{header}\n{}", names.join("\n"))
}

#[test]
fn gm_and_server_commands_keep_their_shortest_unambiguous_prefixes() {
    assert_eq!(player_command("gm ingame"), Some(PlayerCommand::GmInGame));
    assert_eq!(player_command("g i"), Some(PlayerCommand::GmInGame));
    assert_eq!(
        player_command("server info"),
        Some(PlayerCommand::ServerInfo)
    );
    assert_eq!(player_command("s in"), Some(PlayerCommand::ServerInfo));
    assert_eq!(player_command("s i"), None);
    assert_eq!(time_string(0), "0 Second.");
    assert_eq!(time_string(90062), "1 Day 1 Hour 1 Minute 2 Seconds.");
    assert_eq!(time_string(120), "2 Minutes ");
}
