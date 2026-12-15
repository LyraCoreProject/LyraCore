use crate::aoi::game_aoi_grant;
use crate::game_item_instance;
use crate::native::{self, game_native_player, game_native_world_connection};
use crate::{game_aura, game_corpse, game_dynamic_object, game_gameobject, game_world_entity};
use lyracore_protocol::codec::{self, update_mask::idx};
use spacetimedb::{reducer, table, ConnectionId, ReducerContext, Table};

#[table(accessor = game_native_conformance_projection, event)]
pub struct NativeConformanceProjection {
    #[primary_key]
    pub guid: u64,
    pub object_type: u8,
    pub owner_guid: u64,
    pub same_raid: bool,
    pub body_hex: String,
    pub extra_hex: String,
}

#[table(accessor = game_native_conformance_cache, index(accessor = by_connection, btree(columns = [connection_id])))]
pub struct NativeConformanceCache {
    #[primary_key]
    pub key: String,
    pub connection_id: ConnectionId,
    pub guid: u64,
    pub source: String,
}

crate::outside_table_catalog!(
    game_native_conformance_projection,
    game_native_conformance_cache
);

pub(super) fn close(ctx: &ReducerContext, connection_id: ConnectionId) {
    ctx.db
        .game_native_conformance_cache()
        .by_connection()
        .delete(connection_id);
}

