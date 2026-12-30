//! Saving Yenniku (stranglethorn_vale.cpp) and Plagued Lands (darkshore.cpp).
use super::{eventai::movement, ignatz::disappear, TickScope};
use crate::{combat, game_world_entity, quest, time, WorldEntity};
use spacetimedb::{table, ReducerContext, Table};

const YENNIKU: u32 = 2530;
const RELEASE: u32 = 3607;
const SAVING_YENNIKU: u32 = 592;
const RABID_BEAR: u32 = 2164;
const TRAPPED_BEAR: u32 = 9439;
pub(super) const CAPTURED_BEAR: u32 = 11836;

#[table(accessor = game_quest_release, name = "volatile_game_quest_release",
    index(accessor = by_last_tick, btree(columns = [last_ms])))]
pub struct QuestRelease {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub last_ms: u64,
    pub expires_ms: u64,
    pub leader: Option<u64>,
    pub leader_ms: u64,
}
crate::outside_table_catalog!(game_quest_release);

impl QuestRelease {
    fn begin(
        unit: &WorldEntity,
        spell: u32,
        caster: &WorldEntity,
        now: u64,
        incomplete: impl FnOnce() -> bool,
    ) -> Option<Self> {
        if unit.dead || unit.is_player() || !caster.is_player() {
            return None;
        }
        let (duration, leader) = match (unit.entry, spell) {
            (YENNIKU, RELEASE) if incomplete() => (60_000, None),
            // Spell 9439 has just one effect (dummy, index 0). Its scripted target is 2164.
            (RABID_BEAR, TRAPPED_BEAR) => (500_000, Some(caster.guid)),
            _ => return None,
        };
        Some(Self {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            last_ms: now,
            expires_ms: now.saturating_add(duration),
            leader,
            leader_ms: 2500,
        })
    }

    fn matches(&self, unit: &WorldEntity) -> bool {
        let entry = if self.leader.is_some() {
            CAPTURED_BEAR
        } else {
            YENNIKU
        };
        !unit.dead && unit.instance_id == self.instance_id && unit.entry == entry
    }

    // Both AI timers expire on strict overrun. Only FollowerAI's range check pauses in combat.
    fn advance(
        &mut self,
        now: u64,
        has_victim: bool,
        leader_in_range: impl FnOnce(u64) -> Option<u64>,
    ) -> bool {
        if now > self.expires_ms {
            return false;
        }
        let diff = now.saturating_sub(self.last_ms);
        self.last_ms = now;
        if let Some(player) = self.leader.filter(|_| !has_victim) {
            if self.leader_ms < diff {
                let Some(leader) = leader_in_range(player) else {
                    return false;
                };
                self.leader = Some(leader);
                self.leader_ms = 300;
            } else {
                self.leader_ms -= diff;
            }
        }
        true
    }
}

pub(super) fn leader_in_range(
    ctx: &ReducerContext,
    follower: &WorldEntity,
    player: u64,
) -> Option<u64> {
    let entities = ctx.db.game_world_entity();
    let local = |u: &WorldEntity| {
        crate::helpers::in_same_partition(u, follower.map_id, follower.instance_id)
    };
    let owner = entities.guid().find(player).filter(local)?;
    let range = 100. + combat::reach::bounding_radius(ctx, follower);
    let near = |u: &WorldEntity| {
        crate::world::distance_sq(ctx, follower, u)
            < (range + combat::reach::bounding_radius(ctx, u)).powi(2)
    };
    if !owner.dead && near(&owner) {
        return Some(player);
    }
    // A nearby member keeps a living leader's follow active. Only death transfers leadership.
    let members = quest::script_group(ctx, player)?
        .into_iter()
        .filter_map(|guid| entities.guid().find(guid));
    group_leader(&owner, members, |u| local(u) && near(u))
}

fn group_leader(
    owner: &WorldEntity,
    mut members: impl Iterator<Item = WorldEntity>,
    nearby: impl Fn(&WorldEntity) -> bool,
) -> Option<u64> {
    let member = members.find(|u| (!owner.dead || !u.dead) && nearby(u))?;
    Some(if owner.dead { member.guid } else { owner.guid })
}

pub(super) fn following(ctx: &ReducerContext, unit: &WorldEntity) -> Option<u64> {
    if unit.entry != CAPTURED_BEAR {
        return None;
    }
    ctx.db
        .game_quest_release()
        .creature_guid()
        .find(unit.guid)
        .filter(|row| row.matches(unit))?
        .leader
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_quest_release().creature_guid().delete(guid);
}

fn set_released(unit: &mut WorldEntity, released: bool) {
    unit.emote_state = if released { 64 } else { 0 }; // EMOTE_STATE_STUN is cosmetic.
    unit.faction_template = if released { 83 } else { 28 };
}

pub(super) fn evade(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry != YENNIKU || unit.dead {
        return;
    }
    if !ctx
        .db
        .game_quest_release()
        .creature_guid()
        .delete(unit.guid)
    {
        return;
    }
    if let Some(mut current) = ctx.db.game_world_entity().guid().find(unit.guid) {
        set_released(&mut current, false);
        current.update(ctx);
    }
}

