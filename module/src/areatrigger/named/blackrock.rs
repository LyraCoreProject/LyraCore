//! Blackrock Mountain triggers: vmangos d9173eca blackrock_depths.cpp at_shadowforge_bridge and
//! instance_blackrock_spire.cpp at_blackrock_spire (AREATRIGGER_ENTER_UBRS).
use super::{Entrant, SummonDespawn};
use crate::{game_gameobject, game_gameobject_template, game_world_entity, time, WorldEntity};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

pub(super) const DEPTHS: u32 = 230;
pub(super) const SPIRE: u32 = 229;
pub(crate) const BRIDGE_TRIGGER: u32 = 1786;
pub(super) const UBRS_TRIGGER: u32 = 2046;

const GUARDSMAN: u32 = 8891;
const SAY_GUARD_AGGRO: u32 = 5271;
const MASTER_POSE: [f32; 4] = [642.366, -274.5155, -43.10918, 0.471_238_9];
const SLAVE_POSE: [f32; 4] = [740.1137, -283.3448, -42.75082, 2.86234];
// MoveFollow(master, 2.0f, 0).
const FOLLOW_DISTANCE: f32 = 2.0;
// ObjectDefines.h CONTACT_DISTANCE.
const CONTACT_DISTANCE: f32 = 0.5;

/// WorldObject::GetContactPoint from `target` toward `mover`: the point at the sum of both bounding
/// radii and the contact distance, or the mover's own place when already in contact.
fn contact_point(
    target: [f32; 3],
    target_radius: f32,
    mover: [f32; 3],
    mover_radius: f32,
) -> [f32; 3] {
    let (dx, dy) = (mover[0] - target[0], mover[1] - target[1]);
    if dx.hypot(dy) < CONTACT_DISTANCE {
        return mover;
    }
    let angle = dy.atan2(dx);
    let reach = target_radius + mover_radius + CONTACT_DISTANCE;
    [
        target[0] + reach * angle.cos(),
        target[1] + reach * angle.sin(),
        target[2],
    ]
}

/// Where a follower stands `distance` behind the place its leader heads for from `leader_from`.
fn behind(leader_from: [f32; 3], leader_to: [f32; 3], distance: f32) -> [f32; 3] {
    let (dx, dy) = (leader_from[0] - leader_to[0], leader_from[1] - leader_to[1]);
    let length = dx.hypot(dy);
    if length <= f32::EPSILON {
        return leader_to;
    }
    [
        leader_to[0] + dx / length * distance,
        leader_to[1] + dy / length * distance,
        leader_to[2],
    ]
}

impl Entrant<'_> {
    /// AreaTrigger_at_shadowforge_bridge after its GM, living and TYPE_BRIDGE checks: the lead
    /// guard calls out and runs to the entrant, and the second follows it. Neither has a timer;
    /// each goes with its corpse (TEMPSUMMON_DEAD_DESPAWN).
    pub(super) fn shadowforge_bridge(&self) {
        let ctx = self.ctx;
        let Some(master) = self
            .summon(GUARDSMAN, MASTER_POSE, 0, SummonDespawn::WithCorpse)
            .and_then(|guid| ctx.db.game_world_entity().guid().find(guid))
        else {
            return;
        };
        crate::encounter::dungeons::dialogue::say_by_guid(ctx, master.guid, SAY_GUARD_AGGRO);
        let from = crate::world::position(ctx, &master);
        let at = crate::world::position(ctx, self.player);
        let to = contact_point(
            [at.x, at.y, at.z],
            crate::combat::reach::bounding_radius(ctx, self.player),
            [from.x, from.y, from.z],
            crate::combat::reach::bounding_radius(ctx, &master),
        );
        // SetWalk(false) before the point move.
        let [x, y, z] = to;
        let _ = crate::creatures::leg::move_to_point(ctx, master.guid, x, y, z, true);
        if let Some(slave) = self.summon(GUARDSMAN, SLAVE_POSE, 0, SummonDespawn::WithCorpse) {
            let [x, y, z] = behind([from.x, from.y, from.z], to, FOLLOW_DISTANCE);
            let _ = crate::creatures::leg::move_to_point(ctx, slave, x, y, z, true);
        }
    }
}

pub(super) fn holds_seal(ctx: &ReducerContext, player: &WorldEntity) -> bool {
    // Player::HasItemCount(12344, 1) counts carried items, not the bank.
    crate::items::item_count(ctx, player.guid, SEAL_OF_ASCENSION) >= 1
}

const SEAL_OF_ASCENSION: u32 = 12344;
const DRAGONSPINE_DOOR: u32 = 164725;
// GO_BRAZIER01 through GO_BRAZIER06, lit in pairs.
const BRAZIERS: [[u32; 2]; 3] = [[175528, 175529], [175530, 175531], [175532, 175533]];
// TYPE_EVENT_DOOR_UBRS DONE arms m_uiUBRSDoor_Timer at 2000; each later step rearms it at 3000.
const FIRST_STEP_MS: u32 = 2000;
const NEXT_STEP_MS: u32 = 3000;
const DOOR_STEP: u8 = 3;

