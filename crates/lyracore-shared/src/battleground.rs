//! Battleground rules that need no Shard, as vmangos `BattleGroundMgr.cpp` and `BattleGround.cpp`.

use crate::faction::{team_for_race, TEAM_ALLIANCE, TEAM_HORDE};

// vmangos `BattleGroundTypeId`, which `battleground_template.id` and `battlemaster_entry` store.
pub const ALTERAC_VALLEY: u8 = 1;
pub const WARSONG_GULCH: u8 = 2;
pub const ARATHI_BASIN: u8 = 3;

pub const WARSONG_GULCH_MAP: u32 = 489;
pub const ARATHI_BASIN_MAP: u32 = 529;

pub const IMPORT_FAMILY: &str = "battlegrounds";

/// AV_BeaconInvocationObjectAI restores the object's faction and chooses its flyer.
pub const fn alterac_beacon(entry: u32) -> Option<(u32, u32)> {
    match entry {
        178724..=178726 => Some((83, 13161)),
        178545 | 178547 | 178549 | 178605 => Some((84, 13178)),
        _ => None,
    }
}

pub const fn map_of(kind: u8) -> Option<u32> {
    match kind {
        ALTERAC_VALLEY => Some(30),
        WARSONG_GULCH => Some(WARSONG_GULCH_MAP),
        ARATHI_BASIN => Some(ARATHI_BASIN_MAP),
        _ => None,
    }
}

pub const fn kind_of_map(map_id: u32) -> Option<u8> {
    match map_id {
        30 => Some(ALTERAC_VALLEY),
        WARSONG_GULCH_MAP => Some(WARSONG_GULCH),
        ARATHI_BASIN_MAP => Some(ARATHI_BASIN),
        _ => None,
    }
}

/// The name vmangos `BattleGround::GetName` gives the Mark of Honor letter.
pub const fn name_of(kind: u8) -> &'static str {
    match kind {
        ALTERAC_VALLEY => "Alterac Valley",
        WARSONG_GULCH => "Warsong Gulch",
        ARATHI_BASIN => "Arathi Basin",
        _ => "",
    }
}

/// vmangos `BattleGround::GetBattlemasterEntry`: the creature that mails an undelivered Mark.
pub const fn battlemaster_of(kind: u8) -> Option<u32> {
    match kind {
        ALTERAC_VALLEY => Some(15_972),
        WARSONG_GULCH => Some(14_623),
        ARATHI_BASIN => Some(14_879),
        _ => None,
    }
}

/// vmangos `LANG_BG_MARK_BY_MAIL`, with the battleground's name in both places.
pub fn mark_letter_body(kind: u8) -> String {
    let name = name_of(kind);
    format!(
        "After your recent battle in {name} our best attempts to award you a Mark of Honor \
         failed. Enclosed you will find the Mark of Honor we were not able to deliver to you at \
         the time. Thanks for fighting in {name}!"
    )
}

/// vmangos mails an undelivered Mark this long after the battle.
pub const MARK_LETTER_DELAY_SECS: u32 = 15 * 60;
/// Patch 1.8.4: a battle must have lasted this long for the losing side to earn a Mark.
pub const LOSER_MARK_MIN_MS: u32 = 10 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Side {
    Alliance,
    Horde,
}

impl Side {
    pub const BOTH: [Self; 2] = [Self::Alliance, Self::Horde];

    pub fn of_race(race: u8) -> Self {
        if team_for_race(race) == TEAM_HORDE {
            Self::Horde
        } else {
            Self::Alliance
        }
    }

    /// vmangos `BattleGroundTeamIndex`.
    pub const fn index(self) -> u8 {
        match self {
            Self::Alliance => 0,
            Self::Horde => 1,
        }
    }

    pub const fn from_index(index: u8) -> Option<Self> {
        match index {
            0 => Some(Self::Alliance),
            1 => Some(Self::Horde),
            _ => None,
        }
    }

    pub const fn other(self) -> Self {
        match self {
            Self::Alliance => Self::Horde,
            Self::Horde => Self::Alliance,
        }
    }

    /// The faction id `areatrigger_bg_entrance.team` and the graveyard links store.
    pub const fn faction(self) -> u32 {
        match self {
            Self::Alliance => TEAM_ALLIANCE,
            Self::Horde => TEAM_HORDE,
        }
    }

    /// vmangos `BattleGroundWinner`, the winner byte of MSG_PVP_LOG_DATA.
    pub const fn winner_byte(self) -> u8 {
        match self {
            Self::Horde => 0,
            Self::Alliance => 1,
        }
    }
}

/// MSG_PVP_LOG_DATA winner byte of a battleground that ended without a winner.
pub const WINNER_NONE: u8 = 2;

// vmangos `BattleGroundStatus`, the status of SMSG_BATTLEFIELD_STATUS.
pub mod status {
    pub const NONE: u32 = 0;
    pub const WAIT_QUEUE: u32 = 1;
    pub const WAIT_JOIN: u32 = 2;
    pub const IN_PROGRESS: u32 = 3;
    pub const WAIT_LEAVE: u32 = 4;
}

// SMSG_GROUP_JOINED_BATTLEGROUND results below zero; a map id reports success.
pub mod group_join {
    pub const DESERTERS: i32 = -2;
    pub const FAILED: i32 = -1;
}

pub const QUEUE_SLOTS: u8 = 3;
pub const BRACKETS: u8 = 6;

