use std::collections::BTreeMap;

use lyracore_package_delta::packed_race_class_id;
use spacetimedb::{reducer, table, Identity, ReducerContext, Table};

use crate::auth::{game_account, next_character_guid, require_guid_range};
use crate::guild::game_guild;
use crate::world::{build_player_entity, teleport, WorldEntity};
use crate::{game_char_base_info, game_instance, game_map, game_start_position, game_world_entity};

// The named constant avoids unary-expression precedence in the table macro's default serializer.
const NO_WATCHED_FACTION: i32 = -1;

#[table(accessor = game_character, public, index(accessor = by_account, btree(columns = [account_id])), index(accessor = by_rest_since, btree(columns = [rested_since_micros])))]
pub struct Character {
    #[primary_key]
    pub guid: u64,
    pub account_id: u64,
    pub owner_identity: Identity,
    #[unique]
    pub name: String,
    pub race: u8,
    pub class: u8,
    pub gender: u8,
    pub skin: u8,
    pub face: u8,
    pub hair_style: u8,
    pub hair_color: u8,
    pub facial_hair: u8,
    pub level: u8,
    pub xp: u32,
    pub next_level_xp: u32,
    pub map_id: u32,
    pub zone_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    pub first_login: bool,
    pub online: bool,
    #[default(0)]
    pub money: u32,
    #[default(0)]
    pub rested_xp: u32,
    #[default(0u64)]
    pub last_logout_micros: u64,
    #[default(0u32)]
    pub home_map: u32,
    #[default(0u32)]
    pub home_zone: u32,
    #[default(0.0f32)]
    pub home_x: f32,
    #[default(0.0f32)]
    pub home_y: f32,
    #[default(0.0f32)]
    pub home_z: f32,
    #[default(0)]
    pub played_total_secs: u32,
    #[default(0u64)]
    pub session_start_micros: u64,
    #[default(0u32)]
    pub health: u32,
    // Health zero, rather than power zero, identifies an uninitialized vitals snapshot.
    #[default(0u32)]
    pub power: u32,
    #[default(0u32)]
    pub respec_count: u32, // Current price multiplier after decay.
    #[default(0i64)]
    pub death_expire_micros: i64,

    #[default(0u64)]
    pub pending_instance_id: u64,
    // Legacy: debug_repair_after_publish moves a nonzero value onto the Account and zeroes it.
    #[default(0)]
    pub gm_level: u8,

    #[default(false)]
    pub pending_ghost: bool,
    #[default(false)]
    pub resting: bool,
    #[default(0u64)]
    pub rested_since_micros: u64,
    #[default(false)]
    pub pending_godmode: bool,

    #[default(10000)]
    pub pending_run_speed_mult_bp: u32,
    #[default(0)]
    pub bank_bag_slots: u8,
    #[default(NO_WATCHED_FACTION)]
    pub watched_faction_index: i32,
    #[default(0u8)]
    pub rest_state: u8,
    #[default(0u16)]
    pub drunk_value: u16,
    // PLAYER_FLAGS_HIDE_HELM and PLAYER_FLAGS_HIDE_CLOAK, as the Character last chose them.
    #[default(0u32)]
    pub hide_equipment_flags: u32,
    // The PvP Flag and PVP_DESIRED at the last save, as vmangos CHARACTER_FLAG_PVP_* keeps them.
    #[default(false)]
    pub pvp_flagged: bool,
    #[default(false)]
    pub pvp_desired: bool,
    // The Form's pool at the last save, 0 without one; `power` is the own pool.
    #[default(0u32)]
    pub form_power: u32,
    // `played_total_secs` when this level began; Level Played Time counts from it.
    #[default(0u32)]
    pub level_played_start_secs: u32,
    // Realm time of the last paid talent reset. Older rows have no known date.
    #[default(0u64)]
    pub last_respec_secs: u64,
    #[default(false)]
    pub rename_required: bool,
    // The innkeeper binds to a subarea. Recall still needs the enclosing zone.
    #[default(0u32)]
    pub home_area: u32,
    #[default(0.0f32)]
    pub rested_fraction: f32,
    #[default(255u8)]
    pub form_power_type: u8,
    #[default(0u32)]
    pub hidden_energy: u32,
    // When this row was last a whole copy of the Character. Whatever settles an interval of time
    // (rest, Items, Auras, played time) ends with that copy, because a restart counts on from here.
    #[default(0u64)]
    pub saved_at_micros: u64,
}

// The 5875 client refuses a Character list longer than this limit.
pub(crate) const CHARACTERS_PER_ACCOUNT: usize = 10;

#[derive(Clone, Copy, Default)]
pub(crate) struct Appearance {
    pub gender: u8,
    pub skin: u8,
    pub face: u8,
    pub hair_style: u8,
    pub hair_color: u8,
    pub facial_hair: u8,
}

#[reducer]
#[allow(clippy::too_many_arguments)]
pub fn create_character(
    ctx: &ReducerContext,
    account_id: u64,
    name: String,
    race: u8,
    class: u8,
    gender: u8,
    skin: u8,
    face: u8,
    hair_style: u8,
    hair_color: u8,
    facial_hair: u8,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let appearance = Appearance {
        gender,
        skin,
        face,
        hair_style,
        hair_color,
        facial_hair,
    };
    let sparse_fixture =
        cfg!(feature = "debug_reducers") && ctx.db.game_char_base_info().count() == 0;
    insert_with_start(
        ctx,
        account_id,
        name,
        race,
        class,
        appearance,
        sparse_fixture,
    )
    .map(|_| ())
    .map_err(String::from)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CreateCharacterRefusal {
    NameInUse,
    InvalidRaceClass,
    AccountFull,
    FactionDisabled,
    OppositeTeam,
    Refused(crate::Refusal),
}

impl From<String> for CreateCharacterRefusal {
    fn from(cause: String) -> Self {
        Self::Refused(cause.into())
    }
}

// The create_character reducer and the Package API return this text.
impl std::fmt::Display for CreateCharacterRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NameInUse => "NAME_IN_USE".fmt(f),
            Self::InvalidRaceClass => "INVALID_RACE_CLASS".fmt(f),
            Self::FactionDisabled => "CHAR_CREATE_DISABLED".fmt(f),
            Self::OppositeTeam => "CHAR_CREATE_PVP_TEAMS_VIOLATION".fmt(f),
            Self::AccountFull => "SERVER_LIMIT".fmt(f),
            Self::Refused(refusal) => refusal.fmt(f),
        }
    }
}

impl From<CreateCharacterRefusal> for String {
    fn from(refusal: CreateCharacterRefusal) -> Self {
        refusal.to_string()
    }
}

pub(crate) const CLASS_WARLOCK: u8 = 9;

// A Shard-local index. Realm reservations have a different lifetime: they survive Transfer.
#[table(accessor = game_local_character_name, index(accessor = by_name, btree(columns = [folded])))]
pub struct LocalCharacterName {
    #[primary_key]
    pub character_guid: u64,
    pub folded: String,
    #[default(0i64)]
    pub created_micros: i64,
    #[default(false)]
    pub needs_gm_review: bool,
}

