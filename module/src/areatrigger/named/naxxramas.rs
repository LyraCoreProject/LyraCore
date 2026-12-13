//! instance_naxxramas::onNaxxramasAreaTrigger and WingsAreCleared.
use super::Entrant;
use crate::{game_creature_spawn, game_world_entity};

const MAP: u32 = 533;
const HUB: u32 = 4156;

// All thirteen pre-Sapphiron encounters, including all four Horsemen. Each
// has one authored spawn with a seven-day respawn, at least as long as the raid.
const WING_BOSSES: [u32; 16] = [
    15956, 15953, 15952, 15954, 15936, 16011, 16061, 16060, 16062, 16063, 16064, 16065, 16028,
    15931, 15932, 15928,
];

fn can_enter_wing(gm: bool, defeated: impl FnMut(u32) -> bool) -> bool {
    gm || WING_BOSSES.into_iter().all(defeated)
}

fn defeated(entrant: &Entrant<'_>, entry: u32) -> bool {
    let ctx = entrant.ctx;
    let Some(spawn) = ctx
        .db
        .game_creature_spawn()
        .by_entry_map()
        .filter((entry, MAP))
        .find(|spawn| spawn.instance_id == entrant.player.instance_id)
    else {
        return false;
    };
    if let Some(unit) = ctx.db.game_world_entity().guid().find(spawn.guid) {
        return unit.dead;
    }
    // After corpse decay only the respawn timer remains. Hidden and
    // never-spawned creatures must not count as kills.
    let now = crate::time::now(ctx);
    let delay = spacetimedb::TimeDuration::from_micros(i64::from(spawn.respawn_secs) * 1_000_000);
    spawn.life_seq != 0 && spawn.respawn_at > now && spawn.respawn_at <= now + delay
}

fn greeting(trigger: u32) -> Option<(u32, u32, &'static str)> {
    // broadcast_text 13091 and 12852, both CHAT_TYPE_YELL.
    match trigger {
        4113 => Some((15928, 8872, "You are too late!! I... must... obey!!")),
        4115 => Some((15953, 8799, "Your old lives, your mortal desires mean nothing... you are acolytes of the master now, and you will serve the cause without question! The greatest glory is to die in the master's service!")),
        _ => None,
    }
}

pub(super) fn enter(entrant: &Entrant<'_>, trigger: u32) {
    let ctx = entrant.ctx;
    let player = entrant.player;
    if player.map_id != MAP || player.instance_id == 0 || player.dead {
        return;
    }
    let gm = crate::auth::is_game_master(ctx, player.guid);
    if trigger == HUB {
        if can_enter_wing(gm, |entry| defeated(entrant, entry)) {
            let _ = crate::world::teleport(
                ctx,
                player.guid,
                MAP,
                player.instance_id,
                [3498.13, -5349.6, 144.967, 1.48353],
            );
        }
        return;
    }
    let Some((entry, sound, message)) = greeting(trigger) else {
        return;
    };
    // The first visitor consumes the greeting even when the boss is dead.
    // Instance teardown clears the trigger cooldown with the run.
    if gm || !super::super::take_trigger_cooldown(ctx, player.instance_id, trigger, u32::MAX) {
        return;
    }
    if let Some(boss) = entrant.creature(entry, None) {
        crate::native::chat::creature_sound(ctx, boss.guid, sound, crate::chat::CHAT_YELL);
        let _ = crate::chat::apply_send_chat_to(
            ctx,
            boss,
            0,
            crate::chat::CHAT_YELL,
            0,
            message.into(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frostwyrm_requires_every_wing_boss_except_for_a_gm() {
        assert!(can_enter_wing(true, |_| panic!("GM bypasses the check")));
        assert!(can_enter_wing(false, |_| true));
        for missing in [
            15956, 15953, 15952, 15954, 15936, 16011, 16061, 16060, 16062, 16063, 16064, 16065,
            16028, 15931, 15932, 15928,
        ] {
            assert!(!can_enter_wing(false, |entry| entry != missing));
        }
    }

    #[test]
    fn each_naxxramas_greeting_has_its_own_speaker_and_sound() {
        let (speaker, sound, _) = greeting(4113).unwrap();
        assert_eq!((speaker, sound), (15928, 8872));
        let (speaker, sound, _) = greeting(4115).unwrap();
        assert_eq!((speaker, sound), (15953, 8799));
        assert_eq!(greeting(HUB), None);
    }
}
