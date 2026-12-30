use std::collections::BTreeSet;

use spacetimedb::{table, ReducerContext, Table};

use super::LootRefusal;
use lyracore_shared::constants::player_flags;

use crate::game_world_entity;

use crate::{game_corpse_loot_eligible, game_group};

#[cfg(feature = "debug_reducers")]
use crate::{game_corpse_loot, game_creature_template, game_group_member};

#[table(accessor = game_creature_quest_tap, name = "volatile_game_creature_quest_tap")]
pub struct CreatureQuestTap {
    #[primary_key]
    pub creature_guid: u64,
    pub character_guid: u64,
}

#[table(
    accessor = game_creature_quest_tap_member,
    name = "volatile_game_creature_quest_tap_member",
    index(accessor = by_creature, btree(columns = [creature_guid]))
)]
pub struct CreatureQuestTapMember {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub creature_guid: u64,
    pub character_guid: u64,
}

// Preserve the original party identity even if both members leave and current rows disappear.
#[table(accessor = game_creature_loot_tag_group, name = "volatile_game_creature_loot_tag_group")]
pub struct CreatureLootTagGroup {
    #[primary_key]
    pub creature_guid: u64,
    pub group_id: u64,
}

// The Group a creature corpse's kill paid and that kill's looter (vmangos `m_lootRecipientGuid`),
// for as long as the corpse lasts.
#[table(accessor = game_corpse_kill_group, name = "volatile_game_corpse_kill_group")]
pub struct CorpseKillGroup {
    #[primary_key]
    pub corpse_guid: u64,
    pub group_id: u64,
    pub looter_guid: u64,
}

crate::outside_table_catalog!(game_corpse_kill_group);

/// Unit::DealDamage counts damage independently of threat, including the killing hit.
#[table(accessor = game_creature_damage_origin, name = "volatile_game_creature_damage_origin")]
pub struct CreatureDamageOrigin {
    #[primary_key]
    pub creature_guid: u64,
    pub player_damage: u64,
    pub other_damage: u64,
}

crate::outside_table_catalog!(game_creature_damage_origin);

impl CreatureDamageOrigin {
    fn xp_share(&self, raid_corpse: bool) -> f32 {
        if raid_corpse {
            return 1.0;
        }
        if 65 * u128::from(self.player_damage) <= 35 * u128::from(self.other_damage) {
            return 0.0;
        }
        self.player_damage as f32 / (self.player_damage as f32 + self.other_damage as f32)
    }
}

/// Unit::DealDamage assigns the first recipient on damaging hits, including
/// DOTs. Return whether the caller's pre-hit snapshot needs the new tap bit.
pub(crate) fn record_damage(
    ctx: &ReducerContext,
    target: &crate::WorldEntity,
    source: Option<&crate::WorldEntity>,
    damage: u32,
    result: crate::combat::DamageResult,
) -> bool {
    if target.is_player() || damage == 0 {
        return false;
    }
    count_damage(ctx, target, source, damage);
    let tap = if result == crate::combat::DamageResult::Dies {
        Tap::KillingBlow
    } else {
        Tap::Live
    };
    source.is_some_and(|unit| record_tag(ctx, target.guid, unit.guid, tap))
}

fn count_damage(
    ctx: &ReducerContext,
    target: &crate::WorldEntity,
    source: Option<&crate::WorldEntity>,
    damage: u32,
) {
    let from_player_or_self = source.is_some_and(|unit| {
        unit.guid == target.guid
            || unit.is_player()
            || (unit.owner_guid != 0 && lyracore_shared::guid::high(unit.owner_guid) == 0)
    });
    let rows = ctx.db.game_creature_damage_origin();
    let previous = rows.creature_guid().find(target.guid);
    let new = previous.is_none();
    let mut row = previous.unwrap_or(CreatureDamageOrigin {
        creature_guid: target.guid,
        player_damage: 0,
        other_damage: 0,
    });
    let counter = if from_player_or_self {
        &mut row.player_damage
    } else {
        &mut row.other_damage
    };
    *counter = counter.saturating_add(u64::from(damage));
    if new {
        rows.insert(row);
    } else {
        rows.creature_guid().update(row);
    }
}

pub(crate) fn reset_damage(ctx: &ReducerContext, guid: u64) {
    ctx.db
        .game_creature_damage_origin()
        .creature_guid()
        .delete(guid);
}

pub(crate) fn damage_share(ctx: &ReducerContext, guid: u64, raid_corpse: bool) -> f32 {
    // Unit::Kill can run without DealDamage. Both counters then start at zero.
    ctx.db
        .game_creature_damage_origin()
        .creature_guid()
        .find(guid)
        .unwrap_or(CreatureDamageOrigin {
            creature_guid: guid,
            player_damage: 0,
            other_damage: 0,
        })
        .xp_share(raid_corpse)
}

/// Debug kills simulate a lethal blow while leaving tap selection to the fixture.
#[cfg(feature = "debug_reducers")]
pub(crate) fn fixture_kill(ctx: &ReducerContext, target_guid: u64, killer_guid: u64) -> bool {
    let entities = ctx.db.game_world_entity();
    let Some(target) = entities
        .guid()
        .find(target_guid)
        .filter(|unit| !unit.dead && !unit.is_player())
    else {
        return false;
    };
    let killer = entities.guid().find(killer_guid);
    count_damage(ctx, &target, killer.as_ref(), target.health);
    crate::combat::kill_creature(ctx, target_guid, Some(killer_guid))
}

pub(crate) struct DeathEntitlement {
    pub tagger_guid: u64,
    pub group_id: Option<u64>,
    pub recipients: Vec<u64>,
    /// The paid Group's dead members whose body, released spirit or Corpse is in loot reward reach.
    pub fallen: Vec<FallenMember>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FallenMember {
    pub guid: u64,
    pub reach: FallenReach,
}

/// What brings a dead member into loot reward reach (vmangos `Player::IsAtGroupRewardDistance`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FallenReach {
    /// Its unreleased body.
    Body,
    /// Its released spirit, standing in reach.
    Ghost,
    /// Only its Corpse.
    Corpse,
}

impl DeathEntitlement {
    pub(crate) fn solo(guid: u64) -> Self {
        Self {
            tagger_guid: guid,
            group_id: None,
            recipients: vec![guid],
            fallen: Vec::new(),
        }
    }

    /// vmangos `Group::RewardGroupAtKill` pays nobody without a living member or the tagger in reach.
    pub(crate) fn pays(&self) -> bool {
        !self.recipients.is_empty() || self.fallen.iter().any(|f| f.guid == self.tagger_guid)
    }

