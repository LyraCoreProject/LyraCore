//! Battleground tables. Before changing one, read docs/schema.md#battlegrounds.

use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table};

/// One battleground type as vmangos `battleground_template` gives it for patch 1.12.
#[table(accessor = game_battleground_template)]
#[derive(Clone)]
pub struct BattlegroundTemplate {
    /// vmangos `BattleGroundTypeId`.
    #[primary_key]
    pub kind: u8,
    pub map_id: u32,
    pub min_players_per_team: u32,
    pub max_players_per_team: u32,
    pub min_level: u8,
    pub max_level: u8,
    pub alliance_win_spell: u32,
    pub alliance_lose_spell: u32,
    pub horde_win_spell: u32,
    pub horde_lose_spell: u32,
    /// `game_graveyard` ids of the two start positions.
    pub alliance_start_loc: u32,
    pub horde_start_loc: u32,
    pub alliance_start_o: f32,
    pub horde_start_o: f32,
    #[default(0u32)]
    pub player_loot_id: u32,
}

/// Expanded player corpse reference drops, keyed by BattlegroundTemplate::player_loot_id.
#[table(accessor = game_battleground_loot, index(accessor = by_loot, btree(columns = [loot_id])))]
pub struct BattlegroundLoot {
    #[primary_key]
    pub id: u64,
    pub loot_id: u32,
    pub item_entry: u32,
    pub chance_bp: u32,
    pub count: u32,
    pub group_id: u32,
    pub quest_only: bool,
    pub min_count: u32,
    pub condition_id: u32,
    pub equal_chance: bool,
}

#[table(accessor = game_battlemaster)]
pub struct Battlemaster {
    #[primary_key]
    pub creature_entry: u32,
    pub kind: u8,
}

/// An authored spawn of a battleground map that a Battleground Event shows and hides.
#[table(accessor = game_battleground_spawn, index(accessor = by_map, btree(columns = [map_id])))]
pub struct BattlegroundSpawn {
    #[primary_key]
    pub id: u32,
    pub map_id: u32,
    /// The authored creature or GameObject spawn.
    pub spawn: u64,
    pub is_gameobject: bool,
    pub event: u8,
    pub variant: u8,
}

/// An AreaTrigger outside a battleground that offers its queue, as `areatrigger_bg_entrance`.
#[table(accessor = game_battleground_entrance)]
pub struct BattlegroundEntrance {
    #[primary_key]
    pub trigger_id: u32,
    pub kind: u8,
    /// Faction id of the side that may use it: 469 or 67.
    pub team: u32,
    pub exit_map: u32,
    pub exit_x: f32,
    pub exit_y: f32,
    pub exit_z: f32,
    pub exit_o: f32,
}

/// The last entry point offered to this Character, independent of its queue slots.
#[table(accessor = game_battleground_entry_point)]
pub struct BattlegroundEntryPoint {
    #[primary_key]
    pub character_guid: u64,
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
}

crate::character_owned!(delete, fn sweep_delete_game_battleground_entry_point(ctx, character_guid) {
    ctx.db.game_battleground_entry_point().character_guid().delete(character_guid);
});
// Only the Shard that offers the queue uses its entry points.
crate::character_owned!(not_transported, fn sweep_transfer_game_battleground_entry_point());

/// A battleground broadcast or Alterac Valley server string.
#[table(accessor = game_battleground_text)]
pub struct BattlegroundText {
    #[primary_key]
    pub id: u32,
    pub text: String,
}

/// Shard-wide Operator settings. An absent row uses the reference server defaults.
#[table(accessor = game_battleground_queue_settings)]
pub struct BattlegroundQueueSettings {
    #[primary_key]
    pub id: u8,
    pub randomize: bool,
    pub testing: bool,
    #[default(false)]
    pub balanced_invitations: bool,
}

impl Default for BattlegroundQueueSettings {
    fn default() -> Self {
        Self {
            id: 0,
            randomize: false,
            testing: false,
            balanced_invitations: true,
        }
    }
}

