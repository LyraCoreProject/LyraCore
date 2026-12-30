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
    if let Some(source) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(plugger.creature_guid)
    {
        if let Err(error) = notify(
            ctx,
            &source,
            EncounterBinding::BlackrockDepthsBarPatrons,
            EncounterSignal::Fail,
        ) {
            spacetimedb::log::warn!("Plugger's death: {error}");
        }
    }
    activate(ctx, instance);
}

use crate::creatures::{
    eventai::{
        self, mobility::SummonDespawn, movement, FollowInstruction, HomePose, HomePosition,
        MovementOperation, RelayFlagOperation, RelayForcedMovement, RelayMovement,
    },
    place_temporary_summon,
    presentation::apply_relay_npc_flags,
    rest::play_emote,
    SummonLocation,
};
use crate::encounter::{dungeons::dialogue::say_by_guid as say, get_encounter_data, script};
const ROCKNOT: u32 = 9503;
const NAGMARA: u32 = 9500;
const PHALANX: u32 = 9502;
const ALE: u32 = BRD | 2;
const LOVE: u32 = BRD | 32;
const PATROL: u32 = BRD | 31;
const GUARD: u32 = BRD | 13;

pub(crate) const PATRONS: [u32; 3] = [9547, 9545, 9554];
const BACK_DOOR: u32 = 170571;

pub(crate) fn rewarded(ctx: &ReducerContext, player: u64) -> bool {
    crate::quest::character_quest_row(ctx, player, 4201).is_some_and(|q| q.rewarded)
}

pub(crate) fn greeting(ctx: &ReducerContext, player: u64) -> u32 {
    if rewarded(ctx, player) {
        2729
    } else {
        2727
    }
}

fn face(ctx: &ReducerContext, mut unit: WorldEntity, other: &WorldEntity) {
    let a = crate::world::position(ctx, &unit);
    let b = crate::world::position(ctx, other);
    crate::creatures::leg::face(ctx, &mut unit, (b.y - a.y).atan2(b.x - a.x));
    unit.update(ctx);
}

fn cast(ctx: &ReducerContext, unit: &WorldEntity, id: u32) -> bool {
    crate::spell::cast_triggered(ctx, unit.guid, id, unit.level as u8, unit.guid).is_ok()
}

fn beer(state: u8, count: u32) -> Option<(u8, u32)> {
    if matches!(state, SPECIAL | ENCOUNTER_DONE) {
        return None;
    }
    Some((
        if count == 2 {
            SPECIAL
        } else {
            ENCOUNTER_IN_PROGRESS
        },
        count + 1,
    ))
}

pub(crate) fn reward(ctx: &ReducerContext, entry: u32, guid: u64, player: u64, quest: u32) -> bool {
    if !matches!((entry, quest), (ROCKNOT, 4295) | (NAGMARA, 4201)) {
        return false;
    }
    let Some(npc) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| u.entry == entry && u.map_id == MAP && u.instance_id != 0 && !u.dead)
    else {
        return false;
    };
    let i = npc.instance_id;
    if entry == ROCKNOT {
        if let Some((state, count)) = beer(
            get_encounter_state(ctx, i, ALE),
            get_encounter_data(ctx, i, ALE),
        ) {
            if let Some(p) = ctx.db.game_world_entity().guid().find(player) {
                face(ctx, npc, &p);
            }
            say(ctx, guid, 5172);
            upsert_state_row(ctx, i, ALE, state, count);
            later(ctx, i, 1500, DepthsStep::Beer(count));
        }
    } else if get_encounter_state(ctx, i, LOVE) == ENCOUNTER_NOT_STARTED {
        if let Some(rock) = living(ctx, i, ROCKNOT) {
            for (id, mask) in [(npc.guid, 3), (rock.guid, 2)] {
                let _ = apply_relay_npc_flags(ctx, id, mask, RelayFlagOperation::Remove);
                let _ = movement::apply_relay_idle(
                    ctx,
                    id,
                    RelayMovement::Stationary,
                    RelayForcedMovement::Inherit,
                );
            }
            upsert_state_row(ctx, i, LOVE, SPECIAL, 0);
            let p = crate::world::position(ctx, &rock);
            if let Some(mistress) = living(ctx, i, NAGMARA) {
                let ms = walk(ctx, mistress, (p.x + 2.0, p.y, p.z), false, None);
                later(ctx, i, ms, DepthsStep::Potion(1));
            }
        }
    }
    true
}

fn open_back_door(ctx: &ReducerContext, i: u64, alternative: bool) {
    for mut door in ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((BACK_DOOR, MAP, i))
        .filter(|d| d.state == 0)
    {
        door.state = if alternative { 2 } else { 1 };
        door.update(ctx);
    }
}

fn patrol_delay(plugger: u8) -> Option<u32> {
    matches!(plugger, ENCOUNTER_IN_PROGRESS | ENCOUNTER_DONE).then_some(10000)
}
const POST: (f32, f32, f32) = (868.122, -223.884, -43.695);