    pub(crate) fn fallen_guids(&self) -> impl Iterator<Item = u64> + '_ {
        self.fallen.iter().map(|fallen| fallen.guid)
    }

    /// vmangos `RewardGroupAtKill_helper`: KilledMonster for the living and the unreleased dead.
    pub(crate) fn quest_credited(&self) -> Vec<u64> {
        if !self.pays() {
            return Vec::new();
        }
        let unreleased = self
            .fallen
            .iter()
            .filter(|fallen| fallen.reach == FallenReach::Body)
            .map(|fallen| fallen.guid);
        self.recipients.iter().copied().chain(unreleased).collect()
    }

    /// vmangos rolls and looter turns need the member itself in reach, not only its Corpse.
    pub(crate) fn takes_turns(&self, guid: u64) -> bool {
        !self
            .fallen
            .iter()
            .any(|fallen| fallen.guid == guid && fallen.reach == FallenReach::Corpse)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LiveLootTagEligibility {
    Available,
    Foreign,
    // Package API v5 callers match this exhaustively. The indexed live tap
    // lookup no longer scans a bounded member list, so it cannot hit this limit.
    #[allow(dead_code)]
    ReadLimit,
}

pub(crate) fn controlling_character(ctx: &ReducerContext, source_guid: u64) -> Option<u64> {
    let entities = ctx.db.game_world_entity();
    let source = entities.guid().find(source_guid)?;
    if source.is_player() {
        // vmangos `GetCharmerOrOwnerPlayerOrPlayerItself`: a charmed Character's charmer.
        let character = crate::spell::charm::answering_character(ctx, &source);
        return entities
            .guid()
            .find(character)
            .filter(|character| !character.dead)
            .map(|character| character.guid);
    }
    entities
        .guid()
        .find(source.owner_guid)
        .filter(|owner| owner.is_player() && !owner.dead)
        .map(|owner| owner.guid)
}

// TAPPED is stored; TAPPED_BY_PLAYER remains viewer-relative.
pub(crate) fn record_first_threat(
    ctx: &ReducerContext,
    creature_guid: u64,
    source_guid: u64,
) -> bool {
    record_tag(ctx, creature_guid, source_guid, Tap::Live)
}

pub(crate) fn tag_for_creator(ctx: &ReducerContext, creature_guid: u64, creator: u64) {
    record_tag(ctx, creature_guid, creator, Tap::Creator);
}

enum Tap {
    Creator,
    Live,
    KillingBlow,
}

fn record_tag(ctx: &ReducerContext, creature_guid: u64, source_guid: u64, tap: Tap) -> bool {
    let tags = ctx.db.game_creature_quest_tap();
    if tags.creature_guid().find(creature_guid).is_some() {
        return false;
    }

    let entities = ctx.db.game_world_entity();
    let Some(mut creature) = entities.guid().find(creature_guid) else {
        return false;
    };
    // vmangos tags any creature that is not a pet, a charmed one included.
    let owned = creature.owner_guid != 0
        && !crate::spell::charm::held(ctx, creature.guid)
            .is_some_and(|charm| !charm.holds_own_pet());
    if creature.is_player() || (owned && !matches!(tap, Tap::Creator)) || creature.dead {
        return false;
    }
    let Some(character_guid) = controlling_character(ctx, source_guid) else {
        return false;
    };

    let group = crate::group::active_group_of(ctx, character_guid);
    tags.insert(CreatureQuestTap {
        creature_guid,
        character_guid,
    });
    if let Some(membership) = group {
        ctx.db
            .game_creature_loot_tag_group()
            .insert(CreatureLootTagGroup {
                creature_guid,
                group_id: membership.group_id,
            });
    }
    // Unit::DealDamage assigns rights before Kill. Object::_SetUpdateBits
    // compares against the mirror at flush, so a lethal first hit exposes
    // only the corpse's viewer-specific flags, after AttackStop.
    if matches!(tap, Tap::KillingBlow) {
        return false;
    }
    let stored = (creature.dynamic_flags | lyracore_shared::constants::unit_dynamic_flags::TAPPED)
        & !lyracore_shared::constants::unit_dynamic_flags::TAPPED_BY_PLAYER;
    if creature.dynamic_flags != stored {
        creature.dynamic_flags = stored;
        creature.update(ctx);
    }
    true
}

// Unit::Kill keeps the killer as the tap if the original recipient cannot be
// found and there is no surviving tag-time Group. Never infer logout from a
// missing local entity alone on a split Realm.
fn payment_tap(
    tagger: u64,
    tag_group: Option<u64>,
    offline: bool,
    killer: Option<u64>,
) -> Option<u64> {
    if tag_group.is_none() && offline {
        killer
    } else {
        Some(tagger)
    }
}

pub(crate) fn kill_entitlement(
    ctx: &ReducerContext,
    target: &crate::WorldEntity,
    killer: Option<u64>,
) -> Option<DeathEntitlement> {
    let tagger = tagger(ctx, target.guid)?;
    let group = living_tag_group(ctx, target.guid);
    let offline = group.is_none()
        && !crate::online::is_online(ctx, tagger, crate::online::Online::SessionOrBody)
        && (crate::peer::role(ctx).is_none()
            || crate::helpers::character_by_guid(ctx, tagger).is_some()
            || crate::native::pvp::remote_kill::report(ctx, tagger).is_some_and(|p| !p.online));
    let tap = payment_tap(tagger, group, offline, killer)?;
    let at = crate::world::position(ctx, target);
    Some(entitlement_for(
        ctx,
        target.guid,
        (at.x, at.y, target.map_id, target.instance_id),
        tap,
        group,
    ))
}

// vmangos `Unit::Kill`: the living tag-time Group is paid, else the tagger's Group at the death,
// else the tagger alone wherever it is on the Shard (`Player::RewardSinglePlayerAtKill`).
pub(crate) fn death_entitlement(
    ctx: &ReducerContext,
    creature_guid: u64,
    x: f32,
    y: f32,
    map_id: u32,
    instance_id: u64,
) -> Option<DeathEntitlement> {
    Some(entitlement_for(
        ctx,
        creature_guid,
        (x, y, map_id, instance_id),
        tagger(ctx, creature_guid)?,
        living_tag_group(ctx, creature_guid),
    ))
}

fn entitlement_for(
    ctx: &ReducerContext,
    creature_guid: u64,
    (x, y, map_id, instance_id): (f32, f32, u32, u64),
    tagger_guid: u64,
    tag_group: Option<u64>,
) -> DeathEntitlement {
    let entities = ctx.db.game_world_entity();
    let Some(group_id) = tag_group.or_else(|| current_group_id(ctx, tagger_guid)) else {
        let recipients = entities
            .guid()
            .find(tagger_guid)
            .filter(|character| character.is_player())
            .map(|character| character.guid)
            .into_iter()
            .collect();
        return DeathEntitlement {
            tagger_guid,
            group_id: None,
            recipients,
            fallen: Vec::new(),
        };
    };
    let candidates = reward_candidates(
        tagger_guid,
        crate::group::members_of(ctx, group_id)
            .into_iter()
            .map(|member| member.character_guid),
    );
    let reach = entities.guid().find(creature_guid).map(|creature| {
        super::LootRewardReach::of_creature_at(ctx, &creature, map_id, instance_id, x, y)
    });
    let mut recipients = Vec::new();
    let mut fallen = Vec::new();
    if let Some(reach) = reach {
        for guid in candidates {
            let Some(character) = entities.guid().find(guid) else {
                if reach.includes_remote_corpse(ctx, guid) {
                    fallen.push(FallenMember {
                        guid,
                        reach: FallenReach::Corpse,
                    });
                }
                continue;
            };
            if !character.is_player() {
                continue;
            }
            let in_reach = reach.includes(ctx, &character);
            if !character.dead {
                if in_reach {
                    recipients.push(character.guid);
                }
                continue;
            }
            let released = character.player_flags & player_flags::GHOST != 0;
            // vmangos `IsAtGroupRewardDistance`: the dead also count at their Corpse.
            let fallen_reach = match (in_reach, released) {
                (true, false) => Some(FallenReach::Body),
                (true, true) => Some(FallenReach::Ghost),
                (false, _) => reach
                    .includes_corpse_of(ctx, character.guid)
                    .then_some(FallenReach::Corpse),
            };
            fallen.extend(fallen_reach.map(|fallen_reach| FallenMember {
                guid: character.guid,
                reach: fallen_reach,
            }));
        }
    }
    DeathEntitlement {
        tagger_guid,
        group_id: Some(group_id),
        recipients,
        fallen,
    }
}

// Group::RewardGroupAtKill visits current members and then the original tagger exactly once.
fn reward_candidates(tagger: u64, members: impl Iterator<Item = u64>) -> BTreeSet<u64> {
    members.chain([tagger]).collect()
}

/// Creature::GetLootRecipient followed by the recipient's current Group.
/// A surviving tag Group keeps the loot even if its original tagger left.
pub(crate) fn loot_recipient_party(ctx: &ReducerContext, creature_guid: u64) -> Vec<u64> {
    let Some(guid) = tagger(ctx, creature_guid) else {
        return Vec::new();
    };
    let group = living_tag_group(ctx, creature_guid).or_else(|| current_group_id(ctx, guid));
    if let Some(group) = group {
        crate::group::members_of(ctx, group)
            .into_iter()
            .map(|m| m.character_guid)
            .collect()
    } else {
        vec![guid]
    }
}

pub(crate) fn tagger(ctx: &ReducerContext, creature_guid: u64) -> Option<u64> {
    ctx.db
        .game_creature_quest_tap()
        .creature_guid()
        .find(creature_guid)
        .map(|tag| tag.character_guid)
}

// The tag-time Group, or None once it has disbanded.
fn living_tag_group(ctx: &ReducerContext, creature_guid: u64) -> Option<u64> {
    ctx.db
        .game_creature_loot_tag_group()
        .creature_guid()
        .find(creature_guid)
        .map(|group| group.group_id)
        .filter(|group_id| ctx.db.game_group().group_id().find(group_id).is_some())
}

// vmangos `Creature::IsTappedBy` and `Unit::Kill`: the tagger keeps credit after leaving a Group.
fn has_tag_rights(
    tagger_guid: u64,
    member_guid: u64,
    living_group_id: Option<u64>,
    member_group_id: Option<u64>,
) -> bool {
    member_guid == tagger_guid
        || living_group_id.is_some_and(|group_id| member_group_id == Some(group_id))
}

// vmangos loots to the living tagging Group: a tagger who left it gets rewards but no loot.
fn has_loot_rights(
    tagger_guid: u64,
    member_guid: u64,
    living_group_id: Option<u64>,
    member_group_id: Option<u64>,
) -> bool {
    if member_guid == tagger_guid {
        return living_group_id.is_none_or(|group_id| member_group_id == Some(group_id));
    }
    has_tag_rights(tagger_guid, member_guid, living_group_id, member_group_id)
}

fn current_group_id(ctx: &ReducerContext, character_guid: u64) -> Option<u64> {
    crate::group::active_group_of(ctx, character_guid).map(|membership| membership.group_id)
}

fn live_tap(ctx: &ReducerContext, creature: u64, player: u64) -> Option<bool> {
    LootRights::live(ctx, creature).for_viewer(ctx, player).tap
}

pub(crate) fn tapped_by(ctx: &ReducerContext, creature: u64, player: u64) -> bool {
    live_tap(ctx, creature, player) == Some(true)
}

pub(crate) fn live_loot_tag_eligibility(
    ctx: &ReducerContext,
    creature_guid: u64,
    character_guid: u64,
) -> LiveLootTagEligibility {
    if live_tap(ctx, creature_guid, character_guid) == Some(false) {
        LiveLootTagEligibility::Foreign
    } else {
        LiveLootTagEligibility::Available
    }
}

pub(crate) fn revoke_group_member(ctx: &ReducerContext, group_id: u64, character_guid: u64) {
    super::rolls::drop_departed_votes(ctx, group_id, character_guid);
}

// vmangos `Loot::FillPlayerDependentLoot` admits the dead in reach too.
fn loot_recipients(ctx: &ReducerContext, entitlement: &DeathEntitlement) -> Vec<u64> {
    if entitlement.group_id.is_none()
        && entitlement.recipients.is_empty()
        && crate::native::pvp::remote_kill::report(ctx, entitlement.tagger_guid)
            .is_some_and(|p| p.online)
    {
        return vec![entitlement.tagger_guid];
    }
    entitlement
        .recipients
        .iter()
        .copied()
        .chain(entitlement.fallen_guids())
        .filter(|guid| {
            has_loot_rights(
                entitlement.tagger_guid,
                *guid,
                entitlement.group_id,
                entitlement
                    .group_id
                    .and_then(|_| current_group_id(ctx, *guid)),
            )
        })
        .collect()
}

pub(crate) fn record_corpse_kill(
    ctx: &ReducerContext,
    corpse_guid: u64,
    entitlement: &DeathEntitlement,
) -> Vec<u64> {
    let kill_groups = ctx.db.game_corpse_kill_group();
    kill_groups.corpse_guid().delete(corpse_guid);
    if let Some(group_id) = entitlement.group_id {
        kill_groups.insert(CorpseKillGroup {
            corpse_guid,
            group_id,
            looter_guid: entitlement.tagger_guid,
        });
    }
    record_corpse_eligibility(ctx, corpse_guid, &loot_recipients(ctx, entitlement))
}

// vmangos `Unit::Kill` hands the loot recipient to the Group's looter for that kill.
pub(super) fn name_kill_looter(ctx: &ReducerContext, corpse_guid: u64, looter_guid: u64) {
    let kill_groups = ctx.db.game_corpse_kill_group();
    if let Some(mut kill) = kill_groups.corpse_guid().find(corpse_guid) {
        kill.looter_guid = looter_guid;
        kill_groups.corpse_guid().update(kill);
    }
}

pub(crate) fn record_corpse_eligibility(
    ctx: &ReducerContext,
    corpse_guid: u64,
    recipients: &[u64],
) -> Vec<u64> {
    let eligible = ctx.db.game_corpse_loot_eligible();
    for id in eligible
        .by_corpse()
        .filter(&corpse_guid)
        .map(|row| row.id)
        .collect::<Vec<_>>()
    {
        eligible.id().delete(id);
    }
    // GUID order breaks roll ties and sets the order of the loot draws.
    let mut recipients = recipients.to_vec();
    recipients.sort_unstable();
    recipients.dedup();
    for &eligible_guid in &recipients {
        eligible.insert(crate::CorpseLootEligible {
            id: 0,
            corpse_guid,
            eligible_guid,
        });
    }
    // A kill records eligibility while the creature is still alive. Its
    // death update publishes the new flags once the corpse is ready.
    if let Some(corpse) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(corpse_guid)
        .filter(|unit| unit.dead)
    {
        crate::native::visibility::loot_flags(ctx, &corpse);
    }
    recipients
}

pub(crate) fn corpse_eligible_recipients(ctx: &ReducerContext, corpse_guid: u64) -> Vec<u64> {
    ctx.db
        .game_corpse_loot_eligible()
        .by_corpse()
        .filter(&corpse_guid)
        .map(|row| row.eligible_guid)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub(crate) fn corpse_eligible_for_access(recipients: &[u64], actor_guid: u64) -> bool {
    recipients.binary_search(&actor_guid).is_ok()
}

#[cfg(feature = "debug_reducers")]
pub(crate) fn corpse_access_gate(
    ctx: &ReducerContext,
    actor_guid: u64,
    corpse_guid: u64,
) -> Result<(), String> {
    corpse_access(ctx, actor_guid, corpse_guid).map_err(|refusal| {
        super::refused(
            refusal,
            &format!("actor_guid={actor_guid} corpse_guid={corpse_guid}"),
        )
    })
}

// Empty corpse eligibility refuses everyone; GameObjects do not use Loot Tags.
pub(crate) fn corpse_access(
    ctx: &ReducerContext,
    actor_guid: u64,
    corpse_guid: u64,
) -> Result<(), LootRefusal> {
    LootRights::corpse(ctx, corpse_guid)
        .for_viewer(ctx, actor_guid)
        .allowed
        .then_some(())
        .ok_or(LootRefusal::LootTagIneligible)
}

pub(super) fn skin_access(
    ctx: &ReducerContext,
    actor: u64,
    corpse: u64,
) -> Result<(), LootRefusal> {
    use crate::creatures::tick::game_creature_corpse_timer;
    let public = ctx
        .db
        .game_creature_corpse_timer()
        .creature_guid()
        .find(corpse)
        .is_some_and(|timer| {
            crate::time::now(ctx).to_micros_since_unix_epoch() >= timer.public_skinning_micros
        });
    let Some(kill) = ctx.db.game_corpse_kill_group().corpse_guid().find(corpse) else {
        return solo_skin_access(&corpse_eligible_recipients(ctx, corpse), actor, public);
    };
    if public {
        return Ok(());
    }
    has_tag_rights(
        kill.looter_guid,
        actor,
        Some(kill.group_id),
        current_group_id(ctx, actor),
    )
    .then_some(())
    .ok_or(LootRefusal::LootTagIneligible)
}

// The timer releases an existing tap. A kill without a recipient never grants skinning.
fn solo_skin_access(recipients: &[u64], actor: u64, public: bool) -> Result<(), LootRefusal> {
    (if public {
        !recipients.is_empty()
    } else {
        corpse_eligible_for_access(recipients, actor)
    })
    .then_some(())
    .ok_or(LootRefusal::LootTagIneligible)
}

/// Eligibility is fixed at death. A viewer's Group can change between broadcasts.
pub(crate) struct LootRights {
    eligible: Option<BTreeSet<u64>>,
    looter: Option<u64>,
    group: Option<u64>,
    disbanded: bool,
}

#[derive(Debug, PartialEq)]
pub(crate) struct ViewerRights {
    pub(crate) allowed: bool,
    pub(crate) tap: Option<bool>,
}

impl LootRights {
    pub(crate) fn live(ctx: &ReducerContext, creature: u64) -> Self {
        let looter = tagger(ctx, creature);
        Self {
            eligible: None,
            looter,
            group: looter.and_then(|_| living_tag_group(ctx, creature)),
            disbanded: false,
        }
    }

    pub(crate) fn corpse(ctx: &ReducerContext, corpse: u64) -> Self {
        let mut eligible = ctx
            .db
            .game_corpse_loot_eligible()
            .by_corpse()
            .filter(corpse)
            .map(|row| row.eligible_guid)
            .peekable();
        let kill = ctx.db.game_corpse_kill_group().corpse_guid().find(corpse);
        let group = kill.as_ref().map(|kill| kill.group_id);
        let looter = kill
            .map(|kill| kill.looter_guid)
            .or_else(|| eligible.peek().copied());
        Self {
            eligible: Some(eligible.collect()),
            looter,
            group,
            disbanded: group.is_some_and(|id| ctx.db.game_group().group_id().find(id).is_none()),
        }
    }

    pub(crate) fn for_viewer(&self, ctx: &ReducerContext, viewer: u64) -> ViewerRights {
        self.rights(
            viewer,
            self.group.and_then(|_| current_group_id(ctx, viewer)),
        )
    }

    // Creature::IsTappedBy follows the looter even if the viewer can no longer loot.
    fn rights(&self, viewer: u64, membership: Option<u64>) -> ViewerRights {
        // Once the kill Group disbands, only its looter can still take the loot.
        let allowed = self.eligible.as_ref().is_none_or(|eligible| {
            eligible.contains(&viewer)
                && if self.disbanded {
                    self.looter == Some(viewer)
                } else {
                    self.group.is_none() || self.group == membership
                }
        });
        let tap = self
            .looter
            .map(|owner| has_tag_rights(owner, viewer, self.group, membership));
        ViewerRights { allowed, tap }
    }
}

/// Whether `actor_guid` was eligible for the corpse at the kill, whatever Group it is in now.
pub(crate) fn corpse_eligibility(
    ctx: &ReducerContext,
    actor_guid: u64,
    corpse_guid: u64,
) -> Result<(), LootRefusal> {
    if corpse_eligible_for_access(&corpse_eligible_recipients(ctx, corpse_guid), actor_guid) {
        return Ok(());
    }
    Err(LootRefusal::LootTagIneligible)
}

pub(crate) fn clear(ctx: &ReducerContext, creature_guid: u64) {
    ctx.db
        .game_creature_quest_tap()
        .creature_guid()
        .delete(creature_guid);
    ctx.db
        .game_creature_loot_tag_group()
        .creature_guid()
        .delete(creature_guid);
    let members = ctx.db.game_creature_quest_tap_member();
    for member in members
        .by_creature()
        .filter(&creature_guid)
        .collect::<Vec<_>>()
    {
        members.id().delete(member.id);
    }

    let entities = ctx.db.game_world_entity();
    if let Some(mut creature) = entities.guid().find(creature_guid) {
        let tag_flags = lyracore_shared::constants::unit_dynamic_flags::TAPPED
            | lyracore_shared::constants::unit_dynamic_flags::TAPPED_BY_PLAYER;
        if creature.dynamic_flags & tag_flags != 0 {
            creature.dynamic_flags &= !tag_flags;
            creature.update(ctx);
        }
    }
}

#[cfg(feature = "debug_reducers")]
const LOOT_TAG_FIXTURE_ENTRY: u32 = lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
#[cfg(feature = "debug_reducers")]
const LOOT_TAG_FIXTURE_GROUP: u64 = 5_093_850;
#[cfg(feature = "debug_reducers")]
const LOOT_TAG_FIXTURE_CHARACTER_A: u64 = 5_093_851;
#[cfg(feature = "debug_reducers")]
const LOOT_TAG_FIXTURE_CHARACTER_B: u64 = 5_093_852;
#[cfg(feature = "debug_reducers")]
const LOOT_TAG_FIXTURE_CHARACTER_C: u64 = 5_093_853;
#[cfg(feature = "debug_reducers")]
const LOOT_TAG_FIXTURE_CHARACTER_D: u64 = 5_093_854;
#[cfg(feature = "debug_reducers")]
const LOOT_TAG_FIXTURE_CHARACTER_E: u64 = 5_093_855;
#[cfg(feature = "debug_reducers")]
const LOOT_TAG_FIXTURE_CHARACTER_F: u64 = 5_093_856;
#[cfg(feature = "debug_reducers")]
const LOOT_TAG_FIXTURE_DISBAND_GROUP: u64 = 5_093_860;
#[cfg(feature = "debug_reducers")]
const LOOT_TAG_FIXTURE_DEPARTURE_GROUP: u64 = 5_093_861;
#[cfg(feature = "debug_reducers")]
const LOOT_TAG_FIXTURE_ABSENT_GROUP: u64 = 5_093_862;
#[cfg(feature = "debug_reducers")]
const LOOT_TAG_FIXTURE_JOINED_GROUP: u64 = 5_093_863;
#[cfg(feature = "debug_reducers")]
const LOOT_TAG_FIXTURE_KILL_GROUP: u64 = 5_093_864;
#[cfg(feature = "debug_reducers")]
const LOOT_TAG_FIXTURE_ORPHAN_GROUP: u64 = 5_093_865;

#[cfg(feature = "debug_reducers")]
#[spacetimedb::reducer]
#[allow(clippy::too_many_lines)]
pub fn debug_verify_loot_tag_fixture(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let origin = ctx
        .db
        .game_creature_template()
        .entry()
        .find(LOOT_TAG_FIXTURE_ENTRY)
        .ok_or_else(|| "Loot Tag fixture creature template is missing".to_string())?;
    let base_x = -8_900.0;
    for (guid, x) in [
        (LOOT_TAG_FIXTURE_CHARACTER_A, base_x),
        (LOOT_TAG_FIXTURE_CHARACTER_B, base_x + 1.0),
        (LOOT_TAG_FIXTURE_CHARACTER_C, base_x + 2.0),
        (LOOT_TAG_FIXTURE_CHARACTER_D, base_x + 3.0),
        (LOOT_TAG_FIXTURE_CHARACTER_E, base_x + 4.0),
        (LOOT_TAG_FIXTURE_CHARACTER_F, base_x + 5.0),
    ] {
        insert_fixture_entity(ctx, &origin, guid, x, true, 0);
    }
    let first_tag = fixture_creature_guid(1);
    insert_fixture_entity(ctx, &origin, first_tag, base_x, false, 0);
    crate::threat::add_threat(ctx, first_tag, LOOT_TAG_FIXTURE_CHARACTER_B, 10);
    if tagger(ctx, first_tag).is_some() {
        return Err("non-damaging threat awarded a Loot Tag".to_string());
    }
    record_first_threat(ctx, first_tag, LOOT_TAG_FIXTURE_CHARACTER_A);
    crate::threat::add_threat(ctx, first_tag, LOOT_TAG_FIXTURE_CHARACTER_B, 100);
    expect_tagger(ctx, first_tag, LOOT_TAG_FIXTURE_CHARACTER_A)?;

    let aggression = fixture_creature_guid(2);
    insert_fixture_entity(ctx, &origin, aggression, base_x, false, 0);
    crate::combat::arm_creature_engagement(ctx, aggression, LOOT_TAG_FIXTURE_CHARACTER_A, false);
    if tagger(ctx, aggression).is_some() {
        return Err("creature aggression created a Loot Tag".to_string());
    }
    crate::combat::disengage(ctx, aggression);

    let pet = fixture_creature_guid(3);
    insert_fixture_entity(
        ctx,
        &origin,
        pet,
        base_x,
        false,
        LOOT_TAG_FIXTURE_CHARACTER_B,
    );
    let pet_target = fixture_creature_guid(4);
    insert_fixture_entity(ctx, &origin, pet_target, base_x, false, 0);
    record_first_threat(ctx, pet_target, pet);
    expect_tagger(ctx, pet_target, LOOT_TAG_FIXTURE_CHARACTER_B)?;

    let tagless = fixture_creature_guid(5);
    insert_fixture_entity(ctx, &origin, tagless, base_x, false, 0);
    let mut tagless_live = ctx
        .db
        .game_world_entity()
        .guid()
        .find(tagless)
        .ok_or_else(|| "tag-less fixture creature is missing".to_string())?;
    tagless_live.money = 17;
    tagless_live.dynamic_flags |= lyracore_shared::constants::unit_dynamic_flags::LOOTABLE;
    tagless_live.update(ctx);
    ctx.db.game_corpse_loot().insert(crate::CorpseLoot {
        id: 0,
        corpse_guid: tagless,
        slot: 0,
        item_entry: 25,
        count: 1,
        quest_only: false,
        reserved_for: 0,
        designated_looter_guid: 0,
        master_only: false,
        under_threshold: false,
        withheld: false,
        random_property_id: 0,
        condition_id: 0,
        won: false,
    });
    let tagless_xp = entity_xp(ctx, LOOT_TAG_FIXTURE_CHARACTER_B)?;
    if !crate::combat::kill_creature(ctx, tagless, Some(LOOT_TAG_FIXTURE_CHARACTER_B)) {
        return Err("tag-less fixture creature did not die".to_string());
    }
    let tagless_corpse = ctx
        .db
        .game_world_entity()
        .guid()
        .find(tagless)
        .ok_or_else(|| "tag-less corpse disappeared".to_string())?;
    if tagless_corpse.money != 0
        || tagless_corpse.dynamic_flags & lyracore_shared::constants::unit_dynamic_flags::LOOTABLE
            != 0
        || entity_xp(ctx, LOOT_TAG_FIXTURE_CHARACTER_B)? != tagless_xp
        || !corpse_eligible_recipients(ctx, tagless).is_empty()
        || ctx
            .db
            .game_corpse_loot()
            .by_corpse()
            .filter(&tagless)
            .next()
            .is_some()
    {
        return Err("tag-less death produced player rewards or loot".to_string());
    }

    let group = ctx.db.game_group().insert(crate::Group {
        group_id: LOOT_TAG_FIXTURE_GROUP,
        leader_guid: LOOT_TAG_FIXTURE_CHARACTER_A,
        loot_method: crate::group::loot_method::GROUP,
        loot_threshold: 2,
        rr_cursor: 0,
        master_looter_guid: 0,
        group_type: 0,
    });
    let members = ctx.db.game_group_member();
    for character_guid in [
        LOOT_TAG_FIXTURE_CHARACTER_A,
        LOOT_TAG_FIXTURE_CHARACTER_C,
        LOOT_TAG_FIXTURE_CHARACTER_D,
    ] {
        members.insert(crate::GroupMember {
            id: 0,
            group_id: group.group_id,
            character_guid,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            raid_slot: 0,
        });
    }
    let grouped = fixture_creature_guid(6);
    insert_fixture_entity(ctx, &origin, grouped, base_x, false, 0);
    record_first_threat(ctx, grouped, LOOT_TAG_FIXTURE_CHARACTER_A);
    expect_live_loot_tag_eligibility(
        ctx,
        grouped,
        LOOT_TAG_FIXTURE_CHARACTER_C,
        LiveLootTagEligibility::Available,
    )?;
    members.insert(crate::GroupMember {
        id: 0,
        group_id: group.group_id,
        character_guid: LOOT_TAG_FIXTURE_CHARACTER_E,
        owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
        raid_slot: 0,
    });
    expect_live_loot_tag_eligibility(
        ctx,
        grouped,
        LOOT_TAG_FIXTURE_CHARACTER_E,
        LiveLootTagEligibility::Available,
    )?;
    crate::group::remove_member(
        ctx,
        LOOT_TAG_FIXTURE_CHARACTER_C,
        crate::group::Departure::Left,
    );
    members.insert(crate::GroupMember {
        id: 0,
        group_id: group.group_id,
        character_guid: LOOT_TAG_FIXTURE_CHARACTER_C,
        owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
        raid_slot: 0,
    });
    expect_live_loot_tag_eligibility(
        ctx,
        grouped,
        LOOT_TAG_FIXTURE_CHARACTER_C,
        LiveLootTagEligibility::Available,
    )?;
    move_fixture_entity(ctx, LOOT_TAG_FIXTURE_CHARACTER_D, base_x + 100.0)?;
    expect_live_loot_tag_eligibility(
        ctx,
        grouped,
        LOOT_TAG_FIXTURE_CHARACTER_D,
        LiveLootTagEligibility::Available,
    )?;
    let eligible = [
        LOOT_TAG_FIXTURE_CHARACTER_A,
        LOOT_TAG_FIXTURE_CHARACTER_C,
        LOOT_TAG_FIXTURE_CHARACTER_E,
    ];
    kill_and_expect_rewards(
        ctx,
        grouped,
        LOOT_TAG_FIXTURE_CHARACTER_B,
        &eligible,
        &[LOOT_TAG_FIXTURE_CHARACTER_B, LOOT_TAG_FIXTURE_CHARACTER_D],
        &eligible,
    )?;

    let departed_tagger = fixture_creature_guid(14);
    insert_fixture_entity(ctx, &origin, departed_tagger, base_x, false, 0);
    record_first_threat(ctx, departed_tagger, LOOT_TAG_FIXTURE_CHARACTER_A);
    crate::group::remove_member(
        ctx,
        LOOT_TAG_FIXTURE_CHARACTER_A,
        crate::group::Departure::Left,
    );
    expect_live_loot_tag_eligibility(
        ctx,
        departed_tagger,
        LOOT_TAG_FIXTURE_CHARACTER_E,
        LiveLootTagEligibility::Available,
    )?;
    crate::group::remove_member(
        ctx,
        LOOT_TAG_FIXTURE_CHARACTER_C,
        crate::group::Departure::Left,
    );
    crate::group::remove_member(
        ctx,
        LOOT_TAG_FIXTURE_CHARACTER_D,
        crate::group::Departure::Left,
    );
    revoke_group_member(ctx, LOOT_TAG_FIXTURE_GROUP, LOOT_TAG_FIXTURE_CHARACTER_E);
    expect_live_loot_tag_eligibility(
        ctx,
        departed_tagger,
        LOOT_TAG_FIXTURE_CHARACTER_E,
        LiveLootTagEligibility::Foreign,
    )?;
    expect_live_loot_tag_eligibility(
        ctx,
        departed_tagger,
        LOOT_TAG_FIXTURE_CHARACTER_A,
        LiveLootTagEligibility::Available,
    )?;

    verify_tagger_departures(ctx, &origin, base_x)?;
    verify_payment_at_the_death(ctx, &origin, base_x)?;

    let retained = fixture_creature_guid(7);
    insert_fixture_entity(ctx, &origin, retained, base_x, false, 0);
    record_first_threat(ctx, retained, LOOT_TAG_FIXTURE_CHARACTER_F);
    crate::combat::arm_creature_engagement(ctx, retained, LOOT_TAG_FIXTURE_CHARACTER_F, false);
    crate::MeleeAttack::insert(
        ctx,
        crate::MeleeAttack {
            attacker_guid: LOOT_TAG_FIXTURE_CHARACTER_B,
            target_guid: retained,
            last_swing_ms: 0,
            ranged_spell_id: 0,
            last_offhand_swing_ms: 0,
            rout_ends_ms: 0,
            rout_remaining_ms: None,
            rout_resume_ms: 0,
            pursuit_ends_ms: 0,
            leash_x: 0.0,
            leash_y: 0.0,
            swing_error: 0,
            swing_check_ms: 0,
            swing_interval_ms: 0,
            offhand_swing_interval_ms: 0,
            unreachable_since_ms: 0,
            chase_failed: false,
            chase_sample: None,
        },
    );
    crate::combat::kill_player(
        ctx,
        LOOT_TAG_FIXTURE_CHARACTER_F,
        LOOT_TAG_FIXTURE_CHARACTER_B,
    );
    expect_tagger(ctx, retained, LOOT_TAG_FIXTURE_CHARACTER_F)?;
    crate::combat::disengage(ctx, retained);
    if tagger(ctx, retained).is_some()
        || ctx
            .db
            .game_world_entity()
            .guid()
            .find(retained)
            .is_some_and(|entity| {
                entity.dynamic_flags
                    & (lyracore_shared::constants::unit_dynamic_flags::TAPPED
                        | lyracore_shared::constants::unit_dynamic_flags::TAPPED_BY_PLAYER)
                    != 0
            })
    {
        return Err("disengage retained the Loot Tag or stored tag flags".to_string());
    }

    let healed_target = fixture_creature_guid(8);
    insert_fixture_entity(ctx, &origin, healed_target, base_x, false, 0);
    crate::combat::arm_creature_engagement(ctx, healed_target, LOOT_TAG_FIXTURE_CHARACTER_A, false);
    crate::threat::add_heal_threat(
        ctx,
        LOOT_TAG_FIXTURE_CHARACTER_B,
        LOOT_TAG_FIXTURE_CHARACTER_A,
        20,
    );
    if tagger(ctx, healed_target).is_some() {
        return Err("healing threat awarded a Loot Tag".to_string());
    }

    let taunted = fixture_creature_guid(9);
    insert_fixture_entity(ctx, &origin, taunted, base_x, false, 0);
    // Effect 114 only copies an existing victim's threat. Charm release starts
    // combat without a tag, and copying that threat still deals no damage.
    crate::threat::taunt(ctx, taunted, LOOT_TAG_FIXTURE_CHARACTER_A);
    if tagger(ctx, taunted).is_some() {
        return Err("taunting an idle creature awarded a Loot Tag".to_string());
    }
    crate::combat::arm_creature_engagement(ctx, taunted, LOOT_TAG_FIXTURE_CHARACTER_B, false);
    crate::threat::add_charm_threat(ctx, taunted, LOOT_TAG_FIXTURE_CHARACTER_B, 10);
    crate::threat::taunt(ctx, taunted, LOOT_TAG_FIXTURE_CHARACTER_A);
    if tagger(ctx, taunted).is_some() {
        return Err("copying threat awarded a Loot Tag".to_string());
    }

    let lethal = fixture_creature_guid(10);
    insert_fixture_entity(ctx, &origin, lethal, base_x, false, 0);
    let damage = crate::combat::final_damage(ctx, lethal, u32::MAX);
    let outcome = crate::combat::apply_hit(
        ctx,
        LOOT_TAG_FIXTURE_CHARACTER_B,
        lethal,
        damage,
        crate::combat::Hit::weapon(crate::combat::HitSource::MainHand, false),
    );
    let lethal_corpse_has_tag_flags =
        ctx.db
            .game_world_entity()
            .guid()
            .find(lethal)
            .is_some_and(|entity| {
                entity.dynamic_flags
                    & (lyracore_shared::constants::unit_dynamic_flags::TAPPED
                        | lyracore_shared::constants::unit_dynamic_flags::TAPPED_BY_PLAYER)
                    != 0
            });
    if !outcome.killed
        || corpse_eligible_recipients(ctx, lethal) != vec![LOOT_TAG_FIXTURE_CHARACTER_B]
        || tagger(ctx, lethal).is_some()
        || lethal_corpse_has_tag_flags
    {
        return Err(
            "a lethal first hit missed eligibility or retained its live Loot Tag".to_string(),
        );
    }

    verify_corpse_loot_gates(ctx, &origin, base_x)?;

    Ok(())
}

#[cfg(feature = "debug_reducers")]
fn verify_tagger_departures(
    ctx: &ReducerContext,
    origin: &crate::CreatureTemplate,
    x: f32,
) -> Result<(), String> {
    const A: u64 = LOOT_TAG_FIXTURE_CHARACTER_A;
    const B: u64 = LOOT_TAG_FIXTURE_CHARACTER_B;
    const E: u64 = LOOT_TAG_FIXTURE_CHARACTER_E;
    use LiveLootTagEligibility::{Available, Foreign};

    insert_fixture_group(ctx, LOOT_TAG_FIXTURE_DISBAND_GROUP, A, &[A, B]);
    let disbanded = tagged_fixture_creature(ctx, origin, 15, x, A)?;
    crate::group::remove_member(ctx, B, crate::group::Departure::Left);
    expect_live_loot_tag_eligibility(ctx, disbanded, A, Available)?;
    expect_live_loot_tag_eligibility(ctx, disbanded, B, Foreign)?;
    expect_entitlement(ctx, disbanded, None, &[A])?;
    kill_and_expect_rewards(ctx, disbanded, A, &[A], &[B], &[A])?;

    insert_fixture_group(ctx, LOOT_TAG_FIXTURE_DEPARTURE_GROUP, A, &[A, B, E]);
    let member_left = tagged_fixture_creature(ctx, origin, 16, x, A)?;
    crate::group::remove_member(ctx, B, crate::group::Departure::Left);
    expect_live_loot_tag_eligibility(ctx, member_left, A, Available)?;
    expect_live_loot_tag_eligibility(ctx, member_left, E, Available)?;
    expect_live_loot_tag_eligibility(ctx, member_left, B, Foreign)?;
    expect_entitlement(
        ctx,
        member_left,
        Some(LOOT_TAG_FIXTURE_DEPARTURE_GROUP),
        &[A, E],
    )?;
    kill_and_expect_rewards(ctx, member_left, E, &[A, E], &[B], &[A, E])?;

    insert_fixture_member(ctx, LOOT_TAG_FIXTURE_DEPARTURE_GROUP, B);
    let tagger_left = tagged_fixture_creature(ctx, origin, 17, x, A)?;
    crate::group::remove_member(ctx, A, crate::group::Departure::Left);
    expect_live_loot_tag_eligibility(ctx, tagger_left, A, Available)?;
    expect_live_loot_tag_eligibility(ctx, tagger_left, B, Available)?;
    expect_live_loot_tag_eligibility(ctx, tagger_left, E, Available)?;
    expect_entitlement(
        ctx,
        tagger_left,
        Some(LOOT_TAG_FIXTURE_DEPARTURE_GROUP),
        &[A, B, E],
    )?;
    kill_and_expect_rewards(ctx, tagger_left, B, &[A, B, E], &[], &[B, E])?;

    const C: u64 = LOOT_TAG_FIXTURE_CHARACTER_C;
    const D: u64 = LOOT_TAG_FIXTURE_CHARACTER_D;
    move_fixture_entity(ctx, C, x + 100.0)?;
    insert_fixture_group(ctx, LOOT_TAG_FIXTURE_ABSENT_GROUP, A, &[A, C, D]);
    let alone = tagged_fixture_creature(ctx, origin, 18, x, A)?;
    crate::group::remove_member(ctx, A, crate::group::Departure::Left);
    expect_entitlement(ctx, alone, Some(LOOT_TAG_FIXTURE_ABSENT_GROUP), &[A])?;
    kill_and_expect_rewards(ctx, alone, A, &[A], &[], &[])?;

    // Leave no Group behind: later checks tag with B and E.
    crate::group::remove_member(ctx, B, crate::group::Departure::Left);
    crate::group::remove_member(ctx, C, crate::group::Departure::Left);
    Ok(())
}

#[cfg(feature = "debug_reducers")]
fn verify_payment_at_the_death(
    ctx: &ReducerContext,
    origin: &crate::CreatureTemplate,
    x: f32,
) -> Result<(), String> {
    const A: u64 = LOOT_TAG_FIXTURE_CHARACTER_A;
    const B: u64 = LOOT_TAG_FIXTURE_CHARACTER_B;
    const E: u64 = LOOT_TAG_FIXTURE_CHARACTER_E;
    const F: u64 = LOOT_TAG_FIXTURE_CHARACTER_F;
    use crate::group::Departure::Left;

    let joined = tagged_fixture_creature(ctx, origin, 19, x, A)?;
    insert_fixture_group(ctx, LOOT_TAG_FIXTURE_JOINED_GROUP, A, &[A, B]);
    expect_live_loot_tag_eligibility(ctx, joined, B, LiveLootTagEligibility::Foreign)?;
    expect_entitlement(ctx, joined, Some(LOOT_TAG_FIXTURE_JOINED_GROUP), &[A, B])?;
    kill_and_expect_rewards(ctx, joined, B, &[A, B], &[E], &[A, B])?;
    crate::group::remove_member(ctx, B, Left);
    corpse_access_gate(ctx, A, joined)?;
    expect_loot_tag_refusal(corpse_access_gate(ctx, B, joined))?;

    insert_fixture_group(ctx, LOOT_TAG_FIXTURE_KILL_GROUP, A, &[A, B, E, F]);
    let left_after = tagged_fixture_creature(ctx, origin, 20, x, A)?;
    kill_and_expect_rewards(ctx, left_after, A, &[A, B, E, F], &[], &[A, B, E, F])?;
    crate::group::remove_member(ctx, B, Left);
    expect_loot_tag_refusal(corpse_access_gate(ctx, B, left_after))?;
    // Skinning is still private immediately after the kill.
    expect_loot_tag_refusal(
        crate::loot::reach_corpse_to_skin(ctx, B, left_after)
            .map(drop)
            .map_err(|refusal| refusal.as_tag().to_string()),
    )?;
    crate::loot::reach_corpse_to_skin(ctx, E, left_after)
        .map_err(|refusal| refusal.as_tag().to_string())?;
    corpse_access_gate(ctx, E, left_after)?;
    crate::group::remove_member(ctx, A, Left);
    expect_loot_tag_refusal(corpse_access_gate(ctx, A, left_after))?;
    crate::group::remove_member(ctx, E, Left);
    corpse_access_gate(ctx, A, left_after)?;
    expect_loot_tag_refusal(corpse_access_gate(ctx, E, left_after))?;
    expect_loot_tag_refusal(corpse_access_gate(ctx, F, left_after))?;

    insert_fixture_group(ctx, LOOT_TAG_FIXTURE_ORPHAN_GROUP, A, &[A, B, E]);
    let orphaned = tagged_fixture_creature(ctx, origin, 23, x, A)?;
    crate::group::remove_member(ctx, A, Left);
    kill_and_expect_rewards(ctx, orphaned, B, &[A, B, E], &[], &[B, E])?;
    corpse_access_gate(ctx, B, orphaned)?;
    corpse_access_gate(ctx, E, orphaned)?;
    // Creature::GetLootRecipient falls back to A on disband. Neither eligible
    // member inherits A's access, and A was outside the Group at the kill.
    crate::group::remove_member(ctx, B, Left);
    if corpse_eligible_recipients(ctx, orphaned) != [B, E] {
        return Err("disband changed eligibility recorded at the kill".to_string());
    }
    expect_loot_tag_refusal(corpse_access_gate(ctx, B, orphaned))?;
    expect_loot_tag_refusal(corpse_access_gate(ctx, E, orphaned))?;
    expect_loot_tag_refusal(corpse_access_gate(ctx, A, orphaned))?;

    let far = tagged_fixture_creature(ctx, origin, 21, x, E)?;
    move_fixture_entity(ctx, E, x + 500.0)?;
    expect_entitlement(ctx, far, None, &[E])?;
    kill_and_expect_rewards(ctx, far, B, &[E], &[A], &[E])?;

    let dead = tagged_fixture_creature(ctx, origin, 22, x, E)?;
    set_fixture_dead(ctx, E, true)?;
    expect_entitlement(ctx, dead, None, &[E])?;
    kill_and_expect_rewards(ctx, dead, B, &[], &[E], &[E])?;
    set_fixture_dead(ctx, E, false)?;
    move_fixture_entity(ctx, E, x + 4.0)
}

#[cfg(feature = "debug_reducers")]
fn set_fixture_dead(ctx: &ReducerContext, guid: u64, dead: bool) -> Result<(), String> {
    let mut entity = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .ok_or_else(|| format!("Loot Tag fixture entity {guid} is missing"))?;
    entity.dead = dead;
    entity.update(ctx);
    Ok(())
}

#[cfg(feature = "debug_reducers")]
fn insert_fixture_group(ctx: &ReducerContext, group_id: u64, leader_guid: u64, members: &[u64]) {
    ctx.db.game_group().insert(crate::Group {
        group_id,
        leader_guid,
        loot_method: crate::group::loot_method::FFA,
        loot_threshold: 2,
        rr_cursor: 0,
        master_looter_guid: 0,
        group_type: 0,
    });
    for character_guid in members {
        insert_fixture_member(ctx, group_id, *character_guid);
    }
}

#[cfg(feature = "debug_reducers")]
fn insert_fixture_member(ctx: &ReducerContext, group_id: u64, character_guid: u64) {
    ctx.db.game_group_member().insert(crate::GroupMember {
        id: 0,
        group_id,
        character_guid,
        owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
        raid_slot: 0,
    });
}

#[cfg(feature = "debug_reducers")]
fn tagged_fixture_creature(
    ctx: &ReducerContext,
    origin: &crate::CreatureTemplate,
    low: u32,
    x: f32,
    tagger_guid: u64,
) -> Result<u64, String> {
    let creature = fixture_creature_guid(low);
    insert_fixture_entity(ctx, origin, creature, x, false, 0);
    record_first_threat(ctx, creature, tagger_guid);
    expect_tagger(ctx, creature, tagger_guid)?;
    Ok(creature)
}

#[cfg(feature = "debug_reducers")]
fn expect_entitlement(
    ctx: &ReducerContext,
    creature_guid: u64,
    group_id: Option<u64>,
    recipients: &[u64],
) -> Result<(), String> {
    let creature = ctx
        .db
        .game_world_entity()
        .guid()
        .find(creature_guid)
        .ok_or_else(|| format!("tagged creature {creature_guid} is missing"))?;
    let at = crate::world::position(ctx, &creature);
    let entitlement = death_entitlement(
        ctx,
        creature_guid,
        at.x,
        at.y,
        creature.map_id,
        creature.instance_id,
    )
    .ok_or_else(|| format!("creature {creature_guid} lost its Loot Tag"))?;
    if entitlement.group_id == group_id && entitlement.recipients == recipients {
        Ok(())
    } else {
        Err(format!(
            "creature {creature_guid} entitled {:?} of Group {:?}, expected {recipients:?} of Group {group_id:?}",
            entitlement.recipients, entitlement.group_id
        ))
    }
}

#[cfg(feature = "debug_reducers")]
fn kill_and_expect_rewards(
    ctx: &ReducerContext,
    creature_guid: u64,
    killer_guid: u64,
    rewarded: &[u64],
    unrewarded: &[u64],
    corpse_eligible: &[u64],
) -> Result<(), String> {
    // A level-up resets experience, so progress is level and experience together.
    let progress = |guid: u64| {
        ctx.db
            .game_world_entity()
            .guid()
            .find(guid)
            .map(|entity| (entity.level, entity.xp))
            .ok_or_else(|| format!("Loot Tag fixture Character {guid} is missing"))
    };
    let before_rewarded: Vec<_> = rewarded
        .iter()
        .map(|guid| progress(*guid))
        .collect::<Result<_, _>>()?;
    let before_unrewarded: Vec<_> = unrewarded
        .iter()
        .map(|guid| progress(*guid))
        .collect::<Result<_, _>>()?;
    if !fixture_kill(ctx, creature_guid, killer_guid) {
        return Err(format!("fixture creature {creature_guid} did not die"));
    }
    for (guid, before) in rewarded.iter().zip(before_rewarded) {
        if progress(*guid)? == before {
            return Err(format!(
                "Character {guid} got no experience from creature {creature_guid}"
            ));
        }
    }
    for (guid, before) in unrewarded.iter().zip(before_unrewarded) {
        if progress(*guid)? != before {
            return Err(format!(
                "Character {guid} got experience from creature {creature_guid} without Loot Tag rights"
            ));
        }
    }
    if corpse_eligible_recipients(ctx, creature_guid) != corpse_eligible {
        return Err(format!(
            "creature {creature_guid} corpse eligibility was {:?}, expected {corpse_eligible:?}",
            corpse_eligible_recipients(ctx, creature_guid)
        ));
    }
    Ok(())
}

#[cfg(feature = "debug_reducers")]
fn verify_corpse_loot_gates(
    ctx: &ReducerContext,
    origin: &crate::CreatureTemplate,
    x: f32,
) -> Result<(), String> {
    const ITEM_ENTRY: u32 = 2318; // Light Leather
    let empty = fixture_creature_guid(11);
    insert_fixture_corpse(ctx, origin, empty, x, 0);
    expect_loot_tag_refusal(corpse_access_gate(ctx, LOOT_TAG_FIXTURE_CHARACTER_A, empty))?;
    expect_loot_tag_refusal(crate::loot::apply_loot_money(
        ctx,
        LOOT_TAG_FIXTURE_CHARACTER_A,
        empty,
    ))?;

    let party_corpse = fixture_creature_guid(12);
    insert_fixture_corpse(ctx, origin, party_corpse, x, 9);
    ctx.db.game_corpse_loot().insert(crate::CorpseLoot {
        id: 0,
        corpse_guid: party_corpse,
        slot: 0,
        item_entry: ITEM_ENTRY,
        count: 1,
        quest_only: false,
        reserved_for: 0,
        designated_looter_guid: 0,
        master_only: false,
        under_threshold: false,
        withheld: false,
        random_property_id: 0,
        condition_id: 0,
        won: false,
    });
    record_corpse_eligibility(
        ctx,
        party_corpse,
        &[LOOT_TAG_FIXTURE_CHARACTER_A, LOOT_TAG_FIXTURE_CHARACTER_B],
    );
    crate::loot::open_creature_corpse(ctx, LOOT_TAG_FIXTURE_CHARACTER_A, party_corpse)
        .map_err(|refusal| refusal.as_tag().to_string())?;
    crate::loot::open_creature_corpse(ctx, LOOT_TAG_FIXTURE_CHARACTER_B, party_corpse)
        .map_err(|refusal| refusal.as_tag().to_string())?;
    for refusal in [
        crate::loot::open_creature_corpse(ctx, LOOT_TAG_FIXTURE_CHARACTER_E, party_corpse)
            .map_err(|refusal| refusal.as_tag().to_string()),
        crate::loot::apply_take_loot(ctx, LOOT_TAG_FIXTURE_CHARACTER_E, party_corpse, 0),
        crate::loot::apply_loot_money(ctx, LOOT_TAG_FIXTURE_CHARACTER_E, party_corpse),
        crate::professions::skin_corpse(ctx, LOOT_TAG_FIXTURE_CHARACTER_E, party_corpse)
            .map_err(String::from),
    ] {
        expect_loot_tag_refusal(refusal)?;
    }
    if ctx
        .db
        .game_corpse_loot()
        .by_corpse()
        .filter(&party_corpse)
        .next()
        .is_none()
        || ctx
            .db
            .game_world_entity()
            .guid()
            .find(party_corpse)
            .is_none_or(|corpse| corpse.money != 9 || corpse.skinned)
    {
        return Err("a Loot Tag Refusal changed the party corpse".to_string());
    }

    crate::loot::apply_take_loot(ctx, LOOT_TAG_FIXTURE_CHARACTER_B, party_corpse, 0)?;
    crate::loot::apply_loot_money(ctx, LOOT_TAG_FIXTURE_CHARACTER_B, party_corpse)?;
    insert_fixture_skinning(ctx, LOOT_TAG_FIXTURE_CHARACTER_B);
    crate::professions::skin_corpse(ctx, LOOT_TAG_FIXTURE_CHARACTER_B, party_corpse)?;

    let solo_corpse = fixture_creature_guid(13);
    insert_fixture_corpse(ctx, origin, solo_corpse, x, 17);
    ctx.db.game_corpse_loot().insert(crate::CorpseLoot {
        id: 0,
        corpse_guid: solo_corpse,
        slot: 0,
        item_entry: ITEM_ENTRY,
        count: 1,
        quest_only: false,
        reserved_for: 0,
        designated_looter_guid: 0,
        master_only: false,
        under_threshold: false,
        withheld: false,
        random_property_id: 0,
        condition_id: 0,
        won: false,
    });
    record_corpse_eligibility(ctx, solo_corpse, &[LOOT_TAG_FIXTURE_CHARACTER_A]);
    crate::loot::open_creature_corpse(ctx, LOOT_TAG_FIXTURE_CHARACTER_A, solo_corpse)
        .map_err(|refusal| refusal.as_tag().to_string())?;
    crate::loot::apply_take_loot(ctx, LOOT_TAG_FIXTURE_CHARACTER_A, solo_corpse, 0)?;
    crate::loot::apply_loot_money(ctx, LOOT_TAG_FIXTURE_CHARACTER_A, solo_corpse)?;
    insert_fixture_skinning(ctx, LOOT_TAG_FIXTURE_CHARACTER_A);
    crate::professions::skin_corpse(ctx, LOOT_TAG_FIXTURE_CHARACTER_A, solo_corpse)?;
    Ok(())
}

#[cfg(feature = "debug_reducers")]
fn insert_fixture_corpse(
    ctx: &ReducerContext,
    template: &crate::CreatureTemplate,
    guid: u64,
    x: f32,
    money: u32,
) {
    insert_fixture_entity(ctx, template, guid, x, false, 0);
    let entities = ctx.db.game_world_entity();
    let mut corpse = entities
        .guid()
        .find(guid)
        .expect("fixture corpse was inserted");
    corpse.dead = true;
    corpse.health = 0;
    corpse.money = money;
    corpse.update(ctx);
}

#[cfg(feature = "debug_reducers")]
fn insert_fixture_skinning(ctx: &ReducerContext, character_guid: u64) {
    crate::PlayerSkill::insert(
        ctx,
        crate::PlayerSkill {
            step: 0,
            id: 0,
            character_guid,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            skill_line: crate::skill::skill_line::SKINNING,
            current: 1,
            max_rank: 75,
        },
    );
}

#[cfg(feature = "debug_reducers")]
fn expect_loot_tag_refusal(result: Result<(), String>) -> Result<(), String> {
    match result {
        Err(reason) if reason == LootRefusal::LootTagIneligible.as_tag() => Ok(()),
        Ok(()) => Err("foreign Actor passed the Loot Tag Gate".to_string()),
        Err(reason) => Err(format!("unexpected Loot Tag Refusal: {reason}")),
    }
}

#[cfg(feature = "debug_reducers")]
fn expect_live_loot_tag_eligibility(
    ctx: &ReducerContext,
    creature_guid: u64,
    character_guid: u64,
    expected: LiveLootTagEligibility,
) -> Result<(), String> {
    let actual = live_loot_tag_eligibility(ctx, creature_guid, character_guid);
    if actual == expected {
        Ok(())
    } else {
        Err(format!(
            "live Loot Tag eligibility for {character_guid} on {creature_guid} was {actual:?}, expected {expected:?}"
        ))
    }
}

#[cfg(feature = "debug_reducers")]
fn fixture_creature_guid(low: u32) -> u64 {
    lyracore_shared::guid::creature(LOOT_TAG_FIXTURE_ENTRY, 0x00FE_0000 | low)
}

#[cfg(feature = "debug_reducers")]
fn insert_fixture_entity(
    ctx: &ReducerContext,
    template: &crate::CreatureTemplate,
    guid: u64,
    x: f32,
    is_character: bool,
    owner_guid: u64,
) {
    let spawn =
        crate::CreatureSpawn::temporary(ctx, guid, template.entry, 0, 0, [x, 0.0, 0.0, 0.0]);
    let mut entity = crate::creatures::build_creature_entity(ctx, &spawn, template, 0, 0);
    entity.owner_guid = owner_guid;
    if is_character {
        entity.type_mask = lyracore_shared::constants::type_mask::PLAYER;
        entity.entry = 0;
        entity.account_id = guid;
        entity.faction_template = 1;
        entity.next_level_xp = crate::xp::xp_to_next_level(1);
    }
    entity.insert(ctx);
}

#[cfg(feature = "debug_reducers")]
fn move_fixture_entity(ctx: &ReducerContext, guid: u64, x: f32) -> Result<(), String> {
    let entities = ctx.db.game_world_entity();
    let mut entity = entities
        .guid()
        .find(guid)
        .ok_or_else(|| format!("Loot Tag fixture entity {guid} is missing"))?;
    let stored = crate::world::Position::stored(&entity);
    let (y, z) = (stored.y, stored.z);
    entity
        .place(x, y, z, crate::world::MoveClock::Unchanged)
        .unexplored();
    entity.update(ctx);
    Ok(())
}

#[cfg(feature = "debug_reducers")]
fn expect_tagger(ctx: &ReducerContext, creature_guid: u64, expected: u64) -> Result<(), String> {
    if tagger(ctx, creature_guid) != Some(expected) {
        return Err(format!(
            "creature {creature_guid} did not retain first tagger {expected}"
        ));
    }
    let entity = ctx
        .db
        .game_world_entity()
        .guid()
        .find(creature_guid)
        .ok_or_else(|| format!("tagged creature {creature_guid} is missing"))?;
    if entity.dynamic_flags & lyracore_shared::constants::unit_dynamic_flags::TAPPED == 0
        || entity.dynamic_flags & lyracore_shared::constants::unit_dynamic_flags::TAPPED_BY_PLAYER
            != 0
    {
        return Err(format!(
            "creature {creature_guid} stored the wrong Loot Tag dynamic flags"
        ));
    }
    Ok(())
}

#[cfg(feature = "debug_reducers")]
fn entity_xp(ctx: &ReducerContext, guid: u64) -> Result<u32, String> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .map(|entity| entity.xp)
        .ok_or_else(|| format!("Loot Tag fixture Character {guid} is missing"))
}

#[cfg(test)]
mod tests {
    use super::{has_loot_rights, has_tag_rights, reward_candidates};

    const TAGGER: u64 = 1;
    const OTHER: u64 = 2;
    const GROUP: u64 = 10;

    #[test]
    fn public_skinning_releases_a_tap_but_never_creates_one() {
        use super::solo_skin_access;
        for public in [false, true] {
            assert!(solo_skin_access(&[], OTHER, public).is_err());
            assert!(solo_skin_access(&[TAGGER], TAGGER, public).is_ok());
            assert_eq!(solo_skin_access(&[TAGGER], OTHER, public).is_ok(), public);
        }
    }

    #[test]
    fn a_tagger_in_corpse_range_unlocks_credit_for_unreleased_members_only() {
        use super::{DeathEntitlement, FallenMember, FallenReach};
        let mut kill = DeathEntitlement {
            tagger_guid: TAGGER,
            group_id: Some(GROUP),
            recipients: vec![],
            fallen: vec![FallenMember {
                guid: OTHER,
                reach: FallenReach::Body,
            }],
        };
        assert!(kill.quest_credited().is_empty());
        kill.fallen.push(FallenMember {
            guid: TAGGER,
            reach: FallenReach::Corpse,
        });
        assert_eq!(kill.quest_credited(), [OTHER]);
        assert!(!kill.takes_turns(TAGGER));
        assert_eq!(kill.fallen_guids().collect::<Vec<_>>(), [OTHER, TAGGER]);
    }

    #[test]
    fn loot_needs_more_than_35_percent_player_damage_except_on_raid_corpses() {
        let mut damage = super::CreatureDamageOrigin {
            creature_guid: 1,
            player_damage: 35,
            other_damage: 65,
        };
        assert_eq!(damage.xp_share(false), 0.0);
        assert_eq!(damage.xp_share(true), 1.0);
        damage.player_damage = 36;
        assert_eq!(damage.xp_share(false), 36.0 / 101.0);
        damage.other_damage = 0;
        assert_eq!(damage.xp_share(false), 1.0);
        damage.player_damage = 0;
        assert_eq!(damage.xp_share(false), 0.0);
    }

    #[test]
    fn offline_tagger_yields_to_the_killer_only_after_the_tag_group_disbands() {
        assert_eq!(
            super::payment_tap(TAGGER, None, true, Some(OTHER)),
            Some(OTHER)
        );
        assert_eq!(super::payment_tap(TAGGER, None, true, None), None);
        assert_eq!(
            super::payment_tap(TAGGER, Some(GROUP), true, Some(OTHER)),
            Some(TAGGER)
        );
        assert_eq!(
            super::payment_tap(TAGGER, None, false, Some(OTHER)),
            Some(TAGGER)
        );
    }

    #[test]
    fn kill_rewards_follow_joiners_and_rejoiners_and_count_the_tagger_once() {
        let members = [TAGGER, OTHER, 3];
        let paid = reward_candidates(TAGGER, members.into_iter());
        assert_eq!(paid.into_iter().collect::<Vec<_>>(), members);
        let after_departure = reward_candidates(TAGGER, [OTHER, 4].into_iter());
        assert_eq!(
            after_departure.into_iter().collect::<Vec<_>>(),
            [TAGGER, OTHER, 4]
        );
    }

    #[test]
    fn corpse_tap_and_loot_permission_follow_different_rules() {
        let mut corpse = super::LootRights {
            eligible: Some([TAGGER, OTHER].into()),
            looter: Some(TAGGER),
            group: Some(GROUP),
            disbanded: false,
        };
        let rights = |corpse: &super::LootRights, viewer, group| {
            let rights = corpse.rights(viewer, group);
            (rights.allowed, rights.tap)
        };
        assert_eq!(rights(&corpse, TAGGER, None), (false, Some(true)));
        assert_eq!(rights(&corpse, OTHER, Some(GROUP)), (true, Some(true)));
        assert_eq!(rights(&corpse, OTHER, None), (false, Some(false)));
        assert_eq!(rights(&corpse, 999, Some(GROUP)), (false, Some(true)));
        corpse.disbanded = true;
        assert_eq!(rights(&corpse, TAGGER, None), (true, Some(true)));
        assert_eq!(rights(&corpse, OTHER, None), (false, Some(false)));
        corpse.group = None;
        corpse.disbanded = false;
        assert_eq!(rights(&corpse, OTHER, None), (true, Some(false)));
    }

    #[test]
    fn tagger_keeps_rights_when_the_tagging_group_disbands() {
        assert!(has_tag_rights(TAGGER, TAGGER, None, None));
        assert!(has_loot_rights(TAGGER, TAGGER, None, None));
        assert!(!has_tag_rights(TAGGER, OTHER, None, None));
        assert!(!has_loot_rights(TAGGER, OTHER, None, None));
    }

    #[test]
    fn tagger_who_left_a_living_group_is_rewarded_but_not_given_loot() {
        assert!(has_tag_rights(TAGGER, TAGGER, Some(GROUP), None));
        assert!(!has_loot_rights(TAGGER, TAGGER, Some(GROUP), None));
        assert!(!has_loot_rights(
            TAGGER,
            TAGGER,
            Some(GROUP),
            Some(GROUP + 1)
        ));
        assert!(has_loot_rights(TAGGER, TAGGER, Some(GROUP), Some(GROUP)));
    }

    #[test]
    fn member_keeps_rights_only_while_in_the_living_tagging_group() {
        assert!(has_tag_rights(TAGGER, OTHER, Some(GROUP), Some(GROUP)));
        assert!(has_loot_rights(TAGGER, OTHER, Some(GROUP), Some(GROUP)));
        assert!(!has_tag_rights(TAGGER, OTHER, Some(GROUP), None));
        assert!(!has_tag_rights(TAGGER, OTHER, Some(GROUP), Some(GROUP + 1)));
        assert!(!has_loot_rights(TAGGER, OTHER, Some(GROUP), None));
    }
}
