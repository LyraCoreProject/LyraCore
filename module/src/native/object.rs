use lyracore_protocol::{
    codec,
    messages::{
        vanilla::{
            opcodes::ServerOpcodeMessage, SMSG_GAMEOBJECT_CUSTOM_ANIM,
            SMSG_GAMEOBJECT_DESPAWN_ANIM, SMSG_GAMEOBJECT_PAGETEXT, SMSG_GAMEOBJECT_RESET_STATE,
            SMSG_GAMEOBJECT_SPAWN_ANIM, SMSG_PLAY_MUSIC,
        },
        Guid,
    },
};
use lyracore_shared::constants::{go_activation, go_type};
use spacetimedb::{ReducerContext, Table};

use crate::gameobject::{game_gameobject_template, GameObject, SPELL_FOCUS};

pub(super) use crate::gameobject::script::server_id;

pub(crate) fn client_id(ctx: &ReducerContext, guid: u64) -> u64 {
    use crate::game_gameobject;
    if !crate::gameobject::is_gameobject_guid(guid) {
        return guid;
    }
    ctx.db
        .game_gameobject()
        .guid()
        .find(guid)
        .map_or(guid, |go| crate::gameobject::script::client_id(ctx, &go))
}

pub(super) fn quest_activation_entry(view: &codec::GameObjectView) -> Option<u32> {
    matches!(
        view.type_id,
        go_type::CHEST | go_type::GOOBER | go_type::QUESTGIVER | go_type::GENERIC | SPELL_FOCUS
    )
    .then_some(view.template_entry)
}

pub(super) fn quest_active(ctx: &ReducerContext, viewer: u64, entry: u32) -> bool {
    quest_activation(ctx, viewer, entry).unwrap_or(false)
}

// None means that no quest can activate the object for any viewer.
fn quest_activation(ctx: &ReducerContext, viewer: u64, entry: u32) -> Option<bool> {
    use crate::game_gameobject_loot;
    use crate::gameobject::game_gameobject_query;
    let template = ctx.db.game_gameobject_template().entry().find(entry)?;
    let mut needed = crate::quest::needs_gameobject(ctx, viewer, entry);
    if needed == Some(true) {
        return needed;
    }
    if template.type_id == go_type::QUESTGIVER {
        return Some(crate::quest::object_offers_quest(ctx, viewer, entry));
    }
    // GameObject::ActivateToQuest reads a different quest word per type.
    let word = match template.type_id {
        go_type::GOOBER => 1,
        go_type::GENERIC => 5,
        SPELL_FOCUS => 4,
        go_type::CHEST => 8,
        _ => return needed,
    };
    let id = ctx
        .db
        .game_gameobject_query()
        .entry()
        .find(entry)
        .and_then(|q| q.data.get(word).copied())
        .unwrap_or_default();
    if id > 0 {
        if crate::quest::quest_is_incomplete(ctx, viewer, id as u32) {
            return Some(true);
        }
        needed = Some(false);
    }
    if template.type_id != go_type::CHEST || template.data1 == 0 {
        return needed;
    }
    // ObjectMgr::LoadGameObjectForQuests admits the whole chest before
    // ActivateToQuest checks any of its items against this viewer's log.
    let drops: Vec<_> = ctx
        .db
        .game_gameobject_loot()
        .by_loot()
        .filter(template.data1)
        .collect();
    if id == 0 && !drops.iter().any(|drop| drop.quest_only) {
        return needed;
    }
    // HasQuestDropForPlayer tests ordinary and grouped drops too.
    Some(
        drops
            .iter()
            .any(|drop| crate::loot::killer_needs_item(ctx, Some(viewer), drop.item_entry)),
    )
}

pub(crate) fn refresh_quest_chests(ctx: &ReducerContext, viewer: u64) {
    QuestChests::default().refresh(ctx, viewer);
}

/// Only share across quest updates that leave the objects and their definitions unchanged.
#[derive(Default)]
pub(crate) struct QuestChests {
    unrelated: std::collections::BTreeSet<u64>,
}

