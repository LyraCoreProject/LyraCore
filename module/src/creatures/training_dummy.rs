//! custom_creatures.cpp npc_training_dummyAI tracks actual hits independently of threat.
use super::TickScope;
use crate::game_creature_template;
use crate::{combat, game_melee_attack, game_world_entity, threat, time, WorldEntity};
pub(super) fn matches_template(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    unit.has_trait(lyracore_shared::constants::creature_traits::SESSILE)
        && ctx
            .db
            .game_creature_template()
            .entry()
            .find(unit.entry)
            .is_some_and(|t| t.training_dummy)
}
use spacetimedb::{table, ReducerContext, SpacetimeType, Table};

const CHECK_MS: u64 = 15_000;

#[derive(SpacetimeType)]
pub struct DummyHit {
    source: u64,
    second: u64,
}

#[table(
    accessor = game_training_dummy,
    name = "volatile_game_training_dummy",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct TrainingDummy {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub hits: Vec<DummyHit>,
}
crate::outside_table_catalog!(game_training_dummy);

impl TrainingDummy {
    fn record(&mut self, source: u64, second: u64) {
        if let Some(hit) = self.hits.iter_mut().find(|hit| hit.source == source) {
            hit.second = second;
        } else {
            self.hits.push(DummyHit { source, second });
        }
    }

    fn check(
        &mut self,
        now: u64,
        mut present: impl FnMut(u64) -> bool,
        mut remove: impl FnMut(u64),
    ) {
        if now < self.due_ms {
            return;
        }
        self.hits.retain(|hit| {
            if !present(hit.source) {
                return false;
            }
            if hit.second + 10 < now / 1000 {
                remove(hit.source);
                return false;
            }
            true
        });
        self.due_ms = now + CHECK_MS;
    }
}

pub(crate) fn engage(ctx: &ReducerContext, unit: &WorldEntity) {
    if !matches_template(ctx, unit) {
        return;
    }
    let rows = ctx.db.game_training_dummy();
    if let Some(mut row) = rows.creature_guid().find(unit.guid) {
        // SpellHit can precede the first combat flag. Only time in combat counts.
        row.due_ms = time::now_ms(ctx) + CHECK_MS;
        rows.creature_guid().update(row);
    } else {
        rows.insert(TrainingDummy {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            due_ms: time::now_ms(ctx) + CHECK_MS,
            hits: vec![],
        });
    }
}

pub(crate) fn hit(ctx: &ReducerContext, unit: &WorldEntity, source: u64) {
    if unit.is_player()
        || !matches_template(ctx, unit)
        || ctx.db.game_world_entity().guid().find(source).is_none()
    {
        return;
    }
    let rows = ctx.db.game_training_dummy();
    if let Some(mut row) = rows.creature_guid().find(unit.guid) {
        row.record(source, time::now_secs(ctx));
        rows.creature_guid().update(row);
    } else {
        rows.insert(TrainingDummy {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            due_ms: time::now_ms(ctx) + CHECK_MS,
            hits: vec![DummyHit {
                source,
                second: time::now_secs(ctx),
            }],
        });
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_training_dummy().creature_guid().delete(guid);
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_training_dummy();
    let units = ctx.db.game_world_entity();
    let due: Vec<_> = rows
        .by_due()
        .filter(..=now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let Some(dummy) = units.guid().find(guid).filter(|u| !u.dead && u.in_combat()) else {
            forget(ctx, guid);
            continue;
        };
        row.check(
            now,
            |source| {
                units.guid().find(source).is_some_and(|u| {
                    crate::helpers::in_same_partition(&u, dummy.map_id, dummy.instance_id)
                })
            },
            |source| {
                if ctx
                    .db
                    .game_melee_attack()
                    .attacker_guid()
                    .find(source)
                    .is_some_and(|attack| attack.target_guid == guid)
                {
                    crate::MeleeAttack::delete(ctx, source);
                }
                threat::scale_selected_threat(
                    ctx,
                    threat::ScaleSelectedThreat {
                        creature_guid: guid,
                        source_guid: source,
                        percent: -101,
                    },
                );
            },
        );
        if threat::threat_list_len(ctx, guid) == 0 {
            forget(ctx, guid);
            combat::swing::evade(ctx, guid);
        } else {
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dummy_checks_every_fifteen_seconds_and_expires_only_hits_older_than_ten() {
        let mut row = TrainingDummy {
            creature_guid: 1,
            instance_id: 0,
            due_ms: CHECK_MS,
            hits: vec![],
        };
        row.record(2, 0);
        row.record(3, 4);
        row.record(4, 0);
        row.record(2, 5);
        row.check(14_999, |_| panic!(), |_| panic!());
        let mut dropped = vec![];
        row.check(15_999, |id| id != 4, |id| dropped.push(id));
        assert_eq!(dropped, [3]);
        assert_eq!(row.due_ms, 30_999);
        assert_eq!(row.hits.len(), 1);
        row.check(30_999, |_| true, |id| dropped.push(id));
        assert_eq!(dropped, [3, 2]);
        assert!(row.hits.is_empty());
    }
}
