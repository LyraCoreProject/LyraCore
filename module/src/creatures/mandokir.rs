//! Zul'Gurub, vmangos boss_mandokir.cpp. One pending kill per boss, one trip per spirit.
use super::{
    ahnqiraj::{cast, direct},
    eventai::{
        self,
        mobility::{self, game_creature_ai_summon_origin, SummonDespawn},
    },
    leg::ScriptedMove,
    place_temporary_summon,
    tick::CreaturePathPoint,
    SummonLocation, TickScope,
};
use crate::{
    combat::{self, reach::bounding_radius},
    encounter::{self, dungeons::dialogue, EncounterBinding::ZulGurubOhgan, EncounterSignal},
    game_melee_attack, game_resurrect_request, game_world_entity,
    spell::{self, CreatureSpellStartMode::Triggered},
    time, world, WorldEntity,
};
use lyracore_shared::constants::player_flags;
use spacetimedb::{log, rand::Rng, table, ReducerContext, Table};

const MAP: u32 = 309;
const BOSS: u32 = 11382;
const OHGAN: u32 = 14988;
const SPIRIT: u32 = 15117;
const JINDO: u32 = 11380;
const LEVEL_UP: u32 = 24312;
const ENRAGE: u32 = 24318;
const MOUNT: u32 = 23243;
const REVIVE: u32 = 24341;
const SPIRITS: [(f32, f32, f32, f32); 19] = [
    (-12150.9, -1956.24, 133.407, 2.57835),
    (-12157.1, -1972.78, 133.947, 2.64903),
    (-12172.3, -1982.63, 134.061, 1.48664),
    (-12194.0, -1979.54, 132.194, 1.45916),
    (-12211.3, -1978.49, 133.580, 1.35705),
    (-12228.4, -1977.10, 132.728, 1.25495),
    (-12250.0, -1964.78, 135.066, 0.92901),
    (-12264.0, -1953.08, 134.072, 0.62663),
    (-12289.0, -1924.00, 132.620, 5.37829),
    (-12267.3, -1902.26, 131.328, 5.32724),
    (-12255.3, -1893.53, 134.026, 5.06413),
    (-12229.9, -1891.39, 134.704, 4.40047),
    (-12215.9, -1889.09, 137.273, 4.70285),
    (-12200.5, -1890.69, 135.777, 4.84422),
    (-12186.0, -1890.12, 134.261, 4.36513),
    (-12246.3, -1890.09, 135.475, 4.73427),
    (-12170.7, -1894.85, 133.852, 3.51690),
    (-12279.0, -1931.92, 136.130, 0.04151),
    (-12266.1, -1940.72, 132.606, 0.70910),
];

#[table(
    accessor = game_mandokir,
    name = "volatile_game_mandokir",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct Mandokir {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub victim: u64,
    pub ohgan: Option<u64>,
    pub spirits: Vec<u64>,
    #[default(false)]
    pub enrage_pending: bool,
}

#[table(
    accessor = game_chained_spirit,
    name = "volatile_game_chained_spirit",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct ChainedSpirit {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub victim: u64,
    pub due_ms: u64,
}
crate::outside_table_catalog!(game_mandokir);
crate::outside_table_catalog!(game_chained_spirit);

fn summon(ctx: &ReducerContext, boss: &WorldEntity, entry: u32, at: SummonLocation) -> Option<u64> {
    place_temporary_summon(ctx, boss, entry, at)
        .map_err(|err| log::warn!("Mandokir summon {entry}: {err}"))
        .ok()
}