pub(super) fn queue_settings(ctx: &ReducerContext) -> BattlegroundQueueSettings {
    ctx.db
        .game_battleground_queue_settings()
        .id()
        .find(0)
        .unwrap_or_default()
}

pub(super) fn configure_queue(
    ctx: &ReducerContext,
    change: impl FnOnce(&mut BattlegroundQueueSettings),
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let table = ctx.db.game_battleground_queue_settings();
    let current = table.id().find(0);
    let exists = current.is_some();
    let mut settings = current.unwrap_or_default();
    change(&mut settings);
    if exists {
        table.id().update(settings);
    } else {
        table.insert(settings);
    }
    Ok(())
}

/// One Battleground Queue entry. Its id preserves join order when randomization is off.
#[table(
    accessor = game_battleground_queue_group,
    index(accessor = by_queue, btree(columns = [kind, bracket])),
    index(accessor = by_invitation, btree(columns = [invited_instance]))
)]
#[derive(Clone)]
pub struct BattlegroundQueueGroup {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub kind: u8,
    pub bracket: u8,
    pub side: u8,
    pub joined_micros: i64,
    /// The client instance number asked for; 0 takes the first available.
    pub wanted_instance: u32,
    /// The battleground Instance this entry is invited to; 0 while it waits.
    pub invited_instance: u64,
    pub invite_expires_micros: i64,
    #[default(false)]
    pub premade: bool,
    /// After the dedicated wait expires, append to the normal queue without resetting wait time.
    #[default(0i64)]
    pub normal_since_micros: i64,
}

/// A Character's place in one Battleground Queue, with where it returns to afterwards.
#[table(
    accessor = game_battleground_queue_player,
    index(accessor = by_character, btree(columns = [character_guid])),
    index(accessor = by_group, btree(columns = [group_id])),
    index(accessor = by_offline_since, btree(columns = [offline_since_micros]))
)]
#[derive(Clone)]
pub struct BattlegroundQueuePlayer {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub character_guid: u64,
    pub group_id: u64,
    pub kind: u8,
    pub queue_slot: u8,
    pub return_map: u32,
    pub return_x: f32,
    pub return_y: f32,
    pub return_z: f32,
    pub return_o: f32,
    /// When its World Session ended; 0 while it holds one.
    pub offline_since_micros: i64,
    pub reminded: bool,
    /// Only the accepting World Session can consume this invitation at Transfer import.
    #[default(None::<spacetimedb::Identity>)]
    pub admitted_from: Option<spacetimedb::Identity>,
    #[default(0u128)]
    pub admitted_connection: u128,
    #[default(0i64)]
    pub admitted_until_micros: i64,
}

crate::character_owned!(delete, fn sweep_delete_game_battleground_queue_player(ctx, character_guid) {
    super::queue::forget_character(ctx, character_guid);
});
// Queue places stay on the match host across Transfers.
crate::character_owned!(not_transported, fn sweep_transfer_game_battleground_queue_player());

/// The last waits of one side of one queue, for the average the client shows.
#[table(accessor = game_battleground_wait)]
pub struct BattlegroundWait {
    #[primary_key]
    pub key: u32,
    pub samples: Vec<u32>,
    pub next: u8,
}

/// A battleground in play, keyed by the Instance it runs in.
#[table(
    accessor = game_battleground,
    index(accessor = by_kind, btree(columns = [kind]))
)]
#[derive(Clone)]
pub struct Battleground {
    #[primary_key]
    pub instance_id: u64,
    pub kind: u8,
    pub map_id: u32,
    pub bracket: u8,
    /// The number the client lists it under, unique per type and bracket.
    pub client_instance: u32,
    /// `lyracore_shared::battleground::status`: `WAIT_JOIN`, `IN_PROGRESS` or `WAIT_LEAVE`.
    pub status: u8,
    pub created_micros: i64,
    /// When the first Character arrived and the preparation began; 0 until then.
    pub prepared_micros: i64,
    /// When the gates opened; 0 until then.
    pub started_micros: i64,
    pub ended_micros: i64,
    /// MSG_PVP_LOG_DATA winner byte.
    pub winner: u8,
    /// Bits of `battle::progress`.
    pub progress: u8,
    /// When a side fell below the minimum; 0 while both hold it.
    pub short_handed_micros: i64,
    pub next_resurrection_micros: i64,
    pub alliance_score: u32,
    pub horde_score: u32,
    /// Reset fixes objective rewards for the match. End rewards check the holiday again.
    #[default(false)]
    pub holiday_at_creation: bool,
    /// Remaining time at the last update, for warnings across delayed ticks.
    #[default(0)]
    pub short_handed_left_ms: u32,
    #[default(0u32)]
    pub alliance_tamed_mounts: u32,
    #[default(0u32)]
    pub horde_tamed_mounts: u32,
}

