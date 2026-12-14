//! Darkshore's two player followers (darkshore.cpp and ScriptedFollowerAI.cpp).
use super::{
    eventai::{movement, RelayFlagOperation},
    ignatz::disappear,
    presentation::{
        apply_relay_faction, apply_relay_npc_flags, apply_relay_stand_state, apply_relay_unit_flags,
    },
    quest_releases::leader_in_range,
    TickScope,
};
use crate::{
    combat,
    encounter::dungeons::dialogue,
    game_aura, game_world_entity,
    helpers::in_same_partition,
    quest,
    spell::{self, CastRequest, CreatureSpellCasterAdmission},
    time, world, WorldEntity,
};
use lyracore_shared::constants::{npc_flags::GOSSIP, unit_flags::IMMUNE_TO_NPC};
use spacetimedb::{table, ReducerContext, SpacetimeType, Table};

pub(crate) const KERLONIAN: u32 = 11218;
pub(crate) const THRESHWACKONATOR: u32 = 6669;
const SLEEPER: u32 = 5321;
const REVENGE: u32 = 2078;
const LILADRIS: u32 = 11219;
const GELKAK: u32 = 6667;
const AWAKEN: u32 = 17536;
const SLEEP_VISUAL: u32 = 25148;
const ESCORT_FACTION: u32 = 10;

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum DarkshoreStage {
    Following,
    Sleeping,
    Complete,
}

#[table(accessor = game_darkshore_follow,
    index(accessor = by_last_tick, btree(columns = [last_ms])))]
pub struct DarkshoreFollow {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub player: u64,
    pub last_ms: u64,
    pub leader_ms: u64,
    pub sleep_ms: u64,
    pub stage: DarkshoreStage,
}
crate::outside_table_catalog!(game_darkshore_follow);

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_darkshore_follow().creature_guid().delete(guid);
}

pub(super) fn spawn(ctx: &ReducerContext, guid: u64) {
    forget(ctx, guid);
    let _ = apply_relay_unit_flags(ctx, guid, IMMUNE_TO_NPC, RelayFlagOperation::Add);
}

fn initial_sleep(ctx: &ReducerContext) -> u64 {
    10_000 + ctx.random::<u64>() % 35_001
}

fn start(ctx: &ReducerContext, unit: &WorldEntity, player: u64) -> bool {
    let rows = ctx.db.game_darkshore_follow();
    if unit.dead || unit.target_guid != 0 || rows.creature_guid().find(unit.guid).is_some() {
        return false;
    }
    rows.insert(DarkshoreFollow {
        creature_guid: unit.guid,
        instance_id: unit.instance_id,
        player,
        last_ms: time::now_ms(ctx),
        leader_ms: 2500,
        sleep_ms: if unit.entry == KERLONIAN {
            initial_sleep(ctx)
        } else {
            0
        },
        stage: DarkshoreStage::Following,
    });
    let _ = apply_relay_npc_flags(ctx, unit.guid, u32::MAX, RelayFlagOperation::Remove);
    true
}

pub(crate) fn accept(ctx: &ReducerContext, guid: u64, player: u64, quest: u32) {
    if quest != SLEEPER {
        return;
    }
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    if unit.entry != KERLONIAN || !start(ctx, &unit, player) {
        return;
    }
    let _ = apply_relay_stand_state(ctx, guid, 0);
    let _ = apply_relay_unit_flags(ctx, guid, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
    let _ = apply_relay_faction(ctx, guid, ESCORT_FACTION, false);
    dialogue::say_to(ctx, unit, 6540, player);
}

fn menu(
    entry: u32,
    flags: u32,
    incomplete: impl FnOnce() -> bool,
) -> Option<(u32, Option<&'static str>)> {
    // npc_gossip for spawn 36626. The script checks quest status, not item possession.
    (entry == THRESHWACKONATOR && flags & GOSSIP != 0)
        .then(|| (718, incomplete().then_some("[PH] Insert key")))
}

pub(crate) fn greeting(
    ctx: &ReducerContext,
    npc: &WorldEntity,
    player: u64,
) -> Option<(u32, Option<&'static str>)> {
    menu(npc.entry, npc.npc_flags, || {
        quest::quest_is_incomplete(ctx, player, REVENGE)
    })
}

pub(crate) fn select(ctx: &ReducerContext, npc: &WorldEntity, player: u64) {
    if matches!(greeting(ctx, npc, player), Some((_, Some(_)))) && start(ctx, npc, player) {
        dialogue::say_by_guid(ctx, npc.guid, 3012);
    }
}

pub(super) fn following(ctx: &ReducerContext, unit: &WorldEntity) -> Option<u64> {
    if !matches!(unit.entry, KERLONIAN | THRESHWACKONATOR) {
        return None;
    }
    let row = ctx
        .db
        .game_darkshore_follow()
        .creature_guid()
        .find(unit.guid)?;
    Some(row.target())
}

pub(super) fn evade(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == KERLONIAN && !unit.dead {
        let rows = ctx.db.game_darkshore_follow();
        if let Some(mut row) = rows.creature_guid().find(unit.guid) {
            row.sleep_ms = initial_sleep(ctx);
            rows.creature_guid().update(row);
        }
    }
}

pub(super) fn spell_hit(ctx: &ReducerContext, unit: &WorldEntity, spell_id: u32) {
    if unit.entry != KERLONIAN || unit.dead || spell_id != AWAKEN {
        return;
    }
    let rows = ctx.db.game_darkshore_follow();
    let Some(mut row) = rows.creature_guid().find(unit.guid) else {
        return;
    };
    // HasFollowState(INPROGRESS | PAUSED) tests any bit. An early horn also emotes.
    if row.stage == DarkshoreStage::Sleeping {
        row.stage = DarkshoreStage::Following;
        rows.creature_guid().update(row);
    }
    let auras = ctx
        .db
        .game_aura()
        .by_target()
        .filter(&unit.guid)
        .filter(|a| a.spell_id == SLEEP_VISUAL)
        .collect();
    spell::shed_auras(ctx, auras);
    let _ = apply_relay_stand_state(ctx, unit.guid, 0);
    let _ = apply_relay_faction(ctx, unit.guid, ESCORT_FACTION, false);
    dialogue::say_by_guid(ctx, unit.guid, 6612);
}

fn sleep(ctx: &ReducerContext, unit: &WorldEntity) {
    let guid = unit.guid;
    let emote = [6811, 6542, 6541][ctx.random::<u32>() as usize % 3];
    let line = [6813, 6543, 6544, 6545][ctx.random::<u32>() as usize % 4];
    dialogue::say_by_guid(ctx, guid, emote);
    dialogue::say_by_guid(ctx, guid, line);
    let _ = apply_relay_stand_state(ctx, guid, 3);
    let _ = apply_relay_faction(ctx, guid, 35, false);
    let request = CastRequest::new(guid, SLEEP_VISUAL, unit.level as u8, guid);
    let _ = spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living);
}

