//! Temple of Ahn'Qiraj, vMaNGOS d9173eca boss_skeram.cpp and boss_cthun.cpp.
mod stomach;
use super::*;
use crate::creatures::{
    eventai::{
        self,
        mobility::{self, game_creature_ai_summon_origin},
        MovementOperation, MovementSwitch,
    },
    leg, place_temporary_summon, SummonLocation, TickScope,
};
use crate::group::{self, game_group_target_icon, GroupAudience};
use crate::spell::{self, tables::game_spell_target_position};
use crate::{combat as attacks, game_melee_attack, game_pending_cast, threat, time, world};
use lyracore_shared::group::{event_kind, TargetIcon};
use spacetimedb::{table, SpacetimeType};

use dialogue::{game_dungeon_speech, script};

const VEKNILASH: u32 = 15275;
const VEKLOR: u32 = 15276;
pub(super) const CTHUN_ENTRY: u32 = 15727;
const PROPHET: u32 = 15263;
const EYE: u32 = 15589;
const FREEZE: u32 = 16245;
const ROTATIONS: [u32; 2] = [26009, 26136];

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplePhase {
    Split(u32),
    Beam,
    Glare,
    Cooling,
    Emerge,
    Body(stomach::Body),
}

#[table(
    accessor = game_temple_fight,
    name = "volatile_game_temple_fight",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct TempleFight {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub phase: TemplePhase,
    pub images: Vec<u64>,
}
crate::outside_table_catalog!(game_temple_fight);

// instance_temple_of_ahnqiraj.cpp UpdateCThunWhisper. The mute list belongs
// to this run, including players who leave and come back during the cooldown.
#[derive(SpacetimeType, Clone)]
pub struct WhisperMute {
    pub player: u64,
    pub remaining_ms: u64,
}

#[table(
    accessor = game_cthun_whispers,
    name = "volatile_game_cthun_whispers",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct CthunWhispers {
    #[primary_key]
    pub instance_id: u64,
    pub creature_guid: u64,
    pub due_ms: u64,
    pub interval_ms: u64,
    pub muted: Vec<WhisperMute>,
}
crate::outside_table_catalog!(game_cthun_whispers);

pub(super) fn start_whispers(ctx: &ReducerContext, unit: &WorldEntity) {
    stomach::reset(ctx, unit);
    let rows = ctx.db.game_cthun_whispers();
    if let Some(mut timer) = rows.instance_id().find(unit.instance_id) {
        timer.creature_guid = unit.guid;
        rows.instance_id().update(timer);
    } else {
        rows.insert(CthunWhispers {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            due_ms: time::now_ms(ctx) + 90000,
            interval_ms: 90000,
            muted: Vec::new(),
        });
    }
}

impl CthunWhispers {
    fn advance(&mut self, now: u64, roll: u64) {
        for mute in &mut self.muted {
            mute.remaining_ms = mute.remaining_ms.saturating_sub(self.interval_ms);
        }
        // The source drops mutes with less than one maximum interval left.
        self.muted.retain(|mute| mute.remaining_ms >= 60000);
        self.interval_ms = 30000 + roll % 30001;
        self.due_ms = now + self.interval_ms;
    }
}