crate::outside_table_catalog!(game_local_character_name);
crate::character_owned!(delete, fn sweep_delete_game_local_character_name(ctx, character_guid) {
    ctx.db.game_local_character_name().character_guid().delete(character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_local_character_name());

pub(crate) fn index_character_name(ctx: &ReducerContext, guid: u64, name: &str) {
    let names = ctx.db.game_local_character_name();
    let mut row = names
        .character_guid()
        .find(guid)
        .unwrap_or(LocalCharacterName {
            character_guid: guid,
            folded: String::new(),
            created_micros: 0,
            needs_gm_review: false,
        });
    row.folded = name.to_lowercase();
    names.character_guid().delete(guid);
    names.insert(row);
}

/// Rebuilds the name index from every stored Character, escrowed ones included.
pub(crate) fn repair_name_index(ctx: &ReducerContext) -> u64 {
    let names = ctx.db.game_local_character_name();
    let mut indexed: BTreeMap<u64, String> = names
        .iter()
        .map(|row| (row.character_guid, row.folded))
        .collect();
    let mut changed = 0;
    for character in ctx.db.game_character().iter() {
        if indexed.remove(&character.guid) != Some(character.name.to_lowercase()) {
            index_character_name(ctx, character.guid, &character.name);
            changed += 1;
        }
    }
    for guid in indexed.into_keys() {
        names.character_guid().delete(guid);
        changed += 1;
    }
    changed
}

/// Folds letters outside ASCII too, and includes Characters behind the Transfer Gate.
pub(crate) fn guids_by_folded_name(ctx: &ReducerContext, name: &str) -> Vec<u64> {
    let names = ctx.db.game_local_character_name();
    // A Shard older than this index lacks its rows.
    if names.count() != ctx.db.game_character().count() {
        repair_name_index(ctx);
    }
    let mut guids: Vec<_> = names
        .by_name()
        .filter(&name.to_lowercase())
        .map(|row| row.character_guid)
        .collect();
    guids.sort_unstable();
    guids
}

pub(crate) fn name_in_use(ctx: &ReducerContext, name: &str) -> bool {
    !guids_by_folded_name(ctx, name).is_empty()
}

pub(crate) fn check_new_character(
    ctx: &ReducerContext,
    name: &str,
    race: u8,
    class: u8,
) -> Result<(), CreateCharacterRefusal> {
    require_guid_range(ctx)?;
    if crate::peer::role(ctx).is_some()
        && crate::peer::require_sender(ctx, crate::peer::realm_shard(ctx)).is_err()
    {
        return Err("Character creation requires a Realm name reservation"
            .to_string()
            .into());
    }
    if name_in_use(ctx, name) {
        return Err(CreateCharacterRefusal::NameInUse);
    }
    let cbi = ctx.db.game_char_base_info();
    if cbi.count() > 0
        && cbi
            .race_class()
            .find(packed_race_class_id(race, class) as u16)
            .is_none()
    {
        return Err(CreateCharacterRefusal::InvalidRaceClass);
    }
    Ok(())
}

pub(crate) fn account_has_room(ctx: &ReducerContext, account_id: u64) -> bool {
    ctx.db
        .game_character()
        .by_account()
        .filter(&account_id)
        .count()
        < usize::from(crate::config::server_config(ctx).characters_per_realm)
}

fn starting_position(
    race: u8,
    class: u8,
    lookup: impl FnOnce(u16) -> Option<crate::StartPosition>,
) -> Result<crate::StartPosition, CreateCharacterRefusal> {
    lookup(packed_race_class_id(race, class) as u16).ok_or(CreateCharacterRefusal::InvalidRaceClass)
}

fn faction_gate(
    disabled: u8,
    one_team: bool,
    security: u8,
    race: u8,
    first: Option<u8>,
) -> Result<(), CreateCharacterRefusal> {
    use lyracore_shared::faction::{same_team, team_for_race, TEAM_HORDE};
    if security != 0 {
        return Ok(());
    }
    let bit = if team_for_race(race) == TEAM_HORDE {
        2
    } else {
        1
    };
    if disabled & bit != 0 {
        return Err(CreateCharacterRefusal::FactionDisabled);
    }
    if one_team && first.is_some_and(|existing| existing == 0 || !same_team(existing, race)) {
        return Err(CreateCharacterRefusal::OppositeTeam);
    }
    Ok(())
}

pub(crate) fn check_creation_team(
    ctx: &ReducerContext,
    account_id: u64,
    race: u8,
    first: Option<u8>,
) -> Result<(), CreateCharacterRefusal> {
    use crate::config::game_realm;
    use lyracore_shared::constants::realm_type;
    let config = crate::config::server_config(ctx);
    let one_team = !config.allow_two_side_accounts
        && ctx.db.game_realm().iter().any(|r| {
            matches!(
                r.realm_type,
                realm_type::PVP | realm_type::RP_PVP | realm_type::FFA_PVP
            )
        });
    faction_gate(
        config.disabled_creation_teams,
        one_team,
        crate::auth::gm_level(ctx, account_id),
        race,
        first,
    )
}

#[test]
fn character_creation_obeys_the_faction_mask_and_the_first_pvp_team_except_for_staff() {
    use CreateCharacterRefusal::*;
    assert_eq!(faction_gate(1, false, 0, 3, None), Err(FactionDisabled));
    assert_eq!(faction_gate(2, false, 0, 5, None), Err(FactionDisabled));
    assert_eq!(faction_gate(2, true, 0, 1, Some(2)), Err(OppositeTeam));
    assert_eq!(faction_gate(0, true, 0, 1, Some(3)), Ok(()));
    assert_eq!(faction_gate(0, false, 0, 1, Some(2)), Ok(()));
    assert_eq!(faction_gate(3, true, 1, 2, Some(1)), Ok(()));
}

pub(crate) fn insert_new_character(
    ctx: &ReducerContext,
    account_id: u64,
    name: String,
    race: u8,
    class: u8,
    appearance: Appearance,
) -> Result<u64, CreateCharacterRefusal> {
    insert_with_start(ctx, account_id, name, race, class, appearance, false)
}

fn insert_with_start(
    ctx: &ReducerContext,
    account_id: u64,
    name: String,
    race: u8,
    class: u8,
    appearance: Appearance,
    sparse_fixture: bool,
) -> Result<u64, CreateCharacterRefusal> {
    check_new_character(ctx, &name, race, class)?;
    if !account_has_room(ctx, account_id) {
        return Err(CreateCharacterRefusal::AccountFull);
    }
    let chars = ctx.db.game_character();
    let account = ctx
        .db
        .game_account()
        .id()
        .find(account_id)
        .ok_or_else(|| format!("no such account id: {account_id}"))?;

    // A Realm reservation has already checked the full account across Worlds.
    if crate::peer::realm_shard(ctx).is_none() {
        let first = chars
            .by_account()
            .filter(account_id)
            .min_by_key(|c| c.guid)
            .map(|c| c.race);
        check_creation_team(ctx, account_id, race, first)?;
    }
    // Only sparse operator fixtures can fall back to the single seeded spawn.
    let sp = starting_position(race, class, |key| {
        let positions = ctx.db.game_start_position();
        positions.race_class().find(key).or_else(|| {
            if sparse_fixture {
                positions
                    .race_class()
                    .find(packed_race_class_id(1, 1) as u16)
            } else {
                None
            }
        })
    })?;

    if !crate::native::directory::owns_map(ctx, sp.map_id) {
        return Err("World Shard does not own the start map".to_string().into());
    }
    let next_guid = next_character_guid(ctx);

    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let config = crate::config::server_config(ctx);
    let level = if account.gm_level > 0 {
        config.start_gm_level
    } else {
        config.start_player_level
    };
    // SaveNewPlayer saves unmodified level stats. Login restores these after
    // applying equipment and racial bonuses to the maxima.
    let base = crate::stats::level_base(ctx, race, class, level.into());
    let row = Character {
        guid: next_guid,
        account_id,
        owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
        name: name.clone(),
        race,
        class,
        gender: appearance.gender,
        skin: appearance.skin,
        face: appearance.face,
        hair_style: appearance.hair_style,
        hair_color: appearance.hair_color,
        facial_hair: appearance.facial_hair,
        level,
        xp: 0,
        next_level_xp: crate::xp::xp_to_next_level(u32::from(level)),
        map_id: sp.map_id,
        zone_id: sp.zone_id,
        x: sp.x,
        y: sp.y,
        z: sp.z,
        orientation: sp.orientation,
        first_login: true,
        online: false,
        money: config.start_player_money,
        rested_xp: 0,
        last_logout_micros: now as u64,
        home_map: sp.map_id,
        home_zone: sp.zone_id,
        home_x: sp.x,
        home_y: sp.y,
        home_z: sp.z,
        played_total_secs: 0,
        session_start_micros: 0,
        health: base.health,
        power: crate::stats::starting_power(
            lyracore_shared::packing::power_type::for_class(class),
            base.power,
        ),
        respec_count: 0,
        last_respec_secs: 0,
        rename_required: false,
        home_area: 0,
        rested_fraction: 0.0,
        death_expire_micros: 0,
        pending_instance_id: 0,
        gm_level: 0,
        pending_ghost: false,
        resting: false,
        rested_since_micros: 0,
        pending_godmode: false,
        pending_run_speed_mult_bp: RUN_SPEED_BP_1X,
        bank_bag_slots: 0,
        watched_faction_index: -1,
        rest_state: lyracore_shared::packing::REST_STATE_NORMAL,
        drunk_value: 0,
        hide_equipment_flags: 0,
        pvp_flagged: false,
        pvp_desired: false,
        form_power: 0,
        form_power_type: u8::MAX,
        // Player::SaveNewPlayer stores only the active pool. Hidden energy fills on ticks.
        // Sparse fixtures skip the played time before a returning character is saved.
        hidden_energy: if sparse_fixture { 100 } else { 0 },
        level_played_start_secs: 0,
        saved_at_micros: now as u64,
    };

    if chars.try_insert(row).is_err() {
        return if chars.name().find(&name).is_some() {
            Err(CreateCharacterRefusal::NameInUse)
        } else {
            Err("character create failed".to_string().into())
        };
    }
    ctx.db
        .game_local_character_name()
        .insert(LocalCharacterName {
            character_guid: next_guid,
            folded: name.to_lowercase(),
            created_micros: now,
            needs_gm_review: false,
        });
    crate::spell::spellbook::grant_createinfo_spells(
        ctx,
        next_guid,
        race,
        class,
        crate::skill::SkillStart::Starting,
    );
    crate::skill::create_skills(ctx, next_guid, race, class, level);
    crate::action_bar::grant_createinfo_actions(ctx, next_guid, race, class);
    crate::taxi::grant_starting_nodes(ctx, next_guid, race);

    crate::items::grant_starter_item(ctx, next_guid)?;
    crate::native::directory::changed(ctx, account_id, next_guid, true);
    Ok(next_guid)
}

#[reducer]
pub fn delete_character(
    ctx: &ReducerContext,
    account_id: u64,
    request_actor: crate::account_ownership::SessionActor,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let character_guid = crate::account_ownership::require_actor(ctx, request_actor)?;
    apply_delete_character(ctx, account_id, character_guid)
}

pub(crate) const NO_SUCH_CHAR: &str = "NO_SUCH_CHAR";
pub(crate) const NOT_OWNER: &str = "NOT_OWNER";

pub(crate) fn character_deletion_gate(
    ctx: &ReducerContext,
    account_id: u64,
    character_guid: u64,
) -> Result<(), String> {
    let c = ctx
        .db
        .game_character()
        .guid()
        .find(character_guid)
        .ok_or_else(|| NO_SUCH_CHAR.to_string())?;
    if c.account_id != account_id {
        return Err(NOT_OWNER.to_string());
    }
    if ctx
        .db
        .game_guild()
        .by_leader()
        .filter(character_guid)
        .next()
        .is_some()
    {
        return Err("Guild Leader cannot delete their Character".into());
    }
    if crate::helpers::character_by_guid(ctx, character_guid).is_none() {
        return Err("CHAR_IN_TRANSIT".to_string());
    }
    if crate::native::realm_auction::pending(ctx, character_guid) {
        return Err("CHAR_AUCTION_TRANSACTION_PENDING".into());
    }
    if crate::native::realm_petition::pending(ctx, character_guid) {
        return Err("CHAR_GUILD_TRANSACTION_PENDING".into());
    }
    Ok(())
}

pub(crate) fn apply_delete_character(
    ctx: &ReducerContext,
    account_id: u64,
    character_guid: u64,
) -> Result<(), String> {
    character_deletion_gate(ctx, account_id, character_guid)?;
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .is_some()
    {
        return Err("CHAR_IN_WORLD".into());
    }
    crate::mail::return_before_deletion(ctx, character_guid);
    crate::mail_text::drop_character_letters(ctx, character_guid);
    crate::loot::forget_deleted_looter(ctx, character_guid);
    cascade_delete_character(ctx, character_guid);
    crate::native::directory::changed(ctx, account_id, character_guid, false);
    Ok(())
}

impl Character {
    pub(crate) fn bind_area(&self) -> u32 {
        if self.home_area == 0 {
            self.home_zone
        } else {
            self.home_area
        }
    }
}

pub(crate) fn set_home(ctx: &ReducerContext, guid: u64) -> Result<Character, String> {
    let entity = crate::helpers::live_entity(ctx, guid)?;
    if crate::instance::is_instanceable(ctx, entity.map_id) {
        return Err("cannot bind a home on an instanceable map".into());
    }
    let chars = ctx.db.game_character();
    let mut character = chars.guid().find(guid).ok_or("Character is unavailable")?;
    let at = crate::world::position(ctx, &entity);
    character.home_map = entity.map_id;
    character.home_x = at.x;
    character.home_y = at.y;
    character.home_z = at.z;
    character.home_zone = entity.zone_id;
    character.home_area =
        crate::terrain::area_id_at_height(ctx, entity.map_id, at.x, at.y, at.z).unwrap_or_default();
    Ok(chars.guid().update(character))
}

/// Returns a Character to its home, in world or offline.
pub(crate) fn recall_to_home(
    ctx: &ReducerContext,
    guid: u64,
) -> Result<(), crate::actor::ActionRefusal> {
    use crate::actor::{ActionRefusal, ActionRefusalKind};

    let mut c = crate::helpers::character_by_guid(ctx, guid).ok_or_else(|| {
        ActionRefusal::new(ActionRefusalKind::MissingActor, "Character is unavailable")
    })?;
    if ctx.db.game_world_entity().guid().find(guid).is_some() {
        return teleport(
            ctx,
            guid,
            c.home_map,
            0,
            [c.home_x, c.home_y, c.home_z, c.orientation],
        );
    }
    if !crate::native::directory::owns_map(ctx, c.home_map) {
        return Err(ActionRefusal::new(
            ActionRefusalKind::OtherPartition,
            "home is on a map this World Shard does not own",
        ));
    }
    if crate::taxi::is_in_flight(ctx, guid) {
        return Err(ActionRefusal::new(
            ActionRefusalKind::CannotAct,
            "Character is in flight",
        ));
    }
    c.map_id = c.home_map;
    c.x = c.home_x;
    c.y = c.home_y;
    c.z = c.home_z;
    c.zone_id = c.home_zone;
    c.pending_instance_id = 0;
    ctx.db.game_character().guid().update(c);
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorldEntry {
    Login,
    WorldPort,
}

impl WorldEntry {
    // A shard departure also stamps last_logout_micros, but a world port continues the session.
    fn offline_since(self, last_logout_micros: u64) -> u64 {
        match self {
            Self::Login => last_logout_micros,
            Self::WorldPort => 0,
        }
    }
}

fn valid_home(map_type: Option<u32>, x: f32, y: f32, z: f32) -> bool {
    map_type == Some(0) && lyracore_shared::movement_flags::valid_position(x, y, z, 0.0)
}

// Player::_LoadHomeBind runs before _LoadBGData can select the bind as its exit.
pub(crate) fn restore_home_and_battleground(
    ctx: &ReducerContext,
    character: &mut Character,
    entry: WorldEntry,
) -> Result<bool, String> {
    let map_type = ctx
        .db
        .game_map()
        .id()
        .find(character.home_map)
        .map(|map| map.map_type);
    if !valid_home(
        map_type,
        character.home_x,
        character.home_y,
        character.home_z,
    ) {
        let key = packed_race_class_id(character.race, character.class) as u16;
        let start = ctx
            .db
            .game_start_position()
            .race_class()
            .find(key)
            .ok_or("cannot repair home without race and class starting position")?;
        character.home_map = start.map_id;
        character.home_zone = start.zone_id;
        character.home_area = 0;
        character.home_x = start.x;
        character.home_y = start.y;
        character.home_z = start.z;
    }
    Ok(entry == WorldEntry::Login && crate::battleground::restore_at_login(ctx, character))
}

/// A refused login is still loading. The destination must finish fresh-login
/// bookkeeping even though the client arrives with MSG_MOVE_WORLDPORT_ACK.
#[table(accessor = game_character_login_redirect, name = "volatile_game_character_login_redirect")]
pub struct LoginRedirect {
    #[primary_key]
    pub character_guid: u64,
}

crate::outside_table_catalog!(game_character_login_redirect);
crate::character_owned!(delete, fn sweep_delete_game_character_login_redirect(ctx, character_guid) {
    ctx.db.game_character_login_redirect().character_guid().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_character_login_redirect(ctx, character_guid, io) {
    table = game_character_login_redirect,
    primary_key = character_guid,
});

/// Moves a Character whose saved Instance is gone, or whose login that Instance refuses, to the
/// Instance's entrance. Returns the reason for a refused login: vmangos
/// `WorldSession::HandlePlayerLogin` then teleports the Player, and the landing casts Honorless
/// Target. A reaped Instance is relocated without a teleport (`Player::LoadFromDB`).
pub(crate) fn restore_reaped_instance(
    ctx: &ReducerContext,
    character: &mut Character,
    entry: WorldEntry,
) -> Option<crate::instance::EntryRefusal> {
    let saved = character.pending_instance_id;
    let reaped = if saved == 0 {
        false
    } else if entry == WorldEntry::Login && crate::instance::is_dungeon_map(character.map_id) {
        !crate::instance::login_bound(ctx, character.guid, character.map_id, saved)
    } else {
        ctx.db
            .game_instance()
            .instance_id()
            .find(saved)
            .is_none_or(|instance| instance.map_id != character.map_id)
    };
    let refused = if !reaped && entry == WorldEntry::Login {
        crate::instance::login_refusal(ctx, character)
    } else {
        None
    };
    if reaped || refused.is_some() {
        let reaped_id = character.pending_instance_id;
        match crate::instance::stranding_fallback(
            if refused.is_some() || (entry == WorldEntry::Login && character.map_id == 533) {
                crate::instance::refused_login_exit(ctx, character.map_id)
            } else {
                crate::instance::imported_entrance_fallback(ctx, character.map_id)
            },
            crate::instance::is_dungeon_map(character.map_id),
        ) {
            crate::instance::StrandingFallback::Entrance(m, x, y, z, o) => {
                character.map_id = m;
                character.x = x;
                character.y = y;
                character.z = z;
                character.orientation = o;
                character.zone_id =
                    crate::terrain::zone_id_at_height(ctx, m, x, y, z).unwrap_or_default();
            }
            crate::instance::StrandingFallback::InPlaceOpenWorld => {}
            crate::instance::StrandingFallback::HearthstoneHome => {
                spacetimedb::log::warn!(
                    "player_login: dungeon map {} has no imported entrance; moving {} to hearthstone",
                    character.map_id, character.guid
                );
                character.map_id = character.home_map;
                character.x = character.home_x;
                character.y = character.home_y;
                character.z = character.home_z;
                character.orientation = 0.0;
                character.zone_id = character.home_zone;
            }
        }
        character.pending_instance_id = 0;
        spacetimedb::log::info!(
            "player_login: instance {reaped_id} was reaped or refused the login — {} falls back \
             to map {} at instance 0",
            character.guid,
            character.map_id
        );
    }
    refused
}

fn first_login(entry: WorldEntry, played_total_secs: u32) -> bool {
    entry == WorldEntry::Login && played_total_secs == 0
}

fn world_entry_entity(
    ctx: &ReducerContext,
    character: &Character,
    entry: WorldEntry,
) -> WorldEntity {
    // Resolve the landing zone first. A transport or a reaped instance may have moved us.
    if !character.pending_ghost {
        let zone = crate::terrain::zone_id_at_height(
            ctx,
            character.map_id,
            character.x,
            character.y,
            character.z,
        )
        .unwrap_or(character.zone_id);
        crate::items::destroy_zone_limited_items(
            ctx,
            character.guid,
            character.map_id,
            zone,
            entry == WorldEntry::Login,
        );
    }
    let mut entity = build_player_entity(ctx, character);
    entity.unit_flags |= crate::spell::aura_prevention_flags(ctx, character.guid);
    if crate::spell::is_stealthed(ctx, character.guid) {
        entity.unit_bytes_1 |= lyracore_shared::constants::unit_vis_flags::CREEP;
    }
    if crate::transport::passenger_on_map(ctx, &entity).is_some()
        || (entry == WorldEntry::Login
            && crate::transport::elevator_on_map(
                ctx,
                entity.guid,
                entity.map_id,
                entity.instance_id,
            )
            .is_some())
    {
        entity.movement_flags |= lyracore_shared::movement_flags::ON_TRANSPORT;
    }
    if entry == WorldEntry::Login {
        crate::taxi::prepare_world_entry(ctx, &mut entity);
    }
    if character.pending_ghost {
        let (dead, health, player_flags, unit_bytes_1) =
            crate::ghost::ghost_restored_fields(entity.player_flags, entity.unit_bytes_1);
        entity.dead = dead;
        entity.health = health;
        entity.player_flags = player_flags;
        entity.unit_bytes_1 = unit_bytes_1;
    } else {
        let offline_since = entry.offline_since(character.last_logout_micros);
        crate::ghost::restore_body(ctx, &mut entity, offline_since);
    }
    crate::away::at_world_entry(ctx, &mut entity, entry);
    crate::pvp::enter_world(ctx, character, &mut entity, entry == WorldEntry::WorldPort);
    entity
}

pub(crate) struct LoginState {
    pub opening: bool,
    pub loaded_durations: Vec<(u64, u32)>,
}

fn login_character(
    ctx: &ReducerContext,
    account: &crate::Account,
    character_guid: u64,
) -> Result<crate::Character, String> {
    let character = ctx
        .db
        .game_character()
        .guid()
        .find(character_guid)
        .ok_or_else(|| format!("no such character: {character_guid}"))?;
    if character.account_id != account.id {
        return Err("character does not belong to caller".to_string());
    }

    if crate::transfer::is_in_transit(ctx, character_guid) {
        return Err(format!(
            "character {character_guid} is in transit between shards"
        ));
    }

    Ok(character)
}

/// Applies talents, passives and missed reward spells, then the Form that they change.
fn restore_known_spells(ctx: &ReducerContext, guid: u64, level: u8, entry: WorldEntry) {
    crate::native::aura::relay_scope(ctx, || {
        // A reward spell is a real cast and can read the sheet, so the sheet is complete before it.
        crate::spell::recompute_sheet_once(ctx, guid, || {
            crate::talent::apply_learned_talents(ctx, guid, level as u32);
            crate::spell::apply_known_passives(ctx, guid, level);
        });
        if entry == WorldEntry::Login {
            crate::quest::recover_reward_spells(ctx, guid, level);
        }
        crate::form::project_form(ctx, guid);
    });
}

pub(crate) fn apply_player_login(
    ctx: &ReducerContext,
    account: &crate::Account,
    character_guid: u64,
    entry: WorldEntry,
) -> Result<LoginState, String> {
    let chars = ctx.db.game_character();
    let mut character = login_character(ctx, account, character_guid)?;
    if entry == WorldEntry::Login {
        crate::group::restore_membership(ctx, character_guid);
        crate::spell::upgrade_action_buttons(ctx, character_guid);
        crate::skill::convert_old_riding(ctx, character_guid);
        crate::items::begin_buyback_session(ctx, character_guid);
        crate::combat::sweep_delete_game_character_regeneration(ctx, character_guid);
    }

    let entities = ctx.db.game_world_entity();
    crate::combat::death::finish_redemption(ctx, character_guid);
    let replaced = entities.guid().find(character_guid);
    // Persist the previous live entity before replacement so ghost relog cannot lose progression.
    if let Some(stale) = &replaced {
        persist_entity(ctx, stale, false);
        crate::WorldEntity::remove_from_world(ctx, character_guid);
        character = chars.guid().find(character_guid).unwrap_or(character);
    }

    let mut items_changed =
        entry == WorldEntry::Login && crate::items::reconcile_saved_items(ctx, character_guid);
    if entry == WorldEntry::Login && replaced.is_none() {
        items_changed |=
            crate::items::expire_conjured_items(ctx, character_guid, character.last_logout_micros);
        crate::spell::tables::resume_saved_auras(ctx, character_guid);
    }
    let offline_since = if replaced.is_some() {
        0
    } else {
        entry.offline_since(character.last_logout_micros)
    };
    crate::items::temporary_enchantment::restore_on_entry(ctx, character_guid, offline_since);
    let (expired, loaded_durations) = crate::items::lifetime::resume(ctx, character_guid);
    items_changed |= expired;
    if items_changed {
        character = crate::helpers::character_by_guid(ctx, character_guid).unwrap_or(character);
    }
    restore_home_and_battleground(ctx, &mut character, entry)?;
    let refused = restore_reaped_instance(ctx, &mut character, entry);
    if entry == WorldEntry::Login {
        crate::taxi::grant_starting_nodes(ctx, character_guid, character.race);
        crate::taxi::restore_at_login(ctx, &mut character);
        crate::transport::resume(ctx, &mut character);
    }
    if !crate::native::directory::owns_map(ctx, character.map_id) {
        return Err("World Shard does not own the Character map".into());
    }
    crate::corpse::restore_body(ctx, &character, entry);

    if entry == WorldEntry::Login {
        character.drunk_value = crate::drunk::sobered_offline(
            character.drunk_value,
            character.last_logout_micros,
            crate::time::now(ctx).to_micros_since_unix_epoch(),
        );
    }
    // A save during the rebuild starts from this row.
    character = chars.guid().update(character);
    let restored_form = entry == WorldEntry::Login
        && replaced.is_none()
        && crate::form::active_form(ctx, character_guid).is_some();
    let entity = world_entry_entity(ctx, &character, entry);
    let (entered_map, entered_run) = (entity.map_id, entity.instance_id);
    if entered_run != 0 {
        crate::instance::load_run(ctx, entered_map, entered_run)?;
    }
    entity.insert(ctx);
    if replaced
        .as_ref()
        .is_some_and(|old| !crate::helpers::in_same_partition(old, entered_map, entered_run))
    {
        crate::PendingCast::target_left(ctx, character_guid);
    }
    // vmangos `DungeonMap::Add` binds at login too, and on the Shard a Transfer brought it to.
    if entered_run != 0 {
        crate::raid_lockout::lock_on_entry(ctx, character_guid, entered_map, entered_run);
    }
    if entry == WorldEntry::Login {
        crate::drunk::sweep_delete_game_drunk_sobering(ctx, character_guid);
    }
    if character.drunk_value != 0 {
        crate::drunk::start_sobering(ctx, character_guid);
    }
    crate::ghost::restore(ctx, character_guid);
    crate::spell::recompute_display(ctx, character_guid);
    if entry == WorldEntry::WorldPort {
        crate::taxi::arm_taxi_flight(ctx, character_guid);
    }
    crate::mount::restore_mount_on_rebuild(ctx, character_guid);

    let opening = first_login(entry, character.played_total_secs);
    if opening {
        crate::items::grant_starter_item(ctx, character.guid)?;
    }
    if restored_form {
        crate::form::restore_default_recovery(ctx, character_guid);
    }
    let skill_start = crate::skill::SkillStart::at_login(character.first_login);
    crate::spell::spellbook::grant_createinfo_spells(
        ctx,
        character.guid,
        character.race,
        character.class,
        skill_start,
    );

    let starting = crate::skill::ensure_player_skills(
        ctx,
        character.guid,
        character.level as u32,
        character.class,
        skill_start,
    );

    crate::native::book::load_skill_slots(
        ctx,
        character_guid,
        entry == WorldEntry::Login,
        character.first_login,
        &starting,
    );
    if entry == WorldEntry::Login {
        crate::items::check_saved_slots(ctx, character_guid)?;
        crate::quest::restore_at_login(ctx, character_guid, offline_since);
    }

    restore_known_spells(ctx, character.guid, character.level, entry);
    crate::world::restore_vitals(ctx, &character);
    crate::spell::recompute_sheet(ctx, character.guid);
    if !crate::spell::scheduler::finish_delayed_resurrection(ctx, character_guid)
        && entry == WorldEntry::Login
    {
        crate::corpse::revive_ghost_without_corpse(ctx, character_guid);
    }

    character = crate::helpers::character_by_guid(ctx, character_guid).unwrap_or(character);
    let (rested, _) = crate::xp::accrue_rested_on_login(
        crate::time::now(ctx).to_micros_since_unix_epoch(),
        offline_since,
        character.rested_xp,
        &mut character.rested_fraction,
        character.level as u32,
        character.resting,
    );
    character.rested_xp = rested;
    let previous_rest_state = match entry {
        WorldEntry::Login => lyracore_shared::packing::REST_STATE_NORMAL,
        WorldEntry::WorldPort => character.rest_state,
    };
    character.rest_state = crate::rest::rest_state_after_bonus(
        previous_rest_state,
        character.rested_xp,
        character.rested_fraction,
        character.level,
    );
    character.last_logout_micros = 0;
    if character.resting {
        character.rested_since_micros = crate::time::now(ctx).to_micros_since_unix_epoch() as u64;
    }

    character.session_start_micros = crate::time::now(ctx).to_micros_since_unix_epoch() as u64;

    character.online = true;
    character.first_login = false;
    let rest_state = character.rest_state;
    chars.guid().update(character);
    if let Some(mut entity) = ctx.db.game_world_entity().guid().find(character_guid) {
        crate::instance::record_visit(ctx, &entity);
        let previous_bytes = entity.player_bytes_2;
        crate::rest::set_rest_state_byte(&mut entity, rest_state);
        let at = crate::world::position(ctx, &entity);
        let resolved_area = crate::terrain::area_at_height(ctx, entity.map_id, at.x, at.y, at.z);
        let resolved_zone = resolved_area.as_deref().map(crate::terrain::zone_of);
        let previous_zone = entity.zone_id;
        let was_resting = entity.resting;
        let previous_flags = (entity.unit_flags, entity.player_flags);
        if let Some(zone) = resolved_zone {
            entity.zone_id = zone;
            crate::rest::check_rest_state(ctx, &mut entity, resolved_area.as_deref());
        } else {
            crate::pvp::update_area(ctx, &mut entity, None);
        }
        if previous_zone != entity.zone_id
            || was_resting != entity.resting
            || previous_flags != (entity.unit_flags, entity.player_flags)
            || previous_bytes != entity.player_bytes_2
        {
            entity.update(ctx);
        }
    }
    crate::instance::reconcile_instance_removal(ctx, character_guid);
    if entry == WorldEntry::WorldPort {
        crate::creatures::restore_hunter_pet(ctx, character_guid);
        crate::creatures::current_summon::restore(ctx, character_guid);
    }
    if entry == WorldEntry::Login && refused.is_some() {
        crate::pvp::landed(ctx, character_guid);
    }
    // The login has settled the time offline.
    if let Some(entity) = ctx.db.game_world_entity().guid().find(character_guid) {
        checkpoint_entity(ctx, &entity);
    }
    crate::hooks::fire_on_login(ctx, &crate::hooks::LoginPayload { character_guid });
    Ok(LoginState {
        opening,
        loaded_durations,
    })
}

/// HandlePlayerLogin continues the taxi before LoadPet. Native login calls this
/// after self CREATE and visibility replay, when a newly built pet can send its bar.
/// An already live pet was replayed with its grant and must keep its world GUID.
pub(crate) fn resume_login(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    crate::taxi::resume_flight(ctx, guid)?;
    if !crate::taxi::is_in_flight(ctx, guid) {
        crate::creatures::restore_hunter_pet(ctx, guid);
        crate::creatures::current_summon::restore(ctx, guid);
    }
    crate::quest::reward_spell::cast_what_is_owed(ctx, guid);
    Ok(())
}

pub(crate) fn cascade_delete_character(ctx: &ReducerContext, character_guid: u64) {
    // Preserve the issued GUID floor before deleting the last row that refers to it.
    crate::auth::bump_guid_high_water(ctx, character_guid);
    crate::guild::forget_deleted_character(ctx, character_guid);
    for sweep in crate::CHARACTER_OWNED_DELETE_SWEEPS {
        sweep(ctx, character_guid);
    }

    crate::combat::disengage(ctx, character_guid);
    crate::WorldEntity::delete(ctx, character_guid);
    ctx.db.game_character().guid().delete(character_guid);
}

#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_delete_character(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if crate::native::realm_auction::pending(ctx, character_guid) {
        return Err("CHAR_AUCTION_TRANSACTION_PENDING".into());
    }
    if crate::native::realm_petition::pending(ctx, character_guid) {
        return Err("CHAR_GUILD_TRANSACTION_PENDING".into());
    }
    if crate::helpers::character_by_guid(ctx, character_guid).is_none()
        && ctx
            .db
            .game_character()
            .guid()
            .find(character_guid)
            .is_some()
    {
        return Err("CHAR_IN_TRANSIT".to_string());
    }
    crate::mail::return_before_deletion(ctx, character_guid);
    crate::mail_text::drop_character_letters(ctx, character_guid);
    crate::loot::forget_deleted_looter(ctx, character_guid);
    cascade_delete_character(ctx, character_guid);
    Ok(())
}

pub(crate) fn persisted_pending_ghost(dead: bool, player_flags: u32) -> bool {
    dead && player_flags & lyracore_shared::constants::player_flags::GHOST != 0
}

pub(crate) const RUN_SPEED_BP_1X: u32 = 10_000;

pub(crate) fn persisted_gm_playtest(
    godmode: bool,
    run_speed_mult_bp: u32,
    set_offline: bool,
) -> (bool, u32) {
    if set_offline {
        (false, RUN_SPEED_BP_1X)
    } else {
        (godmode, run_speed_mult_bp)
    }
}

/// vmangos `Player::GiveLevel` restarts Level Played Time.
pub(crate) fn restart_level_played_time(ctx: &ReducerContext, character_guid: u64) {
    if let Some(mut character) = crate::helpers::character_by_guid(ctx, character_guid) {
        character.level_played_start_secs = played_total_now(ctx, &character);
        ctx.db.game_character().guid().update(character);
    }
}

/// The stored played time plus the running World Session.
pub(crate) fn played_total_now(ctx: &ReducerContext, character: &Character) -> u32 {
    accrue_played_on_persist(
        crate::time::now(ctx).to_micros_since_unix_epoch(),
        character.session_start_micros,
        character.played_total_secs,
    )
}

fn accrue_played_on_persist(now_micros: i64, session_start_micros: u64, pool: u32) -> u32 {
    // Player::Update subtracts whole wall-clock readings, so a short session can cross a tick.
    let now_secs = now_micros.max(0) as u64 / 1_000_000;
    played_at_update(now_secs, session_start_micros, pool)
}

pub(crate) fn played_at_update(now_secs: u64, session_start_micros: u64, pool: u32) -> u32 {
    if session_start_micros == 0 {
        return pool;
    }
    let elapsed_secs = now_secs.saturating_sub(session_start_micros / 1_000_000);
    pool.saturating_add(u32::try_from(elapsed_secs).unwrap_or(u32::MAX))
}

/// Zero is a stopped clock, which only a finished login starts. A login that still builds its unit
/// and a Character without a World Session are saved too, and neither is playing.
fn next_played_span(now_micros: i64, session_start_micros: u64, keep_playing: bool) -> u64 {
    if keep_playing && session_start_micros != 0 {
        now_micros.max(0) as u64
    } else {
        0
    }
}

pub(crate) fn persist_entity(ctx: &ReducerContext, entity: &WorldEntity, set_offline: bool) {
    store_entity(ctx, entity, set_offline, false);
}

pub(crate) fn checkpoint_entity(ctx: &ReducerContext, entity: &WorldEntity) {
    store_entity(ctx, entity, false, true);
}

/// The unit columns that save the whole Character as soon as one changes: what it owns, its
/// partition, and its zone and rest. `WorldEntity::write` compares them.
pub(crate) fn owned(entity: &WorldEntity) -> impl PartialEq {
    (
        entity.money,
        entity.xp,
        entity.level,
        entity.bank_bag_slots,
        entity.dead,
        entity.player_flags & lyracore_shared::constants::player_flags::GHOST,
        entity.redemption_killer.is_some(),
        entity.map_id,
        entity.instance_id,
        entity.zone_id,
        entity.resting,
    )
}

/// Copies the whole unit, so that the saved Character is always a state it was in.
#[expect(
    clippy::disallowed_fields,
    reason = "a Character's saved position is its stored position"
)]
fn store_entity(ctx: &ReducerContext, entity: &WorldEntity, set_offline: bool, keep_playing: bool) {
    let chars = ctx.db.game_character();
    if let Some(mut c) = chars.guid().find(entity.guid) {
        let now = crate::time::now(ctx).to_micros_since_unix_epoch();
        c.saved_at_micros = now as u64;
        c.map_id = entity.map_id;
        c.x = entity.x;
        c.y = entity.y;
        c.z = entity.z;
        c.orientation = entity.orientation.rem_euclid(std::f32::consts::TAU);
        c.zone_id =
            crate::terrain::zone_id_at_height(ctx, entity.map_id, entity.x, entity.y, entity.z)
                .unwrap_or(entity.zone_id);
        c.level = entity.level as u8;
        c.xp = entity.xp;
        c.next_level_xp = entity.next_level_xp;
        c.money = entity.money;
        c.bank_bag_slots = entity.bank_bag_slots;
        // Zero means uninitialized health; pending_ghost restores a released ghost separately.
        c.health = entity.health.max(1);
        c.power = entity.own_pool().current;
        c.form_power = entity.form_pool_power();
        c.form_power_type = entity
            .reserve_pool()
            .map_or(u8::MAX, |_| entity.power_type());
        c.hidden_energy = entity
            .projected_pool(lyracore_shared::packing::power_type::ENERGY)
            .map_or(0, |pool| pool.current);

        c.death_expire_micros = entity.death_expire_micros;
        c.drunk_value = crate::drunk::drunk_value(entity);
        c.hide_equipment_flags =
            entity.player_flags & lyracore_shared::constants::player_flags::HIDE_EQUIPMENT;
        crate::pvp::save(entity, &mut c);

        c.pending_instance_id = entity.instance_id;
        c.pending_ghost = persisted_pending_ghost(entity.dead, entity.player_flags);
        let (pending_godmode, pending_speed_bp) =
            persisted_gm_playtest(entity.godmode, entity.run_speed_mult_bp, set_offline);
        c.pending_godmode = pending_godmode;
        c.pending_run_speed_mult_bp = pending_speed_bp;
        // Close the played-time span on every persist so relog cannot count it twice.
        c.played_total_secs =
            accrue_played_on_persist(now, c.session_start_micros, c.played_total_secs);
        c.session_start_micros = next_played_span(now, c.session_start_micros, keep_playing);
        c.resting = entity.resting;
        if set_offline {
            c.online = false;
            c.last_logout_micros = now as u64;
            crate::rest::materialize_on_logout(&mut c, now);
        }
        chars.guid().update(c);
        crate::transport::save(ctx, entity.guid, !entity.dead);
        crate::creatures::save_pet(ctx, entity.guid);
    }
}

