//! silithus.cpp::QuestRewarded_scarab_gong and scarab_gongAI.
use super::{
    game_gameobject, game_gameobject_script_start, game_gameobject_template,
    lifecycle::{schedule, ObjectAction},
    named_use::nearby_creature,
    nearest_object, GameObject,
};
use crate::{
    game_creature_ai_broadcast_text,
    saved_variable::{get, SavedVariable},
};
use spacetimedb::ReducerContext;

const COUNT: u32 = 30053;
// Gate, sound and delay after opening. Roots, runes, barrier.
const OPENING: [(u32, u32, u64); 3] = [
    (176147, 7114, 5000),
    (176148, 7116, 8000),
    (176146, 7115, 10000),
];

fn gate(ctx: &ReducerContext, gong: &GameObject, entry: u32) -> Option<GameObject> {
    nearest_object(
        ctx.db
            .game_gameobject()
            .by_template_scope()
            .filter((entry, gong.map_id, gong.instance_id))
            .filter(|go| !go.despawned),
        [gong.x, gong.y, gong.z],
        150.0,
    )
}

fn delay(count: u32, scene: bool, already_open: bool) -> Option<u64> {
    (count == 0 && !already_open).then_some(if scene { 9000 } else { 1000 })
}

pub(crate) fn reward(ctx: &ReducerContext, guid: u64, player: u64) -> bool {
    let Some(gong) = ctx.db.game_gameobject().guid().find(guid) else {
        return false;
    };
    if !ctx
        .db
        .game_gameobject_script_start()
        .entry()
        .find(gong.template_entry)
        .is_some_and(|s| s.script_name == "go_scarab_gong")
    {
        return false;
    }
    let count = get(ctx, COUNT);
    SavedVariable {
        variable_id: COUNT,
        value: count.wrapping_add(1),
    }
    .save(ctx);
    if count != 0 {
        return true;
    }
    let scene = nearby_creature(ctx, &gong, 15381, 180.0);
    let interrupted = scene.is_some_and(|actor| super::pawn::abort(ctx, actor));
    let [Some(_), Some(_), Some(barrier)] = OPENING.map(|(entry, _, _)| gate(ctx, &gong, entry))
    else {
        return true;
    };
    if let Some(actor) = scene.filter(|_| !interrupted) {
        crate::creatures::despawn_creature_entity(ctx, actor);
    }
    let Some(ms) = delay(count, scene.is_some(), barrier.state == 1) else {
        return true;
    };
    if let (Some(champion), Some(text)) = (
        crate::helpers::character_by_guid(ctx, player),
        ctx.db.game_creature_ai_broadcast_text().id().find(11427u32),
    ) {
        let message = text
            .text_for_gender(champion.gender)
            .replace("$N", &champion.name)
            .replace("$n", &champion.name);
        for guid in crate::native::world_session_characters(ctx) {
            let _ = crate::chat::emit_system_message(ctx, guid, message.clone());
        }
    }
    schedule(ctx, guid, ObjectAction::ScarabGong(0), ms * 1000);
    true
}

pub(super) fn advance(ctx: &ReducerContext, gong: &GameObject, stage: u8) {
    let Some(&(entry, sound, ms)) = OPENING.get(stage as usize) else {
        crate::game_events::war_effort::gong_opened(ctx);
        return;
    };
    let Some(mut door) = gate(ctx, gong, entry) else {
        return;
    };
    let Some(template) = ctx.db.game_gameobject_template().entry().find(entry) else {
        return;
    };
    super::clear_activation(ctx, &mut door, template.type_id);
    super::use_door_or_button(ctx, door, &template);
    crate::native::object::sound(ctx, gong.guid, sound);
    schedule(
        ctx,
        gong.guid,
        ObjectAction::ScarabGong(stage + 1),
        ms * 1000,
    );
}

#[test]
fn only_the_first_gong_opens_the_three_gates_before_the_war_clock_starts() {
    assert_eq!(delay(1, false, false), None);
    assert_eq!(delay(0, false, true), None);
    assert_eq!(delay(0, true, false), Some(9000));
    let mut at = delay(0, false, false).unwrap();
    let openings = OPENING.map(|(gate, sound, ms)| {
        let action = (at, gate, sound);
        at += ms;
        action
    });
    assert_eq!(
        openings,
        [
            (1000, 176147, 7114),
            (6000, 176148, 7116),
            (14000, 176146, 7115)
        ]
    );
    assert_eq!(at, 24000);
}
