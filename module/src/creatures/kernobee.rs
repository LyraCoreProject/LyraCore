//! A Fine Mess (gnomeregan.cpp, npc_kernobee and ScriptedFollowerAI.cpp).
use super::{
    eventai::{movement, RelayFlagOperation},
    ignatz::disappear,
    presentation::{apply_relay_npc_flags, apply_relay_stand_state, apply_relay_unit_flags},
    TickScope,
};
use crate::{
    combat, encounter::dungeons::dialogue, game_world_entity, quest, time, world, WorldEntity,
};
use lyracore_shared::constants::unit_flags::IMMUNE_TO_NPC;
use spacetimedb::{table, ReducerContext, SpacetimeType, Table};

pub(crate) const ENTRY: u32 = 7850;
pub(super) const BOMB: u32 = 7897;
const QUEST: u32 = 2904;
const MAP: u32 = 90;
const HALL: (f32, f32, f32) = (-390.82, 42.34, -154.795);
const EXIT: (f32, f32, f32) = (-330.92, -3.03, -152.85);

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum KernobeeStage {
    Waiting,
    Following,
    Countdown,
    Rescued,
    Exploded,
}

#[table(accessor = game_kernobee, name = "volatile_game_kernobee",
    index(accessor = by_bomb, btree(columns = [bomb])),
    index(accessor = by_last_tick, btree(columns = [last_ms])))]
pub struct Kernobee {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub player: u64,
    pub bomb: u64,
    pub last_ms: u64,
    pub leader_ms: u64,
    pub check_ms: u64,
    pub step_ms: u64,
    pub stage: KernobeeStage,
    pub saw_exit: bool,
}
crate::outside_table_catalog!(game_kernobee);

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_kernobee().creature_guid().delete(guid);
}

pub(super) fn spawn(ctx: &ReducerContext, guid: u64) {
    forget(ctx, guid);
    let _ = apply_relay_stand_state(ctx, guid, 7);
    let _ = apply_relay_unit_flags(ctx, guid, IMMUNE_TO_NPC, RelayFlagOperation::Add);
}

