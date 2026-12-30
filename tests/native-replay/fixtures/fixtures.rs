use super::peer_call::game_peer_report;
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

/// Reads each key again after each write, so that the comparison finds a held answer that is stale
/// or in another order. `end` is 0 to commit, 1 to fail, 2 to fail after a clear.
#[reducer]
pub fn replay_held(ctx: &ReducerContext, end: u8) -> Result<(), String> {
    let table = ctx.db.game_creature_waypoint();
    let read = || {
        let rows: Vec<_> = (1u64..=5)
            .flat_map(|guid| table.by_creature().filter(guid))
            .collect();
        for id in 1..=rows.iter().map(|row| row.id).max().unwrap_or(0) + 1 {
            table.id().find(id);
        }
        rows
    };
    let row = |creature_guid| CreatureWaypoint {
        id: 0,
        creature_guid,
        ..read().swap_remove(0)
    };
    read();
    table.insert(row(5));
    table.insert(row(1));
    let mut moved = read().swap_remove(0);
    moved.creature_guid = 2;
    moved.x += 1.;
    table.id().update(moved);
    let mut edited = read().pop().unwrap();
    edited.y += 1.;
    table.id().update(edited);
    let mut rows = read();
    table.id().delete(rows[1].id);
    read();
    table.delete(rows.pop().unwrap());
    read();
    table.by_creature().delete(3u64);
    read();
    table.insert(row(3));
    read();
    if end == 2 {
        table.clear();
        read();
    }
    if end == 0 {
        Ok(())
    } else {
        Err("undo the waypoints".into())
    }
}

/// Reads what the rules hold of a saved timer and of an outbox. The Host deletes rows of both.
#[reducer]
pub fn read_finished(ctx: &ReducerContext) {
    for map_id in [0, 1] {
        let visible = crate::transport::visible_on(ctx, map_id, 0).to_vec();
        spacetimedb::trace::record("visible", "Transports", &visible);
    }
    for id in 1..=2u64 {
        let report = ctx.db.game_peer_report().id().find(id).map(|row| row.id);
        spacetimedb::trace::record("report", "Peer Report", &report);
    }
}

/// Makes the next reducer of this thread fail after its last write.
#[unsafe(no_mangle)]
pub extern "C" fn replay_undo() {
    spacetimedb::trace::undo();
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
