use lyracore_protocol::codec;
use lyracore_protocol::messages::vanilla::opcodes::{ClientOpcodeMessage, ServerOpcodeMessage};
use spacetimedb::{reducer, table, ConnectionId, ReducerContext, Table};

use crate::aoi::{game_aoi_grant, AoiGrant, GAME_OBJECT, TRANSPORT};
use crate::character::{game_character_login_redirect, CharacterDeparture, LoginRedirect};
use crate::game_world_entity;

use super::{
    game_native_player, game_native_world_connection, NativeActive, NativePlayer,
    NativeWorldConnection, NativeWorldState, Rollback, Unhandled,
};

#[table(accessor = game_native_world_settings)]
pub struct NativeWorldSettings {
    #[primary_key]
    pub id: u8,
    pub motd: String,
    pub skip_cinematics: bool,
    pub instant_logout: u8,
    pub force_logout_delay: bool,
}

crate::outside_table_catalog!(game_native_world_settings);

pub(super) fn settings(ctx: &ReducerContext) -> NativeWorldSettings {
    ctx.db
        .game_native_world_settings()
        .id()
        .find(0)
        .unwrap_or_else(|| NativeWorldSettings {
            id: 0,
            motd: super::chat::configured_motd(ctx),
            skip_cinematics: false,
            instant_logout: 1,
            force_logout_delay: true,
        })
}

/// Apply the same settings to each World Shard serving the Realm.
#[reducer]
pub fn native_set_world_settings(
    ctx: &ReducerContext,
    motd: String,
    skip_cinematics: bool,
    instant_logout: u8,
    force_logout_delay: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if motd.contains('\0') {
        return Err("MOTD must contain no NUL".into());
    }
    for line in motd_lines(&motd) {
        lyracore_protocol::world::encode(&motd_packet(line)).map_err(|error| error.to_string())?;
    }
    let table = ctx.db.game_native_world_settings();
    let row = NativeWorldSettings {
        id: 0,
        motd,
        skip_cinematics,
        instant_logout,
        force_logout_delay,
    };
    if table.id().find(0).is_some() {
        table.id().update(row);
    } else {
        table.insert(row);
    }
    Ok(())
}

fn motd_lines(motd: &str) -> impl Iterator<Item = &str> {
    motd.split('@').filter(|line| !line.is_empty())
}

fn motd_packet(line: &str) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(codec::build_gm_system_message(line.into())))
}

pub(super) fn login_guid(body: &[u8]) -> Result<u64, &'static str> {
    let guid = u64::from_le_bytes(
        body.try_into()
            .map_err(|_| "invalid character login packet")?,
    );
    // ObjectGuid::ClampPlayerGuid masks only HIGHGUID_PLAYER.
    Ok(if guid >> 48 == 0 {
        guid & u64::from(u32::MAX)
    } else {
        guid
    })
}

pub(super) fn login(
    ctx: &ReducerContext,
    connection: NativeWorldConnection,
    body: &[u8],
) -> Result<(), Rollback> {
    enter(ctx, connection, body).map_err(|cause| {
        Rollback::reply(
            ServerOpcodeMessage::SMSG_CHARACTER_LOGIN_FAILED(codec::build_character_login_failed()),
            cause,
        )
    })
}

fn enter(
    ctx: &ReducerContext,
    connection: NativeWorldConnection,
    body: &[u8],
) -> Result<(), String> {
    let NativeWorldState::CharacterSelection { account_id } = connection.state else {
        return Err("character login requires character selection".into());
    };
    let guid = login_guid(body)?;
    enter_character(
        ctx,
        connection,
        account_id,
        guid,
        crate::character::WorldEntry::Login,
        0,
        None,
    )
}

// None means the failure reply and the rename flag must commit together.
fn entry_account(
    ctx: &ReducerContext,
    connection: &NativeWorldConnection,
    account_id: u64,
    guid: u64,
    entry: crate::character::WorldEntry,
) -> Result<Option<std::rc::Rc<crate::Account>>, String> {
    let account = super::current_account(ctx, connection, account_id)?;
    account
        .identity
        .ok_or("Account has no authenticated identity")?;
    let character =
        crate::helpers::character_by_guid(ctx, guid).ok_or("Character no longer exists")?;
    if character.account_id != account_id || account.banned {
        return Err("Account cannot log in this Character".into());
    }
    // Split Realms check on the owning World Shard before accepting the handoff.
    if entry == crate::character::WorldEntry::Login
        && crate::peer::realm_shard(ctx).is_none()
        && super::name_policy::requires_rename(ctx, &character, account.gm_level)
    {
        // Returning an error here would roll back the flag along with the login.
        super::name_policy::mark_for_rename(ctx, character);
        super::send(
            ctx,
            connection.connection_id,
            ServerOpcodeMessage::SMSG_CHARACTER_LOGIN_FAILED(codec::build_character_login_failed()),
            false,
        )?;
        return Ok(None);
    }
    Ok(Some(account))
}

// Player::UpdateZone skips an unresolved zone and sends initial states and weather only on change.
fn entered_new_zone(previous: Option<u32>, zone: u32) -> bool {
    zone != 0 && previous != Some(zone)
}

/// A rejected dungeon login has no live entity. Reserve the session and let the
/// normal World Port acknowledgement perform any cross-Shard Transfer.
pub(super) fn redirect_login(
    ctx: &ReducerContext,
    connection: &NativeWorldConnection,
    character: crate::Character,
    origin: super::teleport::NativeTeleportOrigin,
    refusal: crate::instance::EntryRefusal,
) -> Result<(), String> {
    use crate::game_character;
    use lyracore_protocol::messages::vanilla::{Map, Vector3d, SMSG_LOGIN_VERIFY_WORLD};
    let guid = character.guid;
    let account_id = character.account_id;
    let id = connection.connection_id;
    let verify = SMSG_LOGIN_VERIFY_WORLD {
        map: Map::try_from(origin.map_id).map_err(|_| "unknown login map")?,
        position: Vector3d {
            x: origin.x,
            y: origin.y,
            z: origin.z,
        },
        orientation: origin.orientation,
    };
    let load = redirect_packets(
        refusal,
        character.map_id,
        [character.x, character.y, character.z, character.orientation],
    )?;
    if let Some(previous) = ctx.db.game_native_player().account_id().find(account_id) {
        super::disconnect(ctx, previous.connection_id);
    }
    ctx.db.game_character().guid().update(character);
    ctx.db
        .game_character_login_redirect()
        .insert(LoginRedirect {
            character_guid: guid,
        });
    crate::items::begin_buyback_session(ctx, guid);
    open_world_session(
        ctx,
        connection.clone(),
        NativeActive {
            account_id,
            character_guid: guid,
        },
        0,
        origin.zone_id,
        false,
        false,
    );
    let mut player = super::world_session(ctx, guid).ok_or("missing redirect session")?;
    player.teleport_origin = Some(origin);
    player.teleport = Some(super::teleport::NativeTeleport::WorldPort);
    player.teleport_started_micros = crate::time::now(ctx).to_micros_since_unix_epoch();
    player.update(ctx);
    super::send(
        ctx,
        id,
        ServerOpcodeMessage::SMSG_LOGIN_VERIFY_WORLD(Box::new(verify)),
        false,
    )?;
    for packet in load {
        super::send_raw(ctx, id, packet.opcode, packet.body, false);
    }
    super::teleport::saved_instances(ctx, id, guid);
    Ok(())
}

fn redirect_packets(
    refusal: crate::instance::EntryRefusal,
    map_id: u32,
    [x, y, z, o]: [f32; 4],
) -> Result<[lyracore_protocol::world::Packet; 4], String> {
    let reason = super::instance::abort_reason(refusal).ok_or("invalid login refusal")?;
    let (opcode, body) = codec::build_transfer_aborted(reason);
    let [pending, new_world] =
        codec::build_cross_map_teleport(map_id, x, y, z, o, None).map_err(|err| err.to_string())?;
    Ok([
        lyracore_protocol::world::Packet { opcode, body },
        super::bounded(ServerOpcodeMessage::SMSG_CANCEL_COMBAT),
        super::bounded(pending),
        super::bounded(new_world),
    ])
}

fn resumed_login(entry: crate::character::WorldEntry, pending: bool) -> bool {
    pending && entry == crate::character::WorldEntry::WorldPort
}

