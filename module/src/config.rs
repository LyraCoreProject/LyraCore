use spacetimedb::{log, reducer, table, ReducerContext, Table};

use crate::helpers::require_operator;

#[table(accessor = game_realm, public)]
pub struct Realm {
    #[primary_key]
    pub id: u8,
    pub name: String,
    pub address: String,
    pub realm_type: u32,
    pub flags: u8,
    pub population: f32,
    pub timezone: u8,
}

#[table(accessor = game_start_position, public)]
pub struct StartPosition {
    #[primary_key]
    pub race_class: u16,
    pub race: u8,
    pub class: u8,
    pub map_id: u32,
    pub zone_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    pub display_id: u32,
}

#[table(accessor = game_config, public)]
pub struct ServerConfig {
    #[primary_key]
    pub id: u32,
    pub xp_rate: f32,
    #[default(true)]
    pub nav_enabled: bool,
    #[default(true)]
    pub hosts_instances: bool,
    #[default(false)]
    pub bots_idle: bool,

    #[default(false)]
    pub vmap_enabled: bool,
    #[default(false)]
    pub nav_coverage_enabled: bool,
    // docs/operations/vmap-rollout.md#movement-height-checks: on only after a live measurement.
    #[default(false)]
    pub movement_height_checks_enabled: bool,
    #[default(10u8)]
    pub characters_per_realm: u8,
    #[default(1u8)]
    pub start_player_level: u8,
    #[default(1u8)]
    pub start_gm_level: u8,
    #[default(0u32)]
    pub start_player_money: u32,
    #[default(0.2f32)]
    pub low_level_kill_reputation_rate: f32,
    #[default(0u32)]
    pub skinning_skill_chance_steps: u32,
    #[default(false)]
    pub restrict_unverified_accounts: bool,
    #[default(false)]
    pub limit_play_time: bool,
    #[default(3u8)]
    pub gm_level_in_who_list: u8,
    #[default(0u8)]
    pub disabled_creation_teams: u8,
    #[default(false)]
    pub allow_two_side_accounts: bool,
    #[default(true)]
    pub corpse_reclaim_delay_pve: bool,
    #[default(true)]
    pub corpse_reclaim_delay_pvp: bool,
    // Only a freshly seeded Realm opts in. Never infer consent from a missing legacy row.
    #[default(false)]
    pub vmap_enable_on_first_approval: bool,
}

/// Only init seeds the shipped Realm settings. A missing row on an existing
/// Shard keeps the legacy collision gate off until the operator restores it.
pub(crate) fn server_config(ctx: &ReducerContext) -> ServerConfig {
    ctx.db
        .game_config()
        .id()
        .find(0)
        .unwrap_or_else(|| ServerConfig {
            vmap_enable_on_first_approval: false,
            ..initial_server_config()
        })
}

pub(crate) fn initial_server_config() -> ServerConfig {
    ServerConfig {
        id: 0,
        xp_rate: 1.0,
        nav_enabled: true,
        hosts_instances: true,
        bots_idle: false,
        vmap_enabled: false,
        vmap_enable_on_first_approval: true,
        nav_coverage_enabled: false,
        movement_height_checks_enabled: false,
        characters_per_realm: 10,
        start_player_level: 1,
        start_gm_level: 1,
        start_player_money: 0,
        low_level_kill_reputation_rate: 0.2,
        skinning_skill_chance_steps: 0,
        restrict_unverified_accounts: false,
        limit_play_time: false,
        gm_level_in_who_list: 3,
        disabled_creation_teams: 0,
        allow_two_side_accounts: false,
        corpse_reclaim_delay_pve: true,
        corpse_reclaim_delay_pvp: true,
    }
}

#[test]
fn a_new_realm_waits_for_approval_before_enabling_world_model_checks() {
    let config = initial_server_config();
    assert!(!config.vmap_enabled);
    assert!(config.vmap_enable_on_first_approval);
    assert!(!config.movement_height_checks_enabled);
    assert!(!config.nav_coverage_enabled);
}

pub(crate) fn save_server_config(ctx: &ReducerContext, config: ServerConfig) {
    let table = ctx.db.game_config();
    if table.id().find(config.id).is_some() {
        table.id().update(config);
    } else {
        table.insert(config);
    }
}

#[reducer]
pub fn set_corpse_reclaim_delay(ctx: &ReducerContext, pve: bool, pvp: bool) -> Result<(), String> {
    require_operator(ctx)?;
    let mut config = server_config(ctx);
    config.corpse_reclaim_delay_pve = pve;
    config.corpse_reclaim_delay_pvp = pvp;
    save_server_config(ctx, config);
    Ok(())
}

