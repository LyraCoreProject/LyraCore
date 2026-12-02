//! Peer Call kind 13: the Import, Moved and Release of a Character Transfer. Since ADR 0010 step
//! 4.2 it carries the Package passenger; see
//! `docs/adr/0010-peer-call-channel.md#8-one-transfer-saga`.
//!
//! Layout. The message, its crossing and passenger, the Account and the export blob's envelope are
//! pinned in `peer_call.rs`, and `package_relocation::apply` decodes each strictly. Changing a
//! field of any of them takes a new kind number; a variant appended to `Passenger` does not,
//! because an older receiver cannot decode it, answers Undelivered, and the call resends. The
//! blob's tables and its Character row decode strictly against this build's row types, so a column
//! added to any of them makes a Shard on the other build refuse the Import, and the Character turns
//! back: update every World Shard before Transfers resume, as
//! `docs/character-transfer.md#manifest-discipline` says.

use spacetimedb::{Identity, ReducerContext, SpacetimeType};

use super::package_relocation;
use super::peer_call::{self, Answer, Outcome};

/// Where a Character goes and which Transfer moves it.
#[derive(SpacetimeType, Clone, PartialEq, Eq, Debug)]
pub(crate) struct Crossing {
    pub(crate) id: u64,
    pub(crate) guid: u64,
    pub(crate) account_id: u64,
    pub(crate) realm: Identity,
    pub(crate) target: Identity,
    pub(crate) revision: u64,
}

/// Who rides the Transfer.
#[derive(SpacetimeType, Clone, PartialEq, Eq, Debug)]
pub(crate) enum Passenger {
    /// A Package's Character, named by its Package.
    Package(String),
}

#[derive(SpacetimeType)]
pub(super) struct Import {
    pub(super) crossing: Crossing,
    pub(super) passenger: Passenger,
    /// The BSATN of the Character's `crate::auth::Account`.
    pub(super) account: Vec<u8>,
    /// The BSATN of the Character's `crate::transfer::ExportBlob`.
    pub(super) blob: Vec<u8>,
}

#[derive(SpacetimeType)]
pub(super) struct Leg {
    pub(super) crossing: Crossing,
    pub(super) passenger: Passenger,
}

#[derive(SpacetimeType)]
pub(super) enum Message {
    Import(Import),
    Moved(Leg),
    Release(Leg),
}

impl peer_call::Call for Message {
    const KIND: peer_call::CallKind = peer_call::CallKind::Transfer;

    fn subject(&self) -> String {
        peer_call::Call::subject(&self.package())
    }
}

impl Message {
    /// The same step as Package relocation's own message, which its kind 3 still carries.
    pub(super) fn package(&self) -> package_relocation::Message {
        let crossing = |leg: &Leg| match &leg.passenger {
            Passenger::Package(package) => package_relocation::Crossing::of(&leg.crossing, package),
        };
        match self {
            Self::Import(import) => {
                let Passenger::Package(package) = &import.passenger;
                package_relocation::Message::import(
                    package_relocation::Crossing::of(&import.crossing, package),
                    import.account.clone(),
                    import.blob.clone(),
                )
            }
            Self::Moved(leg) => package_relocation::Message::Moved(crossing(leg)),
            Self::Release(leg) => package_relocation::Message::Release(crossing(leg)),
        }
    }

    /// Kind 13's form of a Package relocation step.
    pub(super) fn of(message: package_relocation::Message) -> Self {
        let leg = |crossing: package_relocation::Crossing| {
            let (crossing, package) = crossing.split();
            Leg {
                crossing,
                passenger: Passenger::Package(package),
            }
        };
        match message {
            package_relocation::Message::Import(import) => {
                let (crossing, account, blob) = import.into_parts();
                let (crossing, package) = crossing.split();
                Self::Import(Import {
                    crossing,
                    passenger: Passenger::Package(package),
                    account,
                    blob,
                })
            }
            package_relocation::Message::Moved(crossing) => Self::Moved(leg(crossing)),
            package_relocation::Message::Release(crossing) => Self::Release(leg(crossing)),
        }
    }
}

pub(super) fn apply(ctx: &ReducerContext, message: Message) -> Result<(), String> {
    package_relocation::apply(ctx, message.package())
}

pub(super) fn answered(ctx: &ReducerContext, message: Message, outcome: Outcome) -> Answer {
    package_relocation::answered(ctx, message.package(), outcome)
}
