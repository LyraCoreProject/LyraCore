//! vMaNGOS d9173eca instance_blackrock_spire.cpp:766-788,853-879.
//! Membership is fixed when the first player enters UBRS.
use super::MAP;
use crate::encounter::{
    conditions::key, get_encounter_state, upsert_state_row, ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS,
    ENCOUNTER_NOT_STARTED,
};
use crate::{game_gameobject, game_gameobject_template, game_world_entity};
use spacetimedb::{table, ReducerContext, Table};

pub(crate) const EVENT: u32 = key(MAP, 0);
pub(crate) const DOOR: u32 = 175244;

#[derive(spacetimedb::SpacetimeType)]
pub struct RuneRoom {
    pub rune: u64,
    pub guards: Vec<u64>,
}

#[table(accessor = game_spire_rooms, name = "volatile_game_spire_rooms")]
pub struct SpireRooms {
    #[primary_key]
    pub instance: u64,
    pub rooms: Vec<RuneRoom>,
}
crate::outside_table_catalog!(game_spire_rooms);

pub(crate) fn enter(ctx: &ReducerContext, instance: u64) {
    let rows = ctx.db.game_spire_rooms();
    if get_encounter_state(ctx, instance, EVENT) != ENCOUNTER_NOT_STARTED {
        return;
    }
    let mut rooms = Vec::new();
    for entry in 175194u32..=175200 {
        for rune in ctx
            .db
            .game_gameobject()
            .by_template_scope()
            .filter((entry, MAP, instance))
        {
            let mut guards = Vec::new();
            for kind in [9818u32, 9819] {
                for guard in ctx.db.game_world_entity().by_entry().filter(kind) {
                    if guard.map_id != MAP || guard.instance_id != instance || guard.dead {
                        continue;
                    }
                    let p = crate::world::position(ctx, &guard);
                    let distance = (p.x - rune.x).hypot(p.y - rune.y).hypot(p.z - rune.z);
                    if distance < 10.0 + 0.389 + crate::combat::reach::bounding_radius(ctx, &guard)
                    {
                        guards.push(guard.guid);
                    }
                }
            }
            rooms.push(RuneRoom {
                rune: rune.guid,
                guards,
            });
        }
    }
    rows.insert(SpireRooms { instance, rooms });
    upsert_state_row(ctx, instance, EVENT, ENCOUNTER_IN_PROGRESS, 1);
}

fn cleared(rooms: &mut Vec<RuneRoom>, guard: u64) -> Vec<u64> {
    let mut runes = Vec::new();
    rooms.retain_mut(|room| {
        room.guards.retain(|&id| id != guard);
        if room.guards.is_empty() {
            runes.push(room.rune);
            false
        } else {
            true
        }
    });
    runes
}

pub(crate) fn remove_guard(ctx: &ReducerContext, instance: u64, guard: u64) {
    let rows = ctx.db.game_spire_rooms();
    let Some(mut state) = rows.instance().find(instance) else {
        return;
    };
    let mut activate = cleared(&mut state.rooms, guard);
    if state.rooms.is_empty() {
        activate.extend(
            ctx.db
                .game_gameobject()
                .by_template_scope()
                .filter((DOOR, MAP, instance))
                .map(|door| door.guid),
        );
        rows.instance().delete(instance);
        upsert_state_row(ctx, instance, EVENT, ENCOUNTER_DONE, 3);
    } else {
        rows.instance().update(state);
    }
    for id in activate {
        if let Some(go) = ctx
            .db
            .game_gameobject()
            .guid()
            .find(id)
            .filter(|go| go.instance_id == instance)
        {
            if let Some(template) = ctx
                .db
                .game_gameobject_template()
                .entry()
                .find(go.template_entry)
            {
                crate::gameobject::use_door_or_button(ctx, go, &template);
            }
        }
    }
}

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_spire_rooms().instance().delete(instance);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn veteran_death_releases_its_own_room_only_once() {
        let mut rooms = vec![RuneRoom {
            rune: 3,
            guards: vec![44, 55],
        }];
        assert!(cleared(&mut rooms, 44).is_empty());
        assert!(cleared(&mut rooms, 44).is_empty());
        assert_eq!(cleared(&mut rooms, 55), [3]);
        assert!(cleared(&mut rooms, 55).is_empty());
    }

    #[test]
    fn a_guard_can_hold_two_runes_and_each_fires_once() {
        let mut rooms = vec![
            RuneRoom {
                rune: 1,
                guards: vec![7, 8],
            },
            RuneRoom {
                rune: 2,
                guards: vec![7],
            },
        ];
        assert_eq!(cleared(&mut rooms, 7), [2]);
        assert!(cleared(&mut rooms, 7).is_empty());
        assert_eq!(cleared(&mut rooms, 8), [1]);
        assert!(rooms.is_empty());
    }
}