pub const INVITE_ACCEPT_WAIT_MS: u32 = 80_000;
pub const INVITATION_REMIND_MS: u32 = 60_000;
pub const AUTOREMOVE_MS: u32 = 120_000;
pub const OFFLINE_QUEUE_MS: u32 = 60_000;
pub const PREPARATION_MS: u32 = 120_000;
pub const PREPARATION_SECOND_WARNING_MS: u32 = 60_000;
pub const PREPARATION_THIRD_WARNING_MS: u32 = 30_000;
/// The gates leave the world this long after they open.
pub const GATE_DESPAWN_MS: u32 = 60_000;
pub const PREMATURE_FINISH_MS: u32 = 300_000;
pub const RESURRECTION_INTERVAL_MS: u32 = 30_000;
pub const SPIRIT_HEAL_RANGE_YD: f32 = 20.0;
/// vmangos `BattleGround.PremadeQueue.MinGroupSize`.
pub const PREMADE_MIN_SIZE: u32 = 6;
pub const WAIT_SAMPLES: usize = 10;

pub const DESERTER_SPELL: u32 = 26013;
pub const WAITING_TO_RESURRECT_SPELL: u32 = 2584;

pub mod sound {
    pub const HORDE_WINS: u32 = 8454;
    pub const ALLIANCE_WINS: u32 = 8455;
    pub const START: u32 = 3439;
}

// vmangos `BG_EVENT_*`: the generic Battleground Events every battleground map may use.
pub mod event {
    pub const GHOST_GATE: u8 = 253;
    pub const DOOR: u8 = 254;
    pub const NONE: u8 = 255;
}

/// `None` below `min_level`; brackets are ten levels wide from it.
pub fn bracket_of(min_level: u8, level: u8) -> Option<u8> {
    let above = level.checked_sub(min_level)?;
    Some((above / 10).min(BRACKETS - 1))
}

/// The lowest and highest level of `bracket`; the last bracket holds every level above it.
pub fn bracket_levels(min_level: u8, max_level: u8, bracket: u8) -> (u8, u8) {
    let bracket = bracket.min(BRACKETS - 1);
    let low = min_level.saturating_add(bracket.saturating_mul(10));
    let high = if bracket == BRACKETS - 1 {
        max_level.max(low)
    } else {
        low.saturating_add(9).min(max_level.max(low))
    };
    (low, high)
}

/// One Battleground Queue entry: a Character alone or the members of one Group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueuedGroup {
    pub id: u64,
    pub size: u32,
    /// The client instance number the entry asked for; 0 takes the first available.
    pub wanted_instance: u32,
}

/// vmangos `SelectionPool`: the entries picked for one side.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selected {
    groups: Vec<QueuedGroup>,
    pub players: u32,
}

impl Selected {
    pub fn group_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.groups.iter().map(|group| group.id)
    }

    /// Resume at the first unexamined group when a large group is replaced.
    fn fill(&mut self, waiting: &mut &[QueuedGroup], wanted: u32, instance: u32) {
        while self.players < wanted {
            let Some((group, rest)) = waiting.split_first() else {
                break;
            };
            *waiting = rest;
            self.offer(group, wanted, instance);
        }
    }

    /// SelectionPool::KickGroup prefers the last close fit, otherwise the last largest group.
    fn kick(&mut self, difference: u32) -> bool {
        let Some((index, _)) = self.groups.iter().enumerate().max_by_key(|(_, group)| {
            if group.size.abs_diff(difference) <= 1 {
                u32::MAX
            } else {
                group.size
            }
        }) else {
            return true;
        };
        let size = self.groups.remove(index).size;
        self.players -= size;
        size > difference + 1
    }

    fn offer(&mut self, group: &QueuedGroup, wanted: u32, client_instance: u32) {
        let fits_instance = group.wanted_instance == 0 || group.wanted_instance == client_instance;
        if fits_instance && wanted >= self.players + group.size {
            self.groups.push(*group);
            self.players += group.size;
        }
    }
}

/// FillPlayersToBg compares places still open after invitations, including earlier reservations.
pub fn fill_free_places(
    mut waiting: [&[QueuedGroup]; 2],
    free: [u32; 2],
    instance: u32,
    balanced: bool,
) -> [Selected; 2] {
    let mut sides = [Selected::default(), Selected::default()];
    for i in 0..2 {
        sides[i].fill(&mut waiting[i], free[i], instance);
    }
    while balanced && sides.iter().any(|side| side.players != 0) {
        let left = [free[0] - sides[0].players, free[1] - sides[1].players];
        let difference = left[0].abs_diff(left[1]);
        if difference <= 1 {
            break;
        }
        let fuller = usize::from(left[0] > left[1]);
        let other = 1 - fuller;
        if sides[fuller].kick(difference) {
            let target = free[fuller].saturating_sub(left[other]);
            sides[fuller].fill(&mut waiting[fuller], target, instance);
        }
        if sides[fuller].players == 0 {
            if free[fuller] <= left[other] + 1 {
                break;
            }
            sides[other].kick(difference);
        }
    }
    sides
}

/// vmangos CheckPremadeMatch, then CheckNormalMatch. Only normal matches balance invitations.
pub fn new_match(
    alliance: &[QueuedGroup],
    horde: &[QueuedGroup],
    min: u32,
    max: u32,
    testing: bool,
    balanced: bool,
) -> Option<[Selected; 2]> {
    let normal = [alliance, horde];
    premade_match([&[], &[]], normal, min, max, testing, PREMADE_MIN_SIZE)
        .or_else(|| normal_match(normal, min, max, testing, balanced))
}

