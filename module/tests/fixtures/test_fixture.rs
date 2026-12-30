use crate::remote_bindings::peer as remote;
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table};

#[table(accessor = pkg_test_fixture_log)]
pub struct Log {
    #[primary_key]
    pub id: u32,
}

#[table(accessor = pkg_test_fixture_timer, scheduled(test_fixture_fire))]
pub struct Timer {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
}

/// The Host refuses to clear an outbox table, even one without rows.
#[table(accessor = pkg_test_fixture_message, outbox(remote::idc_realm_instance_entry))]
pub struct Message {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub request: Vec<u8>,
}

#[reducer]
pub fn test_fixture_fire(ctx: &ReducerContext, _timer: Timer) {
    ctx.db.pkg_test_fixture_log().insert(Log { id: 1000 });
}

#[reducer]
pub fn test_fixture_fill(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    ctx.db.pkg_test_fixture_log().insert(Log { id: 7 });
    let hour = std::time::Duration::from_secs(3600);
    ctx.db.pkg_test_fixture_timer().insert(Timer {
        scheduled_id: 0,
        scheduled_at: (ctx.timestamp + hour).into(),
    });
    Ok(())
}
