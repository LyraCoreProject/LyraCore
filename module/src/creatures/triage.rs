//! Triage, vMaNGOS world/npcs_special.cpp (npc_doctor, npc_injured_patient).
use super::{
    eventai::mobility::{self, game_creature_ai_summon_origin, SummonDespawn},
    leg::ScriptedMove,
    presentation::apply_relay_stand_state,
    SummonLocation, TickScope,
};
use crate::{
    combat::reach::bounding_radius, encounter::dungeons::dialogue, game_world_entity,
    helpers::in_same_partition, quest, time, world, WorldEntity,
};
use lyracore_shared::constants::{
    unit_dynamic_flags,
    unit_flags::{IN_COMBAT, NOT_SELECTABLE, PVP},
};
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

const INTERVAL: u64 = 10_000;
const THANKS: [u32; 3] = [8355, 8359, 8361];

struct Ward {
    beds: &'static [(f32, f32, f32, f32)],
    soldiers: [u32; 3],
    exit: (f32, f32, f32),
}

const HORDE: Ward = Ward {
    beds: &[
        (-1013.75, -3492.59, 62.62, 4.34),
        (-1017.72, -3490.92, 62.62, 4.34),
        (-1015.77, -3497.15, 62.82, 4.34),
        (-1019.51, -3495.49, 62.82, 4.34),
        (-1017.25, -3500.85, 62.98, 4.34),
        (-1020.95, -3499.21, 62.98, 4.34),
    ],
    soldiers: [12923, 12924, 12925],
    exit: (-1016.44, -3508.48, 62.96),
};

const ALLIANCE: Ward = Ward {
    beds: &[
        (-3757.38, -4533.05, 14.16, 3.62),
        (-3754.36, -4539.13, 14.16, 5.13),
        (-3749.54, -4540.25, 14.28, 3.34),
        (-3742.10, -4536.85, 14.28, 3.64),
        (-3755.89, -4529.07, 14.05, 0.57),
        (-3749.51, -4527.08, 14.07, 5.26),
        (-3746.37, -4525.35, 14.16, 5.22),
    ],
    soldiers: [12938, 12936, 12937],
    exit: (-3742.96, -4531.52, 11.91),
};

fn ward(doctor: &WorldEntity) -> Option<&'static Ward> {
    match (doctor.entry, doctor.map_id) {
        (12920, 0) => Some(&HORDE),
        (12939, 1) => Some(&ALLIANCE),
        _ => None,
    }
}

#[table(
    accessor = game_triage,
    name = "volatile_game_triage",
    index(accessor = by_last_tick, btree(columns = [last_ms])),
)]
pub struct Triage {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub player: u64,
    pub last_ms: u64,
    pub summon_ms: u64,
    pub summoned: u8,
    pub saved: u8,
    pub deaths: u8,
    pub patients: Vec<u64>,
}
crate::outside_table_catalog!(game_triage);

impl Triage {
    fn begin(doctor: &WorldEntity, player: u64, now: u64, patients: Vec<u64>) -> Self {
        Self {
            creature_guid: doctor.guid,
            instance_id: doctor.instance_id,
            player,
            last_ms: now,
            summon_ms: now + INTERVAL,
            summoned: 0,
            saved: 0,
            deaths: 0,
            patients,
        }
    }

    fn summon_due(&mut self, now: u64) -> bool {
        if now <= self.summon_ms {
            return false;
        }
        self.summon_ms = now + INTERVAL;
        true
    }

    fn save(&mut self, patient: u64, player: u64) -> bool {
        let Some(index) = self.patients.iter().position(|&guid| guid == patient) else {
            return false;
        };
        self.patients.swap_remove(index);
        if player != self.player {
            return false;
        }
        self.saved += 1;
        self.saved >= 15
    }

    fn outcome(&self, nearby: bool) -> Option<bool> {
        // The summon cap is checked before distance on the next doctor update.
        if self.summoned >= 21 {
            Some(true)
        } else if !nearby || self.deaths > 5 {
            Some(false)
        } else {
            None
        }
    }
}

