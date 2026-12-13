//! Template scripts invoked by GameObject::Use before ordinary type dispatch.
use spacetimedb::{ReducerContext, Table};

use super::{
    game_gameobject, game_gameobject_template, game_gameobject_trap, game_gameobject_uses,
    GameObject,
};
use crate::creatures::{
    eventai::mobility::{place_object_summon, SummonDespawn},
    place_temporary_summon, SummonLocation,
};
use crate::encounter::{
    get_encounter_state, set_encounter_state, ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS,
};
use crate::skill::{game_player_skill, skill_line::ENGINEERING};
use crate::{
    game_creature_ai_broadcast_text, game_spell, game_world_entity, quest, spell, WorldEntity,
};

fn eligible_engineer(current: u16, permanent: i16, knows_recipe: bool) -> bool {
    !knows_recipe && i32::from(current) + i32::from(permanent) >= 300
}

pub(super) fn repair_bot(ctx: &ReducerContext, user: &WorldEntity) -> Result<(), String> {
    let Some(skill) = ctx
        .db
        .game_player_skill()
        .by_character()
        .filter(user.guid)
        .find(|skill| skill.skill_line == ENGINEERING)
    else {
        return Ok(());
    };
    // Player::GetSkillValueBase includes permanent bonuses but excludes temporary ones.
    let (_, permanent) = crate::skill::skill_bonuses(ctx, user.guid, ENGINEERING);
    if eligible_engineer(
        skill.current,
        permanent,
        spell::knows_spell(ctx, user.guid, 22704),
    ) {
        let cast = spell::CastRequest::new(user.guid, 22864, user.level as u8, user.guid);
        spell::begin_cast(ctx, &cast, spell::CreatureSpellCasterAdmission::Living)?;
    }
    Ok(())
}

pub(super) fn iruxos(ctx: &ReducerContext, user: &WorldEntity) -> Result<(), String> {
    let spirit = place_temporary_summon(
        ctx,
        user,
        11876,
        SummonLocation {
            x: -346.84,
            y: 1765.13,
            z: 138.39,
            orientation: 5.91,
            lifetime_ms: 15_000,
            despawn: SummonDespawn::TimedOutOfCombat,
        },
    )?;
    crate::combat::arm_creature_engagement(ctx, spirit, user.guid, true);
    Ok(())
}

pub(super) fn tablet_of_theka(ctx: &ReducerContext, player: u64, object: u64) {
    if quest::quest_is_incomplete(ctx, player, 2936) {
        quest::event_happened(ctx, player, 2936);
    }
    crate::native::object::text_menu(ctx, player, object, 1653);
}

pub(super) fn silithyst(
    ctx: &ReducerContext,
    user: &WorldEntity,
    object: GameObject,
) -> Result<(), String> {
    use crate::pvp::silithyst::CARRY;
    if spell::auras_on(ctx, user.guid).any(|a| a.spell_id == CARRY && a.effect_id & 3 == 0) {
        return Ok(());
    }
    spell::cast_triggered(ctx, user.guid, CARRY, user.level as u8, user.guid)?;
    if object.template_entry == 181597 {
        super::remove_from_script(ctx, &object)?;
    } else {
        super::deactivate_from_script(ctx, object, 0);
    }
    Ok(())
}

/// Even a pod with no spell consumes the interaction. Only a trapped pod deactivates.
pub(super) fn warpwood_pod(
    ctx: &ReducerContext,
    user: &WorldEntity,
    trap_entry: u32,
) -> Result<bool, String> {
    let Some(trap) = ctx
        .db
        .game_gameobject_trap()
        .entry()
        .find(trap_entry)
        .filter(|trap| trap.entry != 0 && trap.spell_id != 0)
    else {
        return Ok(false);
    };
    spell::cast_triggered(ctx, user.guid, trap.spell_id, user.level as u8, user.guid)?;
    Ok(true)
}

fn crate_roll(count: u32, kind: u32) -> (u32, u32) {
    (1 + count % 4, [10441, 10461, 10536][(kind % 3) as usize])
}