/// A Character that an invitation admitted to a battleground, with its scoreboard row.
#[table(
    accessor = game_battleground_player,
    index(accessor = by_raid, btree(columns = [raid_id])),
    index(accessor = by_instance, btree(columns = [instance_id]))
)]
#[derive(Clone)]
pub struct BattlegroundPlayer {
    #[primary_key]
    pub character_guid: u64,
    pub instance_id: u64,
    pub side: u8,
    /// Raid slot in its side's Battleground Raid, as `lyracore_shared::group::RaidSlot`.
    pub raid_slot: u8,
    pub queue_slot: u8,
    /// False from the invitation's acceptance until the Character stands in the battleground.
    pub entered: bool,
    /// Arrival order breaks ties when the raid needs a new leader.
    pub entered_micros: i64,
    pub awaits_resurrection: bool,
    pub killing_blows: u32,
    pub honorable_kills: u32,
    pub deaths: u32,
    pub bonus_honor: u32,
    /// The battleground's own scoreboard columns: flag captures and returns in Warsong Gulch,
    /// bases assaulted and defended in Arathi Basin, graveyards assaulted and defended in AV.
    pub objective_1: u32,
    pub objective_2: u32,
    pub return_map: u32,
    pub return_x: f32,
    pub return_y: f32,
    pub return_z: f32,
    pub return_o: f32,
    /// The Current Pet remembered for Spirit Heal at the owner's death.
    #[default(0u64)]
    pub spirit_heal_pet_id: u64,
    #[default(0u32)]
    pub towers_assaulted: u32,
    #[default(0u32)]
    pub towers_defended: u32,
    /// The appointment survives changes to the player's original party.
    #[default(false)]
    pub raid_leader: bool,
    #[default(0u32)]
    pub spirit_heal_entry: u32,
    #[default(0u32)]
    pub spirit_heal_spell: u32,
    /// The temporary Group of the side while entered. Zero during the port.
    #[default(0u64)]
    pub raid_id: u64,
}

crate::character_owned!(delete, fn sweep_delete_game_battleground_player(ctx, character_guid) {
    super::battle::forget_character(ctx, character_guid);
});
// A battleground runs on one Shard; a Character that leaves the Shard leaves the battleground.
crate::character_owned!(not_transported, fn sweep_transfer_game_battleground_player());

/// A living summoned pet removed for a world port. Hunter pets have their own save.
#[table(accessor = game_battleground_port_pet)]
pub struct PortPet {
    #[primary_key]
    pub character_guid: u64,
    pub entry: u32,
    pub creating_spell: u32,
    pub health: u32,
    pub power: u32,
}

crate::character_owned!(delete, fn sweep_delete_game_battleground_port_pet(ctx, character_guid) {
    ctx.db.game_battleground_port_pet().character_guid().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_battleground_port_pet(ctx, character_guid, io) {
    table = game_battleground_port_pet,
    primary_key = character_guid,
});

/// One scoreboard row as it stood when the battleground ended, which MSG_PVP_LOG_DATA shows until
/// the battleground goes.
#[table(
    accessor = game_battleground_score,
    index(accessor = by_instance, btree(columns = [instance_id])),
    index(accessor = by_character, btree(columns = [character_guid]))
)]
#[derive(Clone)]
pub struct BattlegroundScore {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub instance_id: u64,
    pub character_guid: u64,
    pub rank: u8,
    pub killing_blows: u32,
    pub honorable_kills: u32,
    pub deaths: u32,
    pub bonus_honor: u32,
    pub objective_1: u32,
    pub objective_2: u32,
    #[default(0u32)]
    pub towers_assaulted: u32,
    #[default(0u32)]
    pub towers_defended: u32,
}