impl QuestChests {
    pub(crate) fn refresh(&mut self, ctx: &ReducerContext, viewer: u64) {
        use crate::{
            aoi::{game_aoi_grant, GAME_OBJECT},
            game_gameobject,
        };
        if !super::has_world_session(ctx, viewer) {
            return;
        }
        let grants = ctx.db.game_aoi_grant();
        for grant in grants.by_viewer().filter((viewer, GAME_OBJECT)) {
            let Some(previous) = grant.chest_active else {
                continue;
            };
            if !previous && self.unrelated.contains(&grant.entity_guid) {
                continue;
            }
            let Some(go) = ctx.db.game_gameobject().guid().find(grant.entity_guid) else {
                continue;
            };
            let active = quest_activation(ctx, viewer, go.template_entry).unwrap_or_else(|| {
                self.unrelated.insert(go.guid);
                false
            });
            if previous != active {
                grant.set_chest_active(ctx, active);
                let (opcode, body) = codec::build_gameobject_activation_values(
                    crate::gameobject::script::client_id(ctx, &go),
                    go.animation_progress,
                    active,
                );
                super::send_raw_to_character(ctx, viewer, opcode, body);
            }
        }
    }
}

// GameObject::Update forces GAMEOBJECT_DYN_FLAGS at both restock boundaries,
// even if the viewer's activation bit has not changed.
pub(crate) fn restock_changed(ctx: &ReducerContext, object: &GameObject) {
    use crate::aoi::{game_aoi_grant, GAME_OBJECT};
    let client = crate::gameobject::script::client_id(ctx, object);
    for grant in ctx
        .db
        .game_aoi_grant()
        .by_subject()
        .filter((GAME_OBJECT, object.guid))
    {
        let (opcode, body) = codec::build_gameobject_activation_values(
            client,
            object.animation_progress,
            grant.chest_active.unwrap_or(false),
        );
        super::send_raw_to_character(ctx, grant.viewer_guid, opcode, body);
    }
}

pub(crate) fn page_text(ctx: &ReducerContext, player: u64, object: u64) {
    super::send_to_character(
        ctx,
        player,
        ServerOpcodeMessage::SMSG_GAMEOBJECT_PAGETEXT(SMSG_GAMEOBJECT_PAGETEXT {
            guid: Guid::new(client_id(ctx, object)),
        }),
        super::EncodeFailure::Panic,
    );
}

pub(crate) fn text_menu(ctx: &ReducerContext, player: u64, object: u64, text: u32) {
    let message = codec::build_gossip_message(client_id(ctx, object), text, Vec::new(), &[]);
    super::send_to_character(
        ctx,
        player,
        ServerOpcodeMessage::SMSG_GOSSIP_MESSAGE(Box::new(message)),
        super::EncodeFailure::Panic,
    );
}

pub(super) fn template_query(
    ctx: &ReducerContext,
    entry: u32,
) -> Option<crate::gameobject::GameObjectQuery> {
    use crate::gameobject::game_gameobject_query;
    ctx.db.game_gameobject_query().entry().find(entry)
}