fn send_login_sequence(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    character: &crate::Character,
    entity: &codec::EntityView,
    entry: crate::character::WorldEntry,
    redirect: bool,
    loaded_durations: &[(u64, u32)],
) -> Result<(), String> {
    let account_id = character.account_id;
    let guid = entity.guid;
    let mut learned = crate::spell::active_spells(ctx, guid);
    if entry == crate::character::WorldEntry::Login {
        super::book::order_proficiencies(ctx, guid, character.first_login, &mut learned);
    }
    let reputations = crate::reputation::initial_factions(
        ctx,
        guid,
        entry == crate::character::WorldEntry::Login,
    );
    let actions =
        crate::action_bar::saved_actions(ctx, guid, entry == crate::character::WorldEntry::Login);
    let mut messages = codec::login_sequence_messages(
        entity,
        &learned,
        &reputations,
        &actions,
        match entry {
            crate::character::WorldEntry::Login => codec::WorldEntry::FreshLogin,
            crate::character::WorldEntry::WorldPort => codec::WorldEntry::WorldPort,
        },
        crate::time::now_secs(ctx),
    )
    .map_err(|error| error.to_string())?;
    let ranks = crate::reputation::ashbringer::ranks(ctx, guid);
    if !ranks.is_empty() {
        messages.push(super::reputation::reaction_message(ranks));
    }
    for mut message in messages {
        if let ServerOpcodeMessage::SMSG_LOGIN_VERIFY_WORLD(verify) = &mut message {
            // AddItemDurations sends during inventory load, after proficiency
            // grants. SendItemDurations repeats surviving timers after map entry.
            for &(item, seconds) in loaded_durations {
                super::send(ctx, connection_id, duration_message(item, seconds), false)?;
            }
            if redirect {
                continue;
            }
            // CharacterHandler::HandlePlayerLoginOpcode verifies deck-relative
            // coordinates. The living CREATE still carries both coordinate frames.
            if entity.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0 {
                if let Some((rider, _)) =
                    crate::transport::elevator_on_map(ctx, guid, entity.map_id, entity.instance_id)
                {
                    verify.position.x = rider.x;
                    verify.position.y = rider.y;
                    verify.position.z = rider.z;
                    verify.orientation = rider.orientation;
                }
            }
        }
        if let ServerOpcodeMessage::SMSG_INITIAL_SPELLS(book) = &mut message {
            book.cooldowns = super::book::cooldowns(ctx, guid);
        }
        if let ServerOpcodeMessage::SMSG_TUTORIAL_FLAGS(tutorials) = &mut message {
            tutorials.tutorial_data = crate::tutorial::flags(ctx, account_id);
        }
        if let ServerOpcodeMessage::SMSG_ACCOUNT_DATA_TIMES(times) = &mut message {
            times.data = crate::account_data::digests(ctx, guid);
        }
        let account_times = matches!(message, ServerOpcodeMessage::SMSG_ACCOUNT_DATA_TIMES(_));
        super::send(ctx, connection_id, message, false)?;
        if account_times {
            // CharacterHandler.cpp:524-551, before the pre-map spellbook and action bars.
            super::social::login_lists(ctx, connection_id, account_id, guid)?;
            for line in motd_lines(&settings(ctx).motd) {
                super::send(ctx, connection_id, motd_packet(line), false)?;
            }
            super::guild::presence(ctx, guid, Some(connection_id));
            super::death::login_delay(ctx, connection_id, guid);
        }
    }
    Ok(())
}

fn player_descriptor(
    ctx: &ReducerContext,
    live: &crate::WorldEntity,
    entity: &codec::EntityView,
    items: &[codec::ItemInstanceView],
    sheet: &codec::SheetStatsValues,
    projection: super::view::QuestProjection,
    field_bytes: codec::PlayerFieldBytes,
) -> Result<codec::ObjectCreate, String> {
    let guid = live.guid;
    let skills = super::book::skills(ctx, guid);
    let quests = super::view::quests(ctx, guid, projection);
    let mut self_create = codec::build_self_create_object(
        entity,
        &super::view::defence(ctx, live),
        super::book::unspent_talent_points(ctx, guid, live.level),
        items,
        &skills,
        &quests,
    )
    .map_err(|error| error.to_string())?;
    codec::set_create_explored_zones(
        &mut self_create,
        &super::progression::explored_words(ctx, guid),
    );
    let auras: Vec<_> = crate::spell::auras_on(ctx, guid).collect();
    let resistances = crate::modifiers::resistance_values(ctx, live, &auras);
    codec::set_create_defence_details(
        &mut self_create,
        super::view::base_pools(ctx, live),
        &resistances,
    );
    codec::set_create_sheet_stats(&mut self_create, sheet);
    codec::set_create_damage_bonuses(
        &mut self_create,
        &crate::spell::bonuses::damage_fields(ctx, guid),
    );
    codec::set_create_power_costs(
        &mut self_create,
        &crate::spell::power_cost_fields(ctx, guid),
    );
    codec::set_create_honor(
        &mut self_create,
        &crate::honor::view(ctx, guid),
        field_bytes,
    );
    codec::set_create_offhand_damage(&mut self_create, super::view::offhand_damage(ctx, live));
    if let Some((flag, team)) = super::duel::player_fields(ctx, guid, guid) {
        codec::set_create_duel(&mut self_create, flag, team);
    }
    let ammo = crate::client_state::ammo(ctx, guid);
    if ammo != 0 {
        codec::set_create_ammo(&mut self_create, ammo);
    }
    Ok(self_create)
}

pub(crate) fn unit_descriptor(
    ctx: &ReducerContext,
    unit: &crate::WorldEntity,
) -> Option<codec::ObjectCreate> {
    let entity = super::view::entity(ctx, unit);
    if unit.is_player() {
        return player_descriptor(
            ctx,
            unit,
            &entity,
            &super::view::items(ctx, unit.guid),
            &super::view::sheet_stats(unit),
            super::view::QuestProjection::Live,
            super::logout::held_player_field_bytes(ctx, unit.guid),
        )
        .ok();
    }
    let mut create = codec::build_peer_create_object(&entity, &[]).ok()?;
    codec::set_create_charm_identity(
        &mut create,
        unit.charm_pet_number,
        unit.charm_name_timestamp,
    );
    if crate::creatures::pet_power::is_character_pet(unit) {
        codec::apply_pet_sheet(&mut create, &super::pet::sheet_view(ctx, unit));
    }
    use crate::creatures::eventai::mobility::game_creature_ai_summon_origin;
    if let Some(origin) = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(unit.guid)
    {
        codec::set_summon_creator(&mut create, origin.creator_guid, origin.created_by_spell);
    }
    Some(create)
}

// Map::SendInitTransports excludes the rider's own transport. Map::SendInitSelf
// creates that one immediately before the owner, then local visibility follows.
#[derive(Default)]
struct EntryGrants {
    transports: Vec<AoiGrant>,
    carrier: Option<AoiGrant>,
    local: Vec<AoiGrant>,
}

