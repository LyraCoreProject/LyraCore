//! instance_dire_maul::OnCreatureDeath and SetData. The sixth tier is
//! available when all five bosses survive until Mizzle reveals the chest.
use super::*;
use crate::creatures::eventai::{self, HomePose, HomePosition, MovementOperation};
use lyracore_shared::constants::npc_flags::GOSSIP;

pub(crate) const MIZZLE: u32 = 14353;
pub(crate) const TRIBUTE: u32 = key(DIRE_MAUL, 6);
const CHEST: u64 = lyracore_package_delta::packed_gameobject_spawn_guid(396409);
const HOME: HomePose = HomePose {
    x: 816.30f32.to_bits(),
    y: 481.80f32.to_bits(),
    z: 37.30f32.to_bits(),
    facing: 3.170f32.to_bits(),
};

#[derive(Default)]
struct Tribute {
    deaths: u32,
    done: bool,
}

impl Tribute {
    fn read(ctx: &ReducerContext, instance: u64) -> Self {
        crate::encounter::state_row(ctx, instance, TRIBUTE)
            .map(|row| Self {
                deaths: row.payload,
                done: row.state == ENCOUNTER_DONE,
            })
            .unwrap_or_default()
    }

    fn field(&self, field: u32) -> Option<u32> {
        match field {
            // SPECIAL writes IN_PROGRESS recursively, then stores SPECIAL itself.
            6 if self.done => Some(3),
            6 if self.deaths != 0 => Some(4),
            6 => Some(0),
            15 if self.done => Some(6u32.saturating_sub(self.deaths)),
            15 => Some(6),
            _ => None,
        }
    }

    /// Returns whether the slain boss protests and forfeits body loot.
    fn guard_died(&mut self, entry: u32) -> bool {
        if self.done {
            return protests_betrayal(entry);
        }
        self.deaths = self.deaths.saturating_add(1);
        false
    }
}

pub(crate) fn data(ctx: &ReducerContext, instance: u64, field: u32) -> Option<u32> {
    if instance == 0 || !crate::instance::run_is_live(ctx, instance, DIRE_MAUL) {
        return None;
    }
    Tribute::read(ctx, instance).field(field)
}

pub(crate) fn guard(entry: u32) -> bool {
    entry == CHORUSH || protests_betrayal(entry)
}

fn protests_betrayal(entry: u32) -> bool {
    matches!(entry, 14321 | 14323 | 14325 | 14326)
}

// JustDied clears the loot recipient before body loot is generated. Keep kill
// credit intact and leave Cho'Rush's loot alone.
pub(crate) fn forfeits_loot(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    unit.map_id == DIRE_MAUL
        && protests_betrayal(unit.entry)
        && data(ctx, unit.instance_id, 6) == Some(3)
}

pub(crate) fn died(ctx: &ReducerContext, unit: WorldEntity) {
    let instance = unit.instance_id;
    if unit.entry == 14326 {
        upsert_state_row(ctx, instance, MOLDAR, ENCOUNTER_DONE, 0);
    }
    let mut tribute = Tribute::read(ctx, instance);
    if tribute.guard_died(unit.entry) {
        let _ = crate::chat::apply_send_chat_to(
            ctx,
            unit,
            0,
            crate::chat::CHAT_SAY,
            0,
            "Why... Boss.. betray.. us...?".into(),
        );
    } else if !tribute.done {
        upsert_state_row(
            ctx,
            instance,
            TRIBUTE,
            ENCOUNTER_IN_PROGRESS,
            tribute.deaths,
        );
    }
}

pub(crate) fn complete(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    let mizzle = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| {
            u.entry == MIZZLE
                && u.map_id == DIRE_MAUL
                && !u.dead
                && u.npc_flags & GOSSIP != 0
                && u.instance_id != 0
                && crate::instance::run_is_live(ctx, u.instance_id, DIRE_MAUL)
        })
        .ok_or_else(|| "Mizzle is unavailable".to_string())?;
    let instance = mizzle.instance_id;
    let tribute = Tribute::read(ctx, instance);
    if !tribute.done {
        crate::gameobject::summon_from_relay(ctx, (DIRE_MAUL, instance), CHEST, 60)?;
        upsert_state_row(ctx, instance, TRIBUTE, ENCOUNTER_DONE, tribute.deaths);
    }
    Ok(())
}