/// CheckPremadeMatch checks the dedicated queue first, then large normal groups.
pub fn premade_match(
    reserved: [&[QueuedGroup]; 2],
    normal: [&[QueuedGroup]; 2],
    min: u32,
    max: u32,
    testing: bool,
    least_size: u32,
) -> Option<[Selected; 2]> {
    let min = if testing { 1 } else { min };
    let mut sides = [Selected::default(), Selected::default()];
    for queues in [reserved, normal] {
        for (side, queue) in sides.iter_mut().zip(queues) {
            for group in queue.iter().filter(|group| group.size >= least_size) {
                side.offer(group, max, 0);
                if side.players >= min {
                    break;
                }
            }
        }
    }
    (sides.iter().all(|side| side.players >= min)
        || (testing && sides.iter().any(|side| side.players > 0)))
    .then_some(sides)
}

/// CheckNormalMatch tops up the shorter side only after each has reached the minimum.
pub fn normal_match(
    mut waiting: [&[QueuedGroup]; 2],
    min: u32,
    max: u32,
    testing: bool,
    balanced: bool,
) -> Option<[Selected; 2]> {
    let min = if testing { 1 } else { min };
    let mut sides = [Selected::default(), Selected::default()];
    for i in 0..2 {
        while sides[i].players < min {
            let Some((group, rest)) = waiting[i].split_first() else {
                break;
            };
            waiting[i] = rest;
            sides[i].offer(group, max, 0);
        }
    }
    if sides.iter().any(|side| side.players < min) {
        return (testing && sides.iter().any(|side| side.players > 0)).then_some(sides);
    }
    if balanced {
        let smaller = usize::from(sides[0].players > sides[1].players);
        let target = sides[1 - smaller].players;
        sides[smaller].fill(&mut waiting[smaller], target, 0);
        if target - sides[smaller].players > 2 {
            return None;
        }
    }
    Some(sides)
}

/// GetAverageQueueWaitTime uses the final ring slot as its availability flag.
pub fn average_wait_ms(samples: &[u32]) -> u32 {
    if samples.get(WAIT_SAMPLES - 1).copied().unwrap_or(0) == 0 {
        return 0;
    }
    let sum: u64 = samples.iter().map(|sample| u64::from(*sample)).sum();
    (sum / samples.len() as u64) as u32
}

/// Records one wait in the ring of the last `WAIT_SAMPLES`; `next` is the slot it replaces.
pub fn record_wait(samples: &mut Vec<u32>, next: &mut u8, wait_ms: u32) {
    let at = usize::from(*next) % WAIT_SAMPLES;
    if at < samples.len() {
        samples[at] = wait_ms;
    } else {
        samples.push(wait_ms);
    }
    *next = ((at + 1) % WAIT_SAMPLES) as u8;
}

pub mod warsong {
    //! vmangos `BattleGroundWS.h` at d9173eca.

    pub const MAX_SCORE: u32 = 3;
    pub const FLAG_RESPAWN_MS: u32 = 23_000;
    pub const FLAG_DROP_MS: u32 = 10_000;
    // vmangos `BG_WSG_FlagCapturedHonor` and `BG_WSG_WinMatchHonor`, by level bracket.
    pub const FLAG_CAPTURED_HONOR: [u32; 6] = [48, 82, 136, 226, 378, 396];
    pub const WIN_HONOR: [u32; 6] = [24, 41, 68, 113, 189, 198];
    /// Patch 1.10: each Character of a side that captures a flag gains this reputation.
    pub const FLAG_CAPTURED_REPUTATION: i32 = 35;
    pub const HOLIDAY_FLAG_CAPTURED_REPUTATION: i32 = 45;
    pub const HOLIDAY_WIN_HONOR: [u32; 6] = [48, 82, 136, 226, 378, 396];
    pub const HOLIDAY_COMPLETION_HONOR: [u32; 6] = [72, 123, 204, 339, 567, 594];
    pub const SILVERWING_SENTINELS: u32 = 890;
    pub const WARSONG_OUTRIDERS: u32 = 889;

    // Battleground Events of map 489 in `battleground_events`.
    pub const EVENT_FLAG_ALLIANCE: u8 = 0;
    pub const EVENT_FLAG_HORDE: u8 = 1;
    pub const EVENT_SPIRIT_GUIDES: u8 = 2;

    /// The Aura a Character carries the Horde flag under.
    pub const WARSONG_FLAG_SPELL: u32 = 23333;
    /// The Aura a Character carries the Alliance flag under.
    pub const SILVERWING_FLAG_SPELL: u32 = 23335;

    pub const SILVERWING_FLAG_GROUND: u32 = 179_785;
    pub const WARSONG_FLAG_GROUND: u32 = 179_786;

    pub const TRIGGER_ALLIANCE_FLAG: u32 = 3646;
    pub const TRIGGER_HORDE_FLAG: u32 = 3647;
    pub const TRIGGER_HORDE_EXIT: u32 = 3669;
    pub const TRIGGER_ALLIANCE_EXIT: u32 = 3671;
    /// The buff spots, which the buff GameObjects serve.
    pub const TRIGGER_BUFFS: [u32; 6] = [3686, 3687, 3706, 3707, 3708, 3709];

    pub const GRAVEYARD_FLAG_ROOM_ALLIANCE: u32 = 769;
    pub const GRAVEYARD_FLAG_ROOM_HORDE: u32 = 770;
    pub const GRAVEYARD_MAIN_ALLIANCE: u32 = 771;
    pub const GRAVEYARD_MAIN_HORDE: u32 = 772;