fn entry_grants(grants: impl Iterator<Item = AoiGrant>, riding: Option<(u8, u64)>) -> EntryGrants {
    let mut entry = EntryGrants::default();
    for grant in grants {
        if grant.layer != TRANSPORT && !grant.elevator {
            entry.local.push(grant);
        } else if riding == Some((grant.layer, grant.entity_guid)) {
            entry.carrier = Some(grant);
        } else {
            entry.transports.push(grant);
        }
    }
    entry
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep the character entry packet sequence in delivery order"
)]
pub(super) fn enter_character(
    ctx: &ReducerContext,
    connection: NativeWorldConnection,
    account_id: u64,
    guid: u64,
    entry: crate::character::WorldEntry,
    teleport_counter: u32,
    previous_zone: Option<u32>,
) -> Result<(), String> {
    let _reads = crate::pass::hold_reads();
    let _recipients = crate::native::hold_recipients();
    let _ranks = crate::spell::spellbook::hold_ranks();
    let Some(account) = entry_account(ctx, &connection, account_id, guid, entry)? else {
        return Ok(());
    };
    let reconnect = entry == crate::character::WorldEntry::Login
        && ctx.db.game_world_entity().guid().find(guid).is_some();
    super::logout::finish_disconnected(ctx, account_id);
    let redirect = resumed_login(
        entry,
        ctx.db
            .game_character_login_redirect()
            .character_guid()
            .delete(guid),
    );
    let entry = if redirect {
        crate::character::WorldEntry::Login
    } else {
        entry
    };
    // Resolve the latest Realm membership before checking the saved dungeon bind.
    super::realm_party::restore(ctx, guid);
    // A reaped Instance sends the Character to a map this Shard may not own.
    let reaped =
        super::instance_shard::return_from_reaped(ctx, &connection, guid, entry, teleport_counter)?;
    if matches!(
        reaped,
        super::instance_shard::ReapedReturn::Departed
            | super::instance_shard::ReapedReturn::Redirected
    ) {
        return Ok(());
    }
    let character =
        crate::helpers::character_by_guid(ctx, guid).ok_or("Character no longer exists")?;
    if !super::directory::owns_map(ctx, character.map_id) {
        return Err("World Shard does not own the Character map".into());
    }
    // `game_native_player.account_id` is unique: an Account holds one World Session.
    if let Some(previous) = ctx.db.game_native_player().account_id().find(account_id) {
        super::disconnect(ctx, previous.connection_id);
    }
    let login = crate::character::apply_player_login(ctx, &account, guid, entry)?;
    if redirect {
        crate::pvp::landed(ctx, guid);
    }
    super::instance_shard::arrived(ctx, guid, character.map_id, character.pending_instance_id);
    crate::aoi::enter_viewer(ctx, guid)?;
    // HandlePlayerLogin starts the cinematic before Map::Add. Unit::AddToWorld
    // notifies nearby AI immediately, but IsTargetableBy excludes viewers.
    let cinematic = login
        .opening
        .then_some(character.race)
        .filter(|_| !settings(ctx).skip_cinematics)
        .and_then(codec::opening_cinematic);
    if cinematic.is_none() {
        crate::creatures::cycle::character_arrived(ctx, guid);
    }
    let live = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .ok_or("world entry did not create a player")?;
    let mut entity = super::view::entity(ctx, &live);
    super::taxi::create_spline(ctx, guid, &mut entity);
    let items = super::view::items(ctx, guid);
    send_login_sequence(
        ctx,
        connection.connection_id,
        &character,
        &entity,
        entry,
        redirect,
        &login.loaded_durations,
    )?;
    if let Some(sequence) = cinematic {
        let (opcode, body) = codec::build_trigger_cinematic(sequence);
        super::send_raw(ctx, connection.connection_id, opcode, body, false);
    }
    // A ghost may have crossed maps on release. Use the corpse's map on login.
    let release_timer = live.dead
        && crate::corpse::resurrectable_corpse_map(ctx, guid).map_or_else(
            || crate::ghost::death(ctx, guid).is_some_and(|row| row.release_at.is_some()),
            |map| !crate::instance::is_instanceable(ctx, map),
        );
    let mut sheet = super::view::sheet_stats(&live);
    if entry == crate::character::WorldEntry::Login && !reconnect {
        sheet.ranged_attack_time_ms = crate::combat::login_ranged_time(ctx, &live);
    }
    let mut self_create = player_descriptor(
        ctx,
        &live,
        &entity,
        &items,
        &sheet,
        if entry == crate::character::WorldEntry::Login {
            super::view::QuestProjection::Login
        } else {
            super::view::QuestProjection::Live
        },
        codec::PlayerFieldBytes {
            aura_flags: super::aura::fields::private_flags(crate::spell::auras_on(ctx, guid)),
            track_stealthed: crate::spell::auras_on(ctx, guid)
                .any(|a| super::aura::tracks_hidden(&a)),
            release_timer,
            ..Default::default()
        },
    )?;
    self_create.set_freshness(codec::CreateFreshness::Known);
    use crate::transport::game_elevator_passenger;
    let riding = crate::transport::passenger(ctx, guid)
        .map(|p| (TRANSPORT, crate::transport::guid(p.transport_entry)))
        .or_else(|| {
            ctx.db
                .game_elevator_passenger()
                .character_guid()
                .find(guid)
                .map(|p| (GAME_OBJECT, p.elevator))
        });
    let EntryGrants {
        transports,
        carrier,
        local,
    } = entry_grants(ctx.db.game_aoi_grant().by_viewer().filter(guid), riding);
    for grant in transports {
        super::visibility::create(ctx, connection.connection_id, &grant, false, Some(entry));
    }
    let carrier_sent = carrier.as_ref().is_some_and(|grant| {
        super::visibility::create(ctx, connection.connection_id, grant, false, Some(entry))
    });
    if carrier_sent {
        if let Some(movement) = super::transport::passenger_movement(ctx, &live) {
            self_create
                .set_passenger_movement(&movement)
                .map_err(|error| error.to_string())?;
        }
    } else if matches!(riding, Some((GAME_OBJECT, _))) {
        crate::transport::dismount_elevator(ctx, guid);
    }
    // Player::BuildCreateUpdateBlockForPlayer builds the inventory and owner together.
    // Put a bag's contents next to its slot, independent of item allocation order.
    let mut ordered: Vec<_> = items.iter().collect();
    ordered.sort_by_cached_key(|item| {
        let bag = item
            .contained_guid
            .and_then(|id| items.iter().find(|i| i.guid == id));
        let parent = bag.unwrap_or(item);
        (parent.bank_position, parent.slot, bag.map(|_| item.slot))
    });
    let mut update = codec::UpdateObject::new();
    for item in ordered {
        update = update.create(&codec::build_inventory_item_create(item, &items));
    }
    let packet = update.create(&self_create).packet();
    super::send_raw(
        ctx,
        connection.connection_id,
        packet.opcode,
        packet.body,
        false,
    );
    if entry == crate::character::WorldEntry::WorldPort {
        replay_item_details(ctx, connection.connection_id, &items)?;
    }
    let connection_id = connection.connection_id;
    open_world_session(
        ctx,
        connection,
        NativeActive {
            account_id,
            character_guid: guid,
        },
        teleport_counter,
        entity.zone_id,
        release_timer,
        cinematic.is_some(),
    );
    if let Some(sequence) = cinematic {
        super::environment::start_camera(ctx, connection_id, guid, sequence);
    }

    if entry == crate::character::WorldEntry::Login {
        if crate::peer::realm_shard(ctx).is_none() {
            super::chat::begin_whispers(ctx, guid, account.gm_level);
        }
        crate::xp::clear_personal_rate(ctx, guid);
        super::motion_permit::login(ctx, connection_id);
    }

    // Relays find the Character through its `game_native_player` row, so they follow its insert.
    super::visibility::with_rosters(ctx, local.len() > 1, || {
        for grant in local {
            super::visibility::create(ctx, connection_id, &grant, false, Some(entry));
        }
    });
    if entry == crate::character::WorldEntry::Login {
        // SendInitialPacketsAfterAddToMap follows local visibility.
        // Player::UpdateZone uses the zone at the landing point, never a
        // saved zone from before a teleport into unmapped terrain.
        use crate::game_area;
        let at = crate::world::position(ctx, &live);
        if crate::terrain::zone_id_at_height(ctx, live.map_id, at.x, at.y, at.z).is_some_and(
            |zone| {
                zone != 0 && zone == live.zone_id && ctx.db.game_area().id().find(zone).is_some()
            },
        ) {
            super::environment::enter_zone(ctx, connection_id, &live);
        }
        replay_item_details(ctx, connection_id, &items)?;
        crate::character::resume_login(ctx, guid)?;
    } else {
        // HandleMoveWorldportAckOpcode joins the raid before UpdateZone sends world states.
        super::battleground::enter(ctx, guid, entry);
        if entered_new_zone(previous_zone, live.zone_id) {
            super::environment::enter_zone(ctx, connection_id, &live);
        }
        // HandleMoveWorldportAckOpcode processes delayed Honorless Target only
        // after the destination CREATEs, battleground raid and UpdateZone.
        crate::pvp::landed(ctx, guid);
        crate::quest::reward_spell::cast_what_is_owed(ctx, guid);
    }
    if carrier.is_none() {
        crate::transport::rejoin(ctx, guid);
    }
    crate::breath::update_environment(ctx, &live);
    replay_features(ctx, connection_id, account_id, guid, entry)?;
    if reconnect {
        crate::loot::rolls::reconnect(ctx, guid);
    }
    super::play_time::enter(ctx, account_id);
    crate::pvp::plaguelands::enter(ctx, &live);
    crate::pvp::silithyst::enter(ctx, &live);
    // vmangos `SendInitialPacketsAfterAddToMap` defaults `login` to true, so the World Port ack
    // casts LOGINEFFECT as a login does.
    let go = super::bounded(ServerOpcodeMessage::SMSG_SPELL_GO(Box::new(
        codec::build_login_effect_go(guid),
    )));
    super::visibility::broadcast(ctx, guid, go.opcode, go.body, false);
    if sheet.ranged_attack_time_ms != live.ranged_swing_time_ms {
        use codec::update_mask::{idx, UpdateMaskValues};
        let mut fields = UpdateMaskValues::new();
        fields.set_u32(idx::UNIT_RANGEDATTACKTIME, live.ranged_swing_time_ms);
        let (opcode, body) = codec::build_values_update_raw(guid, &fields);
        super::send_raw(ctx, connection_id, opcode, body, false);
    }
    if entry == crate::character::WorldEntry::WorldPort && crate::auth::mac_client(ctx, account_id)
    {
        if let Some(movement) = super::transport::passenger_movement(ctx, &live) {
            let packet = passenger_heartbeat(guid, &movement);
            super::send_raw(ctx, connection_id, packet.opcode, packet.body, false);
        }
    }
    if reaped == super::instance_shard::ReapedReturn::Refuge {
        super::teleport::too_large_to_travel(ctx, guid);
    }
    Ok(())
}

