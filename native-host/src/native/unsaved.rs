//! The short end of a call that saves no row, if nobody but the reader of this process needs its live rows.
//!
//! The transaction is open during the call, so nobody else changes a saved row. A call that needs more goes on
//! with the same transaction, to the commit of all other calls.

use super::{Instance, tx::Prepared};
use crate::host::wasm_common::module_host_actor::{ExecutionError, ReducerOp};
use crate::subscription::module_subscription_actor::ModuleSubscriptions;
use anyhow::Result;
use bytes::Bytes;
use spacetimedb_datastore::locking_tx_datastore::MutTxId;
use spacetimedb_durability::TxOffset;
use spacetimedb_lib::ConnectionId;
use spacetimedb_schema::reducer_name::ReducerName;
use std::time::Duration;

/// A call that needs more than the short end.
pub(crate) struct Unfinished {
    pub tx: MutTxId,
    pub result: Result<Option<Bytes>, ExecutionError>,
    pub duration: Duration,
    /// What [`Instance::prepare`] said, if the call came that far.
    pub prepared: Option<Result<Prepared>>,
}

impl Instance {
    pub(crate) fn call_unsaved(
        &mut self,
        tx: MutTxId,
        op: ReducerOp<'_>,
        subscriptions: &ModuleSubscriptions,
    ) -> Result<(TxOffset, Duration), Unfinished> {
        let caller = Some(*op.caller_connection_id).filter(|id| *id != ConnectionId::ZERO);
        let name: &ReducerName = op.name;
        let mut slot = self.env.tx.clone();
        slot.clear_timers();
        let (tx, (result, duration)) = slot.set(tx, || self.run(op));
        let mut prepared = None;
        if matches!(result, Ok(None)) && tx.saves_nothing() {
            match self.prepare() {
                Ok(live) if live.only_for_the_reader() => {
                    let offset = subscriptions.end_unsaved(caller, name, tx, self, live);
                    return Ok((offset, duration));
                }
                other => prepared = Some(other),
            }
        }
        Err(Unfinished {
            tx,
            result,
            duration,
            prepared,
        })
    }
}