pub(crate) fn view(
    ctx: &ReducerContext,
    object: &GameObject,
) -> Result<codec::GameObjectView, String> {
    let template = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
        .ok_or("GameObject has no template")?;
    let query = template_query(ctx, object.template_entry);
    let flags = interaction_flags(
        crate::encounter::dungeons::razorfen::gopher::visible_flags(
            object.template_entry,
            crate::encounter::dungeons::sunken_temple::hakkar::flags(
                ctx,
                object,
                crate::gameobject::script::flags(
                    ctx,
                    object.guid,
                    crate::gameobject::spawn_flags(ctx, object, &template, query.as_ref()),
                ),
            ),
        ),
        crate::gameobject::razorfen_downs::locked(ctx, object)
            || crate::gameobject::named_use::anub_door_used(ctx, object)
            || crate::encounter::dungeons::blackfathom::lit(ctx, object),
        crate::encounter::dungeons::uldaman::keystone_active(ctx, object),
    );
    let (state, flags) = activation_fields(
        object.state,
        template.type_id,
        flags,
        template.data1,
        match template.type_id {
            go_type::DOOR | go_type::BUTTON => {
                crate::gameobject::door_or_button_active(ctx, object.guid)
            }
            _ => object.respawn_at_micros != 0,
        },
    );
    // The gameplay template repacks data words. The query keeps the original
    // faction and transport.pause/startOpen, even for runtime replacements.
    let faction = lyracore_shared::battleground::alterac_beacon(object.template_entry)
        .map_or_else(|| query.as_ref().map_or(0, |q| q.faction), |b| b.0);
    let (creator_guid, caster_level) = crate::gameobject::script::spell_fields(ctx, object.guid);
    let (state, flags, level) = if template.type_id == go_type::ELEVATOR {
        let data = query.as_ref().map_or(&[][..], |q| q.data.as_slice());
        let pause = data.first().map_or(template.data0, |&word| word as u32);
        let start_open = data.get(1).map_or(template.data1 != 0, |&word| word != 0);
        // GameObject::Create ORs GO_FLAG_TRANSPORT and GO_FLAG_NODESPAWN.
        (
            u8::from(!start_open),
            flags | 0x08 | 0x20,
            if caster_level != 0 {
                caster_level
            } else {
                pause
            },
        )
    } else {
        (state, flags, caster_level)
    };
    Ok(codec::GameObjectView {
        guid: crate::gameobject::script::client_id_for_type(
            ctx,
            object,
            template.type_id == go_type::ELEVATOR,
        ),
        creator_guid,
        faction,
        level,
        template_entry: object.template_entry,
        flags,
        x: object.x,
        y: object.y,
        z: object.z,
        orientation: object.orientation,
        state,
        type_id: crate::gameobject::client_type(template.type_id, template.gather_skill_line),
        display_id: template.display_id,
        rotation_0: object.rotation_0,
        rotation_1: object.rotation_1,
        rotation_2: object.rotation_2,
        rotation_3: object.rotation_3,
        animation_progress: Some(object.animation_progress),
        art_kit: crate::pvp::plaguelands::banner_art(ctx, object),
        size: template.size,
    })
}

fn interaction_flags(template: u32, locked: bool, keystone_active: bool) -> u32 {
    if locked {
        template | 0x10 // SetFlag(GO_FLAG_NO_INTERACT)
    } else if keystone_active {
        0x04 // SetUInt32Value(GO_FLAG_INTERACT_COND) replaces the template flags.
    } else {
        template
    }
}

fn activation_fields(state: u8, kind: u8, flags: u32, settings: u32, active: bool) -> (u8, u32) {
    const GO_FLAG_IN_USE: u32 = 1;
    let in_use = active
        && match kind {
            go_type::DOOR | go_type::BUTTON => true,
            go_type::GOOBER => state == 1,
            _ => false,
        };
    let flags = if in_use {
        flags | GO_FLAG_IN_USE
    } else {
        flags
    };
    (visible_state(state, kind, settings, active), flags)
}

pub(crate) fn visible_state(state: u8, kind: u8, settings: u32, timed: bool) -> u8 {
    // Module closed/open states are the inverse of client READY/ACTIVE states.
    match state {
        0 => 1,
        // A custom animation leaves the client in READY while the goober is in use.
        1 if kind == go_type::GOOBER && timed => {
            u8::from(settings & go_activation::CUSTOM_ANIM != 0)
        }
        1 => 0,
        other => other,
    }
}

fn projected(object: &GameObject) -> (u32, u8, u32, [f32; 8]) {
    (
        object.template_entry,
        object.state,
        object.animation_progress,
        [
            object.x,
            object.y,
            object.z,
            object.orientation,
            object.rotation_0,
            object.rotation_1,
            object.rotation_2,
            object.rotation_3,
        ],
    )
}