fn passenger_heartbeat(guid: u64, movement: &[u8]) -> lyracore_protocol::world::Packet {
    let mut body = Vec::with_capacity(movement.len() + 9);
    codec::write_packed_guid_u64(&mut body, guid);
    body.extend_from_slice(movement);
    lyracore_protocol::world::Packet {
        opcode: lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT as u16,
        body,
    }
}

fn camera_reset(
    flags: u32,
    bytes: u32,
    mac: impl FnOnce() -> bool,
) -> Option<lyracore_protocol::world::Packet> {
    if flags & lyracore_shared::movement_flags::ON_TRANSPORT == 0 || !mac() {
        return None;
    }
    let state = (bytes as u8).try_into().ok()?;
    Some(super::bounded(ServerOpcodeMessage::SMSG_STANDSTATE_UPDATE(
        codec::build_stand_state_update(state),
    )))
}

fn open_world_session(
    ctx: &ReducerContext,
    connection: NativeWorldConnection,
    active: NativeActive,
    teleport_counter: u32,
    zone_id: u32,
    release_timer: bool,
    cinematic_active: bool,
) {
    let account_id = active.account_id;
    let guid = active.character_guid;
    ctx.db
        .game_native_world_connection()
        .connection_id()
        .update(NativeWorldConnection {
            state: NativeWorldState::InWorld(active),
            ..connection
        });
    super::admission::entered(ctx, connection.connection_id);
    crate::mail::load_attachments(ctx, guid);
    NativePlayer {
        locale: crate::auth::account_locale(ctx, account_id),
        connection_id: connection.connection_id,
        character_guid: guid,
        account_id,
        open_loot: 0,
        gossip_menu: None,
        gossip_root_menu_id: 0,
        teleport: None,
        teleport_counter,
        zone_id,
        teleport_started_micros: 0,
        teleport_origin: None,
        movement_orders: (teleport_counter != 0)
            .then(|| super::movement_orders::MovementOrders::arriving(teleport_counter)),
        pending_spline: None,
        confirmed_speeds: None,
        movement_tail: None,
        current_banker_guid: 0,
        release_timer,
        cinematic_active,
        next_save_micros: super::save::first(ctx),
        invisibility_rank: None,
        ack_due_micros: u64::MAX,
        latency_ms: 0,
    }
    .insert(ctx);
}

/// Feature state a Character sees on world entry; runs after its `game_native_player` insert and
/// grant CREATEs.
fn replay_features(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    account_id: u64,
    guid: u64,
    entry: crate::character::WorldEntry,
) -> Result<(), String> {
    super::economy::replay_buyback(ctx, connection_id, guid)?;
    super::combat::replay_combo_points(ctx, connection_id, guid);
    super::death::replay(ctx, guid);
    super::instance::replay(ctx, guid, entry);
    super::petition::replay(ctx, guid, connection_id);
    super::chat::replay_system_messages(ctx, guid);
    super::social::enter(ctx, account_id, guid, entry);
    if entry == crate::character::WorldEntry::Login {
        super::notices::on_login(ctx, guid);
    }
    // A Character that arrives in its battleground sees its Battleground Raid, not its Group.
    if entry == crate::character::WorldEntry::Login {
        super::battleground::enter(ctx, guid, entry);
    }
    super::party::enter(ctx, guid, entry);
    Ok(())
}

pub(super) fn item_time_update(ctx: &ReducerContext, guid: u64) -> Option<ServerOpcodeMessage> {
    crate::items::lifetime::seconds(ctx, guid).map(|duration| duration_message(guid, duration))
}

fn duration_message(guid: u64, duration: u32) -> ServerOpcodeMessage {
    use lyracore_protocol::messages::{vanilla::SMSG_ITEM_TIME_UPDATE, Guid};
    ServerOpcodeMessage::SMSG_ITEM_TIME_UPDATE(Box::new(SMSG_ITEM_TIME_UPDATE {
        guid: Guid::new(guid),
        duration,
    }))
}

fn replay_item_details(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    items: &[codec::ItemInstanceView],
) -> Result<(), String> {
    for (opcode, body) in items.iter().filter_map(codec::build_item_followup_values) {
        super::send_raw(ctx, connection_id, opcode, body, false);
    }
    for item in items
        .iter()
        .filter(|item| item.temporary_enchantment.enchantment != 0)
    {
        super::send(
            ctx,
            connection_id,
            ServerOpcodeMessage::SMSG_ITEM_ENCHANT_TIME_UPDATE(Box::new(
                codec::build_item_enchant_time_update(
                    item.guid,
                    item.owner_guid,
                    super::view::temporary_enchantment(ctx, item.guid).1,
                ),
            )),
            false,
        )?;
    }
    let mut timers: Vec<_> = items
        .iter()
        .filter(|item| item.duration_secs != 0)
        .collect();
    timers.sort_unstable_by_key(|item| {
        let address = lyracore_shared::item::ItemSlot {
            slot: item.slot,
            bank_position: item.bank_position,
        };
        (
            item.contained_guid.unwrap_or(0),
            address.container().map_or(item.slot, |(_, pos)| pos),
        )
    });
    for item in timers {
        super::send(
            ctx,
            connection_id,
            duration_message(item.guid, item.duration_secs),
            false,
        )?;
    }
    Ok(())
}

pub(super) fn leave(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    departure: CharacterDeparture,
) {
    let players = ctx.db.game_native_player();
    let Some(player) = players.connection_id().find(connection_id) else {
        return;
    };
    let _reads = crate::pass::hold_reads();
    let _recipients = crate::native::hold_recipients();
    detach(ctx, &player, departure);
    remove_body(ctx, player.character_guid, player.zone_id, departure);
}

pub(super) fn detach(ctx: &ReducerContext, player: &NativePlayer, departure: CharacterDeparture) {
    let connection_id = player.connection_id;
    let guid = player.character_guid;
    super::loot::release_source(ctx, guid, player.open_loot);
    if departure == CharacterDeparture::Transfer {
        super::realm_party::transferred(ctx, guid);
    } else {
        crate::xp::clear_personal_rate(ctx, guid);
        super::chat::end_whispers(ctx, guid);
        super::realm_party::presence(ctx, guid, false);
    }
    super::clear_audience(ctx, connection_id);
    super::charm::clear_camera(ctx, connection_id);
    super::environment::clear_cinematic(ctx, connection_id);
    super::member_stats::stop(ctx, connection_id);
    super::aura::cancel_reset(ctx, guid);
    super::mail::close(ctx, connection_id);
    if crate::peer::realm_shard(ctx).is_some() {
        super::play_time::leave(ctx, player.account_id);
    }
    super::logout::stop(ctx, connection_id);
    super::teleport::restore_origin(ctx, guid, player.teleport_origin);
    player.delete(ctx);
    super::motion_permit::session_ended(ctx, connection_id);
    crate::online::world_session_ended(ctx, guid);
    super::social::presence(ctx, guid, false);
    super::guild::presence(ctx, guid, None);
}

