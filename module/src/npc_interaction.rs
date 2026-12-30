use lyracore_shared::constants::{npc_flags, type_mask, unit_flags};
use spacetimedb::ReducerContext;

use crate::actor::{ActionRefusal, ActionRefusalKind};
use crate::{game_creature_template, game_world_entity, WorldEntity};

// 10 yards, squared.
pub(crate) const INTERACTION_RANGE_SQ: f32 = 100.0;
// vmangos `CREATURE_TYPEFLAGS_VISIBLE_TO_GHOSTS`, from the VISIBLE_TO_GHOSTS static flag.
const TYPE_FLAG_VISIBLE_TO_GHOSTS: u32 = 0x2;
// The Aura of a creature the living cannot see; vmangos `Unit::IsInvisibleForAlive`.
pub(crate) const CREATURE_GHOST_AURA: u32 = 9036;
const SPIRIT_SERVICE: u32 = npc_flags::SPIRITHEALER | npc_flags::SPIRITGUIDE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NpcService {
    Vendor,
    Repair,
    Banker,
    Innkeeper,
    Trainer,
    Auctioneer,
    QuestGiver,
    Gossip,
    GuildEmblem,
    PetitionList,
    GuildCharter,
    StableMaster,
}

impl NpcService {
    fn served_by(self, flags: u32) -> bool {
        let required = match self {
            Self::Vendor => npc_flags::VENDOR,
            Self::Repair => npc_flags::REPAIR,
            Self::Banker => npc_flags::BANKER,
            Self::Innkeeper => npc_flags::INNKEEPER,
            Self::Trainer => npc_flags::TRAINER,
            Self::Auctioneer => npc_flags::AUCTIONEER,
            Self::QuestGiver => npc_flags::QUESTGIVER,
            // Gossip hello, selection and quest-giver hello all request UNIT_NPC_FLAG_NONE.
            Self::Gossip => return true,
            Self::GuildEmblem => npc_flags::TABARDDESIGNER,
            Self::PetitionList => npc_flags::PETITIONER,
            Self::GuildCharter => npc_flags::PETITIONER | npc_flags::TABARDDESIGNER,
            Self::StableMaster => npc_flags::STABLEMASTER,
        };
        flags & required == required
    }

    fn noun(self) -> &'static str {
        match self {
            Self::Vendor => "vendor",
            Self::Repair => "armorer",
            Self::Banker => "banker",
            Self::Innkeeper => "innkeeper",
            Self::Trainer => "trainer",
            Self::Auctioneer => "auctioneer",
            Self::QuestGiver => "quest giver",
            Self::Gossip => "gossip creature",
            Self::GuildEmblem | Self::GuildCharter | Self::PetitionList => "guild NPC",
            Self::StableMaster => "stable master",
        }
    }

    fn verb(self) -> &'static str {
        match self {
            Self::Vendor => "trade with a vendor",
            Self::Repair => "repair",
            Self::Banker => "use the bank",
            Self::Innkeeper => "bind a home",
            Self::Trainer => "train",
            Self::Auctioneer => "use the auction house",
            Self::QuestGiver => "talk to a quest giver",
            Self::Gossip => "use gossip",
            Self::GuildEmblem | Self::GuildCharter | Self::PetitionList => "pay a guild fee",
            Self::StableMaster => "use the stable",
        }
    }

    fn wrong_service_text(self) -> &'static str {
        match self {
            Self::Vendor => "target is not a vendor",
            Self::Repair => "target cannot repair",
            Self::Banker => "target is not a banker",
            Self::Innkeeper => "target is not an innkeeper",
            Self::Trainer => "target is not a trainer",
            Self::Auctioneer => "target is not an auctioneer",
            Self::QuestGiver => "target is not a quest giver",
            Self::Gossip => "target has no gossip",
            Self::GuildEmblem | Self::GuildCharter | Self::PetitionList => {
                "target does not serve guild fees"
            }
            Self::StableMaster => "target is not a stable master",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NpcGate {
    CharacterAbsent,
    CharacterDead,
    NpcAbsent,
    WrongService,
    NpcDead,
    NotSelectable,
    OtherMap,
    OutOfRange,
    Unfriendly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NpcRefusal {
    pub(crate) gate: NpcGate,
    pub(crate) service: NpcService,
}

// Trainer refusal text reaches the client as a system message.
impl std::fmt::Display for NpcRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let noun = self.service.noun();
        match (self.gate, self.service) {
            (NpcGate::CharacterAbsent, _) => f.write_str("user not in world"),
            (NpcGate::CharacterDead | NpcGate::NpcDead, NpcService::Trainer) => {
                f.write_str("training requires a living Character and trainer")
            }
            (NpcGate::CharacterDead, service) => {
                write!(f, "dead players cannot {}", service.verb())
            }
            (NpcGate::NpcAbsent, _) => write!(f, "no such {noun}"),
            (NpcGate::WrongService, service) => f.write_str(service.wrong_service_text()),
            (NpcGate::NpcDead, _) => write!(f, "{noun} is dead"),
            (NpcGate::NotSelectable, _) => write!(f, "{noun} cannot be selected"),
            (NpcGate::OtherMap, _) => write!(f, "{noun} on another map"),
            (NpcGate::OutOfRange, _) => write!(f, "{noun} out of range"),
            (NpcGate::Unfriendly, _) => write!(f, "{noun} refuses interaction"),
        }
    }
}