/// Encounter changes can alter interaction flags without changing the pose.
pub(crate) fn flags_changed(ctx: &ReducerContext, object: &GameObject) {
    let Ok(view) = view(ctx, object) else { return };
    if view.type_id == go_type::SPELLCASTER {
        broadcast(
            ctx,
            object.guid,
            codec::build_gameobject_flags_values(&view),
        );
    } else {
        broadcast(ctx, object.guid, codec::build_door_state_values(&view));
    }
}

pub(crate) fn changed(ctx: &ReducerContext, old: &GameObject, object: &GameObject) {
    use super::game_native_player;
    let same_projection = projected(old) == projected(object);
    let timer_changed =
        object.state == 1 && (old.respawn_at_micros == 0) != (object.respawn_at_micros == 0);
    if (!timer_changed && same_projection) || ctx.db.game_native_player().count() == 0 {
        return;
    }
    let Ok(view) = self::view(ctx, object) else {
        return;
    };
    if same_projection && view.type_id != go_type::GOOBER {
        return;
    }
    if old.template_entry == object.template_entry && projected(old).3 == projected(object).3 {
        match view.type_id {
            go_type::DOOR
            | go_type::BUTTON
            | go_type::CHEST
            | go_type::GOOBER
            | go_type::TRAP
            | go_type::FISHING_NODE => {
                let Ok(previous) = self::view(ctx, old) else {
                    return;
                };
                let delta = Activation {
                    guid: object.guid,
                    previous,
                    view,
                };
                // Spell execution sends the loot window and execution log before
                // the map flushes changed object fields.
                let door = matches!(delta.view.type_id, go_type::DOOR | go_type::BUTTON);
                if door
                    && !crate::pass::with_open(|pass| !pass.object_owner_fields.is_empty())
                        .unwrap_or(false)
                {
                    return broadcast(
                        ctx,
                        object.guid,
                        codec::build_door_state_values(&delta.view),
                    );
                }
                if door
                    || (matches!(delta.view.type_id, go_type::CHEST | go_type::GOOBER)
                        && object.state == 1)
                {
                    let mut pending = Some(delta);
                    crate::pass::with_open(|pass| pass.activations.extend(pending.take()));
                    if let Some(delta) = pending {
                        delta.send(ctx);
                    }
                } else {
                    delta.send(ctx);
                }
                return;
            }
            _ => {}
        }
    }
    use crate::aoi::{game_aoi_grant, GAME_OBJECT};
    for grant in ctx
        .db
        .game_aoi_grant()
        .by_subject()
        .filter((GAME_OBJECT, object.guid))
    {
        let (opcode, body) =
            codec::build_gameobject_viewer_values(&view, grant.chest_active.unwrap_or(false));
        super::send_raw_to_character(ctx, grant.viewer_guid, opcode, body);
    }
}

pub(crate) struct Activation {
    guid: u64,
    previous: codec::GameObjectView,
    view: codec::GameObjectView,
}

impl Activation {
    fn send(self, ctx: &ReducerContext) {
        flush_activations(ctx, vec![self], Default::default());
    }
}

/// Map::SendObjectUpdates builds one UpdateData per viewer. Keep the
/// viewer-dependent object flags separate from private player fields.
pub(crate) fn flush_activations(
    ctx: &ReducerContext,
    activations: Vec<Activation>,
    owners: std::collections::BTreeMap<u64, codec::update_mask::UpdateMaskValues>,
) {
    use crate::aoi::{game_aoi_grant, GAME_OBJECT};
    let mut updates = std::collections::BTreeMap::<u64, codec::UpdateObject>::new();
    for activation in activations {
        for grant in ctx
            .db
            .game_aoi_grant()
            .by_subject()
            .filter((GAME_OBJECT, activation.guid))
        {
            let fields = codec::gameobject_state_fields(
                &activation.previous,
                &activation.view,
                grant.chest_active.unwrap_or(false),
            );
            updates
                .entry(grant.viewer_guid)
                .or_default()
                .push_values(activation.view.guid, &fields);
        }
    }
    for (owner, fields) in owners {
        if !fields.is_empty() {
            updates
                .entry(owner)
                .or_default()
                .push_values(owner, &fields);
        }
    }
    for (viewer, update) in updates {
        let packet = update.packet();
        super::send_raw_to_character(ctx, viewer, packet.opcode, packet.body);
    }
}