pub(super) fn remove_body(
    ctx: &ReducerContext,
    guid: u64,
    zone_id: u32,
    departure: CharacterDeparture,
) {
    if ctx
        .db
        .game_character_login_redirect()
        .character_guid()
        .find(guid)
        .is_some()
    {
        // No body was created and no login hooks ran. Preserve the original
        // offline interval for rested experience and expiring items.
        if departure == CharacterDeparture::Logout {
            ctx.db
                .game_character_login_redirect()
                .character_guid()
                .delete(guid);
            crate::items::clear_buyback(ctx, guid);
        }
        return;
    }
    if let Some(entity) = ctx.db.game_world_entity().guid().find(guid) {
        crate::pvp::plaguelands::leave(ctx, &entity, zone_id, true);
        crate::character::remove_live_character(ctx, entity, departure);
    } else {
        crate::character::remove_loading_character(ctx, guid, departure);
    }
    // The roster counts a member online while its world entity exists.
    super::party::roster(ctx, guid, true);
}

/// A move of a [`super::walker::Walker`].
pub(super) fn walk(
    ctx: &ReducerContext,
    guid: u64,
    relay: super::MotionRelay,
    opcode: u32,
    body: &[u8],
) -> Result<(), Rollback> {
    let movement = codec::ClientMovement::decode(body).map_err(|error| error.to_string())?;
    let relay_body = relayed(guid, relay, body);
    if crate::compact::step::take(ctx, guid, opcode as u16, &movement, relay_body.as_ref()) {
        return Ok(());
    }
    Ok(moved(
        ctx,
        guid,
        (guid, true),
        opcode,
        &movement,
        relay_body,
    )?)
}

fn relayed(
    sender_guid: u64,
    relay: super::MotionRelay,
    body: &[u8],
) -> Option<crate::world::RelayedMotion<'_>> {
    let by_module = relay == super::MotionRelay::Module;
    by_module.then_some(crate::world::RelayedMotion { body, sender_guid })
}

/// `permitted`: a Motion Permit names the mover.
fn moved(
    ctx: &ReducerContext,
    guid: u64,
    (mover_guid, permitted): (u64, bool),
    opcode: u32,
    movement: &codec::ClientMovement,
    relay_body: Option<crate::world::RelayedMotion<'_>>,
) -> Result<(), String> {
    let entities = ctx.db.game_world_entity().guid();
    let entity = entities
        .find(mover_guid)
        .ok_or("Character is not in the world")?;
    let boarding_may_change = movement.carries(lyracore_shared::movement_flags::ON_TRANSPORT)
        != (entity.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0);
    crate::world::apply_movement_update(ctx, entity, opcode as u16, movement, relay_body)?;
    super::motion_permit::moved(ctx, guid, permitted, boarding_may_change);
    Ok(())
}

