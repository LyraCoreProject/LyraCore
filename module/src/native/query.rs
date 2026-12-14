pub(crate) mod discovery;
use lyracore_protocol::{codec, messages::vanilla::opcodes::ServerOpcodeMessage};
use spacetimedb::{ConnectionId, ReducerContext, Table};

use super::{game_native_world_connection, locale};
use crate::creatures::catalogue::game_creature_pet_spell_list;
use crate::gameobject::{
    game_gameobject_query, game_gameobject_ritual, game_gameobject_template, GameObjectQuery,
};
use crate::items::tables::{game_item_query, game_page_text, ItemQuery};
use crate::transport::game_transport;
use crate::{
    game_creature_template, game_item_template, game_meeting_stone, game_npc_text,
    game_npc_text_slot, game_spell,
};
use crate::{game_hunter_pet_protocol, game_world_entity};
use lyracore_shared::constants::go_type;
use lyracore_shared::constants::localized_text as field;

pub(super) fn creature(ctx: &ReducerContext, entry: u32, locale: u8) -> ServerOpcodeMessage {
    known_creature(ctx, entry, locale).unwrap_or_else(|| {
        ServerOpcodeMessage::SMSG_CREATURE_QUERY_RESPONSE(Box::new(
            codec::build_missing_creature_query_response(entry),
        ))
    })
}

fn known_creature(ctx: &ReducerContext, entry: u32, locale: u8) -> Option<ServerOpcodeMessage> {
    let mut row = ctx.db.game_creature_template().entry().find(entry)?;
    locale::apply(ctx, locale, field::CREATURE, entry, &mut row.name);
    locale::apply(ctx, locale, field::SUBNAME, entry, &mut row.subname);
    let view = codec::CreatureView {
        entry: row.entry,
        name: row.name,
        subname: row.subname,
        display_id: row.display_id,
        creature_type: u32::from(row.creature_type),
        creature_family: row.creature_family,
        type_flags: row.type_flags,
        rank: u32::from(row.rank),
        pet_spell_list_id: ctx
            .db
            .game_creature_pet_spell_list()
            .entry()
            .find(entry)
            .map_or(0, |list| list.list_id),
        civilian: row.civilian,
        racial_leader: row.racial_leader,
    };
    Some(ServerOpcodeMessage::SMSG_CREATURE_QUERY_RESPONSE(Box::new(
        codec::build_creature_query_response(&view),
    )))
}

