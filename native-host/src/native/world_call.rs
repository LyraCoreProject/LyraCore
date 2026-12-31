//! The calls of the world sockets. This way has no code for other modules, so its future is small.
//!
//! It checks less than the way of all other clients, so it takes no name, only a [`WorldReducer`].

use super::Actor;
use crate::client::{ClientActorId, ClientConnection};
use crate::host::module_host::{CallReducerParams, ModuleHost};
use crate::host::{ArgsTuple, NoSuchModule, ReducerCallError, ReducerCallResult, ReducerId};
use anyhow::{Context, Result};
use bytes::Bytes;
use enum_map::{Enum, EnumMap};
use spacetimedb_lib::{Timestamp, bsatn, ser::Serialize};
use spacetimedb_schema::def::ModuleDef;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Enum)]
pub enum WorldReducer {
    LogonOpen,
    LogonReceive,
    Open,
    Peer,
    Receive,
    Motion,
    Reply,
    Adopt,
}

impl WorldReducer {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::LogonOpen => "native_logon_open",
            Self::LogonReceive => "native_logon_receive",
            Self::Open => "native_world_open",
            Self::Peer => "native_world_peer",
            Self::Receive => "native_world_receive",
            Self::Motion => "native_world_motion",
            Self::Reply => "native_world_reply",
            Self::Adopt => "native_world_adopt",
        }
    }
}

/// Those that a Module has and that a client may call.
pub(in crate::host) type WorldReducers = EnumMap<WorldReducer, Option<ReducerId>>;

pub(in crate::host) fn world_reducers(def: &ModuleDef) -> WorldReducers {
    EnumMap::from_fn(|reducer: WorldReducer| {
        let (id, reducer) = def.reducer_by_name(reducer.name())?;
        reducer.lifecycle.is_none().then_some(id)
    })
}

impl ClientConnection {
    /// The arguments must match the order and the BSATN layout of the reducer's parameters. The rules
    /// refuse only what does not decode or leaves bytes over.
    pub async fn call_world(
        &self,
        reducer: WorldReducer,
        args: &impl Serialize,
    ) -> Result<ReducerCallResult> {
        let mut bytes = Vec::with_capacity(bsatn::to_len(args)?);
        bsatn::to_writer(&mut bytes, args)?;
        self.module()
            .call_world(self.id, reducer, bytes.into())
            .await
            .context(reducer.name())
    }
}

impl ModuleHost {
    pub(super) async fn call_world(
        &self,
        caller: ClientActorId,
        reducer: WorldReducer,
        args: Bytes,
    ) -> Result<ReducerCallResult, ReducerCallError> {
        let info = self.info.clone();
        let reducer_id = info.world_reducers[reducer].ok_or(ReducerCallError::NoSuchReducer)?;
        self.guard_closed()?;
        let actor: &Actor = self.native_actor().ok_or(NoSuchModule)?;
        let params = CallReducerParams {
            timestamp: Timestamp::now(),
            caller_identity: caller.identity,
            caller_connection_id: caller.connection_id,
            client: None,
            request_id: Some(0),
            timer: Some(Instant::now()),
            reducer_id,
            args: ArgsTuple::undecoded(args),
        };
        let waiting = self.start_call_timer(reducer.name());
        scopeguard::defer_on_unwind! { (self.on_panic)() }
        actor
            .run(move |rules| {
                drop(waiting);
                let params = rules.rebind(&info, params)?;
                Ok(rules.call_reducer(params))
            })
            .await?
    }
}
