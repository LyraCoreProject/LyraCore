use lyracore_shared::constants::unit_flags::NOT_ATTACKABLE_1;
use spacetimedb::{log, reducer, table, ReducerContext, Table};

use crate::character::RUN_SPEED_BP_1X;
use crate::helpers::require_operator;
use crate::{
    game_account, game_character, game_race_info, game_world_entity, Character, WorldEntity,
};

const GM_FACTION: u32 = 35;
const GM_INVISIBILITY_VISUAL: u32 = 16380;

#[table(accessor = game_world_config, public)]
pub struct GmWorldConfig {
    #[primary_key]
    pub key: String,
    pub value: u32,
}

// A local session can lose its body during a world port. Keep the mode until
// logout so even a disconnect while loading uses the same Deserter rule.
#[table(accessor = game_gm_mode)]
pub struct GmMode {
    #[primary_key]
    pub character_guid: u64,
    #[default(0i64)]
    pub frozen_since_micros: i64,
}

crate::outside_table_catalog!(game_gm_mode);
crate::character_owned!(delete, fn sweep_delete_game_gm_mode(ctx, character_guid) {
    end_mode(ctx, character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_gm_mode());

pub(crate) fn end_mode(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_gm_mode().character_guid().delete(guid);
}

pub(crate) fn in_mode(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db.game_gm_mode().character_guid().find(guid).is_some()
        && crate::auth::is_game_master(ctx, guid)
}

// Player::SetGameMaster freezes non-spell mirror timers. Damage immunity
// alone is independent, even though the two commands share a display flag.
fn set_mode(ctx: &ReducerContext, guid: u64, enabled: bool) {
    let modes = ctx.db.game_gm_mode();
    let previous = modes.character_guid().find(guid);
    if enabled == previous.is_some() {
        return;
    }
    let now = crate::time::now(ctx);
    let since = if let Some(mode) = previous {
        modes.character_guid().delete(guid);
        Some(mode.frozen_since_micros)
    } else {
        modes.insert(GmMode {
            character_guid: guid,
            frozen_since_micros: now.to_micros_since_unix_epoch(),
        });
        None
    };
    crate::breath::mode_changed(ctx, guid, now, since);
}

fn set_mode_flag(flags: &mut u32, enabled: bool) {
    use lyracore_shared::constants::player_flags::GM;
    if enabled {
        *flags |= GM;
    } else {
        *flags &= !GM;
    }
}

const XPRATE_KEY: &str = "xprate";
const XPRATE_DEFAULT_BP: u32 = 10_000;

pub(crate) fn xprate_bp(ctx: &ReducerContext) -> u32 {
    ctx.db
        .game_world_config()
        .key()
        .find(XPRATE_KEY.to_string())
        .map(|r| r.value)
        .unwrap_or(XPRATE_DEFAULT_BP)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TeleSpot {
    Goldshire,
    Stormwind,
    Northshire,
    Coldridge,
    Kharanos,
    Ironforge,
    Shadowglen,
    Dolanaar,
    Darnassus,
    SentinelHill,
    WestfallCoast,
    ValleyOfTrials,
}

impl TeleSpot {
    fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "goldshire" => Some(Self::Goldshire),
            "stormwind" => Some(Self::Stormwind),
            "northshire" => Some(Self::Northshire),
            "coldridge" => Some(Self::Coldridge),
            "kharanos" => Some(Self::Kharanos),
            "ironforge" => Some(Self::Ironforge),
            "shadowglen" => Some(Self::Shadowglen),
            "dolanaar" => Some(Self::Dolanaar),
            "darnassus" => Some(Self::Darnassus),
            "sentinel_hill" | "sentinelhill" => Some(Self::SentinelHill),
            "westfall_coast" | "westfallcoast" => Some(Self::WestfallCoast),
            "valley" | "valleyoftrials" | "valley_of_trials" => Some(Self::ValleyOfTrials),
            _ => None,
        }
    }

    #[allow(clippy::excessive_precision)]
    pub(crate) fn coords(self) -> (u32, f32, f32, f32, f32) {
        match self {
            Self::Northshire => (0, -8949.95, -132.493, 83.5312, 0.0),
            Self::Goldshire => (0, -9339.4561, 171.4084, 61.5618, 0.0),
            Self::Stormwind => (0, -9115.0, 423.0, 96.0, 0.0),
            Self::Coldridge => (0, -6240.32, 331.033, 382.758, 0.0),
            Self::Kharanos => (0, -5680.0444, -518.9205, 396.2743, 0.0),
            Self::Ironforge => (0, -5049.4502, -809.6970, 495.1270, 0.0),
            Self::Shadowglen => (1, 10311.3, 831.463, 1326.41, 5.48033),
            Self::Dolanaar => (1, 9701.2549, 945.6204, 1291.3551, 0.0),
            Self::Darnassus => (1, 10054.2998, 2117.1201, 1329.63, 0.0),
            Self::SentinelHill => (0, -10650.0, 1180.0, 34.0, 0.0),
            Self::WestfallCoast => (0, -11390.0, 1590.0, 6.0, 0.0),
            Self::ValleyOfTrials => (1, -618.518, -4251.67, 38.718, 0.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum GmCommand {
    Speed(f32),
    Mode(bool),
    Visible(bool),
    God(Option<bool>),
    XpRate(u32),
    Level(u32),
    Money(u32),
    Heal,
    Kill,
    Gps,
    Tele(TeleSpot),
    AddItem(u32, u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GmCommandClass {
    AlphaTestTool,
    FullGm,
}

impl GmCommand {
    fn class(self) -> GmCommandClass {
        match self {
            Self::Speed(_) | Self::Tele(_) => GmCommandClass::AlphaTestTool,
            _ => GmCommandClass::FullGm,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GmAuthority {
    None,
    AlphaTestTools,
    FullGm,
}

fn gm_authority(gm_level: u8, alpha_test_tools: bool) -> GmAuthority {
    if gm_level != 0 {
        GmAuthority::FullGm
    } else if alpha_test_tools {
        GmAuthority::AlphaTestTools
    } else {
        GmAuthority::None
    }
}

fn command_is_authorized(authority: GmAuthority, command: GmCommand) -> bool {
    match (authority, command.class()) {
        (GmAuthority::FullGm, _) | (GmAuthority::AlphaTestTools, GmCommandClass::AlphaTestTool) => {
            true
        }
        (GmAuthority::None | GmAuthority::AlphaTestTools, GmCommandClass::FullGm)
        | (GmAuthority::None, GmCommandClass::AlphaTestTool) => false,
    }
}

fn authority_accepts_command_name(authority: GmAuthority, text: &str) -> bool {
    match authority {
        GmAuthority::None => false,
        GmAuthority::AlphaTestTools => {
            matches!(text.split_whitespace().next(), Some(".speed" | ".tele"))
        }
        GmAuthority::FullGm => true,
    }
}

pub(crate) fn parse_gm_command(text: &str) -> Result<GmCommand, String> {
    let body = text
        .strip_prefix('.')
        .ok_or_else(|| "not a command".to_string())?;
    let mut parts = body.split_whitespace();
    let cmd = parts.next().ok_or_else(|| "empty command".to_string())?;
    let rest: Vec<&str> = parts.collect();
    match cmd {
        "speed" => {
            let arg = rest
                .first()
                .ok_or_else(|| "usage: .speed <mult>".to_string())?;
            let mult: f32 = arg
                .parse()
                .ok()
                .filter(|v: &f32| v.is_finite())
                .ok_or_else(|| format!("bad speed value: {arg}"))?;
            Ok(GmCommand::Speed(mult.clamp(0.5, 10.0)))
        }
        "gm" => match rest.as_slice() {
            [arg] if arg.eq_ignore_ascii_case("on") => Ok(GmCommand::Mode(true)),
            [arg] if arg.eq_ignore_ascii_case("off") => Ok(GmCommand::Mode(false)),
            ["visible", arg] if arg.eq_ignore_ascii_case("on") => Ok(GmCommand::Visible(true)),
            ["visible", arg] if arg.eq_ignore_ascii_case("off") => Ok(GmCommand::Visible(false)),
            _ => Err("usage: .gm [visible] on|off".into()),
        },
        "god" => match rest.first().map(|s| s.to_ascii_lowercase()) {
            None => Ok(GmCommand::God(None)),
            Some(s) if s == "on" => Ok(GmCommand::God(Some(true))),
            Some(s) if s == "off" => Ok(GmCommand::God(Some(false))),
            Some(other) => Err(format!("usage: .god [on|off], got '{other}'")),
        },
        "xprate" => {
            let arg = rest
                .first()
                .ok_or_else(|| "usage: .xprate <mult>".to_string())?;
            let mult: u32 = arg
                .parse()
                .map_err(|_| format!("bad xprate value: {arg}"))?;
            Ok(GmCommand::XpRate(mult.clamp(1, 20)))
        }
        "level" => {
            let arg = rest
                .first()
                .ok_or_else(|| "usage: .level <n>".to_string())?;
            let n: u32 = arg.parse().map_err(|_| format!("bad level value: {arg}"))?;
            Ok(GmCommand::Level(n.clamp(1, 60)))
        }
        "money" => {
            let arg = rest
                .first()
                .ok_or_else(|| "usage: .money <copper>".to_string())?;
            let copper: u32 = arg.parse().map_err(|_| format!("bad money value: {arg}"))?;
            Ok(GmCommand::Money(copper))
        }
        "heal" => Ok(GmCommand::Heal),
        "gps" | "pos" | "where" => Ok(GmCommand::Gps),
        "additem" => {
            let entry: u32 = rest
                .first()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| "usage: .additem <item_entry> [count]".to_string())?;
            let count: u32 = rest
                .get(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(1)
                .clamp(1, 20);
            Ok(GmCommand::AddItem(entry, count))
        }
        "kill" => Ok(GmCommand::Kill),
        "tele" => {
            let arg = rest
                .first()
                .ok_or_else(|| "usage: .tele <name>".to_string())?;
            let spot = TeleSpot::parse(arg).ok_or_else(|| format!("unknown location: {arg}"))?;
            Ok(GmCommand::Tele(spot))
        }
        other => Err(format!("unknown command: .{other}")),
    }
}

#[reducer]
pub fn set_gm_level(ctx: &ReducerContext, character_name: String, level: u8) -> Result<(), String> {
    require_operator(ctx)?;
    let character = crate::helpers::character_by_name(ctx, &character_name)
        .ok_or_else(|| format!("no player named {character_name}"))?;
    let accounts = ctx.db.game_account();
    let mut account = accounts
        .id()
        .find(character.account_id)
        .ok_or_else(|| format!("{character_name} has no Account"))?;
    let account_id = account.id;
    let keep_speed = account.alpha_test_tools;
    account.gm_level = level;
    accounts.id().update(account);
    for character in ctx.db.game_character().by_account().filter(account_id) {
        let guid = character.guid;
        let online = character.online;
        if level == 0 {
            revoke_character_state(ctx, character, keep_speed);
        }
        if online {
            crate::aoi::refresh_entity(ctx, guid);
            crate::aoi::refresh_detection(ctx, guid);
        }
    }
    log::info!("set_gm_level: {character_name} (Account {account_id}) -> GM level {level}");
    Ok(())
}

fn revoke_character_state(ctx: &ReducerContext, mut character: Character, keep_speed: bool) {
    let guid = character.guid;
    set_mode(ctx, guid, false);
    crate::native::chat::forget_whispers(ctx, guid);
    if character.gm_level != 0
        || character.pending_godmode
        || (!keep_speed && character.pending_run_speed_mult_bp != RUN_SPEED_BP_1X)
    {
        character.gm_level = 0;
        character.pending_godmode = false;
        revoke_speed(&mut character.pending_run_speed_mult_bp, keep_speed);
        ctx.db.game_character().guid().update(character);
    }
    if let Some(mut entity) = ctx.db.game_world_entity().guid().find(guid) {
        let previous = entity.clone();
        clear_staff_flags(&mut entity, keep_speed);
        if entity.faction_template == GM_FACTION {
            set_staff_faction(ctx, &mut entity, false);
        }
        if previous.godmode {
            update_area_pvp(ctx, &mut entity);
        }
        if entity != previous {
            entity.update(ctx);
        }
    }
    remove_invisibility_visual(ctx, guid);
}

fn revoke_speed(multiplier: &mut u32, keep_speed: bool) {
    if !keep_speed {
        *multiplier = RUN_SPEED_BP_1X;
    }
}

fn clear_staff_flags(entity: &mut WorldEntity, keep_speed: bool) {
    set_mode_flag(&mut entity.player_flags, false);
    entity.godmode = false;
    entity.gm_invisible = false;
    entity.gm_chat = false;
    entity.unit_flags &= !NOT_ATTACKABLE_1;
    revoke_speed(&mut entity.run_speed_mult_bp, keep_speed);
}

fn update_area_pvp(ctx: &ReducerContext, entity: &mut WorldEntity) {
    let at = crate::world::position(ctx, entity);
    let area = crate::terrain::area_at_height(ctx, entity.map_id, at.x, at.y, at.z);
    crate::pvp::update_area(ctx, entity, area.as_ref());
}

fn set_staff_faction(ctx: &ReducerContext, character: &mut WorldEntity, enabled: bool) {
    character.faction_template = if enabled {
        GM_FACTION
    } else {
        let race = character.race();
        crate::world::character_faction(race, ctx.db.game_race_info().race().find(race).as_ref())
    };
    for mut unit in ctx
        .db
        .game_world_entity()
        .by_owner_guid()
        .filter(character.guid)
        .filter(|u| !u.is_player())
    {
        unit.faction_template = character.faction_template;
        unit.update(ctx);
    }
}

fn remove_invisibility_visual(ctx: &ReducerContext, guid: u64) {
    let visual = crate::spell::auras_on(ctx, guid)
        .filter(|a| a.spell_id == GM_INVISIBILITY_VISUAL)
        .collect();
    crate::spell::shed_auras(ctx, visual);
}

pub(crate) fn apply_gm_command(
    ctx: &ReducerContext,
    caller: crate::WorldEntity,
    text: String,
) -> Result<(), String> {
    let entities = ctx.db.game_world_entity();
    let mut caller = caller;
    let authority = ctx
        .db
        .game_character()
        .guid()
        .find(caller.guid)
        .and_then(|c| ctx.db.game_account().id().find(c.account_id))
        .map_or(GmAuthority::None, |account| {
            gm_authority(account.gm_level, account.alpha_test_tools)
        });
    if !authority_accepts_command_name(authority, &text) {
        return Err("permission denied".to_string());
    }
    let cmd = parse_gm_command(&text)?;
    if !command_is_authorized(authority, cmd) {
        return Err("permission denied".to_string());
    }
    log::info!(
        "gm_command: guid {} ({authority:?}) -> {cmd:?}",
        caller.guid
    );
    match cmd {
        GmCommand::Speed(mult) => {
            caller.run_speed_mult_bp = (mult * 10_000.0).round() as u32;
            caller.update(ctx);
        }
        GmCommand::Mode(enabled) => {
            set_mode(ctx, caller.guid, enabled);
            set_mode_flag(&mut caller.player_flags, enabled || caller.godmode);
            let guid = caller.guid;
            caller.update(ctx);
            crate::aoi::refresh_detection(ctx, guid);
        }
        GmCommand::Visible(visible) => {
            let guid = caller.guid;
            caller.gm_invisible = !visible;
            caller.update(ctx);
            crate::aoi::refresh_entity(ctx, guid);
        }
        GmCommand::God(explicit) => {
            caller.godmode = explicit.unwrap_or(!caller.godmode);
            set_mode_flag(
                &mut caller.player_flags,
                caller.godmode || in_mode(ctx, caller.guid),
            );
            // vmangos `Player::SetGameMaster` ends FFA PvP, and its end runs `UpdateArea` again.
            update_area_pvp(ctx, &mut caller);
            caller.update(ctx);
        }
        GmCommand::XpRate(mult) => {
            let cfg = ctx.db.game_world_config();
            let bp = mult * 10_000;
            cfg.key().delete(XPRATE_KEY.to_string());
            cfg.insert(GmWorldConfig {
                key: XPRATE_KEY.to_string(),
                value: bp,
            });
        }
        GmCommand::Level(level) => {
            crate::stats::set_character_level(ctx, caller.guid, level)?;
        }
        GmCommand::Money(copper) => {
            let guid = caller.guid;
            caller.money = copper;
            caller.update(ctx);
            let chars = ctx.db.game_character();
            if let Some(mut c) = chars.guid().find(guid) {
                c.money = copper;
                chars.guid().update(c);
            }
        }
        GmCommand::Heal => {
            caller.health = caller.max_health;
            caller.set_each_pool(|pool| pool.max);
            caller.update(ctx);
        }
        GmCommand::Gps => {
            let at = crate::world::position(ctx, &caller);
            return Err(format!(
                "Position: map {} | x {:.2} y {:.2} z {:.2} | o {:.3}",
                caller.map_id, at.x, at.y, at.z, at.orientation
            ));
        }
        GmCommand::AddItem(entry, count) => {
            crate::items::grant_item(ctx, caller.guid, entry, count)?;
        }
        GmCommand::Kill => {
            let target_guid = caller.target_guid;
            if target_guid == 0 {
                return Err("no target selected".to_string());
            }
            let target = entities
                .guid()
                .find(target_guid)
                .ok_or_else(|| "target not found".to_string())?;
            if target.is_player() {
                return Err("cannot kill a player".to_string());
            }
            if !crate::combat::kill_creature(ctx, target_guid, Some(caller.guid)) {
                return Err("target is not a valid kill (already dead / invalid)".to_string());
            }
        }
        GmCommand::Tele(spot) => {
            let (map_id, x, y, z, o) = spot.coords();
            crate::world::teleport(ctx, caller.guid, map_id, 0, [x, y, z, o])
                .map_err(|refusal| refusal.to_string())?;
        }
    }
    Ok(())
}

// vmangos Special spell scripts affect the active player only. These are
// play modes, never an account privilege grant.
pub(crate) fn staff_spell(ctx: &ReducerContext, guid: u64, id: u32) {
    let units = ctx.db.game_world_entity();
    let Some(mut player) = units.guid().find(guid).filter(|u| u.is_player()) else {
        return;
    };
    if crate::auth::gm_level(ctx, player.account_id) == 0 {
        return;
    }
    let message = match id {
        456 | 2765 => {
            player.gm_chat = id == 2765;
            if player.gm_chat {
                "GM chat is on."
            } else {
                "GM chat is off."
            }
        }
        20114 | 24675 => {
            player.unit_flags &= !NOT_ATTACKABLE_1;
            "Beastmaster is off."
        }
        20115 | 24676 => {
            player.unit_flags |= NOT_ATTACKABLE_1;
            "Beastmaster is on."
        }
        6147 => {
            player.gm_invisible = false;
            "You are visible."
        }
        1509 | 18139 | 2763 => {
            let on = id != 1509;
            player.godmode = on;
            set_mode_flag(&mut player.player_flags, on || in_mode(ctx, guid));
            set_staff_faction(ctx, &mut player, on);
            update_area_pvp(ctx, &mut player);
            if id == 2763 {
                player.gm_invisible = true;
                crate::native::chat::forget_whispers(ctx, guid);
                "You are invisible."
            } else if on {
                "GM mode is on."
            } else {
                "GM mode is off."
            }
        }
        _ => return,
    };
    let player = player.update(ctx);
    if matches!(id, 18139 | 2763) {
        crate::combat::stop_combat_with_pets(ctx, guid);
    }
    match id {
        2763 => crate::spell::cast::resolve::apply_script_auras(
            ctx,
            GM_INVISIBILITY_VISUAL,
            guid,
            &player,
            true,
        ),
        6147 => remove_invisibility_visual(ctx, guid),
        _ => {}
    }
    if matches!(id, 2763 | 6147) {
        crate::aoi::refresh_entity(ctx, guid);
    }
    let _ = crate::chat::emit_system_message(ctx, guid, message.into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revocation_clears_staff_flags_and_preserves_authorized_speed() {
        use lyracore_shared::constants::{player_flags, unit_flags};

        for (keep_speed, expected_speed) in [(true, 30_000), (false, RUN_SPEED_BP_1X)] {
            let mut character = WorldEntity::blank(1, 0, 0, [0.0; 4]);
            character.player_flags = player_flags::GM | player_flags::RESTING;
            character.unit_flags = unit_flags::PLAYER_CONTROLLED | NOT_ATTACKABLE_1;
            character.godmode = true;
            character.gm_invisible = true;
            character.gm_chat = true;
            character.run_speed_mult_bp = 30_000;

            clear_staff_flags(&mut character, keep_speed);

            assert!(!character.godmode);
            assert!(!character.gm_invisible);
            assert!(!character.gm_chat);
            assert_eq!(character.player_flags, player_flags::RESTING);
            assert_eq!(character.unit_flags, unit_flags::PLAYER_CONTROLLED);
            assert_eq!(character.run_speed_mult_bp, expected_speed);
        }
    }

    #[test]
    fn alpha_test_tools_authorize_speed_and_tele_only() {
        let authority = gm_authority(0, true);
        assert!(authority_accepts_command_name(authority, ".speed 3"));
        assert!(authority_accepts_command_name(authority, ".tele goldshire"));
        assert!(!authority_accepts_command_name(authority, ".unknown"));
        assert!(command_is_authorized(authority, GmCommand::Speed(3.0)));
        assert!(command_is_authorized(
            authority,
            GmCommand::Tele(TeleSpot::Goldshire)
        ));
        for command in [
            GmCommand::God(None),
            GmCommand::XpRate(2),
            GmCommand::Level(10),
            GmCommand::Money(1),
            GmCommand::Heal,
            GmCommand::Kill,
            GmCommand::Gps,
            GmCommand::AddItem(1, 1),
        ] {
            assert!(
                !command_is_authorized(authority, command),
                "Alpha Test Tools unexpectedly authorized {command:?}"
            );
        }
    }

    #[test]
    fn a_full_gm_keeps_every_command() {
        let authority = gm_authority(1, false);
        assert!(authority_accepts_command_name(authority, ".unknown"));
        for command in [
            GmCommand::Speed(3.0),
            GmCommand::God(None),
            GmCommand::XpRate(2),
            GmCommand::Level(10),
            GmCommand::Money(1),
            GmCommand::Heal,
            GmCommand::Kill,
            GmCommand::Gps,
            GmCommand::Tele(TeleSpot::Goldshire),
            GmCommand::AddItem(1, 1),
        ] {
            assert!(command_is_authorized(authority, command));
        }
    }

    #[test]
    fn an_ordinary_account_has_no_command_authority() {
        let authority = gm_authority(0, false);
        assert!(!authority_accepts_command_name(authority, ".speed 3"));
        assert!(!command_is_authorized(authority, GmCommand::Speed(3.0)));
        assert!(!command_is_authorized(authority, GmCommand::God(None)));
    }

    #[test]
    fn full_gm_authority_wins_when_the_account_also_has_alpha_test_tools() {
        assert_eq!(gm_authority(1, true), GmAuthority::FullGm);
    }

    #[test]
    fn battleground_gm_mode_requires_an_explicit_staff_command_and_preserves_other_flags() {
        let mut flags = lyracore_shared::constants::player_flags::RESTING;
        for (command, expected) in [(".gm on", 0x28), (".gm off", 0x20)] {
            let cmd = parse_gm_command(command).unwrap();
            assert!(!command_is_authorized(gm_authority(0, true), cmd));
            assert!(command_is_authorized(gm_authority(1, false), cmd));
            let GmCommand::Mode(on) = cmd else {
                panic!("expected GM mode")
            };
            set_mode_flag(&mut flags, on);
            assert_eq!(flags, expected);
        }
        assert!(parse_gm_command(".gm maybe").is_err());
    }

    #[test]
    fn gm_visibility_is_a_separate_staff_command() {
        for (text, visible) in [(".gm visible on", true), (".gm visible off", false)] {
            let command = parse_gm_command(text).unwrap();
            assert_eq!(command, GmCommand::Visible(visible));
            assert!(!command_is_authorized(gm_authority(0, true), command));
            assert!(command_is_authorized(gm_authority(1, false), command));
        }
        assert!(parse_gm_command(".gm visible maybe").is_err());
    }

    #[test]
    fn parses_speed_in_range() {
        assert_eq!(parse_gm_command(".speed 3"), Ok(GmCommand::Speed(3.0)));
    }

    #[test]
    fn parses_god_toggle_and_explicit_states() {
        assert_eq!(parse_gm_command(".god"), Ok(GmCommand::God(None)));
        assert_eq!(parse_gm_command(".god on"), Ok(GmCommand::God(Some(true))));
        assert_eq!(
            parse_gm_command(".god off"),
            Ok(GmCommand::God(Some(false)))
        );
        assert_eq!(
            parse_gm_command(".god ON"),
            Ok(GmCommand::God(Some(true))),
            "case-insensitive"
        );
    }

    #[test]
    fn parses_xprate_in_range() {
        assert_eq!(parse_gm_command(".xprate 10"), Ok(GmCommand::XpRate(10)));
    }

    #[test]
    fn parses_level_in_range() {
        assert_eq!(parse_gm_command(".level 12"), Ok(GmCommand::Level(12)));
    }

    #[test]
    fn parses_money() {
        assert_eq!(parse_gm_command(".money 500"), Ok(GmCommand::Money(500)));
    }

    #[test]
    fn parses_heal_and_kill_with_no_args() {
        assert_eq!(parse_gm_command(".heal"), Ok(GmCommand::Heal));
        assert_eq!(parse_gm_command(".kill"), Ok(GmCommand::Kill));
    }

    #[test]
    fn parses_tele_names_case_insensitively() {
        assert_eq!(
            parse_gm_command(".tele goldshire"),
            Ok(GmCommand::Tele(TeleSpot::Goldshire))
        );
        assert_eq!(
            parse_gm_command(".tele Northshire"),
            Ok(GmCommand::Tele(TeleSpot::Northshire))
        );
        assert_eq!(
            parse_gm_command(".tele SENTINEL_HILL"),
            Ok(GmCommand::Tele(TeleSpot::SentinelHill))
        );
        assert_eq!(
            parse_gm_command(".tele westfall_coast"),
            Ok(GmCommand::Tele(TeleSpot::WestfallCoast))
        );
    }

    #[test]
    #[allow(clippy::excessive_precision)]
    fn canonical_tele_destinations_have_the_specified_coordinates() {
        let destinations = [
            (
                "northshire",
                TeleSpot::Northshire,
                (0, -8949.95, -132.493, 83.5312, 0.0),
            ),
            (
                "goldshire",
                TeleSpot::Goldshire,
                (0, -9339.4561, 171.4084, 61.5618, 0.0),
            ),
            (
                "stormwind",
                TeleSpot::Stormwind,
                (0, -9115.0, 423.0, 96.0, 0.0),
            ),
            (
                "coldridge",
                TeleSpot::Coldridge,
                (0, -6240.32, 331.033, 382.758, 0.0),
            ),
            (
                "kharanos",
                TeleSpot::Kharanos,
                (0, -5680.0444, -518.9205, 396.2743, 0.0),
            ),
            (
                "ironforge",
                TeleSpot::Ironforge,
                (0, -5049.4502, -809.6970, 495.1270, 0.0),
            ),
            (
                "shadowglen",
                TeleSpot::Shadowglen,
                (1, 10311.3, 831.463, 1326.41, 5.48033),
            ),
            (
                "dolanaar",
                TeleSpot::Dolanaar,
                (1, 9701.2549, 945.6204, 1291.3551, 0.0),
            ),
            (
                "darnassus",
                TeleSpot::Darnassus,
                (1, 10054.2998, 2117.1201, 1329.63, 0.0),
            ),
            (
                "westfall_coast",
                TeleSpot::WestfallCoast,
                (0, -11390.0, 1590.0, 6.0, 0.0),
            ),
            (
                "valley",
                TeleSpot::ValleyOfTrials,
                (1, -618.518, -4251.67, 38.718, 0.0),
            ),
        ];

        for (name, spot, expected) in destinations {
            assert_eq!(
                parse_gm_command(&format!(".tele {name}")),
                Ok(GmCommand::Tele(spot))
            );
            assert_eq!(spot.coords(), expected, "{name}");
        }
    }

    #[test]
    fn speed_clamps_to_0_5_through_10() {
        assert_eq!(parse_gm_command(".speed 0.01"), Ok(GmCommand::Speed(0.5)));
        assert_eq!(parse_gm_command(".speed 999"), Ok(GmCommand::Speed(10.0)));
        assert_eq!(
            parse_gm_command(".speed 0.5"),
            Ok(GmCommand::Speed(0.5)),
            "boundary is legal, not clipped below it"
        );
        assert_eq!(
            parse_gm_command(".speed 10"),
            Ok(GmCommand::Speed(10.0)),
            "boundary is legal, not clipped above it"
        );
    }

    #[test]
    fn xprate_clamps_to_1_through_20() {
        assert_eq!(parse_gm_command(".xprate 0"), Ok(GmCommand::XpRate(1)));
        assert_eq!(parse_gm_command(".xprate 500"), Ok(GmCommand::XpRate(20)));
    }

    #[test]
    fn level_clamps_to_1_through_60() {
        assert_eq!(parse_gm_command(".level 0"), Ok(GmCommand::Level(1)));
        assert_eq!(parse_gm_command(".level 255"), Ok(GmCommand::Level(60)));
    }

    #[test]
    fn bad_or_missing_numeric_args_are_rejected() {
        assert!(parse_gm_command(".speed").is_err(), "missing arg");
        assert!(parse_gm_command(".speed fast").is_err(), "non-numeric");
        assert!(parse_gm_command(".speed nan").is_err(), "non-finite");
        assert!(parse_gm_command(".xprate").is_err());
        assert!(parse_gm_command(".xprate abc").is_err());
        assert!(parse_gm_command(".level").is_err());
        assert!(parse_gm_command(".level abc").is_err());
        assert!(parse_gm_command(".money").is_err());
        assert!(parse_gm_command(".money abc").is_err());
        assert!(
            parse_gm_command(".money -5").is_err(),
            "negative copper is not a valid u32"
        );
    }

    #[test]
    fn god_rejects_a_garbage_arg() {
        assert!(parse_gm_command(".god sideways").is_err());
    }

    #[test]
    fn tele_rejects_an_unknown_name_and_a_missing_arg() {
        assert!(parse_gm_command(".tele narnia").is_err());
        assert!(parse_gm_command(".tele").is_err());
    }

    #[test]
    fn unknown_command_is_rejected() {
        assert!(parse_gm_command(".nuke").is_err());
        assert!(parse_gm_command(".").is_err(), "empty command name");
    }

    #[test]
    fn text_missing_the_leading_dot_is_rejected() {
        assert!(parse_gm_command("speed 3").is_err());
        assert!(parse_gm_command("hello world").is_err());
    }

    #[test]
    fn eastern_kingdoms_destinations_use_the_same_map_path() {
        for spot in [
            TeleSpot::Goldshire,
            TeleSpot::Stormwind,
            TeleSpot::Northshire,
            TeleSpot::Coldridge,
            TeleSpot::Kharanos,
            TeleSpot::Ironforge,
            TeleSpot::SentinelHill,
            TeleSpot::WestfallCoast,
        ] {
            let (map_id, ..) = spot.coords();
            assert_eq!(map_id, 0, "{spot:?} must be a same-map move");
        }
    }

    #[test]
    fn kalimdor_destinations_use_the_cross_map_transfer_path() {
        for spot in [
            TeleSpot::Shadowglen,
            TeleSpot::Dolanaar,
            TeleSpot::Darnassus,
            TeleSpot::ValleyOfTrials,
        ] {
            let (map_id, ..) = spot.coords();
            assert_eq!(map_id, 1, "{spot:?} must be a cross-map move");
        }
    }
}