pub(crate) fn observer_created(ctx: &ReducerContext, unit: &WorldEntity) {
    let class = key(DIRE_MAUL, 9);
    if crate::encounter::state_row(ctx, unit.instance_id, class).is_none() {
        upsert_state_row(
            ctx,
            unit.instance_id,
            class,
            ENCOUNTER_DONE,
            1 + ctx.random::<u32>() % 3,
        );
    }
    if Tribute::read(ctx, unit.instance_id).done {
        let _ = apply_relay_faction(ctx, unit.guid, 35, false);
        let _ = crate::creatures::presentation::apply_relay_stand_state(ctx, unit.guid, 1);
    }
}

pub(super) fn summoned(ctx: &ReducerContext, guid: u64) {
    if eventai::movement::apply(
        ctx,
        guid,
        eventai::current_definition_revision(ctx, guid),
        MovementOperation::SetHome(HomePosition::Provided(HOME)),
    ) {
        eventai::edges::await_arrival(ctx, guid, None);
        if let Some(mizzle) = ctx.db.game_world_entity().guid().find(guid) {
            dialogue::say(ctx, mizzle, 9348);
        }
    }
}

pub(crate) fn arrived(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.dead
        || unit.npc_flags & GOSSIP != 0
        || !crate::instance::run_is_live(ctx, unit.instance_id, DIRE_MAUL)
    {
        return;
    }
    // Mizzle's template has no NPC flags. Its options live on the menu profile.
    if let Err(error) = crate::creatures::set_creature_gossip_menu(ctx, unit.guid, 5708) {
        spacetimedb::log::warn!("Mizzle: {error}");
        return;
    }
    if let Some(mut mizzle) = ctx.db.game_world_entity().guid().find(unit.guid) {
        mizzle.turn(f32::from_bits(HOME.facing));
        mizzle.npc_flags |= GOSSIP;
        dialogue::say(ctx, mizzle.update(ctx), 9411);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::condition::{
        evaluate, Condition, ConditionFacts, ConditionKind, Subject, SubjectFacts,
    };

    #[test]
    fn tribute_freezes_each_loot_tier_at_mizzles_gossip() {
        let mut run = Tribute::default();
        assert_eq!(run.field(6), Some(0));
        for (i, entry) in [14326, 14321, 14323, 14325, CHORUSH]
            .into_iter()
            .enumerate()
        {
            assert!(guard(entry));
            assert_eq!(run.field(15), Some(6));
            let mut finished = Tribute { done: true, ..run };
            assert_eq!(finished.field(6), Some(3));
            assert_eq!(finished.field(15), Some(6 - i as u32));
            finished.guard_died(entry);
            assert_eq!(finished.field(15), Some(6 - i as u32));
            assert!(!run.guard_died(entry));
            assert_eq!(run.field(6), Some(4));
        }
        run.done = true;
        assert_eq!(run.field(15), Some(1));
    }

    #[test]
    fn only_guards_and_kromcrush_protest_betrayal() {
        let mut run = Tribute {
            done: true,
            ..Default::default()
        };
        for entry in [14321, 14323, 14325, 14326] {
            assert!(run.guard_died(entry));
        }
        assert!(!run.guard_died(CHORUSH));
        assert!(!guard(MIZZLE));
        assert!(!guard(11501));
    }

    impl ConditionFacts for Tribute {
        fn subject(&mut self, _: Subject) -> Option<SubjectFacts> {
            None
        }
        fn map_id(&mut self) -> Option<u32> {
            Some(DIRE_MAUL)
        }
        fn instance_data(&mut self, _: Subject, field: u32) -> Option<u32> {
            self.field(field)
        }
    }

    #[test]
    fn mizzles_condition_closes_once_and_chest_references_accumulate() {
        let conditions = |id| {
            let (values, flags) = match id {
                5740 => ([6, 3, 0, 0], 1),
                1600..=1604 => ([15, 1606 - id, 1, 0], 0),
                1605 => ([15, 1, 0, 0], 0),
                _ => return None,
            };
            Some(Condition {
                kind: ConditionKind::InstanceData,
                values,
                flags,
            })
        };
        for deaths in 0..=5 {
            let mut run = Tribute {
                deaths,
                done: false,
            };
            assert_eq!(evaluate(5740, &mut run, conditions), Ok(true));
            run.done = true;
            assert_eq!(evaluate(5740, &mut run, conditions), Ok(false));
            for id in 1600..=1604 {
                assert_eq!(evaluate(id, &mut run, conditions), Ok(id >= 1600 + deaths));
            }
            assert_eq!(evaluate(1605, &mut run, conditions), Ok(deaths == 5));
        }
    }
}
