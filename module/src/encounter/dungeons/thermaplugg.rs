//! vMaNGOS boss_thermaplugg.cpp and instance_gnomeregan.cpp.
//! The boss AI advances the faces only while it has a victim.
use super::*;
use crate::creatures::{
    eventai::{
        self,
        mobility::{game_creature_ai_summon_origin, SummonDespawn},
        MovementOperation, MovementSwitch,
    },
    leg::ScriptedMove,
    place_temporary_summon, SummonLocation,
};
use spacetimedb::{rand::Rng, table};

pub(crate) const FACES: [u32; 6] = [142211, 142210, 142209, 142208, 142213, 142212];
const BOMB: u32 = 7915;

#[table(accessor = game_thermaplugg, name = "volatile_game_thermaplugg")]
pub struct Thermaplugg {
    #[primary_key]
    pub instance: u64,
    #[unique]
    pub boss: u64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    // Zero means closed. Indexes follow gnomeregan.h, not template order.
    pub due_ms: Vec<u64>,
}
crate::outside_table_catalog!(game_thermaplugg);

fn arm(deadline: &mut u64, now: u64) -> bool {
    if *deadline != 0 {
        return false;
    }
    *deadline = now + 3000;
    true
}

fn cancel_face(deadlines: &mut [u64], entry: u32) -> bool {
    let Some(i) = FACES.iter().position(|&face| face == entry) else {
        return false;
    };
    std::mem::take(&mut deadlines[i]) != 0
}

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_thermaplugg().instance().delete(instance);
}

pub(super) fn transition(ctx: &ReducerContext, boss: &WorldEntity, state: u8) {
    clear(ctx, boss.instance_id);
    if state == ENCOUNTER_IN_PROGRESS {
        let pos = crate::world::position(ctx, boss);
        let mut due_ms = vec![0; FACES.len()];
        arm(&mut due_ms[2], crate::time::now_ms(ctx));
        ctx.db.game_thermaplugg().insert(Thermaplugg {
            instance: boss.instance_id,
            boss: boss.guid,
            x: pos.x,
            y: pos.y,
            z: pos.z,
            due_ms,
        });
        say(ctx, boss.guid, 6173);
    } else if state == ENCOUNTER_FAILED {
        for bomb in ctx.db.game_world_entity().by_entry().filter(BOMB) {
            if bomb.instance_id == boss.instance_id && summoned_by(ctx, bomb.guid, boss.guid) {
                let _ = eventai::mobility::force_despawn(ctx, bomb.guid, 0);
            }
        }
    }
}

fn summoned_by(ctx: &ReducerContext, guid: u64, boss: u64) -> bool {
    ctx.db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(guid)
        .is_some_and(|s| s.summoner_guid == boss)
}

fn say(ctx: &ReducerContext, guid: u64, text: u32) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        dialogue::say(ctx, unit, text);
    }
}

pub(crate) fn slay(ctx: &ReducerContext, guid: u64) {
    if ctx.db.game_thermaplugg().boss().find(guid).is_some() {
        say(ctx, guid, 6175);
    }
}

pub(crate) fn activate(ctx: &ReducerContext, target: u64) -> bool {
    let fights = ctx.db.game_thermaplugg();
    let Some(mut fight) = fights.boss().find(target) else {
        return false;
    };
    let i = ctx.rng().gen_range(0..FACES.len());
    if arm(&mut fight.due_ms[i], crate::time::now_ms(ctx)) {
        if let Some(unit) = ctx.db.game_world_entity().guid().find(target) {
            set_object(ctx, &unit, FACES[i], true);
            fights.instance().update(fight);
        }
    }
    true
}

pub(crate) fn cancel(ctx: &ReducerContext, button: &GameObject, entry: u32) -> bool {
    if button.map_id != GNOMEREGAN || button.instance_id == 0 {
        return false;
    }
    let fights = ctx.db.game_thermaplugg();
    let Some(mut fight) = fights.instance().find(button.instance_id) else {
        return false;
    };
    if !cancel_face(&mut fight.due_ms, entry) {
        return false;
    }
    fights.instance().update(fight);
    true
}

fn advance(
    deadlines: &mut [u64],
    now: u64,
    mut count: usize,
    mut delay: impl FnMut() -> u64,
    mut spawn: impl FnMut(u32) -> bool,
) {
    for (&face, due) in FACES.iter().zip(deadlines) {
        if *due == 0 || now <= *due {
            continue;
        }
        if count < FACES.len() && spawn(face) {
            count += 1;
        }
        // Even at the cap a face starts a fresh countdown.
        *due = now + delay();
    }
}