pub(crate) fn accept(ctx: &ReducerContext, guid: u64, player: u64, quest: u32) {
    if !matches!(quest, 6622 | 6624) {
        return;
    }
    let Some(doctor) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| !u.dead && ward(u).is_some())
    else {
        return;
    };
    let rows = ctx.db.game_triage();
    let now = time::now_ms(ctx);
    // BeginEvent replaces the owner and counters, retaining patients already in bed.
    if let Some(previous) = rows.creature_guid().find(guid) {
        rows.creature_guid()
            .update(Triage::begin(&doctor, player, now, previous.patients));
    } else {
        rows.insert(Triage::begin(&doctor, player, now, Vec::new()));
    }
}

fn doctor_of(ctx: &ReducerContext, patient: u64) -> Option<u64> {
    ctx.db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(patient)
        .map(|o| o.summoner_guid)
}

fn clear(ctx: &ReducerContext, row: Triage) {
    ctx.db
        .game_triage()
        .creature_guid()
        .delete(row.creature_guid);
    for guid in row.patients {
        if doctor_of(ctx, guid) == Some(row.creature_guid) {
            let _ = mobility::force_despawn(ctx, guid, 1);
        }
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    if let Some(row) = ctx.db.game_triage().creature_guid().find(guid) {
        clear(ctx, row);
    }
}

fn incomplete(ctx: &ReducerContext, player: u64) -> Option<u32> {
    [6624, 6622]
        .into_iter()
        .find(|&id| quest::quest_is_incomplete(ctx, player, id))
}

fn finish(ctx: &ReducerContext, row: Triage, doctor: &WorldEntity, success: bool) {
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.player)
        .is_some_and(|u| u.is_player() && in_same_partition(&u, doctor.map_id, row.instance_id))
    {
        if let Some(id) = incomplete(ctx, row.player) {
            if success {
                quest::group_event_happened(ctx, row.player, doctor, id);
            } else {
                quest::fail_incomplete(ctx, row.player, id);
            }
        }
    }
    clear(ctx, row);
}

pub(super) fn spell_hit(ctx: &ReducerContext, target: &WorldEntity, caster: u64, spell: u32) {
    if spell != 20804 || target.dead || target.unit_flags & NOT_SELECTABLE != 0 {
        return;
    }
    let Some(ward) = [&HORDE, &ALLIANCE]
        .into_iter()
        .find(|w| w.soldiers.contains(&target.entry))
    else {
        return;
    };
    if !ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster)
        .is_some_and(|u| u.is_player() && in_same_partition(&u, target.map_id, target.instance_id))
    {
        return;
    }
    let rows = ctx.db.game_triage();
    let Some(mut row) = doctor_of(ctx, target.guid)
        .and_then(|guid| rows.creature_guid().find(guid))
        .filter(|r| r.instance_id == target.instance_id && r.patients.contains(&target.guid))
    else {
        return;
    };
    // Even a player without the quest stops bleeding, but only a quest holder
    // tells the doctor to release the bed, and only the owner earns a save.
    if incomplete(ctx, caster).is_some() {
        if row.save(target.guid, caster) {
            if let Some(doctor) = ctx.db.game_world_entity().guid().find(row.creature_guid) {
                finish(ctx, row, &doctor, true);
            } else {
                clear(ctx, row);
            }
        } else {
            rows.creature_guid().update(row);
        }
    }
    let Some(mut unit) = ctx.db.game_world_entity().guid().find(target.guid) else {
        return;
    };
    unit.unit_flags = (unit.unit_flags | NOT_SELECTABLE) & !IN_COMBAT;
    unit.combat_until_ms = 0;
    unit.update(ctx);
    let _ = apply_relay_stand_state(ctx, target.guid, 0);
    dialogue::say_by_guid(
        ctx,
        target.guid,
        THANKS[ctx.rng().gen_range(0..THANKS.len())],
    );
    let movement = ScriptedMove {
        to: ward.exit,
        run: true,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(0),
    };
    if let Err(error) = movement.start(ctx, target.guid) {
        spacetimedb::log::warn!("Triage patient {} could not leave: {error}", target.guid);
    }
    let _ = mobility::force_despawn(ctx, target.guid, 5000);
}

