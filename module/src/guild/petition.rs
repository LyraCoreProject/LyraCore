use lyracore_shared::guild::{
    event_kind, name_key, petition_signature_key, validate_guild_name, GuildRefusal,
    GUILD_CHARTER_ENTRY, MAX_PETITION_SIGNATURES, MIN_PETITION_SIGNATURES,
};
use spacetimedb::{reducer, table, ReducerContext, SpacetimeType, Table};

use super::membership::game_guild_invite;
use super::{add_member, create_guild, game_guild, lowest_rank, member, push_event};
use crate::game_item_instance;

#[table(accessor = game_guild_petition)]
pub struct GuildPetition {
    #[primary_key]
    #[auto_inc]
    pub petition_id: u32,
    #[unique]
    pub charter_item_guid: u64,
    #[unique]
    pub owner_guid: u64,
    pub owner_name: String,
    pub team: u32,
    pub name: String,
    pub created_micros: i64,
}

impl GuildPetition {
    pub(crate) fn insert(self, ctx: &ReducerContext) -> Self {
        let petition = ctx.db.game_guild_petition().insert(self);
        crate::native::petition::charter_opened(ctx, &petition);
        petition
    }
}

#[table(
    accessor = game_guild_petition_signature,
    index(accessor = by_petition, btree(columns = [petition_id])),
    index(accessor = by_signer, btree(columns = [signer_guid]))
)]
pub struct GuildPetitionSignature {
    #[primary_key]
    pub signature_key: u64,
    pub petition_id: u32,
    pub signer_guid: u64,
    pub signer_name: String,
    pub signer_realm_account: u64,
    pub signed_micros: i64,
}

#[table(accessor = game_guild_petition_sequence)]
pub struct GuildPetitionSequence {
    #[primary_key]
    pub id: u8,
    pub last_id: u32,
}

