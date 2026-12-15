//! Honor: kills, rank and weekly standings. docs/schema.md "Honor" gives the model.

mod gain;
mod rank;
mod standing;

use std::collections::BTreeMap;

use lyracore_protocol::codec::HonorView;
use lyracore_shared::constants::creature_traits;
use lyracore_shared::faction;
use spacetimedb::{table, ReducerContext, ScheduleAt, SpacetimeType, Table, TimeDuration};

use crate::{game_aura, game_world_entity, CreatureTemplate, WorldEntity};

const DAY_SECS: u64 = 86_400;
// vmangos `Unit::Update` forgets the damage a unit took once 60 s pass without more.
const DAMAGE_MEMORY_MS: u64 = 60_000;
// vmangos SPELL_AURA_NO_PVP_CREDIT, kept in an A_FLAG effect's p1; Honorless Target alone has it.
const AURA_NO_PVP_CREDIT: i32 = 159;
pub(crate) const HONORLESS_TARGET_SPELL: u32 = 2479;
// vmangos `HonorMgr::SendPVPCredit` names a racial leader with rank 19.
const RACIAL_LEADER_CREDIT_RANK: u8 = 19;
// vmangos `Player::GetReputationPriceDiscount`: the capital and Alterac Valley factions.
const RANK_DISCOUNT_FACTIONS: [u32; 10] = [72, 47, 54, 69, 730, 68, 76, 81, 530, 729];
// The most missed weeks one close decays.
const MAX_IDLE_WEEKS: u32 = 52;
// vmangos `HonorMaintenancer::CheckMaintenanceDay` looks at the day once a minute.
const ROLL_INTERVAL_MICROS: i64 = 60_000_000;

/// One Character's honor; `day` and `week_start_day` date the counters beside them.
#[derive(Clone, Debug, PartialEq)]
#[table(accessor = game_character_honor, index(accessor = by_week, btree(columns = [week_start_day])))]
pub struct CharacterHonor {
    #[primary_key]
    pub character_guid: u64,
    pub rank_points: f32,
    /// The highest Honor Rank held: 0, or 5 to 18.
    pub highest_rank: u8,
    /// The place in last week's standings; 0 for none.
    pub standing: u32,
    /// Lifetime kills up to the last closed week; the open week's kills come on top.
    pub stored_honorable_kills: u32,
    pub stored_dishonorable_kills: u32,
    pub last_week_honorable_kills: u32,
    pub last_week_honor: u32,
    pub week_start_day: u32,
    pub week_honorable_kills: u32,
    pub week_dishonorable_kills: u32,
    pub week_honor: u32,
    pub day: u32,
    pub today_honorable_kills: u32,
    pub today_dishonorable_kills: u32,
    pub today_honor: u32,
    pub yesterday_honorable_kills: u32,
    pub yesterday_honor: u32,
    /// Today's honorable kills per victim Character, for the repeated-kill decay.
    pub today_victims: Vec<VictimKills>,
}

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub struct VictimKills {
    pub victim_guid: u64,
    pub kills: u32,
}

/// vmangos `m_damageTakenHistory`: damage on a Character since it last went 60 s without any.
#[table(accessor = game_honor_damage)]
pub struct HonorDamage {
    #[primary_key]
    pub character_guid: u64,
    pub last_damage_ms: u64,
    pub shares: Vec<DamageShare>,
}

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub struct DamageShare {
    /// The Character that dealt the damage, itself or through a unit it owns; 0 for any other unit.
    pub attacker_guid: u64,
    pub damage: u32,
}

/// The interval that fires [`roll_honor`]; `rolled_day` is the last day it rolled.
#[table(accessor = game_honor_roll_schedule, scheduled(roll_honor))]
pub struct HonorRollSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub rolled_day: u32,
}

crate::outside_table_catalog!(
    game_city_protector,
    game_honor_config,
    game_character_honor,
    game_honor_damage,
    game_honor_roll_schedule
);

