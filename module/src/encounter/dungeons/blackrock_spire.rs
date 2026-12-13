//! vmangos boss_halycon.cpp, JustDied.
use crate::creatures::{
    eventai::{
        mobility::{game_creature_ai_summon_origin, SummonDespawn},
        start_zone_combat,
    },
    place_temporary_summon,
    tick::CreaturePathPoint,
    SummonLocation,
};
use crate::game_world_entity;
use spacetimedb::ReducerContext;

pub(super) const MAP: u32 = 229;
const GIZRUL: u32 = 10268;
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

pub(super) fn halycon_died(ctx: &ReducerContext, boss: crate::WorldEntity) {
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