/// WorldSession::LogoutPlayer saves an unbound dungeon visitor outside the run.
fn save_dungeon_exit(ctx: &ReducerContext, guid: u64) {
    use crate::{game_area_trigger, game_areatrigger_teleport};
    let Some(mut character) = crate::helpers::character_by_guid(ctx, guid) else {
        return;
    };
    let map_id = character.map_id;
    if !crate::instance::is_non_raid_dungeon_map(map_id)
        || crate::instance::bound_run(ctx, guid, map_id).is_some()
    {
        return;
    }
    let exit = ctx
        .db
        .game_map()
        .id()
        .find(map_id)
        .and_then(|map| u32::try_from(map.ghost_entrance_map).ok())
        .and_then(|outside| {
            let triggers = ctx.db.game_area_trigger();
            ctx.db
                .game_areatrigger_teleport()
                .iter()
                .filter(|portal| portal.target_map == outside)
                .filter(|portal| {
                    triggers
                        .id()
                        .find(portal.trigger_id)
                        .is_some_and(|trigger| trigger.map_id == map_id)
                })
                .min_by_key(|portal| portal.trigger_id)
        });
    if let Some(portal) = exit {
        character.map_id = portal.target_map;
        character.x = portal.x;
        character.y = portal.y;
        character.z = portal.z;
        character.orientation = portal.o;
        character.zone_id =
            crate::terrain::zone_id_at_height(ctx, portal.target_map, portal.x, portal.y, portal.z)
                .unwrap_or(0);
    } else {
        character.map_id = character.home_map;
        character.x = character.home_x;
        character.y = character.home_y;
        character.z = character.home_z;
        character.zone_id = character.home_zone;
        character.orientation = 0.0;
    }
    character.pending_instance_id = 0;
    ctx.db.game_character().guid().update(character);
}