impl From<NpcRefusal> for String {
    fn from(refusal: NpcRefusal) -> Self {
        refusal.to_string()
    }
}

impl From<NpcRefusal> for crate::Refusal {
    fn from(refusal: NpcRefusal) -> Self {
        refusal.to_string().into()
    }
}

impl From<NpcRefusal> for ActionRefusal {
    fn from(refusal: NpcRefusal) -> Self {
        let kind = match refusal.gate {
            NpcGate::CharacterAbsent => ActionRefusalKind::MissingActor,
            NpcGate::CharacterDead => ActionRefusalKind::DeadActor,
            NpcGate::NpcAbsent => ActionRefusalKind::MissingTarget,
            NpcGate::NpcDead => ActionRefusalKind::DeadTarget,
            NpcGate::OtherMap => ActionRefusalKind::OtherPartition,
            NpcGate::OutOfRange => ActionRefusalKind::OutOfRange,
            NpcGate::NotSelectable | NpcGate::Unfriendly => ActionRefusalKind::CannotAct,
            NpcGate::WrongService => ActionRefusalKind::Other,
        };
        ActionRefusal::new(kind, refusal.to_string())
    }
}

/// The Actor and the NPC that offers it `service` (vmangos `Player::CanInteractWithNPC`).
pub(crate) fn gate(
    ctx: &ReducerContext,
    actor_guid: u64,
    npc_guid: u64,
    service: NpcService,
) -> Result<(WorldEntity, WorldEntity), NpcRefusal> {
    let actor = crate::helpers::acting_entity_by_guid(ctx, actor_guid)
        .filter(WorldEntity::is_player)
        .ok_or(NpcRefusal {
            gate: NpcGate::CharacterAbsent,
            service,
        })?;
    let npc = serving_npc(ctx, &actor, npc_guid, service)?;
    Ok((actor, npc))
}

pub(crate) fn serving_npc(
    ctx: &ReducerContext,
    actor: &WorldEntity,
    npc_guid: u64,
    service: NpcService,
) -> Result<WorldEntity, NpcRefusal> {
    let refuse = |gate| NpcRefusal { gate, service };
    let npc = ctx.db.game_world_entity().guid().find(npc_guid);
    if !alive(actor) && !npc.as_ref().is_some_and(|npc| visible_to_dead(ctx, npc)) {
        return Err(refuse(NpcGate::CharacterDead));
    }
    let npc = npc.ok_or(refuse(NpcGate::NpcAbsent))?;
    refusal(ctx, actor, &npc, service).map_or(Ok(npc), |gate| Err(refuse(gate)))
}

/// vmangos `Unit::IsVisibleForDead`: a creature a dead Character can talk to.
pub(crate) fn visible_to_dead(ctx: &ReducerContext, npc: &WorldEntity) -> bool {
    !npc.is_player()
        && (serves_spirits(npc)
            || ctx
                .db
                .game_creature_template()
                .entry()
                .find(npc.entry)
                .is_some_and(|template| template.type_flags & TYPE_FLAG_VISIBLE_TO_GHOSTS != 0))
}

pub(crate) fn serves_spirits(npc: &WorldEntity) -> bool {
    npc.npc_flags & SPIRIT_SERVICE != 0
}

/// vmangos `Unit::IsInvisibleForAlive`.
pub(crate) fn invisible_to_living(ctx: &ReducerContext, npc: &WorldEntity) -> bool {
    !npc.is_player()
        && (serves_spirits(npc) || crate::spell::has_aura(ctx, npc.guid, CREATURE_GHOST_AURA))
}

