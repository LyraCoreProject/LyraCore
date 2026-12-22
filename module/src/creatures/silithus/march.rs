//! Saurfang's Silithus spawn. Finster owns the last-wave victory callback.
use super::*;
use crate::game_creature_ai_broadcast_text;

const RALLY: [f32; 4] = [-6985.67, 956.06, 10.21, 2.6];
const IMMUNE: u32 = unit_flags::IMMUNE_TO_PLAYER | unit_flags::IMMUNE_TO_NPC;
const SPEECH: [u32; 14] = [
    11620, 11621, 11622, 11623, 11624, 11625, 11626, 11627, 11628, 11629, 11630, 11631, 11646,
    11647,
];
const AGGRO: [u32; 9] = [
    11527, 11528, 11538, 11540, 11541, 11614, 11615, 11616, 11648,
];
const ROUTE: [[f32; 4]; 12] = [
    [-7002.48, 967.38, 6.70, 3.15],
    [-7205.49, 967.08, 0.95, 2.9],
    [-7265.48, 995.34, 2.55, 3.16],
    [-7418.73, 1000.99, 0.91, 2.91],
    [-7661.01, 1052.23, 4.82, 2.32],
    [-7759.05, 1164.64, 0.02, 2.22],
    [-7810.24, 1275.49, -11.08, 2.72],
    [-7909.35, 1319.05, -7.79, 2.32],
    [-7952.77, 1377.95, 2.94, 1.38],
    [-7933.09, 1490.65, -6.62, 2.68],
    [-8014.01, 1532.97, 2.81, 3.10],
    [-8079.99, 1523.19, 2.61, 3.15],
];

#[table(accessor = game_saurfang_march, name = "volatile_game_saurfang_march")]
#[derive(Default)]
pub struct SaurfangMarch {
    #[primary_key]
    pub guid: u64,
    pub rallied: bool,
    pub speak_at: u64,
    pub spoken: u8,
    pub point: u32,
    pub moving: bool,
}
crate::outside_table_catalog!(game_saurfang_march);

pub(crate) fn war_leader(ctx: &ReducerContext, u: &WorldEntity) -> bool {
    if u.entry != 14720 || u.map_id != 1 {
        return false;
    }
    let at = crate::world::position(ctx, u);
    crate::terrain::zone_id_at(ctx, u.map_id, at.x, at.y).unwrap_or(u.zone_id) == 1377
}

pub(super) fn spawn(ctx: &ReducerContext, guid: u64) {
    let _ = presentation::apply_relay_faction(ctx, guid, 777, false);
    let rows = ctx.db.game_saurfang_march();
    if let Some(mut row) = rows.guid().find(guid) {
        if row.marching() {
            row.point = 0;
            row.moving = false;
            rows.guid().update(row);
            modify(ctx, guid, |u| u.mount_display_id = 10278);
        }
    } else {
        rows.insert(SaurfangMarch {
            guid,
            ..Default::default()
        });
    }
}

pub(crate) fn aggro(ctx: &ReducerContext, guid: u64, target: u64) {
    if ctx.db.game_saurfang_march().guid().find(guid).is_none() {
        return;
    }
    modify(ctx, guid, |u| u.mount_display_id = 0);
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let cast = spell::CreatureSpellStart {
        caster_guid: guid,
        caster_level: unit.level as u8,
        spell_id: 26341,
        mode: spell::CreatureSpellStartMode::Direct,
        target: spell::CreatureSpellTarget::Unit(guid),
        interrupt_previous: false,
        admission: spell::CreatureSpellCasterAdmission::Living,
    };
    dialogue::say_to(
        ctx,
        unit,
        AGGRO[ctx.random::<u32>() as usize % AGGRO.len()],
        target,
    );
    if spell::start_creature_spell(ctx, cast).is_ok() {
        say(ctx, guid, 11563);
    }
}

pub(crate) fn slay(ctx: &ReducerContext, guid: u64) {
    if ctx.db.game_saurfang_march().guid().find(guid).is_some()
        && ctx.random::<u32>().is_multiple_of(10)
    {
        say(ctx, guid, 7237);
    }
}

pub(super) fn evade(ctx: &ReducerContext, guid: u64) {
    let rows = ctx.db.game_saurfang_march();
    if let Some(mut row) = rows.guid().find(guid).filter(|r| r.marching()) {
        modify(ctx, guid, |u| u.mount_display_id = 10278);
        row.moving = false;
        rows.guid().update(row);
    }
}

fn home(ctx: &ReducerContext, guid: u64, [x, y, z, o]: [f32; 4]) {
    eventai::movement::apply(
        ctx,
        guid,
        eventai::current_definition_revision(ctx, guid),
        MovementOperation::SetHome(eventai::HomePosition::Provided(eventai::HomePose {
            x: x.to_bits(),
            y: y.to_bits(),
            z: z.to_bits(),
            facing: o.to_bits(),
        })),
    );
}

