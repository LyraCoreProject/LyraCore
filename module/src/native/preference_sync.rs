//! The Realm owns global preferences. A World inherits them at entry and on Transfer,
//! and writes through while it holds the World Session.

use lyracore_protocol::codec;
use spacetimedb::{sats::bsatn, table, ConnectionId, ReducerContext, SpacetimeType, Table};

use super::{directory, peer_call, realm_shard};
use crate::account_data::{self, AccountDataSection};

const PREFIX: &[u8] = b"LYRA-PREFS\x01";

#[derive(SpacetimeType)]
pub(super) struct Snapshot {
    flags: Vec<u32>,
    sections: Vec<AccountDataSection>,
}

impl Snapshot {
    pub(super) fn capture(ctx: &ReducerContext, account_id: u64) -> Self {
        Self {
            flags: crate::tutorial::flags(ctx, account_id).to_vec(),
            sections: account_data::account_sections(ctx, account_id),
        }
    }

    pub(super) fn wrap(&self, session: &[u8]) -> Vec<u8> {
        let bytes = bsatn::to_vec(self).expect("preferences encode");
        [PREFIX, &bytes, session].concat()
    }

    pub(super) fn split(session: &[u8]) -> (Option<Self>, &[u8]) {
        if let Some(mut rest) = session.strip_prefix(PREFIX) {
            if let Ok(snapshot) = bsatn::from_reader(&mut rest) {
                return (Some(snapshot), rest);
            }
        }
        (None, session)
    }

    fn validate_sections(&self) -> Result<(), String> {
        let mut seen = 0u8;
        for section in &self.sections {
            if !valid_global(section) || seen & (1 << section.data_type) != 0 {
                return Err("invalid global preferences".into());
            }
            seen |= 1 << section.data_type;
        }
        Ok(())
    }

    pub(super) fn install(self, ctx: &ReducerContext, account: u64) -> Result<(), String> {
        self.validate_sections()?;
        crate::tutorial::store(ctx, account, words(self.flags)?);
        // Empty is authoritative too: the previous visit may have left a stale macro.
        account_data::replace_global(ctx, account, self.sections);
        Ok(())
    }
}

fn words(flags: Vec<u32>) -> Result<[u32; 8], String> {
    flags
        .try_into()
        .map_err(|_| "expected eight tutorial words".into())
}

fn valid_global(section: &AccountDataSection) -> bool {
    codec::is_account_wide(section.data_type) && section.data.len() <= u16::MAX as usize
}

#[derive(SpacetimeType)]
pub(super) enum Change {
    Tutorials(Vec<u32>),
    Global(AccountDataSection),
    Clear,
}

#[derive(SpacetimeType)]
pub(super) struct Update {
    account: u64,
    guid: u64,
    connection: u128,
    revision: u64,
    change: Change,
}

impl peer_call::Call for Update {
    const KIND: peer_call::CallKind = peer_call::CallKind::Preferences;

    fn subject(&self) -> String {
        format!("preferences of Account {}", self.account)
    }
}

/// The last preference write or Realm Chat Line of a World Session. Return and close use separate
/// IDC streams, so they wait for its answer: the Realm Shard refuses it without the away record.
#[table(accessor = game_pending_preferences, name = "volatile_game_pending_preferences")]
pub struct PendingPreferences {
    #[primary_key]
    pub connection_id: ConnectionId,
    pub revision: u64,
    pub closed: bool,
}
crate::outside_table_catalog!(game_pending_preferences);

pub(super) fn publish(ctx: &ReducerContext, guid: u64, change: Change) {
    let Some(realm) = crate::peer::realm_shard(ctx) else {
        return;
    };
    let Some(player) = super::world_session(ctx, guid) else {
        return;
    };
    let connection_id = player.connection_id;
    let revision = directory::revision(ctx);
    hold_end(ctx, connection_id, revision);
    peer_call::send(
        ctx,
        realm,
        &Update {
            account: player.account_id,
            guid,
            connection: connection_id.to_u128(),
            revision,
            change,
        },
    );
}

/// Makes the end of the World Session wait until `settled` gets `revision`. Peer Calls to the Realm
/// Shard are answered in order, so the answer to the last one covers those before it.
pub(super) fn hold_end(ctx: &ReducerContext, connection_id: ConnectionId, revision: u64) {
    let pending = ctx.db.game_pending_preferences();
    pending.connection_id().delete(connection_id);
    pending.insert(PendingPreferences {
        connection_id,
        revision,
        closed: false,
    });
}

// The player row is already gone. A write that races the return may reach the Realm
// on either side of it. Revision zero cannot resume a return that is already queued.
pub(super) fn publish_returning(
    ctx: &ReducerContext,
    connection: ConnectionId,
    account: u64,
    guid: u64,
    section: AccountDataSection,
) {
    if let Some(realm) = crate::peer::realm_shard(ctx) {
        peer_call::send(
            ctx,
            realm,
            &Update {
                account,
                guid,
                connection: connection.to_u128(),
                revision: 0,
                change: Change::Global(section),
            },
        );
    }
}