#[allow(
    clippy::too_many_lines,
    reason = "World opcode dispatch stays in one routing table"
)]
pub(super) fn receive(
    ctx: &ReducerContext,
    connection: NativeWorldConnection,
    player: NativePlayer,
    relay: super::MotionRelay,
    opcode: u32,
    body: &[u8],
) -> Result<(), Rollback> {
    let guid = player.character_guid;
    let player = super::teleport::expire(ctx, player)?;
    if matches!(
        opcode,
        codec::MSG_MOVE_TELEPORT_ACK_OPCODE | codec::MSG_MOVE_WORLDPORT_ACK_OPCODE
    ) {
        return Ok(super::teleport::acknowledge(
            ctx, connection, player, opcode, body,
        )?);
    }
    // vmangos `WorldSession::Update` drops the requests of a Character that has left its map. One on
    // the same map asks for its corpse and for the creatures it sees before it acknowledges.
    if player.teleport == Some(super::teleport::NativeTeleport::WorldPort)
        && !matches!(
            opcode,
            codec::CMSG_PING_OPCODE
                | codec::CMSG_PLAYER_LOGOUT_OPCODE
                | codec::CMSG_LOGOUT_CANCEL_OPCODE
        )
    {
        return Ok(());
    }
    if opcode == codec::addon::CMSG_MESSAGECHAT_OPCODE {
        if let Some((chat_type, text)) = codec::addon::parse_addon_client_chat(body) {
            if codec::addon::is_bridge_prefixed(&text) {
                return super::addon::receive(ctx, connection, guid, &text);
            }
            if !codec::addon::typed_addon_chat_type(chat_type) {
                return Ok(());
            }
        }
    }
    let fall_reset = opcode == codec::CMSG_MOVE_FALL_RESET_OPCODE;
    if fall_reset || lyracore_shared::opcodes::movement::is_slice_move(opcode) {
        if player.teleport.is_some() {
            return Ok(());
        }
        let movement = codec::ClientMovement::decode(body).map_err(|error| error.to_string())?;
        let Some(mover) = super::motion_permit::mover(ctx, &player) else {
            return Ok(());
        };
        let relay_body = relayed(guid, relay, body).filter(|_| !fall_reset);
        return Ok(moved(ctx, guid, mover, opcode, &movement, relay_body)?);
    }
    // The client names a zone; vmangos ignores it and uses the server's own position.
    if opcode == codec::CMSG_ZONEUPDATE_OPCODE {
        crate::world::refresh_zone(ctx, guid)?;
        if let Some(entity) = ctx.db.game_world_entity().guid().find(guid) {
            if let Some(packet) = camera_reset(entity.movement_flags, entity.unit_bytes_1, || {
                crate::auth::mac_client(ctx, player.account_id)
            }) {
                super::send_raw(
                    ctx,
                    connection.connection_id,
                    packet.opcode,
                    packet.body,
                    false,
                );
            }
        }
        return Ok(());
    }
    if opcode == super::spline::DONE {
        return Ok(super::spline::done(ctx, player, body)?);
    }
    if opcode == codec::CMSG_MOVE_NOT_ACTIVE_MOVER_OPCODE {
        return Ok(release_mover(ctx, &player, body)?);
    }
    if opcode == codec::CMSG_PAGE_TEXT_QUERY_OPCODE {
        return Ok(super::query::page_text(
            ctx,
            player.locale,
            connection.connection_id,
            body,
        )?);
    }
    if opcode == codec::CMSG_AUCTION_LIST_ITEMS_OPCODE {
        return super::auction::browse(ctx, connection.connection_id, guid, body);
    }
    // vmangos ignores stable revival, which the typed decoder does not recognize.
    if opcode == codec::CMSG_STABLE_REVIVE_PET_OPCODE {
        return Ok(());
    }
    if opcode == codec::CMSG_BATTLEFIELD_JOIN_OPCODE {
        return super::battleground::join_raw(ctx, connection.connection_id, guid, body);
    }
    if matches!(
        opcode,
        codec::CMSG_SET_FACTION_ATWAR_OPCODE
            | codec::CMSG_SET_FACTION_INACTIVE_OPCODE
            | codec::CMSG_SET_WATCHED_FACTION_OPCODE
    ) {
        return super::reputation::receive(ctx, guid, opcode, body);
    }
    if super::preferences::handles(opcode) {
        return super::preferences::receive(ctx, guid, opcode, body);
    }
    if super::ticket::handles(opcode) {
        return super::ticket::receive_text(ctx, connection.connection_id, guid, opcode, body);
    }
    let message =
        lyracore_protocol::world::decode(opcode, body).map_err(|error| error.to_string())?;
    if let Some(receipt) = codec::acknowledged_move(&message) {
        // Its pose can be from before the teleport; docs/benilla-compatibility.md#movement-controls.
        if player.teleport.is_some() {
            return Ok(());
        }
        return movement_receipt(ctx, player, &message, receipt);
    }
    if let ClientOpcodeMessage::CMSG_MOVE_TIME_SKIPPED(skip) = &message {
        let mover = skip.guid.guid();
        if mover != guid && !super::motion_permit::is_confirmed_mover(ctx, guid, mover) {
            return Ok(());
        }
        let mut entity = crate::helpers::live_entity(ctx, mover)?;
        if entity.last_move_ms != 0 {
            entity.last_move_ms = entity.last_move_ms.wrapping_add(skip.lag);
            entity.update(ctx);
        }
        if crate::transport::take_just_boarded(ctx, guid) {
            super::transport::refresh(ctx, guid, mover);
            return Ok(());
        }
        let packet = super::bounded(ServerOpcodeMessage::MSG_MOVE_TIME_SKIPPED(Box::new(
            lyracore_protocol::messages::vanilla::MSG_MOVE_TIME_SKIPPED_Server {
                player: skip.guid,
                time_skipped: skip.lag,
            },
        )));
        super::visibility::broadcast_aoi(
            ctx,
            super::NativeAoi {
                layer: crate::aoi::WORLD_ENTITY,
                entity_guid: mover,
                exclude_connection: Some(player.connection_id),
            },
            packet.opcode,
            packet.body,
        );
        return Ok(());
    }
    if let ClientOpcodeMessage::CMSG_FAR_SIGHT(request) = &message {
        let viewing = request.operation.as_int() == 1;
        if !super::charm::view_possession(ctx, guid, viewing) {
            crate::spell::ground_area::view_focus(ctx, guid, viewing);
            crate::aoi::use_camera(ctx, guid, viewing);
        }
        return Ok(());
    }
    if super::unavailable::is_ignored(&message) || super::charm::ignores(ctx, guid, &message) {
        return Ok(());
    }
    let id = connection.connection_id;
    let routed = super::auction::receive(ctx, id, guid, message)
        .or_else(|unhandled| {
            unhandled.offer(|message| super::mail::receive(ctx, id, guid, message))
        })
        .or_else(|unhandled| {
            unhandled.offer(|message| super::meeting_stone::receive(ctx, id, guid, message))
        })
        .or_else(|unhandled| unhandled.offer(|message| super::duel::receive(ctx, guid, message)))
        .or_else(|unhandled| unhandled.offer(|message| super::pvp::receive(ctx, guid, message)))
        .or_else(|unhandled| {
            unhandled.offer(|message| super::equipment_display::receive(ctx, guid, message))
        })
        .or_else(|unhandled| unhandled.offer(|message| super::trade::receive(ctx, guid, message)))
        .or_else(|unhandled| {
            unhandled.offer(|message| super::petition::receive(ctx, &connection, guid, message))
        })
        .or_else(|unhandled| {
            unhandled.offer(|message| super::guild::receive(ctx, &connection, guid, message))
        })
        .or_else(|unhandled| {
            unhandled.offer(|message| super::party::receive(ctx, &connection, guid, message))
        })
        .or_else(|unhandled| {
            unhandled.offer(|message| super::social::receive(ctx, &connection, guid, message))
        })
        .or_else(|unhandled| {
            unhandled.offer(|message| super::channel::receive(ctx, id, guid, message))
        })
        .or_else(|unhandled| {
            unhandled.offer(|message| super::chat::receive(ctx, &connection, guid, message))
        })
        .or_else(|unhandled| {
            unhandled.offer(|message| super::death::receive(ctx, id, guid, message))
        })
        .or_else(|unhandled| unhandled.offer(|message| super::summon::receive(ctx, guid, message)))
        .or_else(|unhandled| {
            unhandled.offer(|message| super::gossip::receive(ctx, id, guid, message))
        })
        .or_else(|unhandled| {
            unhandled.offer(|message| super::taxi::receive(ctx, id, guid, message))
        })
        .or_else(|unhandled| {
            unhandled.offer(|message| super::loot::receive(ctx, id, guid, message))
        })
        .or_else(|unhandled| {
            unhandled.offer(|message| super::trainer::receive(ctx, id, guid, message))
        })
        .or_else(|unhandled| {
            unhandled.offer(|message| super::economy::receive(ctx, id, guid, message))
        })
        .or_else(|unhandled| {
            unhandled.offer(|message| super::stable::receive(ctx, id, guid, message))
        })
        .or_else(|unhandled| {
            unhandled.offer(|message| super::inventory::receive(ctx, id, guid, message))
        })
        .or_else(|unhandled| {
            unhandled.offer(|message| super::quest::receive(ctx, id, guid, message))
        })
        .or_else(|unhandled| {
            unhandled.offer(|message| super::battleground::receive(ctx, id, guid, message))
        })
        .or_else(|unhandled| {
            unhandled.offer(|message| super::ticket::receive(ctx, id, guid, message))
        });
    let message = match routed {
        Ok(()) => return Ok(()),
        Err(Unhandled::Rollback(rollback)) => return Err(rollback),
        Err(Unhandled::Declined(message)) => message,
    };
    let response = match message {
        ClientOpcodeMessage::CMSG_MOUNTSPECIAL_ANIM => {
            let packet = super::bounded(ServerOpcodeMessage::SMSG_MOUNTSPECIAL_ANIM(
                lyracore_protocol::messages::vanilla::SMSG_MOUNTSPECIAL_ANIM {
                    guid: lyracore_protocol::messages::Guid::new(guid),
                },
            ));
            super::visibility::broadcast(ctx, guid, packet.opcode, packet.body, false);
            return Ok(());
        }
        ClientOpcodeMessage::CMSG_COMPLETE_CINEMATIC => {
            if let Some(mut viewer) = super::world_session(ctx, guid).filter(|v| v.cinematic_active)
            {
                super::environment::clear_cinematic(ctx, viewer.connection_id);
                crate::aoi::cinematic_view(ctx, guid, None);
                viewer.cinematic_active = false;
                viewer.update(ctx);
            }
            return Ok(crate::exploration::explore_here(ctx, guid)?);
        }
        ClientOpcodeMessage::CMSG_RESET_INSTANCES => {
            return super::instance_reset::receive(ctx, connection.connection_id, guid);
        }
        ClientOpcodeMessage::CMSG_REQUEST_RAID_INFO => {
            return Ok(super::instance::raid_info(
                ctx,
                connection.connection_id,
                guid,
            )?);
        }
        ClientOpcodeMessage::CMSG_REQUEST_PARTY_MEMBER_STATS(request) => {
            return super::member_stats::request(
                ctx,
                connection.connection_id,
                guid,
                request.guid.guid(),
            );
        }
        ClientOpcodeMessage::CMSG_AREATRIGGER(request) => {
            super::actor(ctx, guid)?;
            return Ok(crate::areatrigger::request_enter_areatrigger(
                ctx,
                guid,
                request.trigger_id,
            )?);
        }
        ClientOpcodeMessage::CMSG_CAST_SPELL(request) => {
            return super::cast::receive(ctx, connection.connection_id, guid, &request)
        }
        ClientOpcodeMessage::CMSG_CANCEL_AUTO_REPEAT_SPELL => {
            crate::spell::scheduler::cancel_repeat(ctx, guid, 0);
            return Ok(());
        }
        ClientOpcodeMessage::CMSG_CANCEL_CAST(request) => {
            super::actor(ctx, guid)?;
            crate::spell::do_cancel_cast(ctx, guid, request.id);
            return Ok(());
        }
        ClientOpcodeMessage::CMSG_CANCEL_CHANNELLING(_) => {
            super::actor(ctx, guid)?;
            crate::spell::scheduler::do_cancel_channel(ctx, guid);
            return Ok(());
        }
        ClientOpcodeMessage::CMSG_CANCEL_AURA(request) => {
            super::actor(ctx, guid)?;
            return Ok(crate::spell::do_cancel_aura(ctx, guid, request.id)?);
        }
        ClientOpcodeMessage::CMSG_SET_ACTIVE_MOVER(request) => {
            super::motion_permit::client_took_mover(ctx, &player, request.guid.guid());
            return Ok(());
        }
        ClientOpcodeMessage::CMSG_CREATURE_QUERY(request) => {
            super::query::creature(ctx, request.creature, player.locale)
        }
        ClientOpcodeMessage::CMSG_GAMEOBJECT_QUERY(request) => {
            return Ok(super::query::gameobject(
                ctx,
                connection.connection_id,
                request.entry_id,
                player.locale,
            )?);
        }
        ClientOpcodeMessage::CMSG_ITEM_QUERY_SINGLE(request) => super::query::item(
            ctx,
            request.item,
            player.locale,
            crate::auth::gm_level(ctx, player.account_id) > 0,
        ),
        ClientOpcodeMessage::CMSG_NPC_TEXT_QUERY(request) => {
            super::query::npc_text(ctx, request.text_id, player.locale)
        }
        ClientOpcodeMessage::CMSG_PET_NAME_QUERY(request) => {
            let Some(response) =
                super::query::pet_name(ctx, request.guid.guid(), request.pet_number)
            else {
                return Ok(());
            };
            response
        }
        ClientOpcodeMessage::CMSG_INSPECT(request) => {
            let target = request.guid.guid();
            let inspector = select_target(ctx, guid, target)?;
            // A refused inspection still commits the selection for the inspector and viewers.
            if crate::inspect::apply_inspect(ctx, inspector, target).is_err() {
                return Ok(());
            }
            ServerOpcodeMessage::SMSG_INSPECT(codec::build_inspect_response(target))
        }
        ClientOpcodeMessage::CMSG_ATTACKSWING(request) => {
            return super::combat::attack(ctx, guid, request.guid.guid())
        }
        ClientOpcodeMessage::CMSG_ATTACKSTOP => return super::combat::stop(ctx, guid),
        ClientOpcodeMessage::CMSG_SETSHEATHED(request) => {
            let entity = crate::helpers::live_entity(ctx, guid)?;
            return Ok(crate::world::request_set_sheathed(
                ctx,
                entity,
                request.sheathed.as_int(),
            )?);
        }
        ClientOpcodeMessage::CMSG_PET_RENAME(request) => {
            return super::pet::rename(ctx, guid, request.pet.guid(), &request.name);
        }
        ClientOpcodeMessage::CMSG_PET_ABANDON(request) => {
            return super::pet::abandon(ctx, guid, request.pet.guid());
        }
        ClientOpcodeMessage::CMSG_PET_ACTION(request) => {
            return super::pet::action(
                ctx,
                guid,
                request.pet.guid(),
                request.data,
                request.target.guid(),
            );
        }
        ClientOpcodeMessage::CMSG_PET_CAST_SPELL(request) => {
            return super::pet::cast_spell(ctx, guid, &request);
        }
        ClientOpcodeMessage::CMSG_PET_SET_ACTION(request) => {
            return super::pet::set_action(ctx, guid, &request);
        }
        ClientOpcodeMessage::CMSG_PET_SPELL_AUTOCAST(request) => {
            return super::pet::autocast(
                ctx,
                guid,
                request.guid.guid(),
                request.id,
                request.autocast_enabled,
            );
        }
        ClientOpcodeMessage::CMSG_PET_STOP_ATTACK(request) => {
            return super::pet::stop_attack(ctx, guid, request.pet.guid());
        }
        ClientOpcodeMessage::CMSG_PET_CANCEL_AURA(request) => {
            return super::pet::cancel_aura(ctx, guid, request.guid.guid(), request.id);
        }
        ClientOpcodeMessage::CMSG_PET_UNLEARN(request) => {
            return super::pet::unlearn(ctx, guid, request.pet.guid());
        }
        ClientOpcodeMessage::CMSG_REQUEST_PET_INFO => {
            return super::pet::info(ctx, connection.connection_id, guid);
        }
        ClientOpcodeMessage::CMSG_PING(ping) => {
            if player.latency_ms != ping.round_time_in_ms {
                let mut player = player;
                player.latency_ms = ping.round_time_in_ms;
                player.update(ctx);
            }
            ServerOpcodeMessage::SMSG_PONG(lyracore_protocol::messages::vanilla::SMSG_PONG {
                sequence_id: ping.sequence_id,
            })
        }
        ClientOpcodeMessage::CMSG_LOGOUT_REQUEST => {
            return Ok(super::logout::request(ctx, connection, guid)?);
        }
        // vmangos `HandlePlayerLogoutOpcode` does nothing: the countdown logs the Character out.
        ClientOpcodeMessage::CMSG_PLAYER_LOGOUT => return Ok(()),
        ClientOpcodeMessage::CMSG_NAME_QUERY(query) => {
            let Some(response) = super::social::name_query(ctx, query.guid.guid())? else {
                return Ok(());
            };
            ServerOpcodeMessage::SMSG_NAME_QUERY_RESPONSE(Box::new(response))
        }
        ClientOpcodeMessage::CMSG_QUERY_TIME => ServerOpcodeMessage::SMSG_QUERY_TIME_RESPONSE(
            lyracore_protocol::messages::vanilla::SMSG_QUERY_TIME_RESPONSE {
                time: crate::time::now_secs(ctx) as u32,
            },
        ),
        ClientOpcodeMessage::CMSG_PLAYED_TIME => {
            let character =
                crate::helpers::character_by_guid(ctx, guid).ok_or("Character no longer exists")?;
            ServerOpcodeMessage::SMSG_PLAYED_TIME(codec::build_played_time(
                crate::character::played_at_update(
                    super::play_time::last_update(ctx),
                    character.session_start_micros,
                    character.played_total_secs,
                ),
                character.level_played_start_secs,
            ))
        }
        ClientOpcodeMessage::CMSG_LOGOUT_CANCEL => {
            return Ok(super::logout::cancel(ctx, connection.connection_id, guid)?);
        }
        ClientOpcodeMessage::CMSG_STANDSTATECHANGE(request) => {
            let entity = crate::helpers::live_entity(ctx, guid)?;
            // vmangos answers nothing to a state a client may not pick, so the error is dropped.
            let _ =
                crate::world::apply_set_stand_state(ctx, entity, request.animation_state.as_int());
            return Ok(());
        }
        ClientOpcodeMessage::CMSG_SET_SELECTION(selection) => {
            let player = select_target(ctx, guid, selection.target.guid())?;
            crate::reputation::selected(ctx, &player);
            return Ok(());
        }
        _ => return Ok(()),
    };
    Ok(super::send(ctx, connection.connection_id, response, false)?)
}