pub(super) fn aggro(ctx: &ReducerContext, boss: &WorldEntity, target: u64) {
    if boss.entry != BOSS || boss.map_id != MAP || boss.instance_id == 0 || boss.dead {
        return;
    }
    let rows = ctx.db.game_mandokir();
    if rows.creature_guid().find(boss.guid).is_some() {
        return;
    }
    spell::strip_spell_auras(ctx, boss.guid, &[MOUNT]);
    let spirits = SPIRITS
        .into_iter()
        .filter_map(|(x, y, z, orientation)| {
            let guid = summon(
                ctx,
                boss,
                SPIRIT,
                SummonLocation {
                    x,
                    y,
                    z,
                    orientation,
                    lifetime_ms: 0,
                    despawn: SummonDespawn::AtDeath,
                },
            )?;
            mobility::change_state(ctx, guid, |state| {
                state.react_state = 0;
                state.set_encounter_melee(false);
            });
            Some(guid)
        })
        .collect();
    let at = world::position(ctx, boss);
    let ohgan = summon(
        ctx,
        boss,
        OHGAN,
        SummonLocation {
            x: at.x,
            y: at.y,
            z: at.z,
            orientation: at.orientation,
            lifetime_ms: 35000,
            despawn: SummonDespawn::TimedOutOfCombat,
        },
    );
    rows.insert(Mandokir {
        creature_guid: boss.guid,
        instance_id: boss.instance_id,
        due_ms: u64::MAX,
        victim: 0,
        ohgan,
        spirits,
        enrage_pending: false,
    });
    dialogue::say_by_guid(ctx, boss.guid, 10446);
    eventai::start_zone_combat(ctx, boss.guid);
    if let Some(guid) = ohgan {
        combat::arm_creature_engagement(ctx, guid, target, true);
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_chained_spirit().creature_guid().delete(guid);
    let rows = ctx.db.game_mandokir();
    if let Some(row) = rows.creature_guid().find(guid) {
        rows.creature_guid().delete(guid);
        for summon in row.spirits.into_iter().chain(row.ohgan) {
            let _ = mobility::force_despawn(ctx, summon, 0);
        }
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if matches!(death.entry, BOSS | SPIRIT) {
        forget(ctx, death.creature_guid);
    } else if death.entry == OHGAN && death.instance_id != 0 {
        let rows = ctx.db.game_mandokir();
        let Some(mut row) = ctx
            .db
            .game_world_entity()
            .by_entry()
            .filter(BOSS)
            .filter(|u| u.map_id == MAP && u.instance_id == death.instance_id && !u.dead)
            .filter_map(|u| rows.creature_guid().find(u.guid))
            .find(|r| r.ohgan == Some(death.creature_guid))
        else {
            return;
        };
        row.enrage_pending = true;
        row.due_ms = time::now_ms(ctx);
        rows.creature_guid().update(row);
        let _ = encounter::notify_from_eventai(
            ctx,
            death.creature_guid,
            ZulGurubOhgan,
            EncounterSignal::Complete,
        );
    }
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry != BOSS || unit.map_id != MAP || unit.instance_id == 0 || unit.dead {
        return;
    }
    forget(ctx, unit.guid);
    let _ = encounter::notify_from_eventai(ctx, unit.guid, ZulGurubOhgan, EncounterSignal::Reset);
    spell::strip_spell_auras(ctx, unit.guid, &[LEVEL_UP, ENRAGE]);
    if let Some(mut boss) = ctx.db.game_world_entity().guid().find(unit.guid) {
        boss.level = 63;
        let boss = boss.update(ctx);
        let _ = direct(ctx, &boss, MOUNT, unit.guid);
    }
}

fn distance(ctx: &ReducerContext, a: &WorldEntity, b: &WorldEntity) -> f32 {
    (world::distance_sq(ctx, a, b).sqrt() - bounding_radius(ctx, a) - bounding_radius(ctx, b))
        .max(0.)
}

fn nearest<T>(
    units: impl Iterator<Item = T>,
    mut distance: impl FnMut(&T) -> f32,
    range: f32,
) -> Option<T> {
    units
        .map(|u| (distance(&u), u))
        .filter(|(d, _)| *d < range)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, u)| u)
}

impl Mandokir {
    fn take_victim(&mut self) -> Option<u64> {
        if !self.enrage_pending {
            self.due_ms = u64::MAX;
        }
        let victim = std::mem::take(&mut self.victim);
        (victim != 0).then_some(victim)
    }

    fn killed(&mut self, boss: &mut WorldEntity, victim: u64, now: u64) {
        boss.level += 1;
        self.victim = victim;
        self.due_ms = now;
    }
}

fn credited_boss<I: Iterator<Item = WorldEntity>>(
    killer: WorldEntity,
    victim: &WorldEntity,
    bosses: impl FnOnce() -> I,
    distance: impl FnMut(&WorldEntity) -> f32,
) -> Option<WorldEntity> {
    match killer.entry {
        BOSS => Some(killer),
        OHGAN if killer.in_combat() => nearest(
            bosses().filter(|u| !u.dead && u.map_id == MAP && u.instance_id == victim.instance_id),
            distance,
            100.,
        ),
        _ => None,
    }
}

