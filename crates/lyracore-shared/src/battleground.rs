//! Battleground rules that need no Shard, as vmangos `BattleGroundMgr.cpp` and `BattleGround.cpp`.

use crate::faction::{team_for_race, TEAM_ALLIANCE, TEAM_HORDE};

// vmangos `BattleGroundTypeId`, which `battleground_template.id` and `battlemaster_entry` store.
pub const ALTERAC_VALLEY: u8 = 1;
pub const WARSONG_GULCH: u8 = 2;
pub const ARATHI_BASIN: u8 = 3;

pub const WARSONG_GULCH_MAP: u32 = 489;

pub const IMPORT_FAMILY: &str = "battlegrounds";

pub const fn map_of(kind: u8) -> Option<u32> {
    match kind {
        ALTERAC_VALLEY => Some(30),
        WARSONG_GULCH => Some(WARSONG_GULCH_MAP),
        ARATHI_BASIN => Some(529),
        _ => None,
    }
}

pub const fn kind_of_map(map_id: u32) -> Option<u8> {
    match map_id {
        30 => Some(ALTERAC_VALLEY),
        WARSONG_GULCH_MAP => Some(WARSONG_GULCH),
        529 => Some(ARATHI_BASIN),
        _ => None,
    }
}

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
    pub groups: Vec<u64>,
    pub players: u32,
}

impl Selected {
    /// vmangos `SelectionPool::AddGroup`. Returns whether the caller should offer the next entry.
    fn offer(&mut self, group: &QueuedGroup, wanted: u32, client_instance: u32) -> bool {
        let fits_instance = group.wanted_instance == 0 || group.wanted_instance == client_instance;
        if fits_instance && wanted >= self.players + group.size {
            self.groups.push(group.id);
            self.players += group.size;
            return true;
        }
        self.players < wanted
    }
}

/// vmangos `FillPlayersToBg`, invitation type 0: one side's entries in join order fill `free`.
pub fn fill_free_places(waiting: &[QueuedGroup], free: u32, client_instance: u32) -> Selected {
    let mut selected = Selected::default();
    for group in waiting {
        if !selected.offer(group, free, client_instance) {
            break;
        }
    }
    selected
}

fn pick(waiting: &[QueuedGroup], min: u32, max: u32, least_size: u32) -> Selected {
    let mut selected = Selected::default();
    for group in waiting.iter().filter(|group| group.size >= least_size) {
        selected.offer(group, max, 0);
        if selected.players >= min {
            break;
        }
    }
    selected
}

/// vmangos `CheckPremadeMatch`, then `CheckNormalMatch`: Alliance first, `None` below `min` a side.
pub fn new_match(
    alliance: &[QueuedGroup],
    horde: &[QueuedGroup],
    min: u32,
    max: u32,
) -> Option<[Selected; 2]> {
    [PREMADE_MIN_SIZE, 0].into_iter().find_map(|least_size| {
        let sides = [
            pick(alliance, min, max, least_size),
            pick(horde, min, max, least_size),
        ];
        sides
            .iter()
            .all(|side| side.players >= min)
            .then_some(sides)
    })
}

/// The average of the last `WAIT_SAMPLES` waits in ms, or 0 until that many are known.
pub fn average_wait_ms(samples: &[u32]) -> u32 {
    if samples.len() < WAIT_SAMPLES {
        return 0;
    }
    let sum: u64 = samples.iter().map(|sample| u64::from(*sample)).sum();
    (sum / samples.len() as u64) as u32
}

/// Records one wait in the ring of the last `WAIT_SAMPLES`; `next` is the slot it replaces.
pub fn record_wait(samples: &mut Vec<u32>, next: &mut u8, wait_ms: u32) {
    // vmangos reads a zero sample as missing, so a recorded wait is at least 1 ms.
    let wait_ms = wait_ms.max(1);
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
    fn a_match_needs_the_minimum_on_both_sides() {
        let alliance = [group(1, 1), group(2, 1), group(3, 1), group(4, 1)];
        let horde = [group(5, 1), group(6, 1), group(7, 1)];
        assert_eq!(new_match(&alliance, &horde, 4, 10), None);
        let horde = [
            group(5, 1),
            group(6, 1),
            group(7, 1),
            group(8, 1),
            group(9, 1),
        ];
        let picked = new_match(&alliance, &horde, 4, 10).expect("both sides hold four");
        assert_eq!(picked[0].groups, [1, 2, 3, 4]);
        assert_eq!(
            picked[1].groups,
            [5, 6, 7, 8],
            "selection stops at the minimum"
        );
    }

    #[test]
    fn a_group_that_does_not_fit_is_passed_over_for_the_next_entry() {
        let alliance = [group(1, 3), group(2, 9), group(3, 1)];
        let horde = [group(4, 4)];
        let picked = new_match(&alliance, &horde, 4, 10).expect("three and one make four");
        assert_eq!(picked[0].groups, [1, 3]);
        assert_eq!(picked[0].players, 4);
    }

    #[test]
    fn two_premades_meet_before_the_entries_ahead_of_them() {
        let alliance = [group(1, 1), group(2, 6)];
        let horde = [group(3, 2), group(4, 7)];
        let picked = new_match(&alliance, &horde, 4, 10).expect("a premade on each side");
        assert_eq!(picked[0].groups, [2]);
        assert_eq!(picked[1].groups, [4]);
    }

    #[test]
    fn free_places_fill_in_join_order_and_stop_when_full() {
        let waiting = [group(1, 2), group(2, 3), group(3, 1), group(4, 1)];
        let filled = fill_free_places(&waiting, 3, 1);
        assert_eq!(filled.groups, [1, 3]);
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
        assert_eq!(fill_free_places(&waiting, 5, 1).groups, [2]);
        assert_eq!(fill_free_places(&waiting, 5, 2).groups, [1, 2]);
        assert_eq!(
            new_match(&waiting, &[group(3, 1)], 1, 10).map(|picked| picked[0].groups.clone()),
            Some(vec![2]),
            "a new battleground has no number to ask for"
        );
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
