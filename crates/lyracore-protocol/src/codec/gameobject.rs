use super::update_mask::{idx, ObjectKind, UpdateMaskValues};
use super::update_object::{CreateFreshness, CreateMovement, ObjectCreate};
use super::values::build_values_update_raw;
use wow_world_messages::vanilla::{
    SMSG_GAMEOBJECT_QUERY_RESPONSE_found, Vector3d, SMSG_GAMEOBJECT_QUERY_RESPONSE,
};

#[derive(Clone, Debug, Default)]
pub struct GameObjectView {
    pub guid: u64,
    pub creator_guid: u64,
    pub faction: u32,
    pub level: u32,
    pub template_entry: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    pub state: u8,
    pub type_id: u8,
    pub display_id: u32,
    pub rotation_0: f32,
    pub rotation_1: f32,
    pub rotation_2: f32,
    pub rotation_3: f32,
    /// Objects without placement data use 100 on creation.
    pub animation_progress: Option<u32>,
    pub art_kit: u32,
    pub flags: u32,
    pub size: f32,
}

fn object_scale_x(size: f32) -> f32 {
    if size > 0.0 {
        size
    } else {
        1.0
    }
}

#[derive(Clone, Debug, Default)]
pub struct GameObjectTemplateView {
    pub type_id: u8,
    pub display_id: u32,
    pub name: String,
    pub icon: String,
    pub data: [u32; 24],
}

fn placed(x: f32, y: f32, z: f32, orientation: f32) -> CreateMovement {
    CreateMovement::Position {
        position: Vector3d { x, y, z },
        orientation,
        transport_progress_ms: None,
    }
}

fn set_gameobject_pose(fields: &mut UpdateMaskValues, x: f32, y: f32, z: f32, orientation: f32) {
    fields
        .set_f32(idx::GAMEOBJECT_POS_X, x)
        .set_f32(idx::GAMEOBJECT_POS_Y, y)
        .set_f32(idx::GAMEOBJECT_POS_Z, z)
        .set_f32(idx::GAMEOBJECT_FACING, orientation);
}

/// GO_DYNFLAG_LO_ACTIVATE is viewer-specific, including on the initial CREATE.
pub fn set_create_gameobject_activation(create: &mut ObjectCreate, active: bool) {
    create
        .fields_mut()
        .set_u32(idx::GAMEOBJECT_DYN_FLAGS, u32::from(active));
}

pub fn build_gameobject_activation_values(
    guid: u64,
    progress: u32,
    active: bool,
) -> (u16, Vec<u8>) {
    let mut fields = UpdateMaskValues::new();
    fields
        .set_u32(idx::GAMEOBJECT_DYN_FLAGS, u32::from(active))
        .set_u32(idx::GAMEOBJECT_ANIMPROGRESS, progress);
    build_values_update_raw(guid, &fields)
}

pub fn build_gameobject_create_object(go: &GameObjectView) -> ObjectCreate {
    build_gameobject_create_with_progress(go, None)
}

pub fn build_gameobject_create_with_progress(
    go: &GameObjectView,
    transport_progress_ms: Option<u32>,
) -> ObjectCreate {
    let mut fields = UpdateMaskValues::new();
    fields
        .set_u32(idx::OBJECT_ENTRY, go.template_entry)
        .set_u64(idx::GAMEOBJECT_CREATED_BY, go.creator_guid)
        .set_f32(idx::OBJECT_SCALE_X, object_scale_x(go.size))
        .set_u32(idx::GAMEOBJECT_FACTION, go.faction)
        .set_u32(idx::GAMEOBJECT_LEVEL, go.level)
        .set_u32(idx::GAMEOBJECT_FLAGS, go.flags)
        .set_u32(idx::GAMEOBJECT_DISPLAYID, go.display_id)
        .set_u32(idx::GAMEOBJECT_STATE, u32::from(go.state))
        .set_u32(idx::GAMEOBJECT_TYPE_ID, u32::from(go.type_id))
        .set_u32(idx::GAMEOBJECT_ARTKIT, go.art_kit)
        .set_u32(
            idx::GAMEOBJECT_ANIMPROGRESS,
            go.animation_progress.unwrap_or(100),
        );
    set_gameobject_rotation(&mut fields, go);
    set_gameobject_pose(&mut fields, go.x, go.y, go.z, go.orientation);
    ObjectCreate::new(
        go.guid,
        ObjectKind::GameObject,
        CreateFreshness::New,
        CreateMovement::Position {
            position: Vector3d {
                x: go.x,
                y: go.y,
                z: go.z,
            },
            orientation: go.orientation,
            transport_progress_ms,
        },
        fields,
    )
}

