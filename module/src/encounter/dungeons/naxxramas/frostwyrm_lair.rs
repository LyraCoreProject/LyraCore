//! vMaNGOS d9173eca go_sapphiron_birth (boss_sapphiron.cpp) and the TYPE_SAPPHIRON
//! transitions of instance_naxxramas.cpp: the delayed summon and the exchange that
//! opens Kel'Thuzad's door after Sapphiron dies.
use super::*;
use crate::encounter::ENCOUNTER_NOT_STARTED;
use crate::world;

const BIRTH: u32 = 181356;
const WATERFALL_DOOR: u32 = 181225;
const KEL_THUZAD_DOOR: u32 = 181228;
const KEL_THUZAD: u32 = 15990;
const LICH_KING: u32 = 16980;
// naxxramas.h SPAWN_ANIM_TIMER and aSapphPositions.
const SPAWN_ANIM_MS: u64 = 22000;
const LAIR: [f32; 4] = [3522.56, -5236.76, 137.626, 4.4855];
// The trap's data2 radius, measured between bounding spheres.
const BIRTH_RADIUS: f32 = 80.0;
const OBJECT_RADIUS: f32 = 0.388_888_9;
const EXCHANGE_DELAY_MS: u64 = 12000;

#[table(
    accessor = game_sapphiron_birth,
    name = "volatile_game_sapphiron_birth",
    scheduled(summon_sapphiron),
)]
pub struct SapphironBirth {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub instance: u64,
}
crate::outside_table_catalog!(game_sapphiron_birth);

#[table(
    accessor = game_kel_thuzad_exchange,
    name = "volatile_game_kel_thuzad_exchange",
    scheduled(advance_kel_thuzad_exchange),
)]
pub struct KelThuzadExchange {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub instance: u64,
    pub step: u8,
}
crate::outside_table_catalog!(game_kel_thuzad_exchange);

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_sapphiron_birth().instance().delete(instance);
    ctx.db
        .game_kel_thuzad_exchange()
        .instance()
        .delete(instance);
}

fn due_in(ctx: &ReducerContext, delay_ms: u64) -> ScheduleAt {
    time::schedule_time(
        ctx,
        Timestamp::from_micros_since_unix_epoch(((time::now_ms(ctx) + delay_ms) * 1000) as i64),
    )
}

fn sapphiron_present(ctx: &ReducerContext, instance: u64) -> bool {
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(sapphiron::ENTRY)
        .any(|u| u.map_id == MAP && u.instance_id == instance && !u.is_player())
}

fn birth_object(ctx: &ReducerContext, instance: u64) -> Option<GameObject> {
    ctx.db
        .game_gameobject()
        .by_template_scope()
        .filter((BIRTH, MAP, instance))
        .find(|go| !go.despawned)
}

fn wakes(state: u8, living_player: bool, gm: bool, present: bool) -> bool {
    living_player && !gm && state == ENCOUNTER_NOT_STARTED && !present
}

fn within_birth(distance_sq: f32, padding: f32) -> bool {
    distance_sq < (BIRTH_RADIUS + padding).powi(2)
}

/// The environmental trap's player search: the first living non-GM Character within
/// reach of the bones before the encounter starts begins the summon.
pub(crate) fn approach(ctx: &ReducerContext, player: &WorldEntity) {
    if player.map_id != MAP || player.instance_id == 0 {
        return;
    }
    let instance = player.instance_id;
    if get_encounter_state(ctx, instance, sapphiron::ID) != ENCOUNTER_NOT_STARTED {
        return;
    }
    let Some(bones) = birth_object(ctx, instance) else {
        return;
    };
    let at = world::position(ctx, player);
    let (dx, dy, dz) = (at.x - bones.x, at.y - bones.y, at.z - bones.z);
    let padding = OBJECT_RADIUS + crate::combat::reach::bounding_radius(ctx, player);
    if !within_birth(dx * dx + dy * dy + dz * dz, padding)
        || !crate::instance::run_is_live(ctx, instance, MAP)
        || !wakes(
            ENCOUNTER_NOT_STARTED,
            player.is_player() && !player.dead,
            crate::auth::is_game_master(ctx, player.guid),
            sapphiron_present(ctx, instance),
        )
    {
        return;
    }
    upsert_state_row(ctx, instance, sapphiron::ID, SPECIAL, 0);
    crate::native::object::despawn_anim(ctx, bones.guid);
    let timers = ctx.db.game_sapphiron_birth();
    timers.instance().delete(instance);
    timers.insert(SapphironBirth {
        scheduled_id: 0,
        scheduled_at: due_in(ctx, SPAWN_ANIM_MS),
        instance,
    });
}