crate::character_owned!(delete, fn sweep_delete_game_character_honor(ctx, character_guid) {
    ctx.db.game_character_honor().character_guid().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_character_honor(ctx, character_guid, io) {
    table = game_character_honor,
    primary_key = character_guid,
});
crate::character_owned!(delete, fn sweep_delete_game_honor_damage(ctx, character_guid) {
    clear_damage_history(ctx, character_guid);
});
// vmangos keeps the history across a far teleport; a Transfer starts the destination with none.
crate::character_owned!(not_transported, fn sweep_transfer_game_honor_damage());

/// One title per race on a Realm that runs standings.
#[table(accessor = game_city_protector)]
pub struct CityProtector {
    #[primary_key]
    pub race: u8,
    #[unique]
    pub character_guid: u64,
}

crate::character_owned!(delete, fn sweep_delete_game_city_protector(ctx, character_guid) {
    ctx.db.game_city_protector().character_guid().delete(character_guid);
});
// The Realm announces the same winners on every World Shard.
crate::character_owned!(not_transported, fn sweep_transfer_game_city_protector());

fn set_city_title(ctx: &ReducerContext, guid: u64, race: u8) {
    if let Some(mut player) = ctx.db.game_world_entity().guid().find(guid) {
        player.player_bytes_3 = with_title(player.player_bytes_3, race);
        player.update(ctx);
    }
}

// PLAYER_BYTES_3 byte 2 is the race of the city protected, or zero.
fn with_title(bytes: u32, race: u8) -> u32 {
    (bytes & 0xFF00_FFFF) | u32::from(race) << 16
}

pub(crate) fn assign_city_titles(ctx: &ReducerContext, mut winners: BTreeMap<u8, (u32, u64)>) {
    let titles = ctx.db.game_city_protector();
    for race in 1..=8 {
        let next = winners.remove(&race).map(|(_, guid)| guid);
        if let Some(old) = titles.race().find(race) {
            if Some(old.character_guid) == next {
                continue;
            }
            titles.race().delete(race);
            set_city_title(ctx, old.character_guid, 0);
        }
        if let Some(character_guid) = next {
            titles.insert(CityProtector {
                race,
                character_guid,
            });
            set_city_title(ctx, character_guid, race);
        }
    }
}

/// The shipped 1.12 honor settings apply until the Operator overrides them.
#[table(accessor = game_honor_config)]
pub struct HonorConfig {
    #[primary_key]
    pub id: u8,
    pub maintenance_day: u8,
    pub timezone_hours: i8,
    pub minimum_kills: u8,
    pub decay: f32,
    pub pool_size_per_faction: u32,
    pub city_protector: bool,
}

impl Default for HonorConfig {
    fn default() -> Self {
        Self {
            id: 0,
            maintenance_day: 3,
            timezone_hours: 0,
            minimum_kills: 15,
            decay: 0.2,
            pool_size_per_faction: 0,
            city_protector: false,
        }
    }
}

impl HonorConfig {
    fn load(ctx: &ReducerContext) -> Self {
        ctx.db.game_honor_config().id().find(0).unwrap_or_default()
    }

    fn day(&self, seconds: u64) -> u32 {
        let local = seconds.saturating_add_signed(i64::from(self.timezone_hours) * 3600);
        (local / DAY_SECS) as u32
    }

    // tm_wday starts on Sunday. Unix day zero was a Thursday.
    pub(crate) fn week_start(&self, day: u32) -> u32 {
        day.saturating_sub((day % 7 + 11 - u32::from(self.maintenance_day)) % 7)
    }

    fn validate(&self) -> Result<(), String> {
        if self.maintenance_day > 6 {
            return Err("honor maintenance day must be 0 (Sunday) through 6 (Saturday)".into());
        }
        if !(0.0..=1.0).contains(&self.decay) {
            return Err("honor decay must be between 0 and 1".into());
        }
        Ok(())
    }
}

/// Zero minimum selects the patch default. Zero pool size uses each team's actual standings.
#[spacetimedb::reducer]
pub fn set_honor_config(
    ctx: &ReducerContext,
    maintenance_day: u8,
    timezone_hours: i8,
    minimum_kills: u8,
    decay: f32,
    pool_size_per_faction: u32,
    city_protector: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let config = HonorConfig {
        id: 0,
        maintenance_day,
        timezone_hours,
        minimum_kills: if minimum_kills == 0 {
            HonorConfig::default().minimum_kills
        } else {
            minimum_kills
        },
        decay,
        pool_size_per_faction,
        city_protector,
    };
    config.validate()?;
    if !city_protector {
        assign_city_titles(ctx, BTreeMap::new());
    }
    let configs = ctx.db.game_honor_config();
    if configs.id().find(0).is_some() {
        configs.id().update(config);
    } else {
        configs.insert(config);
    }
    Ok(())
}

impl CharacterHonor {
    fn new(character_guid: u64, day: u32, config: &HonorConfig) -> Self {
        Self {
            character_guid,
            rank_points: 0.0,
            highest_rank: 0,
            standing: 0,
            stored_honorable_kills: 0,
            stored_dishonorable_kills: 0,
            last_week_honorable_kills: 0,
            last_week_honor: 0,
            week_start_day: config.week_start(day),
            week_honorable_kills: 0,
            week_dishonorable_kills: 0,
            week_honor: 0,
            day,
            today_honorable_kills: 0,
            today_dishonorable_kills: 0,
            today_honor: 0,
            yesterday_honorable_kills: 0,
            yesterday_honor: 0,
            today_victims: Vec::new(),
        }
    }

    /// The row as it reads on `day`: the day before becomes yesterday and older counters lapse.
    fn on(mut self, day: u32) -> Self {
        if self.day >= day {
            return self;
        }
        let (kills, honor) = if self.day + 1 == day {
            (self.today_honorable_kills, self.today_honor)
        } else {
            (0, 0)
        };
        self.yesterday_honorable_kills = kills;
        self.yesterday_honor = honor;
        self.today_honorable_kills = 0;
        self.today_dishonorable_kills = 0;
        self.today_honor = 0;
        self.today_victims.clear();
        self.day = day;
        self
    }

    fn rank(&self) -> u8 {
        rank::rank_of(self.rank_points)
    }

    fn kills_today_of(&self, victim_guid: u64) -> u32 {
        self.today_victims
            .iter()
            .find(|victim| victim.victim_guid == victim_guid)
            .map_or(0, |victim| victim.kills)
    }

    fn count_kill_of(&mut self, victim_guid: u64) {
        match self
            .today_victims
            .iter_mut()
            .find(|victim| victim.victim_guid == victim_guid)
        {
            Some(victim) => victim.kills = victim.kills.saturating_add(1),
            None => self.today_victims.push(VictimKills {
                victim_guid,
                kills: 1,
            }),
        }
    }

    fn add_honorable_kill(&mut self, honor: u32) {
        self.today_honorable_kills = self.today_honorable_kills.saturating_add(1);
        self.week_honorable_kills = self.week_honorable_kills.saturating_add(1);
        self.add_bonus(honor);
    }

    /// vmangos `HonorMgr::Add` with `BONUS`: honor that counts no kill.
    fn add_bonus(&mut self, honor: u32) {
        self.today_honor = self.today_honor.saturating_add(honor);
        self.week_honor = self.week_honor.saturating_add(honor);
    }

    /// vmangos `HonorMgr::Add`: the cost leaves the rank points at once and stops at 0.
    fn add_dishonorable_kill(&mut self, cost: f32) {
        self.rank_points = (self.rank_points - cost).max(0.0);
        self.today_dishonorable_kills = self.today_dishonorable_kills.saturating_add(1);
        self.week_dishonorable_kills = self.week_dishonorable_kills.saturating_add(1);
    }

    /// Rotate counters at snapshot time so kills during the Realm round belong to the new week.
    fn open_week(&mut self, start_day: u32) {
        let missed_weeks = missed(self.week_start_day, start_day);
        self.standing = 0;
        self.stored_honorable_kills = self
            .stored_honorable_kills
            .saturating_add(self.week_honorable_kills);
        self.stored_dishonorable_kills = self
            .stored_dishonorable_kills
            .saturating_add(self.week_dishonorable_kills);
        self.last_week_honorable_kills = self.week_honorable_kills;
        self.last_week_honor = self.week_honor;
        self.week_honorable_kills = 0;
        self.week_dishonorable_kills = 0;
        self.week_honor = 0;
        if missed_weeks > 0 {
            self.last_week_honorable_kills = 0;
            self.last_week_honor = 0;
        }
        self.week_start_day = start_day;
    }

    fn award(&mut self, award: Award) {
        let cost = (award.previous_points - self.rank_points).max(0.0);
        self.highest_rank =
            rank::highest(self.highest_rank, rank::rank_of(award.outcome.rank_points));
        self.rank_points = award.outcome.rank_points;
        self.standing = award.outcome.standing;
        if award.missed > 0 {
            self.standing = 0;
            for _ in 0..award.missed.min(MAX_IDLE_WEEKS) {
                self.rank_points = standing::idle(self.rank_points, award.decay).rank_points;
            }
        }
        self.rank_points = (self.rank_points - cost).max(0.0);
    }

    #[cfg(test)]
    fn close_week(&mut self, outcome: standing::Outcome, start_day: u32, decay: f32) {
        let award = Award {
            guid: self.character_guid,
            previous_points: self.rank_points,
            missed: missed(self.week_start_day, start_day),
            outcome,
            decay,
        };
        self.open_week(start_day);
        self.award(award);
    }

    fn view(&self) -> HonorView {
        let short = |count: u32| u16::try_from(count).unwrap_or(u16::MAX);
        HonorView {
            today_honorable_kills: short(self.today_honorable_kills),
            today_dishonorable_kills: short(self.today_dishonorable_kills),
            yesterday_honorable_kills: self.yesterday_honorable_kills,
            yesterday_honor: self.yesterday_honor,
            week_honorable_kills: self.week_honorable_kills,
            week_honor: self.week_honor,
            last_week_honorable_kills: self.last_week_honorable_kills,
            last_week_honor: self.last_week_honor,
            last_week_standing: self.standing,
            lifetime_honorable_kills: self
                .stored_honorable_kills
                .saturating_add(self.week_honorable_kills),
            lifetime_dishonorable_kills: self
                .stored_dishonorable_kills
                .saturating_add(self.week_dishonorable_kills),
            highest_rank: self.highest_rank,
            rank_progress: rank::progress_bar(self.rank_points),
            stealthed: false,
            action_bars: 0,
        }
    }
}

fn read(ctx: &ReducerContext, character_guid: u64) -> CharacterHonor {
    let config = HonorConfig::load(ctx);
    let day = config.day(crate::time::now_secs(ctx));
    ctx.db
        .game_character_honor()
        .character_guid()
        .find(character_guid)
        .map_or_else(
            || CharacterHonor::new(character_guid, day, &config),
            |row| row.on(day),
        )
}

pub(crate) fn migrate(
    ctx: &ReducerContext,
    guid: u64,
    source: &crate::character_migration::MigratedHonor,
) -> Result<(), String> {
    if source == &crate::character_migration::MigratedHonor::default() {
        return Ok(());
    }
    let mut row = read(ctx, guid);
    restore_honor(&mut row, source)?;
    save(ctx, &mut row);
    Ok(())
}

pub(crate) fn migrate_victims(ctx: &ReducerContext, guid: u64, victims: Vec<(u32, u64, u32)>) {
    let mut row = read(ctx, guid);
    if merge_victims(&mut row, victims) {
        save(ctx, &mut row);
    }
}

// Retrying an import must neither add the kills again nor erase later play.
fn merge_victims(row: &mut CharacterHonor, victims: Vec<(u32, u64, u32)>) -> bool {
    let mut changed = false;
    for (day, victim_guid, kills) in victims {
        if day != row.day || kills == 0 {
            continue;
        }
        match row
            .today_victims
            .iter_mut()
            .find(|victim| victim.victim_guid == victim_guid)
        {
            Some(victim) if victim.kills >= kills => continue,
            Some(victim) => victim.kills = kills,
            None => row.today_victims.push(VictimKills { victim_guid, kills }),
        }
        changed = true;
    }
    changed
}

fn restore_honor(
    row: &mut CharacterHonor,
    source: &crate::character_migration::MigratedHonor,
) -> Result<(), String> {
    if !source.rank_points.is_finite()
        || source.rank_points < 0.0
        || !matches!(source.highest_rank, 0 | rank::FIRST_RANK..=rank::TOP_RANK)
    {
        return Err("invalid migrated honor rank".into());
    }
    row.rank_points = source.rank_points;
    row.highest_rank = source.highest_rank;
    row.standing = source.standing;
    row.last_week_honorable_kills = source.last_week_honorable_kills;
    row.last_week_honor = source.last_week_honor;
    row.stored_honorable_kills = source.stored_honorable_kills;
    row.stored_dishonorable_kills = source.stored_dishonorable_kills;
    let mut week_honor = 0.0;
    for day in &source.days {
        if !day.honor.is_finite() || day.honor < 0.0 {
            return Err("invalid migrated honor contribution".into());
        }
        // The source retains yesterday across a reset. Its kills are already stored.
        if day.day == row.day {
            row.today_honorable_kills = day.honorable_kills;
            row.today_dishonorable_kills = day.dishonorable_kills;
            row.today_honor = day.honor as u32;
        } else if day.day.checked_add(1) == Some(row.day) {
            row.yesterday_honorable_kills = day.honorable_kills;
            row.yesterday_honor = day.honor as u32;
        }
        if (row.week_start_day..=row.day).contains(&day.day) {
            row.week_honorable_kills = row.week_honorable_kills.saturating_add(day.honorable_kills);
            row.week_dishonorable_kills = row
                .week_dishonorable_kills
                .saturating_add(day.dishonorable_kills);
            week_honor += day.honor;
        }
    }
    row.week_honor = week_honor as u32;
    Ok(())
}

/// Saves `row` with the highest rank it reaches and puts its rank on the entity for viewers.
fn save(ctx: &ReducerContext, row: &mut CharacterHonor) {
    row.highest_rank = rank::highest(row.highest_rank, row.rank());
    let honors = ctx.db.game_character_honor();
    if honors.character_guid().find(row.character_guid).is_some() {
        honors.character_guid().update(row.clone());
    } else {
        honors.insert(row.clone());
    }
    if let Some(mut character) = ctx.db.game_world_entity().guid().find(row.character_guid) {
        let shown = with_rank(character.player_bytes_3, row.rank());
        if character.player_bytes_3 != shown {
            character.player_bytes_3 = shown;
            character.update(ctx);
        }
    }
}

/// Saves `row` and sends its owner the Honor tab.
fn commit(ctx: &ReducerContext, mut row: CharacterHonor) {
    save(ctx, &mut row);
    crate::native::pvp::honor_changed(ctx, row.character_guid, || row.view());
}

/// PLAYER_BYTES_3 with `rank` in byte 3; viewers read a Character's Honor Rank from it.
fn with_rank(player_bytes_3: u32, rank: u8) -> u32 {
    (player_bytes_3 & 0x00FF_FFFF) | u32::from(rank) << 24
}

/// The Honor Rank a Character holds now; a vendor's rank requirement reads it.
pub(crate) fn current_rank(ctx: &ReducerContext, character_guid: u64) -> u8 {
    ctx.db
        .game_character_honor()
        .character_guid()
        .find(character_guid)
        .map_or(0, |row| row.rank())
}

/// The rank number the client shows for the Honor Rank a Character holds now, 0 to 14.
pub(crate) fn current_visual_rank(ctx: &ReducerContext, character_guid: u64) -> u8 {
    rank::visual_rank(current_rank(ctx, character_guid))
}

/// The highest Honor Rank a Character has held; an item's rank requirement reads it.
pub(crate) fn highest_rank(ctx: &ReducerContext, character_guid: u64) -> u8 {
    ctx.db
        .game_character_honor()
        .character_guid()
        .find(character_guid)
        .map_or(0, |row| row.highest_rank)
}

/// The Honor tab of a Character as it reads today.
pub(crate) fn view(ctx: &ReducerContext, character_guid: u64) -> HonorView {
    HonorView {
        action_bars: crate::client_state::action_bars(ctx, character_guid),
        stealthed: crate::spell::is_stealthed(ctx, character_guid),
        ..read(ctx, character_guid).view()
    }
}

/// Whether `faction` is a capital or Alterac Valley faction, whose services take a rank discount.
pub(crate) fn is_rank_discount_faction(faction: u32) -> bool {
    RANK_DISCOUNT_FACTIONS.contains(&faction)
}

/// Stamps the rank byte on a Character entering the world, before viewers build its CREATE.
pub(crate) fn enter_world(ctx: &ReducerContext, character: &mut WorldEntity) {
    let title = ctx
        .db
        .game_city_protector()
        .character_guid()
        .find(character.guid)
        .map_or(0, |row| row.race);
    character.player_bytes_3 = with_title(
        with_rank(character.player_bytes_3, current_rank(ctx, character.guid)),
        title,
    );
}

/// Whether a kill of `unit_guid` yields no honor: it holds Honorless Target.
pub(crate) fn has_no_pvp_credit(ctx: &ReducerContext, unit_guid: u64) -> bool {
    ctx.db
        .game_aura()
        .by_target()
        .filter(&unit_guid)
        .any(|aura| aura.eff_kind == crate::spell::A_FLAG && aura.eff_p1 == AURA_NO_PVP_CREDIT)
}

/// A full logout destroys the vmangos Player and its damage history.
pub(crate) fn clear_damage_history(ctx: &ReducerContext, character_guid: u64) {
    ctx.db
        .game_honor_damage()
        .character_guid()
        .delete(character_guid);
}

/// vmangos `Unit::DealDamage`: damage on a Character counts for the Character its attacker serves.
pub(crate) fn damaged(
    ctx: &ReducerContext,
    attacker: Option<&WorldEntity>,
    victim: &WorldEntity,
    damage: u32,
) {
    if !victim.is_player() || damage == 0 || attacker.is_some_and(|a| a.guid == victim.guid) {
        return;
    }
    let attacker_guid = attacker
        .and_then(|attacker| crate::pvp::affecting_character(ctx, attacker))
        .map_or(0, |character| character.guid);
    let now_ms = crate::time::now_ms(ctx);
    let history = ctx.db.game_honor_damage();
    let known = history.character_guid().find(victim.guid);
    let mut shares = known
        .as_ref()
        .filter(|row| !lapsed(row.last_damage_ms, now_ms))
        .map(|row| row.shares.clone())
        .unwrap_or_default();
    match shares
        .iter_mut()
        .find(|share| share.attacker_guid == attacker_guid)
    {
        Some(share) => share.damage = share.damage.saturating_add(damage),
        None => shares.push(DamageShare {
            attacker_guid,
            damage,
        }),
    }
    let row = HonorDamage {
        character_guid: victim.guid,
        last_damage_ms: now_ms,
        shares,
    };
    if known.is_some() {
        history.character_guid().update(row);
    } else {
        history.insert(row);
    }
}

fn lapsed(last_damage_ms: u64, now_ms: u64) -> bool {
    now_ms.saturating_sub(last_damage_ms) > DAMAGE_MEMORY_MS
}

fn team(character: &WorldEntity) -> u32 {
    faction::team_for_race(character.race())
}

/// vmangos `Player::GetGroup`: the Battleground Raid inside a battleground, else the Group.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum KillParty {
    Group(u64),
    BattlegroundRaid { instance_id: u64, side: u8 },
}

