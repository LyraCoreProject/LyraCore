//! Peer Call kind 13, the steps of a Character Transfer. Before adding a column to the Account or a
//! transported table, read `docs/character-transfer.md#manifest-discipline`.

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

/// What kind of Character the Transfer moves.
#[derive(SpacetimeType, Clone, PartialEq, Eq, Debug)]
pub(crate) enum Traveller {
    /// A Package's Character, named by its Package.
    Package(String),
}

#[derive(SpacetimeType)]
pub(super) struct Import {
    pub(super) crossing: Crossing,
    pub(super) traveller: Traveller,
    /// The BSATN of the Character's `crate::auth::Account`.
    pub(super) account: Vec<u8>,
    /// The BSATN of the Character's `crate::transfer::ExportBlob`.
    pub(super) blob: Vec<u8>,
}

#[derive(SpacetimeType)]
pub(super) struct Leg {
    pub(super) crossing: Crossing,
    pub(super) traveller: Traveller,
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
        let crossing = |leg: &Leg| match &leg.traveller {
            Traveller::Package(package) => package_relocation::Crossing::of(&leg.crossing, package),
        };
        match self {
            Self::Import(import) => {
                let Traveller::Package(package) = &import.traveller;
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
                traveller: Traveller::Package(package),
            }
        };
        match message {
            package_relocation::Message::Import(import) => {
                let (crossing, account, blob) = import.into_parts();
                let (crossing, package) = crossing.split();
                Self::Import(Import {
                    crossing,
                    traveller: Traveller::Package(package),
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
