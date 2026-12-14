pub(crate) mod ashbringer;
mod session;
pub(crate) use session::{
    clear_temporary_wars, enter_war, forget_session, reveal, selected,
    sweep_delete_game_reputation_session, sweep_transfer_game_reputation_session,
};

use crate::native::pvp::remote_kill::{self, KillReward, RajaxxReward, ReputationReward};
use lyracore_shared::faction::{team_for_race, TEAM_ALLIANCE, TEAM_HORDE};
use spacetimedb::{table, Identity, ReducerContext, Table};

use crate::{
    faction::{
        game_creature_onkill_reputation, game_reputation_reward_rate, game_reputation_spillover,
        CreatureOnKillReputation, Faction,
    },
    game_character, game_faction, game_faction_template, game_world_entity,
};

#[table(accessor = game_player_reputation, public, index(accessor = by_character, btree(columns = [character_guid])))]
pub struct PlayerReputation {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub character_guid: u64,
    pub owner_identity: Identity,
    pub faction_id: u32,
    pub standing: i32,
    // Client reputation slots are 0..63 and differ from Faction.dbc ids.
    #[default(0)]
    pub reputation_index: i32,
    #[default(false)]
    pub at_war: bool,
    // vmangos FACTION_FLAG_VISIBLE: a war toggle alone does not list a faction.
    #[default(true)]
    pub visible: bool,
}

impl PlayerReputation {
    pub(crate) fn delete(ctx: &ReducerContext, id: u64) {
        if let Some(mut row) = ctx.db.game_player_reputation().id().find(id) {
            row.standing = ctx
                .db
                .game_faction()
                .faction_id()
                .find(row.faction_id)
                .map_or(0, |faction| {
                    clamped_standing(base_standing(ctx, row.character_guid, &faction))
                });
            row.at_war = false;
            row.announce(ctx);
            ctx.db.game_player_reputation().id().delete(id);
        }
    }

    pub(crate) fn insert(ctx: &ReducerContext, row: Self) {
        ctx.db.game_player_reputation().insert(row);
    }

    fn update(self, ctx: &ReducerContext) {
        ctx.db.game_player_reputation().id().update(self);
    }

    /// Sends this row's standing alone, for a change that is not a reputation gain or loss.
    fn announce(&self, ctx: &ReducerContext) {
        let standing = (self.reputation_index, earned_standing(ctx, self));
        crate::native::reputation::standings_changed(ctx, self.character_guid, &[standing]);
    }
}