fn elapsed(timer: &mut u64, diff: u64) -> bool {
    if *timer < diff {
        return true;
    }
    *timer -= diff;
    false
}

fn destination(entry: u32) -> Option<(u32, f32)> {
    match entry {
        KERLONIAN => Some((LILADRIS, 25.)),
        THRESHWACKONATOR => Some((GELKAK, 10.)),
        _ => None,
    }
}

impl DarkshoreFollow {
    fn target(&self) -> u64 {
        match self.stage {
            DarkshoreStage::Following => self.player,
            _ => self.creature_guid,
        }
    }

    fn leader(&self, ctx: &ReducerContext, unit: &WorldEntity) -> Option<u64> {
        let owner = ctx
            .db
            .game_world_entity()
            .guid()
            .find(self.player)
            .filter(|u| in_same_partition(u, unit.map_id, unit.instance_id))?;
        if owner.dead {
            leader_in_range(ctx, unit, self.player)
        } else {
            Some(self.player)
        }
    }

    fn arrive(&mut self, ctx: &ReducerContext, unit: &WorldEntity, npc: u64) {
        self.stage = DarkshoreStage::Complete;
        let leader = self.leader(ctx, unit);
        if unit.entry == KERLONIAN {
            if let Some(player) = leader {
                if quest::quest_is_incomplete(ctx, player, SLEEPER) {
                    quest::group_event_happened(ctx, player, unit, SLEEPER);
                }
                dialogue::say_by_guid(ctx, unit.guid, 6643);
            }
        } else {
            // Revenge requires killing 6669. There is no event credit or follow quest here.
            dialogue::say_by_guid(ctx, npc, 2704);
            let _ = apply_relay_faction(ctx, unit.guid, 14, false);
            if let Some(player) = leader {
                combat::arm_creature_engagement(ctx, unit.guid, player, false);
            }
        }
    }

    fn sleep_due(&mut self, entry: u32, diff: u64) -> bool {
        entry == KERLONIAN
            && self.stage == DarkshoreStage::Following
            && elapsed(&mut self.sleep_ms, diff)
    }

    fn idle_diff(&mut self, now: u64, has_victim: bool) -> Option<u64> {
        let diff = now - self.last_ms;
        self.last_ms = now;
        (!has_victim).then_some(diff)
    }