pub(super) fn supply_crate(ctx: &ReducerContext, user: &WorldEntity) -> Result<(), String> {
    let at = crate::world::position(ctx, user);
    // go_supply_crateAI rolls the species once, then offsets each creature independently.
    let (count, entry) = crate_roll(ctx.random(), ctx.random());
    for _ in 0..count {
        place_temporary_summon(
            ctx,
            user,
            entry,
            SummonLocation {
                x: at.x + (ctx.random::<u32>() % 3) as f32,
                y: at.y + (ctx.random::<u32>() % 3) as f32,
                z: at.z,
                orientation: 1.0,
                lifetime_ms: 3_600_000,
                despawn: SummonDespawn::WithCorpse,
            },
        )?;
    }
    Ok(())
}

// gnomeregan.h numbers the buttons clockwise, but the face entries wrap at face five.
fn bomb_face(button: u32) -> Option<u32> {
    crate::encounter::dungeons::thermaplugg::FACES
        .get(button.checked_sub(142214)? as usize)
        .copied()
}

pub(super) fn gnomeface_button(ctx: &ReducerContext, button: &GameObject) {
    let Some(entry) = bomb_face(button.template_entry) else {
        return;
    };
    if !crate::encounter::dungeons::thermaplugg::cancel(ctx, button, entry) {
        return;
    }
    let face = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((entry, button.map_id, button.instance_id))
        .find(|go| !go.despawned && super::door_or_button_active(ctx, go.guid));
    if let Some(face) = face {
        toggle_door(ctx, face);
    }
}

pub(crate) fn anub_door_used(ctx: &ReducerContext, door: &GameObject) -> bool {
    door.template_entry == 181126
        && ctx
            .db
            .game_gameobject_uses()
            .guid()
            .find(door.guid)
            .is_some()
}

fn anub_intro(roll: u32) -> u32 {
    [13004, 13006, 13007, 13008, 13009][(roll % 5) as usize]
}

pub(super) fn anub_door(ctx: &ReducerContext, door: &GameObject) {
    if door.instance_id == 0 || door.template_entry != 181126 || anub_door_used(ctx, door) {
        return;
    }
    // The AI consumes its intro even if Anub'Rekhan is dead or missing.
    ctx.db.game_gameobject_uses().insert(super::GameObjectUses {
        guid: door.guid,
        count: 1,
    });
    if super::door_or_button_active(ctx, door.guid) {
        // Normal use will leave the existing pose alone.
        crate::native::object::flags_changed(ctx, door);
    }
    let Some(boss) = ctx
        .db
        .game_world_entity()
        .by_cell()
        .filter((door.map_id, door.instance_id))
        .find(|unit| unit.entry == 15956 && !unit.dead)
    else {
        return;
    };
    say(ctx, boss, anub_intro(ctx.random()));
}

pub(crate) fn say(ctx: &ReducerContext, boss: WorldEntity, text: u32) {
    let Some(line) = ctx.db.game_creature_ai_broadcast_text().id().find(text) else {
        return;
    };
    crate::native::chat::creature_sound(ctx, boss.guid, line.sound_id, line.chat_type);
    let _ = crate::chat::apply_send_chat_to(
        ctx,
        boss,
        0,
        line.chat_type,
        line.language_id,
        line.male_text,
    );
}

pub(super) fn herod_lever(ctx: &ReducerContext, lever: &GameObject) {
    const ARMORY_DOOR: u32 = 101854;
    let doors = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((ARMORY_DOOR, lever.map_id, lever.instance_id))
        .filter(|door| !door.despawned);
    let Some(door) = super::nearest_object(doors, [lever.x, lever.y, lever.z], 40.0) else {
        return;
    };
    toggle_door(ctx, door);
}