/// Finds an NPC within reach that offers `service`, for requests that name no NPC.
pub(crate) fn nearby(
    ctx: &ReducerContext,
    actor_guid: u64,
    service: NpcService,
) -> Result<WorldEntity, NpcRefusal> {
    let refuse = |gate| NpcRefusal { gate, service };
    let actor = crate::helpers::acting_entity_by_guid(ctx, actor_guid)
        .filter(WorldEntity::is_player)
        .ok_or(refuse(NpcGate::CharacterAbsent))?;
    if !alive(&actor) {
        return Err(refuse(NpcGate::CharacterDead));
    }
    let at = crate::world::position(ctx, &actor);
    crate::helpers::entities_near(
        ctx,
        actor.map_id,
        actor.instance_id,
        at.x,
        at.y,
        INTERACTION_RANGE_SQ.sqrt(),
    )
    .into_iter()
    .filter(|npc| refusal(ctx, &actor, npc, service).is_none())
    .min_by_key(|npc| npc.guid)
    .map(std::rc::Rc::unwrap_or_clone)
    .ok_or(refuse(NpcGate::OutOfRange))
}

fn alive(entity: &WorldEntity) -> bool {
    !entity.dead && entity.health != 0
}

// Player::CanInteractWithNPC uses IsWithinDistInMap with both bounding radii.
pub(crate) fn within_interaction_distance(
    distance_sq: f32,
    npc_radius: f32,
    player_radius: f32,
) -> bool {
    let limit = 5.0 + (npc_radius + player_radius);
    distance_sq < limit * limit
}

#[test]
fn gossip_refuses_the_exact_five_yard_boundary_between_models() {
    assert!(within_interaction_distance(5.99_f32.powi(2), 0.75, 0.25));
    assert!(!within_interaction_distance(36.0, 0.75, 0.25));
    assert!(!within_interaction_distance(30.0_f32.powi(2), 0.75, 0.25));
}

pub(crate) fn in_range(ctx: &ReducerContext, actor: &WorldEntity, npc: &WorldEntity) -> bool {
    within_interaction_distance(
        crate::world::distance_sq(ctx, actor, npc),
        crate::combat::reach::bounding_radius(ctx, npc),
        crate::combat::reach::bounding_radius(ctx, actor),
    )
}

pub(crate) fn player_blocked(ctx: &ReducerContext, guid: u64) -> bool {
    crate::taxi::is_in_flight(ctx, guid) || crate::spell::cannot_react_or_lost_control(ctx, guid)
}

fn npc_blocked(flags: u32, charmed: bool) -> bool {
    flags & (unit_flags::IN_COMBAT | unit_flags::NOT_SELECTABLE) != 0 || charmed
}

#[test]
fn service_refuses_fighting_and_charmed_npcs_but_allows_owned_pets() {
    assert!(npc_blocked(unit_flags::IN_COMBAT, false));
    assert!(npc_blocked(0, true));
    assert!(!npc_blocked(0, false));
}

fn refusal(
    ctx: &ReducerContext,
    actor: &WorldEntity,
    npc: &WorldEntity,
    service: NpcService,
) -> Option<NpcGate> {
    if npc.is_player()
        || npc.type_mask & type_mask::CREATURE != type_mask::CREATURE
        || !service.served_by(npc.npc_flags)
    {
        return Some(NpcGate::WrongService);
    }
    if !alive(npc) {
        return Some(NpcGate::NpcDead);
    }
    // vmangos `CanInteractWithNPC`: the living find no creature that is hidden from them.
    if alive(actor) && invisible_to_living(ctx, npc) {
        return Some(NpcGate::NpcAbsent);
    }
    if npc_blocked(
        npc.unit_flags,
        crate::spell::charm::is_charmed(ctx, npc.guid),
    ) || player_blocked(ctx, actor.guid)
    {
        return Some(NpcGate::NotSelectable);
    }
    if !crate::helpers::in_same_partition(npc, actor.map_id, actor.instance_id) {
        return Some(NpcGate::OtherMap);
    }
    if !in_range(ctx, actor, npc) {
        return Some(NpcGate::OutOfRange);
    }
    if crate::reputation::npc_refuses_service(ctx, npc, actor) {
        return Some(NpcGate::Unfriendly);
    }
    None
}