fn whispers(ctx: &ReducerContext, scope: &TickScope, now: u64) {
    let rows = ctx.db.game_cthun_whispers();
    let due: Vec<_> = rows
        .by_due()
        .filter(..=now)
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    let units = ctx.db.game_world_entity();
    for mut row in due {
        let Some(boss) = units.guid().find(row.creature_guid).filter(|u| {
            !u.dead && u.entry == CTHUN_ENTRY && u.map_id == AQ && u.instance_id == row.instance_id
        }) else {
            rows.instance_id().delete(row.instance_id);
            continue;
        };
        row.advance(now, ctx.random());
        if !boss.in_combat()
            && !units
                .by_entry()
                .filter(EYE)
                .any(|eye| eye.instance_id == row.instance_id && eye.in_combat())
        {
            let players: Vec<_> = units
                .by_cell()
                .filter((AQ, row.instance_id))
                .filter(|u| {
                    u.is_player() && !u.dead && !row.muted.iter().any(|m| m.player == u.guid)
                })
                .map(|u| u.guid)
                .collect();
            if !players.is_empty() {
                let player = players[ctx.random::<u32>() as usize % players.len()];
                let line = script(-1531033 - (ctx.random::<u32>() % 8) as i32);
                dialogue::say_to(ctx, boss, line, player);
                row.muted.push(WhisperMute {
                    player,
                    remaining_ms: 600000,
                });
            }
        }
        rows.instance_id().update(row);
    }
}

pub(super) fn eye_died(ctx: &ReducerContext, instance: u64) {
    stomach::begin(ctx, instance);
}

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) {
    let rows = ctx.db.game_temple_fight();
    if let Some(row) = rows.creature_guid().find(guid) {
        rows.creature_guid().delete(guid);
        if let TemplePhase::Body(body) = row.phase {
            stomach::clear(ctx, body, row.instance_id);
        }
        for image in row.images {
            if ctx
                .db
                .game_creature_ai_summon_origin()
                .creature_guid()
                .find(image)
                .is_some_and(|origin| origin.summoner_guid == guid)
            {
                let _ = mobility::force_despawn(ctx, image, 0);
            }
        }
    }
}

fn slay_line(roll: u32) -> Option<u32> {
    // KilledUnit rolls 0..=8, leaving six outcomes silent even for images.
    [11446, script(-1531004), script(-1531005)]
        .get(roll as usize)
        .copied()
}

pub(crate) fn skeram_slay(ctx: &ReducerContext, killer: WorldEntity) {
    if killer.map_id == AQ {
        if let Some(line) = slay_line(ctx.random::<u32>() % 9) {
            dialogue::say(ctx, killer, line);
        }
    }
}

pub(crate) fn twin_home(ctx: &ReducerContext, guid: u64) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let line = match (unit.map_id, unit.entry) {
        (AQ, VEKLOR) => -1531025,
        (AQ, VEKNILASH) => -1531032,
        _ => return,
    };
    dialogue::say(ctx, unit, script(line));
}

fn pull_line(entry: u32, roll: u32) -> u32 {
    match entry {
        PROPHET => [11445, script(-1531001), script(-1531002)][(roll % 3) as usize],
        VEKLOR => [script(-1531019), 11453][(roll % 2) as usize],
        VEKNILASH => script(-1531026 - (roll % 4) as i32),
        _ => unreachable!(),
    }
}