fn toggle_door(ctx: &ReducerContext, door: GameObject) {
    let Some(template) = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(door.template_entry)
    else {
        return;
    };
    if super::door_or_button_active(ctx, door.guid) {
        super::reset_activation(ctx, door, &template);
    } else {
        super::use_door_or_button(ctx, door, &template);
    }
}

pub(super) fn resonite_cask(ctx: &ReducerContext, object: &GameObject) -> Result<(), String> {
    place_object_summon(
        ctx,
        object,
        11920,
        SummonLocation {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
            lifetime_ms: 300_000,
            despawn: SummonDespawn::TimedOutOfCombat,
        },
    )?;
    Ok(())
}

fn grave_creature(roll: u32) -> Option<u32> {
    // urand(0, 100) includes both endpoints.
    match roll % 101 {
        0..=64 => Some(7286),
        65..=74 => Some(7276),
        _ => None,
    }
}

pub(super) fn shallow_grave(ctx: &ReducerContext, grave: &GameObject) -> Result<(), String> {
    if let Some(entry) = grave_creature(ctx.random()) {
        place_object_summon(
            ctx,
            grave,
            entry,
            SummonLocation {
                x: grave.x,
                y: grave.y,
                z: grave.z,
                orientation: 0.0,
                lifetime_ms: 30_000,
                despawn: SummonDespawn::TimedOrDead,
            },
        )?;
    }
    Ok(())
}

pub(super) fn picnic_basket(ctx: &ReducerContext, user: &WorldEntity) -> Result<(), String> {
    let at = crate::world::position(ctx, user);
    for _ in 0..3 {
        place_temporary_summon(
            ctx,
            user,
            14748,
            SummonLocation {
                x: at.x,
                y: at.y,
                z: at.z,
                orientation: 0.0,
                lifetime_ms: 30_000,
                despawn: SummonDespawn::TimedOrDead,
            },
        )?;
    }
    Ok(())
}

fn pirate_entries(first: u32, second: u32) -> [u32; 5] {
    let pick = |roll: u32| [7899, 7901, 7902][(roll % 3) as usize];
    [7899, 7901, 7902, pick(first), pick(second)]
}

pub(super) fn landmark(
    ctx: &ReducerContext,
    user: &WorldEntity,
    object: &GameObject,
) -> Result<(), String> {
    if !quest::quest_is_incomplete(ctx, user.guid, 2882) {
        return Ok(());
    }
    let positions = [
        (-10119.85, -4068.36, 4.55, 1.35),
        (-10109.80, -4054.45, 5.64, 3.17),
        (-10127.80, -4047.04, 4.50, 5.07),
        (-10113.952, -4040.4844, 5.174251, 4.300828),
        (-10136.779, -4063.175, 4.787039, 0.526417),
    ];
    for (entry, (x, y, z, orientation)) in pirate_entries(ctx.random(), ctx.random())
        .into_iter()
        .zip(positions)
    {
        let pirate = place_object_summon(
            ctx,
            object,
            entry,
            SummonLocation {
                x,
                y,
                z,
                orientation,
                lifetime_ms: 310_000,
                despawn: SummonDespawn::TimedOrDead,
            },
        )?;
        crate::combat::arm_creature_engagement(ctx, pirate, user.guid, true);
    }
    Ok(())
}

pub(super) fn panther_cage(
    ctx: &ReducerContext,
    user: &WorldEntity,
    cage: &GameObject,
) -> Result<(), String> {
    if !quest::quest_is_incomplete(ctx, user.guid, 5151) {
        return Ok(());
    }
    let center = crate::world::Position {
        x: cage.x,
        y: cage.y,
        z: cage.z,
        orientation: cage.orientation,
    };
    let nearest = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(10992u32)
        .filter(|unit| {
            !unit.is_player()
                && !unit.dead
                && unit.health > 0
                && unit.map_id == cage.map_id
                && unit.instance_id == cage.instance_id
        })
        .filter_map(|unit| {
            let distance = center.dist_sq(&crate::world::position(ctx, &unit));
            let range = 5.0 + 0.389 + crate::combat::reach::bounding_radius(ctx, &unit);
            (distance < range * range).then_some((distance, unit.guid))
        })
        .min_by(|(a, left), (b, right)| a.total_cmp(b).then_with(|| left.cmp(right)));
    if let Some((_, guid)) = nearest {
        const SPAWNING: u32 = 0x2;
        const IMMUNE_TO_PLAYER: u32 = 0x100;
        crate::creatures::presentation::apply_relay_unit_flags(
            ctx,
            guid,
            SPAWNING | IMMUNE_TO_PLAYER,
            crate::creatures::eventai::RelayFlagOperation::Remove,
        )?;
        crate::combat::arm_creature_engagement(ctx, guid, user.guid, true);
    }
    Ok(())
}