crate::outside_table_catalog!(game_guild_petition_sequence);

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct GuildPetitionSign {
    pub charter_item_guid: u64,
    pub actor_name: String,
    pub actor_team: u32,
}

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct GuildPetitionOffer {
    pub charter_item_guid: u64,
    pub target_guid: u64,
    pub target_team: u32,
}

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct GuildPetitionRename {
    pub charter_item_guid: u64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SignatureFacts {
    signer_guid: u64,
    signer_realm_account: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SignVerdict {
    Sign,
    AlreadySigned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GuildStanding {
    Member,
    Invited,
    Unaffiliated,
}

fn guild_standing(ctx: &ReducerContext, character_guid: u64) -> GuildStanding {
    if member(ctx, character_guid).is_some() {
        GuildStanding::Member
    } else if ctx
        .db
        .game_guild_invite()
        .target_guid()
        .find(character_guid)
        .is_some()
    {
        GuildStanding::Invited
    } else {
        GuildStanding::Unaffiliated
    }
}

fn standing_gate(standing: GuildStanding) -> Result<(), GuildRefusal> {
    match standing {
        GuildStanding::Member => Err(GuildRefusal::AlreadyInGuild),
        GuildStanding::Invited => Err(GuildRefusal::AlreadyInvited),
        GuildStanding::Unaffiliated => Ok(()),
    }
}

fn sign_verdict(
    owner_guid: u64,
    petition_team: u32,
    signatures: &[SignatureFacts],
    signer: &SignatureFacts,
    signer_team: u32,
    signer_standing: GuildStanding,
) -> Result<SignVerdict, GuildRefusal> {
    if signatures.len() >= MAX_PETITION_SIGNATURES {
        return Err(GuildRefusal::PetitionFull);
    }
    if signer.signer_guid == owner_guid {
        return Err(GuildRefusal::CantSignOwn);
    }
    if signer_team != petition_team {
        return Err(GuildRefusal::NotAllied);
    }
    standing_gate(signer_standing)?;
    if signer.signer_realm_account == 0 {
        return Err(GuildRefusal::UnknownRealmAccount);
    }
    if signatures.iter().any(|signature| {
        signature.signer_guid == signer.signer_guid
            || signature.signer_realm_account == signer.signer_realm_account
    }) {
        return Ok(SignVerdict::AlreadySigned);
    }
    Ok(SignVerdict::Sign)
}

fn turn_in_gate(
    owner_guid: u64,
    actor_guid: u64,
    actor_is_member: bool,
    signature_count: usize,
    name_taken: bool,
) -> Result<(), GuildRefusal> {
    if actor_is_member {
        return Err(GuildRefusal::AlreadyInGuild);
    }
    if actor_guid != owner_guid {
        return Err(GuildRefusal::NotPetitionOwner);
    }
    if signature_count < MIN_PETITION_SIGNATURES {
        return Err(GuildRefusal::NeedMoreSignatures);
    }
    if name_taken {
        return Err(GuildRefusal::NameExists);
    }
    Ok(())
}

fn joining_signers(
    mut signatures: Vec<GuildPetitionSignature>,
    is_member: impl Fn(u64) -> bool,
) -> Vec<GuildPetitionSignature> {
    signatures.sort_by_key(|signature| signature.signature_key);
    signatures.retain(|signature| !is_member(signature.signer_guid));
    signatures
}

fn petition_of_charter(ctx: &ReducerContext, charter_item_guid: u64) -> Option<GuildPetition> {
    ctx.db
        .game_guild_petition()
        .charter_item_guid()
        .find(charter_item_guid)
}

fn signatures_of(ctx: &ReducerContext, petition_id: u32) -> Vec<GuildPetitionSignature> {
    ctx.db
        .game_guild_petition_signature()
        .by_petition()
        .filter(petition_id)
        .collect()
}

fn guild_name_taken(ctx: &ReducerContext, name: &str) -> bool {
    ctx.db
        .game_guild()
        .name_key()
        .find(name_key(name))
        .is_some()
}

fn delete_petition(ctx: &ReducerContext, petition_id: u32) {
    ctx.db
        .game_guild_petition_signature()
        .by_petition()
        .delete(petition_id);
    ctx.db
        .game_guild_petition()
        .petition_id()
        .delete(petition_id);
}

pub(crate) fn owns_petition(ctx: &ReducerContext, owner_guid: u64) -> bool {
    ctx.db
        .game_guild_petition()
        .owner_guid()
        .find(owner_guid)
        .is_some()
}

pub(crate) fn open(
    ctx: &ReducerContext,
    owner_guid: u64,
    owner_name: &str,
    team: u32,
    name: &str,
    charter_item_guid: u64,
) -> Result<u32, GuildRefusal> {
    let petition_id = super::IdSequence::Petition.next(ctx)?;
    let petition = GuildPetition {
        petition_id,
        charter_item_guid,
        owner_guid,
        owner_name: owner_name.to_string(),
        team,
        name: name.to_string(),
        created_micros: crate::time::now(ctx).to_micros_since_unix_epoch(),
    }
    .insert(ctx);
    Ok(petition.petition_id)
}

pub(crate) fn sign(
    ctx: &ReducerContext,
    actor_guid: u64,
    actor_account: u64,
    request: GuildPetitionSign,
) -> Result<(), GuildRefusal> {
    let petition =
        petition_of_charter(ctx, request.charter_item_guid).ok_or(GuildRefusal::NoSuchPetition)?;
    let signatures = signatures_of(ctx, petition.petition_id);
    let facts: Vec<SignatureFacts> = signatures
        .iter()
        .map(|signature| SignatureFacts {
            signer_guid: signature.signer_guid,
            signer_realm_account: signature.signer_realm_account,
        })
        .collect();
    let signer = SignatureFacts {
        signer_guid: actor_guid,
        signer_realm_account: actor_account,
    };
    let verdict = sign_verdict(
        petition.owner_guid,
        petition.team,
        &facts,
        &signer,
        request.actor_team,
        guild_standing(ctx, actor_guid),
    )?;
    let (kind, owner_strings) = match verdict {
        SignVerdict::Sign => {
            let signature_key = (0..MAX_PETITION_SIGNATURES)
                .map(|slot| petition_signature_key(petition.petition_id, slot))
                .find(|key| !signatures.iter().any(|taken| taken.signature_key == *key))
                .ok_or(GuildRefusal::PetitionFull)?;
            ctx.db
                .game_guild_petition_signature()
                .insert(GuildPetitionSignature {
                    signature_key,
                    petition_id: petition.petition_id,
                    signer_guid: actor_guid,
                    signer_name: request.actor_name,
                    signer_realm_account: actor_account,
                    signed_micros: crate::time::now(ctx).to_micros_since_unix_epoch(),
                });
            (event_kind::PETITION_SIGNED, Vec::new())
        }
        SignVerdict::AlreadySigned => (
            event_kind::PETITION_ALREADY_SIGNED,
            vec![request.actor_name],
        ),
    };
    for (recipient, strings) in [
        (actor_guid, Vec::new()),
        (petition.owner_guid, owner_strings),
    ] {
        push_event(
            ctx,
            0,
            recipient,
            kind,
            actor_guid,
            petition.charter_item_guid,
            strings,
        );
    }
    Ok(())
}

pub(crate) fn offer_target(
    ctx: &ReducerContext,
    actor_team: u32,
    request: &GuildPetitionOffer,
) -> Result<(), GuildRefusal> {
    offer_standing(
        actor_team,
        request.target_team,
        guild_standing(ctx, request.target_guid),
    )
}

fn offer_standing(
    actor_team: u32,
    target_team: u32,
    standing: GuildStanding,
) -> Result<(), GuildRefusal> {
    if target_team != actor_team {
        return Err(GuildRefusal::NotAllied);
    }
    standing_gate(standing)
}

pub(crate) fn offer(
    ctx: &ReducerContext,
    actor_guid: u64,
    request: GuildPetitionOffer,
) -> Result<(), GuildRefusal> {
    let petition =
        petition_of_charter(ctx, request.charter_item_guid).ok_or(GuildRefusal::NoSuchPetition)?;
    if petition.owner_guid != actor_guid {
        return Err(GuildRefusal::NotPetitionOwner);
    }
    offer_target(ctx, petition.team, &request)?;
    push_event(
        ctx,
        0,
        request.target_guid,
        event_kind::PETITION_OFFERED,
        actor_guid,
        petition.charter_item_guid,
        Vec::new(),
    );
    Ok(())
}

pub(crate) fn decline(
    ctx: &ReducerContext,
    actor_guid: u64,
    charter_item_guid: u64,
) -> Result<(), GuildRefusal> {
    let petition =
        petition_of_charter(ctx, charter_item_guid).ok_or(GuildRefusal::NoSuchPetition)?;
    push_event(
        ctx,
        0,
        petition.owner_guid,
        event_kind::PETITION_DECLINED,
        actor_guid,
        petition.charter_item_guid,
        Vec::new(),
    );
    Ok(())
}

pub(crate) fn rename(
    ctx: &ReducerContext,
    actor_guid: u64,
    request: GuildPetitionRename,
) -> Result<(), GuildRefusal> {
    let mut petition =
        petition_of_charter(ctx, request.charter_item_guid).ok_or(GuildRefusal::NoSuchPetition)?;
    if petition.owner_guid != actor_guid {
        return Err(GuildRefusal::NotPetitionOwner);
    }
    if guild_name_taken(ctx, &request.name) {
        return Err(GuildRefusal::NameExists);
    }
    validate_guild_name(&request.name)?;
    petition.name = request.name;
    ctx.db.game_guild_petition().petition_id().update(petition);
    Ok(())
}

pub(crate) fn turn_in(
    ctx: &ReducerContext,
    actor_guid: u64,
    actor_account: u64,
    charter_item_guid: u64,
) -> Result<(), GuildRefusal> {
    let petition =
        petition_of_charter(ctx, charter_item_guid).ok_or(GuildRefusal::NoSuchPetition)?;
    let signatures = signatures_of(ctx, petition.petition_id);
    turn_in_gate(
        petition.owner_guid,
        actor_guid,
        member(ctx, actor_guid).is_some(),
        signatures.len(),
        guild_name_taken(ctx, &petition.name),
    )?;
    delete_petition(ctx, petition.petition_id);
    let guild_id = create_guild(
        ctx,
        actor_guid,
        &petition.owner_name,
        petition.team,
        actor_account,
        &petition.name,
    )?;
    let rank_id = lowest_rank(ctx, guild_id);
    for signer in joining_signers(signatures, |guid| member(ctx, guid).is_some()) {
        add_member(
            ctx,
            guild_id,
            signer.signer_guid,
            &signer.signer_name,
            rank_id,
            signer.signer_realm_account,
        )?;
    }
    Ok(())
}

pub(crate) fn close(
    ctx: &ReducerContext,
    actor_guid: u64,
    petition_id: u32,
) -> Result<(), GuildRefusal> {
    let petition = ctx
        .db
        .game_guild_petition()
        .petition_id()
        .find(petition_id)
        .ok_or(GuildRefusal::NoSuchPetition)?;
    if petition.owner_guid != actor_guid {
        return Err(GuildRefusal::NotPetitionOwner);
    }
    delete_petition(ctx, petition_id);
    Ok(())
}

pub(super) fn withdraw(ctx: &ReducerContext, character_guid: u64) {
    if let Some(own) = ctx
        .db
        .game_guild_petition()
        .owner_guid()
        .find(character_guid)
    {
        delete_petition(ctx, own.petition_id);
    }
    let signed: Vec<GuildPetitionSignature> = ctx
        .db
        .game_guild_petition_signature()
        .by_signer()
        .filter(character_guid)
        .collect();
    for signature in signed {
        ctx.db
            .game_guild_petition_signature()
            .signature_key()
            .delete(signature.signature_key);
        if let Some(petition) = ctx
            .db
            .game_guild_petition()
            .petition_id()
            .find(signature.petition_id)
        {
            push_event(
                ctx,
                0,
                petition.owner_guid,
                event_kind::PETITION_CHANGED,
                character_guid,
                petition.charter_item_guid,
                Vec::new(),
            );
        }
    }
}

pub(crate) fn holds_charter(ctx: &ReducerContext, guid: u64, charter: u64) -> bool {
    ctx.db
        .game_item_instance()
        .guid()
        .find(charter)
        .is_some_and(|item| item.owner_guid == guid && item.entry == GUILD_CHARTER_ENTRY)
}

#[reducer]
pub fn gw_destroy_guild_charter(
    ctx: &ReducerContext,
    request_actor: crate::account_ownership::SessionActor,
    charter_item_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let actor_guid = crate::account_ownership::require_actor(ctx, request_actor)?;
    let items = ctx.db.game_item_instance();
    let Some(item) = items.guid().find(charter_item_guid) else {
        return Ok(());
    };
    if item.owner_guid != actor_guid || item.entry != GUILD_CHARTER_ENTRY {
        return Err(format!(
            "item {charter_item_guid} is not a Guild Charter of {actor_guid}"
        ));
    }
    crate::ItemInstance::delete(ctx, charter_item_guid);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: u64 = 5_090_501;
    const ALLIANCE: u32 = 469;
    const HORDE: u32 = 67;

    fn signature(signer_guid: u64, signer_realm_account: u64) -> SignatureFacts {
        SignatureFacts {
            signer_guid,
            signer_realm_account,
        }
    }

    fn verdict(
        signatures: &[SignatureFacts],
        signer: SignatureFacts,
        team: u32,
        is_member: bool,
    ) -> Result<SignVerdict, GuildRefusal> {
        let standing = if is_member {
            GuildStanding::Member
        } else {
            GuildStanding::Unaffiliated
        };
        sign_verdict(OWNER, ALLIANCE, signatures, &signer, team, standing)
    }

    #[test]
    fn signature_gates_run_in_mangos_order() {
        let full: Vec<SignatureFacts> = (1..=9).map(|n| signature(5_090_510 + n, n)).collect();
        for (guid, team, member) in [
            (OWNER, ALLIANCE, false),
            (5_090_530, HORDE, false),
            (5_090_530, ALLIANCE, true),
        ] {
            assert_eq!(
                verdict(&full, signature(guid, 1), team, member),
                Err(GuildRefusal::PetitionFull)
            );
        }
        assert_eq!(
            verdict(&full[..8], signature(OWNER, 1), HORDE, true),
            Err(GuildRefusal::CantSignOwn)
        );
        assert_eq!(
            verdict(&full[..8], signature(5_090_530, 1), HORDE, true),
            Err(GuildRefusal::NotAllied)
        );
        assert_eq!(
            verdict(&full[..8], signature(5_090_530, 1), ALLIANCE, true),
            Err(GuildRefusal::AlreadyInGuild)
        );
        assert_eq!(
            verdict(&full, signature(5_090_530, 1), ALLIANCE, false),
            Err(GuildRefusal::PetitionFull),
            "a full Petition answers before the Account check"
        );
        assert_eq!(
            verdict(&full[..8], signature(5_090_530, 1), ALLIANCE, false),
            Ok(SignVerdict::AlreadySigned)
        );
        assert_eq!(
            verdict(&full[..8], signature(5_090_530, 30), ALLIANCE, false),
            Ok(SignVerdict::Sign)
        );
    }

    #[test]
    fn a_pending_guild_invite_refuses_after_completion_and_faction_checks() {
        let full: Vec<SignatureFacts> = (1..=9).map(|n| signature(5_090_510 + n, n)).collect();
        let signer = signature(5_090_530, 30);
        let invited = |signatures: &[SignatureFacts], team| {
            sign_verdict(
                OWNER,
                ALLIANCE,
                signatures,
                &signer,
                team,
                GuildStanding::Invited,
            )
        };
        assert_eq!(invited(&full, ALLIANCE), Err(GuildRefusal::PetitionFull));
        assert_eq!(invited(&full[..8], HORDE), Err(GuildRefusal::NotAllied));
        assert_eq!(
            invited(&full[..8], ALLIANCE),
            Err(GuildRefusal::AlreadyInvited)
        );
        assert_eq!(
            standing_gate(GuildStanding::Member),
            Err(GuildRefusal::AlreadyInGuild)
        );
        assert_eq!(standing_gate(GuildStanding::Unaffiliated), Ok(()));
    }

    #[test]
    fn one_signature_per_realm_account_and_an_unknown_account_signs_nothing() {
        let signed = [signature(5_090_511, 76), signature(5_090_512, 77)];
        assert_eq!(
            verdict(&signed, signature(5_090_513, 0), ALLIANCE, false),
            Err(GuildRefusal::UnknownRealmAccount),
            "an Account the Gateway could not name could sign without limit"
        );
        assert_eq!(
            verdict(&signed, signature(5_090_513, 77), ALLIANCE, false),
            Ok(SignVerdict::AlreadySigned)
        );
        assert_eq!(
            verdict(&signed, signature(5_090_511, 78), ALLIANCE, false),
            Ok(SignVerdict::AlreadySigned),
            "the same Character never signs twice"
        );
        assert_eq!(
            verdict(&signed, signature(5_090_513, 78), ALLIANCE, false),
            Ok(SignVerdict::Sign)
        );
    }

    #[test]
    fn turn_in_gates_run_in_mangos_order() {
        assert_eq!(
            turn_in_gate(OWNER, 5_090_530, true, 0, true),
            Err(GuildRefusal::AlreadyInGuild)
        );
        assert_eq!(
            turn_in_gate(OWNER, 5_090_530, false, 9, false),
            Err(GuildRefusal::NotPetitionOwner)
        );
        assert_eq!(
            turn_in_gate(OWNER, OWNER, false, 8, true),
            Err(GuildRefusal::NeedMoreSignatures)
        );
        assert_eq!(
            turn_in_gate(OWNER, OWNER, false, 9, true),
            Err(GuildRefusal::NameExists)
        );
        assert_eq!(turn_in_gate(OWNER, OWNER, false, 9, false), Ok(()));
    }

    fn signature_row(slot: usize, signer_guid: u64) -> GuildPetitionSignature {
        GuildPetitionSignature {
            signature_key: petition_signature_key(4, slot),
            petition_id: 4,
            signer_guid,
            signer_name: format!("Signer{slot}"),
            signer_realm_account: signer_guid,
            signed_micros: 0,
        }
    }

    #[test]
    fn founding_skips_signers_who_joined_another_guild() {
        let signatures = vec![
            signature_row(2, 5_090_513),
            signature_row(0, 5_090_511),
            signature_row(1, 5_090_512),
        ];
        let joining: Vec<u64> = joining_signers(signatures, |guid| guid == 5_090_512)
            .into_iter()
            .map(|signature| signature.signer_guid)
            .collect();
        assert_eq!(joining, [5_090_511, 5_090_513]);
    }
}

#[test]
fn offer_target_reports_standing_even_without_a_charter() {
    assert_eq!(
        offer_standing(1, 2, GuildStanding::Member),
        Err(GuildRefusal::NotAllied)
    );
    assert_eq!(
        offer_standing(1, 1, GuildStanding::Member),
        Err(GuildRefusal::AlreadyInGuild)
    );
    assert_eq!(
        offer_standing(1, 1, GuildStanding::Invited),
        Err(GuildRefusal::AlreadyInvited)
    );
    assert_eq!(offer_standing(1, 1, GuildStanding::Unaffiliated), Ok(()));
}