#[reducer]
pub fn set_restrict_unverified_accounts(ctx: &ReducerContext, enabled: bool) -> Result<(), String> {
    require_operator(ctx)?;
    let mut config = server_config(ctx);
    config.restrict_unverified_accounts = enabled;
    save_server_config(ctx, config);
    Ok(())
}

/// CharacterCreating.Disabled uses bit zero for Alliance and bit one for Horde.
#[reducer]
pub fn set_character_faction_rules(
    ctx: &ReducerContext,
    disabled_creation_teams: u8,
    allow_two_side_accounts: bool,
) -> Result<(), String> {
    require_operator(ctx)?;
    if disabled_creation_teams > 3 {
        return Err("unknown faction creation mask".into());
    }
    let mut config = server_config(ctx);
    config.disabled_creation_teams = disabled_creation_teams;
    config.allow_two_side_accounts = allow_two_side_accounts;
    save_server_config(ctx, config);
    Ok(())
}

#[reducer]
pub fn set_character_creation_rules(
    ctx: &ReducerContext,
    characters_per_realm: u8,
    start_player_level: u8,
    start_gm_level: u8,
    start_player_money: u32,
) -> Result<(), String> {
    require_operator(ctx)?;
    if !(1..=crate::character::CHARACTERS_PER_ACCOUNT).contains(&usize::from(characters_per_realm))
    {
        return Err("characters per realm must be between 1 and 10".into());
    }
    if start_player_level == 0
        || start_gm_level < start_player_level
        || u32::from(start_gm_level) > crate::xp::LEVEL_CAP
    {
        return Err("starting levels must satisfy 1 <= player <= GM <= level cap".into());
    }
    if start_player_money > 0x7fff_fffe {
        return Err("starting money exceeds the character money limit".into());
    }
    let mut config = server_config(ctx);
    config.characters_per_realm = characters_per_realm;
    config.start_player_level = start_player_level;
    config.start_gm_level = start_gm_level;
    config.start_player_money = start_player_money;
    save_server_config(ctx, config);
    Ok(())
}

#[table(accessor = game_start_item, public, index(accessor = by_race_class, btree(columns = [race_class])))]
pub struct StartItem {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub race_class: u16,
    pub item_entry: u32,
    #[default(1u32)]
    pub count: u32,
}

#[table(accessor = game_race_info, public)]
pub struct RaceInfo {
    #[primary_key]
    pub race: u8,
    pub male_display: u32,
    pub female_display: u32,
    pub faction_template: u32,
    #[default(15007u32)]
    pub res_sickness_spell: u32,
}

#[table(accessor = game_char_base_info, public)]
pub struct CharBaseInfo {
    #[primary_key]
    pub race_class: u16,
    pub race: u8,
    pub class: u8,
}

#[table(accessor = game_map, public)]
pub struct GameMap {
    #[primary_key]
    pub id: u32,
    pub internal_name: String,
    pub name: String,
    pub map_type: u32,
    pub linked_zone: u32,
    pub parent: u32,
    #[default(0u32)]
    pub player_limit: u32,
    #[default(0u32)]
    pub reset_delay: u32,
    #[default({ -1i32 })]
    pub ghost_entrance_map: i32,
    #[default(0.0f32)]
    pub ghost_entrance_x: f32,
    #[default(0.0f32)]
    pub ghost_entrance_y: f32,
    #[default("<legacy>")]
    pub script_name: String,
}

#[table(accessor = game_area, public)]
pub struct GameArea {
    #[primary_key]
    pub id: u32,
    pub map_id: u32,
    pub parent_area_id: u32,
    pub area_bit: i32,
    pub flags: u32,
    pub exploration_level: i32,
    pub faction_group: u32,
    pub name: String,
}

#[table(accessor = game_area_trigger, public)]
pub struct GameAreaTrigger {
    #[primary_key]
    pub id: u32,
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub radius: f32,
    pub box_length: f32,
    pub box_width: f32,
    pub box_height: f32,
    pub box_yaw: f32,
    #[default(0)]
    pub cooldown: u32,
    #[default(0)]
    pub condition_id: u32,
    #[default(0)]
    pub script_id: u32,
    #[default("<legacy>")]
    pub script_name: String,
}