fn encoded(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    guid: u64,
    full: bool,
    source: &impl std::fmt::Debug,
    build: impl FnOnce() -> Result<(codec::ObjectCreate, Option<Vec<u8>>), String>,
) -> Result<(String, String), String> {
    // Derived Debug covers added inputs; float bit patterns also distinguish NaN payloads.
    let source = format!("{source:?}");
    let key = format!("{connection_id}:{guid}");
    let cache = ctx.db.game_native_conformance_cache();
    if !full
        && cache
            .key()
            .find(&key)
            .is_some_and(|old| old.source == source)
    {
        return Ok((String::new(), String::new()));
    }
    let (create, extra) = build()?;
    let body_hex = hex(&create.packet().body);
    let extra_hex = extra.map_or_else(String::new, |body| hex(&body));
    cache.key().delete(&key);
    cache.insert(NativeConformanceCache {
        key,
        connection_id,
        guid,
        source,
    });
    Ok((body_hex, extra_hex))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn item_extra_fields(
    view: &codec::ItemInstanceView,
    contents: &[(u8, u64)],
    petition: Option<u32>,
) -> Option<Vec<u8>> {
    let mut mask = codec::update_mask::UpdateMaskValues::new();
    codec::set_item_followup_fields(&mut mask, view);
    if let Some(number) = petition {
        mask.set_u32(idx::ITEM_ENCHANTMENT, number);
    }
    for position in 0..view
        .container_slots
        .min(lyracore_shared::item::MAX_BAG_POSITIONS)
    {
        let item_guid = contents
            .iter()
            .find(|(index, _)| *index == position)
            .map_or(0, |(_, guid)| *guid);
        mask.set_u64(
            idx::CONTAINER_FIELD_SLOT_1 + u16::from(position) * 2,
            item_guid,
        );
    }
    (!mask.is_empty()).then(|| codec::build_values_update_raw(view.guid, &mask).1)
}

fn item_projection(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    view: &codec::ItemInstanceView,
    full: bool,
) -> Result<(String, String, u8, u64), String> {
    let mut contents: Vec<_> = if view.container_slots == 0 || view.bank_position != 0 {
        Vec::new()
    } else {
        crate::items::bag_contents(ctx, view.owner_guid, view.slot)
            .map(|item| (item.address().container().unwrap().1, item.guid))
            .collect()
    };
    contents.sort_unstable();
    let petition = if view.entry == lyracore_shared::guild::GUILD_CHARTER_ENTRY {
        use crate::guild::petition::game_guild_petition;
        ctx.db
            .game_guild_petition()
            .charter_item_guid()
            .find(view.guid)
            .filter(|row| row.owner_guid == view.owner_guid)
            .map(|row| row.petition_id)
    } else {
        None
    };
    let (body, extra) = encoded(
        ctx,
        connection_id,
        view.guid,
        full,
        &(view, &contents, petition),
        || {
            let extra = item_extra_fields(view, &contents, petition);
            Ok((codec::build_item_create_object(view), extra))
        },
    )?;
    Ok((
        body,
        extra,
        if view.container_slots == 0 { 1 } else { 2 },
        view.owner_guid,
    ))
}

fn entity_projection(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    guid: u64,
    viewer: u64,
    full: bool,
) -> Result<(String, String, u8, u64), String> {
    let entity = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .ok_or("projected WorldEntity is missing")?;
    let mut view = native::view::entity(ctx, &entity);
    let items = if entity.is_player() {
        native::view::items(ctx, guid)
    } else {
        Vec::new()
    };
    let buyback = if viewer == guid {
        native::economy::buyback(ctx, guid)
            .iter()
            .map(|row| {
                (
                    native::economy::buyback_item(ctx, row),
                    row.slot,
                    row.price,
                    row.timestamp,
                )
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let skills = if viewer == guid {
        native::book::skills(ctx, guid)
    } else {
        Vec::new()
    };
    let quests = if viewer == guid {
        // Rebuild the current session, including delivery credits since login.
        native::view::quests(ctx, guid, native::view::QuestProjection::Live)
    } else {
        Vec::new()
    };
    let party_log = if entity.is_player() {
        native::quest::party_log_ids(ctx, guid, viewer)
    } else {
        Vec::new()
    };
    if viewer != guid {
        view.npc_flags = native::visibility::visible_services(ctx, &entity, viewer);
        view.dynamic_flags = native::loot::dynamic_flags(ctx, &entity, viewer);
        view.player_flags =
            native::view::VisiblePlayerFlags::of(ctx, &entity, view.player_flags).to(viewer);
        (view.health, view.max_health) = native::health::VisibleHealth::of(ctx, &entity).to(viewer);
    }
    // These properties compare update fields, not CREATE movement blocks.
    view.x = 0.0;
    view.y = 0.0;
    view.z = 0.0;
    view.orientation = 0.0;
    view.last_move_ms = 0;
    view.movement_flags = 0;
    view.run_speed = 7.0;
    let explored = (viewer == guid).then(|| native::progression::explored_words(ctx, guid));
    let stats = (viewer == guid).then(|| native::view::sheet_stats(&entity));
    let damage_bonuses = (viewer == guid).then(|| crate::spell::bonuses::damage_fields(ctx, guid));
    let owner = (viewer == guid).then(|| {
        (
            native::view::defence(ctx, &entity),
            native::book::unspent_talent_points(ctx, guid, entity.level),
        )
    });
    let offhand = (viewer == guid).then(|| native::view::offhand_damage(ctx, &entity));
    let duel = if entity.is_player() {
        native::duel::player_fields(ctx, viewer, guid)
    } else {
        None
    };
    let power_costs = (viewer == guid).then(|| crate::spell::power_cost_fields(ctx, guid));
    let ammo = (viewer == guid).then(|| crate::client_state::ammo(ctx, guid));
    let field_bytes = (viewer == guid).then(|| native::logout::held_player_field_bytes(ctx, guid));
    let base_health = (viewer == guid).then(|| native::view::base_health(ctx, &entity));
    let resistances = (viewer == guid).then(|| {
        let auras: Vec<_> = ctx.db.game_aura().by_target().filter(guid).collect();
        crate::modifiers::resistance_values(ctx, &entity, &auras)
    });
    // What `PetReplay::send` sets after the CREATE: a pet's own fields and the owner's link to
    // its pet or charm.
    let mut replayed = native::pet::replay_of(ctx, &entity)
        .map(|replay| replay.unit_values(ctx, viewer))
        .unwrap_or_default();
    if viewer == guid {
        replayed.extend(native::pet::owner_link(ctx, viewer));
    }
    let (body, extra) = encoded(
        ctx,
        connection_id,
        guid,
        full,
        &(
            (
                &view,
                &replayed,
                duel,
                offhand.map(|damage| damage.map(f32::to_bits)),
            ),
            view.scale_x.to_bits(),
            &items,
            &buyback,
            &skills,
            (&quests, &party_log, &explored),
            &stats,
            &damage_bonuses,
            &power_costs,
            (&owner, ammo, field_bytes, base_health),
            stats.as_ref().map(|stats| stats.crit_pct.to_bits()),
            resistances.as_ref().map(|values| {
                (
                    values.buff.map(f32::to_bits),
                    values.malus.map(f32::to_bits),
                )
            }),
        ),
        || {
            let mut create = match &owner {
                Some((defence, points)) => codec::build_self_create_object(
                    &view, defence, *points, &items, &skills, &quests,
                ),
                None => codec::build_peer_create_object(&view, &items),
            }
            .map_err(|error| error.to_string())?;
            if viewer == entity.owner_guid {
                if let Some(pet) = native::pet::replay_of(ctx, &entity) {
                    pet.apply_initial_fields(ctx, &mut create);
                }
            }
            if let (Some(health), Some(values)) = (base_health, &resistances) {
                codec::set_create_defence_details(&mut create, health, values);
            }
            if let Some(words) = &explored {
                codec::set_create_explored_zones(&mut create, words);
            }
            if let Some(values) = &damage_bonuses {
                codec::set_create_damage_bonuses(&mut create, values);
            }
            if let Some(values) = &power_costs {
                codec::set_create_power_costs(&mut create, values);
            }
            if let Some((flag, team)) = duel {
                codec::set_create_duel(&mut create, flag, team);
            }
            if let Some(damage) = offhand {
                codec::set_create_offhand_damage(&mut create, damage);
            }
            if let Some(ammo @ 1..) = ammo {
                codec::set_create_ammo(&mut create, ammo);
            }
            if let Some(bytes) = field_bytes {
                codec::set_create_player_field_bytes(&mut create, bytes);
            }
            if !party_log.is_empty() {
                let (_, body) = native::quest::log_id_values(guid, &party_log);
                return Ok((create, Some(body)));
            }
            let sheet_extra = stats.as_ref().map(|stats| {
                let mut sheet = codec::update_mask::UpdateMaskValues::new();
                codec::set_sheet_stats(&mut sheet, stats);
                let mut buyback_fields = codec::update_mask::UpdateMaskValues::new();
                for index in 0..12u16 {
                    let (item, price, timestamp) = buyback
                        .iter()
                        .find(|(_, slot, _, _)| u16::from(*slot) == 69 + index)
                        .map_or((0, 0, 0), |(item, _, price, timestamp)| {
                            (item.guid, *price, *timestamp)
                        });
                    buyback_fields
                        .set_u64(idx::PLAYER_FIELD_VENDORBUYBACK_SLOT_1 + index * 2, item)
                        .set_u32(idx::PLAYER_FIELD_BUYBACK_PRICE_1 + index, price)
                        .set_u32(idx::PLAYER_FIELD_BUYBACK_TIMESTAMP_1 + index, timestamp);
                }
                [sheet, buyback_fields]
            });
            let replay_fields = replay_fields(guid, &replayed);
            let blocks: Vec<_> = sheet_extra
                .into_iter()
                .flatten()
                .chain((!replay_fields.is_empty()).then_some(replay_fields))
                .collect();
            let extra = (!blocks.is_empty()).then(|| {
                blocks
                    .iter()
                    .fold(codec::UpdateObject::new(), |update, fields| {
                        update.values(guid, fields)
                    })
                    .packet()
                    .body
            });
            Ok((create, extra))
        },
    )?;
    Ok((
        body,
        extra,
        if entity.is_player() { 4 } else { 3 },
        if entity.is_player() {
            guid
        } else {
            entity.owner_guid
        },
    ))
}

#[reducer]
pub fn debug_native_project(
    ctx: &ReducerContext,
    full: bool,
    advance_micros: u64,
) -> Result<(), String> {
    if advance_micros != 0 {
        crate::time::debug_advance_virtual_clock(
            ctx,
            advance_micros
                .try_into()
                .map_err(|_| "clock advance overflows")?,
        )?;
    }
    let connection_id = native::connection_id(ctx)?;
    let Some(player) = ctx
        .db
        .game_native_player()
        .connection_id()
        .find(connection_id)
    else {
        // A logout leaves the World Session at Character selection, with nothing to project.
        return match ctx
            .db
            .game_native_world_connection()
            .connection_id()
            .find(connection_id)
            .map(|connection| connection.state)
        {
            Some(native::NativeWorldState::CharacterSelection { .. }) => {
                close(ctx, connection_id);
                Ok(())
            }
            _ => Err("conformance Character is not in world".into()),
        };
    };
    let viewer = player.character_guid;
    let buyback = native::economy::buyback(ctx, viewer)
        .iter()
        .map(|row| native::economy::buyback_item(ctx, row))
        .collect::<Vec<_>>();
    let guids = ctx
        .db
        .game_aoi_grant()
        .by_viewer()
        .filter(viewer)
        .map(|grant| grant.entity_guid)
        .chain(
            ctx.db
                .game_item_instance()
                .by_owner_guid()
                .filter(viewer)
                .map(|item| item.guid),
        )
        .chain(buyback.iter().map(|item| item.guid))
        .collect::<std::collections::BTreeSet<_>>();
    let cache = ctx.db.game_native_conformance_cache();
    for old in cache.by_connection().filter(connection_id) {
        if !guids.contains(&old.guid) {
            cache.key().delete(old.key);
        }
    }
    let table = ctx.db.game_native_conformance_projection();
    // Duel flags are sent directly to the participants, outside the AOI grant table.
    if let Some(duel) = crate::duel::duel_involving(ctx, viewer) {
        if let Some(flag) = native::duel::flag_create(ctx, &duel) {
            table.insert(NativeConformanceProjection {
                guid: duel.client_flag_guid(ctx),
                object_type: 5,
                owner_guid: duel.initiator_guid,
                same_raid: crate::group::same_group(ctx, viewer, duel.initiator_guid),
                body_hex: hex(&flag.packet().body),
                extra_hex: String::new(),
            });
        }
    }
    for guid in guids {
        let grant = ctx
            .db
            .game_aoi_grant()
            .by_viewer()
            .filter(viewer)
            .find(|grant| grant.entity_guid == guid);
        let mut client_guid = guid;
        let (body_hex, extra_hex, object_type, owner_guid) = if let Some(grant) = grant {
            match grant.layer {
                crate::aoi::WORLD_ENTITY => {
                    entity_projection(ctx, connection_id, guid, viewer, full)?
                }
                crate::aoi::GAME_OBJECT => {
                    let object = ctx
                        .db
                        .game_gameobject()
                        .guid()
                        .find(guid)
                        .ok_or("projected GameObject is missing")?;
                    let view = native::object::view(ctx, &object)?;
                    client_guid = view.guid;
                    let active = matches!(
                        view.type_id,
                        lyracore_shared::constants::go_type::CHEST
                            | lyracore_shared::constants::go_type::QUESTGIVER
                    )
                    .then(|| native::object::quest_active(ctx, viewer, view.template_entry));
                    let (body, extra) = encoded(
                        ctx,
                        connection_id,
                        guid,
                        full,
                        &(
                            &view,
                            active,
                            [
                                view.x,
                                view.y,
                                view.z,
                                view.orientation,
                                view.rotation_0,
                                view.rotation_1,
                                view.rotation_2,
                                view.rotation_3,
                                view.size,
                            ]
                            .map(f32::to_bits),
                        ),
                        || {
                            let mut create = codec::build_gameobject_create_object(&view);
                            if let Some(active) = active {
                                codec::set_create_gameobject_activation(&mut create, active);
                            }
                            Ok((
                                create,
                                Some(codec::build_gameobject_rotation_values(&view).1),
                            ))
                        },
                    )?;
                    (body, extra, 5, 0)
                }
                crate::aoi::CORPSE => {
                    let corpse = ctx
                        .db
                        .game_corpse()
                        .guid()
                        .find(guid)
                        .ok_or("projected Corpse is missing")?;
                    {
                        let source =
                            spacetimedb::sats::bsatn::to_vec(&corpse).map_err(|e| e.to_string())?;
                        let (body, extra) =
                            encoded(ctx, connection_id, guid, full, &source, || {
                                Ok((native::death::create(&corpse), None))
                            })?;
                        (body, extra, 7, corpse.owner_guid)
                    }
                }
                crate::aoi::DYNAMIC_OBJECT => {
                    let object = ctx
                        .db
                        .game_dynamic_object()
                        .guid()
                        .find(guid)
                        .ok_or("projected DynamicObject is missing")?;
                    let source =
                        spacetimedb::sats::bsatn::to_vec(&object).map_err(|e| e.to_string())?;
                    let (body, extra) = encoded(ctx, connection_id, guid, full, &source, || {
                        Ok((
                            codec::build_dynamicobject_create_object(
                                guid,
                                object.caster_guid,
                                object.spell_id,
                                object.x,
                                object.y,
                                object.z,
                                object.radius_yd,
                            ),
                            None,
                        ))
                    })?;
                    (body, extra, 6, object.caster_guid)
                }
                crate::aoi::TRANSPORT => (
                    hex(&native::transport::create(ctx, guid)?.packet().body),
                    String::new(),
                    5,
                    0,
                ),
                _ => return Err("unknown AOI layer".into()),
            }
        } else if let Some(item) = ctx.db.game_item_instance().guid().find(guid) {
            if item.owner_guid != viewer {
                return Err("item is not visible to conformance Character".into());
            }
            let view = native::view::item(ctx, &item);
            item_projection(ctx, connection_id, &view, full)?
        } else if let Some(view) = buyback.iter().find(|item| item.guid == guid) {
            item_projection(ctx, connection_id, view, full)?
        } else {
            return Err(format!(
                "object {guid} is not visible to conformance Character"
            ));
        };
        let same_raid = crate::group::same_group(ctx, viewer, owner_guid);
        table.insert(NativeConformanceProjection {
            guid: client_guid,
            object_type,
            owner_guid,
            same_raid,
            body_hex,
            extra_hex,
        });
    }
    Ok(())
}

fn replay_fields(guid: u64, replayed: &[(u16, Vec<u8>)]) -> codec::update_mask::UpdateMaskValues {
    let mut replay_fields = codec::update_mask::UpdateMaskValues::new();
    for (_, body) in replayed {
        for update in codec::values_mask::parse_values_updates(body) {
            if update.guid == guid {
                for (index, value) in update.fields {
                    replay_fields.set_u32(index, value);
                }
            }
        }
    }
    replay_fields
}

#[test]
fn fresh_projection_keeps_the_owner_link_and_the_pets_name_stamp_separate() {
    let owner = 7;
    let pet = 0xf140_0000_0000_0007;
    let packets = [
        codec::build_owner_summon_values(owner, pet),
        codec::build_pet_name_timestamp(pet, 123),
    ];
    let link = replay_fields(owner, &packets);
    assert_eq!(link.get(idx::UNIT_SUMMON), Some(7));
    assert_eq!(link.get(idx::UNIT_SUMMON + 1), Some(0xf140_0000));
    assert_eq!(link.get(idx::UNIT_PET_NAME_TIMESTAMP), None);
    let identity = replay_fields(pet, &packets);
    assert_eq!(identity.get(idx::UNIT_PET_NAME_TIMESTAMP), Some(123));
    assert_eq!(identity.get(idx::UNIT_SUMMON), None);
}

#[test]
fn fresh_charter_projection_replays_the_petition_number_on_the_charter_only() {
    let charter = 0x4000_8000_0000_0052;
    let view = codec::ItemInstanceView {
        guid: charter,
        ..Default::default()
    };
    let updates = [(169, item_extra_fields(&view, &[], Some(1)).unwrap())];
    assert_eq!(
        replay_fields(charter, &updates).get(idx::ITEM_ENCHANTMENT),
        Some(1)
    );
    assert_eq!(
        replay_fields(charter + 1, &updates).get(idx::ITEM_ENCHANTMENT),
        None
    );
}

#[test]
fn fresh_item_projection_combines_enchantments_charges_and_bag_links() {
    let view = codec::ItemInstanceView {
        guid: 0x4000_8000_0000_0052,
        container_slots: 2,
        random_property_enchant_ids: [11, 12, 13],
        temporary_enchantment: codec::TemporaryEnchantmentView {
            enchantment: 40,
            duration_ms: 53781,
            charges: 3,
        },
        spell_charges: [0, -2, 0, 0, 0],
        ..Default::default()
    };
    let body = item_extra_fields(&view, &[(1, 99)], None).unwrap();
    let fields = replay_fields(view.guid, &[(169, body)]);
    let delivered = replay_fields(
        view.guid,
        &[codec::build_item_followup_values(&view).unwrap()],
    );
    for (index, word) in delivered.iter() {
        assert_eq!(fields.get(index), Some(word));
    }
    for (offset, word) in [(3, 40), (4, 53781), (5, 3), (9, 11), (12, 12), (15, 13)] {
        assert_eq!(fields.get(idx::ITEM_ENCHANTMENT + offset), Some(word));
    }
    assert_eq!(
        fields.get(idx::ITEM_SPELL_CHARGES + 1),
        Some((-2i32) as u32)
    );
    assert_eq!(fields.get(idx::CONTAINER_FIELD_SLOT_1 + 2), Some(99));
}
