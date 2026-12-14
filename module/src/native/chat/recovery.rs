use super::*;
use crate::{game_graveyard, game_spell};
use lyracore_shared::constants::player_flags;

const STUCK: u32 = 7355;
const UNDYING_SOUL: u32 = 20939;

#[derive(Debug, PartialEq)]
enum Recovery {
    Refused(u32),
    Cast(u32),
    Graveyard,
}

fn select(
    unstuck: bool,
    flying: bool,
    fighting: bool,
    player: &crate::WorldEntity,
    unavailable: impl FnOnce() -> bool,
) -> Recovery {
    if !unstuck {
        return if flying {
            Recovery::Refused(18)
        } else if fighting {
            Recovery::Refused(23)
        } else {
            Recovery::Cast(STUCK)
        };
    }
    if flying
        || fighting
        || player.level < 10
        || (player.dead && player.player_flags & player_flags::GHOST == 0)
        || unavailable()
    {
        Recovery::Refused(67)
    } else if player.dead {
        Recovery::Graveyard
    } else {
        Recovery::Cast(UNDYING_SOUL)
    }
}

pub(super) fn run(ctx: &ReducerContext, guid: u64, unstuck: bool) -> String {
    let Ok(player) = crate::helpers::live_entity(ctx, guid) else {
        return String::new();
    };
    let recovery = select(
        unstuck,
        crate::taxi::is_in_flight(ctx, guid),
        player.combat_until_ms > crate::time::now_ms(ctx),
        &player,
        || {
            crate::battleground::participates(ctx, guid)
                || !crate::items::equip::spell_ready(
                    ctx,
                    guid,
                    UNDYING_SOUL,
                    ctx.db
                        .game_spell()
                        .spell_id()
                        .find(UNDYING_SOUL)
                        .map_or(0, |s| s.category),
                )
        },
    );
    if unstuck && !matches!(recovery, Recovery::Refused(_)) {
        let at = crate::world::position(ctx, &player);
        spacetimedb::log::info!(
            "Player {guid} used unstuck on map {} at ({}, {}, {})",
            player.map_id,
            at.x,
            at.y,
            at.z
        );
    }
    let (id, fallback) = match recovery {
        Recovery::Refused(18) => (18, "Cannot do that while flying."),
        Recovery::Refused(23) => (23, "Cannot do that while fighting."),
        Recovery::Refused(_) => (67, "You may not use the unstuck command at this time."),
        Recovery::Cast(id) => {
            let request = crate::spell::CastRequest::new(guid, id, player.level as u8, guid);
            let _ = crate::spell::begin_cast(
                ctx,
                &request,
                crate::spell::CreatureSpellCasterAdmission::Living,
            );
            if id == STUCK {
                return String::new();
            }
            (68,"Unstuck activated. You will die once the buff expires.\nDo not enter combat or cast spells, or it will be cancelled.\nPlease note that any use of this command is logged.")
        }
        Recovery::Graveyard => {
            crate::native::aura::relay_scope(ctx, || {
                crate::spell::apply_spell_auras(
                    ctx,
                    crate::ghost::RESURRECTION_SICKNESS_SPELL,
                    guid,
                    1,
                    1,
                )
            });
            let _ = crate::spell::cast::script_cooldown(ctx, guid, UNDYING_SOUL, Some(3_600_000));
            let at = crate::world::position(ctx, &player);
            let grave = crate::graveyard::linked_graveyard(
                ctx,
                player.map_id,
                [at.x, at.y, at.z],
                player.race(),
            )
            .or_else(|| {
                ctx.db.game_graveyard().id().find(
                    if crate::graveyard::team_for_race(player.race()) == 67 {
                        10u32
                    } else {
                        4u32
                    },
                )
            });
            if let Some(gy) = grave {
                let _ = crate::world::teleport(ctx, guid, gy.map_id, 0, [gy.x, gy.y, gy.z, gy.o]);
            }
            (69,"The unstuck function has been successfully activated.\nYou have been teleported to the nearest graveyard.\nPlease note that any use of this command is logged.")
        }
    };
    info::translated(ctx, crate::native::locale::viewer(ctx, guid), id, fallback)
}

#[test]
fn recovery_commands_distinguish_flight_combat_corpses_and_released_ghosts() {
    use Recovery::*;
    assert_eq!(player_command("st"), Some(PlayerCommand::Start));
    assert_eq!(player_command("uns"), Some(PlayerCommand::Unstuck));
    let mut p = crate::WorldEntity::blank(1, 0, 0, [0.0; 4]);
    p.level = 9;
    assert_eq!(select(false, true, true, &p, || panic!()), Refused(18));
    assert_eq!(select(false, false, true, &p, || panic!()), Refused(23));
    assert_eq!(select(false, false, false, &p, || panic!()), Cast(7355));
    assert_eq!(select(true, false, false, &p, || false), Refused(67));
    p.level = 10;
    for (flight, combat, blocked) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        assert_eq!(select(true, flight, combat, &p, || blocked), Refused(67));
    }
    assert_eq!(select(true, false, false, &p, || false), Cast(20939));
    p.dead = true;
    assert_eq!(select(true, false, false, &p, || false), Refused(67));
    p.player_flags |= player_flags::GHOST;
    assert_eq!(select(true, false, false, &p, || false), Graveyard);
}