pub(super) fn combat(ctx: &ReducerContext, unit: &WorldEntity, engaged: bool) {
    if unit.instance_id == 0 {
        return;
    }
    if matches!(unit.entry, VEKNILASH | VEKLOR) {
        if engaged && !unit.dead {
            let line = pull_line(unit.entry, ctx.random());
            if unit.entry == VEKLOR {
                dialogue::after(ctx, unit, line, 3);
            } else {
                dialogue::say_by_guid(ctx, unit.guid, line);
            }
        } else if unit.entry == VEKLOR {
            ctx.db
                .game_dungeon_speech()
                .creature_guid()
                .delete(unit.guid);
        }
        return;
    }
    if unit.entry == CTHUN_ENTRY && !engaged && !unit.dead {
        forget(ctx, unit.guid);
        stomach::reset(ctx, unit);
    }
    if !matches!(unit.entry, PROPHET | EYE) {
        return;
    }
    let guid = unit.guid;
    let rows = ctx.db.game_temple_fight();
    if !engaged {
        forget(ctx, guid);
        if unit.entry == PROPHET
            && ctx
                .db
                .game_creature_ai_summon_origin()
                .creature_guid()
                .find(guid)
                .is_some()
        {
            let _ = mobility::force_despawn(ctx, guid, 0);
        }
        if unit.entry == EYE && !unit.dead {
            mobility::change_state(ctx, guid, |s| s.react_state = 2);
            spell::interrupt_cast(ctx, guid);
            spell::strip_spell_auras(ctx, guid, &[FREEZE, 26009, 26136]);
            if let Some(mut eye) = ctx.db.game_world_entity().guid().find(guid) {
                leg::face(ctx, &mut eye, 3.44);
                eye.update(ctx);
            }
        }
        return;
    }
    if unit.dead || rows.creature_guid().find(guid).is_some() {
        return;
    }
    let (phase, delay) = if unit.entry == EYE {
        mobility::change_state(ctx, guid, |s| s.set_encounter_melee(false));
        eventai::movement::apply(
            ctx,
            guid,
            eventai::current_definition_revision(ctx, guid),
            MovementOperation::SetCombatMovement(MovementSwitch { enabled: false }),
        );
        (TemplePhase::Beam, 45000)
    } else {
        // The images share Skeram's entry but never have an authored spawn.
        if ctx
            .db
            .game_creature_spawn()
            .guid()
            .find(guid)
            .is_none_or(|s| s.source_guid == 0)
        {
            return;
        }
        dialogue::say_by_guid(ctx, guid, pull_line(PROPHET, ctx.random()));
        (TemplePhase::Split(75), 0)
    };
    rows.insert(TempleFight {
        creature_guid: guid,
        instance_id: unit.instance_id,
        due_ms: time::now_ms(ctx) + delay,
        phase,
        images: Vec::new(),
    });
}

fn split_percent(health: u32, max: u32, threshold: u32) -> Option<f32> {
    if health == 0 || max == 0 || u64::from(health) * 100 >= u64::from(max) * u64::from(threshold) {
        return None;
    }
    // JustSummoned uses actual health, even if one hit crossed multiple thresholds.
    Some(health as f32 * 100.0 / max as f32)
}

fn image_health(pct: f32, image_max: u32) -> (u32, u32) {
    let scale = if pct < 25.0 {
        0.5
    } else if pct < 50.0 {
        0.2
    } else {
        0.1
    };
    let cap = ((image_max as f32 * scale) as u32).max(1);
    (((cap as f32 * pct / 100.0) as u32).max(1), cap)
}

fn platforms(roll: usize) -> [u32; 3] {
    let mut points = [4801, 8195, 20449];
    points.swap(0, roll % 3);
    points.swap(1, 1 + roll / 3 % 2);
    points
}

fn clear_tracking(ctx: &ReducerContext, boss: u64) {
    let icons = ctx.db.game_group_target_icon();
    for mark in icons.by_target().filter(boss).collect::<Vec<_>>() {
        let update = TargetIcon {
            icon: mark.icon,
            target_guid: 0,
        };
        group::write_target_icon(ctx, mark.group_id, update);
        group::group_broadcast(
            ctx,
            mark.group_id,
            GroupAudience::Everyone,
            event_kind::TARGET_ICON_UPDATE,
            0,
            update.encode(),
        );
    }
    spell::shed_auras(ctx, spell::auras_on(ctx, boss).collect());
    for (source, _) in threat::ranked(ctx, boss) {
        if crate::combo::combo_points(ctx, source, boss) != 0 {
            crate::combo::spend_combo(ctx, source);
        }
        if ctx
            .db
            .game_pending_cast()
            .by_caster()
            .filter(source)
            .any(|c| c.target_guid == boss)
        {
            spell::interrupt_cast(ctx, source);
        }
    }
    for attack in ctx.db.game_melee_attack().by_target().filter(boss) {
        attacks::stop_attack_for(ctx, attack.attacker_guid);
    }
}