/// The call the end of the World Session waits for. The Host drops a call whose result reducer
/// traps, so a record without its call holds nothing.
fn held(ctx: &ReducerContext, connection: ConnectionId) -> Option<PendingPreferences> {
    let row = ctx
        .db
        .game_pending_preferences()
        .connection_id()
        .find(connection)?;
    let call = (connection.to_u128(), row.revision);
    let unsettled = peer_call::unsettled::<Update>(ctx)
        .iter()
        .any(|(_, update)| (update.connection, update.revision) == call)
        || super::realm_party::unsettled_lines(ctx).contains(&call);
    unsettled.then_some(row)
}

pub(super) fn pending(ctx: &ReducerContext, connection: ConnectionId) -> bool {
    held(ctx, connection).is_some()
}

pub(super) fn defer_close(ctx: &ReducerContext, connection: ConnectionId) -> bool {
    let Some(mut row) = held(ctx, connection) else {
        return false;
    };
    row.closed = true;
    ctx.db
        .game_pending_preferences()
        .connection_id()
        .update(row);
    true
}

/// Whether the connection closed here and its report still waits for the last call's answer.
pub(super) fn close_deferred(ctx: &ReducerContext, connection: ConnectionId) -> bool {
    held(ctx, connection).is_some_and(|row| row.closed)
}

/// The call `hold_end` recorded with `revision` has its answer. Sends the end that waited for it.
pub(super) fn settled(
    ctx: &ReducerContext,
    connection: ConnectionId,
    account_id: u64,
    revision: u64,
) {
    let pending = ctx.db.game_pending_preferences();
    let Some(row) = pending
        .connection_id()
        .find(connection)
        .filter(|row| row.revision == revision)
    else {
        return;
    };
    pending.connection_id().delete(connection);
    if row.closed {
        realm_shard::report_closed(ctx, connection, account_id);
    } else if realm_shard::returning(ctx, connection) {
        realm_shard::resume_return(ctx, connection, account_id);
    }
}

pub(super) fn answered(ctx: &ReducerContext, update: Update) -> peer_call::Answer {
    let connection = ConnectionId::from_u128(update.connection);
    settled(ctx, connection, update.account, update.revision);
    // A retry after a newer write could undo it. IDC already retries transport loss.
    peer_call::Answer::Settled
}

fn recently_returned(ctx: &ReducerContext, update: &Update) -> bool {
    use super::directory::game_character_directory;
    use super::preferences::game_native_recent_logout;
    update.revision == 0
        && matches!(&update.change, Change::Global(_))
        && ctx
            .db
            .game_native_recent_logout()
            .connection_id()
            .find(ConnectionId::from_u128(update.connection))
            .is_some_and(|row| row.last_guid == update.guid)
        && ctx
            .db
            .game_character_directory()
            .guid()
            .find(update.guid)
            .is_some_and(|row| row.account_id == update.account && row.world == ctx.sender())
}

pub(super) fn apply(ctx: &ReducerContext, update: Update) -> Result<(), String> {
    if let Some(realm) = crate::peer::realm_shard(ctx) {
        crate::peer::require_sender(ctx, Some(realm))?;
        if !matches!(update.change, Change::Clear) {
            return Err("only a clear is relayed to other Worlds".into());
        }
        account_data::clear(ctx, update.account);
        return Ok(());
    }
    directory::require_world(ctx)?;
    let current = directory::current_world(ctx, update.account, update.guid, update.connection);
    if current != Some(ctx.sender()) && !recently_returned(ctx, &update) {
        return Err("preference write is not from the current World Session".into());
    }
    match update.change {
        Change::Tutorials(flags) => crate::tutorial::store(ctx, update.account, words(flags)?),
        Change::Global(section) if valid_global(&section) => {
            account_data::save_global(ctx, update.account, section.data_type, section.data);
        }
        Change::Global(_) => return Err("invalid global section".into()),
        Change::Clear => {
            account_data::clear(ctx, update.account);
            for world in directory::worlds(ctx) {
                if world != ctx.sender() {
                    peer_call::send(ctx, world, &update);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_global_snapshot_rejects_duplicate_and_character_sections() {
        let mut snapshot = Snapshot {
            flags: vec![0; 8],
            sections: vec![],
        };
        assert!(snapshot.validate_sections().is_ok());
        for kind in [0, 2, 4] {
            snapshot.sections.push(AccountDataSection {
                data_type: kind,
                data: vec![1],
            });
        }
        assert!(snapshot.validate_sections().is_ok());
        for kind in [0, 1, 5, 8] {
            snapshot.sections.push(AccountDataSection {
                data_type: kind,
                data: vec![2],
            });
            assert!(snapshot.validate_sections().is_err());
            snapshot.sections.pop();
        }
    }

    #[test]
    fn session_snapshot_carries_global_sections_and_tutorials_even_on_reset() {
        let session = b"LYRA-LOCALE\x01\x03inner";
        for flags in [[0; 8], [u32::MAX; 8]] {
            let snapshot = Snapshot {
                flags: flags.to_vec(),
                sections: vec![AccountDataSection {
                    data_type: 4,
                    data: vec![255, 0],
                }],
            };
            let wrapped = snapshot.wrap(session);
            let (decoded, inner) = Snapshot::split(&wrapped);
            let decoded = decoded.unwrap();
            assert_eq!(inner, session);
            assert!(decoded.validate_sections().is_ok());
            assert_eq!(words(decoded.flags).unwrap(), flags);
            assert_eq!(decoded.sections[0].data, [255, 0]);
            assert!(valid_global(&decoded.sections[0]));
        }
        assert!(Snapshot::split(session).0.is_none());
    }
}
