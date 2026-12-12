use lyracore_protocol::{
    codec,
    messages::{
        vanilla::{
            opcodes::ServerOpcodeMessage, SMSG_GAMEOBJECT_CUSTOM_ANIM, SMSG_GAMEOBJECT_DESPAWN_ANIM,
        },
        Guid,
    },
};
use lyracore_shared::constants::{go_activation, go_type};
use spacetimedb::{ReducerContext, Table};

use crate::gameobject::{game_gameobject_template, GameObject};

pub(super) fn view(
    ctx: &ReducerContext,
    object: &GameObject,
) -> Result<codec::GameObjectView, String> {
    let template = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
        .ok_or("GameObject has no template")?;
    let (state, flags) = activation_fields(
        object.state,
        template.type_id,
        template.flags,
        template.data1,
        object.respawn_at_micros != 0,
    );
    Ok(codec::GameObjectView {
        guid: object.guid,
        creator_guid: crate::gameobject::script::creator(ctx, object.guid),
        template_entry: object.template_entry,
        flags,
        x: object.x,
        y: object.y,
        z: object.z,
        orientation: object.orientation,
        state,
        type_id: template.type_id,
        display_id: template.display_id,
        rotation_0: object.rotation_0,
        rotation_1: object.rotation_1,
        rotation_2: object.rotation_2,
        rotation_3: object.rotation_3,
        animation_progress: Some(object.animation_progress),
        size: template.size,
    })
}

pub(crate) fn activation_fields(
    state: u8,
    kind: u8,
    flags: u32,
    settings: u32,
    timed: bool,
) -> (u8, u32) {
    const GO_FLAG_IN_USE: u32 = 1;
    // Module closed/open states are the inverse of client READY/ACTIVE states.
    match state {
        0 => (1, flags),
        1 if kind == go_type::GOOBER && timed => {
            // A custom animation leaves the client in READY while the object is in use.
            let custom = settings & go_activation::CUSTOM_ANIM != 0;
            (u8::from(custom), flags | GO_FLAG_IN_USE)
        }
        1 => (0, flags),
        other => (other, flags),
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

pub(crate) fn changed(ctx: &ReducerContext, old: &GameObject, object: &GameObject) {
    use super::game_native_player;
    let same_projection = projected(old) == projected(object);
    let timer_changed =
        object.state == 1 && (old.respawn_at_micros == 0) != (object.respawn_at_micros == 0);
    if (!timer_changed && same_projection) || ctx.db.game_native_player().count() == 0 {
        return;
    }
    let Ok(view) = view(ctx, object) else {
        spacetimedb::log::warn!("GameObject {} has no template", object.guid);
        return;
    };
    if same_projection && view.type_id != go_type::GOOBER {
        return;
    }
    use lyracore_shared::constants::go_type::{BUTTON, DOOR};
    let state_only = matches!(view.type_id, DOOR | BUTTON)
        && old.template_entry == object.template_entry
        && projected(old).3 == projected(object).3;
    let values = if state_only {
        codec::build_door_state_values(&view)
    } else {
        codec::build_gameobject_values(&view)
    };
    let rotation = (!state_only).then(|| codec::build_gameobject_rotation_values(&view));
    for (opcode, body) in std::iter::once(values).chain(rotation) {
        super::visibility::broadcast_aoi(
            ctx,
            super::NativeAoi {
                layer: crate::aoi::GAME_OBJECT,
                entity_guid: object.guid,
                exclude_connection: None,
            },
            opcode,
            body,
        );
    }
}

pub(crate) fn custom_anim(ctx: &ReducerContext, guid: u64, animation_id: u32) {
    animation(
        ctx,
        guid,
        ServerOpcodeMessage::SMSG_GAMEOBJECT_CUSTOM_ANIM(Box::new(SMSG_GAMEOBJECT_CUSTOM_ANIM {
            guid: Guid::new(guid),
            animation_id,
        })),
    );
}

pub(crate) fn despawn_anim(ctx: &ReducerContext, guid: u64) {
    animation(
        ctx,
        guid,
        ServerOpcodeMessage::SMSG_GAMEOBJECT_DESPAWN_ANIM(SMSG_GAMEOBJECT_DESPAWN_ANIM {
            guid: Guid::new(guid),
        }),
    );
}

fn animation(ctx: &ReducerContext, guid: u64, message: ServerOpcodeMessage) {
    match lyracore_protocol::world::encode(&message) {
        Ok(packet) => super::visibility::broadcast_aoi(
            ctx,
            super::NativeAoi {
                layer: crate::aoi::GAME_OBJECT,
                entity_guid: guid,
                exclude_connection: None,
            },
            packet.opcode,
            packet.body,
        ),
        Err(error) => spacetimedb::log::error!("GameObject {guid} animation failed: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