fn split(ctx: &ReducerContext, boss: &WorldEntity, row: &mut TempleFight, threshold: u32) {
    let Some(pct) = split_percent(boss.health, boss.max_health, threshold) else {
        return;
    };
    if spell::is_non_melee_spell_casting(ctx, boss.guid)
        || ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(boss.guid)
            .is_none()
    {
        return;
    }
    let [Some(first), Some(second), Some((blink, to))] = platforms(ctx.random::<u32>() as usize)
        .map(|id| {
            let to = ctx
                .db
                .game_spell_target_position()
                .spell_id()
                .find(id)
                .filter(|p| p.map_id == AQ)?;
            Some((
                id,
                SummonLocation {
                    x: to.x,
                    y: to.y,
                    z: to.z,
                    orientation: to.orientation,
                    lifetime_ms: 0,
                    despawn: mobility::SummonDespawn::AtDeath,
                },
            ))
        })
    else {
        return;
    };
    let units = ctx.db.game_world_entity();
    // 747 is an instant wild summon, outside the self-target guardian importer.
    let mut pair = Vec::new();
    for (id, at) in [first, second] {
        let Ok(guid) = place_temporary_summon(ctx, boss, PROPHET, at) else {
            for (image, _) in pair {
                let _ = mobility::force_despawn(ctx, image, 0);
            }
            return;
        };
        pair.push((guid, id));
    }
    crate::native::spell::instant_cast(ctx, boss.guid, 747, boss.guid);
    clear_tracking(ctx, boss.guid);
    for (guid, id) in pair {
        if let Some(mut image) = units.guid().find(guid) {
            (image.health, image.max_health) = image_health(pct, image.max_health);
            image.update(ctx);
            row.images.push(guid);
            eventai::start_zone_combat(ctx, guid);
            crate::native::spell::instant_cast(ctx, guid, id, guid);
        }
    }
    attacks::stop_attack_for(ctx, boss.guid);
    threat::scale_all_threat(
        ctx,
        threat::ScaleAllThreat {
            creature_guid: boss.guid,
            percent: -100,
        },
    );
    crate::native::spell::instant_cast(ctx, boss.guid, blink, boss.guid);
    if let Some(mut current) = units.guid().find(boss.guid) {
        current.target_guid = 0;
        current.leg_ends_ms = 0;
        current
            .place(to.x, to.y, to.z, world::MoveClock::Unchanged)
            .unexplored();
        current.turn(to.orientation);
        let current = current.update(ctx);
        leg::park_facing(ctx, &current, to.orientation);
        if threshold == 25 {
            dialogue::say(ctx, current, script(-1531006));
        }
    }
    row.phase = TemplePhase::Split(threshold - 25);
    if threshold == 25 {
        row.due_ms = u64::MAX;
    }
}

fn start_glare(ctx: &ReducerContext, guid: u64) -> bool {
    spell::interrupt_cast(ctx, guid);
    let sources = threat::ranked(ctx, guid);
    if sources.is_empty() {
        return false;
    }
    let units = ctx.db.game_world_entity();
    let Some(target) = units
        .guid()
        .find(sources[ctx.random::<u32>() as usize % sources.len()].0)
    else {
        return false;
    };
    let Some(mut eye) = units.guid().find(guid) else {
        return false;
    };
    let from = world::position(ctx, &eye);
    let at = world::position(ctx, &target);
    attacks::stop_attack_for(ctx, guid);
    eye.target_guid = 0;
    leg::face(
        ctx,
        &mut eye,
        (at.y - from.y)
            .atan2(at.x - from.x)
            .rem_euclid(std::f32::consts::TAU),
    );
    let level = eye.level as u8;
    eye.update(ctx);
    // The spell engine chooses the rotation at cast completion and pulses 26029.
    if spell::start_creature_spell(
        ctx,
        spell::CreatureSpellStart {
            caster_guid: guid,
            caster_level: level,
            spell_id: 26137,
            mode: spell::CreatureSpellStartMode::Direct,
            target: spell::CreatureSpellTarget::Unit(guid),
            interrupt_previous: false,
            admission: spell::CreatureSpellCasterAdmission::Living,
        },
    )
    .is_err()
    {
        return false;
    }
    mobility::change_state(ctx, guid, |s| s.react_state = 0);
    if !spell::has_aura(ctx, guid, FREEZE) {
        let _ = spell::cast_triggered(ctx, guid, FREEZE, level, guid);
    }
    true
}