pub(crate) fn update(ctx: &ReducerContext, guid: u64, phase_change: bool, announce: bool) {
    let fights = ctx.db.game_thermaplugg();
    let Some(mut fight) = fights.boss().find(guid) else {
        return;
    };
    let now = crate::time::now_ms(ctx);
    let due = fight.due_ms.iter().any(|&d| d != 0 && now > d);
    if phase_change {
        say(ctx, guid, 6174);
    }
    if announce {
        say(ctx, guid, 6176);
    }
    if !due {
        return;
    }
    let Some(boss) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let here = crate::world::position(ctx, &boss);
    let count = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(BOMB)
        .filter(|b| {
            b.instance_id == fight.instance
                && b.map_id == GNOMEREGAN
                && here.dist_sq(&crate::world::position(ctx, b)) <= 250.0 * 250.0
        })
        .take(FACES.len())
        .count();
    let origin = (fight.x, fight.y, fight.z);
    advance(
        &mut fight.due_ms,
        now,
        count,
        || ctx.rng().gen_range(10000..=25000),
        |face| spawn(ctx, &boss, origin, face),
    );
    fights.instance().update(fight);
}

fn spawn(ctx: &ReducerContext, boss: &WorldEntity, origin: (f32, f32, f32), entry: u32) -> bool {
    let Some(face) = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((entry, GNOMEREGAN, boss.instance_id))
        .find(|go| !go.despawned)
    else {
        return false;
    };
    let x = 0.35 * origin.0 + 0.65 * face.x;
    let y = 0.35 * origin.1 + 0.65 * face.y;
    let z = -316.2625;
    let location = SummonLocation {
        x,
        y,
        z,
        orientation: 0.0,
        lifetime_ms: 0,
        despawn: SummonDespawn::AtDeath,
    };
    let guid = match place_temporary_summon(ctx, boss, BOMB, location) {
        Ok(guid) => guid,
        Err(error) => {
            spacetimedb::log::warn!("Walking Bomb in {}: {error}", boss.instance_id);
            return false;
        }
    };
    let lx = 0.2 * origin.0 + 0.8 * x;
    let ly = 0.2 * origin.1 + 0.8 * y;
    let lz = crate::terrain::snap_z(ctx, GNOMEREGAN, boss.instance_id, lx, ly, origin.2 - 2.0);
    let fall = ScriptedMove {
        to: (lx, ly, lz),
        run: true,
        travel_ms: (1000.0 * (2.0 * (z - lz).max(0.0) / crate::world::GRAVITY_YD_PER_S2).sqrt())
            as u32,
        pathfinding: false,
        inform_point: Some(1),
    };
    if let Err(error) = fall.start(ctx, guid) {
        spacetimedb::log::warn!("Walking Bomb {guid}: {error}");
    }
    true
}

pub(crate) fn landed(ctx: &ReducerContext, bomb: &WorldEntity, point: u32) {
    if bomb.entry != BOMB || bomb.map_id != GNOMEREGAN || point != 1 || bomb.dead {
        return;
    }
    if ctx
        .db
        .game_thermaplugg()
        .instance()
        .find(bomb.instance_id)
        .is_some_and(|fight| summoned_by(ctx, bomb.guid, fight.boss))
    {
        eventai::movement::apply(
            ctx,
            bomb.guid,
            eventai::current_definition_revision(ctx, bomb.guid),
            MovementOperation::SetFollowMovement(MovementSwitch { enabled: true }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thermaplugg_buttons_cancel_only_the_matching_countdown() {
        let mut due = [0; 6];
        assert!(arm(&mut due[2], 100));
        assert!(arm(&mut due[4], 200));
        assert!(!arm(&mut due[2], 500));
        assert_eq!(due[2], 3100);
        assert!(cancel_face(&mut due, 142209));
        assert!(!cancel_face(&mut due, 142209));
        advance(&mut due, 3200, 0, || panic!(), |_| panic!());
        assert_eq!(due, [0, 0, 0, 0, 3200, 0]);
        assert!(arm(&mut due[2], 3500));
        assert_eq!(due[2], 6500);
    }

    #[test]
    fn thermaplugg_simultaneous_faces_share_the_cap_and_rearm_even_when_full() {
        let mut due = [3000, 3000, 0, 3001, 0, 0];
        let mut spawned = Vec::new();
        let mut delays = [10000, 25000].into_iter();
        advance(
            &mut due,
            3001,
            5,
            || delays.next().unwrap(),
            |face| {
                spawned.push(face);
                true
            },
        );
        assert_eq!(spawned, [142211]);
        assert_eq!(due, [13001, 28001, 0, 3001, 0, 0]);
        advance(&mut due, 3002, 6, || 12000, |_| panic!());
        assert_eq!(due[3], 15002);
        advance(
            &mut due,
            13002,
            4,
            || 10000,
            |face| {
                spawned.push(face);
                true
            },
        );
        assert_eq!(spawned, [142211, 142211]);
    }
}
