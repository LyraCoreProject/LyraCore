//! vMaNGOS d9173eca, eastern_kingdoms/undercity/undercity.cpp, boss_sylvanasAI.
use crate::creatures::{
    eventai::{mobility, SoundPlayback},
    TickScope,
};
use crate::spell::{self, CastRequest, CreatureSpellCasterAdmission};
use crate::{game_melee_attack, game_world_entity, threat, time, world};
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

pub(crate) const ENTRY: u32 = 10181;
const SUMMON: u32 = 20464;
const FADE: u32 = 20672;
const BLACK_ARROW: u32 = 20733;
const MULTI_SHOT: u32 = 20735;
const SHOOT: u32 = 20463;

#[table(accessor = game_sylvanas, name = "volatile_game_sylvanas")]
pub struct Sylvanas {
    #[primary_key]
    pub guid: u64,
    pub last_ms: u64,
    pub summon_ms: u64,
    pub fade_ms: u64,
    pub faded_ms: u64,
    pub arrow_ms: u64,
    pub multi_ms: u64,
    pub shoot_ms: u64,
}
crate::outside_table_catalog!(game_sylvanas);

impl Sylvanas {
    fn new(guid: u64, last_ms: u64) -> Self {
        Self {
            guid,
            last_ms,
            summon_ms: 25000,
            fade_ms: 50000,
            faded_ms: 0,
            arrow_ms: 15000,
            multi_ms: 10000,
            shoot_ms: 10000,
        }
    }

    fn advance(
        &mut self,
        now: u64,
        has_victim: bool,
        mut cast: impl FnMut(u32) -> bool,
        mut follow: impl FnMut(Option<f32>),
    ) {
        let diff = now.saturating_sub(self.last_ms);
        self.last_ms = now;
        if self.faded_ms != 0 {
            self.faded_ms = self.faded_ms.saturating_sub(diff);
            if self.faded_ms != 0 {
                return;
            }
            follow(None);
        }
        if !has_victim {
            return;
        }
        let mut try_cast = |timer: &mut u64, spell, cooldown| {
            *timer = timer.saturating_sub(diff);
            if *timer == 0 && cast(spell) {
                *timer = cooldown;
                return true;
            }
            false
        };
        try_cast(&mut self.summon_ms, SUMMON, 25000);
        if try_cast(&mut self.fade_ms, FADE, 50000) {
            follow(Some(30.0));
            self.faded_ms = 5000;
            self.arrow_ms = 0;
            self.multi_ms = 0;
            self.shoot_ms = 0;
        }
        // UpdateAI still attempts all three shots on the tick that starts Fade.
        try_cast(&mut self.arrow_ms, BLACK_ARROW, 15000);
        try_cast(&mut self.multi_ms, MULTI_SHOT, 10000);
        try_cast(&mut self.shoot_ms, SHOOT, 10000);
    }
}

fn posture(ctx: &ReducerContext, guid: u64, distance: Option<f32>, angle: f32) {
    crate::actor::stop_movement(ctx, guid);
    mobility::change_state(ctx, guid, |state| {
        state.set_encounter_melee(distance.is_none());
        state.ranged_posture_active = distance.is_some();
        state.ranged_distance = distance.unwrap_or_default();
        state.ranged_angle = angle;
    });
}

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_sylvanas().guid().delete(guid);
}

pub(crate) fn combat(ctx: &ReducerContext, guid: u64, engaged: bool) {
    let rows = ctx.db.game_sylvanas();
    if let Some(row) = rows.guid().find(guid) {
        if engaged {
            return;
        }
        forget(ctx, guid);
        if row.faded_ms > 0 {
            posture(ctx, guid, None, 0.0);
        }
    } else if engaged {
        rows.insert(Sylvanas::new(guid, time::now_ms(ctx)));
        crate::native::chat::script_sound(ctx, guid, 5886, SoundPlayback::Distance(None));
    }
}

pub(crate) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let rows = ctx.db.game_sylvanas();
    let units = ctx.db.game_world_entity();
    for boss in units.by_entry().filter(ENTRY) {
        let guid = boss.guid;
        if !scope.owns(guid, boss.instance_id) {
            continue;
        }
        let Some(mut row) = rows.guid().find(guid) else {
            continue;
        };
        if boss.dead {
            forget(ctx, guid);
            continue;
        }
        let victim = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|attack| units.guid().find(attack.target_guid))
            .filter(|v| !v.dead && v.map_id == boss.map_id && v.instance_id == boss.instance_id);
        row.advance(
            time::now_ms(ctx),
            victim.is_some(),
            |id| {
                let target = match id {
                    SUMMON | FADE => guid,
                    SHOOT => victim.as_ref().unwrap().guid,
                    _ => {
                        let ranked = threat::ranked(ctx, guid);
                        if ranked.is_empty() {
                            return false;
                        }
                        ranked[ctx.rng().gen_range(0..ranked.len())].0
                    }
                };
                let request = CastRequest::new(guid, id, boss.level as u8, target);
                spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living).is_ok()
            },
            |distance| {
                let angle = distance.map_or(0.0, |_| {
                    let from = world::position(ctx, &boss);
                    let to = world::position(ctx, victim.as_ref().unwrap());
                    // Ranged posture reserves zero for the current radial direction.
                    let bearing = (to.y - from.y).atan2(to.x - from.x);
                    if bearing == 0.0 {
                        std::f32::consts::TAU
                    } else {
                        bearing
                    }
                });
                posture(ctx, guid, distance, angle);
            },
        );
        if rows.guid().find(guid).is_some() {
            rows.guid().update(row);
        }
    }
}

#[test]
fn fade_resets_shots_and_pauses_until_five_seconds_even_if_the_victim_leaves() {
    let mut row = Sylvanas::new(1, 0);
    row.advance(50000, true, |id| id != FADE, |_| panic!());
    assert_eq!((row.fade_ms, row.faded_ms, row.arrow_ms), (0, 0, 15000));
    let mut attempts = Vec::new();
    let mut follow = None;
    row.advance(
        50001,
        true,
        |id| {
            attempts.push(id);
            id == FADE
        },
        |range| follow = range,
    );
    assert_eq!(follow, Some(30.0));
    assert_eq!(attempts, [FADE, BLACK_ARROW, MULTI_SHOT, SHOOT]);
    assert_eq!((row.arrow_ms, row.multi_ms, row.shoot_ms), (0, 0, 0));
    row.advance(55000, true, |_| panic!(), |_| panic!());
    assert_eq!(
        (row.faded_ms, row.fade_ms, row.summon_ms),
        (1, 50000, 24999)
    );
    let mut cleared = false;
    row.advance(
        55001,
        false,
        |_| panic!(),
        |range| cleared = range.is_none(),
    );
    assert!(cleared);
    row.advance(55002, true, |_| true, |_| panic!());
    assert_eq!(
        (row.arrow_ms, row.multi_ms, row.shoot_ms),
        (15000, 10000, 10000)
    );
}