fn eye_step(phase: TemplePhase, start: impl FnOnce() -> bool) -> (TemplePhase, u64) {
    use TemplePhase::*;
    match phase {
        Beam => {
            if start() {
                (Glare, 3000 + 38000)
            } else {
                (Beam, 0)
            }
        }
        Glare => (Cooling, 1000),
        Cooling => (Beam, 45000),
        Split(_) | Emerge | Body(_) => unreachable!(),
    }
}

// instance_temple_of_ahnqiraj::HandleStomachTriggers and UpdateStomachOfCthun.
const KNOCKBACK_TRIGGER: u32 = 4036;
const DIGESTIVE_ACID: u32 = 26476;

#[table(accessor = game_cthun_exit, name = "volatile_game_cthun_exit")]
pub struct CthunExit {
    #[primary_key]
    pub character_guid: u64,
    pub instance_id: u64,
    pub outside_since_ms: Option<u64>,
    pub did_knockback: bool,
    #[default(0u64)]
    pub acid_due_ms: u64,
    #[default(0u64)]
    pub entered_ms: u64,
}
crate::outside_table_catalog!(game_cthun_exit);
crate::character_owned!(delete, fn sweep_delete_game_cthun_exit(ctx, character_guid) {
    ctx.db.game_cthun_exit().character_guid().delete(character_guid);
});
// The brief exit window only applies to the original Temple run.
crate::character_owned!(not_transported, fn sweep_transfer_game_cthun_exit());

fn exit_center(ctx: &ReducerContext, fallback_height: f32) -> [f32; 3] {
    use crate::game_area_trigger;
    ctx.db
        .game_area_trigger()
        .id()
        .find(KNOCKBACK_TRIGGER)
        .map_or([-8578.0, 1986.8, fallback_height], |at| [at.x, at.y, at.z])
}

fn exit_pose([x, y, z]: [f32; 3], facing: f32, angles: [f32; 2]) -> [f32; 4] {
    [
        x + angles[0].cos() * 0.1,
        y + angles[1].sin() * 0.1,
        z,
        facing,
    ]
}

impl CthunExit {
    // The area trigger and the delayed instance update share one opportunity.
    fn take_knockback(&mut self) -> bool {
        !std::mem::replace(&mut self.did_knockback, true)
    }
}

fn knockback(ctx: &ReducerContext, player: &WorldEntity) {
    if get_encounter_state(ctx, player.instance_id, super::CTHUN) == ENCOUNTER_DONE {
        return;
    }
    let [x, y, z] = exit_center(ctx, 100.22);
    let at = SummonLocation {
        x,
        y,
        z,
        orientation: 0.0,
        lifetime_ms: 1000,
        despawn: mobility::SummonDespawn::Timed,
    };
    // GetMap()->SummonCreature gives the knockback no player owner.
    if let Ok(guid) = mobility::place_delayed_summon(ctx, 0, AQ, player.instance_id, 15800, at) {
        if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
            let cast = spell::CastRequest::new(guid, 26230, unit.level as u8, guid);
            let _ = spell::begin_cast(ctx, &cast, spell::CreatureSpellCasterAdmission::Living);
        }
    }
}