pub(super) fn broadcast(ctx: &ReducerContext, guid: u64, (opcode, body): (u16, Vec<u8>)) {
    super::visibility::broadcast_aoi(
        ctx,
        super::NativeAoi {
            layer: crate::aoi::GAME_OBJECT,
            entity_guid: guid,
            exclude_connection: None,
        },
        opcode,
        body,
    );
}

/// A GameObject casting a visual dummy spell on itself (Naga Beam).
pub(crate) fn self_cast(ctx: &ReducerContext, guid: u64, spell: u32) {
    spell_start(ctx, guid, spell, 0, client_id(ctx, guid));
    spell_go(ctx, guid, spell, guid, &[guid], &[]);
}

pub(crate) fn spell_start(ctx: &ReducerContext, guid: u64, spell: u32, ms: u32, target: u64) {
    let start = object_start(client_id(ctx, guid), spell, ms, target);
    broadcast_message(
        ctx,
        guid,
        ServerOpcodeMessage::SMSG_SPELL_START(Box::new(start)),
    );
}

// Spell::SendSpellStart and SendSpellGo leave unitCasterGuid empty for a GameObject.
fn object_start(
    guid: u64,
    spell: u32,
    ms: u32,
    target: u64,
) -> lyracore_protocol::messages::vanilla::SMSG_SPELL_START {
    let mut start = codec::build_spell_start(guid, spell, ms, target, None);
    start.caster = Guid::new(0);
    start
}

fn object_launch(
    guid: u64,
    spell: u32,
    target: u64,
) -> lyracore_protocol::messages::vanilla::SMSG_SPELL_GO {
    let mut go = codec::build_spell_go(guid, spell, target, None);
    go.caster = Guid::new(0);
    go
}

pub(crate) fn execute_log(
    ctx: &ReducerContext,
    guid: u64,
    spell: u32,
    entries: &[(u8, codec::ExecuteLog)],
) {
    if !entries.is_empty() {
        broadcast(
            ctx,
            guid,
            (
                codec::SMSG_SPELLLOGEXECUTE_OPCODE,
                codec::build_execute_log(client_id(ctx, guid), spell, entries),
            ),
        );
    }
}

pub(crate) fn spell_go(
    ctx: &ReducerContext,
    guid: u64,
    spell: u32,
    target: u64,
    hits: &[u64],
    misses: &[(u64, u8)],
) {
    use crate::{game_gameobject, game_spell};
    let mut go = object_launch(client_id(ctx, guid), spell, client_id(ctx, target));
    if let Some(kind @ (18 | 22)) = ctx
        .db
        .game_spell()
        .spell_id()
        .find(spell)
        .map(|s| s.first_unit_target)
    {
        if let Some(object) = ctx.db.game_gameobject().guid().find(guid) {
            let point = (object.x, object.y, object.z);
            if kind == 18 {
                go.targets = codec::with_destination(go.targets, point);
            } else {
                super::spell::set_source(&mut go.targets, point);
            }
        }
    }
    use lyracore_protocol::messages::vanilla::SpellMiss;
    go.misses = misses
        .iter()
        .take(u8::MAX as usize)
        .filter_map(|&(id, code)| {
            Some(SpellMiss {
                target: Guid::new(client_id(ctx, id)),
                miss_info: super::spell::cast_miss_info(code)?,
            })
        })
        .collect();
    go.hits.clear();
    for &id in hits {
        let hit = Guid::new(client_id(ctx, id));
        if go.hits.len() < u8::MAX as usize && !go.hits.contains(&hit) {
            go.hits.push(hit);
        }
    }
    // Spell::AddUnitTarget has no unit to hit on the return trip.
    let packet = super::spell::go_packet(go, crate::spell::CAST_MISS_IMMUNE);
    broadcast(ctx, guid, (packet.opcode, packet.body));
}