#[derive(Clone, Debug, Default)]
pub struct TransportView {
    pub faction: u32,
    pub guid: u64,
    pub entry: u32,
    pub display_id: u32,
    pub size: f32,
    pub flags: u32,
    pub orientation: f32,
    pub path_progress_ms: u32,
}

const GAMEOBJECT_TYPE_MO_TRANSPORT: u32 = 15;
const GO_STATE_READY: u32 = 1;

/// The client moves an MO_TRANSPORT along its TaxiPathNode path from `path_progress_ms` alone.
pub fn build_transport_create_object(transport: &TransportView) -> ObjectCreate {
    let mut fields = UpdateMaskValues::new();
    fields
        .set_u32(idx::OBJECT_ENTRY, transport.entry)
        .set_f32(idx::OBJECT_SCALE_X, object_scale_x(transport.size))
        .set_u32(idx::GAMEOBJECT_DISPLAYID, transport.display_id)
        .set_u32(idx::GAMEOBJECT_FACTION, transport.faction)
        .set_u32(idx::GAMEOBJECT_FLAGS, transport.flags)
        .set_u32(idx::GAMEOBJECT_STATE, GO_STATE_READY)
        .set_u32(idx::GAMEOBJECT_TYPE_ID, GAMEOBJECT_TYPE_MO_TRANSPORT)
        .set_u32(idx::GAMEOBJECT_ANIMPROGRESS, 100);
    // GameObject.h:234-237. Ships use the taxi path origin, with the
    // current heading only in movement. ShipTransport::Create never sets
    // the stationary position or facing value fields.
    ObjectCreate::new(
        transport.guid,
        ObjectKind::GameObject,
        CreateFreshness::New,
        CreateMovement::Position {
            position: Vector3d {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            orientation: transport.orientation,
            transport_progress_ms: Some(transport.path_progress_ms),
        },
        fields,
    )
}

pub fn build_gameobject_flags_values(go: &GameObjectView) -> (u16, Vec<u8>) {
    let mut fields = UpdateMaskValues::new();
    fields
        .set_u32(idx::GAMEOBJECT_FLAGS, go.flags)
        .set_u32(idx::GAMEOBJECT_DYN_FLAGS, 0);
    gameobject_update(go, fields)
}

/// A stationary door changes state without resending its pose or rotation.
pub fn build_door_state_values(go: &GameObjectView) -> (u16, Vec<u8>) {
    let mut fields = UpdateMaskValues::new();
    fields
        .set_u32(idx::GAMEOBJECT_FLAGS, go.flags)
        .set_u32(idx::GAMEOBJECT_STATE, u32::from(go.state))
        .set_u32(idx::GAMEOBJECT_DYN_FLAGS, 0);
    gameobject_update(go, fields)
}

/// Object::BuildValuesUpdate includes dynamic flags and animation even when unchanged.
pub fn gameobject_state_fields(
    previous: &GameObjectView,
    go: &GameObjectView,
    active: bool,
) -> UpdateMaskValues {
    let mut fields = UpdateMaskValues::new();
    // SwitchDoorOrButton changes IN_USE alongside the pose. Both snapshots
    // read the same live activation row when an update is deferred.
    use lyracore_shared::constants::go_type::{BUTTON, DOOR};
    if previous.flags != go.flags
        || (previous.state != go.state && matches!(go.type_id, BUTTON | DOOR))
    {
        fields.set_u32(idx::GAMEOBJECT_FLAGS, go.flags);
    }
    if previous.state != go.state {
        fields.set_u32(idx::GAMEOBJECT_STATE, u32::from(go.state));
    }
    fields.set_u32(idx::GAMEOBJECT_DYN_FLAGS, u32::from(active));
    gameobject_fields(go, fields)
}

pub fn build_gameobject_values(go: &GameObjectView) -> (u16, Vec<u8>) {
    build_gameobject_viewer_values(go, false)
}

pub fn build_gameobject_viewer_values(go: &GameObjectView, active: bool) -> (u16, Vec<u8>) {
    let mut fields = UpdateMaskValues::new();
    fields
        .set_u32(idx::OBJECT_ENTRY, go.template_entry)
        .set_f32(idx::OBJECT_SCALE_X, object_scale_x(go.size))
        .set_u32(idx::GAMEOBJECT_FLAGS, go.flags)
        .set_u32(idx::GAMEOBJECT_DISPLAYID, go.display_id)
        .set_u32(idx::GAMEOBJECT_STATE, u32::from(go.state))
        .set_u32(idx::GAMEOBJECT_TYPE_ID, u32::from(go.type_id));
    set_gameobject_pose(&mut fields, go.x, go.y, go.z, go.orientation);
    set_gameobject_rotation(&mut fields, go);
    if active {
        fields.set_u32(idx::GAMEOBJECT_DYN_FLAGS, 1);
    }
    gameobject_update(go, fields)
}

pub fn build_gameobject_rotation_values(go: &GameObjectView) -> (u16, Vec<u8>) {
    let mut fields = UpdateMaskValues::new();
    set_gameobject_rotation(&mut fields, go);
    gameobject_update(go, fields)
}

fn set_gameobject_rotation(fields: &mut UpdateMaskValues, go: &GameObjectView) {
    // GameObject::UpdateRotationFields preserves pitch and roll independently.
    let (z, w) = if go.rotation_2 == 0.0 && go.rotation_3 == 0.0 {
        let half = f64::from(go.orientation) * 0.5;
        (half.sin() as f32, half.cos() as f32)
    } else {
        (go.rotation_2, go.rotation_3)
    };
    for (offset, value) in (0..).zip([go.rotation_0, go.rotation_1, z, w]) {
        fields.set_f32(idx::GAMEOBJECT_ROTATION + offset, value);
    }
}

// vmangos Object::BuildValuesUpdate forces dynamic flags and animation progress on non-transport VALUES.
fn gameobject_update(go: &GameObjectView, fields: UpdateMaskValues) -> (u16, Vec<u8>) {
    build_values_update_raw(go.guid, &gameobject_fields(go, fields))
}

fn gameobject_fields(go: &GameObjectView, mut fields: UpdateMaskValues) -> UpdateMaskValues {
    use lyracore_shared::constants::go_type::{ELEVATOR, MO_TRANSPORT};
    let transport = matches!(go.type_id, ELEVATOR | MO_TRANSPORT);
    if !transport && fields.get(idx::GAMEOBJECT_DYN_FLAGS).is_none() {
        fields.set_u32(idx::GAMEOBJECT_DYN_FLAGS, 0);
    }
    if let Some(progress) = go.animation_progress.filter(|_| !transport) {
        fields.set_u32(idx::GAMEOBJECT_ANIMPROGRESS, progress);
    }
    fields
}

pub fn build_gameobject_query_response(
    entry: u32,
    template: Option<&GameObjectTemplateView>,
) -> SMSG_GAMEOBJECT_QUERY_RESPONSE {
    match template {
        None => SMSG_GAMEOBJECT_QUERY_RESPONSE {
            entry_id: entry | 0x8000_0000,
            found: None,
        },
        Some(t) => SMSG_GAMEOBJECT_QUERY_RESPONSE {
            entry_id: entry,
            found: Some(SMSG_GAMEOBJECT_QUERY_RESPONSE_found {
                info_type: t.type_id as u32,
                display_id: t.display_id,
                name1: t.name.clone(),
                name2: String::new(),
                name3: String::new(),
                name4: String::new(),
                name5: t.icon.clone(),
                raw_data: std::array::from_fn(|i| t.data[i]),
            }),
        },
    }
}

// vmangos `DynamicObject::Create`: DYNAMIC_OBJECT_AREA_SPELL, and for Flare bytes 0x10 with the
// radius doubled.
const FLARE: u32 = 1543;

fn dynamicobject_bytes_and_radius(spell_id: u32, radius: f32) -> (u32, f32) {
    if matches!(spell_id, 6196 | 6197 | 21171 | 21425) {
        (2, 0.0) // DYNAMIC_OBJECT_FARSIGHT_FOCUS
    } else if spell_id == FLARE {
        (0x10, radius * 2.0)
    } else {
        (1, radius)
    }
}

pub fn build_dynamicobject_create_object(
    guid: u64,
    caster_guid: u64,
    spell_id: u32,
    x: f32,
    y: f32,
    z: f32,
    radius: f32,
) -> ObjectCreate {
    let (bytes, radius) = if guid & lyracore_shared::guid::SIGHT_FOCUS_TAG != 0 {
        (2, 0.0)
    } else {
        dynamicobject_bytes_and_radius(spell_id, radius)
    };
    let mut fields = UpdateMaskValues::new();
    fields
        .set_u32(idx::OBJECT_ENTRY, spell_id)
        .set_f32(idx::OBJECT_SCALE_X, 1.0)
        .set_u64(idx::DYNAMICOBJECT_CASTER, caster_guid)
        .set_u32(idx::DYNAMICOBJECT_BYTES, bytes)
        .set_u32(idx::DYNAMICOBJECT_SPELLID, spell_id)
        .set_f32(idx::DYNAMICOBJECT_RADIUS, radius)
        .set_f32(idx::DYNAMICOBJECT_POS_X, x)
        .set_f32(idx::DYNAMICOBJECT_POS_Y, y)
        .set_f32(idx::DYNAMICOBJECT_POS_Z, z)
        .set_f32(idx::DYNAMICOBJECT_FACING, 0.0);
    ObjectCreate::new(
        guid,
        ObjectKind::DynamicObject,
        CreateFreshness::New,
        placed(x, y, z, 0.0),
        fields,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::test_fixtures::{sent, sent_raw};
    use crate::codec::values::write_packed_guid_u64;
    use std::f32::consts::FRAC_1_SQRT_2;

    #[test]
    fn deferred_switches_include_in_use_even_when_both_views_read_the_new_flags() {
        use lyracore_shared::constants::go_type::{BUTTON, CHEST, DOOR};
        for (state, flags) in [(0, 33), (1, 32)] {
            for type_id in [BUTTON, DOOR, CHEST] {
                let go = GameObjectView {
                    type_id,
                    state,
                    flags,
                    ..Default::default()
                };
                let old = GameObjectView {
                    state: 1 - state,
                    ..go.clone()
                };
                let fields = gameobject_state_fields(&old, &go, false);
                assert_eq!(
                    fields.get(idx::GAMEOBJECT_FLAGS),
                    (type_id != CHEST).then_some(flags)
                );
                assert_eq!(fields.get(idx::GAMEOBJECT_STATE), Some(u32::from(state)));
            }
        }
    }

    #[test]
    fn gate_changes_preserve_template_flags_and_send_only_the_activation_fields() {
        let mut go = GameObjectView {
            guid: 7,
            type_id: lyracore_shared::constants::go_type::DOOR,
            flags: 32,
            state: 1,
            animation_progress: Some(100),
            ..Default::default()
        };
        assert_eq!(
            sent(&build_gameobject_create_object(&go).packet()).field(idx::GAMEOBJECT_FLAGS),
            Some(32)
        );
        for (state, flags) in [(0, 32), (1, 33), (0, 33), (1, 32)] {
            go.state = state;
            go.flags = flags;
            let create = sent(&build_gameobject_create_object(&go).packet());
            assert_eq!(create.field(idx::GAMEOBJECT_FLAGS), Some(flags));
            let values = sent_raw(&build_gameobject_values(&go));
            assert_eq!(values.field(idx::GAMEOBJECT_FLAGS), Some(flags));
            let update = sent_raw(&build_door_state_values(&go));
            assert_eq!(update.field(idx::GAMEOBJECT_FLAGS), Some(flags));
            assert_eq!(update.field(idx::GAMEOBJECT_STATE), Some(u32::from(state)));
            assert_eq!(update.field(idx::GAMEOBJECT_DYN_FLAGS), Some(0));
            assert_eq!(update.field(idx::GAMEOBJECT_ANIMPROGRESS), Some(100));
            assert_eq!(update.field(idx::OBJECT_ENTRY), None);
            assert_eq!(update.field(idx::GAMEOBJECT_POS_X), None);
        }
    }

    #[test]
    fn quest_chest_activation_is_private_to_each_create_and_can_be_cleared_in_view() {
        let chest = GameObjectView {
            guid: 7,
            type_id: 3,
            ..Default::default()
        };
        let shared = build_gameobject_create_object(&chest);
        let mut eligible = shared.clone();
        set_create_gameobject_activation(&mut eligible, true);
        assert_eq!(
            sent(&eligible.packet()).field(idx::GAMEOBJECT_DYN_FLAGS),
            Some(1)
        );
        assert_eq!(
            sent(&shared.packet()).field(idx::GAMEOBJECT_DYN_FLAGS),
            Some(0)
        );
        for active in [false, true] {
            let update = sent_raw(&build_gameobject_activation_values(7, 100, active));
            assert_eq!(
                update.field(idx::GAMEOBJECT_DYN_FLAGS),
                Some(u32::from(active))
            );
            assert_eq!(update.field(idx::GAMEOBJECT_ANIMPROGRESS), Some(100));
            assert_eq!(update.field(idx::GAMEOBJECT_STATE), None);
        }
    }

    #[test]
    fn spell_object_create_shows_the_original_level_and_owner() {
        let object = build_gameobject_create_object(&GameObjectView {
            guid: 5,
            creator_guid: 42,
            level: 37,
            ..Default::default()
        });
        let create = sent(&object.packet());
        assert_eq!(create.field(idx::GAMEOBJECT_CREATED_BY), Some(42));
        assert_eq!(create.field(idx::GAMEOBJECT_LEVEL), Some(37));
    }

    #[test]
    fn banners_include_the_current_art_kit_for_late_viewers() {
        let go = GameObjectView {
            guid: 5,
            template_entry: 182106,
            art_kit: 21,
            ..Default::default()
        };
        let create = sent(&build_gameobject_create_object(&go).packet());
        assert_eq!(create.field(idx::GAMEOBJECT_ARTKIT), Some(21));
    }

    #[test]
    fn gameobject_animation_progress_omits_zero_only_on_create() {
        for progress in [0, 37, 100, u32::MAX] {
            let go = GameObjectView {
                guid: 1,
                type_id: 3,
                animation_progress: Some(progress),
                ..Default::default()
            };
            let create = sent(&build_gameobject_create_object(&go).packet());
            assert_eq!(
                create.field(idx::GAMEOBJECT_ANIMPROGRESS),
                (progress != 0).then_some(progress)
            );
            for update in [
                build_gameobject_values(&go),
                build_gameobject_rotation_values(&go),
            ] {
                assert_eq!(
                    sent_raw(&update).field(idx::GAMEOBJECT_ANIMPROGRESS),
                    Some(progress)
                );
            }
        }
    }

    #[test]
    fn transport_values_do_not_force_animation_progress() {
        for type_id in [11, 15] {
            let go = GameObjectView {
                guid: 1,
                type_id,
                animation_progress: Some(37),
                ..Default::default()
            };
            let values = sent_raw(&build_gameobject_values(&go));
            assert_eq!(values.field(idx::GAMEOBJECT_ANIMPROGRESS), None);
        }
    }

    #[test]
    fn gameobject_changes_use_values_without_resending_the_object_type() {
        let go = GameObjectView {
            guid: 1,
            state: 1,
            x: 12.0,
            y: -7.0,
            z: 3.0,
            orientation: 1.5,
            ..Default::default()
        };
        let (opcode, body) = build_gameobject_values(&go);
        let values = sent_raw(&(opcode, body.clone()));
        assert_eq!(values.update_type, 0, "GameObject change must use VALUES");
        assert_eq!(values.field(idx::GAMEOBJECT_STATE), Some(1));
        assert_eq!(values.float(idx::GAMEOBJECT_POS_X), Some(12.0));
        assert_eq!(values.float(idx::GAMEOBJECT_POS_Y), Some(-7.0));
        assert_eq!(values.float(idx::GAMEOBJECT_POS_Z), Some(3.0));
        assert_eq!(values.float(idx::GAMEOBJECT_FACING), Some(1.5));
        assert_eq!(&body[..8], &[1, 0, 0, 0, 0, 0, 1, 1]);
        let bits = u32::from_le_bytes(body[9..13].try_into().unwrap());
        assert_eq!(bits & (1 << 2), 0);
    }

    #[test]
    fn gameobject_create_object_carries_descriptor_fields_and_serializes() {
        let go = GameObjectView {
            guid: lyracore_shared::guid::compose(lyracore_shared::guid::GAMEOBJECT, 1),
            creator_guid: 0xf130_0000_0000_0017,
            faction: 35,
            level: 0,
            template_entry: 50100,
            x: -8949.0,
            y: -139.0,
            z: 83.5,
            orientation: 0.0,
            state: 1,
            type_id: 3,
            display_id: 259,
            rotation_0: 0.0,
            rotation_1: 0.0,
            rotation_2: 0.0,
            rotation_3: 0.0,
            animation_progress: None,
            art_kit: 0,
            flags: 0,
            size: 0.7,
        };
        let create = sent(&build_gameobject_create_object(&go).packet());
        assert_eq!(create.update_type, 3, "CREATE_OBJECT2");
        assert_eq!(create.guid, go.guid);
        assert_eq!(create.object_type, Some(5), "TYPEID_GAMEOBJECT");
        assert_eq!(create.field(idx::OBJECT_ENTRY), Some(50100));
        assert_eq!(create.field(idx::GAMEOBJECT_FACTION), Some(35));
        assert_eq!(create.field(idx::GAMEOBJECT_LEVEL), None);
        assert_eq!(create.field(idx::GAMEOBJECT_CREATED_BY), Some(0x17));
        assert_eq!(
            create.field(idx::GAMEOBJECT_CREATED_BY + 1),
            Some(0xf130_0000)
        );
        assert_eq!(create.field(idx::GAMEOBJECT_DISPLAYID), Some(259));
        assert_eq!(create.field(idx::GAMEOBJECT_STATE), Some(1));
        assert_eq!(create.field(idx::GAMEOBJECT_TYPE_ID), Some(3));
        assert_eq!(create.float(idx::OBJECT_SCALE_X), Some(0.7));
    }

    #[test]
    fn remote_views_create_zero_radius_farsight_focus_objects() {
        for spell in [6196, 6197, 21171, 21425] {
            assert_eq!(super::dynamicobject_bytes_and_radius(spell, 8.0), (2, 0.0));
        }
    }

    #[test]
    fn long_sight_uses_a_focus_instead_of_an_area_spell() {
        use lyracore_shared::guid;
        const AREA_SPELL: u32 = 10;
        let focus = guid::compose(guid::DYNAMIC_OBJECT, guid::SIGHT_FOCUS_TAG | 9);
        let create =
            sent(&build_dynamicobject_create_object(focus, 9, AREA_SPELL, 7., 3., 0., 8.).packet());
        assert_eq!(create.field(idx::DYNAMICOBJECT_BYTES), Some(2));
        assert_eq!(create.float(idx::DYNAMICOBJECT_RADIUS), None);
    }

    #[test]
    fn flare_sends_dynamic_object_bytes_0x10_and_twice_its_radius() {
        let guid = lyracore_shared::guid::compose(lyracore_shared::guid::DYNAMIC_OBJECT, 1);
        for (spell_id, bytes, radius) in [(10, 1, 8.0), (1543, 0x10, 16.0)] {
            let create = sent(
                &build_dynamicobject_create_object(guid, 2, spell_id, 1.0, 2.0, 3.0, 8.0).packet(),
            );
            assert_eq!(create.field(idx::DYNAMICOBJECT_BYTES), Some(bytes));
            assert_eq!(create.float(idx::DYNAMICOBJECT_RADIUS), Some(radius));
            assert_eq!(create.field(idx::DYNAMICOBJECT_SPELLID), Some(spell_id));
        }
    }

    #[test]
    fn transport_create_flags_the_packet_and_ends_its_movement_block_with_path_progress() {
        let transport = TransportView {
            faction: 35,
            guid: lyracore_shared::guid::compose(lyracore_shared::guid::MO_TRANSPORT, 176_244),
            entry: 176_244,
            display_id: 3015,
            size: 1.0,
            flags: 40,
            orientation: 2.0,
            path_progress_ms: 123_456,
        };
        let packet = build_transport_create_object(&transport).packet();
        let create = sent(&packet);
        assert_eq!(create.update_type, 3, "a Transport must use CREATE_OBJECT2");
        assert_eq!(create.object_type, Some(5));
        assert_eq!(create.field(idx::GAMEOBJECT_TYPE_ID), Some(15));
        assert_eq!(create.field(idx::GAMEOBJECT_FACTION), Some(35));
        assert_eq!(create.field(idx::GAMEOBJECT_FLAGS), Some(40));
        assert_eq!(create.field(idx::GAMEOBJECT_DISPLAYID), Some(3015));
        // Block count, has_transport and CREATE_OBJECT2, then a 6-byte packed GUID and the type.
        assert_eq!(&packet.body[..6], &[1, 0, 0, 0, 1, 3]);
        let movement = 6 + 6 + 1;
        assert_eq!(packet.body[movement - 1], 5, "GameObject object type");
        assert_eq!(packet.body[movement], 0x02 | 0x10 | 0x40);
        assert_eq!(&packet.body[movement + 1..movement + 13], &[0; 12]);
        assert_eq!(
            &packet.body[movement + 13..movement + 17],
            &2.0_f32.to_le_bytes()
        );
        for field in idx::GAMEOBJECT_POS_X..=idx::GAMEOBJECT_FACING {
            assert_eq!(create.field(field), None);
        }
        let progress = movement + 1 + 16 + 4;
        assert_eq!(
            u32::from_le_bytes(packet.body[progress..progress + 4].try_into().unwrap()),
            123_456
        );
        let later = build_transport_create_object(&TransportView {
            orientation: 1.5,
            path_progress_ms: 124_456,
            ..transport
        })
        .packet();
        assert_eq!(&later.body[..movement + 13], &packet.body[..movement + 13]);
        assert_eq!(
            &later.body[movement + 13..movement + 17],
            &1.5_f32.to_le_bytes()
        );
        assert_eq!(
            &later.body[progress..progress + 4],
            &124_456_u32.to_le_bytes()
        );
        assert_eq!(&later.body[progress + 4..], &packet.body[progress + 4..]);
    }

    #[test]
    fn object_scale_x_falls_back_to_one_for_any_non_positive_stored_size() {
        assert_eq!(object_scale_x(0.5), 0.5);
        assert_eq!(object_scale_x(1.75), 1.75);
        assert_eq!(object_scale_x(0.0), 1.0);
        assert_eq!(object_scale_x(-2.0), 1.0);
        assert_eq!(object_scale_x(f32::NAN), 1.0);
    }

    #[test]
    fn gameobject_create_object_sends_scale_one_when_the_template_carries_no_size() {
        let go = GameObjectView {
            guid: lyracore_shared::guid::compose(lyracore_shared::guid::GAMEOBJECT, 2),
            template_entry: 50101,
            display_id: 259,
            size: 0.0,
            ..Default::default()
        };
        assert_eq!(
            sent(&build_gameobject_create_object(&go).packet()).float(idx::OBJECT_SCALE_X),
            Some(1.0)
        );
    }

    fn decode_rotation_floats(guid: u64, body: &[u8]) -> [f32; 4] {
        let mut packed_guid = Vec::new();
        write_packed_guid_u64(&mut packed_guid, guid);
        let mask_start = 4 + 1 + 1 + packed_guid.len();
        let block_count = body[mask_start] as usize;
        let values_start = mask_start + 1 + block_count * 4;
        let mut out = [0.0f32; 4];
        for (i, chunk) in body[values_start..values_start + 16]
            .chunks_exact(4)
            .enumerate()
        {
            out[i] = f32::from_le_bytes(chunk.try_into().unwrap());
        }
        out
    }

    #[test]
    fn gameobject_rotation_values_passes_through_a_stored_nonzero_quaternion() {
        let go = GameObjectView {
            guid: 5,
            creator_guid: 0,
            template_entry: 446,
            faction: 0,
            level: 0,
            x: -9450.0,
            y: -90.0,
            z: 55.0,
            orientation: 1.57,
            state: 0,
            type_id: 0,
            display_id: 259,
            rotation_0: 0.1,
            rotation_1: 0.2,
            rotation_2: FRAC_1_SQRT_2,
            rotation_3: FRAC_1_SQRT_2,
            animation_progress: None,
            art_kit: 0,
            flags: 0,
            size: 0.0,
        };
        let (opcode, body) = build_gameobject_rotation_values(&go);
        assert_eq!(opcode, 0x00A9, "SMSG_UPDATE_OBJECT opcode");
        let floats = decode_rotation_floats(go.guid, &body);
        assert_eq!(floats, [0.1, 0.2, FRAC_1_SQRT_2, FRAC_1_SQRT_2]);
    }

    #[test]
    fn gameobject_rotation_values_derives_yaw_only_from_orientation_when_quaternion_is_all_zero() {
        let go = GameObjectView {
            guid: 5,
            creator_guid: 0,
            template_entry: 446,
            faction: 0,
            level: 0,
            x: -9450.0,
            y: -90.0,
            z: 55.0,
            orientation: std::f32::consts::FRAC_PI_2,
            state: 0,
            type_id: 0,
            display_id: 259,
            rotation_0: 0.0,
            rotation_1: 0.0,
            rotation_2: 0.0,
            rotation_3: 0.0,
            animation_progress: None,
            art_kit: 0,
            flags: 0,
            size: 0.0,
        };
        let (_, body) = build_gameobject_rotation_values(&go);
        let floats = decode_rotation_floats(go.guid, &body);
        let half = go.orientation * 0.5;
        assert_eq!(floats[0], 0.0, "no stored quaternion ⇒ no terrain pitch");
        assert_eq!(floats[1], 0.0);
        assert!((floats[2] - half.sin()).abs() < 1e-6, "rot2 = sin(o/2)");
        assert!((floats[3] - half.cos()).abs() < 1e-6, "rot3 = cos(o/2)");
    }

    #[test]
    fn gameobject_query_response_found_and_not_found() {
        let mut t = GameObjectTemplateView {
            type_id: 3,
            display_id: 259,
            name: "Reinforced Chest".to_string(),
            ..Default::default()
        };
        t.data[..3].copy_from_slice(&[1, 2, 0]);
        let found = build_gameobject_query_response(50100, Some(&t));
        assert_eq!(found.entry_id, 50100);
        let f = found.found.expect("a known template must reply found");
        assert_eq!(f.info_type, 3);
        assert_eq!(f.display_id, 259);
        assert_eq!(f.name1, "Reinforced Chest");
        assert_eq!(f.raw_data, [1, 2, 0, 0, 0, 0]);

        let missing = build_gameobject_query_response(999, None);
        assert_eq!(
            missing.entry_id,
            999 | 0x8000_0000,
            "unknown entry sets the high 'not found' bit"
        );
        assert!(missing.found.is_none());
    }

    #[test]
    fn a_meeting_stone_query_response_carries_its_level_range_and_area() {
        let mut stone = GameObjectTemplateView {
            type_id: lyracore_shared::constants::go_type::MEETINGSTONE,
            display_id: 6973,
            name: "Meeting Stone".to_string(),
            ..Default::default()
        };
        stone.data[..3].copy_from_slice(&[15, 20, 1581]);
        let found = build_gameobject_query_response(179584, Some(&stone))
            .found
            .expect("a known template must reply found");
        assert_eq!(found.info_type, 23);
        assert_eq!(found.raw_data, [15, 20, 1581, 0, 0, 0]);
    }
}