fn activate(ctx: &ReducerContext, i: u64) {
    if get_encounter_state(ctx, i, GUARD) == ENCOUNTER_DONE {
        return;
    }
    let Some(p) = living(ctx, i, PHALANX) else {
        return;
    };
    upsert_state_row(ctx, i, GUARD, ENCOUNTER_DONE, 0);
    if let Some(ms) = patrol_delay(get_encounter_state(ctx, i, TYPE_PLUGGER)) {
        upsert_state_row(
            ctx,
            i,
            TYPE_PLUGGER,
            ENCOUNTER_DONE,
            get_encounter_data(ctx, i, TYPE_PLUGGER),
        );
        later(ctx, i, ms, DepthsStep::Patrol);
    }
    say(ctx, p.guid, 5300);
    let home = HomePose {
        x: POST.0.to_bits(),
        y: POST.1.to_bits(),
        z: POST.2.to_bits(),
        facing: 2.06059_f32.to_bits(),
    };
    movement::apply(
        ctx,
        p.guid,
        eventai::current_definition_revision(ctx, p.guid),
        MovementOperation::SetHome(HomePosition::Provided(home)),
    );
    let _ = apply_relay_faction(ctx, p.guid, 14, false);
    if let Some(p) = living(ctx, i, PHALANX) {
        let ms = walk(ctx, p, (865.555, -219.056, -43.70), true, None);
        later(ctx, i, ms, DepthsStep::Guard);
    }
}

fn patrol(ctx: &ReducerContext, i: u64, p: WorldEntity) {
    if get_encounter_state(ctx, i, PATROL) == ENCOUNTER_DONE {
        return;
    }
    open_back_door(ctx, i, false);
    let offset = || {
        let a = ctx.rng().gen_range(0.0..std::f32::consts::TAU);
        let r = ctx.rng().gen_range(0.0..2.0);
        (r * a.cos(), r * a.sin())
    };
    for (slot, entry) in [8911, 8895, 8895].into_iter().enumerate() {
        let (dx, dy) = offset();
        if let Ok(id) = place_temporary_summon(
            ctx,
            &p,
            entry,
            SummonLocation {
                x: 872.7059 + dx,
                y: -232.5491 + dy,
                z: -43.7525,
                orientation: 2.069044,
                lifetime_ms: 0,
                despawn: SummonDespawn::WithCorpse,
            },
        ) {
            if slot != 0 {
                script::remember(ctx, i, 200 + slot as u32, id);
            }
            let (dx, dy) = offset();
            let _ = crate::creatures::leg::move_to_point(
                ctx,
                id,
                865.5645 + dx,
                -219.7471 + dy,
                -43.7033,
                true,
            );
        }
    }
    upsert_state_row(ctx, i, PATROL, ENCOUNTER_IN_PROGRESS, 0);
    later(ctx, i, 5000, DepthsStep::Yell(5389));
}

fn react(ctx: &ReducerContext, i: u64) {
    activate(ctx, i);
    upsert_state_row(ctx, i, ALE, ENCOUNTER_DONE, 3);
    if let Some(k) = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((170607u32, MAP, i))
        .next()
    {
        for entry in PATRONS {
            let mut patrons: Vec<_> = ctx
                .db
                .game_world_entity()
                .by_entry()
                .filter(entry)
                .filter(|u| u.map_id == MAP && u.instance_id == i && !u.dead)
                .collect();
            patrons.sort_unstable_by_key(|u| u.guid);
            for u in patrons {
                let p = crate::world::position(ctx, &u);
                if p.z > k.z - 1.0 && (p.x - k.x).hypot(p.y - k.y) < 18.0 {
                    say(
                        ctx,
                        u.guid,
                        match ctx.rng().gen_range(0..6) {
                            0 => 5264,
                            1 | 2 => 5265,
                            _ => 5263,
                        },
                    );
                }
            }
        }
    }
}

fn next_stop(point: u8, love: bool) -> Option<u8> {
    match point {
        0 if love => Some(9),
        8 | 33 => None,
        _ => Some(point + 1),
    }
}

fn potion(ctx: &ReducerContext, i: u64, phase: u8, r: WorldEntity) {
    let Some(n) = living(ctx, i, NAGMARA) else {
        return;
    };
    match phase {
        1 | 4 => {
            let id = n.guid;
            face(ctx, n, &r);
            if let Some(n) = living(ctx, i, NAGMARA) {
                face(ctx, r, &n);
            }
            if phase == 1 {
                say(ctx, id, 5000);
                later(ctx, i, 5000, DepthsStep::Potion(2));
            } else {
                upsert_state_row(ctx, i, LOVE, ENCOUNTER_DONE, 0);
                later(ctx, i, 4000, DepthsStep::Potion(5));
            }
        }
        2 => {
            say(ctx, n.guid, 5001);
            later(ctx, i, 4000, DepthsStep::Potion(3));
        }
        3 => {
            if cast(ctx, &n, 14928) {
                movement::follow(
                    ctx,
                    n.guid,
                    &r,
                    FollowInstruction {
                        offset_bits: 2.0_f32.to_bits(),
                        angle_bits: 0,
                        random_angle: false,
                    },
                );
                upsert_state_row(ctx, i, LOVE, ENCOUNTER_IN_PROGRESS, 0);
                later(ctx, i, 1, DepthsStep::Walk(0));
            } else {
                later(ctx, i, 500, DepthsStep::Potion(3));
            }
        }
        _ => {
            say(ctx, n.guid, 5002);
            say(ctx, r.guid, 5003);
            cast(ctx, &n, 15064);
            cast(ctx, &r, 15064);
            later(ctx, i, 12000, DepthsStep::Potion(5));
        }
    }
}