// Read Ohgan's combat flag before disengage removes the dying player's threat links.
pub(crate) fn slay(ctx: &ReducerContext, killer_guid: u64, victim: &WorldEntity) {
    if victim.map_id != MAP || victim.instance_id == 0 || !victim.is_player() {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let Some(killer) = entities
        .guid()
        .find(killer_guid)
        .filter(|u| u.map_id == MAP && u.instance_id == victim.instance_id && !u.dead)
    else {
        return;
    };
    let boss = credited_boss(
        killer,
        victim,
        || entities.by_entry().filter(BOSS),
        |u| distance(ctx, u, victim),
    );
    let Some(boss) = boss else {
        return;
    };
    let rows = ctx.db.game_mandokir();
    let Some(mut row) = rows.creature_guid().find(boss.guid) else {
        return;
    };
    cast(ctx, &boss, LEVEL_UP, boss.guid, Triggered);
    let Some(mut current) = entities.guid().find(boss.guid) else {
        return;
    };
    row.killed(&mut current, victim.guid, time::now_ms(ctx));
    current.update(ctx);
    rows.creature_guid().update(row);
    dialogue::say_by_guid(ctx, boss.guid, 10505);
    if ctx.rng().gen_range(0..3) == 0 {
        match entities
            .by_entry()
            .filter(JINDO)
            .find(|u| u.map_id == MAP && u.instance_id == boss.instance_id)
        {
            Some(jindo) if jindo.dead => {}
            Some(jindo) => dialogue::say(ctx, jindo, 10601),
            None => dialogue::say_by_guid(ctx, boss.guid, 10601),
        }
    }
}

fn eligible(unit: &WorldEntity, instance: u64, pending: bool) -> bool {
    unit.is_player()
        && unit.map_id == MAP
        && unit.instance_id == instance
        && unit.dead
        && unit.player_flags & player_flags::GHOST == 0
        && !pending
}

fn corpse(ctx: &ReducerContext, guid: u64, instance: u64) -> Option<WorldEntity> {
    let unit = ctx.db.game_world_entity().guid().find(guid)?;
    eligible(
        &unit,
        instance,
        ctx.db
            .game_resurrect_request()
            .target_guid()
            .find(guid)
            .is_some(),
    )
    .then_some(unit)
}

fn assign(ctx: &ReducerContext, row: &Mandokir, victim: u64) {
    let Some(player) = corpse(ctx, victim, row.instance_id) else {
        return;
    };
    let trips = ctx.db.game_chained_spirit();
    let ready = row.spirits.iter().filter_map(|&guid| {
        if trips.creature_guid().find(guid).is_some() {
            return None;
        }
        ctx.db.game_world_entity().guid().find(guid).filter(|u| {
            u.entry == SPIRIT && !u.dead && u.map_id == MAP && u.instance_id == row.instance_id
        })
    });
    let Some(spirit) = nearest(ready, |u| distance(ctx, u, &player), f32::INFINITY) else {
        return;
    };
    let guid = spirit.guid;
    let to = world::position(ctx, &player).point();
    let walk = ScriptedMove {
        to,
        run: false,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(1),
    };
    if let Err(err) = walk.start(ctx, guid) {
        log::warn!("Chained Spirit {guid}: {err}");
        return;
    }
    let origins = ctx.db.game_creature_ai_summon_origin();
    if let Some(mut origin) = origins.creature_guid().find(guid) {
        origin.home = Some(CreaturePathPoint {
            x: to.0,
            y: to.1,
            z: to.2,
        });
        origins.creature_guid().update(origin);
    }
    trips.insert(ChainedSpirit {
        creature_guid: guid,
        instance_id: row.instance_id,
        victim: player.guid,
        due_ms: u64::MAX,
    });
    dialogue::say_to(ctx, spirit, 10579, player.guid);
}

impl ChainedSpirit {
    fn arrive(&mut self, point: u32, now: u64) {
        if point == 1 && self.due_ms == u64::MAX {
            self.due_ms = now + 2500;
        }
    }
}

pub(super) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if unit.entry != SPIRIT || unit.dead {
        return;
    }
    let trips = ctx.db.game_chained_spirit();
    if let Some(mut trip) = trips.creature_guid().find(unit.guid) {
        trip.arrive(point, time::now_ms(ctx));
        trips.creature_guid().update(trip);
    }
}

