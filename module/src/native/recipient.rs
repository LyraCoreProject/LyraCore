use std::cell::RefCell;
use std::collections::BTreeMap;

use spacetimedb::{ConnectionId, ReducerContext, Table};

use super::{game_native_player, teleport::NativeTeleport, NativePlayer};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Recipient {
    pub(super) connection_id: ConnectionId,
    pub(super) world_porting: bool,
    pub(super) locale: u8,
}

type Recipients = BTreeMap<u64, Option<Recipient>>;

thread_local! {
    static RECIPIENTS: RefCell<Option<Recipients>> = const { RefCell::new(None) };
}

/// Nested sends share the outer scope, including World Session changes made during delivery.
pub(crate) fn hold_recipients() -> impl Drop {
    struct Scope(bool);
    impl Drop for Scope {
        fn drop(&mut self) {
            if self.0 {
                RECIPIENTS.take();
            }
        }
    }
    RECIPIENTS.with_borrow_mut(|rows| {
        let first = rows.is_none();
        rows.get_or_insert_with(BTreeMap::new);
        Scope(first)
    })
}

thread_local! {
    static KEPT: RefCell<rustc_hash::FxHashMap<u64, Option<Recipient>>> = RefCell::default();
}

fn remember(guid: u64, recipient: Option<Recipient>) {
    if super::visibility::trial(b'r') {
        KEPT.with_borrow_mut(|kept| kept.insert(guid, recipient));
        return;
    }
    RECIPIENTS.with_borrow_mut(|rows| {
        if let Some(rows) = rows {
            rows.insert(guid, recipient);
        }
    });
}

fn resolve(guid: u64, read: impl FnOnce() -> Option<Recipient>) -> Option<Recipient> {
    if super::visibility::trial(b'r') {
        return KEPT
            .with_borrow(|kept| kept.get(&guid).copied())
            .unwrap_or_else(|| {
                let recipient = read();
                remember(guid, recipient);
                recipient
            });
    }
    let held = RECIPIENTS.with_borrow(|rows| rows.as_ref()?.get(&guid).copied());
    held.unwrap_or_else(|| {
        let recipient = read();
        remember(guid, recipient);
        recipient
    })
}

pub(super) fn recipient(ctx: &ReducerContext, guid: u64) -> Option<Recipient> {
    let find = || {
        ctx.db
            .game_native_player()
            .character_guid()
            .find(guid)
            .as_ref()
            .map(NativePlayer::recipient)
    };
    let row = resolve(guid, find);
    crate::pass::audit("packet recipient", || row, find);
    row
}

impl NativePlayer {
    fn recipient(&self) -> Recipient {
        Recipient {
            connection_id: self.connection_id,
            world_porting: self.teleport == Some(NativeTeleport::WorldPort),
            locale: self.locale,
        }
    }

    pub(super) fn remember_recipient(&self) {
        remember(self.character_guid, Some(self.recipient()));
    }

    pub(super) fn insert(self, ctx: &ReducerContext) {
        ctx.db
            .game_native_player()
            .insert(self)
            .remember_recipient();
    }

    pub(super) fn update(self, ctx: &ReducerContext) -> Self {
        let player = ctx.db.game_native_player().connection_id().update(self);
        player.remember_recipient();
        player
    }

    pub(super) fn delete(&self, ctx: &ReducerContext) {
        ctx.db
            .game_native_player()
            .connection_id()
            .delete(self.connection_id);
        remember(self.character_guid, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_world_port_can_change_the_recipient_during_delivery() {
        let initial = Recipient {
            connection_id: ConnectionId::from_u128(1),
            world_porting: false,
            locale: 1,
        };
        let next = Recipient {
            connection_id: ConnectionId::from_u128(2),
            ..initial
        };
        {
            let _outer = hold_recipients();
            assert_eq!(resolve(7, || Some(initial)), Some(initial));
            {
                let _nested = hold_recipients();
                let porting = Recipient {
                    world_porting: true,
                    ..initial
                };
                remember(7, Some(porting));
                assert_eq!(resolve(7, || None), Some(porting));
                remember(7, None);
                assert_eq!(resolve(7, || Some(initial)), None);
                remember(7, Some(next));
            }
            assert_eq!(resolve(7, || None), Some(next));
        }
        let _later = hold_recipients();
        assert_eq!(resolve(7, || None), None);
    }
}