impl KillParty {
    fn of(ctx: &ReducerContext, character_guid: u64) -> Option<Self> {
        if let Some((instance_id, side)) = crate::battleground::raid_of(ctx, character_guid) {
            return Some(Self::BattlegroundRaid { instance_id, side });
        }
        crate::group::group_of(ctx, character_guid).map(|member| Self::Group(member.group_id))
    }

    fn members(self, ctx: &ReducerContext) -> Vec<u64> {
        match self {
            Self::Group(group_id) => crate::group::members_of(ctx, group_id)
                .into_iter()
                .map(|member| member.character_guid)
                .collect(),
            Self::BattlegroundRaid { instance_id, side } => {
                crate::battleground::raid_members(ctx, instance_id, side)
            }
        }
    }
}

/// vmangos `Player::RewardHonorOnDeath`; docs/schema.md "Honor" gives who shares the kill.
pub(crate) fn character_died(ctx: &ReducerContext, victim: &WorldEntity) {
    if has_no_pvp_credit(ctx, victim.guid) {
        return;
    }
    let history = ctx.db.game_honor_damage();
    let Some(damage) = history.character_guid().find(victim.guid) else {
        return;
    };
    history.character_guid().delete(victim.guid);
    let total: u64 = damage
        .shares
        .iter()
        .map(|share| u64::from(share.damage))
        .sum();
    if total == 0 || lapsed(damage.last_damage_ms, crate::time::now_ms(ctx)) {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let reach = crate::loot::LootRewardReach::of_corpse(ctx, victim);
    let shares_kill = |character: &WorldEntity| {
        character.is_player()
            && !character.dead
            && team(character) != team(victim)
            && reach.includes(ctx, character)
    };
    let mut by_party: BTreeMap<KillParty, u64> = BTreeMap::new();
    let mut alone: BTreeMap<u64, (WorldEntity, u32)> = BTreeMap::new();
    for share in damage.shares.iter().filter(|s| s.attacker_guid != 0) {
        let Some(attacker) = entities.guid().find(share.attacker_guid).filter(|a| {
            a.is_player() && a.map_id == victim.map_id && a.instance_id == victim.instance_id
        }) else {
            continue;
        };
        if let Some(party) = KillParty::of(ctx, attacker.guid) {
            *by_party.entry(party).or_default() += u64::from(share.damage);
        } else if shares_kill(&attacker) {
            alone.insert(attacker.guid, (attacker, share.damage));
        }
    }
    let victim_rank = current_rank(ctx, victim.guid);
    let kill_points = |killer: &WorldEntity| {
        (!crate::xp::is_grey_kill(killer.level, victim.level)).then(|| {
            gain::honorable_kill_points(
                killer.level,
                victim.level,
                rank::visual_rank(victim_rank),
                read(ctx, killer.guid).kills_today_of(victim.guid),
            )
        })
    };
    let reward = |killer_guid: u64, honor: u32| {
        if honor > 0 {
            let killed = Victim::Character {
                guid: victim.guid,
                rank: victim_rank,
            };
            award_honorable_kill(ctx, killer_guid, killed, honor);
        }
    };
    for (party, dealt) in by_party {
        let members: Vec<WorldEntity> = party
            .members(ctx)
            .into_iter()
            .filter_map(|member_guid| {
                let member = entities.guid().find(member_guid)?;
                shares_kill(&member).then_some(member)
            })
            .collect();
        let count = members.len() as u32;
        for member in &members {
            if let Some(points) = kill_points(member) {
                reward(member.guid, gain::group_share(points, dealt, total, count));
            }
        }
    }
    for (attacker, dealt) in alone.into_values() {
        if let Some(points) = kill_points(&attacker) {
            reward(attacker.guid, gain::lone_share(points, dealt, total));
        }
    }
}

/// vmangos `Player::IsHonorOrXPTarget`: a civilian worth neither honor nor experience.
fn is_dishonorable(
    killer_level: u32,
    civilian_level: u32,
    traits: u32,
    xp_multiplier: f32,
) -> bool {
    crate::xp::is_grey_kill(killer_level, civilian_level)
        || xp_multiplier == 0.0
        || traits & creature_traits::ZERO_XP_MULTIPLIER != 0
}

/// vmangos `Player::RewardHonor`: the Dishonorable Kill of a civilian and the 488 of a racial leader.
pub(crate) fn creature_killed(
    ctx: &ReducerContext,
    creature: &WorldEntity,
    template: Option<&CreatureTemplate>,
    recipients: &[u64],
) {
    let Some(template) = template.filter(|template| template.civilian || template.racial_leader)
    else {
        return;
    };
    for &killer_guid in recipients {
        let Some(killer) = ctx.db.game_world_entity().guid().find(killer_guid) else {
            continue;
        };
        if template.civilian
            && (creature.no_kill_reward
                || is_dishonorable(
                    killer.level,
                    creature.level,
                    template.traits | creature.traits,
                    template.xp_multiplier,
                ))
        {
            award_dishonorable_kill(ctx, &killer, creature.guid, template.racial_leader);
        } else if template.racial_leader {
            let victim = Victim::RacialLeader {
                guid: creature.guid,
            };
            award_honorable_kill(ctx, killer_guid, victim, gain::RACIAL_LEADER_HONOR);
        }
    }
}

#[derive(Clone, Copy)]
enum Victim {
    Character { guid: u64, rank: u8 },
    RacialLeader { guid: u64 },
}

/// vmangos `HonorMgr::Add`: counts the kill, sends SMSG_PVP_CREDIT and shows the fields.
fn award_honorable_kill(ctx: &ReducerContext, killer_guid: u64, victim: Victim, honor: u32) {
    let mut row = read(ctx, killer_guid);
    row.add_honorable_kill(honor);
    let (victim_guid, credit_rank) = match victim {
        Victim::Character { guid, rank } => {
            row.count_kill_of(guid);
            // vmangos names an unranked victim with the first rank, never a bare "HK:".
            (guid, if rank == 0 { rank::FIRST_RANK } else { rank })
        }
        Victim::RacialLeader { guid } => (guid, RACIAL_LEADER_CREDIT_RANK),
    };
    let honor = i32::try_from(honor).unwrap_or(i32::MAX);
    crate::native::pvp::credit(ctx, killer_guid, honor, victim_guid, credit_rank);
    commit(ctx, row);
}

/// vmangos `HonorMgr::Add` with `BONUS` or `QUEST`. Both award credit without a victim or kill.
pub(crate) fn award_bonus(ctx: &ReducerContext, character_guid: u64, honor: u32) -> bool {
    if honor == 0 {
        return false;
    }
    let mut row = read(ctx, character_guid);
    row.add_bonus(honor);
    let credit = i32::try_from(honor).unwrap_or(i32::MAX);
    crate::native::pvp::credit(ctx, character_guid, credit, 0, 0);
    commit(ctx, row);
    true
}

fn award_dishonorable_kill(
    ctx: &ReducerContext,
    killer: &WorldEntity,
    creature_guid: u64,
    racial_leader: bool,
) {
    let cost = gain::dishonorable_kill_points(killer.level);
    let mut row = read(ctx, killer.guid);
    row.add_dishonorable_kill(cost);
    let credit_rank = if racial_leader {
        RACIAL_LEADER_CREDIT_RANK
    } else {
        0
    };
    crate::native::pvp::credit(ctx, killer.guid, -(cost as i32), creature_guid, credit_rank);
    commit(ctx, row);
}

/// Arms the roll unless it is armed; returns the rows it inserted.
pub(crate) fn arm_roll(ctx: &ReducerContext) -> u64 {
    let schedule = ctx.db.game_honor_roll_schedule();
    if schedule.count() > 0 {
        return 0;
    }
    schedule.insert(HonorRollSchedule {
        scheduled_id: 0,
        scheduled_at: roll_interval(ctx),
        rolled_day: 0,
    });
    1
}

fn roll_interval(ctx: &ReducerContext) -> ScheduleAt {
    crate::time::schedule_interval(ctx, TimeDuration::from_micros(ROLL_INTERVAL_MICROS))
}

/// Rolls the day once the configured day has changed; docs/schema.md "Honor" gives the pass.
#[spacetimedb::reducer]
pub fn roll_honor(ctx: &ReducerContext, due: HonorRollSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let schedule = ctx.db.game_honor_roll_schedule();
    let config = HonorConfig::load(ctx);
    let day = config.day(crate::time::now_secs(ctx));
    let Some(armed) = schedule
        .scheduled_id()
        .find(due.scheduled_id)
        .filter(|armed| armed.rolled_day != day)
    else {
        return;
    };
    let start_day = config.week_start(day);
    if crate::peer::role(ctx).is_none() {
        close_weeks(ctx, ended(ctx, start_day, false), day, &config);
    } else if config.week_start(armed.rolled_day) < start_day {
        crate::native::realm_honor::request(ctx, day, config, false);
    }
    refresh(ctx, day);
    // The last write: docs/danger-zones.md "Taxi route clock migration" says why a trap needs it.
    schedule.scheduled_id().update(HonorRollSchedule {
        scheduled_at: roll_interval(ctx),
        rolled_day: day,
        ..armed
    });
}

fn refresh(ctx: &ReducerContext, day: u32) {
    let honors = ctx.db.game_character_honor();
    for character_guid in crate::native::world_session_characters(ctx) {
        if let Some(row) = honors.character_guid().find(character_guid) {
            let row = row.on(day);
            crate::native::pvp::honor_changed(ctx, character_guid, || row.view());
        }
    }
}

fn missed(week: u32, start: u32) -> u32 {
    (start.saturating_sub(week) / 7).saturating_sub(1)
}

#[derive(SpacetimeType, Clone, Copy)]
pub(crate) struct Score {
    contender: standing::Contender,
    race: u8,
    previous_place: u32,
    missed: u32,
}

#[derive(SpacetimeType, Clone, Copy)]
pub(crate) struct Award {
    guid: u64,
    previous_points: f32,
    outcome: standing::Outcome,
    missed: u32,
    decay: f32,
}

pub(crate) type Winners = BTreeMap<u8, (u32, u64)>;

pub(crate) fn rank_week(scores: &[Score], config: &HonorConfig) -> (BTreeMap<u64, Award>, Winners) {
    let mut contenders = scores
        .iter()
        .map(|score| score.contender)
        .collect::<Vec<_>>();
    // LoadWeeklyScores reads in GUID order. A transfer or page arrival order
    // must not change which of two equal scores is listed first.
    contenders.sort_by_key(|contender| contender.character_guid);
    let outcomes = standing::settle(&contenders, config);
    let mut winners = Winners::new();
    let mut awards = BTreeMap::new();
    for score in scores {
        let guid = score.contender.character_guid;
        let outcome = outcomes[&guid];
        // SetCityRanks reads the standing before the last FlushRankPoints.
        let place = match score.missed {
            0 => score.previous_place,
            1 => outcome.standing,
            _ => 0,
        };
        if config.city_protector && place > 0 {
            let candidate = (place, guid);
            let best = winners.entry(score.race).or_insert(candidate);
            *best = (*best).min(candidate);
        }
        awards.insert(
            guid,
            Award {
                guid,
                previous_points: score.contender.rank_points,
                outcome,
                missed: score.missed,
                decay: config.decay,
            },
        );
    }
    (awards, winners)
}

impl Score {
    pub(crate) fn guid(&self) -> u64 {
        self.contender.character_guid
    }

    fn of(ctx: &ReducerContext, row: &CharacterHonor, start: u32) -> Option<Self> {
        let character = crate::helpers::character_by_guid(ctx, row.character_guid)?;
        Some(Self {
            race: character.race,
            previous_place: row.standing,
            missed: missed(row.week_start_day, start),
            contender: standing::Contender {
                character_guid: row.character_guid,
                team: faction::team_for_race(character.race),
                level: u32::from(character.level),
                honorable_kills: row.week_honorable_kills,
                honor: row.week_honor,
                rank_points: row.rank_points,
            },
        })
    }
}

fn ended(ctx: &ReducerContext, start: u32, force: bool) -> Vec<CharacterHonor> {
    let honors = ctx.db.game_character_honor();
    if force {
        honors.iter().collect()
    } else {
        honors.by_week().filter(..start).collect()
    }
}

pub(crate) fn transferring(ctx: &ReducerContext, start: u32, force: bool) -> bool {
    ended(ctx, start, force)
        .iter()
        .any(|row| crate::transfer::is_in_transit(ctx, row.character_guid))
}

pub(crate) fn snapshot(ctx: &ReducerContext, start: u32, day: u32, force: bool) -> Vec<Score> {
    let mut scores = Vec::new();
    for row in ended(ctx, start, force) {
        if let Some(score) = Score::of(ctx, &row, start) {
            scores.push(score);
            let mut row = row.on(day);
            row.open_week(start);
            save(ctx, &mut row);
        }
    }
    scores
}

pub(crate) fn pay(ctx: &ReducerContext, start: u32, awards: Vec<Award>) {
    for award in awards {
        if let Some(mut row) = ctx
            .db
            .game_character_honor()
            .character_guid()
            .find(award.guid)
            .filter(|row| row.week_start_day == start)
        {
            row.award(award);
            commit(ctx, row);
        }
    }
}

fn close_weeks(ctx: &ReducerContext, rows: Vec<CharacterHonor>, day: u32, config: &HonorConfig) {
    if rows.is_empty() {
        return;
    }
    let start = config.week_start(day);
    let scores = rows
        .iter()
        .filter_map(|row| Score::of(ctx, row, start))
        .collect::<Vec<_>>();
    let (awards, winners) = rank_week(&scores, config);
    for row in rows {
        if let Some(award) = awards.get(&row.character_guid) {
            let mut row = row.on(day);
            row.open_week(start);
            row.award(*award);
            save(ctx, &mut row);
        }
    }
    if config.city_protector {
        assign_city_titles(ctx, winners);
    }
}

/// Sets what a test needs of a Character's honor: its rank points and the open week.
#[cfg(feature = "debug_reducers")]
pub(crate) fn debug_set(
    ctx: &ReducerContext,
    character_guid: u64,
    rank_points: f32,
    week_honorable_kills: u32,
    week_honor: u32,
) {
    let mut row = read(ctx, character_guid);
    row.rank_points = rank_points.max(0.0);
    row.week_honorable_kills = week_honorable_kills;
    row.week_honor = week_honor;
    commit(ctx, row);
}

/// Ages every Character's honor by one day, as the first read after midnight does.
#[cfg(feature = "debug_reducers")]
pub(crate) fn debug_roll_day(ctx: &ReducerContext) {
    let config = HonorConfig::load(ctx);
    let day = config.day(crate::time::now_secs(ctx));
    let rows: Vec<CharacterHonor> = ctx.db.game_character_honor().iter().collect();
    for row in rows {
        let mut row = row.on(day);
        row.day = day.saturating_sub(1);
        commit(ctx, row.on(day));
    }
}

/// Runs the weekly pass now over every Character, whenever its week began.
#[cfg(feature = "debug_reducers")]
pub(crate) fn debug_roll_week(ctx: &ReducerContext) {
    let config = HonorConfig::load(ctx);
    let day = config.day(crate::time::now_secs(ctx));
    if crate::peer::role(ctx).is_some() {
        crate::native::realm_honor::request(ctx, day, config, true);
    } else {
        close_weeks(ctx, ended(ctx, 0, true), day, &config);
        refresh(ctx, day);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-11-25, a Wednesday.
    const WEDNESDAY: u32 = 20_782;

    fn row() -> CharacterHonor {
        CharacterHonor::new(7, WEDNESDAY, &HonorConfig::default())
    }

    #[test]
    fn a_civilian_is_dishonorable_when_grey_or_worth_no_experience() {
        assert!(is_dishonorable(60, 47, 0, 1.0));
        assert!(!is_dishonorable(60, 48, 0, 1.0));
        assert!(is_dishonorable(60, 60, 0, 0.0));
        assert!(is_dishonorable(
            60,
            60,
            creature_traits::ZERO_XP_MULTIPLIER,
            1.0
        ));
        assert!(!is_dishonorable(60, 60, creature_traits::NO_KILL_XP, 1.0));
    }

    #[test]
    fn a_script_can_deny_kill_rewards_for_one_civilian_life() {
        let mut civilian = WorldEntity::blank(7, 0, 0, [0.0; 4]);
        civilian.level = 60;
        civilian.no_kill_reward = true;
        assert!(
            civilian.no_kill_reward || is_dishonorable(60, civilian.level, civilian.traits, 1.0)
        );
        assert_eq!(civilian.traits & creature_traits::ON_UNIT, 0);
        assert!(!is_dishonorable(60, civilian.level, 0, 1.0));
    }

    #[test]
    fn migration_restores_honor_without_counting_last_weeks_final_day_twice() {
        use crate::character_migration::{MigratedHonor, MigratedHonorDay};
        let mut row = row();
        let source = MigratedHonor {
            rank_points: 4200.5,
            highest_rank: 9,
            standing: 14,
            stored_honorable_kills: 50,
            stored_dishonorable_kills: 3,
            last_week_honor: 821,
            last_week_honorable_kills: 10,
            days: vec![
                MigratedHonorDay {
                    day: WEDNESDAY - 1,
                    honorable_kills: 2,
                    dishonorable_kills: 1,
                    honor: 81.5,
                },
                MigratedHonorDay {
                    day: WEDNESDAY,
                    honorable_kills: 4,
                    dishonorable_kills: 1,
                    honor: 141.5,
                },
            ],
        };
        restore_honor(&mut row, &source).unwrap();
        assert_eq!(
            (row.rank_points, row.highest_rank, row.standing),
            (4200.5, 9, 14)
        );
        assert_eq!(
            (row.last_week_honor, row.last_week_honorable_kills),
            (821, 10)
        );
        assert_eq!(
            (row.yesterday_honor, row.yesterday_honorable_kills),
            (81, 2)
        );
        assert_eq!((row.week_honor, row.week_honorable_kills), (141, 4));
        assert_eq!(
            (
                row.view().lifetime_honorable_kills,
                row.view().lifetime_dishonorable_kills
            ),
            (54, 4)
        );
    }

    #[test]
    fn migrated_victim_decay_only_counts_today_and_survives_a_plan_retry() {
        let mut row = row();
        let kills = vec![(WEDNESDAY - 1, 3, 9), (WEDNESDAY, 4, 2)];
        assert!(merge_victims(&mut row, kills.clone()));
        assert_eq!(row.kills_today_of(3), 0);
        assert_eq!(row.kills_today_of(4), 2);
        row.count_kill_of(4);
        assert!(!merge_victims(&mut row, kills));
        assert_eq!(row.kills_today_of(4), 3);
    }

    #[test]
    fn the_honor_week_begins_on_wednesday() {
        let config = HonorConfig::default();
        assert_eq!(config.week_start(WEDNESDAY), WEDNESDAY);
        assert_eq!(config.week_start(WEDNESDAY - 1), WEDNESDAY - 7);
        assert_eq!(config.week_start(WEDNESDAY + 6), WEDNESDAY);
        assert_eq!(config.week_start(WEDNESDAY + 7), WEDNESDAY + 7);
        assert_eq!(config.week_start(0), 0);
    }

    #[test]
    fn the_configured_honor_week_starts_at_local_midnight() {
        let sunday = WEDNESDAY + 4;
        let utc = u64::from(sunday) * DAY_SECS;
        for (timezone_hours, midnight) in [(2, utc - 7200), (-5, utc + 18000)] {
            let config = HonorConfig {
                maintenance_day: 0,
                timezone_hours,
                ..HonorConfig::default()
            };
            assert_eq!(config.week_start(config.day(midnight - 1)), sunday - 7);
            assert_eq!(config.week_start(config.day(midnight)), sunday);
        }
    }

    #[test]
    fn honor_settings_reject_invalid_weekdays_and_decay() {
        assert!(HonorConfig {
            maintenance_day: 7,
            ..HonorConfig::default()
        }
        .validate()
        .is_err());
        for decay in [-0.1, 1.1, f32::NAN] {
            assert!(HonorConfig {
                decay,
                ..HonorConfig::default()
            }
            .validate()
            .is_err());
        }
    }

    #[test]
    fn todays_kills_become_yesterdays_on_the_next_day_and_lapse_after_it() {
        let mut today = row();
        today.add_honorable_kill(100);
        today.add_honorable_kill(50);
        today.add_dishonorable_kill(0.0);
        today.count_kill_of(9);

        let next = today.clone().on(WEDNESDAY + 1);
        assert_eq!(
            (next.yesterday_honorable_kills, next.yesterday_honor),
            (2, 150)
        );
        assert_eq!(
            (next.today_honorable_kills, next.today_dishonorable_kills),
            (0, 0)
        );
        assert_eq!(next.kills_today_of(9), 0);
        assert_eq!((next.week_honorable_kills, next.week_honor), (2, 150));

        let later = today.clone().on(WEDNESDAY + 2);
        assert_eq!(
            (later.yesterday_honorable_kills, later.yesterday_honor),
            (0, 0)
        );
        assert_eq!(today.clone().on(WEDNESDAY), today);
    }

    #[test]
    fn bonus_honor_adds_to_today_and_the_week_and_counts_no_kill() {
        let mut row = row();
        row.add_honorable_kill(22);
        row.add_bonus(198);
        assert_eq!((row.today_honor, row.week_honor), (220, 220));
        assert_eq!(
            (row.today_honorable_kills, row.week_honorable_kills),
            (1, 1)
        );
        let next = row.on(WEDNESDAY + 1);
        assert_eq!(
            (next.yesterday_honor, next.yesterday_honorable_kills),
            (220, 1)
        );
    }

    #[test]
    fn each_kill_of_a_victim_counts_toward_its_daily_decay() {
        let mut row = row();
        assert_eq!(row.kills_today_of(9), 0);
        row.count_kill_of(9);
        row.count_kill_of(9);
        row.count_kill_of(4);
        assert_eq!((row.kills_today_of(9), row.kills_today_of(4)), (2, 1));
    }

    #[test]
    fn a_dishonorable_kill_costs_rank_points_at_once_and_stops_at_zero() {
        let mut row = row();
        row.rank_points = 2010.0;
        row.add_dishonorable_kill(11.5);
        assert_eq!((row.rank_points, row.rank()), (1998.5, 5));
        row.rank_points = 5.0;
        row.add_dishonorable_kill(11.5);
        assert_eq!((row.rank_points, row.rank()), (0.0, 0));
        assert_eq!(row.week_dishonorable_kills, 2);
    }

    #[test]
    fn closing_a_week_moves_it_to_last_week_and_into_the_lifetime_counts() {
        let mut row = row();
        row.stored_honorable_kills = 100;
        row.stored_dishonorable_kills = 1;
        row.week_honorable_kills = 20;
        row.week_dishonorable_kills = 2;
        row.week_honor = 3000;
        let outcome = standing::Outcome {
            standing: 4,
            rank_points: 5200.0,
        };
        row.close_week(outcome, WEDNESDAY + 7, 0.2);
        assert_eq!((row.rank_points, row.standing), (5200.0, 4));
        assert_eq!(row.highest_rank, 7);
        assert_eq!(
            (row.last_week_honorable_kills, row.last_week_honor),
            (20, 3000)
        );
        assert_eq!(
            (row.stored_honorable_kills, row.stored_dishonorable_kills),
            (120, 3)
        );
        assert_eq!((row.week_honorable_kills, row.week_honor), (0, 0));
        assert_eq!(row.week_start_day, WEDNESDAY + 7);
        let view = row.view();
        assert_eq!(
            (
                view.lifetime_honorable_kills,
                view.lifetime_dishonorable_kills
            ),
            (120, 3)
        );
    }

    #[test]
    fn a_row_that_missed_weeks_decays_once_for_each_and_shows_an_empty_last_week() {
        let mut row = row();
        row.week_honorable_kills = 20;
        row.week_honor = 3000;
        let outcome = standing::Outcome {
            standing: 1,
            rank_points: 10_000.0,
        };
        // Three weeks ended: the kills count for the first, the next two only decay.
        row.close_week(outcome, WEDNESDAY + 21, 0.2);
        // 10000 - 2000 / 2 = 9000, then 9000 - 1800 / 2 = 8100.
        assert_eq!((row.rank_points, row.standing), (8100.0, 0));
        assert_eq!(row.highest_rank, 8);
        assert_eq!((row.last_week_honorable_kills, row.last_week_honor), (0, 0));
        assert_eq!(row.stored_honorable_kills, 20);
    }

    #[test]
    fn a_realm_pool_combines_worlds_before_ranking_and_selecting_city_protectors() {
        let score = |guid, race, kills, honor, points, place| Score {
            contender: standing::Contender {
                character_guid: guid,
                team: faction::team_for_race(race),
                level: 60,
                honorable_kills: kills,
                honor,
                rank_points: points,
            },
            race,
            previous_place: place,
            missed: 0,
        };
        let east = [score(1, 1, 20, 400, 0.0, 2), score(3, 2, 15, 500, 0.0, 1)];
        let west = [
            score(2, 1, 20, 1000, 0.0, 4),
            score(4, 1, 14, 2000, 10000.0, 0),
        ];
        let config = HonorConfig {
            city_protector: true,
            ..HonorConfig::default()
        };
        let (awards, titles) = rank_week(&[west, east].concat(), &config);
        for (guid, place, points) in [
            (1, 2, 640.0),
            (2, 1, 5000.0),
            (3, 1, 3000.0),
            (4, 0, 9000.0),
        ] {
            let outcome = awards[&guid].outcome;
            assert_eq!((outcome.standing, outcome.rank_points), (place, points));
        }
        assert_eq!(titles[&1], (2, 1));
        assert_eq!(titles[&2], (1, 3));
    }

    #[test]
    fn a_realm_award_preserves_kills_and_rank_losses_after_the_snapshot() {
        let mut row = row();
        row.rank_points = 10000.0;
        row.week_honorable_kills = 20;
        row.week_honor = 3000;
        row.open_week(WEDNESDAY + 7);
        row.add_honorable_kill(100);
        row.add_dishonorable_kill(30.0);
        row.award(Award {
            guid: row.character_guid,
            previous_points: 10000.0,
            missed: 0,
            decay: 0.2,
            outcome: standing::Outcome {
                standing: 1,
                rank_points: 11000.0,
            },
        });
        assert_eq!((row.rank_points, row.standing), (10970.0, 1));
        assert_eq!((row.week_honorable_kills, row.week_honor), (1, 100));
        assert_eq!(
            (row.last_week_honorable_kills, row.last_week_honor),
            (20, 3000)
        );
        assert_eq!(
            (row.stored_honorable_kills, row.week_dishonorable_kills),
            (20, 1)
        );
    }

    #[test]
    fn the_rank_byte_rides_in_byte_3_of_player_bytes_3() {
        assert_eq!(with_rank(0x0000_3201, 7), 0x0700_3201);
        assert_eq!(with_rank(0x0700_3201, 0), 0x0000_3201);
    }

    #[test]
    fn damage_lapses_after_sixty_seconds_without_more() {
        assert!(!lapsed(1_000, 61_000));
        assert!(lapsed(1_000, 61_001));
    }
}