pub(crate) fn stomach_trigger(ctx: &ReducerContext, player: &WorldEntity, trigger: u32) {
    let exits = ctx.db.game_cthun_exit();
    if trigger == KNOCKBACK_TRIGGER {
        if let Some(mut exit) = exits
            .character_guid()
            .find(player.guid)
            .filter(|row| row.instance_id == player.instance_id)
        {
            if !exit.take_knockback() {
                return;
            }
            exits.character_guid().update(exit);
        }
        knockback(ctx, player);
        return;
    }
    let angle = || ctx.random::<u32>() as f32 / u32::MAX as f32 * std::f32::consts::TAU;
    let pose = exit_pose(
        exit_center(ctx, 100.4),
        world::position(ctx, player).orientation,
        [angle(), angle()],
    );
    if world::leap(ctx, player.guid, AQ, player.instance_id, pose).is_ok() {
        let entered = exits
            .character_guid()
            .find(player.guid)
            .filter(|r| r.instance_id == player.instance_id)
            .map_or(0, |r| r.entered_ms);
        exits.character_guid().delete(player.guid);
        exits.insert(CthunExit {
            character_guid: player.guid,
            instance_id: player.instance_id,
            outside_since_ms: None,
            did_knockback: false,
            acid_due_ms: 0,
            entered_ms: entered,
        });
    }
}

fn update_exits(ctx: &ReducerContext, scope: &TickScope, now: u64) {
    let exits = ctx.db.game_cthun_exit();
    for mut exit in exits
        .iter()
        .filter(|row| scope.owns(row.character_guid, row.instance_id))
        .collect::<Vec<_>>()
    {
        let guid = exit.character_guid;
        let Some(player) =
            ctx.db.game_world_entity().guid().find(guid).filter(|unit| {
                !unit.dead && unit.map_id == AQ && unit.instance_id == exit.instance_id
            })
        else {
            exits.character_guid().delete(guid);
            continue;
        };
        if world::position(ctx, &player).z <= 0.0 {
            if exit.acid_due_ms != 0 && now > exit.acid_due_ms {
                if let Some(boss) = ctx
                    .db
                    .game_world_entity()
                    .by_entry()
                    .filter(CTHUN_ENTRY)
                    .find(|u| !u.dead && u.map_id == AQ && u.instance_id == exit.instance_id)
                {
                    let _ = spell::cast_triggered(
                        ctx,
                        boss.guid,
                        DIGESTIVE_ACID,
                        boss.level as u8,
                        guid,
                    );
                }
                exit.acid_due_ms += 5000;
                exits.character_guid().update(exit);
            }
            continue;
        }
        if exit.entered_ms != 0 && now.saturating_sub(exit.entered_ms) <= 4000 {
            continue;
        }
        if let Some(since) = exit.outside_since_ms {
            if exit.take_knockback() {
                knockback(ctx, &player);
            } else if now.saturating_sub(since) > 1500 {
                exits.character_guid().delete(guid);
                continue;
            } else {
                continue;
            }
        } else {
            spell::strip_spell_auras(ctx, guid, &[DIGESTIVE_ACID]);
            exit.outside_since_ms = Some(now);
        }
        exits.character_guid().update(exit);
    }
}