pub(crate) fn accept(ctx: &ReducerContext, guid: u64, player: u64, quest: u32) {
    let rows = ctx.db.game_kernobee();
    if quest != QUEST || rows.creature_guid().find(guid).is_some() {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let Some(unit) = entities
        .guid()
        .find(guid)
        .filter(|u| u.entry == ENTRY && u.map_id == MAP && !u.dead && !u.in_combat())
    else {
        return;
    };
    let bomb = entities
        .by_entry()
        .filter(BOMB)
        .find(|u| !u.dead && crate::helpers::in_same_partition(u, MAP, unit.instance_id));
    dialogue::say_by_guid(ctx, guid, 3881);
    let _ = apply_relay_stand_state(ctx, guid, 0);
    let _ = apply_relay_unit_flags(ctx, guid, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
    let _ = apply_relay_npc_flags(ctx, guid, u32::MAX, RelayFlagOperation::Remove);
    let bomb_guid = bomb.as_ref().map_or(0, |b| b.guid);
    if let Some(mut bomb) = bomb {
        super::leg::stop(ctx, &mut bomb);
        bomb.leg_ends_ms = 0;
        bomb.update(ctx);
        dialogue::say_by_guid(ctx, bomb_guid, 3927);
    }
    rows.insert(Kernobee::new(
        guid,
        unit.instance_id,
        player,
        bomb_guid,
        time::now_ms(ctx),
    ));
    super::tick::idle_wait::wake(ctx, guid);
    super::tick::idle_wait::wake(ctx, bomb_guid);
}

// A paused follower holds its position instead of resuming the spawn patrol or walking home.
pub(super) fn following(ctx: &ReducerContext, unit: &WorldEntity) -> Option<u64> {
    match unit.entry {
        ENTRY => ctx
            .db
            .game_kernobee()
            .creature_guid()
            .find(unit.guid)
            .map(|row| row.target()),
        BOMB => ctx
            .db
            .game_kernobee()
            .by_bomb()
            .filter(unit.guid)
            .next()
            .map(|row| row.creature_guid),
        _ => None,
    }
}

fn near(ctx: &ReducerContext, a: &WorldEntity, b: &WorldEntity, distance: f32) -> bool {
    let range =
        distance + combat::reach::bounding_radius(ctx, a) + combat::reach::bounding_radius(ctx, b);
    world::distance_sq(ctx, a, b) < range * range
}

fn checkpoint(at: (f32, f32, f32), goal: (f32, f32, f32), radius: f32) -> bool {
    let range = 10. + radius;
    (at.0 - goal.0).powi(2) + (at.1 - goal.1).powi(2) + (at.2 - goal.2).powi(2) < range * range
}

fn at(ctx: &ReducerContext, unit: &WorldEntity, goal: (f32, f32, f32)) -> bool {
    checkpoint(
        world::position(ctx, unit).point(),
        goal,
        combat::reach::bounding_radius(ctx, unit),
    )
}

fn expired(timer: &mut u64, diff: u64) -> bool {
    if *timer < diff {
        return true;
    }
    *timer -= diff;
    false
}

impl Kernobee {
    fn new(creature_guid: u64, instance_id: u64, player: u64, bomb: u64, last_ms: u64) -> Self {
        Self {
            creature_guid,
            instance_id,
            player,
            bomb,
            last_ms,
            leader_ms: 2500,
            check_ms: 10000,
            step_ms: 2000,
            stage: KernobeeStage::Waiting,
            saw_exit: false,
        }
    }

    fn target(&self) -> u64 {
        match self.stage {
            KernobeeStage::Waiting if self.bomb != 0 => self.creature_guid,
            KernobeeStage::Rescued | KernobeeStage::Exploded => self.creature_guid,
            _ => self.player,
        }
    }

    fn leader(&self, ctx: &ReducerContext, unit: &WorldEntity) -> Option<WorldEntity> {
        let entities = ctx.db.game_world_entity();
        let local = |u: &WorldEntity| crate::helpers::in_same_partition(u, MAP, self.instance_id);
        let player = entities.guid().find(self.player).filter(local)?;
        if !player.dead {
            return Some(player);
        }
        quest::script_group(ctx, self.player)?
            .into_iter()
            .filter_map(|id| entities.guid().find(id))
            .filter(local)
            .find(|u| !u.dead && near(ctx, unit, u, 100.))
    }

    fn check_leader(&mut self, ctx: &ReducerContext, unit: &WorldEntity) -> bool {
        let Some(player) = self.leader(ctx, unit) else {
            return false;
        };
        self.player = player.guid;
        (self.stage == KernobeeStage::Rescued
            || quest::quest_is_incomplete(ctx, self.player, QUEST))
            && (near(ctx, unit, &player, 100.)
                || quest::script_group(ctx, self.player).is_some_and(|members| {
                    members.into_iter().any(|id| {
                        ctx.db.game_world_entity().guid().find(id).is_some_and(|u| {
                            crate::helpers::in_same_partition(&u, MAP, self.instance_id)
                                && near(ctx, unit, &u, 100.)
                        })
                    })
                }))
    }

    fn wait_for_bomb(&mut self, nearby: bool) {
        if nearby {
            self.stage = KernobeeStage::Following;
            self.step_ms = 300_000;
        } else {
            self.step_ms = 500;
        }
    }

    fn arm(&mut self) {
        self.stage = KernobeeStage::Countdown;
        self.step_ms = 20_000;
    }

    fn reached(&mut self, hall: bool, exit: bool) -> Option<u32> {
        if matches!(self.stage, KernobeeStage::Rescued | KernobeeStage::Exploded) {
            return None;
        }
        if !self.saw_exit && hall {
            self.saw_exit = true;
            Some(3948)
        } else if self.saw_exit && exit {
            self.stage = KernobeeStage::Rescued;
            self.step_ms = 2500;
            Some(3929)
        } else {
            None
        }
    }

    fn advance(&mut self, ctx: &ReducerContext, unit: &WorldEntity, diff: u64) -> bool {
        use KernobeeStage::*;
        let bomb = ctx
            .db
            .game_world_entity()
            .guid()
            .find(self.bomb)
            .filter(|u| {
                u.entry == BOMB && crate::helpers::in_same_partition(u, MAP, self.instance_id)
            });
        if self.stage == Exploded && expired(&mut self.step_ms, diff) {
            if let Some(bomb) = bomb {
                disappear(ctx, bomb.guid);
            }
            disappear(ctx, unit.guid);
            return false;
        }
        if self.stage == Rescued && expired(&mut self.step_ms, diff) {
            if let Some(bomb) = bomb.as_ref() {
                self.explode(ctx, bomb);
            }
        }
        if combat::is_engaged(ctx, unit.guid) {
            return true;
        }
        if movement::returning_home(ctx, unit.guid) {
            movement::end_return(ctx, unit.guid);
        }
        if self.stage == Exploded {
            return true;
        }
        if expired(&mut self.leader_ms, diff) {
            self.leader_ms = 300;
            if !self.check_leader(ctx, unit) {
                disappear(ctx, unit.guid);
                return false;
            }
        }
        if self.stage == Rescued {
            return true;
        }
        if self.stage == Waiting && expired(&mut self.step_ms, diff) {
            self.wait_for_bomb(
                bomb.as_ref()
                    .is_some_and(|b| !b.dead && near(ctx, unit, b, 10.)),
            );
        }
        if self.stage == Following && expired(&mut self.step_ms, diff) {
            if let Some(bomb) = bomb.as_ref() {
                self.explode(ctx, bomb);
            }
        }
        if expired(&mut self.check_ms, diff) {
            self.check_ms = 200;
            if self.stage == Following && bomb.as_ref().is_some_and(|b| at(ctx, b, HALL)) {
                self.arm();
                dialogue::say_by_guid(ctx, self.bomb, 3949);
            }
            if let Some(line) = self.reached(
                !self.saw_exit && at(ctx, unit, HALL),
                self.saw_exit && at(ctx, unit, EXIT),
            ) {
                dialogue::say_by_guid(ctx, unit.guid, line);
                if self.stage == Rescued {
                    if let Some(player) = self.leader(ctx, unit) {
                        quest::group_event_happened(ctx, player.guid, unit, QUEST);
                    }
                }
            }
        }
        if self.stage == Countdown && expired(&mut self.step_ms, diff) {
            if let Some(bomb) = bomb.as_ref() {
                self.explode(ctx, bomb);
                combat::kill_creature(ctx, unit.guid, Some(self.bomb));
                return false;
            }
        }
        true
    }

    fn explode(&mut self, ctx: &ReducerContext, bomb: &WorldEntity) {
        let _ = crate::spell::cast_triggered(ctx, bomb.guid, 27745, bomb.level as u8, bomb.guid);
        self.stage = KernobeeStage::Exploded;
        self.step_ms = 200;
    }
}

pub(super) fn died(ctx: &ReducerContext, guid: u64) {
    let Some(row) = ctx.db.game_kernobee().creature_guid().find(guid) else {
        return;
    };
    forget(ctx, guid);
    if let Some(player) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .and_then(|u| row.leader(ctx, &u))
    {
        quest::fail_script_group(ctx, player.guid, QUEST);
    }
    if row.bomb != 0 {
        disappear(ctx, row.bomb);
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_kernobee();
    let due: Vec<_> = rows
        .by_last_tick()
        .filter(..now)
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    for mut row in due {
        let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.creature_guid)
            .filter(|u| {
                !u.dead
                    && u.entry == ENTRY
                    && crate::helpers::in_same_partition(u, MAP, row.instance_id)
            })
        else {
            forget(ctx, row.creature_guid);
            continue;
        };
        let diff = now - row.last_ms;
        row.last_ms = now;
        if row.advance(ctx, &unit, diff) && rows.creature_guid().find(unit.guid).is_some() {
            rows.creature_guid().update(row);
        }
    }
}

#[test]
fn kernobee_requires_the_hall_before_the_exit() {
    let mut escort = Kernobee::new(7, 1, 8, 9, 0);
    assert!(!expired(&mut escort.check_ms, 10_000));
    assert!(expired(&mut escort.check_ms, 1));
    assert!(!checkpoint((HALL.0, HALL.1, HALL.2 + 10.5), HALL, 0.5));
    assert!(checkpoint((HALL.0, HALL.1, HALL.2 + 10.25), HALL, 0.5));
    for (at, line) in [
        (EXIT, None),
        (HALL, Some(3948)),
        (HALL, None),
        (EXIT, Some(3929)),
        (EXIT, None),
    ] {
        assert_eq!(
            escort.reached(checkpoint(at, HALL, 0.), checkpoint(at, EXIT, 0.)),
            line
        );
    }
    assert_eq!(escort.stage, KernobeeStage::Rescued);
    assert_eq!(escort.target(), 7);
    assert_eq!(escort.step_ms, 2500);
}

#[test]
fn kernobee_waits_for_the_bomb_then_switches_to_the_short_countdown() {
    let mut escort = Kernobee::new(7, 1, 8, 9, 0);
    assert_eq!(escort.target(), 7);
    assert!(!expired(&mut escort.step_ms, 2000));
    assert!(expired(&mut escort.step_ms, 1));
    escort.wait_for_bomb(false);
    assert_eq!(escort.step_ms, 500);
    assert_eq!(escort.target(), 7);
    escort.wait_for_bomb(true);
    assert_eq!(escort.target(), 8);
    assert_eq!(escort.step_ms, 300_000);
    escort.arm();
    assert!(!escort.saw_exit);
    assert_eq!(escort.reached(false, true), None);
    assert!(!expired(&mut escort.step_ms, 20_000));
    assert!(expired(&mut escort.step_ms, 1));
}