pub(super) fn scarlet_cannon(ctx: &ReducerContext, user: &WorldEntity) -> Result<(), String> {
    const CANNONBALL: u32 = 176211;
    let Some(template) = ctx.db.game_gameobject_template().entry().find(CANNONBALL) else {
        return Ok(());
    };
    let ball = super::script::ObjectSummon {
        entry: CANNONBALL,
        seconds: 1,
        x_bits: 3534.3f32.to_bits(),
        y_bits: (-2966.74f32).to_bits(),
        z_bits: 125.001f32.to_bits(),
        orientation_bits: 0.279252f32.to_bits(),
    }
    .place_rotated(ctx, user.guid, [0.0, 0.0, 0.139173, 0.990268])?;
    // Activate the newly created ball, even when another cannon fired at the same point.
    let trap = ctx.db.game_gameobject_trap().entry().find(CANNONBALL);
    let spell = trap
        .as_ref()
        .and_then(|t| ctx.db.game_spell().spell_id().find(t.spell_id));
    super::trigger_trap(ctx, user, ball, &template, trap, spell);
    Ok(())
}

const SCHOLOMANCE: u32 = 289;
const VIEWING_ROOM_DOOR: u32 = 175167;
const BRAZIER: u32 = 175564;
const GONG: u32 = 180526;
const FORCE_FIELD: u32 = 180497;
const ZUL_GURUB: u32 = 309;

pub(super) fn viewing_room_open(ctx: &ReducerContext, object: &GameObject) -> bool {
    object.template_entry == VIEWING_ROOM_DOOR
        && object.map_id == SCHOLOMANCE
        && object.instance_id != 0
        && get_encounter_state(ctx, object.instance_id, VIEWING_ROOM_DOOR) == ENCOUNTER_DONE
}

fn can_begin(state: u8) -> bool {
    !matches!(state, ENCOUNTER_IN_PROGRESS | ENCOUNTER_DONE)
}

/// As for the Stratholme gauntlet gate, use the object's entry as the encounter key.
pub(super) fn begin_encounter(ctx: &ReducerContext, go: &GameObject) -> Result<bool, String> {
    if go.instance_id == 0 {
        return Ok(true);
    }
    if !can_begin(get_encounter_state(ctx, go.instance_id, go.template_entry)) {
        return Ok(false);
    }
    set_encounter_state(
        ctx,
        go.instance_id,
        go.template_entry,
        ENCOUNTER_IN_PROGRESS,
    )?;
    Ok(true)
}

fn encounter_gate(ctx: &ReducerContext, instance: u64, key: u32, open: bool) {
    let (entry, map) = if key == BRAZIER {
        (175570, SCHOLOMANCE)
    } else {
        (FORCE_FIELD, ZUL_GURUB)
    };
    let Some(gate) = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((entry, map, instance))
        .find(|door| !door.despawned && (door.state == 0) == open)
    else {
        return;
    };
    toggle_door(ctx, gate);
}

