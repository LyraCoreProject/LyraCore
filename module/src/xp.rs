use lyracore_shared::packing::power_type;
use spacetimedb::{log, table, ReducerContext, Table};

use crate::game_character;
use crate::game_world_entity;
use crate::WorldEntity;

pub(crate) const LEVEL_CAP: u32 = 60;

// Player::m_personalXpRate belongs to the current login. Preserve it through
// World transfers, but discard it on a fresh login, including after a crash.
#[table(accessor = game_character_xp_rate)]
pub struct PersonalXpRate {
    #[primary_key]
    pub character_guid: u64,
    pub rate: f32,
}

crate::character_owned!(delete, fn sweep_delete_game_character_xp_rate(ctx, character_guid) {
    clear_personal_rate(ctx,character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_character_xp_rate(ctx, character_guid, io) {
    table = game_character_xp_rate,
    primary_key = character_guid,
});

pub(crate) fn clear_personal_rate(ctx: &ReducerContext, guid: u64) {
    ctx.db
        .game_character_xp_rate()
        .character_guid()
        .delete(guid);
}

pub(crate) fn set_personal_rate(ctx: &ReducerContext, guid: u64, rate: f32) {
    clear_personal_rate(ctx, guid);
    ctx.db.game_character_xp_rate().insert(PersonalXpRate {
        character_guid: guid,
        rate,
    });
}

fn personal_rate(ctx: &ReducerContext, guid: u64) -> f32 {
    ctx.db
        .game_character_xp_rate()
        .character_guid()
        .find(guid)
        .map_or(1.0, |row| row.rate)
}

fn scale_personal(amount: u32, rate: f32) -> u32 {
    if rate == 1.0 {
        amount
    } else {
        (amount as f32 * rate) as u32
    }
}

pub(crate) fn pet_personal_award(ctx: &ReducerContext, owner: u64, award: u32) -> u32 {
    scale_personal(award, personal_rate(ctx, owner))
}

pub struct XpEvent {
    pub killed_guid: u64,
    pub total_exp: u32,
    pub is_kill: bool,
    pub rested_bonus: u32,
}

pub struct LevelupEvent {
    pub new_level: u32,
    pub health_gained: u32,
    pub mana_gained: u32,
    pub strength_gained: u32,
    pub agility_gained: u32,
    pub stamina_gained: u32,
    pub intellect_gained: u32,
    pub spirit_gained: u32,
}

impl XpEvent {
    pub(crate) fn send(ctx: &ReducerContext, guid: u64, event: Self) {
        crate::native::progression::xp(ctx, guid, &event);
    }
}

impl LevelupEvent {
    fn send(ctx: &ReducerContext, guid: u64, event: Self) {
        crate::native::progression::levelup(ctx, guid, &event);
    }
}

pub(crate) fn xp_to_next_level(level: u32) -> u32 {
    const XP_PER_LEVEL: [u32; 59] = [
        400, 900, 1400, 2100, 2800, 3600, 4500, 5400, 6500, 7600, 8800, 10100, 11400, 12900, 14400,
        16000, 17700, 19400, 21300, 23200, 25200, 27300, 29400, 31700, 34000, 36400, 38900, 41400,
        44300, 47400, 50800, 54500, 58600, 62800, 67100, 71600, 76100, 80800, 85700, 90700, 95800,
        101000, 106300, 111800, 117500, 123200, 129100, 135100, 141200, 147500, 153900, 160400,
        167100, 173900, 180800, 187900, 195000, 202300, 209800,
    ];
    if level == 0 || level >= LEVEL_CAP {
        return 0;
    }
    XP_PER_LEVEL[(level - 1) as usize]
}

pub(crate) fn max_health_for_level(level: u32) -> u32 {
    60 + 15 * level.saturating_sub(1)
}

pub(crate) fn grey_level(player_level: u32) -> u32 {
    match player_level {
        0..=5 => 0,
        6..=39 => player_level - 5 - player_level / 10,
        _ => player_level - 1 - player_level / 5,
    }
}

pub(crate) fn is_grey_kill(player_level: u32, mob_level: u32) -> bool {
    mob_level <= grey_level(player_level)
}

fn zero_difference(player_level: u32) -> u32 {
    match player_level {
        0..=7 => 5,
        8..=9 => 6,
        10..=11 => 7,
        12..=15 => 8,
        16..=19 => 9,
        20..=29 => 11,
        30..=39 => 12,
        40..=44 => 13,
        45..=49 => 14,
        50..=54 => 15,
        55..=59 => 16,
        _ => 17,
    }
}

pub(crate) fn base_gain_level_factor(player_level: u32, mob_level: u32) -> f32 {
    if mob_level >= player_level {
        return 1.0 + 0.05 * (mob_level - player_level).min(4) as f32;
    }
    if is_grey_kill(player_level, mob_level) {
        return 0.0;
    }
    let zero_difference = zero_difference(player_level);
    (zero_difference + mob_level).saturating_sub(player_level) as f32 / zero_difference as f32
}

fn base_gain(owner_level: u32, unit_level: u32, mob_level: u32) -> f32 {
    (owner_level * 5 + 45) as f32 * base_gain_level_factor(unit_level, mob_level)
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn xp_for_kill(mob_level: u32, player_level: u32) -> u32 {
    base_gain(player_level, player_level, mob_level).round_ties_even() as u32
}

fn is_elite_rank(rank: u8) -> bool {
    matches!(rank, 1..=3)
}

fn elite_factor(rank: u8, non_raid_dungeon: bool) -> f32 {
    match (is_elite_rank(rank), non_raid_dungeon) {
        (false, _) => 1.0,
        (true, true) => 2.5,
        (true, false) => 2.0,
    }
}

pub(crate) struct KillXpRules {
    mob_level: u32,
    rank: u8,
    non_raid_dungeon: bool,
    xp_multiplier: f32,
    damage_share: f32,
    xp_rate: f32,
}

impl KillXpRules {
    fn new(
        ctx: &ReducerContext,
        target: &WorldEntity,
        template: Option<&crate::CreatureTemplate>,
        gives_xp: bool,
        damage_share: f32,
    ) -> Self {
        Self {
            mob_level: target.level,
            damage_share,
            rank: template.map_or(0, |t| t.rank),
            xp_multiplier: template.map_or(1.0, |t| t.xp_multiplier),
            non_raid_dungeon: crate::instance::is_non_raid_dungeon_map(target.map_id),
            // Group::RewardGroupAtKill_helper adds one to mixed-grey shares even at zero gain.
            xp_rate: if gives_xp { xp_rate(ctx) } else { 0.0 },
        }
    }
}

pub(crate) fn pet_kill_xp(owner_level: u32, pet_level: u32, rules: &KillXpRules) -> u32 {
    let gain = base_gain(owner_level, pet_level, rules.mob_level);
    if gain == 0.0 {
        return 0;
    }
    (gain
        * elite_factor(rules.rank, rules.non_raid_dungeon)
        * rules.xp_multiplier
        * rules.damage_share
        * rules.xp_rate)
        .round_ties_even() as u32
}

fn kill_xp(player_level: u32, rules: &KillXpRules) -> u32 {
    pet_kill_xp(player_level, player_level, rules)
}

pub(crate) fn group_xp_rate(members: u32) -> f32 {
    match members {
        0..=2 => 1.0,
        3 => 1.166,
        4 => 1.3,
        5 => 1.4,
        _ => (1.0 - members as f32 * 0.05).max(0.01),
    }
}

struct PartyKill {
    non_grey_top_level: u32,
    // Every member's share; only a member at or below `non_grey_top_level` is paid it.
    shares: Vec<u32>,
}

fn party_kill(
    levels: &[u32],
    fallen_tagger: Option<u32>,
    rules: &KillXpRules,
) -> Option<PartyKill> {
    // Group::GetDataForXPAtKill counts the tagger even when dead. Only the
    // living receive a share, including for their pets.
    let counted = levels.iter().copied().chain(fallen_tagger);
    let top_level = counted.clone().max()?;
    let non_grey_top_level = counted
        .clone()
        .filter(|&level| !is_grey_kill(level, rules.mob_level))
        .max()?;
    let xp = kill_xp(non_grey_top_level, rules) as f32;
    let group_rate = group_xp_rate(counted.clone().count() as u32);
    let sum_level = counted.sum::<u32>() as f32;
    let shares = levels
        .iter()
        .map(|&level| {
            let share_rate = group_rate * level as f32 / sum_level;
            if top_level == non_grey_top_level {
                (xp * share_rate) as u32
            } else {
                (xp * share_rate / 2.0 + 1.0) as u32
            }
        })
        .collect();
    Some(PartyKill {
        non_grey_top_level,
        shares,
    })
}

pub(crate) enum PetKillXp<'a> {
    Alone(&'a KillXpRules),
    Party { xp: u32, non_grey_top_level: u32 },
}

#[derive(Debug, Eq, PartialEq)]
struct XpProgression {
    level: u32,
    xp: u32,
    next_level_xp: u32,
}

fn progression_after_award(
    level: u32,
    current_xp: u32,
    next_level_xp: u32,
    amount: u64,
) -> XpProgression {
    if level >= LEVEL_CAP {
        return XpProgression {
            level,
            xp: current_xp,
            next_level_xp: 0,
        };
    }

    let mut level = level;
    let mut bank = current_xp as u64 + amount;
    let mut next = next_level_xp;
    while next > 0 && bank >= next as u64 {
        bank -= next as u64;
        level += 1;
        next = xp_to_next_level(level);
    }

    XpProgression {
        level,
        xp: bank.min(u32::MAX as u64) as u32,
        next_level_xp: next,
    }
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn rank_xp_multiplier(rank: u8) -> u32 {
    if is_elite_rank(rank) {
        2
    } else {
        1
    }
}

fn xp_rate(ctx: &ReducerContext) -> f32 {
    crate::config::server_config(ctx).xp_rate
}

pub(crate) fn rated_xp(ctx: &ReducerContext, base: u32) -> u32 {
    (base as f32 * xp_rate(ctx)).round() as u32
}

// Build 5875 exploration_basexp, indexed by area level. Missing levels award zero.
fn explore_base_xp(level: u32) -> u32 {
    const AWARDS: [u32; 61] = [
        0, 5, 15, 25, 35, 45, 55, 65, 70, 80, 85, 90, 90, 90, 100, 105, 115, 125, 135, 145, 155,
        165, 175, 185, 195, 200, 210, 220, 230, 240, 245, 250, 255, 265, 270, 275, 280, 285, 285,
        300, 315, 330, 345, 360, 375, 390, 405, 420, 440, 455, 470, 490, 510, 530, 540, 560, 580,
        600, 620, 640, 660,
    ];
    AWARDS.get(level as usize).copied().unwrap_or(0)
}

pub(crate) fn exploration_award(ctx: &ReducerContext, area: u32, player: u32) -> u32 {
    // Player::CheckAreaExploreAndOutdoor truncates after applying the rate.
    (explore_xp(area, player) as f32 * xp_rate(ctx)) as u32
}

const EXPLORE_LEVEL_BAND: i32 = 5;

const EXPLORE_GREY_TAPER_PCT_PER_LEVEL: i32 = 5;

fn explore_grey_taper_pct(levels_above_area: i32) -> u32 {
    (100 - (levels_above_area - EXPLORE_LEVEL_BAND) * EXPLORE_GREY_TAPER_PCT_PER_LEVEL)
        .clamp(0, 100) as u32
}

fn explore_xp(exploration_level: u32, player_level: u32) -> u32 {
    if player_level >= LEVEL_CAP || exploration_level == 0 {
        return 0;
    }
    let area_award = explore_base_xp(exploration_level);
    match player_level as i32 - exploration_level as i32 {
        under if under < -EXPLORE_LEVEL_BAND => {
            explore_base_xp(player_level + EXPLORE_LEVEL_BAND as u32)
        }
        over if over > EXPLORE_LEVEL_BAND => area_award * explore_grey_taper_pct(over) / 100,
        _ => area_award,
    }
}

#[cfg(test)]
const REST_EIGHT_HOURS_MICROS: u64 = 8 * 3600 * 1_000_000;
const REST_CAP_PERMILLE: u64 = 750;

fn rest_bonus(base_xp: u32, pool: u32) -> (u32, u32) {
    let bonus = base_xp.min(pool).min(u32::MAX - base_xp);
    (base_xp + bonus, bonus)
}

fn rest_cap(level_xp: u64) -> u64 {
    level_xp * REST_CAP_PERMILLE / 1000
}

// Account for capped ten-second inn ticks at spend time to avoid idle writes.
fn rest_timer_after_kill(pool: u32, level: u32, since_micros: u64, now_secs: u64) -> u64 {
    if since_micros == 0 || u64::from(pool) < rest_cap(u64::from(xp_to_next_level(level))) {
        return since_micros;
    }
    let since_secs = since_micros / 1_000_000;
    let elapsed = now_secs.saturating_sub(since_secs);
    if elapsed < 10 {
        return since_micros;
    }
    (now_secs - elapsed % 10) * 1_000_000
}

pub(crate) fn rest_pool_after(
    pool: u32,
    fraction: &mut f32,
    elapsed_micros: u64,
    level: u32,
) -> u32 {
    let level_xp = xp_to_next_level(level);
    // Player::ComputeRest and SetRestBonus keep a float. Only whole points can be spent.
    let gained = elapsed_micros as f32 / 1_000_000.0 * (level_xp as f32 / 1_152_000.0);
    let balance = (pool as f32 + *fraction + gained).min(rest_cap(level_xp.into()) as f32);
    *fraction = balance.fract();
    balance as u32
}

pub(crate) fn accrue_rested_on_login(
    now_micros: i64,
    last_logout_micros: u64,
    pool: u32,
    fraction: &mut f32,
    level: u32,
    was_resting: bool,
) -> (u32, bool) {
    if last_logout_micros == 0 {
        return (pool, false);
    }
    // Player::LoadFromDB subtracts two time_t values before applying the rest rate.
    let now_secs = now_micros.max(0) as u64 / 1_000_000;
    let offline = now_secs.saturating_sub(last_logout_micros / 1_000_000) * 1_000_000;
    let effective = if was_resting { offline } else { offline / 4 };
    (rest_pool_after(pool, fraction, effective, level), true)
}

pub(crate) fn award_kill_xp(
    ctx: &ReducerContext,
    target: &WorldEntity,
    template: Option<&crate::CreatureTemplate>,
    gives_xp: bool,
    entitlement: &crate::loot::tag::DeathEntitlement,
    damage_share: f32,
) {
    let in_party = entitlement.group_id.is_some();
    let entities = ctx.db.game_world_entity();
    // vmangos `Player::GiveXP` pays only the living.
    let members: Vec<(u64, u32)> = entitlement
        .recipients
        .iter()
        .filter_map(|guid| entities.guid().find(*guid))
        .filter(|character| !character.dead)
        .map(|character| (character.guid, character.level))
        .collect();
    let levels: Vec<u32> = members.iter().map(|(_, level)| *level).collect();
    let rules = KillXpRules::new(ctx, target, template, gives_xp, damage_share);
    let fallen_tagger = if in_party
        && entitlement
            .fallen_guids()
            .any(|guid| guid == entitlement.tagger_guid)
    {
        entities
            .guid()
            .find(entitlement.tagger_guid)
            .map(|tagger| tagger.level)
    } else {
        None
    };
    let Some(kill) = party_kill(&levels, fallen_tagger, &rules) else {
        return;
    };
    for ((recipient, level), share) in members.iter().zip(kill.shares) {
        let paid = if *level <= kill.non_grey_top_level {
            share
        } else {
            0
        };
        award_xp(ctx, *recipient, target.guid, paid);
        let pet_xp = if in_party {
            PetKillXp::Party {
                xp: share,
                non_grey_top_level: kill.non_grey_top_level,
            }
        } else if paid > 0 {
            PetKillXp::Alone(&rules)
        } else {
            continue;
        };
        crate::creatures::award_hunter_pet_kill_progression(ctx, *recipient, pet_xp);
    }
}

// Player::GiveXP checks the level before the award, not after each level gained.
fn xp_capped(ctx: &ReducerContext, player: &WorldEntity) -> bool {
    player.level >= LEVEL_CAP
        || (player.level >= 20 && crate::auth::trial_restricted(ctx, player.guid))
}

fn award_xp(ctx: &ReducerContext, attacker_guid: u64, killed_guid: u64, base: u32) {
    let entities = ctx.db.game_world_entity();
    let Some(mut p) = entities.guid().find(attacker_guid) else {
        return;
    };
    if p.dead || base == 0 || xp_capped(ctx, &p) {
        return;
    }
    let base = u32::try_from(adjusted_xp(
        p.player_flags,
        base,
        crate::gm::xprate_bp(ctx),
        personal_rate(ctx, p.guid),
    ))
    .unwrap_or(u32::MAX);
    if base == 0 {
        return;
    }
    let chars = ctx.db.game_character();
    let award = match chars.guid().find(attacker_guid) {
        Some(mut c) if c.rested_xp > 0 || c.resting => {
            let previous = c.rested_xp;
            if c.resting {
                let now = crate::time::now_secs(ctx);
                crate::rest::accrue_due(&mut c, p.level, now);
                c.rested_since_micros =
                    rest_timer_after_kill(c.rested_xp, p.level, c.rested_since_micros, now);
            }
            let (granted, drained) = rest_bonus(base, c.rested_xp);
            c.rested_xp = c.rested_xp.saturating_sub(drained);
            c.rest_state = crate::rest::rest_state_after_bonus(
                c.rest_state,
                c.rested_xp,
                c.rested_fraction,
                p.level as u8,
            );
            crate::rest::set_rest_state_byte(&mut p, c.rest_state);
            if previous != c.rested_xp {
                crate::native::rested_xp_changed(ctx, c.guid, c.rested_xp);
            }
            chars.guid().update(c);
            granted
        }
        Some(_) => base,
        None => {
            log::warn!(
                "award_xp: player entity {attacker_guid} has no character row — rested XP skipped"
            );
            base
        }
    };
    XpEvent::send(
        ctx,
        attacker_guid,
        XpEvent {
            killed_guid,
            total_exp: award,
            is_kill: true,
            rested_bonus: award - base,
        },
    );
    apply_xp(ctx, &mut p, u64::from(award));
    p.update(ctx);
}

pub(crate) fn grant_xp(ctx: &ReducerContext, p: &mut WorldEntity, amount: u32) {
    grant_xp_with_notice(ctx, p, amount, |_| {});
}

/// Announce the adjusted amount before level-up messages, using the same rate as progression.
pub(crate) fn grant_xp_with_notice(
    ctx: &ReducerContext,
    p: &mut WorldEntity,
    amount: u32,
    announce: impl FnOnce(u32),
) {
    if p.dead || amount == 0 || xp_capped(ctx, p) {
        return;
    }
    let amount = adjusted_xp(
        p.player_flags,
        amount,
        crate::gm::xprate_bp(ctx),
        personal_rate(ctx, p.guid),
    );
    if amount == 0 {
        return;
    }
    announce(u32::try_from(amount).unwrap_or(u32::MAX));
    apply_xp(ctx, p, amount);
}

fn adjusted_xp(flags: u32, mut amount: u32, rate_bp: u32, personal: f32) -> u64 {
    use lyracore_shared::constants::player_flags::{NO_PLAY_TIME, PARTIAL_PLAY_TIME};
    if flags & NO_PLAY_TIME != 0 {
        return 0;
    }
    if flags & PARTIAL_PLAY_TIME != 0 {
        amount /= 2;
    }
    u64::from(scale_personal(amount, personal)) * u64::from(rate_bp) / 10_000
}

fn apply_xp(ctx: &ReducerContext, p: &mut WorldEntity, amount: u64) {
    let progression = progression_after_award(p.level, p.xp, p.next_level_xp, amount);
    p.xp = progression.xp;
    if p.level == progression.level {
        return;
    }
    let race = p.race();
    let class = p.class();
    let mut old = crate::stats::level_base(ctx, race, class, p.level);
    while p.level < progression.level {
        p.level += 1;
        crate::skill::raise_combat_caps(ctx, p.guid, p.level);
        let new = crate::stats::apply_level_stats(ctx, p, race, class, p.level);
        LevelupEvent::send(ctx, p.guid, levelup_event(p, &old, &new));
        old = new;
        // Level-up hooks read the payload; the entity row is persisted only after this loop.
        crate::hooks::fire_on_levelup(
            ctx,
            &crate::hooks::LevelupPayload {
                character_guid: p.guid,
                new_level: p.level,
            },
        );
        crate::battleground::level_changed(ctx, p.guid, p.level);
    }
    crate::character::restart_level_played_time(ctx, p.guid);
    p.next_level_xp = progression.next_level_xp;
    // Keep current power within the base maximum until vitals restore gear and aura bonuses.
    refill_level_pools(p);
    let entities = ctx.db.game_world_entity();
    if let Some(placeholder) = entities.guid().find(p.guid) {
        let moved = std::mem::replace(p, placeholder);
        moved.update(ctx);
        crate::spell::recompute_vitals(ctx, p.guid);
        crate::spell::recompute_sheet(ctx, p.guid);
        if let Some(fresh) = entities.guid().find(p.guid) {
            *p = fresh;
        }
    }
    refill_level_pools(p);
    crate::creatures::owner_levelled(ctx, p.guid, p.level);
    if p.level >= LEVEL_CAP {
        if let Some(mut character) = crate::helpers::character_by_guid(ctx, p.guid) {
            character.level = p.level as u8;
            if character.rested_xp != 0 {
                crate::native::rested_xp_changed(ctx, p.guid, 0);
            }
            character.rested_xp = 0;
            character.rested_fraction = 0.0;
            character.rest_state = lyracore_shared::packing::REST_STATE_NORMAL;
            ctx.db.game_character().guid().update(character);
        }
        crate::rest::set_rest_state_byte(p, lyracore_shared::packing::REST_STATE_NORMAL);
    }
}

/// Player::GiveLevel (d9173eca, Player.cpp:3201–3210) also fills inactive energy.
pub(crate) fn refill_level_pools(p: &mut WorldEntity) {
    if !p.dead {
        p.health = p.max_health;
    }
    p.set_each_pool(|pool| match pool.power_type {
        power_type::MANA | power_type::ENERGY => pool.max,
        power_type::RAGE => pool.current,
        _ => 0,
    });
}

fn levelup_event(
    p: &WorldEntity,
    old: &crate::stats::LevelBase,
    new: &crate::stats::LevelBase,
) -> LevelupEvent {
    let (strength, agility, stamina, intellect, spirit) = new.attributes;
    let (old_strength, old_agility, old_stamina, old_intellect, old_spirit) = old.attributes;
    LevelupEvent {
        new_level: p.level,
        health_gained: new.health.saturating_sub(old.health),
        mana_gained: if p.power_type() == power_type::MANA {
            new.power.saturating_sub(old.power)
        } else {
            0
        },
        strength_gained: strength.saturating_sub(old_strength),
        agility_gained: agility.saturating_sub(old_agility),
        stamina_gained: stamina.saturating_sub(old_stamina),
        intellect_gained: intellect.saturating_sub(old_intellect),
        spirit_gained: spirit.saturating_sub(old_spirit),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        accrue_rested_on_login, explore_xp, grey_level, group_xp_rate, kill_xp,
        max_health_for_level, party_kill, pet_kill_xp, progression_after_award, rank_xp_multiplier,
        rest_bonus, rest_pool_after, xp_for_kill, xp_to_next_level, KillXpRules, XpProgression,
        REST_EIGHT_HOURS_MICROS,
    };

    #[test]
    fn play_limits_reduce_xp_before_personal_rates_and_rest() {
        use lyracore_shared::constants::player_flags::{NO_PLAY_TIME, PARTIAL_PLAY_TIME};
        assert_eq!(super::adjusted_xp(PARTIAL_PLAY_TIME, 11, 10_000, 1.5), 7);
        assert_eq!(super::adjusted_xp(0, 11, 10_000, 0.0), 0);
        assert_eq!(super::scale_personal(11, 1.5), 16);
        assert_eq!(super::adjusted_xp(0, 11, 20_000, 1.0), 22);
        assert_eq!(super::adjusted_xp(PARTIAL_PLAY_TIME, 11, 20_000, 1.0), 10);
        assert_eq!(
            super::adjusted_xp(NO_PLAY_TIME | PARTIAL_PLAY_TIME, 11, 20_000, 1.0),
            0
        );
    }

    #[test]
    fn explore_xp_scales_off_area_level_and_caps() {
        assert_eq!(explore_xp(10, 10), 85);
        assert_eq!(explore_xp(10, 12), 85);
        assert_eq!(explore_xp(20, 10), 105);
        assert_eq!(explore_xp(10, 16), 80);
        assert_eq!(explore_xp(12, 12), 90);
        assert_eq!(explore_xp(60, 59), 660);
        assert_eq!(explore_xp(61, 59), 0);
        assert_eq!(explore_xp(2, 30), 0);
        assert_eq!(explore_xp(10, 60), 0);
        assert_eq!(explore_xp(0, 10), 0);
    }

    // d9173eca Formulas.h:36-98,156. Each row straddles a grey or zero-difference breakpoint.
    #[test]
    fn kill_xp_at_level_breakpoints_matches_the_reference_rounding() {
        for (level, grey, first, below, above, capped) in [
            (5, 0, 14, 56, 74, 84),
            (6, 1, 15, 60, 79, 90),
            (7, 2, 16, 64, 84, 96),
            (8, 3, 28, 71, 89, 102),
            (9, 4, 30, 75, 94, 108),
            (10, 4, 27, 81, 100, 114),
            (11, 5, 29, 86, 105, 120),
            (12, 6, 39, 92, 110, 126),
            (15, 9, 45, 105, 126, 144),
            (16, 10, 56, 111, 131, 150),
            (19, 13, 62, 124, 147, 168),
            (20, 13, 66, 132, 152, 174),
            (29, 22, 86, 173, 199, 228),
            (30, 22, 81, 179, 205, 234),
            (39, 31, 100, 220, 252, 288),
            (40, 31, 94, 226, 257, 294),
            (44, 35, 102, 245, 278, 318),
            (45, 35, 96, 251, 284, 324),
            (49, 39, 104, 269, 304, 348),
            (50, 39, 98, 275, 310, 354),
            (54, 43, 105, 294, 331, 378),
            (55, 43, 100, 300, 336, 384),
            (59, 47, 106, 319, 357, 408),
            (60, 47, 101, 325, 362, 414),
        ] {
            assert_eq!(grey_level(level), grey);
            for (victim, amount) in [
                (grey, 0),
                (grey + 1, first),
                (level - 1, below),
                (level + 1, above),
                (level + 4, capped),
                (level + 5, capped),
            ] {
                assert_eq!(
                    kill_xp(level, &rules(victim, 0)),
                    amount,
                    "level {level} against {victim}"
                );
            }
        }
    }

    // Group.cpp:2331-2345 splits the rounded award before Player.cpp:8216 spends rest.
    #[test]
    fn group_share_is_truncated_before_the_rest_bonus() {
        for (members, share) in [
            (1, 340),
            (2, 170),
            (3, 132),
            (4, 110),
            (5, 95),
            (6, 39),
            (10, 17),
            (19, 0),
            (20, 0),
            (21, 0),
            (40, 0),
        ] {
            let paid = paid_shares(&vec![59; members], &rules(59, 0));
            assert_eq!(paid, vec![share; members]);
            for pool in [0, share.saturating_sub(1), share, share + 1] {
                let bonus = share.min(pool);
                assert_eq!(rest_bonus(paid[0], pool), (share + bonus, bonus));
            }
        }
    }

    #[test]
    fn kill_xp_scales_the_character_level_base_by_the_level_difference() {
        assert_eq!(xp_for_kill(1, 1), 50);
        assert_eq!(xp_for_kill(10, 10), 95);
        assert_eq!(xp_for_kill(60, 60), 345);
        assert_eq!(xp_for_kill(27, 30), 146);
        assert_eq!(xp_for_kill(50, 60), 142);
        assert_eq!(xp_for_kill(40, 45), 174);
        assert_eq!(xp_for_kill(14, 20), 66);
        assert_eq!(xp_for_kill(11, 10), 100);
        assert_eq!(xp_for_kill(34, 30), 234);
    }

    #[test]
    fn kill_xp_caps_the_bonus_at_four_levels_above() {
        assert_eq!(xp_for_kill(14, 10), 114);
        assert_eq!(xp_for_kill(30, 10), 114);
    }

    #[test]
    fn kill_xp_is_zero_at_or_below_the_grey_level() {
        assert_eq!(xp_for_kill(4, 9), 0);
        assert_eq!(xp_for_kill(5, 9), 30);
        assert_eq!(xp_for_kill(1, 60), 0);
        assert_eq!(xp_for_kill(47, 60), 0);
        assert_eq!(xp_for_kill(48, 60), 101);
    }

    #[test]
    fn grey_level_follows_the_two_vmangos_bands() {
        assert_eq!(grey_level(5), 0);
        assert_eq!(grey_level(6), 1);
        assert_eq!(grey_level(10), 4);
        assert_eq!(grey_level(39), 31);
        assert_eq!(grey_level(40), 31);
        assert_eq!(grey_level(60), 47);
    }

    fn rules(mob_level: u32, rank: u8) -> KillXpRules {
        KillXpRules {
            mob_level,
            rank,
            non_raid_dungeon: false,
            xp_multiplier: 1.0,
            damage_share: 1.0,
            xp_rate: 1.0,
        }
    }

    #[test]
    fn kill_experience_applies_the_template_multiplier_before_rounding() {
        let mut kill = KillXpRules {
            xp_multiplier: 0.5,
            ..rules(20, 0)
        };
        assert_eq!(kill_xp(20, &kill), 72);
        kill.xp_rate = 2.0;
        assert_eq!(kill_xp(20, &kill), 145);
        kill.xp_multiplier = 7.0;
        assert_eq!(pet_kill_xp(20, 20, &kill), 2030);
    }

    fn dungeon_rules(mob_level: u32, rank: u8) -> KillXpRules {
        KillXpRules {
            non_raid_dungeon: true,
            ..rules(mob_level, rank)
        }
    }

    fn paid_shares(levels: &[u32], rules: &KillXpRules) -> Vec<u32> {
        party_kill(levels, None, rules).map_or_else(
            || vec![0; levels.len()],
            |kill| {
                levels
                    .iter()
                    .zip(kill.shares)
                    .map(|(level, share)| {
                        if *level <= kill.non_grey_top_level {
                            share
                        } else {
                            0
                        }
                    })
                    .collect()
            },
        )
    }

    #[test]
    fn an_elite_pays_double_and_two_and_a_half_times_in_a_non_raid_dungeon() {
        assert_eq!(kill_xp(20, &rules(20, 0)), 145);
        assert_eq!(kill_xp(20, &rules(20, 1)), 290);
        assert_eq!(kill_xp(20, &rules(20, 3)), 290);
        assert_eq!(kill_xp(20, &rules(20, 4)), 145);
        assert_eq!(kill_xp(20, &dungeon_rules(20, 1)), 362);
        assert_eq!(kill_xp(20, &dungeon_rules(20, 0)), 145);
    }

    #[test]
    fn the_xp_rate_scales_the_kill_before_rounding() {
        let rated = |mob_level, xp_rate| KillXpRules {
            xp_rate,
            ..rules(mob_level, 0)
        };
        assert_eq!(kill_xp(30, &rated(27, 1.5)), 219);
        assert_eq!(kill_xp(30, &rated(4, 2.0)), 0);
    }

    #[test]
    fn a_hunter_pet_takes_its_base_from_the_owner_and_its_factor_from_itself() {
        assert_eq!(pet_kill_xp(40, 30, &rules(32, 0)), 270);
        assert_eq!(pet_kill_xp(20, 15, &rules(18, 0)), 167);
        assert_eq!(pet_kill_xp(60, 58, &rules(60, 0)), 380);
        assert_eq!(pet_kill_xp(20, 20, &dungeon_rules(20, 1)), 362);
        assert_eq!(pet_kill_xp(60, 20, &rules(10, 0)), 0);
    }

    #[test]
    fn group_rate_grows_to_five_members_then_falls_five_percent_a_member() {
        assert_eq!(group_xp_rate(1), 1.0);
        assert_eq!(group_xp_rate(2), 1.0);
        assert_eq!(group_xp_rate(3), 1.166);
        assert_eq!(group_xp_rate(4), 1.3);
        assert_eq!(group_xp_rate(5), 1.4);
        assert_eq!(group_xp_rate(8), 0.6);
        assert_eq!(group_xp_rate(40), 0.01);
    }

    #[test]
    fn a_lone_member_gets_the_whole_kill() {
        assert_eq!(paid_shares(&[30], &rules(27, 0)), [146]);
        assert_eq!(paid_shares(&[60], &rules(50, 0)), [142]);
        assert_eq!(paid_shares(&[9], &rules(4, 0)), [0]);
    }

    #[test]
    fn a_party_splits_the_top_members_kill_by_level() {
        assert_eq!(paid_shares(&[20, 18], &rules(19, 0)), [69, 62]);
        assert_eq!(paid_shares(&[60, 20], &rules(60, 0)), [258, 86]);
    }

    #[test]
    fn a_fallen_tagger_counts_toward_the_split_but_receives_no_share() {
        let kill = party_kill(&[20, 20], Some(30), &rules(27, 0)).unwrap();
        assert_eq!(kill.non_grey_top_level, 30);
        assert_eq!(kill.shares, [48, 48]);
        let grey = party_kill(&[20, 20], Some(30), &rules(20, 0)).unwrap();
        assert_eq!(grey.non_grey_top_level, 20);
        assert_eq!(grey.shares, [25, 25]);
    }

    #[test]
    fn a_full_party_adds_the_group_bonus() {
        assert_eq!(paid_shares(&[60; 5], &rules(60, 0)), [96; 5]);
    }

    #[test]
    fn a_grey_top_member_earns_nothing_and_halves_the_rest() {
        assert_eq!(paid_shares(&[60, 40], &rules(45, 0)), [0, 59]);
    }

    #[test]
    fn a_member_above_the_non_grey_top_still_has_a_share_for_a_pet() {
        let kill = party_kill(&[60, 40], None, &rules(45, 0)).unwrap();
        assert_eq!(kill.non_grey_top_level, 40);
        assert_eq!(kill.shares, [89, 59]);
    }

    #[test]
    fn a_kill_grey_to_every_member_pays_nobody() {
        assert!(party_kill(&[60, 55], None, &rules(40, 0)).is_none());
        assert!(party_kill(&[], None, &rules(40, 0)).is_none());
    }

    #[test]
    fn level_up_refills_energy_and_health_but_preserves_rage_up_to_max() {
        use lyracore_shared::packing::{power_type, unit_bytes_0};

        let mut p = crate::helpers::tests::entity(7, 0, 0, 0, 0);
        p.unit_bytes_0 = unit_bytes_0(1, 4, 0, power_type::ENERGY);
        p.health = 1;
        p.max_health = 350;
        p.power = 13;
        p.max_power = 100;
        super::refill_level_pools(&mut p);
        assert_eq!((p.health, p.power), (350, 100));

        p.unit_bytes_0 = unit_bytes_0(1, 1, 0, power_type::RAGE);
        p.max_power = 1000;
        p.power = 230;
        super::refill_level_pools(&mut p);
        assert_eq!(p.power, 230);
        p.power = 1010;
        super::refill_level_pools(&mut p);
        assert_eq!(p.power, 1000);
    }

    #[test]
    fn level_up_reports_creation_gains_and_refills_both_cat_form_pools() {
        use crate::stats::LevelBase;
        use lyracore_shared::packing::{power_type, unit_bytes_0};

        let mut p = crate::helpers::tests::entity(7, 0, 0, 0, 0);
        p.unit_bytes_0 = unit_bytes_0(4, 11, 0, power_type::MANA);
        p.level = 21;
        p.max_power = 850;
        p.spirit = 60;
        let old = LevelBase {
            health: 480,
            power: 700,
            attributes: (20, 21, 22, 23, 24),
        };
        let new = LevelBase {
            health: 505,
            power: 730,
            attributes: (20, 22, 23, 25, 25),
        };
        let gain = super::levelup_event(&p, &old, &new);
        assert_eq!(
            (gain.new_level, gain.health_gained, gain.mana_gained),
            (21, 25, 30)
        );
        assert_eq!(
            (
                gain.strength_gained,
                gain.agility_gained,
                gain.stamina_gained,
                gain.intellect_gained,
                gain.spirit_gained
            ),
            (0, 1, 1, 2, 1)
        );

        p.show_pool(power_type::ENERGY);
        let gain = super::levelup_event(&p, &old, &new);
        assert_eq!(gain.mana_gained, 0);
        super::refill_level_pools(&mut p);
        assert_eq!((p.power, p.own_pool().current), (100, 850));
    }

    #[test]
    fn xp_progression_preserves_the_bank_and_ignores_awards_at_the_cap() {
        assert_eq!(
            progression_after_award(60, 37, 0, 500),
            XpProgression {
                level: 60,
                xp: 37,
                next_level_xp: 0,
            }
        );
    }

    #[test]
    fn xp_progression_keeps_the_remainder_when_the_award_reaches_the_cap() {
        assert_eq!(
            progression_after_award(59, 209_799, 209_800, 38),
            XpProgression {
                level: 60,
                xp: 37,
                next_level_xp: 0,
            }
        );
    }

    #[test]
    fn xp_progression_keeps_the_exact_remainder_across_multiple_levels() {
        assert_eq!(
            progression_after_award(1, 350, 400, 1_000),
            XpProgression {
                level: 3,
                xp: 50,
                next_level_xp: 1_400,
            }
        );
    }

    #[test]
    fn zero_threshold_below_the_cap_remains_inert() {
        assert_eq!(
            progression_after_award(10, 5, 0, 10),
            XpProgression {
                level: 10,
                xp: 15,
                next_level_xp: 0,
            }
        );
    }

    #[test]
    fn rest_bonus_doubles_until_the_pool_drains() {
        assert_eq!(rest_bonus(50, 1000), (100, 50));
        assert_eq!(rest_bonus(50, 20), (70, 20));
        assert_eq!(rest_bonus(50, 0), (50, 0));
        assert_eq!(rest_bonus(50, 50), (100, 50));
        assert_eq!(rest_bonus(u32::MAX - 1, 50), (u32::MAX, 1));
    }

    #[test]
    fn short_rests_and_offline_fractions_add_up_to_spendable_points() {
        let mut fraction = 0.0;
        let now = REST_EIGHT_HOURS_MICROS + 1;
        let (pool, _) = accrue_rested_on_login(now as i64, 1, 0, &mut fraction, 1, false);
        assert_eq!(pool, 2);
        assert_eq!(fraction, 0.5);
        let pool = rest_pool_after(pool, &mut fraction, 1_440_000_000, 1);
        assert_eq!(rest_bonus(10, pool), (13, 3));
        assert_eq!(fraction, 0.0);
    }

    #[test]
    fn a_kill_cannot_refill_spent_rest_from_hours_at_the_cap() {
        let since = 1_000_000;
        let now = 1 + 8 * 3600 + 5;
        let timer = super::rest_timer_after_kill(300, 1, since, now);
        assert_eq!(timer, since + REST_EIGHT_HOURS_MICROS);
        let (_, spent) = rest_bonus(50, 300);
        let elapsed = now * 1_000_000 - timer;
        assert_eq!(rest_pool_after(300 - spent, &mut 0.0, elapsed, 1), 250);
        assert_eq!(super::rest_timer_after_kill(299, 1, since, now), since);
        assert_eq!(super::rest_timer_after_kill(300, 1, since, 10), since);
        assert_eq!(super::rest_timer_after_kill(300, 1, since, 11), 11_000_000);
        assert_eq!(super::rest_timer_after_kill(300, 1, 0, now), 0);
    }

    #[test]
    fn rest_pool_accrues_2_5pct_per_8h_capped_at_75pct_of_next_level() {
        assert_eq!(rest_pool_after(0, &mut 0.0, REST_EIGHT_HOURS_MICROS, 1), 10);
        assert_eq!(
            rest_pool_after(0, &mut 0.0, 3 * REST_EIGHT_HOURS_MICROS, 1),
            30
        );
        assert_eq!(
            rest_pool_after(100, &mut 0.0, REST_EIGHT_HOURS_MICROS, 1),
            110
        );
        assert_eq!(
            rest_pool_after(0, &mut 0.0, 10_000 * REST_EIGHT_HOURS_MICROS, 1),
            300
        );
        assert_eq!(rest_pool_after(123, &mut 0.0, 0, 1), 123);
        assert_eq!(
            rest_pool_after(123, &mut 0.0, REST_EIGHT_HOURS_MICROS, 60),
            0
        );
        assert_eq!(rest_pool_after(123, &mut 0.0, 0, 60), 0);
    }

    #[test]
    fn elite_rank_pays_double_xp() {
        assert_eq!(rank_xp_multiplier(0), 1);
        assert_eq!(rank_xp_multiplier(1), 2);
        assert_eq!(rank_xp_multiplier(2), 2);
        assert_eq!(rank_xp_multiplier(3), 2);
        assert_eq!(rank_xp_multiplier(4), 1);
        assert_eq!(rank_xp_multiplier(9), 1);
    }

    #[test]
    fn accrue_on_login_needs_a_prior_logout_and_is_consumed_once() {
        let now = 1_000_000 * 3600 * 24;
        assert_eq!(
            accrue_rested_on_login(now, 0, 0, &mut 0.0, 1, true),
            (0, false)
        );
        let eight_h_ago = (now as u64) - REST_EIGHT_HOURS_MICROS;
        assert_eq!(
            accrue_rested_on_login(now, eight_h_ago, 0, &mut 0.0, 1, true),
            (10, true)
        );
        assert_eq!(
            accrue_rested_on_login(now, (now as u64) + 999, 5, &mut 0.0, 1, true),
            (5, true)
        );
    }

    #[test]
    fn offline_rest_counts_second_boundaries_before_applying_the_rate() {
        for resting in [true, false] {
            let mut fraction = 0.0;
            accrue_rested_on_login(1_999_999, 1_000_001, 0, &mut fraction, 1, resting);
            assert_eq!(fraction, 0.0);
            accrue_rested_on_login(2_000_000, 1_999_999, 0, &mut fraction, 1, resting);
            let seconds = if resting { 1.0 } else { 0.25 };
            assert_eq!(fraction, seconds * (400.0 / 1_152_000.0));
        }
    }

    #[test]
    fn offline_rest_rate_is_full_in_a_rest_area_and_quarter_in_the_field() {
        let now = 1_000_000 * 3600 * 24;
        let eight_h_ago = (now as u64) - REST_EIGHT_HOURS_MICROS;
        assert_eq!(
            accrue_rested_on_login(now, eight_h_ago, 0, &mut 0.0, 1, true),
            (10, true)
        );
        assert_eq!(
            accrue_rested_on_login(now, eight_h_ago, 0, &mut 0.0, 1, false),
            (2, true)
        );
    }

    #[test]
    fn health_curve_agrees_with_login_and_ding() {
        assert_eq!(max_health_for_level(1), 60);
        assert_eq!(max_health_for_level(2), 75);
        assert_eq!(max_health_for_level(3), 90);
    }

    #[test]
    fn xp_curve_matches_vanilla_low_levels_and_caps() {
        assert_eq!(xp_to_next_level(1), 400);
        assert_eq!(xp_to_next_level(2), 900);
        assert_eq!(xp_to_next_level(3), 1400);
        assert_eq!(xp_to_next_level(4), 2100);
        assert_eq!(xp_to_next_level(5), 2800);
        assert_eq!(xp_to_next_level(10), 7600);
        assert_eq!(xp_to_next_level(11), 8800);
        assert_eq!(xp_to_next_level(40), 90700);
        assert_eq!(xp_to_next_level(59), 209800);
        assert_eq!(xp_to_next_level(60), 0, "no XP needed at the cap");
        assert_eq!(xp_to_next_level(61), 0, "past the cap stays 0");
        assert_eq!(xp_to_next_level(0), 0);
    }
}
