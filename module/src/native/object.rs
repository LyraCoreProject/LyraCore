use lyracore_protocol::codec;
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
    Ok(codec::GameObjectView {
        guid: object.guid,
        template_entry: object.template_entry,
        flags: template.flags,
        x: object.x,
        y: object.y,
        z: object.z,
        orientation: object.orientation,
        // Module closed/open states are the inverse of client READY/ACTIVE states.
        state: match object.state {
            0 => 1,
            1 => 0,
            state => state,
        },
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
    if projected(old) == projected(object) || ctx.db.game_native_player().count() == 0 {
        return;
    }
    let Ok(view) = view(ctx, object) else {
        spacetimedb::log::warn!("GameObject {} has no template", object.guid);
        return;
    };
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
