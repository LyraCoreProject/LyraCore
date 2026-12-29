use crate::creatures::tick::game_creature_tick_cursor;
use crate::{CreatureWaypoint, game_creature_waypoint};
use spacetimedb::{ReducerContext, Table, reducer};

#[reducer]
pub fn replay_waypoints(ctx: &ReducerContext) {
    for creature_guid in [3, 1, 1, 2] {
        ctx.db.game_creature_waypoint().insert(CreatureWaypoint {
            id: 0,
            creature_guid,
            x: 1.,
            y: 2.,
            z: 3.,
            wait_ms: 0,
            orientation: 0.,
            wander_yd: 0.,
            script_id: 0,
            source_point: 0,
        });
    }
}

#[reducer]
pub fn replay_delete(ctx: &ReducerContext, rollback: bool) -> Result<(), String> {
    let table = ctx.db.game_creature_waypoint();
    let _: Vec<_> = table.by_creature().filter(1u64..=3).collect();
    table.by_creature().delete(1u64..=1);
    table.clear();
    if rollback {
        super::send_raw(ctx, ctx.connection_id().unwrap(), 1, vec![1], false);
        let cursors = ctx.db.game_creature_tick_cursor();
        let mut cursor = cursors.id().find(0).unwrap();
        cursor.tick += 1;
        cursors.id().update(cursor);
        return Err("roll back the patrol and packet".into());
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn replay_trace() {
    #[link(wasm_import_module = "replay")]
    unsafe extern "C" {
        fn trace(ptr: *const u8, len: usize);
    }
    let bytes = spacetimedb::trace::take();
    // The replay import copies the slice before returning.
    unsafe { trace(bytes.as_ptr(), bytes.len()) }
}

#[cfg(not(target_arch = "wasm32"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn replay_trace(sink: spacetimedb::native::abi::Sink) -> u32 {
    let bytes = spacetimedb::trace::take();
    unsafe { (sink.write)(sink.ctx, bytes.as_slice().into()) }
}