crate::character_owned!(delete, fn sweep_delete_game_battleground_score(ctx, character_guid) {
    let scores = ctx.db.game_battleground_score();
    for score in scores.by_character().filter(character_guid).collect::<Vec<_>>() {
        scores.id().delete(score.id);
    }
});
// A final scoreboard belongs to its battleground, which runs on one Shard.
crate::character_owned!(not_transported, fn sweep_transfer_game_battleground_score());

/// A Character's open-lock cast at a GameObject its battleground holds, while the cast runs.
#[table(
    accessor = game_battleground_opening,
    index(accessor = by_instance, btree(columns = [instance_id]))
)]
#[derive(Clone)]
pub struct BattlegroundOpening {
    #[primary_key]
    pub caster_guid: u64,
    /// The `game_pending_cast` row that completes the opening.
    #[unique]
    pub scheduled_id: u64,
    pub instance_id: u64,
    /// A GameObject for open-lock, or the victim’s corpse GUID for insignia removal.
    pub go_guid: u64,
}

crate::character_owned!(delete, fn sweep_delete_game_battleground_opening(ctx, character_guid) {
    ctx.db.game_battleground_opening().caster_guid().delete(character_guid);
});
// An opening belongs to its battleground's cast, which runs on one Shard.
crate::character_owned!(not_transported, fn sweep_transfer_game_battleground_opening());

/// The Instance copy of a `game_battleground_spawn` row, or a GameObject the rules made.
#[table(
    accessor = game_battleground_object,
    index(accessor = by_instance, btree(columns = [instance_id])),
    index(accessor = by_event, btree(columns = [instance_id, event])),
    index(accessor = by_copy, btree(columns = [copy])),
    index(accessor = by_heal, btree(columns = [instance_id, heal_due_micros]))
)]
#[derive(Clone)]
pub struct BattlegroundObject {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub instance_id: u64,
    pub event: u8,
    pub variant: u8,
    pub is_gameobject: bool,
    /// The copy's creature or GameObject identity in the Instance.
    pub copy: u64,
    /// A spirit guide begins a new 30-second cycle when the creature spawns.
    #[default(0i64)]
    pub heal_due_micros: i64,
}

/// One flag of a Warsong Gulch battleground, keyed by `instance_id * 2 + side`.
#[table(
    accessor = game_warsong_flag,
    index(accessor = by_instance, btree(columns = [instance_id]))
)]
#[derive(Clone)]
pub struct WarsongFlag {
    #[primary_key]
    pub key: u64,
    pub instance_id: u64,
    /// The side that owns the flag.
    pub side: u8,
    /// `lyracore_shared::battleground::warsong::FlagState`.
    pub state: u8,
    /// The Character that carries it; 0 when none does.
    pub carrier: u64,
    /// The dropped flag's GameObject; 0 when it does not lie on the ground.
    pub dropped: u64,
    /// When a dropped flag returns or a captured flag respawns; 0 when neither is due.
    pub due_micros: i64,
}

/// The resources an Arathi Basin battleground gathers toward its next ticks, keyed by its
/// Instance; `Battleground.alliance_score` and `horde_score` hold the resources themselves.
#[table(accessor = game_arathi_basin)]
#[derive(Clone, PartialEq, Eq)]
pub struct ArathiBasin {
    #[primary_key]
    pub instance_id: u64,
    /// ms since each side's last resource tick.
    pub alliance_elapsed_ms: u32,
    pub horde_elapsed_ms: u32,
    /// Resources toward each side's next bonus honor and reputation.
    pub alliance_honor_resources: u32,
    pub horde_honor_resources: u32,
    pub alliance_reputation_resources: u32,
    pub horde_reputation_resources: u32,
    pub near_victory_announced: bool,
    /// When the battleground clock last gathered; 0 before the first gathering.
    pub gathered_at_micros: i64,
}

