use lyracore_protocol::codec;
use lyracore_shared::constants::go_type;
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
        size: template.size,
        flags: template.use_settings(ctx).flags
            | if crate::gameobject::in_use(ctx, object.guid) {
                lyracore_shared::constants::go_flags::IN_USE
            } else {
                0
            },
    })
}

fn pose(object: &GameObject) -> (u32, [f32; 8]) {
    (
        object.template_entry,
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
    let posed = pose(old) != pose(object);
    if (!posed && old.state == object.state) || ctx.db.game_native_player().count() == 0 {
        return;
    }
    let Ok(view) = view(ctx, object) else {
        spacetimedb::log::warn!("GameObject {} has no template", object.guid);
        return;
    };
    let updates = if posed {
        vec![
            codec::build_gameobject_values(&view),
            codec::build_gameobject_rotation_values(&view),
        ]
    } else {
        // A door or button switches state only as it is used or reset, which also changes
        // GO_FLAG_IN_USE.
        let flags_changed = matches!(view.type_id, go_type::DOOR | go_type::BUTTON);
        vec![codec::build_gameobject_state_values(&view, flags_changed)]
    };
    for (opcode, body) in updates {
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

/// vmangos `GameObject::SendObjectDeSpawnAnim` to the Characters that see `guid`.
pub(crate) fn despawn_anim(ctx: &ReducerContext, guid: u64) {
    use super::game_native_player;
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    let (opcode, body) = codec::build_gameobject_despawn_anim(guid);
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
