//! instance_naxxramas::onNaxxramasAreaTrigger and WingsAreCleared.
use super::Entrant;
use crate::encounter::{dungeons::naxxramas::wings_cleared, get_encounter_state};

const MAP: u32 = 533;
const HUB: u32 = 4156;

fn can_enter_wing(gm: bool, state: impl FnMut(u32) -> u8) -> bool {
    gm || wings_cleared(state)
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
    if trigger == 4112 && !gm {
        if let Some(boss) = entrant.creature(15990, None) {
            crate::encounter::dungeons::naxxramas::kel_thuzad::pull(ctx, boss);
        }
        return;
    }
    if trigger == HUB {
        if can_enter_wing(gm, |id| get_encounter_state(ctx, player.instance_id, id)) {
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
        use crate::encounter::{ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS};
        let mut required = std::collections::BTreeSet::new();
        assert!(can_enter_wing(false, |id| {
            required.insert(id);
            ENCOUNTER_DONE
        }));
        assert_eq!(required.len(), 13);
        for missing in required {
            assert!(!can_enter_wing(false, |id| if id == missing {
                ENCOUNTER_IN_PROGRESS
            } else {
                ENCOUNTER_DONE
            }));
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
