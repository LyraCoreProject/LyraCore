use lyracore_protocol::{codec, messages::vanilla::opcodes::ServerOpcodeMessage, world::Packet};
use spacetimedb::{ConnectionId, ReducerContext, Table};

use super::game_native_world_connection;
use crate::game_hunter_pet_protocol;
use crate::game_item_template;
use crate::gameobject::{
    game_gameobject_client_data, game_gameobject_ritual, game_gameobject_template,
};
use crate::items::tables::game_page_text;
use crate::transport::game_transport;
use crate::{
    game_creature_template, game_meeting_stone, game_npc_text, game_npc_text_slot,
    game_world_entity,
};

pub(super) fn creature(ctx: &ReducerContext, entry: u32) -> Option<ServerOpcodeMessage> {
    let row = ctx.db.game_creature_template().entry().find(entry)?;
    let view = codec::CreatureView {
        entry: row.entry,
        name: row.name,
        subname: row.subname,
        display_id: row.display_id,
        creature_type: u32::from(row.creature_type),
        creature_family: row.creature_family,
        type_flags: row.type_flags,
        rank: u32::from(row.rank),
        civilian: row.civilian,
        racial_leader: row.racial_leader,
    };
    Some(ServerOpcodeMessage::SMSG_CREATURE_QUERY_RESPONSE(Box::new(
        codec::build_creature_query_response(&view),
    )))
}

pub(super) fn gameobject(ctx: &ReducerContext, entry: u32) -> Result<Packet, String> {
    use lyracore_shared::constants::go_type;
    let transport =
        ctx.db
            .game_transport()
            .entry()
            .find(entry)
            .map(|row| codec::GameObjectTemplateView {
                type_id: lyracore_shared::constants::go_type::MO_TRANSPORT,
                display_id: row.display_id,
                name: row.name,
                data0: row.taxi_path_id,
                data1: row.move_speed,
                data2: row.accel_rate,
            });
    let view = transport.or_else(|| {
        ctx.db
            .game_gameobject_template()
            .entry()
            .find(entry)
            .map(|row| {
                let (data0, data1, data2) = match row.type_id {
                    go_type::MEETINGSTONE => ctx
                        .db
                        .game_meeting_stone()
                        .entry()
                        .find(entry)
                        .map(|stone| (stone.min_level, stone.max_level, stone.area_id)),
                    go_type::SUMMONING_RITUAL => ctx
                        .db
                        .game_gameobject_ritual()
                        .entry()
                        .find(entry)
                        .map(|ritual| {
                            (
                                ritual.required_participants,
                                ritual.spell_id,
                                ritual.anim_spell_id,
                            )
                        }),
                    _ => None,
                }
                .unwrap_or((row.data0, row.data1, 0));
                codec::GameObjectTemplateView {
                    type_id: if row.type_id == go_type::GATHER {
                        go_type::CHEST
                    } else {
                        row.type_id
                    },
                    display_id: row.display_id,
                    name: row.name,
                    data0,
                    data1,
                    data2,
                }
            })
    });
    let response = ServerOpcodeMessage::SMSG_GAMEOBJECT_QUERY_RESPONSE(Box::new(
        codec::build_gameobject_query_response(entry, view.as_ref()),
    ));
    let mut packet = lyracore_protocol::world::encode(&response)
        .map_err(|reason| format!("gameobject {entry} query response: {reason}"))?;
    // Import repurposes the first words for gameplay, including the Item and skill of a
    // gathering node. Its query must still carry the World Source's chest data.
    if let Some(template) = view {
        if let Some(source) = ctx.db.game_gameobject_client_data().entry().find(entry) {
            let skip = match template.type_id {
                go_type::MEETINGSTONE | go_type::SUMMONING_RITUAL | go_type::MO_TRANSPORT => 3 * 4,
                _ => 0,
            };
            let data = source
                .data
                .get(skip..24 * 4)
                .ok_or_else(|| format!("incomplete gameobject {entry} data"))?;
            let from = packet.body.len() - data.len();
            packet.body[from..].copy_from_slice(data);
        }
    }
    Ok(packet)
}

pub(super) fn item(ctx: &ReducerContext, entry: u32) -> ServerOpcodeMessage {
    let view = ctx
        .db
        .game_item_template()
        .entry()
        .find(entry)
        .map(|template| super::view::item_template(ctx, template));
    ServerOpcodeMessage::SMSG_ITEM_QUERY_SINGLE_RESPONSE(Box::new(
        codec::build_item_query_response(entry, view.as_ref()),
    ))
}

pub(crate) fn broadcast_item_query(ctx: &ReducerContext, entry: u32) -> Result<(), String> {
    let packet = lyracore_protocol::world::encode(&item(ctx, entry))
        .map_err(|reason| format!("item {entry} query response: {reason}"))?;
    for connection in ctx.db.game_native_world_connection().iter() {
        if matches!(
            connection.state,
            super::NativeWorldState::CharacterSelection { .. }
                | super::NativeWorldState::InWorld(_)
        ) {
            super::send_raw(
                ctx,
                connection.connection_id,
                packet.opcode,
                packet.body.clone(),
                false,
            );
        }
    }
    Ok(())
}

