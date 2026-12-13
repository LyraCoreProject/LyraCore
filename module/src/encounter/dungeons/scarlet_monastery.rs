//! vMaNGOS d9173eca instance_scarlet_monastery.cpp, TYPE_MOGRAINE_AND_WHITE_EVENT.
//! Field 1 has five stages. In particular, 2 is a feigned death and 3 is revival.
pub(crate) mod ashbringer;

use super::*;
use crate::creatures::{eventai, leg::ScriptedMove};
use crate::encounter::{
    get_encounter_data, notify, EncounterBinding, EncounterSignal, ENCOUNTER_NOT_STARTED,
};
use crate::game_melee_attack;
use spacetimedb::rand::Rng;

pub(crate) const MAP: u32 = 189;
pub(super) const PAIR: u32 = key(MAP, 1);
pub(super) const MOGRAINE: u32 = 3976;
pub(super) const WHITEMANE: u32 = 3977;
const DOOR: u32 = 104600;
const ASSISTANTS: [u32; 6] = [4299, 4300, 4301, 4302, 4303, 4540];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
enum Stage {
    Reset = 0,
    Fighting = 1,
    Fallen = 2,
    Revived = 3,
    Done = 4,
}

impl Stage {
    fn save(self, ctx: &ReducerContext, instance: u64) {
        let state = match self {
            Self::Reset => ENCOUNTER_NOT_STARTED,
            Self::Done => ENCOUNTER_DONE,
            _ => ENCOUNTER_IN_PROGRESS,
        };
        upsert_state_row(ctx, instance, PAIR, state, self as u32);
    }
}

pub(crate) fn spell_target(spell: u32) -> Option<u32> {
    match spell {
        9232 | 28697 => Some(MOGRAINE),
        9257 => Some(WHITEMANE),
        _ => None,
    }
}

pub(super) fn hidden(ctx: &ReducerContext, spawn: &CreatureSpawn) -> bool {
    matches!(spawn.entry, MOGRAINE | WHITEMANE)
        && (get_encounter_state(ctx, spawn.instance_id, PAIR) == ENCOUNTER_DONE
            || (spawn.entry == WHITEMANE
                && get_encounter_state(ctx, spawn.instance_id, ashbringer::CATHEDRAL)
                    == ENCOUNTER_IN_PROGRESS))
}

fn member(ctx: &ReducerContext, instance: u64, entry: u32) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(entry)
        .find(|unit| unit.map_id == MAP && unit.instance_id == instance && !unit.is_player())
}

pub(super) fn died(ctx: &ReducerContext, boss: &WorldEntity) {
    let other = if boss.entry == MOGRAINE {
        WHITEMANE
    } else {
        MOGRAINE
    };
    if member(ctx, boss.instance_id, other).is_some_and(|unit| unit.dead) {
        if let Err(error) = notify(
            ctx,
            boss,
            EncounterBinding::ScarletMonasteryMograine,
            EncounterSignal::Complete,
        ) {
            spacetimedb::log::warn!("Scarlet Monastery completion: {error}");
        }
    }
}

// Unlike the chapel entrance, this door changes GO state without GO_ACTIVATED.
fn inquisitor_door(ctx: &ReducerContext, instance: u64, open: bool) {
    for mut door in ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((DOOR, MAP, instance))
    {
        door.state = u8::from(open);
        door.update(ctx);
    }
}

fn in_assist_range(distance_sq: f32, radii: f32) -> bool {
    let limit = 82.0 + radii;
    distance_sq < limit * limit
}

fn assist(ctx: &ReducerContext, mograine: &WorldEntity) {
    let Some(fight) = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(mograine.guid)
    else {
        return;
    };
    let radius = crate::combat::reach::bounding_radius(ctx, mograine);
    for entry in ASSISTANTS {
        for ally in ctx.db.game_world_entity().by_entry().filter(entry) {
            if ally.map_id != MAP
                || ally.instance_id != mograine.instance_id
                || ally.dead
                || ally.is_player()
            {
                continue;
            }
            let radii = radius + crate::combat::reach::bounding_radius(ctx, &ally);
            if in_assist_range(crate::world::distance_sq(ctx, mograine, &ally), radii) {
                let _ = crate::combat::apply_start_attack(ctx, ally.guid, fight.target_guid);
            }
        }
    }
}

