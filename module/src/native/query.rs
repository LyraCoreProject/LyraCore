use lyracore_protocol::{codec, messages::vanilla::opcodes::ServerOpcodeMessage};
use spacetimedb::{ConnectionId, ReducerContext, Table};

use super::game_native_world_connection;
use crate::game_hunter_pet_protocol;
use crate::gameobject::{game_gameobject_ritual, game_gameobject_template};
use crate::items::tables::game_page_text;
use crate::transport::game_transport;
use crate::{
    game_creature_template, game_item_template, game_meeting_stone, game_npc_text,
    game_npc_text_slot, game_spell, game_world_entity,
};

pub(super) fn creature(ctx: &ReducerContext, entry: u32) -> ServerOpcodeMessage {
    known_creature(ctx, entry).unwrap_or_else(|| {
        ServerOpcodeMessage::SMSG_CREATURE_QUERY_RESPONSE(Box::new(
            codec::build_missing_creature_query_response(entry),
        ))
    })
}

fn known_creature(ctx: &ReducerContext, entry: u32) -> Option<ServerOpcodeMessage> {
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

pub(super) fn gameobject(ctx: &ReducerContext, entry: u32) -> ServerOpcodeMessage {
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
                use lyracore_shared::constants::go_type;
                let (data0, data1, data2) = match row.type_id {
                    go_type::DOOR | go_type::BUTTON => Some((
                        u32::from(
                            row.data1 & lyracore_shared::constants::go_activation::START_OPEN != 0,
                        ),
                        row.lock_id,
                        row.data0,
                    )),
                    go_type::CAMERA | go_type::GOOBER => {
                        use crate::gameobject::game_gameobject_script_start;
                        let start = ctx.db.game_gameobject_script_start().entry().find(entry);
                        // A goober stores activation settings in place of the client query fields.
                        let data1 = if row.type_id == go_type::GOOBER {
                            start.as_ref().map_or(0, |s| s.quest_id)
                        } else {
                            row.data1
                        };
                        Some((row.lock_id, data1, start.map_or(0, |s| s.event_id)))
                    }
                    go_type::SPELLCASTER => {
                        use crate::gameobject::game_gameobject_script_start;
                        let party_only = ctx
                            .db
                            .game_gameobject_script_start()
                            .entry()
                            .find(entry)
                            .is_some_and(|s| s.party_only);
                        Some((row.data0, row.data1, u32::from(party_only)))
                    }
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
                    type_id: row.type_id,
                    display_id: row.display_id,
                    name: row.name,
                    data0,
                    data1,
                    data2,
                }
            })
    });
    ServerOpcodeMessage::SMSG_GAMEOBJECT_QUERY_RESPONSE(Box::new(
        codec::build_gameobject_query_response(entry, view.as_ref()),
    ))
}

pub(super) fn item(ctx: &ReducerContext, entry: u32) -> ServerOpcodeMessage {
    let view = ctx
        .db
        .game_item_template()
        .entry()
        .find(entry)
        .map(|template| {
            super::view::item_template(template, crate::items::item_set_of(ctx, entry))
        });
    let mut response = codec::build_item_query_response(entry, view.as_ref());
    if let Some(found) = &mut response.found {
        item_cooldowns(&mut found.spells, |id| {
            ctx.db.game_spell().spell_id().find(id)
        });
    }
    ServerOpcodeMessage::SMSG_ITEM_QUERY_SINGLE_RESPONSE(Box::new(response))
}

// vmangos ItemHandler.cpp uses spell defaults in the absence of item overrides.
// ItemTemplate retains the category override but not the two cooldown columns.
fn item_cooldowns(
    slots: &mut [lyracore_protocol::messages::vanilla::ItemSpells],
    mut lookup: impl FnMut(u32) -> Option<crate::Spell>,
) {
    for slot in slots {
        if slot.spell == 0 || slot.spell_category != 0 {
            continue;
        }
        let Some(spell) = lookup(slot.spell) else {
            continue;
        };
        slot.spell_category = spell.category;
        slot.spell_category_cooldown = spell.category_cooldown_ms as i32;
        // The imported cooldown is max(RecoveryTime, CategoryRecoveryTime).
        // A longer timer must be the spell’s own recovery time.
        if spell.cooldown_ms > spell.category_cooldown_ms {
            slot.spell_cooldown = spell.cooldown_ms as i32;
        }
    }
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
        known_creature(ctx, entry).ok_or_else(|| format!("creature {entry} does not exist"))?;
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
        if slots.is_empty() && !base.text.is_empty() {
            view.slots[0] = Some(codec::NpcTextSlotView {
                texts: [base.text.clone(), base.text],
                probability: 1.0,
                ..Default::default()
            });
        } else {
            slots.sort_by_key(|row| (row.slot_index, row.id));
            for row in slots {
                if let Some(slot) = view.slots.get_mut(usize::from(row.slot_index)) {
                    *slot = Some(codec::NpcTextSlotView {
                        texts: [row.text_male, row.text_female],
                        probability: row.probability,
                        language: row.language_id,
                        emotes: [
                            (row.emote_delay_1, row.emote_id_1),
                            (row.emote_delay_2, row.emote_id_2),
                            (row.emote_delay_3, row.emote_id_3),
                        ],
                    });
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

// vmangos `HandlePageTextQueryOpcode` words the answer for a page the World Source lacks.
const MISSING_PAGE_TEXT: &str = "Item page missing.";

/// The object GUID after the page ID is optional. A repeated page ends the chain.
pub(super) fn page_text(
    ctx: &ReducerContext,
    connection: ConnectionId,
    body: &[u8],
) -> Result<(), String> {
    if !matches!(body.len(), 4 | 12) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_spells_use_separate_recovery_and_category_timers() {
        let template = codec::ItemTemplateView {
            entry: 6948,
            spellid_1: 8690,
            spellid_2: 42,
            spellid_3: 43,
            spellid_5: 44,
            spell_categories: [0, 9, 0, 0, 0],
            ..Default::default()
        };
        let mut slots = codec::build_item_query_response(template.entry, Some(&template))
            .found
            .unwrap()
            .spells;
        item_cooldowns(&mut slots, |id| match id {
            8690 => Some(crate::Spell {
                category: 89,
                cooldown_ms: 3_600_000,
                category_cooldown_ms: 3_600_000,
                ..crate::Spell::blank(id, "Hearthstone")
            }),
            43 => None,
            44 => Some(crate::Spell {
                category: 7,
                cooldown_ms: 120_000,
                category_cooldown_ms: 30_000,
                ..crate::Spell::blank(id, "Independent recovery")
            }),
            _ => panic!("empty and overridden slots need no spell lookup"),
        });
        assert_eq!(
            slots.map(|s| (
                s.spell_category,
                s.spell_cooldown,
                s.spell_category_cooldown
            )),
            [
                (89, 0, 3_600_000),
                (9, 0, 0),
                (0, 0, 0),
                (0, -1, -1),
                (7, 120_000, 30_000),
            ]
        );
    }
}