fn select_target(
    ctx: &ReducerContext,
    guid: u64,
    target_guid: u64,
) -> Result<crate::WorldEntity, String> {
    let mut entity = crate::helpers::live_entity(ctx, guid)?;
    if entity.target_guid == target_guid {
        return Ok(entity);
    }
    entity.target_guid = target_guid;
    Ok(entity.update(ctx))
}

fn movement_receipt(
    ctx: &ReducerContext,
    player: NativePlayer,
    message: &ClientOpcodeMessage,
    (mover, opcode, movement): (u64, u32, codec::ClientMovement),
) -> Result<(), Rollback> {
    let guid = player.character_guid;
    // vmangos `GetMoverFromGuid`: a receipt moves the Character or the unit its client took.
    let active = super::motion_permit::is_confirmed_mover(ctx, guid, mover);
    if mover != guid && !active {
        return Ok(());
    }
    let pending_spline = player
        .pending_spline
        .as_ref()
        .is_some_and(|leg| leg.mover == mover);
    let Some(change) = super::movement_orders::consume(ctx, player, mover, opcode, message) else {
        return Ok(());
    };
    let mut entity = crate::helpers::live_entity(ctx, mover)?;
    // A valid order still changes speed when its accompanying pose is stale or off-map.
    // Several rates can be acknowledged in one client tick.
    let speed = matches!(change, super::movement_orders::MovementChange::Speed(_));
    if speed {
        use crate::game_creature_spline;
        let leg = ctx.db.game_creature_spline().guid().find(mover);
        if crate::world::leg_in_flight(&entity, leg.as_ref(), crate::time::now_micros(ctx))
            || crate::taxi::is_in_flight(ctx, mover)
        {
            if let Some((opcode, body)) = change.final_packet(mover) {
                super::visibility::broadcast(ctx, mover, opcode, body, true);
            }
            return Ok(());
        }
    }
    let rejected_speed =
        speed && (pending_spline || !crate::world::valid_movement(entity.last_move_ms, &movement));
    // HandleForceSpeedChangeAckOpcodes allows a Character controlling another unit
    // to acknowledge its own speed and flags, but only the active mover can relocate.
    let flags_only = speed && !active && !rejected_speed;
    if flags_only {
        entity.movement_flags = lyracore_shared::movement_flags::corrected(movement.flags());
        entity = entity.update(ctx);
    }
    if rejected_speed
        || flags_only
        || (entity.dead
            && entity.player_flags & lyracore_shared::constants::player_flags::GHOST == 0)
    {
        let mut info = if rejected_speed || flags_only {
            let tail = super::world_session(ctx, guid).and_then(|player| player.movement_tail);
            super::movement_orders::stored_info(ctx, &entity, tail.as_ref())
        } else {
            movement.info().clone()
        };
        let stored = crate::world::Position::stored(&entity);
        info.position.x = stored.x;
        info.position.y = stored.y;
        info.position.z = stored.z;
        info.orientation = stored.orientation;
        let bytes = receipt_relay_body(&change, &info)?;
        if let Some((opcode, body)) = codec::build_movement_relay_raw(opcode, mover, &bytes) {
            super::visibility::broadcast(ctx, mover, opcode, body, true);
        }
        return Ok(());
    }
    let bytes = receipt_relay_body(&change, movement.info())?;
    let relayed = crate::world::RelayedMotion {
        body: &bytes,
        sender_guid: guid,
    };
    crate::world::apply_movement_update(ctx, entity, opcode as u16, &movement, Some(relayed))?;
    super::motion_permit::refresh_character(ctx, guid);
    Ok(())
}

