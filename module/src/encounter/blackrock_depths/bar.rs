//! vMaNGOS d9173eca go_bar_ale_mug and boss_plugger_spazzringAI::WarnThief and
//! AttackThief (blackrock_depths.cpp), with TYPE_PLUGGER in instance_blackrock_depths.cpp.
//! Plugger warns the first two thieves of the Grim Guzzler's ale and food and attacks
//! the third. His death starts the bar event without him.
use super::*;
use crate::creatures::presentation::apply_relay_faction;
use spacetimedb::rand::Rng;

const PLUGGER: u32 = 9499;
const TYPE_PLUGGER: u32 = BRD | 34;
const DARK_IRON: u32 = 54;
const WARNINGS: [u32; 3] = [5054, 5053, 5055];
const THREATS: [u32; 2] = [5060, 5267];
const SPECIAL: u8 = 4;

// TYPE_RIBBLY uses each crony's own victim, even when the gossip player
// has just started combat with Ribbly. Idle cronies only change faction.
pub(crate) fn ribbly(ctx: &ReducerContext, instance: u64) -> Result<(), String> {
    use crate::game_melee_attack;

    for crony in ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(10043u32)
        .filter(|u| u.map_id == MAP && u.instance_id == instance && !u.dead && !u.is_player())
    {
        apply_relay_faction(ctx, crony.guid, 14, false)?;
        if let Some(attack) = ctx.db.game_melee_attack().attacker_guid().find(crony.guid) {
            crate::creatures::cycle::direct_attack(ctx, crony.guid, attack.target_guid);
        }
    }
    upsert_state_row(ctx, instance, BRD | 9, ENCOUNTER_DONE, 0);
    Ok(())
}

/// SetData(TYPE_PLUGGER, SPECIAL): the next state and count, and whether Plugger attacks.
fn theft(state: u8, stolen: u32) -> Option<(u8, u32, bool)> {
    if matches!(state, ENCOUNTER_IN_PROGRESS | ENCOUNTER_DONE) {
        return None;
    }
    let stolen = stolen + 1;
    Some(if stolen == 3 {
        (ENCOUNTER_IN_PROGRESS, stolen, true)
    } else {
        (SPECIAL, stolen, false)
    })
}

/// GOHello of a Dark Iron Ale Mug or Grim Guzzler Boar. The chest still opens.
pub(crate) fn stolen(ctx: &ReducerContext, thief: &WorldEntity) {
    let instance = thief.instance_id;
    if !thief.is_player()
        || thief.map_id != MAP
        || instance == 0
        || !crate::instance::run_is_live(ctx, instance, MAP)
    {
        return;
    }
    let Some(plugger) = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(PLUGGER)
        .find(|u| u.map_id == MAP && u.instance_id == instance && !u.is_player())
    else {
        return;
    };
    let stolen = crate::encounter::get_encounter_data(ctx, instance, TYPE_PLUGGER);
    let Some((state, stolen, attacks)) =
        theft(get_encounter_state(ctx, instance, TYPE_PLUGGER), stolen)
    else {
        return;
    };
    upsert_state_row(ctx, instance, TYPE_PLUGGER, state, stolen);
    if plugger.dead {
        return;
    }
    let line = if attacks {
        THREATS[ctx.rng().gen_range(0..THREATS.len())]
    } else {
        WARNINGS[ctx.rng().gen_range(0..WARNINGS.len())]
    };
    crate::encounter::dungeons::dialogue::say_by_guid(ctx, plugger.guid, line);
    let at = crate::world::position(ctx, thief);
    if let Some(mut unit) = ctx.db.game_world_entity().guid().find(plugger.guid) {
        let from = crate::world::position(ctx, &unit);
        let facing = (at.y - from.y).atan2(at.x - from.x);
        crate::creatures::leg::face(ctx, &mut unit, facing);
        let _ = unit.update(ctx);
    }
    if attacks {
        // TEMPFACTION_RESTORE_RESPAWN survives combat stop and evade.
        if let Err(error) = apply_relay_faction(ctx, plugger.guid, DARK_IRON, false) {
            spacetimedb::log::warn!("Plugger in instance {instance}: {error}");
        }
        if let Err(error) = crate::combat::apply_start_attack(ctx, plugger.guid, thief.guid) {
            spacetimedb::log::warn!("Plugger in instance {instance}: {error}");
        }
    }
}

/// JustDied sets the event in progress even though Plugger is gone.
pub(crate) fn plugger_died(ctx: &ReducerContext, plugger: &crate::hooks::CreatureDeathPayload) {
    let instance = plugger.instance_id;
    if plugger.entry != PLUGGER
        || instance == 0
        || !crate::instance::run_is_live(ctx, instance, MAP)
    {
        return;
    }
    let stolen = crate::encounter::get_encounter_data(ctx, instance, TYPE_PLUGGER);
    upsert_state_row(ctx, instance, TYPE_PLUGGER, ENCOUNTER_IN_PROGRESS, stolen);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugger_warns_twice_and_attacks_the_third_thief() {
        let mut state = ENCOUNTER_NOT_STARTED;
        let mut stolen = 0;
        let mut answers = Vec::new();
        for _ in 0..4 {
            match theft(state, stolen) {
                Some((next, count, attacks)) => {
                    answers.push(Some(attacks));
                    (state, stolen) = (next, count);
                }
                None => answers.push(None),
            }
        }
        assert_eq!(answers, [Some(false), Some(false), Some(true), None]);
        assert_eq!((state, stolen), (ENCOUNTER_IN_PROGRESS, 3));
        // His death and a finished bar both end the warnings.
        assert_eq!(theft(ENCOUNTER_DONE, 0), None);
        assert_eq!(theft(ENCOUNTER_IN_PROGRESS, 1), None);
        assert_eq!(theft(SPECIAL, 1), Some((SPECIAL, 2, false)));
        assert_eq!(TYPE_PLUGGER & 0xff, 34);
    }
}