pub(crate) fn sound(ctx: &ReducerContext, guid: u64, id: u32) {
    broadcast(ctx, guid, codec::build_play_sound(id));
}

pub(crate) fn banner_art(ctx: &ReducerContext, guid: u64, art: u32, animation: u32) {
    use codec::update_mask::{idx, UpdateMaskValues};
    let mut fields = UpdateMaskValues::new();
    fields
        .set_u32(idx::GAMEOBJECT_ARTKIT, art)
        .set_u32(idx::GAMEOBJECT_DYN_FLAGS, 0)
        .set_u32(idx::GAMEOBJECT_ANIMPROGRESS, 100);
    broadcast(
        ctx,
        guid,
        codec::build_values_update_raw(client_id(ctx, guid), &fields),
    );
    custom_anim(ctx, guid, animation);
}

pub(crate) fn fish_missed(ctx: &ReducerContext, owner: u64, escaped: bool) {
    let packet = if escaped {
        ServerOpcodeMessage::SMSG_FISH_ESCAPED
    } else {
        ServerOpcodeMessage::SMSG_FISH_NOT_HOOKED
    };
    super::send_to_character(ctx, owner, packet, super::EncodeFailure::Panic);
}

pub(crate) fn music(ctx: &ReducerContext, guid: u64, sound_id: u32) {
    broadcast_message(
        ctx,
        guid,
        ServerOpcodeMessage::SMSG_PLAY_MUSIC(SMSG_PLAY_MUSIC { sound_id }),
    );
}

pub(crate) fn custom_anim(ctx: &ReducerContext, guid: u64, animation_id: u32) {
    broadcast_message(
        ctx,
        guid,
        ServerOpcodeMessage::SMSG_GAMEOBJECT_CUSTOM_ANIM(Box::new(SMSG_GAMEOBJECT_CUSTOM_ANIM {
            guid: Guid::new(client_id(ctx, guid)),
            animation_id,
        })),
    );
}

/// vmangos `GameObject::SendGameObjectReset`, for a PvP banner that returns after its slow open.
pub(crate) fn reset_state(ctx: &ReducerContext, guid: u64) {
    broadcast_message(
        ctx,
        guid,
        ServerOpcodeMessage::SMSG_GAMEOBJECT_RESET_STATE(SMSG_GAMEOBJECT_RESET_STATE {
            guid: Guid::new(client_id(ctx, guid)),
        }),
    );
}

// Totems use the GameObject packet, but their viewers track a world entity.
fn spawn_message(guid: u64) -> (u8, ServerOpcodeMessage) {
    let layer = if lyracore_shared::guid::is_gameobject(guid) {
        crate::aoi::GAME_OBJECT
    } else {
        crate::aoi::WORLD_ENTITY
    };
    (
        layer,
        ServerOpcodeMessage::SMSG_GAMEOBJECT_SPAWN_ANIM(SMSG_GAMEOBJECT_SPAWN_ANIM {
            guid: Guid::new(guid),
        }),
    )
}

pub(crate) fn spawn_anim(ctx: &ReducerContext, guid: u64) {
    let (layer, message) = spawn_message(guid);
    animate(ctx, guid, layer, message);
}

pub(crate) fn totem_despawn_anim(ctx: &ReducerContext, guid: u64) {
    animate(
        ctx,
        guid,
        crate::aoi::WORLD_ENTITY,
        ServerOpcodeMessage::SMSG_GAMEOBJECT_DESPAWN_ANIM(SMSG_GAMEOBJECT_DESPAWN_ANIM {
            guid: Guid::new(guid),
        }),
    );
}

fn animate(ctx: &ReducerContext, guid: u64, layer: u8, message: ServerOpcodeMessage) {
    let packet = super::bounded(message);
    super::visibility::broadcast_aoi(
        ctx,
        super::NativeAoi {
            layer,
            entity_guid: guid,
            exclude_connection: None,
        },
        packet.opcode,
        packet.body,
    );
}