pub(super) fn gameobject(
    ctx: &ReducerContext,
    connection: ConnectionId,
    entry: u32,
    locale: u8,
) -> Result<(), String> {
    let details = ctx.db.game_gameobject_query().entry().find(entry);
    let transport = ctx.db.game_transport().entry().find(entry).map(|row| {
        let mut view = codec::GameObjectTemplateView {
            type_id: go_type::MO_TRANSPORT,
            display_id: row.display_id,
            name: row.name,
            ..Default::default()
        };
        view.data[..3].copy_from_slice(&[row.taxi_path_id, row.move_speed, row.accel_rate]);
        view
    });
    let mut view = transport.or_else(|| {
        ctx.db
            .game_gameobject_template()
            .entry()
            .find(entry)
            .map(|row| {
                let mut view = codec::GameObjectTemplateView {
                    type_id: crate::gameobject::client_type(row.type_id, row.gather_skill_line),
                    display_id: row.display_id,
                    name: row.name,
                    ..Default::default()
                };
                if details.is_some() {
                    return view;
                }
                // Older imports and hand-authored templates have only gameplay fields.
                let (data0, data1, data2) = match row.type_id {
                    go_type::CHEST => Some((row.lock_id, row.data1, 0)),
                    // The stored pair is an item and a skill requirement, not a lock and loot ID.
                    go_type::GATHER if row.gather_skill_line != 0 => Some((0, 0, 0)),
                    go_type::FISHING_HOLE => Some((row.data0, row.data1, 0)),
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
                            view.data[7] = start.as_ref().map_or(0, |s| s.page_id);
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
                view.data[..3].copy_from_slice(&[data0, data1, data2]);
                view
            })
    });
    if let Some(view) = &mut view {
        gameobject_details(view, details);
        locale::apply(ctx, locale, field::GAMEOBJECT, entry, &mut view.name);
    }
    let packet = lyracore_protocol::world::gameobject_query(entry, view.as_ref())
        .map_err(|error| error.to_string())?;
    super::send_raw(ctx, connection, packet.opcode, packet.body, false);
    Ok(())
}

fn gameobject_details(view: &mut codec::GameObjectTemplateView, details: Option<GameObjectQuery>) {
    if let Some(details) = details {
        view.icon = details.icon;
        for (word, value) in view.data.iter_mut().zip(details.data) {
            *word = value as u32;
        }
    }
    if view.type_id >= 31 {
        // ObjectMgr replaces invalid client types with an empty generic object.
        view.type_id = go_type::GENERIC;
        view.data.fill(0);
    }
}

pub(super) fn item(
    ctx: &ReducerContext,
    entry: u32,
    locale: u8,
    privileged: bool,
) -> ServerOpcodeMessage {
    let view = ctx
        .db
        .game_item_template()
        .entry()
        .find(entry)
        .filter(|t| discovery::visible(ctx, privileged, entry, t.extra_flags))
        .map(|template| {
            super::view::item_template(template, crate::items::item_set_of(ctx, entry))
        });
    let mut response = codec::build_item_query_response(entry, view.as_ref());
    if let Some(found) = &mut response.found {
        let details = ctx.db.game_item_query().entry().find(entry);
        if let Some(row) = &details {
            item_details(found, row);
        }
        locale::apply(ctx, locale, field::ITEM, entry, &mut found.name1);
        locale::apply(
            ctx,
            locale,
            field::DESCRIPTION,
            entry,
            &mut found.description,
        );
        item_cooldowns(&mut found.spells, details.as_ref(), |id| {
            ctx.db.game_spell().spell_id().find(id)
        });
    }
    ServerOpcodeMessage::SMSG_ITEM_QUERY_SINGLE_RESPONSE(Box::new(response))
}

// The gameplay template sums primary stats and keeps only the first damage range.
// Preserve the source slots, including gaps and zero-valued types, on the wire.
fn item_details(
    found: &mut lyracore_protocol::messages::vanilla::SMSG_ITEM_QUERY_SINGLE_RESPONSE_found,
    row: &ItemQuery,
) {
    found.description.clone_from(&row.description);
    found.language = row.page_language.try_into().unwrap_or_default();
    found.page_text_material = row.page_material.try_into().unwrap_or_default();
    found.material = row.material as u32;
    found.required_city_rank = row.required_city_rank;
    found.ammo_type = row.ammo_type;
    found.ranged_range_modification = row.range_mod;
    found.area = row.area_bound.try_into().unwrap_or_default();
    found.map = row.map_bound.try_into().unwrap_or_default();
    for (stat, (&ty, &value)) in found
        .stats
        .iter_mut()
        .zip(row.stat_types.iter().zip(&row.stat_values))
    {
        stat.stat_type = ty.try_into().unwrap_or_default();
        stat.value = value;
    }
    for (damage, ((&min, &max), &school)) in found.damages.iter_mut().zip(
        row.damage_min
            .iter()
            .zip(&row.damage_max)
            .zip(&row.damage_school),
    ) {
        damage.damage_minimum = min;
        damage.damage_maximum = max;
        damage.school = school.try_into().unwrap_or_default();
    }
}

fn item_cooldowns(
    slots: &mut [lyracore_protocol::messages::vanilla::ItemSpells],
    details: Option<&ItemQuery>,
    mut lookup: impl FnMut(u32) -> Option<crate::Spell>,
) {
    for (index, slot) in slots.iter_mut().enumerate() {
        if slot.spell == 0 {
            continue;
        }
        let Some(spell) = lookup(slot.spell) else {
            *slot = lyracore_protocol::messages::vanilla::ItemSpells {
                spell_cooldown: -1,
                spell_category_cooldown: -1,
                ..Default::default()
            };
            continue;
        };
        let timers = details.and_then(|row| {
            row.cooldowns
                .get(index)
                .zip(row.category_cooldowns.get(index))
        });
        match timers {
            // Either nonnegative timer selects all three item fields, even category zero.
            Some((&cooldown, &category)) if cooldown >= 0 || category >= 0 => {
                slot.spell_cooldown = cooldown;
                slot.spell_category_cooldown = category;
                continue;
            }
            // Operator templates and older imports have only the category.
            None if slot.spell_category != 0 => continue,
            _ => {}
        }
        slot.spell_category = spell.category;
        slot.spell_category_cooldown = spell.category_cooldown_ms as i32;
        slot.spell_cooldown = spell.spell_recovery_ms() as i32;
    }
}

fn broadcast_query(
    ctx: &ReducerContext,
    build: impl Fn(u8, bool) -> Result<ServerOpcodeMessage, String>,
) -> Result<(), String> {
    let mut packets = std::collections::BTreeMap::new();
    for connection in ctx.db.game_native_world_connection().iter() {
        let account = match connection.state {
            super::NativeWorldState::CharacterSelection { account_id } => account_id,
            super::NativeWorldState::InWorld(active) => active.account_id,
            _ => continue,
        };
        let locale = locale::session(ctx, account);
        let privileged = crate::auth::gm_level(ctx, account) > 0;
        let packet = match packets.entry((locale, privileged)) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => e.insert(
                lyracore_protocol::world::encode(&build(locale, privileged)?)
                    .map_err(|error| error.to_string())?,
            ),
        };
        super::send_raw(
            ctx,
            connection.connection_id,
            packet.opcode,
            packet.body.clone(),
            false,
        );
    }
    Ok(())
}

