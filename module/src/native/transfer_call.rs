//! Peer Call kind 13, the steps of a Character Transfer. Before adding a column to the Account or a
//! transported table, read `docs/character-transfer.md#manifest-discipline`.

use spacetimedb::{Identity, ReducerContext, SpacetimeType};

use super::package_relocation;
use super::peer_call::{self, Answer, Outcome};
use super::teleport::NativeTeleportOrigin;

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
#[derive(SpacetimeType, Clone)]
pub(crate) enum Traveller {
    /// A Package's Character, named by its Package.
    Package(String),
    /// A Character with its World Session.
    WorldSession(WorldSession),
}

#[derive(SpacetimeType, Clone)]
pub(crate) struct WorldSession {
    pub(crate) connection: u128,
    /// False only on the Release the source sends after it lost the connection.
    pub(crate) connected: bool,
    /// What the target needs to adopt the World Session; only the Import carries it.
    pub(crate) adoption: Option<Adoption>,
}

#[derive(SpacetimeType, Clone)]
pub(crate) struct Adoption {
    pub(crate) server_seed: u32,
    pub(crate) client_seed: u32,
    pub(crate) client_proof: Vec<u8>,
    /// The BSATN of the Account's `crate::auth::Session`.
    pub(crate) session: Vec<u8>,
    pub(crate) teleport_counter: u32,
    /// Where an aborted Transfer puts the Character back; only its source reads it.
    pub(crate) origin: Option<NativeTeleportOrigin>,
    pub(crate) world_port: bool,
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
        match self.package() {
            Some(package) => peer_call::Call::subject(&package),
            None => {
                let (step, crossing) = match self {
                    Self::Import(import) => ("Import", &import.crossing),
                    Self::Moved(leg) => ("Moved", &leg.crossing),
                    Self::Release(leg) => ("Release", &leg.crossing),
                };
                format!(
                    "{step} of Transfer {} of Character {}",
                    crossing.id, crossing.guid
                )
            }
        }
    }
}

impl Message {
    pub(super) fn crossing(&self) -> &Crossing {
        match self {
            Self::Import(import) => &import.crossing,
            Self::Moved(leg) | Self::Release(leg) => &leg.crossing,
        }
    }

    fn traveller(&self) -> &Traveller {
        match self {
            Self::Import(import) => &import.traveller,
            Self::Moved(leg) | Self::Release(leg) => &leg.traveller,
        }
    }

    pub(super) fn session(&self) -> Option<&WorldSession> {
        match self.traveller() {
            Traveller::WorldSession(session) => Some(session),
            Traveller::Package(_) => None,
        }
    }

    /// The same step as Package relocation's own message, which its kind 3 still carries.
    pub(super) fn package(&self) -> Option<package_relocation::Message> {
        let Traveller::Package(package) = self.traveller() else {
            return None;
        };
        let crossing = package_relocation::Crossing::of(self.crossing(), package);
        Some(match self {
            Self::Import(import) => package_relocation::Message::import(
                crossing,
                import.account.clone(),
                import.blob.clone(),
            ),
            Self::Moved(_) => package_relocation::Message::Moved(crossing),
            Self::Release(_) => package_relocation::Message::Release(crossing),
        })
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
    match message.package() {
        Some(package) => package_relocation::apply(ctx, package),
        None => super::transfer::apply(ctx, message),
    }
}

pub(super) fn answered(ctx: &ReducerContext, message: Message, outcome: Outcome) -> Answer {
    match message.package() {
        Some(package) => package_relocation::answered(ctx, package, outcome),
        None => super::transfer::answered(ctx, message, outcome),
    }
}

/// The kind 13 calls this Shard has not settled, with their targets.
pub(super) fn unsettled(ctx: &ReducerContext) -> Vec<(Identity, Message)> {
    peer_call::unsettled::<Message>(ctx)
}