/// The objects one step of instance_blackrock_spire's door timer uses, and the delay to the next.
fn door_step(step: u8) -> Option<(&'static [u32], Option<u32>)> {
    match step {
        0..=2 => Some((&BRAZIERS[usize::from(step)][..], Some(NEXT_STEP_MS))),
        DOOR_STEP => Some((&[DRAGONSPINE_DOOR][..], None)),
        _ => None,
    }
}

#[table(
    accessor = game_ubrs_door_timer,
    name = "volatile_game_ubrs_door_timer",
    scheduled(advance_ubrs_door),
)]
pub struct UbrsDoorTimer {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub instance_id: u64,
    pub step: u8,
}
crate::outside_table_catalog!(game_ubrs_door_timer);

fn after(ctx: &ReducerContext, millis: u32) -> ScheduleAt {
    let now = time::now(ctx);
    time::schedule_time(
        ctx,
        now.checked_add(TimeDuration::from_micros(i64::from(millis) * 1000))
            .unwrap_or(now),
    )
}

/// instance_blackrock_spire::SetData(TYPE_EVENT_DOOR_UBRS, DONE): the Instance lights the braziers
/// two by two and then opens the Dragonspine Door. The caller's once-per-Instance latch stands
/// for the encounter state.
pub(super) fn open_dragonspine_door(ctx: &ReducerContext, instance_id: u64) {
    ctx.db.game_ubrs_door_timer().insert(UbrsDoorTimer {
        scheduled_id: 0,
        scheduled_at: after(ctx, FIRST_STEP_MS),
        instance_id,
        step: 0,
    });
}

#[reducer]
pub fn advance_ubrs_door(ctx: &ReducerContext, timer: UbrsDoorTimer) {
    if !time::scheduler_authorized(ctx) {
        return;
    }
    let Some((entries, next)) = door_step(timer.step) else {
        return;
    };
    for &entry in entries {
        use_in_instance(ctx, entry, timer.instance_id);
    }
    if let Some(delay) = next {
        ctx.db.game_ubrs_door_timer().insert(UbrsDoorTimer {
            scheduled_id: 0,
            scheduled_at: after(ctx, delay),
            instance_id: timer.instance_id,
            step: timer.step + 1,
        });
    }
}

// ScriptedInstance::DoUseDoorOrButton on the Instance's one object of `entry`.
fn use_in_instance(ctx: &ReducerContext, entry: u32, instance_id: u64) {
    let Some(template) = ctx.db.game_gameobject_template().entry().find(entry) else {
        return;
    };
    let objects: Vec<_> = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((entry, SPIRE, instance_id))
        .collect();
    for object in objects {
        crate::gameobject::use_door_or_button(ctx, object, &template);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lead_guard_runs_to_contact_range_on_the_line_from_the_entrant() {
        let to = contact_point([0.0, 0.0, 5.0], 0.5, [10.0, 0.0, 1.0], 1.0);
        assert!((to[0] - 2.0).abs() < 1e-5 && to[1].abs() < 1e-5);
        assert_eq!(to[2], 5.0);
        // Already in contact: the guard stays where it is.
        assert_eq!(
            contact_point([0.0, 0.0, 0.0], 0.5, [0.3, 0.0, 1.0], 1.0),
            [0.3, 0.0, 1.0]
        );
    }

    #[test]
    fn the_second_guard_stops_two_yards_short_of_the_lead_guard() {
        let to = behind([10.0, 0.0, 0.0], [2.0, 0.0, 3.0], FOLLOW_DISTANCE);
        assert!((to[0] - 4.0).abs() < 1e-5 && to[1].abs() < 1e-5);
        assert_eq!(to[2], 3.0);
        assert_eq!(
            behind([2.0, 0.0, 0.0], [2.0, 0.0, 3.0], 2.0),
            [2.0, 0.0, 3.0]
        );
    }

    #[test]
    fn the_spire_door_lights_three_brazier_pairs_before_the_door() {
        let mut step = 0;
        let mut at = FIRST_STEP_MS;
        let mut used = Vec::new();
        while let Some((entries, next)) = door_step(step) {
            used.push((at, entries.to_vec()));
            let Some(delay) = next else { break };
            at += delay;
            step += 1;
        }
        assert_eq!(
            used,
            [
                (2000, vec![175528, 175529]),
                (5000, vec![175530, 175531]),
                (8000, vec![175532, 175533]),
                (11000, vec![164725]),
            ]
        );
        assert_eq!(door_step(DOOR_STEP + 1), None);
    }
}
