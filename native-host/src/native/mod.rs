mod actor;
mod additive;
mod callbacks;
mod commit_order;
pub mod convert;
pub mod damage;
mod idc;
pub mod idle;
mod loader;
pub mod log_lines;
pub mod publish;
pub(crate) mod query;
pub mod reload;
mod subscription;
mod timers;
mod tx;
mod unsaved;
pub mod watchdog;
mod world_call;

#[cfg(test)]
mod tests;

pub(crate) use actor::executed;
pub use actor::{Actor, Instance, Writer};
pub use callbacks::in_callback;
pub use commit_order::CommitOrder;
pub use loader::Image;
pub(crate) use subscription::LiveReader;
pub use subscription::{EncodedRows, LiveCommit, LiveRows, live_commits};
pub(crate) use tx::Prepared;
pub use world_call::WorldReducer;
pub(in crate::host) use world_call::{WorldReducers, world_reducers};

/// Starts the thread of the small jobs. A log that nobody reads must not stop it.
pub fn start_jobs() -> std::io::Result<()> {
    spacetimedb_engine::jobs::start(|| log_lines::queue(true))
}

/// From now on a panic ends the process, on any thread. Only the callbacks of native rules catch their own.
pub fn end_on_panic() {
    let print = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        print(panic);
        if !in_callback() {
            log_lines::finish();
            std::process::exit(1);
        }
    }));
}