pub(super) fn spell_hit(ctx: &ReducerContext, target: &WorldEntity, caster: u64, spell: u32) {
    if !matches!(spell, RELEASE | TRAPPED_BEAR) {
        return;
    }
    let rows = ctx.db.game_quest_release();
    if rows.creature_guid().find(target.guid).is_some() {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let Some(player) = entities.guid().find(caster) else {
        return;
    };
    let Some(row) = QuestRelease::begin(target, spell, &player, time::now_ms(ctx), || {
        quest::quest_is_incomplete(ctx, caster, SAVING_YENNIKU)
    }) else {
        return;
    };
    let guid = target.guid;
    if row.leader.is_some() {
        if super::eventai::mobility::script_update_entry(ctx, guid, CAPTURED_BEAR).is_err() {
            return;
        }
        quest::credit_kill(ctx, caster, CAPTURED_BEAR, guid);
        combat::swing::evade_one(ctx, guid);
        movement::end_return(ctx, guid);
    } else {
        if target.in_combat() {
            combat::engage::script_combat_stop(ctx, target);
        } else {
            // DeleteThreatList is unconditional even if CombatStop has nothing to do.
            use crate::game_threat;
            ctx.db.game_threat().by_creature().delete(guid);
            crate::threat::clear_taunt_lock(ctx, guid);
        }
        let Some(mut current) = entities.guid().find(guid) else {
            return;
        };
        set_released(&mut current, true);
        current.update(ctx);
    }
    rows.insert(row);
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_quest_release();
    let due: Vec<_> = rows
        .by_last_tick()
        .filter(..now)
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|u| row.matches(u))
        else {
            forget(ctx, guid);
            continue;
        };
        if !row.advance(now, unit.target_guid != 0, |player| {
            leader_in_range(ctx, &unit, player)
        }) {
            if row.leader.is_some() {
                disappear(ctx, guid);
            } else {
                combat::swing::evade_one(ctx, guid);
            }
            continue;
        }
        if row.leader.is_some() && unit.target_guid == 0 && movement::returning_home(ctx, guid) {
            movement::end_return(ctx, guid);
        }
        rows.creature_guid().update(row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actors(entry: u32) -> (WorldEntity, WorldEntity) {
        let mut unit = crate::helpers::tests::entity(1, 0, 7, 341, 341);
        unit.entry = entry;
        let mut player = crate::helpers::tests::entity(2, 0, 7, 341, 341);
        player.type_mask |= lyracore_shared::constants::type_mask::PLAYER_BIT;
        (unit, player)
    }

    #[test]
    fn only_a_player_with_saving_yenniku_incomplete_can_release_him() {
        let (mut unit, player) = actors(YENNIKU);
        assert!(QuestRelease::begin(&unit, RELEASE, &unit, 0, || true).is_none());
        assert!(QuestRelease::begin(&unit, RELEASE, &player, 0, || false).is_none());
        assert!(QuestRelease::begin(&unit, TRAPPED_BEAR, &player, 0, || true).is_none());
        let mut row = QuestRelease::begin(&unit, RELEASE, &player, 10, || true).unwrap();
        let flags = unit.unit_flags;
        set_released(&mut unit, true);
        assert_eq!(
            (unit.faction_template, unit.emote_state, unit.unit_flags),
            (83, 64, flags)
        );
        assert!(row.advance(60_010, false, |_| unreachable!()));
        assert!(!row.advance(60_011, true, |_| unreachable!()));
        set_released(&mut unit, false);
        assert_eq!((unit.faction_template, unit.emote_state), (28, 0));
        unit.dead = true;
        assert!(!row.matches(&unit));
        assert!(QuestRelease::begin(&unit, RELEASE, &player, 0, || true).is_none());
    }

    #[test]
    fn capture_requires_the_wild_target_and_no_quest_check_and_expires_even_in_combat() {
        let (mut bear, player) = actors(RABID_BEAR);
        let mut row =
            QuestRelease::begin(&bear, TRAPPED_BEAR, &player, 5, || unreachable!()).unwrap();
        assert!(!row.matches(&bear));
        bear.entry = CAPTURED_BEAR;
        assert!(row.matches(&bear));
        assert!(QuestRelease::begin(&bear, TRAPPED_BEAR, &player, 5, || true).is_none());
        assert!(row.advance(500_005, true, |_| unreachable!()));
        assert!(!row.advance(500_006, true, |_| unreachable!()));
        bear.instance_id += 1;
        assert!(!row.matches(&bear));
    }

    #[test]
    fn a_dead_leader_is_replaced_by_the_first_living_member_in_range() {
        let (bear, mut owner) = actors(RABID_BEAR);
        let mut row =
            QuestRelease::begin(&bear, TRAPPED_BEAR, &owner, 0, || unreachable!()).unwrap();
        let members = || {
            (3..=6).map(|guid| {
                let mut member = actors(RABID_BEAR).1;
                member.guid = guid;
                member.dead = guid == 3;
                member
            })
        };
        let nearby = |unit: &WorldEntity| unit.guid != 4;
        assert_eq!(group_leader(&owner, members(), nearby), Some(owner.guid));
        owner.dead = true;
        assert_eq!(group_leader(&owner, members().take(2), nearby), None);
        assert!(row.advance(2501, false, |_| group_leader(&owner, members(), nearby)));
        assert_eq!(row.leader, Some(5));
        assert!(row.advance(2802, false, |leader| {
            assert_eq!(leader, 5);
            Some(leader)
        }));
    }

    #[test]
    fn follower_checks_pause_then_transfer_or_abort_on_strict_overrun() {
        let (bear, player) = actors(RABID_BEAR);
        let mut row =
            QuestRelease::begin(&bear, TRAPPED_BEAR, &player, 0, || unreachable!()).unwrap();
        assert!(row.advance(1000, true, |_| unreachable!()));
        assert!(row.advance(3500, false, |_| unreachable!()));
        assert!(row.advance(3501, false, |guid| {
            assert_eq!(guid, player.guid);
            Some(3)
        }));
        assert_eq!(row.leader, Some(3));
        assert!(row.advance(3801, false, |_| unreachable!()));
        assert!(!row.advance(3802, false, |_| None));
    }
}