pub(crate) fn remove_live_character(
    ctx: &ReducerContext,
    entity: WorldEntity,
    departure: CharacterDeparture,
) {
    crate::combat::death::finish_redemption(ctx, entity.guid);
    if departure == CharacterDeparture::Logout {
        crate::battleground::logged_out(ctx, entity.guid);
        // vmangos `WorldSession::LogoutPlayer` releases a dead body; an Err means it already left.
        let _ = crate::ghost::do_repop(ctx, entity.guid);
    }
    // A battleground or a release can send its leaver to another map, to rest without an entity.
    let Some(entity) = ctx.db.game_world_entity().guid().find(entity.guid) else {
        return remove_loading_character(ctx, entity.guid, departure);
    };
    // Fire logout hooks before deletion while handlers can still read the live entity.
    crate::hooks::fire_on_logout(
        ctx,
        &crate::hooks::LogoutPayload {
            character_guid: entity.guid,
        },
    );
    crate::duel::interrupt_duel_for(ctx, entity.guid);
    persist_entity(ctx, &entity, true);
    if departure == CharacterDeparture::Logout
        && (!entity.dead || !crate::ghost::save_deferred_graveyard(ctx, entity.guid))
    {
        save_dungeon_exit(ctx, entity.guid);
    }

    finish_logout(
        ctx,
        entity.guid,
        persisted_pending_ghost(entity.dead, entity.player_flags),
        departure,
        crate::time::now(ctx).to_micros_since_unix_epoch(),
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CharacterDeparture {
    Logout,
    Transfer,
    /// The Shard restarted. The Character has no unit, and left at its last save.
    Restart,
}

impl CharacterDeparture {
    /// A Transfer continues the stay elsewhere.
    fn ends_stay(self) -> bool {
        self != Self::Transfer
    }
}

/// Ends the stay of each Character that was in the world when the Shard went down, as of its last
/// save (`docs/adr/0013-volatile-tables.md` §6). A Transfer settles the Characters that it holds.
pub(crate) fn depart_at_restart(ctx: &ReducerContext) {
    use crate::package_account::game_package_account;
    let packages = ctx.db.game_package_account();
    let present: Vec<_> = ctx
        .db
        .game_character()
        .iter()
        .filter(|character| {
            // A sessionless Character is never online.
            character.online
                || (character.last_logout_micros == 0
                    && packages.account_id().find(character.account_id).is_some())
        })
        .map(|character| (character.guid, character.online))
        .filter(|&(guid, _)| !crate::transfer::is_in_transit(ctx, guid))
        .collect();
    for (guid, online) in present {
        if online {
            crate::online::world_session_ended(ctx, guid);
        }
        remove_loading_character(ctx, guid, CharacterDeparture::Restart);
        crate::native::realm_party::package::presence(ctx, guid);
        if !crate::ghost::save_deferred_graveyard(ctx, guid) {
            save_dungeon_exit(ctx, guid);
        }
    }
}

pub(crate) fn remove_loading_character(
    ctx: &ReducerContext,
    guid: u64,
    departure: CharacterDeparture,
) {
    if departure == CharacterDeparture::Logout {
        crate::battleground::logged_out(ctx, guid);
    }
    crate::hooks::fire_on_logout(
        ctx,
        &crate::hooks::LogoutPayload {
            character_guid: guid,
        },
    );
    let Some(mut character) = crate::helpers::character_by_guid(ctx, guid) else {
        return;
    };
    let left_at = match departure {
        CharacterDeparture::Restart => character.saved_at_micros as i64,
        CharacterDeparture::Logout | CharacterDeparture::Transfer => {
            crate::time::now(ctx).to_micros_since_unix_epoch()
        }
    };
    character.online = false;
    character.last_logout_micros = left_at as u64;
    character.saved_at_micros = left_at as u64;
    character.session_start_micros = 0;
    if departure.ends_stay() {
        character.pending_godmode = false;
        character.pending_run_speed_mult_bp = RUN_SPEED_BP_1X;
    }
    crate::rest::materialize_on_logout(&mut character, left_at);
    let keep_corpse = character.pending_ghost;
    ctx.db.game_character().guid().update(character);
    if departure == CharacterDeparture::Restart {
        crate::quest::restart_deadlines(ctx, guid, left_at);
        if !keep_corpse && crate::ghost::death(ctx, guid).is_some() {
            // The body of a Priest whose spirit form the restart ended.
            crate::spell::remove_auras_on_death(ctx, guid);
        }
    }
    finish_logout(ctx, guid, keep_corpse, departure, left_at);
}

fn finish_logout(
    ctx: &ReducerContext,
    guid: u64,
    keep_corpse: bool,
    departure: CharacterDeparture,
    left_at: i64,
) {
    crate::items::lifetime::pause_owner(ctx, guid, left_at);
    crate::gm::end_mode(ctx, guid);
    crate::world::end_spells_before_leaving(ctx, guid, false);
    crate::combat::disengage(ctx, guid);
    crate::trade::cancel_trade_for(ctx, guid);
    if departure.ends_stay() {
        crate::quest::share::forget_quest_shares(ctx, guid);
    }
    if !keep_corpse {
        crate::corpse::delete_resurrectable_corpse(ctx, guid);
    }
    match departure {
        CharacterDeparture::Logout => crate::spell::clear_resurrect_request_and_option(ctx, guid),
        // A logout releases the spirit, which gives up self-resurrection. A restart does not.
        CharacterDeparture::Restart => crate::ResurrectRequest::delete(ctx, guid),
        CharacterDeparture::Transfer => {}
    }
    crate::spell::break_stealth(ctx, guid);
    // A restart has taken the pet, which returns as the last save has it.
    if departure != CharacterDeparture::Restart {
        crate::creatures::despawn_pets_on_departure(ctx, guid);
    }
    if departure.ends_stay() {
        crate::honor::clear_damage_history(ctx, guid);
        crate::items::clear_buyback(ctx, guid);
        crate::spell::tables::pause_saved_auras(
            ctx,
            guid,
            spacetimedb::Timestamp::from_micros_since_unix_epoch(left_at),
        );
    }
    crate::WorldEntity::delete(ctx, guid);
    if departure.ends_stay() {
        crate::spell::cast::cooldown::save_on_logout(ctx, guid);
    }
}

#[reducer(client_disconnected)]
pub fn on_disconnect(ctx: &ReducerContext) {
    // Every call from a Peer Shard connects and disconnects as that Shard; it holds no World Session.
    if crate::peer::is_peer(ctx, ctx.sender()) {
        return;
    }
    crate::native::close(ctx);
}

#[cfg(test)]
mod tests {
    use super::{
        accrue_played_on_persist, next_played_span, owned, persisted_gm_playtest, played_at_update,
        WorldEntity, RUN_SPEED_BP_1X,
    };
    use lyracore_shared::constants::player_flags::GHOST;

    #[test]
    fn missing_race_class_start_refuses_creation_without_trying_human_warrior() {
        let result = super::starting_position(2, 3, |key| {
            assert_eq!(key, super::packed_race_class_id(2, 3) as u16);
            None
        });
        assert!(matches!(
            result,
            Err(super::CreateCharacterRefusal::InvalidRaceClass)
        ));
    }

    #[test]
    fn gm_playtest_state_carries_across_a_map_change_and_resets_on_a_real_logout() {
        assert_eq!(
            persisted_gm_playtest(true, 30_000, false),
            (true, 30_000),
            "a cross-map hop carries godmode and the speed multiplier"
        );
        assert_eq!(
            persisted_gm_playtest(true, 30_000, true),
            (false, RUN_SPEED_BP_1X),
            "a real logout resets GM playtest state to off / 1x"
        );
        assert_eq!(
            persisted_gm_playtest(false, RUN_SPEED_BP_1X, false),
            (false, RUN_SPEED_BP_1X)
        );
    }

    #[test]
    fn a_world_port_does_not_earn_offline_rest_during_handoff() {
        use super::WorldEntry;
        let logout = 1_000_000;
        let now = 28_801_000_000;
        let rest = |entry: WorldEntry| {
            crate::xp::accrue_rested_on_login(
                now,
                entry.offline_since(logout),
                3,
                &mut 0.0,
                1,
                true,
            )
        };
        assert_eq!(rest(WorldEntry::WorldPort), (3, false));
        assert_eq!(rest(WorldEntry::Login), (13, true));
    }

    #[test]
    fn opening_requires_a_login_with_zero_played_time() {
        use super::{first_login, WorldEntry};
        assert!(first_login(WorldEntry::Login, 0));
        assert!(!first_login(WorldEntry::Login, 1));
        assert!(!first_login(WorldEntry::WorldPort, 0));
    }

    #[test]
    fn the_seeded_warrior_home_needs_its_map_even_with_valid_coordinates() {
        use lyracore_shared::constants::start_human_warrior as start;

        assert!(!super::valid_home(None, start::X, start::Y, start::Z));
        assert!(super::valid_home(Some(0), start::X, start::Y, start::Z));
    }

    #[test]
    fn home_requires_a_continent_and_valid_coordinates() {
        use super::valid_home;
        assert!(valid_home(Some(0), 0.0, -100.0, 42.0));
        for map in [None, Some(1), Some(2), Some(3)] {
            assert!(!valid_home(map, 0.0, 0.0, 0.0));
        }
        assert!(!valid_home(Some(0), 18_000.0, 0.0, 0.0));
        assert!(!valid_home(Some(0), 0.0, f32::NAN, 0.0));
        assert!(!valid_home(Some(0), 0.0, 0.0, f32::INFINITY));
    }

    #[test]
    fn played_query_waits_for_the_first_player_update_in_the_new_second() {
        assert_eq!(played_at_update(1, 1_999_999, 42), 42);
        assert_eq!(played_at_update(2, 1_999_999, 42), 43);
        assert_eq!(played_at_update(2, 0, 43), 43);
    }

    #[test]
    fn played_time_counts_crossed_second_boundaries() {
        assert_eq!(accrue_played_on_persist(2_000_000, 1_999_999, 42), 43);
        assert_eq!(accrue_played_on_persist(1_999_999, 1_000_001, 42), 42);
        assert_eq!(accrue_played_on_persist(1_999_999, 2_000_000, 42), 42);
        assert_eq!(accrue_played_on_persist(-1, 2_000_000, 42), 42);
        assert_eq!(accrue_played_on_persist(i64::MAX, 1, 42), u32::MAX);
    }

    #[test]
    fn a_save_continues_a_running_clock_and_starts_none() {
        let (login, save, restart) = (1_000_000, 61_000_000, 3_661_000_000);
        assert_eq!(next_played_span(save, login, true), save as u64);
        assert_eq!(next_played_span(save, login, false), 0);

        let stopped = next_played_span(save, 0, true);
        assert_eq!(accrue_played_on_persist(restart, stopped, 0), 0);
    }

    #[test]
    fn accrue_played_folds_elapsed_whole_seconds_into_the_pool() {
        assert_eq!(accrue_played_on_persist(5_000_000, 0, 42), 42);
        let now = 1_000_090_500_000_i64;
        let session_start = 1_000_000_000_000_u64;
        assert_eq!(accrue_played_on_persist(now, session_start, 10), 100);
        assert_eq!(accrue_played_on_persist(1_000_000_500, 1_000_000_000, 0), 0);
    }

    #[test]
    fn every_unit_column_of_a_character_is_owned_saved_or_derived() {
        // A new `WorldEntity` column fails to compile here until it has a place: ADR 0013 section 6.
        let WorldEntity {
            // `owned` lists these, and a change to one saves the Character at once.
            money,
            xp,
            level,
            bank_bag_slots,
            dead,
            player_flags,
            redemption_killer,
            map_id,
            instance_id,
            zone_id,
            resting,
            // `store_entity` copies what these hold. The Transport seat follows `movement_flags`.
            x: _,
            y: _,
            z: _,
            orientation: _,
            movement_flags: _,
            next_level_xp: _,
            health: _,
            power: _,
            unit_bytes_0: _,
            reserve_power: _,
            reserve_power_type: _,
            hidden_energy: _,
            death_expire_micros: _,
            player_bytes_3: _,
            unit_flags: _,
            godmode: _,
            run_speed_mult_bp: _,
            // World entry builds these again, or they have no meaning without the unit.
            guid: _,
            owner_identity: _,
            account_id: _,
            grid_x: _,
            grid_y: _,
            last_move_ms: _,
            type_mask: _,
            entry: _,
            scale_x: _,
            max_health: _,
            max_power: _,
            faction_template: _,
            display_id: _,
            native_display_id: _,
            base_attack_time_ms: _,
            dynamic_flags: _,
            player_bytes: _,
            player_bytes_2: _,
            target_guid: _,
            unit_bytes_1: _,
            strength: _,
            agility: _,
            stamina: _,
            intellect: _,
            spirit: _,
            npc_flags: _,
            armor: _,
            leg_ends_ms: _,
            wp_target: _,
            combat_until_ms: _,
            pickpocketed: _,
            next_swing_spell: _,
            overpower_until_ms: _,
            revenge_until_ms: _,
            stance: _,
            owner_guid: _,
            skinned: _,
            mana_regen_paused_until_ms: _,
            cell: _,
            sheet_str_bonus: _,
            sheet_agi_bonus: _,
            sheet_sta_bonus: _,
            sheet_int_bonus: _,
            sheet_spi_bonus: _,
            sheet_ap_base: _,
            sheet_ap_mods: _,
            sheet_dmg_min: _,
            sheet_dmg_max: _,
            sheet_crit_bp: _,
            unit_bytes_2: _,
            mount_display_id: _,
            sheet_ranged_ap: _,
            sheet_ranged_dmg_min: _,
            sheet_ranged_dmg_max: _,
            regeneration_pending: _,
            combat_active: _,
            simulation_indexed: _,
            sheet_ap_modifiers: _,
            sheet_ranged_ap_modifiers: _,
            sheet_ranged_dmg_min_fraction: _,
            sheet_ranged_dmg_max_fraction: _,
            sheet_ranged_crit_bp: _,
            reserve_max_power: _,
            sheet_ap_multiplier: _,
            sheet_ranged_ap_multiplier: _,
            swing_time_ms: _,
            off_hand_swing_time_ms: _,
            emote_state: _,
            melee_school: _,
            traits: _,
            ranged_swing_time_ms: _,
            defense_target: _,
            hunter_parry_target: _,
            hunter_parry_until_ms: _,
            visibility_milliyards: _,
            gm_chat: _,
            gm_invisible: _,
            aura_state: _,
            no_kill_reward: _,
            undetectable_until_ms: _,
            world_entry_micros: _,
            sheet_track_resources: _,
            sheet_block_pct: _,
            sheet_dodge_pct: _,
            sheet_parry_pct: _,
            sheet_dmg_min_fraction: _,
            sheet_dmg_max_fraction: _,
            sheet_track_creatures: _,
            charm_pet_number: _,
            charm_name_timestamp: _,
            sheet_scaled_stats: _,
            sheet_crit_pct: _,
            sheet_ranged_crit_pct: _,
            mana_regen_channel: _,
            sheet_details: _,
            main_hand_base_cleared: _,
            movement_received_micros: _,
        } = WorldEntity::blank(1, 0, 0, [0.0; 4]);

        let unit = WorldEntity::blank(1, 0, 0, [0.0; 4]);
        for change in [
            WorldEntity {
                money: money + 1,
                ..unit.clone()
            },
            WorldEntity {
                xp: xp + 1,
                ..unit.clone()
            },
            WorldEntity {
                level: level + 1,
                ..unit.clone()
            },
            WorldEntity {
                bank_bag_slots: bank_bag_slots + 1,
                ..unit.clone()
            },
            WorldEntity {
                dead: !dead,
                ..unit.clone()
            },
            WorldEntity {
                player_flags: player_flags | GHOST,
                ..unit.clone()
            },
            WorldEntity {
                redemption_killer: redemption_killer.xor(Some(9)),
                ..unit.clone()
            },
            WorldEntity {
                map_id: map_id + 1,
                ..unit.clone()
            },
            WorldEntity {
                instance_id: instance_id + 1,
                ..unit.clone()
            },
            WorldEntity {
                zone_id: zone_id + 1,
                ..unit.clone()
            },
            WorldEntity {
                resting: !resting,
                ..unit.clone()
            },
        ] {
            assert!(owned(&change) != owned(&unit));
        }
        assert!(
            owned(&WorldEntity {
                health: unit.health + 1,
                ..unit.clone()
            }) == owned(&unit)
        );
    }
}

impl LocalCharacterName {
    pub(crate) fn renamed(&mut self, name: &str) {
        self.folded = name.to_lowercase();
        self.needs_gm_review = true;
    }
}

#[test]
fn a_rename_marks_the_new_spelling_for_review_without_reordering_the_character() {
    let mut row = LocalCharacterName {
        character_guid: 12,
        folded: "former".into(),
        created_micros: 10,
        needs_gm_review: false,
    };
    row.renamed("Newname");
    assert_eq!(row.folded, "newname");
    assert!(row.needs_gm_review);
    assert_eq!(row.created_micros, 10);
}