pub(crate) fn despawn_anim(ctx: &ReducerContext, guid: u64) {
    broadcast_message(
        ctx,
        guid,
        ServerOpcodeMessage::SMSG_GAMEOBJECT_DESPAWN_ANIM(SMSG_GAMEOBJECT_DESPAWN_ANIM {
            guid: Guid::new(client_id(ctx, guid)),
        }),
    );
}

fn broadcast_message(ctx: &ReducerContext, guid: u64, message: ServerOpcodeMessage) {
    match lyracore_protocol::world::encode(&message) {
        Ok(packet) => broadcast(ctx, guid, (packet.opcode, packet.body)),
        Err(error) => spacetimedb::log::error!("GameObject {guid} message failed: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totems_and_slot_objects_animate_for_their_own_viewers() {
        use lyracore_shared::guid;
        for (id, expected) in [
            (guid::creature(2523, 1), crate::aoi::WORLD_ENTITY),
            (guid::compose(guid::GAMEOBJECT, 2), crate::aoi::GAME_OBJECT),
        ] {
            let (layer, message) = spawn_message(id);
            assert_eq!(layer, expected);
            let packet = lyracore_protocol::world::encode(&message).unwrap();
            assert_eq!(packet.opcode, 0x214);
            assert_eq!(packet.body, id.to_le_bytes());
        }
    }

    #[test]
    fn a_naga_beam_has_no_unit_caster_on_either_packet() {
        let beam = crate::gameobject::gameobject_guid(17);
        let start = object_start(beam, 19473, 0, beam);
        let go = object_launch(beam, 19473, beam);
        for (source, unit) in [(start.cast_item, start.caster), (go.cast_item, go.caster)] {
            assert_eq!((source, unit), (Guid::new(beam), Guid::new(0)));
        }
    }

    #[test]
    fn binding_names_the_stone_and_servant_without_a_unit_caster() {
        let stone = crate::gameobject::gameobject_guid(17);
        let servant = lyracore_shared::guid::creature(7668, 41);
        let go = object_launch(stone, 10805, servant);
        assert_eq!(go.cast_item, Guid::new(stone));
        assert_eq!(go.caster, Guid::new(0));
        assert_eq!(go.hits, [Guid::new(servant)]);
    }

    #[test]
    fn anub_adds_no_interact_and_the_keystone_replaces_flags_before_activation() {
        assert_eq!(interaction_flags(32, false, false), 32);
        assert_eq!(interaction_flags(32, true, false), 48);
        let seal = interaction_flags(32, false, true);
        assert_eq!(activation_fields(1, go_type::BUTTON, seal, 0, true), (0, 5));
        assert_eq!(
            activation_fields(0, go_type::BUTTON, seal, 0, false),
            (1, 4)
        );
    }

    #[test]
    fn door_and_button_flags_follow_activation_independently_of_pose() {
        for kind in [go_type::DOOR, go_type::BUTTON] {
            for settings in [0, go_activation::START_OPEN] {
                for (pose, wire) in [(0, 1), (1, 0), (2, 2)] {
                    assert_eq!(
                        activation_fields(pose, kind, 32, settings, false),
                        (wire, 32)
                    );
                    assert_eq!(
                        activation_fields(pose, kind, 32, settings, true),
                        (wire, 33)
                    );
                }
            }
        }
    }

    #[test]
    fn goober_custom_animation_keeps_ready_and_clears_in_use_on_reset() {
        let fields =
            |state, settings, timed| activation_fields(state, go_type::GOOBER, 32, settings, timed);
        assert_eq!(fields(1, 0, true), (0, 33));
        assert_eq!(fields(1, go_activation::CUSTOM_ANIM, true), (1, 33));
        assert_eq!(fields(0, go_activation::CUSTOM_ANIM, false), (1, 32));
        assert_eq!(fields(1, go_activation::CUSTOM_ANIM, false), (0, 32));
    }
}