pub(super) fn brazier(
    ctx: &ReducerContext,
    user: &WorldEntity,
    object: &GameObject,
) -> Result<(), String> {
    if object.instance_id == 0 || !begin_encounter(ctx, object)? {
        return Ok(());
    }
    encounter_gate(ctx, object.instance_id, BRAZIER, false);
    crate::native::chat::script_sound(
        ctx,
        object.guid,
        557,
        crate::creatures::eventai::SoundPlayback::Direct(None),
    );
    place_temporary_summon(
        ctx,
        user,
        10506,
        SummonLocation {
            x: 315.028,
            y: 70.53845,
            z: 102.1496,
            orientation: 0.3859715,
            lifetime_ms: 900_000,
            despawn: SummonDespawn::WithCorpse,
        },
    )?;
    Ok(())
}

pub(super) fn finish_encounter(ctx: &ReducerContext, instance: u64, entry: u32) {
    let key = match entry {
        10506 => BRAZIER,
        14515 => GONG,
        _ => return,
    };
    if instance == 0 || get_encounter_state(ctx, instance, key) != ENCOUNTER_IN_PROGRESS {
        return;
    }
    set_encounter_state(ctx, instance, key, ENCOUNTER_DONE)
        .expect("object entries are outside reserved IDs");
    encounter_gate(ctx, instance, key, true);
}

// Kirtonos reports FAIL on evade (World Source EventAI 1050602).
// Arlokk's JustReachedHome waits until the return trip has finished.
fn reset_on(map: u32, entry: u32, home: bool) -> Option<(u32, u8, u32)> {
    use crate::encounter::{ENCOUNTER_FAILED, ENCOUNTER_NOT_STARTED};
    match (map, entry, home) {
        (SCHOLOMANCE, 10506, false) => Some((BRAZIER, ENCOUNTER_FAILED, 1000)),
        (ZUL_GURUB, 14515, true) => Some((GONG, ENCOUNTER_NOT_STARTED, 0)),
        _ => None,
    }
}

pub(crate) fn boss_reset(ctx: &ReducerContext, boss: &WorldEntity, home: bool) {
    let Some((key, state, delay)) = reset_on(boss.map_id, boss.entry, home) else {
        return;
    };
    let instance = boss.instance_id;
    if instance == 0 || get_encounter_state(ctx, instance, key) != ENCOUNTER_IN_PROGRESS {
        return;
    }
    set_encounter_state(ctx, instance, key, state)
        .expect("object entries are outside reserved IDs");
    encounter_gate(ctx, instance, key, true);
    for go in ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((key, boss.map_id, instance))
    {
        super::respawn(ctx, go);
    }
    let _ = crate::creatures::eventai::mobility::force_despawn(ctx, boss.guid, delay);
}

pub(crate) fn arlokk_engaged(ctx: &ReducerContext, boss: &WorldEntity) {
    if boss.map_id == ZUL_GURUB
        && boss.entry == 14515
        && boss.instance_id != 0
        && get_encounter_state(ctx, boss.instance_id, GONG) == ENCOUNTER_IN_PROGRESS
    {
        encounter_gate(ctx, boss.instance_id, GONG, false);
    }
}

fn binding(entry: u32) -> Option<(u32, u32)> {
    match entry {
        141812 => Some((10805, 7668)),
        141857 => Some((10834, 7669)),
        141858 => Some((10836, 7670)),
        141859 => Some((10835, 7671)),
        _ => None,
    }
}