pub(super) fn advance(ctx: &ReducerContext, i: u64, step: DepthsStep) {
    use DepthsStep::*;
    match step {
        Guard | Patrol => {
            if let Some(p) = living(ctx, i, PHALANX) {
                if step == Guard {
                    walk(ctx, p, POST, true, Some(2.06059));
                } else {
                    patrol(ctx, i, p);
                }
            }
            return;
        }
        Yell(line) => {
            if let Some(officer) = (201..=202)
                .filter_map(|field| script::guid(ctx, i, field))
                .filter_map(|id| ctx.db.game_world_entity().guid().find(id))
                .find(|u| !u.dead && u.instance_id == i)
            {
                say(ctx, officer.guid, line);
                if line == 5389 {
                    upsert_state_row(ctx, i, PATROL, SPECIAL, 0);
                    later(ctx, i, 3000, Yell(5390));
                } else {
                    upsert_state_row(ctx, i, PATROL, ENCOUNTER_DONE, 0);
                }
            }
            return;
        }
        _ => {}
    }
    let Some(r) = living(ctx, i, ROCKNOT) else {
        return;
    };
    let love = get_encounter_state(ctx, i, LOVE) == ENCOUNTER_IN_PROGRESS;
    match step {
        Beer(count) if count == get_encounter_data(ctx, i, ALE) => {
            if count == 3 {
                say(ctx, r.guid, 5166);
                later(ctx, i, 1, Walk(0));
            } else {
                let _ = play_emote(ctx, r, 4, 0);
            }
        }
        Walk(point) => {
            let (x, y, z, _) = bar_route::ROUTE[point as usize];
            let ms = walk(ctx, r, (x, y, z), false, (point == 8).then_some(3.21141));
            later(ctx, i, ms, Arrived(point));
        }
        Arrived(point) => {
            match point {
                2 | 5 => say(ctx, r.guid, 5167),
                3 | 4 => say(ctx, r.guid, 5168),
                6 => {
                    cast(ctx, &r, 14872);
                    later(ctx, i, 2000, Keg);
                }
                16 => open_back_door(ctx, i, false),
                33 => {
                    if let Some(n) = living(ctx, i, NAGMARA) {
                        movement::stop_follow(ctx, n.guid);
                        walk(ctx, n, (878.1779, -222.0662, -49.96714), false, None);
                        later(ctx, i, 5000, Potion(4));
                    }
                }
                _ => {}
            }
            if let Some(next) = next_stop(point, love) {
                later(ctx, i, bar_route::ROUTE[point as usize].3, Walk(next));
            }
        }
        Keg => {
            set_door(ctx, i, 170607, true);
            later(ctx, i, 1000, Door);
            later(ctx, i, 5000, React);
        }
        Door => {
            open_back_door(ctx, i, true);
            say(ctx, r.guid, 5169);
            set_door(ctx, i, 171941, true);
        }
        React => react(ctx, i),
        Potion(phase) => potion(ctx, i, phase, r),
        _ => {}
    }
}

#[test]

fn rocknot_starts_only_on_the_third_ale() {
    let (mut s, mut n) = (ENCOUNTER_NOT_STARTED, 0);
    for expected in [ENCOUNTER_IN_PROGRESS, ENCOUNTER_IN_PROGRESS, SPECIAL] {
        (s, n) = beer(s, n).unwrap();
        assert_eq!(s, expected);
    }
    assert_eq!(beer(s, n), None);
    assert_eq!(next_stop(8, false), None);
    assert_eq!(bar_route::ROUTE[6].3, 15000);
}

#[test]

fn nagmara_skips_the_barrels_and_stops_under_the_stairs() {
    assert_eq!(next_stop(0, true), Some(9));
    assert_eq!(next_stop(0, false), Some(1));
    assert_eq!(bar_route::ROUTE[16].3, 2000);
    assert_eq!(next_stop(33, true), None);
}

#[test]

fn phalanx_calls_patrol_only_during_or_after_plugger() {
    assert_eq!(patrol_delay(SPECIAL), None);
    assert_eq!(patrol_delay(ENCOUNTER_IN_PROGRESS), Some(10000));
    assert_eq!(patrol_delay(ENCOUNTER_DONE), Some(10000));
}

#[test]

fn plugger_hostility_covers_all_three_patron_types() {
    assert_eq!(PATRONS, [9547, 9545, 9554]);
    assert!(!PATRONS.contains(&PHALANX));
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