fn initial_health(max: u32, severity: usize) -> u32 {
    (u64::from(max) * (3 - severity as u64) / 4) as u32
}

fn free_beds(ward: &Ward, occupied: &[world::Position]) -> Vec<(f32, f32, f32, f32)> {
    ward.beds
        .iter()
        .copied()
        .filter(|&(x, y, z, orientation)| {
            let bed = world::Position {
                x,
                y,
                z,
                orientation,
            };
            occupied.iter().all(|p| p.dist_sq(&bed) >= 1.0)
        })
        .collect()
}

fn summon(
    ctx: &ReducerContext,
    doctor: &WorldEntity,
    ward: &Ward,
    row: &mut Triage,
    occupied: &[world::Position],
) {
    let free = free_beds(ward, occupied);
    if free.is_empty() {
        return;
    }
    let (x, y, z, orientation) = free[ctx.rng().gen_range(0..free.len())];
    let severity = ctx.rng().gen_range(0..ward.soldiers.len());
    let entry = ward.soldiers[severity];
    let location = SummonLocation {
        x,
        y,
        z,
        orientation,
        // The script holds IN_COMBAT without a threat link. Start the five
        // seconds out of combat explicitly on bandaging, not on creation.
        lifetime_ms: 0,
        despawn: SummonDespawn::AtDeath,
    };
    let guid = match super::place_temporary_summon(ctx, doctor, entry, location) {
        Ok(guid) => guid,
        Err(error) => {
            spacetimedb::log::warn!("Triage could not summon {entry}: {error}");
            return;
        }
    };
    let Some(mut patient) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    patient.unit_flags = (patient.unit_flags | IN_COMBAT | PVP) & !NOT_SELECTABLE;
    // Combat exit otherwise clears the flag on the next sensing pass.
    patient.combat_until_ms = u64::MAX;
    patient.health = initial_health(patient.max_health, severity);
    patient.update(ctx);
    let _ = apply_relay_stand_state(ctx, guid, 7);
    row.summoned += 1;
    row.patients.push(guid);
}