/// Speed and knockback relays append their values after the complete MovementInfo.
fn receipt_relay_body(
    change: &super::movement_orders::MovementChange,
    info: &lyracore_protocol::messages::vanilla::MovementInfo,
) -> Result<Vec<u8>, String> {
    let mut bytes = codec::movement_info_to_bytes(info).map_err(|error| error.to_string())?;
    use super::movement_orders::MovementChange;
    match change {
        MovementChange::KnockBack(_) => bytes.extend(codec::knock_back_relay_tail(info)),
        MovementChange::Speed(change) => bytes.extend(change.speed.to_le_bytes()),
        _ => {}
    }
    Ok(bytes)
}

fn release_mover(ctx: &ReducerContext, player: &NativePlayer, body: &[u8]) -> Result<(), String> {
    let (guid, body) = body
        .split_first_chunk::<8>()
        .ok_or("CMSG_MOVE_NOT_ACTIVE_MOVER is too short")?;
    let old_guid = u64::from_le_bytes(*guid);
    let movement = codec::ClientMovement::decode(body).map_err(|error| error.to_string())?;
    if !super::motion_permit::client_released_mover(ctx, player, old_guid)
        || player.teleport.is_some()
    {
        return Ok(());
    }
    let Some(entity) = ctx.db.game_world_entity().guid().find(old_guid) else {
        return Ok(());
    };
    use lyracore_shared::opcodes::movement::{MSG_MOVE_HEARTBEAT, MSG_MOVE_STOP};
    let opcode = if movement.carries(lyracore_shared::movement_flags::MASK_MOVING) {
        MSG_MOVE_HEARTBEAT
    } else {
        MSG_MOVE_STOP
    };
    let relay = crate::world::RelayedMotion {
        body,
        sender_guid: player.character_guid,
    };
    crate::world::apply_movement_update(ctx, entity, opcode as u16, &movement, Some(relay))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::character::WorldEntry;

    #[test]
    fn entry_separates_only_the_present_carrier_from_map_transports() {
        let grants = || {
            [
                (GAME_OBJECT, 1, false),
                (TRANSPORT, 2, false),
                (GAME_OBJECT, 3, true),
                (TRANSPORT, 4, false),
            ]
            .into_iter()
            .map(|(layer, entity_guid, elevator)| AoiGrant {
                id: entity_guid,
                viewer_guid: 5,
                layer,
                entity_guid,
                elevator,
                chest_active: None,
            })
        };
        for (riding, others, expected) in [
            (None, vec![2, 3, 4], None),
            (Some((TRANSPORT, 2)), vec![3, 4], Some(2)),
            (Some((GAME_OBJECT, 3)), vec![2, 4], Some(3)),
            (Some((TRANSPORT, 9)), vec![2, 3, 4], None),
        ] {
            let entry = entry_grants(grants(), riding);
            assert_eq!(
                entry
                    .transports
                    .iter()
                    .map(|g| g.entity_guid)
                    .collect::<Vec<_>>(),
                others
            );
            assert_eq!(entry.carrier.map(|g| g.entity_guid), expected);
            assert_eq!(entry.local.len(), 1);
            assert_eq!(entry.local[0].entity_guid, 1);
        }
    }

    #[test]
    fn mac_zone_update_resets_only_the_passenger_camera_with_the_current_pose() {
        use lyracore_shared::movement_flags::ON_TRANSPORT;
        assert!(camera_reset(0, 1, || true).is_none());
        assert!(camera_reset(ON_TRANSPORT, 1, || false).is_none());
        let packet = camera_reset(ON_TRANSPORT, 0x1201, || true).unwrap();
        assert_eq!(packet.body, [1]);
    }

    #[test]
    fn mac_worldport_heartbeat_preserves_the_transport_offsets() {
        let movement =
            codec::passenger_movement_bytes(0, 27, [1.0, 2.0, 3.0, 4.0], 99, [0.5, 1.5, 2.5, 3.5]);
        let packet = passenger_heartbeat(0x0102, &movement);
        assert_eq!(packet.opcode, 0xee);
        assert_eq!(&packet.body[..3], &[3, 2, 1]);
        assert_eq!(&packet.body[3..], movement);
    }

    #[test]
    fn only_a_refused_login_ack_resumes_fresh_login_and_skips_a_second_verify() {
        let [abort, cancel, pending, world] = redirect_packets(
            crate::instance::EntryRefusal::Full,
            1,
            [11.0, 12.0, 13.0, 0.0],
        )
        .unwrap();
        assert_eq!((abort.opcode, abort.body), (0x40, vec![1]));
        assert_eq!(
            cancel.opcode,
            super::super::bounded(ServerOpcodeMessage::SMSG_CANCEL_COMBAT).opcode
        );
        assert_eq!((pending.opcode, world.opcode), (0x3f, 0x3e));
        assert_eq!(&world.body[..4], &1u32.to_le_bytes());
        assert_eq!(&world.body[4..8], &11.0f32.to_le_bytes());
        assert!(super::resumed_login(WorldEntry::WorldPort, true));
        assert!(!super::resumed_login(WorldEntry::WorldPort, false));
        assert!(!super::resumed_login(WorldEntry::Login, true));
    }

    #[test]
    fn login_clamps_only_player_guids() {
        assert_eq!(
            login_guid(&0x0000_abcd_1234_5678_u64.to_le_bytes()),
            Ok(0x1234_5678)
        );
        let other = 0x0001_abcd_1234_5678_u64;
        assert_eq!(login_guid(&other.to_le_bytes()), Ok(other));
        assert!(login_guid(&[0; 7]).is_err());
        assert!(login_guid(&[0; 9]).is_err());
    }

    #[test]
    fn motd_skips_empty_segments_and_keeps_spaces() {
        assert_eq!(
            motd_lines("@one@@ two @").collect::<Vec<_>>(),
            ["one", " two "]
        );
        assert_eq!(motd_lines("").count(), 0);
    }

    #[test]
    fn world_port_only_replays_weather_and_states_on_entering_a_new_zone() {
        assert!(entered_new_zone(Some(12), 3277));
        assert!(!entered_new_zone(Some(3277), 3277));
        assert!(!entered_new_zone(Some(3277), 0));
        assert!(entered_new_zone(Some(3277), 12));
        assert!(entered_new_zone(None, 3277));
    }

    #[test]
    fn rest_and_bind_precede_tutorials_and_clock_follows_factions() {
        use ServerOpcodeMessage::*;
        for (entry, mode) in [
            (WorldEntry::Login, codec::WorldEntry::FreshLogin),
            (WorldEntry::WorldPort, codec::WorldEntry::WorldPort),
        ] {
            let packets = codec::login_sequence_messages(
                &codec::EntityView::default(),
                &[],
                &[],
                &[],
                mode,
                1_700_000_000,
            )
            .unwrap();
            let order: Vec<_> = packets
                .iter()
                .filter_map(|packet| match packet {
                    SMSG_SET_REST_START(_) => Some("rest"),
                    SMSG_BINDPOINTUPDATE(_) => Some("bind"),
                    SMSG_TUTORIAL_FLAGS(_) => Some("tutorials"),
                    SMSG_INITIAL_SPELLS(_) => Some("spells"),
                    SMSG_ACTION_BUTTONS(_) => Some("buttons"),
                    SMSG_INITIALIZE_FACTIONS(_) => Some("factions"),
                    SMSG_LOGIN_SETTIMESPEED(_) => Some("clock"),
                    _ => None,
                })
                .collect();
            let mut expected = vec![
                "rest",
                "bind",
                "tutorials",
                "spells",
                "buttons",
                "factions",
                "clock",
            ];
            if entry == WorldEntry::Login {
                expected.push("buttons");
            }
            assert_eq!(order, expected);
        }
    }
}