pub(crate) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    whispers(ctx, scope, now);
    update_exits(ctx, scope, now);
    let rows = ctx.db.game_temple_fight();
    let due: Vec<_> = rows
        .by_due()
        .filter(..=now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let Some(boss) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|u| !u.dead && u.map_id == AQ && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        if boss.entry == CTHUN_ENTRY {
            stomach::advance(ctx, &boss, row, now);
            continue;
        }
        if !attacks::is_engaged(ctx, guid) {
            combat(ctx, &boss, false);
            continue;
        }
        let previous = row.phase;
        if let TemplePhase::Split(threshold) = previous {
            split(ctx, &boss, &mut row, threshold);
        } else {
            if previous == TemplePhase::Glare {
                spell::strip_spell_auras(ctx, guid, &ROTATIONS);
            } else if previous == TemplePhase::Cooling {
                mobility::change_state(ctx, guid, |s| s.react_state = 2);
                spell::strip_spell_auras(ctx, guid, &[FREEZE]);
            }
            let (phase, delay) = eye_step(previous, || start_glare(ctx, guid));
            row.phase = phase;
            row.due_ms = now + delay;
        }
        if row.phase != previous && rows.creature_guid().find(guid).is_some() {
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whisper_mutes_age_by_the_previous_interval_and_expire_below_one_minute() {
        let mut timer = CthunWhispers {
            creature_guid: 1,
            instance_id: 2,
            due_ms: 90000,
            interval_ms: 90000,
            muted: vec![WhisperMute {
                player: 3,
                remaining_ms: 150000,
            }],
        };
        timer.advance(90000, 0);
        assert_eq!(timer.due_ms, 120000);
        assert_eq!(timer.muted[0].remaining_ms, 60000);
        timer.advance(120000, 30000);
        assert_eq!(timer.due_ms, 180000);
        assert!(timer.muted.is_empty());
    }

    #[test]
    fn pull_and_slay_choices_preserve_mixed_text_sources_and_silence() {
        assert_eq!(
            [0, 1, 2].map(|n| pull_line(PROPHET, n) as i32),
            [11445, -1531001, -1531002]
        );
        assert_eq!(
            [0, 1].map(|n| pull_line(VEKLOR, n) as i32),
            [-1531019, 11453]
        );
        assert_eq!(
            [0, 1, 2, 3].map(|n| pull_line(VEKNILASH, n) as i32),
            [-1531026, -1531027, -1531028, -1531029]
        );
        assert_eq!(
            (0..9)
                .filter_map(slay_line)
                .map(|id| id as i32)
                .collect::<Vec<_>>(),
            [11446, -1531004, -1531005]
        );
    }

    #[test]
    fn stomach_air_returns_to_the_exit_with_independent_offsets_and_original_facing() {
        let pose = exit_pose(
            [10.0, 20.0, 100.4],
            4.25,
            [0.0, std::f32::consts::FRAC_PI_2],
        );
        assert_eq!(pose, [10.1, 20.1, 100.4, 4.25]);
        assert_eq!(death_event(CTHUN_ENTRY, || true), Some((AQ, CTHUN)));
        let mut exit = CthunExit {
            character_guid: 1,
            instance_id: 7,
            outside_since_ms: None,
            did_knockback: false,
            acid_due_ms: 0,
            entered_ms: 0,
        };
        assert!(exit.take_knockback());
        exit.outside_since_ms = Some(500);
        assert!(!exit.take_knockback());
    }

    #[test]
    fn skeram_splits_strictly_and_blinks_to_three_distinct_platforms() {
        for threshold in [75, 50, 25] {
            assert_eq!(split_percent(threshold, 100, threshold), None);
            assert_eq!(
                split_percent(threshold - 1, 100, threshold),
                Some((threshold - 1) as f32)
            );
            assert_eq!(
                image_health(split_percent(20, 100, threshold).unwrap(), 1000),
                (100, 500)
            );
        }
        assert_eq!(split_percent(0, 100, 25), None);
        assert_eq!(image_health(50.0, 1000), (50, 100));
        assert_eq!(image_health(25.0, 1000), (50, 200));
        assert_eq!(image_health(0.01, 1000), (1, 500));
        let mut orders = std::collections::BTreeSet::new();
        for roll in 0..6 {
            let mut ids = platforms(roll);
            assert!(orders.insert(ids));
            ids.sort_unstable();
            assert_eq!(ids, [4801, 8195, 20449]);
        }
    }

    #[test]
    fn dark_glare_retries_until_cast_then_rotates_and_cools() {
        use TemplePhase::*;
        assert_eq!(eye_step(Beam, || false), (Beam, 0));
        assert_eq!(eye_step(Beam, || true), (Glare, 41000));
        assert_eq!(eye_step(Glare, || unreachable!()), (Cooling, 1000));
        assert_eq!(eye_step(Cooling, || unreachable!()), (Beam, 45000));
    }
}