    fn advance(&mut self, ctx: &ReducerContext, mut unit: WorldEntity, now: u64) -> bool {
        let Some(diff) = self.idle_diff(now, unit.target_guid != 0) else {
            return true;
        };
        if movement::returning_home(ctx, unit.guid) {
            movement::end_return(ctx, unit.guid);
        }
        if elapsed(&mut self.leader_ms, diff) {
            if self.stage == DarkshoreStage::Complete {
                return false;
            }
            let Some(player) = leader_in_range(ctx, &unit, self.player) else {
                return false;
            };
            if unit.entry == KERLONIAN && !quest::quest_is_incomplete(ctx, player, SLEEPER) {
                return false;
            }
            self.player = player;
            self.leader_ms = 300;
        }
        if self.stage == DarkshoreStage::Complete {
            return true;
        }
        let Some((entry, distance)) = destination(unit.entry) else {
            return false;
        };
        let nearby = ctx
            .db
            .game_world_entity()
            .by_entry()
            .filter(entry)
            .find(|npc| {
                !npc.dead
                    && in_same_partition(npc, unit.map_id, unit.instance_id)
                    && world::distance_sq(ctx, &unit, npc)
                        < (distance
                            + combat::reach::bounding_radius(ctx, &unit)
                            + combat::reach::bounding_radius(ctx, npc))
                        .powi(2)
            });
        if nearby.is_none() && !self.sleep_due(unit.entry, diff) {
            return true;
        }
        super::leg::stop(ctx, &mut unit);
        unit.leg_ends_ms = 0;
        let unit = unit.update(ctx);
        if let Some(npc) = nearby {
            self.arrive(ctx, &unit, npc.guid);
        } else {
            self.stage = DarkshoreStage::Sleeping;
            self.sleep_ms = 25_000 + ctx.random::<u64>() % 65_001;
            sleep(ctx, &unit);
        }
        true
    }
}

fn failed_follow(entry: u32, leader: impl FnOnce() -> Option<u64>) -> Option<(u64, u32)> {
    // Threshwackonator starts without a follow quest and must be killed for Revenge.
    if entry != KERLONIAN {
        return None;
    }
    Some((leader()?, SLEEPER))
}

pub(super) fn died(ctx: &ReducerContext, guid: u64) {
    let Some(row) = ctx.db.game_darkshore_follow().creature_guid().find(guid) else {
        return;
    };
    forget(ctx, guid);
    if let Some((player, quest)) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .and_then(|u| failed_follow(u.entry, || row.leader(ctx, &u)))
    {
        quest::fail_script_group(ctx, player, quest);
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_darkshore_follow();
    let due: Vec<_> = rows
        .by_last_tick()
        .filter(..now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let Some(unit) = ctx.db.game_world_entity().guid().find(guid).filter(|u| {
            !u.dead
                && u.instance_id == row.instance_id
                && matches!(u.entry, KERLONIAN | THRESHWACKONATOR)
        }) else {
            forget(ctx, guid);
            continue;
        };
        if !row.advance(ctx, unit, now) {
            disappear(ctx, guid);
        } else if rows.creature_guid().find(guid).is_some() {
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn follower() -> DarkshoreFollow {
        DarkshoreFollow {
            creature_guid: 1,
            instance_id: 0,
            player: 2,
            last_ms: 100,
            leader_ms: 2500,
            sleep_ms: 10_000,
            stage: DarkshoreStage::Following,
        }
    }

    #[test]
    fn only_a_resolved_kerlonian_leader_can_fail_the_group_on_death() {
        assert_eq!(failed_follow(KERLONIAN, || Some(5)), Some((5, 5321)));
        assert_eq!(failed_follow(KERLONIAN, || None), None);
        assert_eq!(failed_follow(THRESHWACKONATOR, || unreachable!()), None);
    }

    #[test]
    fn only_an_incomplete_visitor_can_start_an_idle_first_mate() {
        assert_eq!(
            menu(THRESHWACKONATOR, GOSSIP, || true),
            Some((718, Some("[PH] Insert key")))
        );
        assert_eq!(menu(THRESHWACKONATOR, GOSSIP, || false), Some((718, None)));
        assert_eq!(menu(THRESHWACKONATOR, 0, || unreachable!()), None);
        assert_eq!(menu(KERLONIAN, GOSSIP, || unreachable!()), None);
    }

    #[test]
    fn sleeping_holds_position_and_preserves_the_next_sleep_interval() {
        let mut row = follower();
        assert_eq!(row.target(), 2);
        assert!(!row.sleep_due(KERLONIAN, 10_000));
        assert!(row.sleep_due(KERLONIAN, 1));
        row.stage = DarkshoreStage::Sleeping;
        row.sleep_ms = 25_000;
        assert_eq!(row.target(), 1);
        assert!(!row.sleep_due(KERLONIAN, 90_000));
        row.stage = DarkshoreStage::Following;
        assert_eq!(row.target(), 2);
        assert!(!row.sleep_due(KERLONIAN, 25_000));
        assert!(row.sleep_due(KERLONIAN, 1));
    }

    #[test]
    fn a_completed_follower_waits_for_the_next_idle_leader_check() {
        let mut row = follower();
        row.stage = DarkshoreStage::Complete;
        assert_eq!(row.target(), 1);
        assert_eq!(row.idle_diff(60_100, true), None);
        let diff = row.idle_diff(62_600, false).unwrap();
        assert!(!elapsed(&mut row.leader_ms, diff));
        assert!(elapsed(&mut row.leader_ms, 1));
        assert!(!row.sleep_due(KERLONIAN, 90_000));
    }

    #[test]
    fn the_first_mate_never_sleeps_and_only_looks_for_gelkak() {
        let mut row = follower();
        assert!(!row.sleep_due(THRESHWACKONATOR, 90_000));
        assert_eq!(destination(THRESHWACKONATOR), Some((6667, 10.)));
        assert_eq!(destination(KERLONIAN), Some((11219, 25.)));
        assert_eq!(destination(GELKAK), None);
    }
}
