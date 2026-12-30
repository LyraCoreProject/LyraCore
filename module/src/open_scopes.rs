//! What the rules set only while a call does one thing, and set back right after it. A panic or a trap
//! in the middle skips that, and the thread can go on. `lyracore_forget` then ends them all.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use lyracore_protocol::codec::update_mask::UpdateMaskValues;

use crate::native::{aura::RelayScopes, owner::OwnerPackets};

/// A value that needs no `Drop` to be set back belongs here, not in a `thread_local!` of its own.
#[derive(Default)]
pub(crate) struct OpenScopes {
    pub(crate) aura_relay: RefCell<RelayScopes>,
    pub(crate) script_log_fields: RefCell<Option<BTreeMap<u64, UpdateMaskValues>>>,
    pub(crate) owner_packets: RefCell<Option<OwnerPackets>>,
    /// The Character that a trainer teaches, and its fields that wait for the end of the purchase.
    pub(crate) training: RefCell<Option<(u64, UpdateMaskValues)>>,
    /// An ammunition choice waiting for the sheet update it causes: vmangos sends PLAYER_AMMO_ID
    /// and the ranged damage it changes in one update.
    pub(crate) sheet_ammo: Cell<Option<(u64, u32)>>,
    /// The unit whose sheet `recompute_sheet_once` holds, and whether the sheet is out of date.
    pub(crate) held_sheet: Cell<Option<(u64, bool)>>,
    /// The creature, event and data of each script event on the call stack.
    pub(crate) script_events: RefCell<Vec<(u64, u32, u32)>>,
    /// The key and argument of each scripted map event on the call stack.
    pub(crate) map_events: RefCell<Vec<(u128, u32)>>,
    pub(crate) idle_calls: RefCell<Option<BTreeMap<&'static str, u32>>>,
    /// The viewer whose CREATE `debug_regrant_unit` refuses, and how often subjects were read.
    pub(crate) regrant: Cell<(u64, u32)>,
}

thread_local! {
    pub(crate) static OPEN: OpenScopes = OpenScopes::default();
}

/// For [`crate::outside_writes::lyracore_forget`] only.
pub(crate) fn start_over() {
    OPEN.with(|open| {
        // Without `..`, a new scope does not build until it ends here too.
        let OpenScopes {
            aura_relay,
            script_log_fields,
            owner_packets,
            training,
            sheet_ammo,
            held_sheet,
            script_events,
            map_events,
            idle_calls,
            regrant,
        } = open;
        aura_relay.take();
        script_log_fields.take();
        owner_packets.take();
        training.take();
        sheet_ammo.take();
        held_sheet.take();
        script_events.take();
        map_events.take();
        idle_calls.take();
        regrant.take();
    });
}