    pub mod world_state {
        pub const FLAG_TAKEN_ALLIANCE: u32 = 1545;
        pub const FLAG_TAKEN_HORDE: u32 = 1546;
        pub const CAPTURES_ALLIANCE: u32 = 1581;
        pub const CAPTURES_HORDE: u32 = 1582;
        pub const CAPTURES_MAX: u32 = 1601;
        pub const FLAG_STATE_HORDE: u32 = 2338;
        pub const FLAG_STATE_ALLIANCE: u32 = 2339;
    }

    pub mod sound {
        pub const CAPTURED_ALLIANCE: u32 = 8173;
        pub const CAPTURED_HORDE: u32 = 8213;
        pub const RETURNED: u32 = 8192;
        pub const HORDE_FLAG_PICKED_UP: u32 = 8212;
        pub const ALLIANCE_FLAG_PICKED_UP: u32 = 8174;
        pub const FLAGS_RESPAWNED: u32 = 8232;
    }

    // `broadcast_text` entries; `$n` in a text names the Character the chat packet carries.
    pub mod text {
        pub const CAPTURED_HORDE_FLAG: u32 = 9801;
        pub const CAPTURED_ALLIANCE_FLAG: u32 = 9802;
        pub const FLAGS_PLACED: u32 = 9803;
        pub const PICKED_UP_ALLIANCE_FLAG: u32 = 9804;
        pub const DROPPED_ALLIANCE_FLAG: u32 = 9805;
        pub const DROPPED_HORDE_FLAG: u32 = 9806;
        pub const PICKED_UP_HORDE_FLAG: u32 = 9807;
        pub const RETURNED_ALLIANCE_FLAG: u32 = 9808;
        pub const RETURNED_HORDE_FLAG: u32 = 9809;
        pub const HORDE_WINS: u32 = 9842;
        pub const ALLIANCE_WINS: u32 = 9843;
        pub const HAS_BEGUN: u32 = 10014;
        pub const ONE_MINUTE: u32 = 10015;
        pub const HALF_MINUTE: u32 = 10016;
        pub const ALLIANCE_FLAG_RESPAWNED: u32 = 10022;
        pub const HORDE_FLAG_RESPAWNED: u32 = 10023;

        pub const ALL: [u32; 16] = [
            CAPTURED_HORDE_FLAG,
            CAPTURED_ALLIANCE_FLAG,
            FLAGS_PLACED,
            PICKED_UP_ALLIANCE_FLAG,
            DROPPED_ALLIANCE_FLAG,
            DROPPED_HORDE_FLAG,
            PICKED_UP_HORDE_FLAG,
            RETURNED_ALLIANCE_FLAG,
            RETURNED_HORDE_FLAG,
            HORDE_WINS,
            ALLIANCE_WINS,
            HAS_BEGUN,
            ONE_MINUTE,
            HALF_MINUTE,
            ALLIANCE_FLAG_RESPAWNED,
            HORDE_FLAG_RESPAWNED,
        ];
    }

    /// vmangos `BG_WS_FlagState`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum FlagState {
        OnBase,
        WaitRespawn,
        OnPlayer,
        OnGround,
    }

    impl FlagState {
        pub const fn wire(self) -> u8 {
            match self {
                Self::OnBase => 0,
                Self::WaitRespawn => 1,
                Self::OnPlayer => 2,
                Self::OnGround => 3,
            }
        }

        pub const fn from_wire(byte: u8) -> Self {
            match byte {
                1 => Self::WaitRespawn,
                2 => Self::OnPlayer,
                3 => Self::OnGround,
                _ => Self::OnBase,
            }
        }

        /// The `FLAG_TAKEN_*` world state of a flag in this state.
        pub const fn taken_state(self) -> i32 {
            match self {
                Self::OnGround => -1,
                Self::OnPlayer => 1,
                Self::OnBase | Self::WaitRespawn => 0,
            }
        }

        /// The `FLAG_STATE_*` world state the enemy side shows for a flag in this state.
        pub const fn carrier_state(self) -> i32 {
            match self {
                Self::OnPlayer => 2,
                _ => 1,
            }
        }
    }
}

pub mod arathi {
    //! vmangos `BattleGroundAB.h` and `BattleGroundAB.cpp` at d9173eca.

    use super::Side;

    /// Stables, blacksmith, farm, lumber mill and gold mine: the node index is its Battleground
    /// Event, whose variant is the `NodeState` wire byte.
    pub const NODES: usize = 5;
    pub const NODE_NAMES: [&str; NODES] = ["stables", "blacksmith", "farm", "lumber mill", "mine"];

    pub const MAX_RESOURCES: u32 = 2000;
    /// A side that gathers more than this hears it is near victory, once a battleground.
    pub const NEAR_VICTORY_RESOURCES: u32 = 1800;
    pub const CAPTURE_MS: u32 = 60_000;
    /// The new banner shows this long after a claim or assault, and after a node is taken.
    pub const CONTESTED_BANNER_DELAY_SECS: u32 = 1;
    pub const OCCUPIED_BANNER_DELAY_SECS: u32 = 5;
    // vmangos `BG_AB_TickIntervals` and `BG_AB_TickPoints`, by the count of occupied nodes.
    pub const TICK_INTERVALS_MS: [u32; NODES + 1] = [0, 12_000, 9_000, 6_000, 3_000, 1_000];
    pub const TICK_RESOURCES: [u32; NODES + 1] = [0, 10, 10, 10, 10, 30];
    /// `AB_NORMAL_HONOR_INTERVAL`: resources a side gathers per bonus honor award.
    pub const HONOR_TICK_RESOURCES: u32 = 330;
    /// `AB_NORMAL_REPUTATION_INTERVAL_POST_1_10`: resources per reputation award.
    pub const REPUTATION_TICK_RESOURCES: u32 = 200;
    pub const TICK_REPUTATION: i32 = 10;
    pub const LEAGUE_OF_ARATHOR: u32 = 509;
    pub const DEFILERS: u32 = 510;
    // vmangos `BG_AB_PerTickHonor` and `BG_AB_WinMatchHonor`, by level bracket from level 20.
    pub const TICK_HONOR: [u32; 6] = [41, 68, 113, 189, 198, 0];
    pub const WIN_HONOR: [u32; 6] = [41, 68, 113, 189, 198, 0];