pub(super) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    let rows = ctx.db.game_saurfang_march();
    let Some(mut row) = rows
        .guid()
        .find(unit.guid)
        .filter(|r| r.moving && r.point == point)
    else {
        return;
    };
    let mut pose = ROUTE[point as usize];
    row.moving = false;
    row.point += 1;
    modify(ctx, row.guid, |u| {
        leg::face(ctx, u, pose[3]);
        if !row.marching() {
            u.mount_display_id = 0;
        }
    });
    if !row.marching() {
        pose[3] = 2.6;
        home(ctx, row.guid, pose);
    }
    rows.guid().update(row);
}

impl SaurfangMarch {
    fn marching(&self) -> bool {
        usize::from(self.spoken) == SPEECH.len() && (self.point as usize) < ROUTE.len()
    }
    fn speak(&mut self, now: u64) -> Option<u32> {
        if self.speak_at == 0 || now < self.speak_at {
            return None;
        }
        let text = *SPEECH.get(usize::from(self.spoken))?;
        self.spoken += 1;
        self.speak_at = now + 10000;
        Some(text)
    }
}

fn announce(ctx: &ReducerContext) {
    if let Some(line) = ctx.db.game_creature_ai_broadcast_text().id().find(11619u32) {
        for player in ctx
            .db
            .game_world_entity()
            .by_entry()
            .filter(0u32)
            .filter(|u| u.is_player())
        {
            let _ = crate::chat::emit_system_message(ctx, player.guid, line.male_text.clone());
        }
    }
}

// MoveInLineOfSight also engages hostile NPCs outside the ordinary
// player proximity pass, including later arrivals during a wave.
fn notice(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.unit_flags & IMMUNE != 0
        || eventai::movement::returning_home(ctx, unit.guid)
        || spell::is_action_blocked(ctx, unit.guid)
    {
        return;
    }
    let at = world::position(ctx, unit);
    let mut engaged = unit.in_combat();
    for target in
        crate::helpers::entities_near(ctx, unit.map_id, unit.instance_id, at.x, at.y, 100.)
    {
        if target.guid == unit.guid
            || target.dead
            || target.guid == unit.target_guid
            || !combat::targetable_by(
                (unit.unit_flags, false),
                (target.unit_flags, target.is_player()),
            )
        {
            continue;
        }
        let to = world::position(ctx, &target);
        if at.dist_sq(&to) > 100. * 100.
            || !combat::is_hostile_target(ctx, unit, &target)
            || crate::nav::walkable(ctx, unit.map_id, to.x, to.y) == Some(false)
            || !crate::nav::has_los(
                ctx,
                unit.map_id,
                unit.instance_id,
                (at.x, at.y, at.z),
                (to.x, to.y, to.z),
            )
        {
            continue;
        }
        if !engaged {
            engaged = combat::arm_creature_engagement(ctx, unit.guid, target.guid, false);
        }
        if engaged {
            crate::threat::engage_without_threat(ctx, unit.guid, target.guid);
        }
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope, now: u64) {
    let rows = ctx.db.game_saurfang_march();
    for mut row in rows.iter() {
        let guid = row.guid;
        let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
            forget(ctx, guid);
            continue;
        };
        if unit.dead || !scope.owns(guid, unit.instance_id) {
            continue;
        }
        notice(ctx, &unit);
        let final_battle = crate::game_events::running(ctx, 61);
        if !row.rallied && (final_battle || crate::game_events::running(ctx, 59)) {
            home(ctx, guid, RALLY);
            move_to(ctx, guid, (RALLY[0], RALLY[1], RALLY[2]), true, None, false);
            row.rallied = true;
            rows.guid().update(row);
            continue;
        }
        if row.speak_at == 0 && final_battle {
            modify(ctx, guid, |u| {
                u.mount_display_id = 10278;
                u.unit_flags |= IMMUNE;
            });
            row.speak_at = now + 120000;
        } else if let Some(text) = row.speak(now) {
            say(ctx, guid, text);
            if row.marching() {
                announce(ctx);
                modify(ctx, guid, |u| u.unit_flags &= !IMMUNE);
            }
        } else if row.marching()
            && !row.moving
            && !combat::is_engaged(ctx, guid)
            && !eventai::movement::returning_home(ctx, guid)
        {
            let pose = ROUTE[row.point as usize];
            row.moving = move_to(
                ctx,
                guid,
                (pose[0], pose[1], pose[2]),
                true,
                Some(row.point),
                false,
            );
            if row.moving {
                home(ctx, guid, pose);
            }
        } else {
            continue;
        }
        rows.guid().update(row);
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_saurfang_march().guid().delete(guid);
}

#[test]
fn saurfang_waits_two_minutes_then_delivers_fourteen_lines_before_marching() {
    let mut row = SaurfangMarch {
        speak_at: 120000,
        ..Default::default()
    };
    assert_eq!(row.speak(119999), None);
    for (i, line) in SPEECH.into_iter().enumerate() {
        assert!(!row.marching());
        assert_eq!(row.speak(120000 + i as u64 * 10000), Some(line));
    }
    assert!(row.marching());
    assert_eq!(row.speak(260000), None);
    row.point = 12;
    assert!(!row.marching());
}