// UpdateAI tests the death threshold again after subtracting the tick's loss.
fn bleed(health: u32, diff: u64) -> u32 {
    let loss = (0.05 * diff as f32) as u32;
    let remaining = health.saturating_sub(loss);
    if remaining <= loss.saturating_add(1) {
        0
    } else {
        remaining
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_triage();
    let due: Vec<_> = rows
        .by_last_tick()
        .filter(..now)
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    for mut row in due {
        let Some(doctor) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.creature_guid)
            .filter(|u| !u.dead && u.instance_id == row.instance_id)
        else {
            clear(ctx, row);
            continue;
        };
        let Some(ward) = ward(&doctor) else {
            clear(ctx, row);
            continue;
        };
        let nearby = ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.player)
            .is_some_and(|player| {
                player.is_player()
                    && in_same_partition(&player, doctor.map_id, row.instance_id)
                    && world::distance_sq(ctx, &player, &doctor)
                        < (100.0 + bounding_radius(ctx, &doctor) + bounding_radius(ctx, &player))
                            .powi(2)
            });
        if let Some(success) = row.outcome(nearby) {
            finish(ctx, row, &doctor, success);
            continue;
        }
        let diff = now - row.last_ms;
        row.last_ms = now;
        let spawning = row.summon_due(now);
        let mut occupied = Vec::new();
        row.patients.retain(|&guid| {
            let Some(mut patient) = ctx.db.game_world_entity().guid().find(guid).filter(|u| {
                !u.dead
                    && ward.soldiers.contains(&u.entry)
                    && in_same_partition(u, doctor.map_id, row.instance_id)
                    && doctor_of(ctx, guid) == Some(doctor.guid)
            }) else {
                return false;
            };
            if patient.unit_flags & NOT_SELECTABLE == 0 && row.deaths < 6 {
                let health = bleed(patient.health, diff);
                if health == 0 {
                    patient.unit_flags = (patient.unit_flags | NOT_SELECTABLE) & !IN_COMBAT;
                    patient.combat_until_ms = 0;
                    patient.dynamic_flags |= unit_dynamic_flags::DEAD;
                    patient.dead = true;
                    patient.health = 0;
                    patient.update(ctx);
                    let _ = mobility::force_despawn(ctx, guid, 1);
                    row.deaths += 1;
                    return false;
                }
                if health != patient.health {
                    patient.health = health;
                    patient = patient.update(ctx);
                }
            }
            if spawning {
                occupied.push(world::position(ctx, &patient));
            }
            true
        });
        if row.deaths >= 6 {
            finish(ctx, row, &doctor, false);
            continue;
        }
        if spawning {
            summon(ctx, &doctor, ward, &mut row, &occupied);
        }
        rows.creature_guid().update(row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event() -> Triage {
        Triage::begin(&WorldEntity::blank(1, 0, 0, [0.; 4]), 2, 100, vec![])
    }

    #[test]
    fn both_doctors_use_their_own_beds_and_severity_order() {
        for (map, entry, beds, soldiers) in [
            (0, 12920, 6, [12923, 12924, 12925]),
            (1, 12939, 7, [12938, 12936, 12937]),
        ] {
            let mut doctor = WorldEntity::blank(1, map, 0, [0.; 4]);
            doctor.entry = entry;
            let ward = ward(&doctor).unwrap();
            assert_eq!(ward.soldiers, soldiers);
            let mut occupied: Vec<_> = ward
                .beds
                .iter()
                .map(|&(x, y, z, orientation)| world::Position {
                    x,
                    y,
                    z,
                    orientation,
                })
                .collect();
            assert_eq!(free_beds(ward, &[]).len(), beds);
            assert!(free_beds(ward, &occupied).is_empty());
            occupied[0].z += 0.99;
            assert!(free_beds(ward, &occupied).is_empty());
            occupied[0].z = ward.beds[0].2 + 1.;
            assert_eq!(free_beds(ward, &occupied), [ward.beds[0]]);
        }
    }

    #[test]
    fn bleeding_truncates_per_tick_and_checks_the_remaining_health_again() {
        assert_eq!([0, 1, 2].map(|s| initial_health(103, s)), [77, 51, 25]);
        assert_eq!(bleed(20, 19), 20);
        assert_eq!(bleed(20, 20), 19);
        assert_eq!(bleed(102, 1000), 52);
        assert_eq!(bleed(101, 1000), 0);
        assert_eq!(bleed(1, 1000), 0);
    }

    #[test]
    fn only_the_owner_gets_credit_and_the_fifteenth_save_ends_the_event() {
        let mut row = event();
        row.patients.push(99);
        assert!(!row.save(99, 3));
        assert!(!row.save(99, 2));
        assert_eq!(row.saved, 0);
        for guid in 10..25 {
            row.patients.push(guid);
            assert_eq!(row.save(guid, 2), guid == 24);
        }
        assert_eq!(row.saved, 15);
        assert!(row.patients.is_empty());
    }

    #[test]
    fn strict_summon_deadline_and_doctor_end_conditions() {
        let mut row = event();
        assert!(!row.summon_due(10_100));
        assert!(row.summon_due(10_101));
        assert!(!row.summon_due(20_101));
        assert!(row.summon_due(50_000));
        assert!(!row.summon_due(50_001));
        row.deaths = 5;
        row.summoned = 20;
        assert_eq!(row.outcome(true), None);
        assert_eq!(row.outcome(false), Some(false));
        row.deaths = 6;
        assert_eq!(row.outcome(true), Some(false));
        row.deaths = 5;
        row.summoned = 21;
        assert_eq!(row.outcome(false), Some(true));
    }
}