    /// `BG_AB_NodeOccupiedCredit`: the kill credit a Character earns for each banner it uses.
    pub const NODE_CREDITS: [u32; NODES] = [15_001, 15_002, 15_003, 15_004, 15_005];
    /// The quests that spells 24061 and 24064 complete at four, then five, held nodes.
    pub const FOUR_BASES_QUESTS: [u32; 2] = [8114, 8121];
    pub const FIVE_BASES_QUESTS: [u32; 2] = [8115, 8122];

    pub const TRIGGER_ALLIANCE_EXIT: u32 = 3948;
    pub const TRIGGER_HORDE_EXIT: u32 = 3949;

    /// `BG_AB_GraveyardIds`: each node's graveyard, then the Alliance and Horde start graveyards.
    pub const NODE_GRAVEYARDS: [u32; NODES] = [895, 894, 893, 897, 896];
    pub const GRAVEYARD_START_ALLIANCE: u32 = 898;
    pub const GRAVEYARD_START_HORDE: u32 = 899;
    /// Where a ghost goes before the battle begins: each side's start position.
    pub const GRAVEYARD_PREPARATION_ALLIANCE: u32 = 890;
    pub const GRAVEYARD_PREPARATION_HORDE: u32 = 889;

    pub const ALLIANCE_SPIRIT_GUIDE: u32 = 13_116;
    pub const HORDE_SPIRIT_GUIDE: u32 = 13_117;

    /// `g_buffEntries`: speed, regeneration and berserking; one of them stands at each node.
    pub const BUFF_ENTRIES: [u32; 3] = [179_871, 179_904, 179_905];
    /// `BG_AB_BuffPositions`: x, y, z and facing of each node's buff.
    pub const BUFF_POSITIONS: [[f32; 4]; NODES] = [
        [1185.566, 1184.629, -56.36329, 2.303_831],
        [989.939, 1008.75, -42.60327, 0.820_303_3],
        [818.0089, 842.3543, -56.54062, 3.176_533],
        [808.8463, 1185.417, 11.92161, 5.619_962],
        [1147.091, 816.8362, -98.39896, 6.056_293],
    ];
    pub const BUFF_RESPAWN_SECS: u32 = 180;

    pub mod world_state {
        use super::NODES;

        pub const OCCUPIED_BASES_HORDE: u32 = 1778;
        pub const OCCUPIED_BASES_ALLIANCE: u32 = 1779;
        pub const RESOURCES_ALLIANCE: u32 = 1776;
        pub const RESOURCES_HORDE: u32 = 1777;
        pub const RESOURCES_MAX: u32 = 1780;
        pub const RESOURCES_WARNING: u32 = 1955;
        /// vmangos sends 0x745 = 2 and names it unknown.
        pub const UNKNOWN: u32 = 1861;
        /// `BG_AB_OP_NODESTATES`: each node's first state; `NodeState::state_offset` adds to it.
        pub const NODE_STATES: [u32; NODES] = [1767, 1782, 1772, 1792, 1787];
        /// `BG_AB_OP_NODEICONS`: 1 while the node is neutral.
        pub const NODE_ICONS: [u32; NODES] = [1842, 1846, 1845, 1844, 1843];
    }

    pub mod sound {
        pub const NODE_CLAIMED: u32 = 8192;
        pub const NODE_CAPTURED_ALLIANCE: u32 = 8173;
        pub const NODE_CAPTURED_HORDE: u32 = 8213;
        pub const NODE_ASSAULTED_ALLIANCE: u32 = 8212;
        pub const NODE_ASSAULTED_HORDE: u32 = 8174;
        pub const NEAR_VICTORY_ALLIANCE: u32 = 8457;
        pub const NEAR_VICTORY_HORDE: u32 = 8456;
    }

    /// `broadcast_text` entries.
    pub mod text {
        pub const ONE_MINUTE: u32 = 10_477;
        pub const HALF_MINUTE: u32 = 10_478;
        pub const HAS_BEGUN: u32 = 10_479;
        /// "$1776W" in it reads the Alliance resources world state.
        pub const ALLIANCE_NEAR_VICTORY: u32 = 10_598;
        pub const HORDE_NEAR_VICTORY: u32 = 10_599;
        pub const ALLIANCE_WINS: u32 = 10_633;
        pub const HORDE_WINS: u32 = 10_634;

        pub const ALL: [u32; 7] = [
            ONE_MINUTE,
            HALF_MINUTE,
            HAS_BEGUN,
            ALLIANCE_NEAR_VICTORY,
            HORDE_NEAR_VICTORY,
            ALLIANCE_WINS,
            HORDE_WINS,
        ];
    }