// GOHello runs before the goober quest check. Resolve spell_script_target from
// the stone rather than the user, then reuse the triggered object cast path.
pub(super) fn stone_of_binding(ctx: &ReducerContext, user: &WorldEntity, go: &GameObject) {
    let Some((id, entry)) = binding(go.template_entry) else {
        return;
    };
    let Some(spell) = ctx.db.game_spell().spell_id().find(id) else {
        return;
    };
    let origin = crate::world::Position {
        x: go.x,
        y: go.y,
        z: go.z,
        orientation: go.orientation,
    };
    let target = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(entry)
        .filter(|unit| {
            !unit.dead && crate::helpers::in_same_partition(unit, go.map_id, go.instance_id)
        })
        .filter_map(|unit| {
            let distance = origin.dist_sq(&crate::world::position(ctx, &unit));
            let range = spell.range_yd as f32 + crate::combat::reach::combat_reach(ctx, &unit);
            (distance < range * range).then_some((distance.to_bits(), unit.guid))
        })
        .min();
    if let Some((_, guid)) = target {
        let mut request = spell::CastRequest::new(user.guid, id, user.level as u8, guid);
        request.dest = Some(origin.point());
        if let Err(error) = spell::cast_from_trap(ctx, &request) {
            spacetimedb::log::info!("Stone of Binding spell {id}: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_button_addresses_one_face_in_script_order() {
        assert_eq!(bomb_face(142213), None);
        assert_eq!(bomb_face(142220), None);
        assert_eq!(
            (142214..=142219).filter_map(bomb_face).collect::<Vec<_>>(),
            [142211, 142210, 142209, 142208, 142213, 142212]
        );
    }

    #[test]
    fn anub_door_chooses_only_the_greeting_and_four_taunts() {
        assert_eq!(
            (0..6).map(anub_intro).collect::<Vec<_>>(),
            [13004, 13006, 13007, 13008, 13009, 13004]
        );
    }

    #[test]
    fn kirtonos_resets_on_evade_and_arlokk_on_arrival() {
        use crate::encounter::{ENCOUNTER_FAILED, ENCOUNTER_NOT_STARTED};
        assert_eq!(
            reset_on(289, 10506, false),
            Some((BRAZIER, ENCOUNTER_FAILED, 1000))
        );
        assert_eq!(reset_on(289, 10506, true), None);
        assert_eq!(reset_on(309, 14515, false), None);
        assert_eq!(
            reset_on(309, 14515, true),
            Some((GONG, ENCOUNTER_NOT_STARTED, 0))
        );
        assert_eq!(reset_on(289, 14515, true), None);
    }

    #[test]
    fn stones_only_select_their_own_servants() {
        assert_eq!(binding(141812), Some((10805, 7668)));
        assert_eq!(binding(141857), Some((10834, 7669)));
        assert_eq!(binding(141858), Some((10836, 7670)));
        assert_eq!(binding(141859), Some((10835, 7671)));
        assert_eq!(binding(141856), None);
    }

    #[test]
    fn encounter_objects_allow_first_use_and_retry_after_failure_only() {
        use crate::encounter::{ENCOUNTER_FAILED, ENCOUNTER_NOT_STARTED};
        assert!(can_begin(ENCOUNTER_NOT_STARTED));
        assert!(can_begin(ENCOUNTER_FAILED));
        assert!(!can_begin(ENCOUNTER_IN_PROGRESS));
        assert!(!can_begin(ENCOUNTER_DONE));
    }

    #[test]
    fn a_grave_roll_includes_one_hundred_and_can_summon_nothing() {
        let rolls: Vec<_> = (0..=100).map(grave_creature).collect();
        assert_eq!(rolls[..65], [Some(7286); 65]);
        assert_eq!(rolls[65..75], [Some(7276); 10]);
        assert_eq!(rolls[75..], [None; 26]);
    }

    #[test]
    fn the_landmark_has_three_fixed_pirates_and_two_independent_rolls() {
        assert_eq!(pirate_entries(2, 0), [7899, 7901, 7902, 7902, 7899]);
        assert_eq!(pirate_entries(1, 1), [7899, 7901, 7902, 7901, 7901]);
    }

    #[test]
    fn repair_bot_checks_permanent_engineering_and_known_recipe() {
        assert!(!eligible_engineer(299, 0, false));
        assert!(eligible_engineer(300, 0, false));
        assert!(eligible_engineer(285, 15, false));
        assert!(!eligible_engineer(300, 15, true));
    }

    #[test]
    fn a_supply_crate_rolls_one_species_and_one_to_four_creatures() {
        for (kind, entry) in [(0, 10441), (1, 10461), (2, 10536)] {
            for count in 1..=4 {
                assert_eq!(crate_roll(count - 1, kind), (count, entry));
            }
        }
    }
}
