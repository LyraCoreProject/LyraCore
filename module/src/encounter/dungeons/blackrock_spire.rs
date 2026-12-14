//! vmangos boss_halycon.cpp and boss_the_beast.cpp.
pub(crate) mod rookery;
pub(crate) mod rooms;
pub(crate) mod sequence;
pub(crate) mod urok;
pub(in crate::encounter) use sequence::clear_sequences;
use sequence::{later, SpireStep};

pub(crate) mod stadium;
use crate::creatures::{
    eventai::{
        mobility::{game_creature_ai_summon_origin, SummonDespawn},
        start_zone_combat,
    },
    place_temporary_summon,
    tick::CreaturePathPoint,
    SummonLocation,
};
use crate::{game_world_entity, spell, WorldEntity};
use spacetimedb::ReducerContext;

pub(super) const MAP: u32 = 229;
const BEAST: u32 = 10430;
const IMMOLATE: u32 = 15506;
const SUMMON_FINKLE: u32 = 16710;
pub(super) const GIZRUL: u32 = 10268;
const SPAWN: SummonLocation = SummonLocation {
    x: -167.58,
    y: -382.41,
    z: 64.401,
    orientation: 1.563,
    lifetime_ms: 0,
    despawn: SummonDespawn::WithCorpse,
};
const HOME: CreaturePathPoint = CreaturePathPoint {
    x: -172.633,
    y: -324.253,
    z: 64.401,
};

fn beast(unit: &WorldEntity) -> bool {
    unit.entry == BEAST && unit.map_id == MAP && unit.instance_id != 0
}

// UpdateAI checks before SelectHostileTarget. The combat rotation already
// handles this cast for fighting creatures.
pub(crate) fn needs_immolate(unit: &WorldEntity, present: impl FnOnce(u32) -> bool) -> bool {
    beast(unit) && !unit.dead && !unit.in_combat() && !present(IMMOLATE)
}

pub(crate) fn maintain_immolate(ctx: &ReducerContext, guid: u64, level: u8) {
    let _ = spell::cast_triggered(ctx, guid, IMMOLATE, level, guid);
}

// The native skinning action converges here after consuming the corpse's
// one skinning opportunity. SpellHit makes the skinner cast on themselves.
fn skinning_cast(corpse: &WorldEntity, skinner: &WorldEntity) -> Option<(u64, u32, u8, u64)> {
    (beast(corpse) && corpse.skinned).then_some((
        skinner.guid,
        SUMMON_FINKLE,
        skinner.level as u8,
        skinner.guid,
    ))
}

pub(crate) fn skinned(ctx: &ReducerContext, corpse: &WorldEntity, skinner: &WorldEntity) {
    if let Some((caster, spell, level, target)) = skinning_cast(corpse, skinner) {
        if let Err(error) = spell::cast_triggered(ctx, caster, spell, level, target) {
            spacetimedb::log::warn!("Summon Finkle: {error}");
        }
    }
}

fn gizrul_facing(home: &CreaturePathPoint) -> Option<f32> {
    ((home.x, home.y, home.z) == (HOME.x, HOME.y, HOME.z)).then_some(4.74)
}

pub(super) fn gizrul_arrived(ctx: &ReducerContext, guid: u64) {
    let Some(angle) = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(guid)
        .and_then(|origin| origin.home.as_ref().and_then(gizrul_facing))
    else {
        return;
    };
    if let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) {
        crate::creatures::leg::face(ctx, &mut unit, angle);
        unit.update(ctx);
    }
}

pub(super) fn halycon_died(ctx: &ReducerContext, boss: WorldEntity) {
    let guid = boss.guid;
    let message = "Halycon lets loose a gutteral growl as her body collapses. A horrifying howl can be heard echoing through the halls of Blackrock Spire. Something is very, very angry.";
    if let Err(error) = crate::chat::apply_send_chat_to(
        ctx,
        boss,
        0,
        crate::chat::CHAT_TEXT_EMOTE,
        0,
        message.into(),
    ) {
        spacetimedb::log::warn!("Halycon death emote: {error}");
    }
    let Some(boss) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    match place_temporary_summon(ctx, &boss, GIZRUL, SPAWN) {
        Ok(guid) => {
            let origins = ctx.db.game_creature_ai_summon_origin();
            if let Some(mut origin) = origins.creature_guid().find(guid) {
                origin.home = Some(HOME);
                origins.creature_guid().update(origin);
            }
            start_zone_combat(ctx, guid);
        }
        Err(error) => spacetimedb::log::warn!("Halycon could not summon Gizrul: {error}"),
    }
}