    /// vmangos `BG_AB_NodeStatus`; the wire byte is the node's Battleground Event variant.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum NodeState {
        Neutral,
        Contested(Side),
        Occupied(Side),
    }

    impl NodeState {
        pub const fn wire(self) -> u8 {
            match self {
                Self::Neutral => 0,
                Self::Contested(side) => 1 + side.index(),
                Self::Occupied(side) => 3 + side.index(),
            }
        }

        pub const fn from_wire(byte: u8) -> Self {
            match byte {
                1 => Self::Contested(Side::Alliance),
                2 => Self::Contested(Side::Horde),
                3 => Self::Occupied(Side::Alliance),
                4 => Self::Occupied(Side::Horde),
                _ => Self::Neutral,
            }
        }

        /// vmangos `plusArray`: which of the node's map icon states shows this state.
        pub const fn state_offset(self) -> u32 {
            match self {
                Self::Neutral | Self::Occupied(Side::Alliance) => 0,
                Self::Contested(Side::Alliance) => 2,
                Self::Contested(Side::Horde) => 3,
                Self::Occupied(Side::Horde) => 1,
            }
        }
    }

    /// What a use of a node's banner did, as vmangos `EventPlayerClickedOnFlag`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Click {
        /// A neutral node became contested.
        Claimed,
        /// The other side's node, held or contested, became contested by the user's side.
        Assaulted,
        /// The user's side won back a node it held before the other side contested it.
        Defended,
    }

    /// The node after `side` uses its banner; `None` when the banner is `side`'s own.
    /// `previous` is the state before the current one.
    pub fn click(state: NodeState, previous: NodeState, side: Side) -> Option<(Click, NodeState)> {
        match state {
            NodeState::Neutral => Some((Click::Claimed, NodeState::Contested(side))),
            NodeState::Contested(holder) | NodeState::Occupied(holder) if holder == side => None,
            NodeState::Contested(_) if matches!(previous, NodeState::Occupied(_)) => {
                Some((Click::Defended, NodeState::Occupied(side)))
            }
            NodeState::Contested(_) | NodeState::Occupied(_) => {
                Some((Click::Assaulted, NodeState::Contested(side)))
            }
        }
    }

    /// One side's resource gathering, kept between battleground ticks.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Gathering {
        pub holiday: bool,
        pub resources: u32,
        /// Time still available toward future resource ticks, in milliseconds.
        pub elapsed_ms: u32,
        pub honor_resources: u32,
        pub reputation_resources: u32,
    }

    /// Bonuses earned on a single resource tick.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Earned {
        pub honor: bool,
        pub reputation: bool,
    }

    impl Gathering {
        /// BattleGroundAB::Update pays at most once per update, strictly past the interval.
        /// Time left over counts at the next update's occupied node count.
        pub fn advance(&mut self, occupied: usize, diff_ms: u32) -> Option<Earned> {
            let &interval = TICK_INTERVALS_MS.get(occupied).filter(|ms| **ms != 0)?;
            self.elapsed_ms = self.elapsed_ms.saturating_add(diff_ms);
            if self.elapsed_ms <= interval || self.resources >= MAX_RESOURCES {
                return None;
            }
            self.elapsed_ms -= interval;
            let points = TICK_RESOURCES[occupied];
            self.resources = (self.resources + points).min(MAX_RESOURCES);
            self.reputation_resources += points;
            self.honor_resources += points;
            let (honor, reputation) = if self.holiday {
                (200, 150)
            } else {
                (HONOR_TICK_RESOURCES, REPUTATION_TICK_RESOURCES)
            };
            let earned = Earned {
                reputation: self.reputation_resources >= reputation,
                honor: self.honor_resources >= honor,
            };
            if earned.reputation {
                self.reputation_resources -= reputation;
            }
            if earned.honor {
                self.honor_resources -= honor;
            }
            Some(earned)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(id: u64, size: u32) -> QueuedGroup {
        QueuedGroup {
            id,
            size,
            wanted_instance: 0,
        }
    }

    #[test]
    fn warsong_brackets_are_ten_levels_wide_from_level_ten() {
        assert_eq!(bracket_of(10, 9), None);
        assert_eq!(bracket_of(10, 10), Some(0));
        assert_eq!(bracket_of(10, 19), Some(0));
        assert_eq!(bracket_of(10, 20), Some(1));
        assert_eq!(bracket_of(10, 59), Some(4));
        assert_eq!(bracket_of(10, 60), Some(5));
        assert_eq!(bracket_levels(10, 60, 0), (10, 19));
        assert_eq!(bracket_levels(10, 60, 4), (50, 59));
        assert_eq!(bracket_levels(10, 60, 5), (60, 60));
    }

    #[test]
    fn balanced_starts_top_up_the_smaller_side_and_allow_a_two_player_difference() {
        let alliance = [group(1, 7)];
        let horde = [group(2, 4), group(3, 4), group(4, 1)];
        assert!(new_match(&alliance, &horde[..1], 4, 10, false, false).is_some());
        assert!(new_match(&alliance, &horde[..1], 4, 10, false, true).is_none());
        let picked = new_match(&alliance, &horde, 4, 10, false, true).unwrap();
        assert_eq!(picked[1].groups, [group(2, 4), group(4, 1)]);
        assert!(
            new_match(&[group(5, 10)], &[group(6, 6)], 4, 10, false, true).is_some(),
            "the premade pass does not balance"
        );
    }

    #[test]
    fn balanced_refills_replace_an_oversized_group_from_the_remaining_queue() {
        let waiting = [
            group(1, 5),
            QueuedGroup {
                wanted_instance: 2,
                ..group(2, 3)
            },
            group(3, 3),
        ];
        let picked = fill_free_places([&[], &waiting], [2, 5], 1, true);
        assert_eq!(picked[1].groups, [group(3, 3)]);
        let picked = fill_free_places([&[], &waiting], [2, 5], 1, false);
        assert_eq!(picked[1].groups, [group(1, 5)]);
    }

    #[test]
    fn balanced_refills_drop_the_last_close_fit_before_a_larger_group() {
        let waiting = [group(1, 5), group(2, 2), group(3, 1)];
        let picked = fill_free_places([&waiting, &[]], [8, 2], 1, true);
        assert_eq!(picked[0].groups, [group(1, 5), group(2, 2)]);
    }

    #[test]
    fn a_match_needs_the_minimum_on_both_sides() {
        let alliance = [group(1, 1), group(2, 1), group(3, 1), group(4, 1)];
        let horde = [group(5, 1), group(6, 1), group(7, 1)];
        assert_eq!(new_match(&alliance, &horde, 4, 10, false, false), None);
        let horde = [
            group(5, 1),
            group(6, 1),
            group(7, 1),
            group(8, 1),
            group(9, 1),
        ];
        let picked =
            new_match(&alliance, &horde, 4, 10, false, false).expect("both sides hold four");
        assert_eq!(picked[0].group_ids().collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert_eq!(
            picked[1].group_ids().collect::<Vec<_>>(),
            [5, 6, 7, 8],
            "selection stops at the minimum"
        );
    }

    #[test]
    fn testing_requires_one_eligible_entry_on_either_side() {
        let mut solo = group(1, 1);
        solo.wanted_instance = 4;
        assert_eq!(new_match(&[solo], &[], 4, 10, true, false), None);
        let picked = new_match(&[], &[group(2, 1), group(3, 1)], 4, 10, true, false).unwrap();
        assert_eq!(picked[0].players, 0);
        assert_eq!(picked[1].group_ids().collect::<Vec<_>>(), [2]);
        let picked = new_match(&[group(4, 6)], &[group(5, 1)], 4, 10, true, false).unwrap();
        assert_eq!(picked[0].group_ids().collect::<Vec<_>>(), [4]);
        assert_eq!(picked[1].players, 0, "the premade pass succeeds first");
    }

    #[test]
    fn a_group_that_does_not_fit_is_passed_over_for_the_next_entry() {
        let alliance = [group(1, 3), group(2, 9), group(3, 1)];
        let horde = [group(4, 4)];
        let picked =
            new_match(&alliance, &horde, 4, 10, false, false).expect("three and one make four");
        assert_eq!(picked[0].group_ids().collect::<Vec<_>>(), [1, 3]);
        assert_eq!(picked[0].players, 4);
    }

    #[test]
    fn two_premades_meet_before_the_entries_ahead_of_them() {
        let alliance = [group(1, 1), group(2, 6)];
        let horde = [group(3, 2), group(4, 7)];
        let picked =
            new_match(&alliance, &horde, 4, 10, false, false).expect("a premade on each side");
        assert_eq!(picked[0].group_ids().collect::<Vec<_>>(), [2]);
        assert_eq!(picked[1].group_ids().collect::<Vec<_>>(), [4]);
    }

    #[test]
    fn free_places_fill_in_join_order_and_stop_when_full() {
        let waiting = [group(1, 2), group(2, 3), group(3, 1), group(4, 1)];
        let filled = &fill_free_places([&waiting, &[]], [3, 0], 1, false)[0];
        assert_eq!(filled.group_ids().collect::<Vec<_>>(), [1, 3]);
        assert_eq!(filled.players, 3);
    }

    #[test]
    fn an_entry_that_asked_for_another_instance_waits_for_it() {
        let waiting = [
            QueuedGroup {
                id: 1,
                size: 1,
                wanted_instance: 2,
            },
            group(2, 1),
        ];
        assert_eq!(
            fill_free_places([&waiting, &[]], [5, 0], 1, false)[0]
                .group_ids()
                .collect::<Vec<_>>(),
            [2]
        );
        assert_eq!(
            fill_free_places([&waiting, &[]], [5, 0], 2, false)[0]
                .group_ids()
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(
            new_match(&waiting, &[group(3, 1)], 1, 10, false, false)
                .map(|picked| picked[0].group_ids().collect::<Vec<_>>()),
            Some(vec![2]),
            "a new battleground has no number to ask for"
        );
    }

    #[test]
    fn a_zero_in_the_last_wait_slot_hides_the_average_until_overwritten() {
        let (mut samples, mut next) = (vec![1000; WAIT_SAMPLES - 1], (WAIT_SAMPLES - 1) as u8);
        record_wait(&mut samples, &mut next, 0);
        assert_eq!(average_wait_ms(&samples), 0);
        for _ in 1..WAIT_SAMPLES {
            record_wait(&mut samples, &mut next, 1000);
        }
        assert_eq!(average_wait_ms(&samples), 0);
        record_wait(&mut samples, &mut next, 1000);
        record_wait(&mut samples, &mut next, 0);
        assert_eq!(average_wait_ms(&samples), 900);
    }

    #[test]
    fn the_average_wait_is_unknown_until_ten_characters_were_invited() {
        let (mut samples, mut next) = (Vec::new(), 0);
        for wait in 1..=9 {
            record_wait(&mut samples, &mut next, wait * 1000);
        }
        assert_eq!(average_wait_ms(&samples), 0);
        record_wait(&mut samples, &mut next, 10_000);
        assert_eq!(average_wait_ms(&samples), 5500);
        record_wait(&mut samples, &mut next, 11_000);
        assert_eq!(
            average_wait_ms(&samples),
            6500,
            "the oldest wait leaves the ring"
        );
    }

    #[test]
    fn a_banner_claims_assaults_and_defends_as_vmangos_clicks_it() {
        use arathi::{click, Click, NodeState};
        use NodeState::{Contested, Neutral, Occupied};
        let (alliance, horde) = (Side::Alliance, Side::Horde);
        assert_eq!(
            click(Neutral, Neutral, horde),
            Some((Click::Claimed, Contested(horde)))
        );
        assert_eq!(
            click(Contested(horde), Neutral, horde),
            None,
            "its own banner"
        );
        assert_eq!(
            click(Contested(horde), Neutral, alliance),
            Some((Click::Assaulted, Contested(alliance))),
            "a node nobody held yet is assaulted, not defended"
        );
        assert_eq!(
            click(Occupied(horde), Contested(horde), alliance),
            Some((Click::Assaulted, Contested(alliance)))
        );
        assert_eq!(
            click(Contested(alliance), Occupied(horde), horde),
            Some((Click::Defended, Occupied(horde)))
        );
        assert_eq!(
            click(Occupied(alliance), Contested(alliance), alliance),
            None
        );
    }

    #[test]
    fn each_node_state_has_its_wire_byte_and_map_icon() {
        use arathi::NodeState;
        let states = [
            NodeState::Neutral,
            NodeState::Contested(Side::Alliance),
            NodeState::Contested(Side::Horde),
            NodeState::Occupied(Side::Alliance),
            NodeState::Occupied(Side::Horde),
        ];
        for (wire, state) in states.into_iter().enumerate() {
            assert_eq!(state.wire(), wire as u8);
            assert_eq!(NodeState::from_wire(wire as u8), state);
        }
        let offsets: Vec<u32> = states.iter().map(|state| state.state_offset()).collect();
        assert_eq!(offsets, [0, 2, 3, 0, 1], "vmangos plusArray");
    }

    #[test]
    fn arathi_holiday_pays_reputation_every_150_and_honor_every_200_resources() {
        let mut gathering = arathi::Gathering {
            holiday: true,
            ..Default::default()
        };
        for resources in (10..=600).step_by(10) {
            let earned = gathering.advance(1, 12_001).unwrap();
            assert_eq!(earned.reputation, resources % 150 == 0);
            assert_eq!(earned.honor, resources % 200 == 0);
        }
    }

    #[test]
    fn resources_tick_by_the_count_of_occupied_nodes() {
        use arathi::Gathering;
        for (occupied, interval) in [(1, 12_000), (2, 9000), (3, 6000), (4, 3000), (5, 1000)] {
            let mut gathering = Gathering::default();
            assert_eq!(gathering.advance(occupied, interval), None);
            assert!(gathering.advance(occupied, 1).is_some());
            assert_eq!(gathering.resources, if occupied == 5 { 30 } else { 10 });
            assert_eq!(gathering.elapsed_ms, 1);
        }

        let mut five = Gathering::default();
        assert_eq!(five.advance(5, 1000), None);
        let mut reputation = 0;
        let mut honor = 0;
        for _ in 0..11 {
            let earned = five.advance(5, 1000).unwrap();
            reputation += u32::from(earned.reputation);
            honor += u32::from(earned.honor);
        }
        assert_eq!(five.resources, 330);
        assert_eq!((reputation, honor), (1, 1), "200 and 330 resources");
        assert_eq!(five.reputation_resources, 130);
        assert_eq!(five.honor_resources, 0);

        let mut none = Gathering::default();
        assert_eq!(none.advance(0, 5000), None);
        assert_eq!(none.elapsed_ms, 0, "no node, no time counted");
    }

    #[test]
    fn time_saved_toward_a_slow_tick_pays_out_when_more_nodes_are_held() {
        let mut gathering = arathi::Gathering::default();
        assert_eq!(gathering.advance(1, 11_000), None);
        assert!(gathering.advance(5, 1000).is_some());
        assert_eq!(gathering.resources, 30);
        assert_eq!(gathering.elapsed_ms, 11_000);
        assert!(gathering.advance(2, 1).is_some());
        assert_eq!(gathering.resources, 40);
        assert_eq!(gathering.elapsed_ms, 2001);
    }

    #[test]
    fn a_delayed_update_pays_one_resource_tick_and_keeps_the_rest() {
        let mut gathering = arathi::Gathering::default();
        assert!(gathering.advance(1, 36_000).is_some());
        assert_eq!(gathering.resources, 10);
        assert_eq!(gathering.elapsed_ms, 24_000);
        assert!(gathering.advance(1, 1).is_some());
        assert_eq!(gathering.resources, 20);
        assert_eq!(gathering.elapsed_ms, 12_001);
    }

    #[test]
    fn resources_stop_at_two_thousand() {
        let mut nearly = arathi::Gathering {
            resources: 1990,
            ..Default::default()
        };
        assert!(nearly.advance(5, 10_000).is_some());
        assert_eq!(nearly.resources, arathi::MAX_RESOURCES);
        assert_eq!(nearly.advance(5, 1000), None, "no tick after the end");
    }

    #[test]
    fn a_flag_shows_taken_dropped_or_home() {
        use warsong::FlagState;
        assert_eq!(FlagState::OnGround.taken_state(), -1);
        assert_eq!(FlagState::OnPlayer.taken_state(), 1);
        assert_eq!(FlagState::WaitRespawn.taken_state(), 0);
        assert_eq!(FlagState::OnPlayer.carrier_state(), 2);
        assert_eq!(FlagState::OnGround.carrier_state(), 1);
        for state in [
            FlagState::OnBase,
            FlagState::WaitRespawn,
            FlagState::OnPlayer,
            FlagState::OnGround,
        ] {
            assert_eq!(FlagState::from_wire(state.wire()), state);
        }
    }
}