#[reducer]
pub fn summon_sapphiron(ctx: &ReducerContext, timer: SapphironBirth) {
    if !time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_sapphiron_birth()
            .scheduled_id()
            .delete(timer.scheduled_id)
        || !crate::instance::run_is_live(ctx, timer.instance, MAP)
        || get_encounter_state(ctx, timer.instance, sapphiron::ID) != SPECIAL
        || sapphiron_present(ctx, timer.instance)
    {
        return;
    }
    // vmangos summons through a player in the map. The bones are the instance's own
    // summoner here, so the summon has no player owner.
    let Some(bones) = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((BIRTH, MAP, timer.instance))
        .next()
    else {
        return;
    };
    let [x, y, z, orientation] = LAIR;
    if let Err(error) = mobility::place_object_summon(
        ctx,
        &bones,
        sapphiron::ENTRY,
        SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: 0,
            despawn: mobility::SummonDespawn::WithCorpse,
        },
    ) {
        spacetimedb::log::warn!("Sapphiron in instance {}: {error}", timer.instance);
    }
}

/// UpdateBossGate(GO_KELTHUZAD_WATERFALL_DOOR, DONE) and EVENT_KT_LK_DIALOGUE_1 twelve
/// seconds later. Kel'Thuzad's own door waits for the last line.
pub(super) fn sapphiron_done(ctx: &ReducerContext, boss: &WorldEntity) {
    set_object(ctx, boss, WATERFALL_DOOR, true);
    let exchanges = ctx.db.game_kel_thuzad_exchange();
    exchanges.instance().delete(boss.instance_id);
    exchanges.insert(KelThuzadExchange {
        scheduled_id: 0,
        scheduled_at: due_in(ctx, EXCHANGE_DELAY_MS),
        instance: boss.instance_id,
        step: 0,
    });
}

/// One step of EVENT_KT_LK_DIALOGUE_1..5: speaker, line and the delay to the next step.
/// The step after the last line opens GO_KELTHUZAD_DOOR.
fn exchange_line(step: u8) -> Option<(u32, u32, u64)> {
    match step {
        0 => Some((KEL_THUZAD, 12990, 5000)),
        1 => Some((LICH_KING, 12988, 16500)),
        2 => Some((KEL_THUZAD, 12991, 6000)),
        3 => Some((LICH_KING, 12989, 8000)),
        4 => Some((KEL_THUZAD, 12992, 5500)),
        _ => None,
    }
}

#[reducer]
pub fn advance_kel_thuzad_exchange(ctx: &ReducerContext, timer: KelThuzadExchange) {
    if !time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_kel_thuzad_exchange()
            .scheduled_id()
            .delete(timer.scheduled_id)
        || !crate::instance::run_is_live(ctx, timer.instance, MAP)
    {
        return;
    }
    let Some((speaker, text, next_ms)) = exchange_line(timer.step) else {
        set_object_in(ctx, MAP, timer.instance, KEL_THUZAD_DOOR, true);
        return;
    };
    // DoOrSimulateScriptTextForThisInstance: the line is a zone yell from the stored speaker.
    if let Some(unit) = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(speaker)
        .find(|u| u.map_id == MAP && u.instance_id == timer.instance && !u.is_player())
    {
        dialogue::say(ctx, unit, text);
    }
    ctx.db.game_kel_thuzad_exchange().insert(KelThuzadExchange {
        scheduled_id: 0,
        scheduled_at: due_in(ctx, next_ms),
        instance: timer.instance,
        step: timer.step + 1,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_living_player_before_the_encounter_wakes_an_absent_sapphiron() {
        assert!(wakes(ENCOUNTER_NOT_STARTED, true, false, false));
        assert!(!wakes(ENCOUNTER_NOT_STARTED, false, false, false));
        assert!(!wakes(ENCOUNTER_NOT_STARTED, true, true, false));
        assert!(!wakes(ENCOUNTER_NOT_STARTED, true, false, true));
        for state in [
            ENCOUNTER_IN_PROGRESS,
            ENCOUNTER_DONE,
            ENCOUNTER_FAILED,
            SPECIAL,
        ] {
            assert!(!wakes(state, true, false, false));
        }
        assert!(within_birth(80.0f32.powi(2) - 1.0, 0.0));
        assert!(!within_birth(80.0f32.powi(2), 0.0));
        assert!(within_birth(80.5f32.powi(2), 1.0));
        assert_eq!(SPAWN_ANIM_MS, 22000);
    }

    #[test]
    fn the_exchange_alternates_speakers_and_opens_the_door_after_the_fifth_line() {
        let mut elapsed = EXCHANGE_DELAY_MS;
        let mut spoken = Vec::new();
        let mut step = 0;
        while let Some((speaker, text, next)) = exchange_line(step) {
            spoken.push((elapsed, speaker, text));
            elapsed += next;
            step += 1;
        }
        assert_eq!(
            spoken,
            [
                (12000, KEL_THUZAD, 12990),
                (17000, LICH_KING, 12988),
                (33500, KEL_THUZAD, 12991),
                (39500, LICH_KING, 12989),
                (47500, KEL_THUZAD, 12992),
            ]
        );
        // EVENT_KT_LK_DIALOGUE_GATE_OPEN follows the last line by 5.5 seconds.
        assert_eq!((step, elapsed), (5, 53000));
        assert_eq!(
            gate(MAP, WATERFALL_DOOR),
            Some(sapphiron::ID),
            "a reloaded lair restores both doors from Sapphiron's state"
        );
        assert_eq!(gate(MAP, KEL_THUZAD_DOOR), Some(sapphiron::ID));
    }
}