/// One node of an Arathi Basin battleground, keyed by `instance_id * 8 + node`.
#[table(
    accessor = game_arathi_node,
    index(accessor = by_instance, btree(columns = [instance_id]))
)]
#[derive(Clone)]
pub struct ArathiNode {
    #[primary_key]
    pub key: u64,
    pub instance_id: u64,
    pub node: u8,
    /// `lyracore_shared::battleground::arathi::NodeState`.
    pub state: u8,
    /// The state before the current one: a contested node held before is defended, not assaulted.
    pub previous: u8,
    /// When a contested node becomes its side's; 0 when the node is not contested.
    pub capture_due_micros: i64,
}

/// AV event variants encode owner * 2 + controlled. Permanent ownership changes on expiry.
#[table(accessor = game_alterac_node, index(accessor = by_instance, btree(columns = [instance_id])))]
#[derive(Clone)]
pub struct AlteracNode {
    #[primary_key]
    pub key: u64,
    pub instance_id: u64,
    pub node: u8,
    pub variant: u8,
    pub permanent_owner: u8,
    pub capture_due_micros: i64,
    #[default(0u8)]
    pub defender_tier: u8,
}

#[table(accessor = game_alterac_valley)]
#[derive(Clone)]
pub struct AlteracValley {
    #[primary_key]
    pub instance_id: u64,
    pub mine_owners: Vec<u8>,
    pub previous_owners: Vec<u8>,
    pub mine_tick: Vec<i64>,
    pub mine_reclaim: Vec<i64>,
    pub dead_captains: u8,
    pub dead_commanders: u8,
    pub captain_buff: Vec<i64>,
    pub snivvle_spoke: bool,
    #[default(None::<Vec<u32>>)]
    pub quest_counts: Option<Vec<u32>>,
    #[default(0u8)]
    pub alliance_armor: u8,
    #[default(0u8)]
    pub horde_armor: u8,
}

/// Drives every battleground and queue deadline; it exists only while one is pending.
#[table(accessor = game_battleground_tick, scheduled(tick_battlegrounds))]
pub struct BattlegroundTick {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
}

#[reducer]
pub fn tick_battlegrounds(ctx: &ReducerContext, _tick: BattlegroundTick) {
    if crate::time::scheduler_authorized(ctx) {
        super::tick(ctx);
    }
}

crate::outside_table_catalog!(
    game_battleground_template,
    game_battleground_loot,
    game_battlemaster,
    game_battleground_spawn,
    game_battleground_entrance,
    game_battleground_entry_point,
    game_battleground_text,
    game_battleground_queue_group,
    game_battleground_queue_player,
    game_battleground_wait,
    game_battleground,
    game_battleground_player,
    game_battleground_port_pet,
    game_battleground_score,
    game_battleground_opening,
    game_battleground_object,
    game_warsong_flag,
    game_alterac_node,
    game_alterac_valley,
    game_arathi_basin,
    game_arathi_node,
    game_battleground_tick
);

pub(crate) const TICK_MICROS: i64 = 1_000_000;

pub(crate) fn ensure_tick(ctx: &ReducerContext) {
    let ticks = ctx.db.game_battleground_tick();
    if ticks.iter().next().is_none() {
        ticks.insert(BattlegroundTick {
            scheduled_id: 0,
            scheduled_at: crate::time::schedule_interval(
                ctx,
                spacetimedb::TimeDuration::from_micros(TICK_MICROS),
            ),
        });
    }
}

pub(crate) fn stop_tick(ctx: &ReducerContext) {
    let ticks = ctx.db.game_battleground_tick();
    for tick in ticks.iter().collect::<Vec<_>>() {
        ticks.scheduled_id().delete(tick.scheduled_id);
    }
}