pub(crate) fn broadcast_creature_query(ctx: &ReducerContext, entry: u32) -> Result<(), String> {
    let response =
        creature(ctx, entry).ok_or_else(|| format!("creature {entry} does not exist"))?;
    let packet = lyracore_protocol::world::encode(&response)
        .map_err(|reason| format!("creature {entry} query response: {reason}"))?;
    for connection in ctx.db.game_native_world_connection().iter() {
        if matches!(
            connection.state,
            super::NativeWorldState::CharacterSelection { .. }
                | super::NativeWorldState::InWorld(_)
        ) {
            super::send_raw(
                ctx,
                connection.connection_id,
                packet.opcode,
                packet.body.clone(),
                false,
            );
        }
    }
    Ok(())
}

pub(super) fn npc_text(ctx: &ReducerContext, text_id: u32) -> ServerOpcodeMessage {
    let view = ctx.db.game_npc_text().text_id().find(text_id).map(|base| {
        let mut view = codec::NpcTextView::default();
        let mut slots: Vec<_> = ctx
            .db
            .game_npc_text_slot()
            .by_text_id()
            .filter(text_id)
            .collect();
        if slots.is_empty() {
            view.slots[0] = (base.text.clone(), base.text, 1.0);
        } else {
            slots.sort_by_key(|row| (row.slot_index, row.id));
            for row in slots {
                if let Some(slot) = view.slots.get_mut(usize::from(row.slot_index)) {
                    *slot = (row.text_male, row.text_female, row.probability);
                }
            }
        }
        view
    });
    ServerOpcodeMessage::SMSG_NPC_TEXT_UPDATE(Box::new(codec::build_npc_text_update(
        text_id,
        view.as_ref(),
    )))
}

pub(super) fn pet_name(
    ctx: &ReducerContext,
    guid: u64,
    pet_number: u32,
) -> Option<ServerOpcodeMessage> {
    let entity = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|entity| entity.owner_guid != 0)?;
    let view = if let Some(pet) = ctx
        .db
        .game_hunter_pet_protocol()
        .by_owner()
        .filter(entity.owner_guid)
        .find(|pet| pet.live_pet_guid == guid)
    {
        if pet.pet_id as u32 != pet_number {
            return None;
        }
        codec::PetNameView {
            pet_number,
            name: pet.name,
            name_timestamp: pet.name_timestamp,
        }
    } else {
        let template = ctx.db.game_creature_template().entry().find(entity.entry)?;
        codec::PetNameView {
            pet_number,
            name: template.name,
            name_timestamp: 0,
        }
    };
    Some(ServerOpcodeMessage::SMSG_PET_NAME_QUERY_RESPONSE(Box::new(
        codec::build_pet_name_query_response(&view),
    )))
}

/// vmangos `GameObject::Use` opens the page a goober's `data7` names for the Character using it.
pub(crate) fn goober_page(ctx: &ReducerContext, user_guid: u64, go_guid: u64, entry: u32) {
    let page = ctx
        .db
        .game_gameobject_client_data()
        .entry()
        .find(entry)
        .and_then(|row| row.data.get(28..32)?.try_into().ok())
        .map_or(0, u32::from_le_bytes);
    if page != 0 {
        super::send_raw_to_character(
            ctx,
            user_guid,
            codec::SMSG_GAMEOBJECT_PAGETEXT_OPCODE,
            go_guid.to_le_bytes().to_vec(),
        );
    }
}

// vmangos `HandlePageTextQueryOpcode` words the answer for a page the World Source lacks.
const MISSING_PAGE_TEXT: &str = "Item page missing.";

/// CMSG_PAGE_TEXT_QUERY: the page id, then optionally the guid of the object that holds the page,
/// which vmangos skips. Each page
/// of the chain from that page gets its own response, as vmangos sends them, so the client reads
/// the whole book at once. A page that repeats ends the chain, which vmangos never reaches because
/// its loader cuts a loop.
pub(super) fn page_text(
    ctx: &ReducerContext,
    connection: ConnectionId,
    body: &[u8],
) -> Result<(), String> {
    if body.len() != 4 && body.len() != 12 {
        return Err("invalid CMSG_PAGE_TEXT_QUERY body".into());
    }
    let mut next_page = u32::from_le_bytes(body[..4].try_into().map_err(|_| "short body")?);
    let pages = ctx.db.game_page_text();
    let mut sent = Vec::new();
    while next_page != 0 && !sent.contains(&next_page) {
        sent.push(next_page);
        let (text, following) = match pages.page_id().find(next_page) {
            Some(page) => (page.text, page.next_page),
            None => (MISSING_PAGE_TEXT.to_owned(), 0),
        };
        let (opcode, body) = codec::build_page_text_query_response(next_page, &text, following);
        super::send_raw(ctx, connection, opcode, body, false);
        next_page = following;
    }
    Ok(())
}
