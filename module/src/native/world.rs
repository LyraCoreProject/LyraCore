use lyracore_protocol::codec;
use lyracore_protocol::messages::vanilla::opcodes::{ClientOpcodeMessage, ServerOpcodeMessage};
use spacetimedb::{ConnectionId, ReducerContext, Table};

use crate::aoi::game_aoi_grant;
use crate::character::CharacterDeparture;
use crate::game_world_entity;
use crate::skill::game_player_skill;

use super::{
    game_native_player, game_native_world_connection, NativeActive, NativePlayer,
    NativeWorldConnection, NativeWorldState, Rollback, Unhandled,
};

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
    let guid = u64::from_le_bytes(
        body.try_into()
            .map_err(|_| "invalid character login packet")?,
    );
    enter_character(
        ctx,
        connection,
        account_id,
        guid,
        crate::character::WorldEntry::Login,
        0,
    )
}

pub(super) fn enter_character(
    ctx: &ReducerContext,
    connection: NativeWorldConnection,
    account_id: u64,
    guid: u64,
    entry: crate::character::WorldEntry,
    teleport_counter: u32,
) -> Result<(), String> {
    let account = super::current_account(ctx, &connection, account_id)?;
    account
        .identity
        .ok_or("Account has no authenticated identity")?;
    let character =
        crate::helpers::character_by_guid(ctx, guid).ok_or("Character no longer exists")?;
    if character.account_id != account_id || account.banned {
        return Err("Account cannot log in this Character".into());
    }
    // A reaped Instance sends the Character to a map this Shard may not own.
    let reaped =
        super::instance_shard::return_from_reaped(ctx, &connection, guid, entry, teleport_counter)?;
    if reaped == super::instance_shard::ReapedReturn::Departed {
        return Ok(());
    }
    let character =
        crate::helpers::character_by_guid(ctx, guid).ok_or("Character no longer exists")?;
    if !super::directory::owns_map(ctx, character.map_id) {
        return Err("World Shard does not own the Character map".into());
    }
    let cinematic = character
        .first_login
        .then(|| codec::opening_cinematic(character.race))
        .flatten();
    // `game_native_player.account_id` is unique: an Account holds one World Session.
    if let Some(previous) = ctx.db.game_native_player().account_id().find(account_id) {
        super::disconnect(ctx, previous.connection_id);
    }
    super::realm_party::restore(ctx, guid);
    crate::character::apply_player_login(ctx, &account, guid, entry)?;
    super::instance_shard::arrived(ctx, guid, character.map_id, character.pending_instance_id);
    crate::aoi::enter_viewer(ctx, guid)?;
    crate::creatures::cycle::character_arrived(ctx, guid);
    let live = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .ok_or("world entry did not create a player")?;
    let mut entity = super::view::entity(ctx, &live);
    super::taxi::create_spline(ctx, guid, &mut entity);
    let items = super::view::items(ctx, guid);
    let learned = crate::spell::active_spells(ctx, guid);
    let skills = ctx
        .db
        .game_player_skill()
        .by_character()
        .filter(guid)
        .map(|skill| skill.view(ctx))
        .collect::<Vec<_>>();
    let reputations = crate::reputation::initial_factions(ctx, guid);
    let actions =
        crate::action_bar::saved_actions(ctx, guid, entry == crate::character::WorldEntry::Login);
    let messages = codec::login_sequence_messages(
        &entity,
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
    for mut message in messages {
        if let ServerOpcodeMessage::SMSG_INITIAL_SPELLS(book) = &mut message {
            book.cooldowns = super::book::cooldowns(ctx, guid);
        }
        if let ServerOpcodeMessage::SMSG_TUTORIAL_FLAGS(tutorials) = &mut message {
            tutorials.tutorial_data = crate::tutorial::flags(ctx, account_id);
        }
        if let ServerOpcodeMessage::SMSG_ACCOUNT_DATA_TIMES(times) = &mut message {
            times.data = crate::account_data::digests(ctx, guid);
        }
        super::send(ctx, connection.connection_id, message, false)?;
    }
    for item in &items {
        let packet = codec::build_item_create_object(item).packet();
        super::send_raw(
            ctx,
            connection.connection_id,
            packet.opcode,
            packet.body,
            false,
        );
    }
    let quests = super::view::quests(ctx, guid);
    let mut self_create = codec::build_self_create_object(
        &entity,
        &super::view::defence(ctx, &live),
        super::book::unspent_talent_points(ctx, guid, live.level),
        &items,
        &skills,
        &quests,
    )
    .map_err(|error| error.to_string())?;
    codec::set_create_sheet_stats(&mut self_create, &super::view::sheet_stats(&live));
    codec::set_create_damage_bonuses(
        &mut self_create,
        &crate::spell::bonuses::damage_fields(ctx, guid),
    );
    codec::set_create_power_costs(
        &mut self_create,
        &crate::spell::power_cost_fields(ctx, guid),
    );
    codec::set_create_honor(&mut self_create, &crate::honor::view(ctx, guid));
    let ammo = crate::client_state::ammo(ctx, guid);
    if ammo != 0 {
        codec::set_create_ammo(&mut self_create, ammo);
    }
    self_create.set_freshness(codec::CreateFreshness::Known);
    let mut grants: Vec<_> = ctx.db.game_aoi_grant().by_viewer().filter(guid).collect();
    grants.sort_by_key(|grant| grant.layer != crate::aoi::TRANSPORT);
    // A Passenger's self CREATE names its Transport, so the client must already have it.
    let carrier = crate::transport::passenger(ctx, guid).and_then(|passenger| {
        let carrier = crate::transport::guid(passenger.transport_entry);
        grants
            .iter()
            .position(|grant| grant.layer == crate::aoi::TRANSPORT && grant.entity_guid == carrier)
    });
    let movement = carrier.and_then(|_| super::transport::passenger_movement(ctx, &live));
    if let (Some(index), Some(movement)) = (carrier, movement) {
        super::visibility::create(ctx, connection.connection_id, &grants.remove(index), false)?;
        self_create
            .set_passenger_movement(&movement)
            .map_err(|error| error.to_string())?;
    }
    let packet = self_create.packet();
    super::send_raw(
        ctx,
        connection.connection_id,
        packet.opcode,
        packet.body,
        false,
    );
    super::environment::enter_zone(ctx, connection.connection_id, &live);
    replay_item_details(ctx, connection.connection_id, &items)?;
    ctx.db
        .game_native_world_connection()
        .connection_id()
        .update(NativeWorldConnection {
            state: NativeWorldState::InWorld(NativeActive {
                account_id,
                character_guid: guid,
            }),
            ..connection
        });
    super::admission::entered(ctx, connection.connection_id);
    ctx.db.game_native_player().insert(NativePlayer {
        connection_id: connection.connection_id,
        character_guid: guid,
        account_id,
        open_loot: 0,
        gossip_menu: None,
        gossip_root_menu_id: 0,
        teleport: None,
        teleport_counter,
        zone_id: entity.zone_id,
        teleport_started_micros: 0,
        teleport_origin: None,
        movement_orders: None,
        current_banker_guid: 0,
    });

    if entry == crate::character::WorldEntry::Login {
        super::motion_permit::login(ctx, connection.connection_id);
    }

    // Relays find the Character through its `game_native_player` row, so they follow its insert.
    for grant in grants {
        super::visibility::create(ctx, connection.connection_id, &grant, false)?;
    }
    if entry == crate::character::WorldEntry::Login {
        crate::taxi::resume_flight(ctx, guid)?;
    }
    if carrier.is_none() {
        crate::transport::rejoin(ctx, guid);
    }
    crate::breath::update_environment(ctx, &live);
    replay_features(ctx, connection.connection_id, account_id, guid, entry)?;
    crate::pvp::plaguelands::enter(ctx, &live);
    crate::pvp::silithyst::enter(ctx, &live);
    if let Some(sequence) = cinematic {
        let (opcode, body) = codec::build_trigger_cinematic(sequence);
        super::send_raw(ctx, connection.connection_id, opcode, body, false);
    }
    if entry == crate::character::WorldEntry::Login {
        let go = super::bounded(ServerOpcodeMessage::SMSG_SPELL_GO(Box::new(
            codec::build_login_effect_go(guid),
        )));
        super::visibility::broadcast(ctx, guid, go.opcode, go.body, false);
    }
    if reaped == super::instance_shard::ReapedReturn::Refuge {
        super::teleport::too_large_to_travel(ctx, guid);
    }
    Ok(())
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
    super::progression::replay_exploration(ctx, connection_id, guid);
    super::combat::replay_combo_points(ctx, connection_id, guid);
    super::death::replay(ctx, guid);
    super::instance::replay(ctx, guid, entry);
    super::petition::replay(ctx, guid, connection_id);
    super::chat::replay_system_messages(ctx, guid);
    super::social::enter(ctx, connection_id, account_id, guid, entry)?;
    // A Character that arrives in its battleground sees its Battleground Raid, not its Group.
    super::battleground::enter(ctx, guid, entry);
    super::party::enter(ctx, guid, entry);
    if entry == crate::character::WorldEntry::Login {
        super::guild::presence(ctx, guid, true);
    }
    Ok(())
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
                    item.temporary_enchantment.duration_ms / 1000,
                ),
            )),
            false,
        )?;
    }
    for item in items {
        if let Some((bag_slot, position)) = codec::bag_content_parts(item.slot) {
            if let Some(bag) = items.iter().find(|bag| bag.slot == bag_slot) {
                let (opcode, body) =
                    codec::build_container_slot_values(bag.guid, position, item.guid);
                super::send_raw(ctx, connection_id, opcode, body, false);
            }
        }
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
    let guid = player.character_guid;
    super::loot::release_source(ctx, guid, player.open_loot);
    if departure == CharacterDeparture::Transfer {
        super::realm_party::transferred(ctx, guid);
    } else {
        super::realm_party::presence(ctx, guid, false);
    }
    super::clear_audience(ctx, connection_id);
    super::member_stats::stop(ctx, connection_id);
    super::logout::stop(ctx, connection_id);
    super::teleport::restore_origin(ctx, guid, player.teleport_origin);
    players.connection_id().delete(connection_id);
    super::motion_permit::session_ended(ctx, connection_id);
    crate::online::world_session_ended(ctx, guid);
    super::social::presence(ctx, guid, false);
    super::guild::presence(ctx, guid, false);

    if let Some(entity) = ctx.db.game_world_entity().guid().find(guid) {
        crate::pvp::plaguelands::leave(ctx, &entity, player.zone_id, true);
        crate::character::remove_live_character(ctx, entity, departure);
    } else {
        crate::character::remove_loading_character(ctx, guid, departure);
    }
    // The roster counts a member online while its world entity exists.
    super::party::roster(ctx, guid, true);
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
    if player.teleport.is_some()
        && !matches!(
            opcode,
            codec::CMSG_PING_OPCODE
                | codec::CMSG_PLAYER_LOGOUT_OPCODE
                | codec::CMSG_LOGOUT_REQUEST_OPCODE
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
        let movement = codec::ClientMovement::decode(body).map_err(|error| error.to_string())?;
        let Some((mover_guid, permitted)) = super::motion_permit::mover(ctx, &player) else {
            return Ok(());
        };
        let entity = ctx
            .db
            .game_world_entity()
            .guid()
            .find(mover_guid)
            .ok_or("Character is not in the world")?;
        let boarding_may_change = movement.carries(lyracore_shared::movement_flags::ON_TRANSPORT)
            != (entity.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0);
        let relay_body = (!fall_reset && relay == super::MotionRelay::Module).then_some(
            crate::world::RelayedMotion {
                body,
                sender_guid: guid,
            },
        );
        crate::world::apply_movement_update(ctx, entity, opcode as u16, &movement, relay_body)?;
        super::motion_permit::moved(ctx, guid, permitted, boarding_may_change);
        return Ok(());
    }
    // The client names a zone; vmangos ignores it and uses the server's own position.
    if opcode == codec::CMSG_ZONEUPDATE_OPCODE {
        return Ok(crate::world::refresh_zone(ctx, guid)?);
    }
    if opcode == codec::CMSG_MOVE_NOT_ACTIVE_MOVER_OPCODE {
        return Ok(release_mover(ctx, &player, body)?);
    }
    if opcode == codec::CMSG_PAGE_TEXT_QUERY_OPCODE {
        return Ok(super::query::page_text(
            ctx,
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
    if super::unavailable::is_ignored(&message) || super::charm::ignores(ctx, guid, &message) {
        return Ok(());
    }
    if let Some(packets) = super::unavailable::responses(&message) {
        for packet in packets {
            super::send_raw(
                ctx,
                connection.connection_id,
                packet.opcode,
                packet.body,
                false,
            );
        }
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
        ClientOpcodeMessage::CMSG_COMPLETE_CINEMATIC => {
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
            super::query::creature(ctx, request.creature)
        }
        ClientOpcodeMessage::CMSG_GAMEOBJECT_QUERY(request) => {
            return Ok(super::query::gameobject(
                ctx,
                connection.connection_id,
                request.entry_id,
            )?);
        }
        ClientOpcodeMessage::CMSG_ITEM_QUERY_SINGLE(request) => {
            super::query::item(ctx, request.item)
        }
        ClientOpcodeMessage::CMSG_NPC_TEXT_QUERY(request) => {
            super::query::npc_text(ctx, request.text_id)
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
            return Ok(crate::world::apply_set_sheathed(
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
                crate::character::played_total_now(ctx, &character),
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
            select_target(ctx, guid, selection.target.guid())?;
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
    if mover != guid && !super::motion_permit::is_confirmed_mover(ctx, guid, mover) {
        return Ok(());
    }
    let Some(change) = super::movement_orders::consume(ctx, player, mover, opcode, message) else {
        return Ok(());
    };
    let entity = crate::helpers::live_entity(ctx, mover)?;
    // A valid order still changes speed when its accompanying pose is stale or off-map.
    // Several rates can be acknowledged in one client tick.
    let rejected_speed = matches!(change, super::movement_orders::MovementChange::Speed(_))
        && !crate::world::valid_movement(entity.last_move_ms, &movement);
    if rejected_speed
        || (entity.dead
            && entity.player_flags & lyracore_shared::constants::player_flags::GHOST == 0)
    {
        let mut info = if rejected_speed {
            let flags = entity.movement_flags
                & (lyracore_shared::movement_flags::STEERING
                    | lyracore_shared::movement_flags::ROOT
                    | lyracore_shared::movement_flags::WALK_MODE);
            let mut stored = codec::ClientMovement::from_flags(flags).info().clone();
            stored.timestamp = entity.last_move_ms;
            stored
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