pub(crate) fn broadcast_item_query(ctx: &ReducerContext, entry: u32) -> Result<(), String> {
    broadcast_query(ctx, |locale, privileged| {
        Ok(item(ctx, entry, locale, privileged))
    })
}

pub(crate) fn broadcast_creature_query(ctx: &ReducerContext, entry: u32) -> Result<(), String> {
    broadcast_query(ctx, |locale, _| {
        known_creature(ctx, entry, locale).ok_or_else(|| format!("creature {entry} does not exist"))
    })
}

pub(super) fn npc_text(ctx: &ReducerContext, text_id: u32, locale: u8) -> ServerOpcodeMessage {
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
            for mut row in slots {
                locale::apply(
                    ctx,
                    locale,
                    field::MALE,
                    row.broadcast_id,
                    &mut row.text_male,
                );
                locale::apply(
                    ctx,
                    locale,
                    field::FEMALE,
                    row.broadcast_id,
                    &mut row.text_female,
                );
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
    if let Some((number, name, name_timestamp)) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .and_then(|pet| crate::creatures::pet_spell::demon_identity(ctx, &pet))
    {
        return (number == pet_number).then(|| {
            ServerOpcodeMessage::SMSG_PET_NAME_QUERY_RESPONSE(Box::new(
                codec::build_pet_name_query_response(&codec::PetNameView {
                    pet_number,
                    name,
                    name_timestamp,
                }),
            ))
        });
    }
    let pet_id = super::pet::queried_pet(crate::creatures::live_pet_kind(ctx, guid), pet_number)?;
    let pet = ctx
        .db
        .game_hunter_pet_protocol()
        .pet_id()
        .find(pet_id)
        .filter(|pet| pet.live_pet_guid == guid)?;
    let view = codec::PetNameView {
        pet_number,
        name: pet.name,
        name_timestamp: pet.name_timestamp,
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
    lang: u8,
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
        let (mut text, following) = match pages.page_id().find(next_page) {
            Some(page) => (page.text, page.next_page),
            None => (MISSING_PAGE_TEXT.to_owned(), 0),
        };
        locale::apply(ctx, lang, field::PAGE, next_page, &mut text);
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
    fn gameobject_query_restores_gathering_chests_and_sanitizes_invalid_types() {
        assert_eq!(
            crate::gameobject::client_type(go_type::GATHER, 186),
            go_type::CHEST
        );
        let mut view = codec::GameObjectTemplateView {
            type_id: crate::gameobject::client_type(go_type::FISHING_HOLE, 0),
            ..Default::default()
        };
        let mut data = vec![0; 24];
        data[3..6].copy_from_slice(&[1, 2, 4]);
        data[23] = -1;
        gameobject_details(
            &mut view,
            Some(GameObjectQuery {
                entry: 1731,
                icon: "Interact".into(),
                data,
                faction: 0,
            }),
        );
        assert_eq!(view.type_id, go_type::FISHING_HOLE);
        assert_eq!(view.icon, "Interact");
        assert_eq!(&view.data[3..6], &[1, 2, 4]);
        assert_eq!(view.data[23], u32::MAX);

        view.type_id = 31;
        gameobject_details(&mut view, None);
        assert_eq!(view.type_id, go_type::GENERIC);
        assert_eq!(view.data, [0; 24]);
    }

    #[test]
    fn item_query_preserves_template_slots_and_timer_overrides() {
        let row = ItemQuery {
            entry: 1933,
            description: "An inscription".into(),
            page_language: 1,
            page_material: 2,
            material: -1,
            required_city_rank: 1,
            ammo_type: 4,
            range_mod: 0.0,
            area_bound: 12,
            map_bound: 1,
            stat_types: vec![1, 0, 7, 0, 0, 0, 0, 0, 0, 3],
            stat_values: vec![10, 15, -2, 0, 0, 0, 0, 0, 0, 4],
            damage_min: vec![1., 3., 0., 0., 8.],
            damage_max: vec![2., 7., 0., 0., 11.],
            damage_school: vec![0, 2, 0, 0, 4],
            cooldowns: vec![300_000, -1, -1, 0, 0],
            category_cooldowns: vec![-1, 0, -1, 0, 0],
        };
        let template = codec::ItemTemplateView {
            entry: row.entry,
            class: 2,
            subclass: 19,
            spellid_1: 8736,
            spellid_2: 2,
            spellid_3: 3,
            spellid_4: 4,
            spell_categories: [0, 9, 8, 7, 0],
            ..Default::default()
        };
        let mut found = codec::build_item_query_response(row.entry, Some(&template))
            .found
            .unwrap();
        item_details(&mut found, &row);
        item_cooldowns(&mut found.spells, Some(&row), |id| {
            (id != 4).then(|| crate::Spell {
                category: 89,
                cooldown_ms: 500,
                category_cooldown_ms: 200,
                ..crate::Spell::blank(id, "Default")
            })
        });
        assert_eq!(found.description, "An inscription");
        assert_eq!(found.language.as_int(), 1);
        assert_eq!(found.page_text_material.as_int(), 2);
        assert_eq!(found.material, u32::MAX);
        assert_eq!((found.required_city_rank, found.ammo_type), (1, 4));
        assert_eq!(found.ranged_range_modification, 0.0);
        assert_eq!((found.area.as_int(), found.map.as_int()), (12, 1));
        assert_eq!(
            found.stats.map(|s| s.stat_type.as_int()),
            [1, 0, 7, 0, 0, 0, 0, 0, 0, 3]
        );
        assert_eq!(
            found.stats.map(|s| s.value),
            [10, 15, -2, 0, 0, 0, 0, 0, 0, 4]
        );
        assert_eq!(found.damages[1].damage_minimum, 3.0);
        assert_eq!(found.damages[4].damage_maximum, 11.0);
        assert_eq!(found.damages[4].school.as_int(), 4);
        assert_eq!(
            found.spells.map(|s| (
                s.spell,
                s.spell_category,
                s.spell_cooldown,
                s.spell_category_cooldown
            )),
            [
                (8736, 0, 300_000, -1),
                (2, 9, -1, 0),
                (3, 89, 500, 200),
                (0, 0, -1, -1),
                (0, 0, -1, -1)
            ]
        );
    }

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
        item_cooldowns(&mut slots, None, |id| match id {
            8690 => Some(crate::Spell {
                category: 89,
                cooldown_ms: 3_600_000,
                category_cooldown_ms: 3_600_000,
                ..crate::Spell::blank(id, "Hearthstone")
            }),
            42 => Some(crate::Spell::blank(id, "Category only")),
            43 => None,
            44 => Some(crate::Spell {
                category: 7,
                cooldown_ms: 120_000,
                category_cooldown_ms: 30_000,
                ..crate::Spell::blank(id, "Independent recovery")
            }),
            _ => panic!("empty slots need no spell lookup"),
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
                (0, -1, -1),
                (0, -1, -1),
                (7, 120_000, 30_000),
            ]
        );
    }
}
