//! vmangos d9173eca instance_razorfen_downs.cpp::SetData(DATA_GONG_WAVES).
//! World Source 46417908 EventAI 734901 and 735101 increment on death.
use spacetimedb::ReducerContext;

use super::{game_gameobject, GameObject};
use crate::creatures::{
    eventai::mobility::{place_object_summon, SummonDespawn},
    leg::ScriptedMove,
    SummonLocation,
};
use crate::encounter::{get_encounter_data, set_encounter_data};

const MAP: u32 = 129;
const GONG: u32 = 148917;
const FIEND: u32 = 7349;
const REAVER: u32 = 7351;
const TUTEN_KASH: u32 = 7355;

fn wave(count: u32) -> Option<(u32, u32)> {
    match count {
        0 => Some((FIEND, 8)),
        9 => Some((REAVER, 4)),
        14 => Some((TUTEN_KASH, 1)),
        _ => None,
    }
}

fn after_death(count: u32, entry: u32) -> Option<u32> {
    match (count, entry) {
        (1..=8, FIEND) | (10..=13, REAVER) => Some(count + 1),
        _ => None,
    }
}

fn is_gong(go: &GameObject) -> bool {
    go.template_entry == GONG && go.map_id == MAP && go.instance_id != 0
}

pub(crate) fn locked(ctx: &ReducerContext, go: &GameObject) -> bool {
    is_gong(go) && wave(get_encounter_data(ctx, go.instance_id, GONG)).is_none()
}

fn offset(ctx: &ReducerContext) -> f32 {
    (ctx.random::<u32>() % 11) as f32 - 5.0
}

pub(super) fn use_gong(ctx: &ReducerContext, go: &GameObject) -> Result<bool, String> {
    if !is_gong(go) {
        return Ok(false);
    }
    let instance = go.instance_id;
    if !crate::instance::run_is_live(ctx, instance, MAP) {
        return Ok(true);
    }
    let count = get_encounter_data(ctx, instance, GONG);
    let Some((entry, size)) = wave(count) else {
        return Ok(true);
    };
    set_encounter_data(ctx, instance, GONG, count + 1)?;
    crate::native::object::flags_changed(ctx, go);
    for index in 0..size {
        let (mut x, mut y, z) = if index % 2 == 0 {
            (2502.635, 844.14, 46.896)
        } else {
            (2546.33, 887.455, 47.69)
        };
        if index != 0 {
            x += offset(ctx);
            y += offset(ctx);
        }
        let guid = place_object_summon(
            ctx,
            go,
            entry,
            SummonLocation {
                x,
                y,
                z,
                orientation: 0.633,
                lifetime_ms: 0,
                despawn: SummonDespawn::WithCorpse,
            },
        )?;
        let movement = ScriptedMove {
            to: (2533.479 + offset(ctx), 870.02 + offset(ctx), 47.678),
            run: true,
            travel_ms: 0,
            pathfinding: true,
            inform_point: Some(0),
        };
        if let Err(error) = movement.start(ctx, guid) {
            spacetimedb::log::warn!("Razorfen Downs gong summon {guid}: {error}");
        }
    }
    Ok(true)
}

pub(crate) fn died(ctx: &ReducerContext, instance: u64, entry: u32) {
    if !matches!(entry, FIEND | REAVER)
        || instance == 0
        || !crate::instance::run_is_live(ctx, instance, MAP)
    {
        return;
    }
    let Some(next) = after_death(get_encounter_data(ctx, instance, GONG), entry) else {
        return;
    };
    set_encounter_data(ctx, instance, GONG, next).expect("gong entry is outside reserved IDs");
    if wave(next).is_some() {
        for go in ctx
            .db
            .game_gameobject()
            .by_template_scope()
            .filter((GONG, MAP, instance))
        {
            crate::native::object::flags_changed(ctx, &go);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gong_reopens_only_after_eight_fiends_then_four_reavers() {
        let mut count = 0;
        for (entry, size, ready) in [(7349, 8, 9), (7351, 4, 14)] {
            assert_eq!(wave(count), Some((entry, size)));
            assert_eq!(after_death(count, entry), None);
            count += 1;
            for _ in 0..size {
                assert_eq!(wave(count), None);
                assert_eq!(
                    after_death(count, if entry == FIEND { REAVER } else { FIEND }),
                    None
                );
                count = after_death(count, entry).unwrap();
            }
            assert_eq!(count, ready);
        }
        assert_eq!(wave(count), Some((7355, 1)));
        assert_eq!(wave(count + 1), None);
        for entry in [FIEND, REAVER, TUTEN_KASH] {
            assert_eq!(after_death(count + 1, entry), None);
        }
    }
}