/// Triggered spells normally skip dead targets. Only admit this spirit's assigned corpse.
pub(crate) fn revive_target(ctx: &ReducerContext, spell: u32, caster: u64, target: u64) -> bool {
    spell == REVIVE
        && ctx
            .db
            .game_chained_spirit()
            .creature_guid()
            .find(caster)
            .is_some_and(|trip| {
                trip.victim == target
                    && trip.due_ms <= time::now_ms(ctx)
                    && corpse(ctx, target, trip.instance_id).is_some()
            })
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let bosses = ctx.db.game_mandokir();
    let due: Vec<_> = bosses
        .by_due()
        .filter(..=now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect();
    for mut row in due {
        if ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(row.creature_guid)
            .is_none()
        {
            continue;
        }
        let guid = row.creature_guid;
        if row.enrage_pending {
            let Some(boss) = ctx.db.game_world_entity().guid().find(guid).filter(|u| {
                !u.dead && u.entry == BOSS && u.map_id == MAP && u.instance_id == row.instance_id
            }) else {
                continue;
            };
            let enraged = direct(ctx, &boss, ENRAGE, guid);
            // A cast can run callbacks. Never put back an old pull or overwrite a new kill.
            let Some(current) = bosses
                .creature_guid()
                .find(guid)
                .filter(|r| r.ohgan == row.ohgan && r.instance_id == row.instance_id)
            else {
                continue;
            };
            row = current;
            if enraged {
                row.enrage_pending = false;
                dialogue::say_by_guid(ctx, guid, 10545);
            }
        }
        let victim = row.take_victim();
        if victim.is_some() || !row.enrage_pending {
            let current = bosses.creature_guid().update(row);
            if let Some(victim) = victim {
                assign(ctx, &current, victim);
            }
        }
    }
    let trips = ctx.db.game_chained_spirit();
    let due: Vec<_> = trips
        .by_due()
        .filter(..=now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect();
    for trip in due {
        let guid = trip.creature_guid;
        let Some(spirit) = ctx.db.game_world_entity().guid().find(guid).filter(|u| {
            u.entry == SPIRIT && !u.dead && u.instance_id == trip.instance_id && u.map_id == MAP
        }) else {
            forget(ctx, guid);
            continue;
        };
        if corpse(ctx, trip.victim, trip.instance_id).is_some() {
            cast(ctx, &spirit, REVIVE, trip.victim, Triggered);
            // Revive is instant. A refused cast leaves the spirit due for its next update.
            if ctx
                .db
                .game_resurrect_request()
                .target_guid()
                .find(trip.victim)
                .is_none()
            {
                continue;
            }
        }
        let _ = mobility::force_despawn(ctx, guid, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::constants::{type_mask, unit_flags};

    fn unit(guid: u64, entry: u32) -> WorldEntity {
        let mut unit = WorldEntity::blank(guid, MAP, 4, [0.; 4]);
        unit.entry = entry;
        unit
    }

    #[test]
    fn every_kill_levels_the_boss_but_only_the_last_victim_waits() {
        let mut boss = unit(1, BOSS);
        boss.level = 63;
        let mut row = Mandokir {
            creature_guid: 1,
            instance_id: 4,
            due_ms: u64::MAX,
            victim: 0,
            ohgan: None,
            spirits: vec![],
            enrage_pending: true,
        };
        row.killed(&mut boss, 7, 100);
        row.killed(&mut boss, 8, 102);
        assert_eq!((boss.level, row.victim, row.due_ms), (65, 8, 102));
        assert_eq!(row.take_victim(), Some(8));
        assert_eq!(row.due_ms, 102); // A refused Enrage stays due without repeating the revive.
        row.enrage_pending = false;
        assert_eq!(row.take_victim(), None);
        assert_eq!(row.due_ms, u64::MAX);
    }

    #[test]
    fn only_fighting_ohgan_forwards_to_a_living_boss_within_a_hundred_yards_of_the_victim() {
        let victim = unit(7, 0);
        let bosses = || {
            let mut dead = unit(1, BOSS);
            dead.dead = true;
            let mut other = unit(2, BOSS);
            other.instance_id = 5;
            [dead, other, unit(3, BOSS)].into_iter()
        };
        let fighting = || {
            let mut ohgan = unit(4, OHGAN);
            ohgan.unit_flags |= unit_flags::IN_COMBAT;
            ohgan
        };
        assert!(credited_boss(unit(4, OHGAN), &victim, bosses, |_| 1.).is_none());
        assert!(credited_boss(fighting(), &victim, bosses, |_| 100.).is_none());
        assert_eq!(
            credited_boss(fighting(), &victim, bosses, |_| 99.9)
                .unwrap()
                .guid,
            3
        );
        assert_eq!(
            credited_boss(unit(9, BOSS), &victim, bosses, |_| 200.)
                .unwrap()
                .guid,
            9
        );
    }

    #[test]
    fn equal_distance_keeps_the_first_spirit_and_only_point_one_starts_the_delay() {
        let guid = nearest(
            [7, 8, 9].into_iter(),
            |g| if *g == 7 { 6. } else { 3. },
            f32::INFINITY,
        )
        .unwrap();
        assert_eq!(guid, 8);
        let mut trip = ChainedSpirit {
            creature_guid: guid,
            instance_id: 4,
            victim: 11,
            due_ms: u64::MAX,
        };
        trip.arrive(0, 1200);
        assert_eq!(trip.due_ms, u64::MAX);
        trip.arrive(1, 7800);
        trip.arrive(1, 8100);
        assert_eq!(trip.due_ms, 10300);
    }

    #[test]
    fn an_offer_release_revival_or_transfer_during_the_walk_prevents_revive() {
        let mut player = unit(7, 0);
        player.type_mask = type_mask::PLAYER_BIT;
        player.dead = true;
        assert!(eligible(&player, 4, false));
        assert!(!eligible(&player, 4, true));
        assert!(!eligible(&player, 5, false));
        player.player_flags |= player_flags::GHOST;
        assert!(!eligible(&player, 4, false));
        player.player_flags = 0;
        player.dead = false;
        assert!(!eligible(&player, 4, false));
    }
}