crate::character_owned!(delete, fn sweep_delete_game_player_reputation(ctx, character_guid) {
    let reps = ctx.db.game_player_reputation();
    for r in reps.by_character().filter(&character_guid).collect::<Vec<_>>() {
        PlayerReputation::delete(ctx, r.id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_player_reputation(ctx, character_guid, io) {
    table = game_player_reputation,
    by = by_character,
    remint = id,
});

// vmangos ReputationMgr Reputation_Bottom and Reputation_Cap.
const REP_MIN: i32 = -42000;
const REP_MAX: i32 = 42999;

pub(crate) fn clamped_standing(standing: i32) -> i32 {
    standing.clamp(REP_MIN, REP_MAX)
}

fn race_and_class(ctx: &ReducerContext, character_guid: u64) -> (u8, u8) {
    crate::helpers::character_by_guid(ctx, character_guid)
        .map_or((0, 0), |character| (character.race, character.class))
}

/// vmangos `GetBaseReputation` for the Character's race and class; 0 when no slot admits it.
pub(crate) fn base_standing(ctx: &ReducerContext, character_guid: u64, faction: &Faction) -> i32 {
    let (race, class) = race_and_class(ctx, character_guid);
    faction.base_standing_for(race, class)
}

// vmangos ReputationMgr.h FactionFlags.
const VISIBLE: u32 = 0x01;
const AT_WAR: u32 = 0x02;
const HIDDEN: u32 = 0x04;
const INVISIBLE_FORCED: u32 = 0x08;
const PEACE_FORCED: u32 = 0x10;
const INACTIVE: u32 = 0x20;

// vmangos ReputationRank REP_HATED, REP_HOSTILE and REP_UNFRIENDLY.
const HATED: u8 = 0;
const HOSTILE: u8 = 1;
const UNFRIENDLY: u8 = 2;

struct StoredReputation {
    standing: i32,
    earned: i32,
    at_war: bool,
    visible: bool,
}

/// vmangos `SetAtWar(faction, true)`: peace forced refuses war above an earned Hated.
fn declare_war(flags: &mut u32, earned: i32) {
    if *flags & PEACE_FORCED == 0 || reputation_rank(earned) == HATED {
        *flags |= AT_WAR;
    }
}

/// vmangos `FactionState::Flags` after `LoadFromDB`.
fn faction_flags(defaults: u32, base: i32, stored: Option<StoredReputation>) -> u32 {
    let mut flags = defaults;
    let Some(stored) = stored else {
        if reputation_rank(base) <= HOSTILE {
            declare_war(&mut flags, 0);
        }
        return flags;
    };
    if stored.visible && flags & (HIDDEN | INVISIBLE_FORCED) == 0 {
        flags |= VISIBLE;
    }
    if stored.at_war {
        declare_war(&mut flags, stored.earned);
    } else if flags & VISIBLE != 0 {
        flags &= !AT_WAR;
    }
    if reputation_rank(stored.standing) <= HOSTILE {
        declare_war(&mut flags, stored.earned);
    }
    flags
}

/// vmangos `SetInactive(faction, true)` refuses a faction that is hidden, forced invisible or not
/// visible: those flags cannot be marked inactive.
fn may_be_inactive(flags: u32) -> bool {
    flags & (HIDDEN | INVISIBLE_FORCED) == 0 && flags & VISIBLE != 0
}

/// The flags the client is sent: `INACTIVE` joins them while the Character marked the faction so
/// and the faction still may be, as `LoadFromDB` re-checks it.
fn with_inactive(flags: u32, inactive: bool) -> u32 {
    if inactive && may_be_inactive(flags) {
        flags | INACTIVE
    } else {
        flags
    }
}

/// A faction's base standing and default flags for one Character's race and class.
struct CharacterFaction {
    base: i32,
    defaults: u32,
}

impl CharacterFaction {
    fn new(faction: &Faction, race: u8, class: u8) -> Self {
        Self {
            base: faction.base_standing_for(race, class),
            defaults: faction.default_flags_for(race, class),
        }
    }

    fn read(ctx: &ReducerContext, character_guid: u64, faction: &Faction) -> Self {
        let (race, class) = race_and_class(ctx, character_guid);
        Self::new(faction, race, class)
    }

    // A visible faction can be set at peace for this session even at Hostile.
    // Only loading or changing the standing reapplies the automatic war flag.
    fn live_flags(&self, row: Option<&PlayerReputation>) -> u32 {
        let flags = self.flags(row);
        if flags & VISIBLE != 0 && row.is_some_and(|row| !row.at_war) {
            flags & !AT_WAR
        } else {
            flags
        }
    }

    fn flags(&self, row: Option<&PlayerReputation>) -> u32 {
        faction_flags(
            self.defaults,
            self.base,
            row.map(|row| StoredReputation {
                standing: row.standing,
                earned: row.standing.saturating_sub(self.base),
                at_war: row.at_war,
                visible: row.visible,
            }),
        )
    }
}

fn stored_row(
    ctx: &ReducerContext,
    character_guid: u64,
    faction_id: u32,
) -> Option<PlayerReputation> {
    ctx.db
        .game_player_reputation()
        .by_character()
        .filter(&character_guid)
        .find(|row| row.faction_id == faction_id)
}

/// vmangos `SendInitialReputations`: each reputation slot's index, earned standing and flags.
pub(crate) fn initial_factions(
    ctx: &ReducerContext,
    character_guid: u64,
    login: bool,
) -> Vec<(i32, i32, u8)> {
    let (race, class) = race_and_class(ctx, character_guid);
    session::take_pending(ctx, character_guid);
    let inactive = crate::client_state::inactive_factions(ctx, character_guid);
    let mut rows = ctx
        .db
        .game_player_reputation()
        .by_character()
        .filter(&character_guid)
        .collect::<Vec<_>>();
    ctx.db
        .game_faction()
        .iter()
        .filter(|faction| (0..64).contains(&faction.reputation_index))
        .map(|faction| {
            let state = CharacterFaction::new(&faction, race, class);
            let row = rows
                .iter()
                .position(|row| row.faction_id == faction.faction_id)
                .map(|index| rows.swap_remove(index));
            let earned = row
                .as_ref()
                .map_or(0, |row| row.standing.saturating_sub(state.base));
            let flags = if login {
                let loaded = state.flags(row.as_ref());
                if let Some(mut row) = row {
                    let war = loaded & AT_WAR != 0;
                    if row.at_war != war {
                        row.at_war = war;
                        row.update(ctx);
                    }
                }
                loaded
            } else {
                state.live_flags(row.as_ref())
            };
            let flags = with_inactive(flags, inactive.contains(&faction.faction_id));
            // The client's flag byte holds every vmangos FactionFlags bit.
            (faction.reputation_index, earned, flags as u8)
        })
        .collect()
}

/// vmangos `FactionState::Standing`, the standing relative to the base, which the client is sent.
fn earned_standing(ctx: &ReducerContext, row: &PlayerReputation) -> i32 {
    let base = ctx
        .db
        .game_faction()
        .faction_id()
        .find(row.faction_id)
        .map_or(0, |faction| {
            base_standing(ctx, row.character_guid, &faction)
        });
    row.standing.saturating_sub(base)
}

/// Stored standing, else the Character's base standing; `None` unindexed.
pub(crate) fn reputation(
    ctx: &ReducerContext,
    character_guid: u64,
    faction_id: u32,
) -> Option<i32> {
    let faction = ctx
        .db
        .game_faction()
        .faction_id()
        .find(faction_id)
        .filter(|faction| faction.reputation_index >= 0)?;
    Some(stored_row(ctx, character_guid, faction_id).map_or_else(
        || base_standing(ctx, character_guid, &faction),
        |row| row.standing,
    ))
}

/// The Character's rank with a reputation faction and whether it is at war; `None` without one.
pub(crate) fn rank_and_war(
    ctx: &ReducerContext,
    character_guid: u64,
    faction_id: u32,
) -> Option<(u8, bool)> {
    let faction = ctx
        .db
        .game_faction()
        .faction_id()
        .find(faction_id)
        .filter(|faction| faction.reputation_index >= 0)?;
    let state = CharacterFaction::read(ctx, character_guid, &faction);
    let row = stored_row(ctx, character_guid, faction_id);
    let standing = row.as_ref().map_or(state.base, |row| row.standing);
    Some((
        reputation_rank(standing),
        state.live_flags(row.as_ref()) & AT_WAR != 0,
    ))
}

const BASE_STANDING_REPAIR_FAMILY: &str = "repair_base_standing";

/// One-shot after the first `dbc` stamp with masks; see danger-zones "Base reputation migration".
pub(crate) fn repair_base_standing(ctx: &ReducerContext) {
    if crate::import_meta::is_imported(ctx, BASE_STANDING_REPAIR_FAMILY)
        || !ctx
            .db
            .game_faction()
            .iter()
            .any(|faction| faction.reputation_index >= 0 && faction.has_slot_masks())
    {
        return;
    }
    let rows = ctx.db.game_player_reputation().iter().collect::<Vec<_>>();
    if rows
        .iter()
        .any(|row| crate::transfer::is_in_transit(ctx, row.character_guid))
    {
        spacetimedb::log::warn!(
            "repair_base_standing: a Character is in transit; the next dbc stamp runs the repair"
        );
        return;
    }
    let mut moved = 0u64;
    for mut row in rows {
        let Some(faction) = ctx.db.game_faction().faction_id().find(row.faction_id) else {
            continue;
        };
        let standing = clamped_standing(
            row.standing
                .saturating_sub(faction.base_standing)
                .saturating_add(base_standing(ctx, row.character_guid, &faction)),
        );
        if standing != row.standing {
            row.standing = standing;
            row.announce(ctx);
            row.update(ctx);
            moved += 1;
        }
    }
    crate::import_meta::stamp(ctx, BASE_STANDING_REPAIR_FAMILY, "", "", moved);
    spacetimedb::log::info!("repair_base_standing: moved {moved} reputation row(s) to their slot");
}

pub(crate) fn reputation_rank(standing: i32) -> u8 {
    lyracore_shared::faction::reputation_rank(standing)
}

const HONORED_RANK: u8 = 5;

/// Which vmangos `GetReputationPriceDiscount` schedule prices a service; `Purchase` is a vendor,
/// repair or trainer price.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PriceService {
    Purchase,
    Taxi,
}

/// vmangos `Player::GetReputationPriceDiscount`: the price modifier a service takes, subtracted
/// step by step in `f32` like vmangos, so `discounted` rounds the same.
fn price_modifier_for(honored: bool, visual_rank: u8, service: PriceService) -> f32 {
    let mut modifier = 1.0_f32;
    if honored {
        modifier -= 0.1;
    }
    match service {
        PriceService::Purchase => {
            if visual_rank >= 3 {
                modifier -= 0.1;
            }
        }
        PriceService::Taxi => {
            if visual_rank >= 2 {
                modifier -= 0.05;
                if visual_rank >= 4 {
                    modifier -= 0.05;
                }
            }
        }
    }
    modifier
}

/// The modifier a Character's reputation and Honor Rank give a service of `faction_template`.
pub(crate) fn price_modifier(
    ctx: &ReducerContext,
    character_guid: u64,
    faction_template_id: u32,
    service: PriceService,
) -> f32 {
    let Some(template) = ctx
        .db
        .game_faction_template()
        .id()
        .find(faction_template_id)
        .filter(|template| template.faction != 0)
    else {
        return 1.0;
    };
    let honored = reputation(ctx, character_guid, template.faction)
        .is_some_and(|standing| reputation_rank(standing) >= HONORED_RANK);
    let visual_rank = if crate::honor::is_rank_discount_faction(template.faction) {
        crate::honor::current_visual_rank(ctx, character_guid)
    } else {
        0
    };
    price_modifier_for(honored, visual_rank, service)
}

/// vmangos prices a service as `uint32(price * modifier + 0.5f)`.
pub(crate) fn discounted(price: u32, modifier: f32) -> u32 {
    (price as f32 * modifier + 0.5) as u32
}

// A reputation rank at or below `limit`, else hostile templates; at war never refuses alone.
fn rank_refuses(reputation_standing: Option<i32>, template_hostile: bool, limit: u8) -> bool {
    reputation_standing.map_or(template_hostile, |standing| {
        reputation_rank(standing) <= limit
    })
}

fn npc_reaction_refuses(
    ctx: &ReducerContext,
    npc: &crate::WorldEntity,
    player: &crate::WorldEntity,
    limit: u8,
) -> bool {
    let templates = ctx.db.game_faction_template();
    let Some(npc_template) = templates.id().find(npc.faction_template) else {
        return false;
    };
    if let Some(rank) = ashbringer::reaction(ctx, npc, player) {
        return rank <= limit;
    }
    rank_refuses(
        reputation(ctx, player.guid, npc_template.faction),
        templates
            .id()
            .find(player.faction_template)
            .is_some_and(|player_template| {
                crate::faction::compute_hostile(&npc_template, &player_template)
            }),
        limit,
    )
}

/// GameObject::IsHostileTo uses the trap's faction unless it has a unit owner.
pub(crate) fn trap_is_hostile(
    ctx: &ReducerContext,
    faction: u32,
    player: &crate::WorldEntity,
) -> bool {
    if faction == 0 {
        return true;
    }
    let templates = ctx.db.game_faction_template();
    let (Some(trap), Some(target)) = (
        templates.id().find(faction),
        templates.id().find(player.faction_template),
    ) else {
        return false;
    };
    if let Some(rank) = ashbringer::forced_rank(ctx, player.guid, trap.faction) {
        return rank <= HOSTILE;
    }
    rank_refuses(
        reputation(ctx, player.guid, trap.faction),
        crate::faction::compute_hostile(&trap, &target),
        HOSTILE,
    )
}

/// vmangos `Unit::IsHostileTo` for the creature: Hostile or Hated, else hostile templates.
pub(crate) fn npc_is_hostile(
    ctx: &ReducerContext,
    npc: &crate::WorldEntity,
    player: &crate::WorldEntity,
) -> bool {
    npc_reaction_refuses(ctx, npc, player, HOSTILE)
}

/// vmangos `CanInteractWithNPC`: hostile, or a reputation faction at Unfriendly or below.
pub(crate) fn npc_refuses_service(
    ctx: &ReducerContext,
    npc: &crate::WorldEntity,
    player: &crate::WorldEntity,
) -> bool {
    npc_reaction_refuses(ctx, npc, player, UNFRIENDLY)
}

// Source aura ids in an A_FLAG effect's p1: docs/schema.md#flag-auras.
const AURA_MOD_REPUTATION_GAIN: i32 = 156;
const AURA_MOD_FACTION_REPUTATION_GAIN: i32 = 190;

/// vmangos `ReputationSource`, with the level its reduction compares the Character's to.
#[derive(Clone, Copy)]
pub(crate) enum ReputationSource {
    Kill {
        victim_level: u32,
    },
    /// A `quest_level` of 0 stands for the Character's own level. Bit `n` of the mask keeps reward
    /// `n + 1` from spilling over.
    Quest {
        quest_level: u32,
        no_spillover_mask: u8,
    },
    Spell,
}

impl ReputationSource {
    /// Whether the change at `slot` of the source's list also changes related factions.
    fn spills_over(self, slot: usize) -> bool {
        match self {
            Self::Quest {
                no_spillover_mask, ..
            } => (no_spillover_mask >> slot) & 1 == 0,
            Self::Kill { .. } | Self::Spell => true,
        }
    }

    fn level_rate(self, level: u32, grey_kill_rate: f32) -> f32 {
        match self {
            Self::Kill { victim_level } if crate::xp::is_grey_kill(level, victim_level) => {
                grey_kill_rate
            }
            Self::Quest { quest_level, .. } if quest_level != 0 => {
                match level.saturating_sub(quest_level) {
                    0..=5 => 1.0,
                    6 => 0.8,
                    7 => 0.6,
                    8 => 0.4,
                    _ => 0.2,
                }
            }
            _ => 1.0,
        }
    }
}

#[spacetimedb::reducer]
pub fn set_low_level_kill_reputation_rate(ctx: &ReducerContext, rate: f32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if !rate.is_finite() || rate < 0.0 {
        return Err("reputation rate must be finite and nonnegative".into());
    }
    let mut config = crate::config::server_config(ctx);
    config.low_level_kill_reputation_rate = rate;
    crate::config::save_server_config(ctx, config);
    Ok(())
}

/// What vmangos `CalculateReputationGain` reads of one Character.
struct GainModifiers {
    source: ReputationSource,
    level_rate: f32,
    /// Aura percents, each for the one faction it names or for every faction.
    raises: Vec<(Option<u32>, i32)>,
}

impl GainModifiers {
    fn read(ctx: &ReducerContext, character_guid: u64, source: ReputationSource) -> Self {
        let level = ctx
            .db
            .game_world_entity()
            .guid()
            .find(character_guid)
            .map_or(0, |character| character.level);
        let kill = matches!(source, ReputationSource::Kill { .. });
        let raises = crate::spell::auras_on(ctx, character_guid)
            .filter(|aura| aura.eff_kind == crate::spell::A_FLAG)
            .filter_map(|aura| match aura.eff_p1 {
                AURA_MOD_REPUTATION_GAIN => Some((None, aura.amount)),
                // vmangos reads a faction's own Aura for kills only.
                AURA_MOD_FACTION_REPUTATION_GAIN if kill => {
                    Some((Some(aura.eff_p0.max(0) as u32), aura.amount))
                }
                _ => None,
            })
            .collect();
        Self {
            source,
            level_rate: source.level_rate(
                level,
                crate::config::server_config(ctx).low_level_kill_reputation_rate,
            ),
            raises,
        }
    }

    /// Neither the Auras nor the level difference changes a loss.
    fn apply(&self, ctx: &ReducerContext, faction_id: u32, amount: i32) -> i32 {
        let rate = ctx
            .db
            .game_reputation_reward_rate()
            .faction()
            .find(faction_id)
            .map_or(1.0, |rates| match self.source {
                ReputationSource::Kill { .. } => rates.creature_rate,
                ReputationSource::Quest { .. } => rates.quest_rate,
                ReputationSource::Spell => rates.spell_rate,
            });
        let percent = if amount > 0 {
            let raise: i64 = self
                .raises
                .iter()
                .filter(|(only, _)| only.is_none_or(|only| only == faction_id))
                .map(|&(_, percent)| i64::from(percent))
                .sum();
            (100 + raise).max(0) as f32 * self.level_rate
        } else {
            100.0
        };
        scaled_gain(amount, percent * rate.max(0.0), || ctx.random())
    }
}

/// vmangos `rand_dither` rounds the magnitude before restoring the sign.
fn scaled_gain(amount: i32, percent: f32, draw: impl FnOnce() -> f32) -> i32 {
    let scaled = amount as f32 * percent / 100.0;
    if scaled.fract() == 0.0 {
        return scaled as i32;
    }
    (scaled.abs() + draw()).floor().copysign(scaled) as i32
}

/// Changes a Character's standings as vmangos scales them for `source`; a zero entry is skipped.
pub(crate) fn gain_reputation(
    ctx: &ReducerContext,
    character_guid: u64,
    source: ReputationSource,
    changes: &[(u32, i32)],
) {
    let mut changes = changes
        .iter()
        .enumerate()
        .filter(|&(_, &(faction_id, amount))| faction_id != 0 && amount != 0)
        .peekable();
    if changes.peek().is_none() {
        return;
    }
    let modifiers = GainModifiers::read(ctx, character_guid, source);
    for (slot, &(faction_id, amount)) in changes {
        let amount = modifiers.apply(ctx, faction_id, amount);
        change_standing(
            ctx,
            character_guid,
            faction_id,
            amount,
            source.spills_over(slot),
        );
    }
}

/// vmangos `Spell::EffectReputation`: only a Character has standings.
pub(crate) fn reward_spell(ctx: &ReducerContext, target_guid: u64, faction_id: u32, amount: i32) {
    let target = ctx.db.game_world_entity().guid().find(target_guid);
    if target.is_some_and(|target| target.is_player()) {
        gain_reputation(
            ctx,
            target_guid,
            ReputationSource::Spell,
            &[(faction_id, amount)],
        );
    }
}

/// vmangos `RewardReputation(Unit*)` for everyone `Group::RewardGroupAtKill` gives it to.
pub(crate) fn reward_kill(
    ctx: &ReducerContext,
    victim: &crate::WorldEntity,
    entitlement: &crate::loot::tag::DeathEntitlement,
) {
    let Some(reward) = ctx
        .db
        .game_creature_onkill_reputation()
        .creature_entry()
        .find(victim.entry)
    else {
        return;
    };
    if !entitlement.pays() {
        return;
    }
    for &guid in &entitlement.recipients {
        pay_kill(ctx, guid, &reward, victim.level);
    }
    for guid in entitlement.fallen_guids() {
        award_group_member(
            ctx,
            guid,
            ReputationReward::Kill(KillReward {
                entry: victim.entry,
                level: victim.level,
            }),
        );
    }
}

pub(crate) fn award_group_member(ctx: &ReducerContext, guid: u64, reward: ReputationReward) {
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .is_some_and(|unit| unit.is_player())
    {
        pay_group_member(ctx, guid, reward);
    } else {
        remote_kill::send_reputation(ctx, guid, reward);
    }
}

fn rajaxx_gains(base: i32, helper: i32, survivors: u32) -> impl Iterator<Item = i32> {
    [base; 3]
        .into_iter()
        .chain(std::iter::repeat_n(helper, survivors as usize))
}

#[test]
fn rajaxx_pays_three_separate_gains_and_one_per_survivor() {
    assert_eq!(
        rajaxx_gains(50, 45, 2).collect::<Vec<_>>(),
        [50, 50, 50, 45, 45]
    );
    assert_eq!(rajaxx_gains(33, 30, 0).collect::<Vec<_>>(), [33; 3]);
}

pub(crate) fn pay_group_member(ctx: &ReducerContext, guid: u64, reward: ReputationReward) {
    match reward {
        ReputationReward::Kill(KillReward { entry, level }) => {
            if let Some(row) = ctx
                .db
                .game_creature_onkill_reputation()
                .creature_entry()
                .find(entry)
            {
                pay_kill(ctx, guid, &row, level);
            }
        }
        ReputationReward::Rajaxx(RajaxxReward {
            base,
            helper,
            survivors,
        }) => {
            for amount in rajaxx_gains(base, helper, survivors) {
                change_standing(ctx, guid, 609, amount, true);
            }
        }
    }
}

fn pay_kill(
    ctx: &ReducerContext,
    character_guid: u64,
    reward: &CreatureOnKillReputation,
    victim_level: u32,
) {
    let team = team_for_race(race_and_class(ctx, character_guid).0);
    let source = ReputationSource::Kill { victim_level };
    let modifiers = GainModifiers::read(ctx, character_guid, source);
    let sides = [
        (
            TEAM_ALLIANCE,
            reward.faction_1,
            reward.value_1,
            reward.max_rank_1,
            reward.team_faction_1,
        ),
        (
            TEAM_HORDE,
            reward.faction_2,
            reward.value_2,
            reward.max_rank_2,
            reward.team_faction_2,
        ),
    ];
    for (side, faction_id, value, max_rank, team_faction) in sides {
        if faction_id == 0 || (reward.team_dependent && side != team) {
            continue;
        }
        let amount = modifiers.apply(ctx, faction_id, value);
        // The cap reads the rank before the kill, so the last gain can pass it.
        if reputation(ctx, character_guid, faction_id)
            .is_some_and(|standing| reputation_rank(standing) <= max_rank)
        {
            change_standing(ctx, character_guid, faction_id, amount, true);
        }
        // vmangos passes `noSpillover` for the team faction, which sends its own packet.
        if team_faction != 0 {
            grant_reputation(ctx, character_guid, team_faction, amount / 2);
        }
    }
}

/// One entry of SMSG_SET_FACTION_STANDING: the reputation index and the earned standing.
type SentStanding = (i32, i32);

/// vmangos `SetReputation`: one packet with the faction first, then its spillover in list order.
fn change_standing(
    ctx: &ReducerContext,
    character_guid: u64,
    faction_id: u32,
    amount: i32,
    spillover: bool,
) {
    let mut sent = Vec::new();
    if spillover {
        spill_over(ctx, character_guid, faction_id, amount, &mut sent);
    }
    // SetReputation applies the template first, but SendState leads with the primary faction.
    if let Some(own) = write_standing(ctx, character_guid, faction_id, amount) {
        let pending = session::take_pending(ctx, character_guid);
        if pending != 0 {
            for row in ctx
                .db
                .game_player_reputation()
                .by_character()
                .filter(character_guid)
            {
                if (0..64).contains(&row.reputation_index)
                    && pending & (1 << row.reputation_index) != 0
                {
                    sent.push((row.reputation_index, earned_standing(ctx, &row)));
                }
            }
        }
        order_standings(&mut sent, own, pending);
        crate::native::reputation::standings_changed(ctx, character_guid, &sent);
    }
}

fn order_standings(sent: &mut Vec<SentStanding>, own: SentStanding, mut pending: u64) {
    // An inactive toggle on a default-visible faction may have no earned row.
    while pending != 0 {
        sent.push((pending.trailing_zeros() as i32, 0));
        pending &= pending - 1;
    }
    sent.retain(|&(index, _)| index != own.0);
    sent.sort_by_key(|&(index, _)| index);
    sent.dedup_by_key(|entry| entry.0);
    sent.insert(0, own);
}

#[test]
fn pending_preferences_join_spillover_once_with_current_earned_standing() {
    let mut sent = vec![(4, 80), (2, -12)];
    order_standings(
        &mut sent,
        (5, 100),
        (1 << 5) | (1 << 4) | (1 << 2) | (1 << 1),
    );
    assert_eq!(sent, [(5, 100), (1, 0), (2, -12), (4, 80)]);
}

/// Gives each `reputation_spillover_template` faction its share if the rank there allows it.
fn spill_over(
    ctx: &ReducerContext,
    character_guid: u64,
    faction_id: u32,
    amount: i32,
    sent: &mut Vec<SentStanding>,
) {
    let Some(template) = ctx
        .db
        .game_reputation_spillover()
        .faction()
        .find(faction_id)
    else {
        return;
    };
    // Stands in for the faction checks of the vmangos callers.
    if ctx
        .db
        .game_faction()
        .faction_id()
        .find(faction_id)
        .is_none()
    {
        return;
    }
    for (related, rate, max_rank) in template.slots() {
        if reputation(ctx, character_guid, related)
            .is_some_and(|standing| reputation_rank(standing) <= max_rank)
        {
            let share = spilled_amount(amount, rate);
            if let Some(updated) = write_standing(ctx, character_guid, related, share) {
                // A repeated slot changes standing again but only its final value is sent.
                sent.retain(|&(index, _)| index != updated.0);
                sent.push(updated);
            }
        }
    }
}

/// vmangos `standing * faction_rate`: an `int32` times a `float`, cut toward zero.
fn spilled_amount(amount: i32, rate: f32) -> i32 {
    (amount as f32 * rate) as i32
}

/// Changes one faction alone, as the debug reducer and the team faction of a kill ask.
pub(crate) fn grant_reputation(
    ctx: &ReducerContext,
    character_guid: u64,
    faction_id: u32,
    amount: i32,
) {
    change_standing(ctx, character_guid, faction_id, amount, false);
}

/// Stores one faction's new standing; `None` when the Character can hold none with it.
fn write_standing(
    ctx: &ReducerContext,
    character_guid: u64,
    faction_id: u32,
    amount: i32,
) -> Option<SentStanding> {
    let faction = ctx
        .db
        .game_faction()
        .faction_id()
        .find(faction_id)
        .filter(|faction| faction.reputation_index >= 0)?;
    let state = CharacterFaction::read(ctx, character_guid, &faction);
    let (mut row, existing) = match stored_row(ctx, character_guid, faction_id) {
        Some(row) => (row, true),
        None => (new_row(ctx, character_guid, &faction, &state)?, false),
    };
    row.reputation_index = faction.reputation_index;
    session::show(ctx, &mut row, &state);
    let old = row.standing;
    let new = clamped_standing(old.saturating_add(amount));
    row.standing = new;
    // vmangos SetOneFactionReputation lists the faction and declares war at Hostile or below.
    row.at_war = state.flags(Some(&row)) & AT_WAR != 0;
    let sent = (
        row.reputation_index,
        row.standing.saturating_sub(state.base),
    );
    if existing {
        row.update(ctx);
    } else {
        PlayerReputation::insert(ctx, row);
    }
    if (reputation_rank(old) <= HOSTILE) != (reputation_rank(new) <= HOSTILE) {
        crate::aoi::object_reaction_changed(ctx, character_guid);
    }
    crate::native::quest::reputation_changed(ctx, character_guid, faction_id, old, new);
    Some(sent)
}

fn new_row(
    ctx: &ReducerContext,
    character_guid: u64,
    faction: &Faction,
    state: &CharacterFaction,
) -> Option<PlayerReputation> {
    let present = ctx
        .db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .is_some()
        || ctx
            .db
            .game_character()
            .guid()
            .find(character_guid)
            .is_some();
    present.then_some(PlayerReputation {
        id: 0,
        character_guid,
        owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
        faction_id: faction.faction_id,
        standing: clamped_standing(state.base),
        reputation_index: faction.reputation_index,
        at_war: state.defaults & AT_WAR != 0,
        visible: state.defaults & VISIBLE != 0,
    })
}

/// vmangos `HandleSetFactionAtWarOpcode`: the client shows the change itself, so nothing is sent.
pub(crate) fn apply_set_faction_at_war(
    ctx: &ReducerContext,
    player: crate::WorldEntity,
    reputation_index: u32,
    at_war: bool,
) {
    if player.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0
        || reputation_index >= 64
    {
        return;
    }
    let Some(faction) = ctx
        .db
        .game_faction()
        .iter()
        .find(|f| f.reputation_index == reputation_index as i32)
    else {
        return;
    };
    set_war(ctx, player.guid, &faction, at_war);
}

fn war_allowed(flags: u32, earned: i32, at_war: bool) -> bool {
    let mut declared = flags;
    declare_war(&mut declared, earned);
    flags & (HIDDEN | INVISIBLE_FORCED) == 0
        && (flags & AT_WAR != 0) != at_war
        && (!at_war || declared & AT_WAR != 0)
}

fn set_war(ctx: &ReducerContext, guid: u64, faction: &Faction, at_war: bool) -> bool {
    let state = CharacterFaction::read(ctx, guid, faction);
    let row = stored_row(ctx, guid, faction.faction_id);
    let flags = state.live_flags(row.as_ref());
    let standing = row.as_ref().map_or(state.base, |row| row.standing);
    if !war_allowed(flags, standing.saturating_sub(state.base), at_war) {
        return false;
    }
    if let Some(mut row) = row {
        row.at_war = at_war;
        row.reputation_index = faction.reputation_index;
        row.update(ctx);
    } else {
        let Some(mut row) = new_row(ctx, guid, faction, &state) else {
            return false;
        };
        row.at_war = at_war;
        row.visible = false;
        PlayerReputation::insert(ctx, row);
    }
    session::mark_pending(ctx, guid, faction.reputation_index);
    true
}

/// vmangos `HandleSetFactionInactiveOpcode` and `ReputationMgr::SetInactive`: the client shows the
/// change itself, so nothing is sent back; the next login sends the flag. An unknown slot and a
/// faction that may not be inactive change nothing.
pub(crate) fn apply_set_faction_inactive(
    ctx: &ReducerContext,
    character_guid: u64,
    reputation_index: u32,
    inactive: bool,
) {
    let Some(faction) = ctx
        .db
        .game_faction()
        .iter()
        .find(|f| f.reputation_index == reputation_index as i32)
    else {
        return;
    };
    let state = CharacterFaction::read(ctx, character_guid, &faction);
    let row = stored_row(ctx, character_guid, faction.faction_id);
    if inactive && !may_be_inactive(state.flags(row.as_ref())) {
        return;
    }
    if crate::client_state::set_inactive(ctx, character_guid, faction.faction_id, inactive) {
        session::mark_pending(ctx, character_guid, faction.reputation_index);
    }
}

pub(crate) fn apply_set_watched_faction(
    ctx: &ReducerContext,
    character_guid: u64,
    reputation_index: i32,
) -> Result<(), String> {
    let characters = ctx.db.game_character();
    let mut character = crate::helpers::character_by_guid(ctx, character_guid)
        .ok_or_else(|| "Character not found".to_string())?;
    character.watched_faction_index = reputation_index;
    characters.guid().update(character);
    crate::native::reputation::watched_faction(ctx, character_guid, reputation_index);
    Ok(())
}

#[cfg(test)]
mod rep_tests {
    use super::{
        clamped_standing, discounted, faction_flags, may_be_inactive, price_modifier_for,
        rank_refuses, reputation_rank, scaled_gain, spilled_amount, with_inactive, PriceService,
        ReputationSource, StoredReputation, AT_WAR, HIDDEN, HOSTILE, INACTIVE, INVISIBLE_FORCED,
        PEACE_FORCED, UNFRIENDLY, VISIBLE,
    };

    fn stored(standing: i32, at_war: bool) -> Option<StoredReputation> {
        Some(StoredReputation {
            standing,
            earned: standing,
            at_war,
            visible: true,
        })
    }

    #[test]
    fn only_a_visible_faction_that_is_not_hidden_may_be_inactive() {
        assert!(may_be_inactive(VISIBLE));
        assert!(may_be_inactive(VISIBLE | AT_WAR));
        assert!(!may_be_inactive(0));
        assert!(!may_be_inactive(VISIBLE | HIDDEN));
        assert!(!may_be_inactive(VISIBLE | INVISIBLE_FORCED));
    }

    #[test]
    fn the_inactive_flag_joins_the_sent_flags_only_while_the_faction_may_be_inactive() {
        assert_eq!(with_inactive(VISIBLE, true), VISIBLE | INACTIVE);
        assert_eq!(with_inactive(VISIBLE, false), VISIBLE);
        assert_eq!(with_inactive(HIDDEN, true), HIDDEN);
        assert_eq!(with_inactive(0, true), 0);
    }

    #[test]
    fn a_faction_without_a_row_keeps_its_default_flags() {
        assert_eq!(
            faction_flags(HIDDEN | PEACE_FORCED, 0, None),
            HIDDEN | PEACE_FORCED
        );
        assert_eq!(faction_flags(AT_WAR, 0, None), AT_WAR);
    }

    #[test]
    fn a_faction_without_a_row_is_at_war_from_a_hostile_base_unless_peace_forced() {
        assert_eq!(faction_flags(0, -42_000, None), AT_WAR);
        assert_eq!(faction_flags(0, -3001, None), AT_WAR);
        assert_eq!(faction_flags(0, -3000, None), 0);
        assert_eq!(faction_flags(PEACE_FORCED, -42_000, None), PEACE_FORCED);
    }

    #[test]
    fn a_stored_row_is_visible_unless_its_faction_is_hidden() {
        assert_eq!(faction_flags(0, 0, stored(500, false)), VISIBLE);
        assert_eq!(faction_flags(HIDDEN, 0, stored(500, false)), HIDDEN);
        assert_eq!(
            faction_flags(INVISIBLE_FORCED | AT_WAR, 0, stored(500, false)),
            INVISIBLE_FORCED | AT_WAR
        );
    }

    #[test]
    fn a_war_toggle_alone_does_not_list_its_faction() {
        let toggled = |at_war| {
            stored(0, at_war).map(|row| StoredReputation {
                visible: false,
                ..row
            })
        };
        assert_eq!(faction_flags(0, 0, toggled(true)), AT_WAR);
        assert_eq!(faction_flags(AT_WAR, 0, toggled(false)), AT_WAR);
    }

    #[test]
    fn peace_forced_refuses_war_above_an_earned_hated() {
        assert_eq!(
            faction_flags(PEACE_FORCED, 0, stored(-6000, true)),
            PEACE_FORCED | VISIBLE
        );
        assert_eq!(
            faction_flags(PEACE_FORCED, 0, stored(-6001, true)),
            PEACE_FORCED | VISIBLE | AT_WAR
        );
        assert_eq!(faction_flags(0, 0, stored(42_000, true)), VISIBLE | AT_WAR);
    }

    #[test]
    fn a_hostile_rank_declares_war_and_a_visible_row_clears_a_default_war() {
        assert_eq!(faction_flags(0, 0, stored(-3001, false)), VISIBLE | AT_WAR);
        assert_eq!(faction_flags(0, 0, stored(-3000, false)), VISIBLE);
        assert_eq!(faction_flags(AT_WAR, 0, stored(0, false)), VISIBLE);
    }

    #[test]
    fn hostility_refuses_from_hostile_and_service_from_unfriendly() {
        assert!(rank_refuses(Some(-3001), false, HOSTILE));
        assert!(rank_refuses(Some(-42000), false, HOSTILE));
        assert!(!rank_refuses(Some(-3000), true, HOSTILE), "Unfriendly");
        assert!(rank_refuses(Some(-1), false, UNFRIENDLY), "Unfriendly");
        assert!(!rank_refuses(Some(0), true, UNFRIENDLY), "Neutral");
    }

    #[test]
    fn without_a_reputation_faction_the_templates_decide() {
        for limit in [HOSTILE, UNFRIENDLY] {
            assert!(rank_refuses(None, true, limit));
            assert!(!rank_refuses(None, false, limit));
        }
    }

    #[test]
    fn standing_reaches_the_vmangos_cap_of_42999() {
        assert_eq!(clamped_standing(42_999), 42_999);
        assert_eq!(clamped_standing(43_000), 42_999);
        assert_eq!(clamped_standing(-42_001), -42_000);
        assert_eq!(reputation_rank(42_999), 7);
    }

    #[test]
    fn a_raised_gain_rounds_its_fraction_up_as_often_as_the_fraction_says() {
        assert_eq!(scaled_gain(10, 110.0, || 0.0), 11);
        assert_eq!(scaled_gain(35, 110.0, || 0.49), 38);
        assert_eq!(scaled_gain(35, 110.0, || 0.5), 39);
    }

    #[test]
    fn fractional_reputation_rounds_up_in_proportion_to_the_remainder() {
        // Sample each equal-width interval at its midpoint. With a one-point base
        // and 100+n percent the magnitude must round to two in n of 100 draws.
        for sign in [-1, 1] {
            for n in 0..=100 {
                let mut rounded_up = 0;
                for slot in 0..100 {
                    let draw = (slot as f32 + 0.5) / 100.0;
                    let gain = scaled_gain(sign, (100 + n) as f32, || draw);
                    assert!(gain == sign || gain == 2 * sign);
                    rounded_up += i32::from(gain == 2 * sign);
                }
                assert_eq!(rounded_up, n, "sign {sign}, remainder {n}/100");
            }
        }
    }

    #[test]
    fn fractional_losses_round_by_magnitude_and_zero_rates_cancel_them() {
        assert_eq!(scaled_gain(-5, 50.0, || 0.49), -2);
        assert_eq!(scaled_gain(-5, 50.0, || 0.5), -3);
        assert_eq!(scaled_gain(-5, 0.0, || unreachable!()), 0);
    }

    #[test]
    fn quest_reputation_falls_by_a_fifth_a_level_from_six_above_the_quest_to_a_fifth() {
        let quest = ReputationSource::Quest {
            quest_level: 50,
            no_spillover_mask: 0,
        };
        let rates: Vec<f32> = [40, 55, 56, 57, 58, 59, 60]
            .into_iter()
            .map(|level| quest.level_rate(level, 0.2))
            .collect();
        assert_eq!(rates, [1.0, 1.0, 0.8, 0.6, 0.4, 0.2, 0.2]);
        let unlevelled = ReputationSource::Quest {
            quest_level: 0,
            no_spillover_mask: 0,
        };
        assert_eq!(unlevelled.level_rate(60, 0.2), 1.0);
    }

    #[test]
    fn a_spilled_share_is_cut_toward_zero() {
        assert_eq!(spilled_amount(25, 0.5), 12);
        assert_eq!(spilled_amount(-25, 0.5), -12);
        assert_eq!(spilled_amount(7, 0.25), 1);
        assert_eq!(spilled_amount(-1, 0.5), 0);
        assert_eq!(spilled_amount(100, 1.0), 100);
        assert_eq!(spilled_amount(i32::MAX, 1.0), i32::MAX);
    }

    #[test]
    fn a_quest_mask_bit_keeps_that_reward_from_spilling_over() {
        let quest = ReputationSource::Quest {
            quest_level: 0,
            no_spillover_mask: 0b101,
        };
        let spills: Vec<bool> = (0..5).map(|slot| quest.spills_over(slot)).collect();
        assert_eq!(spills, [false, true, false, true, true]);
        assert!(ReputationSource::Spell.spills_over(0));
        assert!(ReputationSource::Kill { victim_level: 5 }.spills_over(0));
    }

    #[test]
    fn a_grey_kill_leaves_a_fifth_of_its_reputation() {
        // The grey level of a level 60 Character is 47.
        let kill =
            |victim_level, rate| ReputationSource::Kill { victim_level }.level_rate(60, rate);
        assert_eq!((kill(48, 0.2), kill(47, 0.2)), (1.0, 0.2));
        assert_eq!((kill(48, 0.375), kill(47, 0.375)), (1.0, 0.375));
        assert_eq!(ReputationSource::Spell.level_rate(60, 0.375), 1.0);
    }

    #[test]
    fn rank_thresholds_match_vanilla() {
        assert_eq!(reputation_rank(-42000), 0);
        assert_eq!(reputation_rank(-1), 2);
        assert_eq!(reputation_rank(0), 3);
        assert_eq!(reputation_rank(3000), 4);
        assert_eq!(reputation_rank(9000), 5);
        assert_eq!(reputation_rank(21000), 6);
        assert_eq!(reputation_rank(42000), 7);
    }

    #[test]
    fn honored_takes_a_tenth_off_every_service() {
        for service in [PriceService::Purchase, PriceService::Taxi] {
            assert_eq!(price_modifier_for(false, 0, service), 1.0);
            assert_eq!(price_modifier_for(true, 0, service), 0.9);
        }
        assert_eq!(reputation_rank(8999), 4);
        assert_eq!(reputation_rank(9000), 5);
    }

    #[test]
    fn a_purchase_takes_a_tenth_more_from_visual_rank_three() {
        assert_eq!(price_modifier_for(false, 2, PriceService::Purchase), 1.0);
        assert_eq!(price_modifier_for(false, 3, PriceService::Purchase), 0.9);
        assert_eq!(price_modifier_for(false, 14, PriceService::Purchase), 0.9);
        assert_eq!(
            discounted(1000, price_modifier_for(true, 3, PriceService::Purchase)),
            800
        );
    }

    #[test]
    fn a_taxi_takes_five_percent_from_visual_rank_two_and_ten_from_rank_four() {
        assert_eq!(price_modifier_for(false, 1, PriceService::Taxi), 1.0);
        assert_eq!(price_modifier_for(false, 2, PriceService::Taxi), 0.95);
        assert_eq!(price_modifier_for(false, 3, PriceService::Taxi), 0.95);
        assert_eq!(price_modifier_for(false, 4, PriceService::Taxi), 0.9);
        assert_eq!(
            discounted(1000, price_modifier_for(true, 4, PriceService::Taxi)),
            800
        );
    }

    #[test]
    fn a_discounted_price_rounds_half_up_in_f32_like_vmangos() {
        assert_eq!(discounted(10, 0.95), 10);
        assert_eq!(discounted(15, 0.9), 14);
        assert_eq!(discounted(1, 0.9), 1);
        assert_eq!(discounted(0, 0.8), 0);
        assert_eq!(discounted(99, 1.0), 99);
    }
}