#[table(accessor = game_cinematic_waypoint, index(accessor = by_sequence, btree(columns = [sequence])))]
pub struct CinematicWaypoint {
    #[primary_key]
    pub key: u64,
    pub sequence: u32,
    pub timer: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[table(accessor = game_tavern_area_trigger, public)]
pub struct GameTavernAreaTrigger {
    #[primary_key]
    pub trigger_id: u32,
}

pub(crate) fn validate_realm_address(raw: &str) -> Result<String, String> {
    let address = raw.trim();
    if address.is_empty() {
        return Err("realm address must not be blank".to_string());
    }
    let (host, port) = address
        .rsplit_once(':')
        .ok_or_else(|| format!("realm address must be host:port, got `{address}`"))?;
    if host.is_empty() {
        return Err(format!("realm address has no host: `{address}`"));
    }
    match port.parse::<u16>() {
        Ok(port) if port > 0 => Ok(address.to_string()),
        _ => Err(format!(
            "realm address port must be 1-65535, got `{port}` in `{address}`"
        )),
    }
}

#[reducer]
pub fn set_realm_address(ctx: &ReducerContext, address: String) -> Result<(), String> {
    require_operator(ctx)?;
    let address = validate_realm_address(&address)?;
    let realms = ctx.db.game_realm();
    // Other rows can describe external Realms. The first one is this Realm.
    let mut realm = realms
        .iter()
        .min_by_key(|realm| realm.id)
        .ok_or_else(|| "no game_realm row on this database".to_string())?;
    let previous = std::mem::replace(&mut realm.address, address.clone());
    realms.id().update(realm);
    log::info!("set_realm_address: {previous} -> {address}");
    Ok(())
}

#[reducer]
pub fn provision_realm(
    ctx: &ReducerContext,
    id: u8,
    name: String,
    address: String,
    realm_type: u32,
    timezone: u8,
) -> Result<(), String> {
    require_operator(ctx)?;
    let address = validate_realm_address(&address)?;
    let name = name.trim();
    if name.is_empty() {
        return Err("realm name must not be blank".to_string());
    }
    let realms = ctx.db.game_realm();
    let realm = match realms.id().find(id) {
        Some(existing) => Realm {
            name: name.to_string(),
            address,
            realm_type,
            timezone,
            ..existing
        },
        None => Realm {
            id,
            name: name.to_string(),
            address,
            realm_type,
            flags: 0,
            population: 0.0,
            timezone,
        },
    };
    log::info!(
        "provision_realm: {} {} at {}",
        realm.id,
        realm.name,
        realm.address
    );
    realms.id().delete(id);
    realms.insert(realm);
    Ok(())
}

#[cfg(test)]
mod realm_address_tests {
    use super::*;

    #[test]
    fn a_blank_address_is_refused_rather_than_advertising_nothing() {
        for blank in ["", "   ", "\t\n"] {
            assert_eq!(
                validate_realm_address(blank),
                Err("realm address must not be blank".to_string())
            );
        }
    }

    #[test]
    fn an_address_without_a_port_is_refused() {
        assert_eq!(
            validate_realm_address("192.168.1.50"),
            Err("realm address must be host:port, got `192.168.1.50`".to_string())
        );
        assert_eq!(
            validate_realm_address("realm.example.com"),
            Err("realm address must be host:port, got `realm.example.com`".to_string())
        );
    }

    #[test]
    fn a_port_that_is_not_a_number_in_range_is_refused() {
        for port in ["notaport", "0", "65536", "-1", ""] {
            assert_eq!(
                validate_realm_address(&format!("192.168.1.50:{port}")),
                Err(format!(
                    "realm address port must be 1-65535, got `{port}` in `192.168.1.50:{port}`"
                ))
            );
        }
    }

    #[test]
    fn an_address_without_a_host_is_refused() {
        assert_eq!(
            validate_realm_address(":8085"),
            Err("realm address has no host: `:8085`".to_string())
        );
    }

    #[test]
    fn a_valid_address_is_accepted_and_trimmed() {
        assert_eq!(
            validate_realm_address("  203.0.113.7:8085\n"),
            Ok("203.0.113.7:8085".to_string())
        );
        assert_eq!(
            validate_realm_address("realm.example.com:8085"),
            Ok("realm.example.com:8085".to_string())
        );
        assert_eq!(
            validate_realm_address("[::1]:8085"),
            Ok("[::1]:8085".to_string())
        );
    }
}

#[reducer]
pub fn set_gm_level_in_who_list(ctx: &ReducerContext, level: u8) -> Result<(), String> {
    require_operator(ctx)?;
    let mut config = server_config(ctx);
    config.gm_level_in_who_list = level;
    save_server_config(ctx, config);
    Ok(())
}