fn approach(
    ctx: &ReducerContext,
    whitemane: u64,
    mograine: &WorldEntity,
    point: u32,
) -> Result<(), String> {
    let at = crate::world::position(ctx, mograine);
    let to = if point == 101 {
        // 397702 uses GetNearPoint with a random angle and zero searcher radius.
        if crate::spell::is_movement_blocked(ctx, whitemane)
            || eventai::movement::intent(ctx, whitemane).is_some_and(|intent| intent.immobilized)
        {
            return Err("Whitemane cannot move".into());
        }
        let angle = ctx.rng().gen_range(0.0..std::f32::consts::TAU);
        let radius = 3.0 + crate::combat::reach::bounding_radius(ctx, mograine);
        let x = at.x + radius * angle.cos();
        let y = at.y + radius * angle.sin();
        (
            x,
            y,
            crate::terrain::snap_z(ctx, MAP, mograine.instance_id, x, y, at.z),
        )
    } else {
        (at.x, at.y, at.z)
    };
    ScriptedMove {
        to,
        run: true,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(point),
    }
    .start(ctx, whitemane)
}

fn reset_stage(both_alive: bool, previous: u32) -> (Stage, bool) {
    if both_alive {
        (Stage::Reset, previous == Stage::Fallen as u32)
    } else {
        (Stage::Done, false)
    }
}

pub(crate) fn apply(
    ctx: &ReducerContext,
    source: &WorldEntity,
    signal: EncounterSignal,
) -> Result<(), String> {
    use EncounterSignal::*;
    let instance = source.instance_id;
    let stage = match (source.entry, signal) {
        (MOGRAINE | WHITEMANE, Reset) => {
            let mograine = member(ctx, instance, MOGRAINE);
            let whitemane = member(ctx, instance, WHITEMANE);
            let both_alive = mograine.as_ref().is_some_and(|m| !m.dead)
                && whitemane.as_ref().is_some_and(|w| !w.dead);
            let (stage, respawn) = reset_stage(both_alive, get_encounter_data(ctx, instance, PAIR));
            if stage == Stage::Done {
                stage.save(ctx, instance);
                for unit in mograine.into_iter().chain(whitemane) {
                    crate::creatures::despawn_creature_entity(ctx, unit.guid);
                }
                return Ok(());
            }
            inquisitor_door(ctx, instance, false);
            if let Some(healer) = whitemane.filter(|_| respawn) {
                eventai::mobility::respawn(ctx, MAP, instance, healer.guid, true)?;
            }
            stage
        }
        (MOGRAINE, Begin) => {
            inquisitor_door(ctx, instance, false);
            assist(ctx, source);
            Stage::Fighting
        }
        (MOGRAINE, MograineFell) => {
            inquisitor_door(ctx, instance, true);
            if let Some(healer) = member(ctx, instance, WHITEMANE) {
                let guid = healer.guid;
                dialogue::say(ctx, healer, 2973);
                if let Err(error) = approach(ctx, guid, source, 100) {
                    spacetimedb::log::warn!("Whitemane entering the cathedral: {error}");
                }
            }
            Stage::Fallen
        }
        (WHITEMANE, ApproachMograine) => {
            let mograine = living(ctx, source, MOGRAINE).ok_or("Mograine is missing")?;
            return approach(ctx, source.guid, &mograine, 101);
        }
        (MOGRAINE, MograineRevived) => {
            for entry in [MOGRAINE, WHITEMANE] {
                if let Some(unit) = living(ctx, source, entry).filter(|unit| !unit.in_combat()) {
                    eventai::start_zone_combat(ctx, unit.guid);
                }
            }
            Stage::Revived
        }
        (MOGRAINE | WHITEMANE, Complete) => Stage::Done,
        _ => {
            return Err(format!(
                "Invalid Scarlet Monastery signal {signal:?} from {}",
                source.entry
            ))
        }
    };
    stage.save(ctx, instance);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_abbot_joins_mograines_six_assisting_entries() {
        assert_eq!(ASSISTANTS, [4299, 4300, 4301, 4302, 4303, 4540]);
        assert!(in_assist_range(82.0 * 82.0, 1.0));
        assert!(!in_assist_range(83.0 * 83.0, 1.0));
    }

    #[test]
    fn evade_only_respawns_whitemane_during_the_first_fall() {
        for previous in 0..=4 {
            assert_eq!(reset_stage(false, previous), (Stage::Done, false));
            assert_eq!(reset_stage(true, previous), (Stage::Reset, previous == 2));
        }
    }

    #[test]
    fn resurrection_and_lay_on_hands_have_opposite_recipients() {
        assert_eq!(spell_target(9232), Some(3976));
        assert_eq!(spell_target(9257), Some(3977));
        assert_eq!(spell_target(9256), None);
    }
}