#[test]
fn halycon_death_summons_gizrul_away_from_his_home_until_corpse_decay() {
    assert_eq!(super::death_event(10220, || false), Some((229, 0)));
    assert_eq!(super::death_event(GIZRUL, || true), None);
    assert_eq!(GIZRUL, 10268);
    assert_eq!(gizrul_facing(&HOME), Some(4.74));
    assert_eq!(
        gizrul_facing(&CreaturePathPoint {
            x: SPAWN.x,
            y: SPAWN.y,
            z: SPAWN.z
        }),
        None
    );
    assert_eq!(
        (SPAWN.x, SPAWN.y, SPAWN.z, SPAWN.orientation),
        (-167.58, -382.41, 64.401, 1.563)
    );
    assert_eq!((HOME.x, HOME.y, HOME.z), (-172.633, -324.253, 64.401));
    assert_eq!(
        (SPAWN.lifetime_ms, SPAWN.despawn),
        (0, SummonDespawn::WithCorpse)
    );
}

#[test]
fn idle_beast_replaces_only_a_missing_immolate() {
    let mut unit = crate::helpers::tests::entity(1, 229, 7, 0, 0);
    unit.entry = 10430;
    assert!(needs_immolate(&unit, |_| false));
    assert!(!needs_immolate(&unit, |id| id == 15506));
    unit.unit_flags |= lyracore_shared::constants::unit_flags::IN_COMBAT;
    assert!(!needs_immolate(&unit, |_| unreachable!()));
    unit.unit_flags = 0;
    unit.dead = true;
    assert!(!needs_immolate(&unit, |_| unreachable!()));
    unit.dead = false;
    unit.map_id = 230;
    assert!(!needs_immolate(&unit, |_| unreachable!()));
}

#[test]
fn only_skinning_the_beast_makes_the_skinner_summon_finkle() {
    let mut corpse = crate::helpers::tests::entity(1, 229, 7, 0, 0);
    corpse.entry = 10430;
    corpse.dead = true;
    let mut skinner = crate::helpers::tests::entity(2, 229, 7, 0, 0);
    skinner.level = 60;
    assert_eq!(skinning_cast(&corpse, &skinner), None);
    corpse.skinned = true;
    assert_eq!(skinning_cast(&corpse, &skinner), Some((2, 16710, 60, 2)));
    corpse.entry = 10220;
    assert_eq!(skinning_cast(&corpse, &skinner), None);
}

// OnCreatureCreate rolls independently at each of three Firebrand Grunt spawns.
fn placeholder(source: u64) -> bool {
    [44020, 43764, 44327]
        .into_iter()
        .any(|id| source == lyracore_package_delta::packed_creature_spawn_guid(9259, id))
}

pub(super) fn bannok(ctx: &ReducerContext, unit: &WorldEntity) {
    use crate::encounter::{
        conditions::key, get_encounter_state, upsert_state_row, ENCOUNTER_DONE,
    };
    use crate::game_creature_spawn;
    use spacetimedb::rand::Rng;
    let event = key(MAP, 250);
    if get_encounter_state(ctx, unit.instance_id, event) != ENCOUNTER_DONE
        && ctx
            .db
            .game_creature_spawn()
            .guid()
            .find(unit.guid)
            .is_some_and(|s| placeholder(s.source_guid))
        && ctx.rng().gen_range(0..100) < 5
        && crate::creatures::presentation::update_entry(ctx, unit.guid, 9596).is_ok()
    {
        upsert_state_row(ctx, unit.instance_id, event, ENCOUNTER_DONE, 0);
    }
}

#[test]
fn bannok_only_replaces_the_three_firebrand_placeholders() {
    use lyracore_package_delta::packed_creature_spawn_guid as spawn;
    for id in [44020, 43764, 44327] {
        assert!(placeholder(spawn(9259, id)));
    }
    assert!(!placeholder(spawn(9259, 44021)));
    assert!(!placeholder(spawn(9819, 44020)));
}
