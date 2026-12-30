//! What a move has to ask besides its own unit: docs/architecture.md#the-special-word.

#[cfg(feature = "conformance_test_fixture")]
mod probe;

use std::cell::RefCell;

use lyracore_shared::constants::speeds;
use rustc_hash::FxHashMap;
use spacetimedb::{ReducerContext, Table};

use crate::aoi::game_aoi_viewer;
use crate::breath::{game_breath_state, game_magma_state};
use crate::creatures::tick::game_creature_spline;
use crate::fatigue::game_fatigue_state;
use crate::game_world_entity;
use crate::gameobject::fishing::game_fishing_channel;
use crate::gameobject::game_trap_approach;
use crate::items::tables::{
    game_item_instance, game_item_set_bonus, game_item_set_item, ItemInstance,
};
use crate::native::{game_native_player, NativePlayer};
use crate::pvp::game_pvp_flag_timer;
use crate::quest::channel::game_quest_channel;
use crate::spell::charm::game_charm;
use crate::spell::knock_back::game_knock_back_flight;
use crate::spell::spellbook::game_player_spell;
use crate::spell::tables::{game_aura, game_ground_area, game_pending_cast, Aura};
use crate::spell::{game_channel_delay, game_triggered_channel};
use crate::summoning_ritual::game_summoning_ritual_participant;
use crate::taxi::game_active_taxi_flight;
use crate::trade::game_trade_session;
use crate::transport::{game_elevator_passenger, game_transport_passenger};

pub(crate) const TAXI: u32 = 1;
pub(crate) const CHARM: u32 = 1 << 1;
const ELEVATOR: u32 = 1 << 2;
const SHIP: u32 = 1 << 3;
pub(crate) const PASSENGER: u32 = ELEVATOR | SHIP;
pub(crate) const KNOCK_BACK: u32 = 1 << 4;
pub(crate) const TRADE: u32 = 1 << 5;
const BREATH: u32 = 1 << 6;
const MAGMA: u32 = 1 << 7;
/// What drains or burns in a liquid.
pub(crate) const LIQUID: u32 = BREATH | MAGMA;
pub(crate) const FATIGUE: u32 = 1 << 8;
pub(crate) const LOOT: u32 = 1 << 9;
pub(crate) const LEG: u32 = 1 << 10;
/// A unit with this owner.
pub(crate) const PET: u32 = 1 << 11;
pub(crate) const OUTDOOR_PASSIVE: u32 = OUTDOOR_SPELL | OUTDOOR_SET;
pub(crate) const OUTDOOR_SPELL: u32 = 1 << 12;
/// A viewer that looks from this Character.
pub(crate) const CAMERA: u32 = 1 << 13;
/// An Aura on the Character that can answer a move.
pub(crate) const AURA: u32 = 1 << 14;
/// An Aura that the Character channels.
const CHANNEL_AURA: u32 = 1 << 15;
const CHANNEL_DELAY: u32 = 1 << 16;
const TRIGGERED_CHANNEL: u32 = 1 << 17;
const GROUND_AREA: u32 = 1 << 18;
const QUEST_CHANNEL: u32 = 1 << 19;
const FISHING: u32 = 1 << 20;
const RITUAL: u32 = 1 << 21;
const CAST: u32 = 1 << 22;
/// An Item of a set that can give such a passive.
pub(crate) const OUTDOOR_SET: u32 = 1 << 23;
/// A pending check of the traps near.
pub(crate) const TRAP: u32 = 1 << 24;
/// A row that says whether a zone holds the PvP Flag.
pub(crate) const PVP_TIMER: u32 = 1 << 25;
/// For [`run_speed`]. Nothing holds this bit, and the tables only make it unsure.
const RUN_SPEED: u32 = 1 << 26;
pub(crate) const CHANNELS: u32 = CHANNEL_AURA
    | CHANNEL_DELAY
    | TRIGGERED_CHANNEL
    | GROUND_AREA
    | QUEST_CHANNEL
    | FISHING
    | RITUAL
    | CAST;

struct Entry {
    bit: u32,
    /// Tells which Characters a write to the table is about.
    watch: fn(&ReducerContext) -> bool,
    holds: fn(&ReducerContext, u64) -> bool,
    /// Writes a row about a Character, to prove that `watch` tells of it.
    #[cfg(feature = "conformance_test_fixture")]
    probe: fn(&mut probe::Probe),
}

/// The rows are gone at the end of the call, so nothing else has to hear of them.
#[cfg(feature = "conformance_test_fixture")]
macro_rules! probe {
    ($($table:ident: $name:expr),+) => {
        |probe| {
            $(probe.row(probe.ctx.db.$table(), $name);)+
        }
    };
}

macro_rules! table {
    ($bit:ident, $table:ident.$key:ident) => {
        table!(
            $bit,
            $table,
            |row| [row.$key, 0],
            |ctx, guid| ctx.db.$table().$key().find_shared(guid).is_some(),
            |row, guid| row.$key = guid
        )
    };
    ($bit:ident, $table:ident, $of:expr, $holds:expr $(, $name:expr)+) => {
        Entry {
            bit: $bit,
            watch: |ctx| {
                ctx.db.$table().on_write(|before, after| {
                    let [before, after] = [before, after].map(|row| row.map($of));
                    if before != after || before.is_none() {
                        written($bit, before, after);
                    }
                })
            },
            holds: $holds,
            #[cfg(feature = "conformance_test_fixture")]
            probe: probe!($($table: $name),+),
        }
    };
}

const TABLES: &[Entry] = &[
    table!(TAXI, game_active_taxi_flight.character_guid),
    table!(ELEVATOR, game_elevator_passenger.character_guid),
    table!(SHIP, game_transport_passenger.character_guid),
    table!(KNOCK_BACK, game_knock_back_flight.character_guid),
    table!(BREATH, game_breath_state.entity_guid),
    table!(MAGMA, game_magma_state.entity_guid),
    table!(FATIGUE, game_fatigue_state.entity_guid),
    table!(LEG, game_creature_spline.guid),
    table!(CHANNEL_DELAY, game_channel_delay.caster_guid),
    table!(TRIGGERED_CHANNEL, game_triggered_channel.caster_guid),
    table!(QUEST_CHANNEL, game_quest_channel.caster),
    table!(FISHING, game_fishing_channel.owner_guid),
    table!(RITUAL, game_summoning_ritual_participant.character_guid),
    table!(TRAP, game_trap_approach.guid),
    table!(PVP_TIMER, game_pvp_flag_timer.character_guid),
    table!(
        CHARM,
        game_charm,
        |row| [row.charmer_guid, row.charmed_guid],
        |ctx, guid| {
            let charms = ctx.db.game_charm();
            charms.charmed_guid().find_shared(guid).is_some()
                || charms.by_charmer().filter(guid).next().is_some()
        },
        |row, guid| row.charmer_guid = guid,
        |row, guid| row.charmed_guid = guid
    ),
    table!(
        TRADE,
        game_trade_session,
        |row| [row.initiator_guid, row.target_guid],
        |ctx, guid| {
            let sessions = ctx.db.game_trade_session();
            sessions.by_initiator().filter(guid).next().is_some()
                || sessions.by_target().filter(guid).next().is_some()
        },
        |row, guid| row.initiator_guid = guid,
        |row, guid| row.target_guid = guid
    ),
    table!(
        LOOT,
        game_native_player,
        |row| [
            if row.open_loot == 0 {
                0
            } else {
                row.character_guid
            },
            0
        ],
        |ctx, guid| {
            let players = ctx.db.game_native_player();
            let player = players.character_guid().find_shared(guid);
            player.is_some_and(|player| player.open_loot != 0)
        },
        |row, guid| (row.character_guid, row.open_loot) = (guid, 1)
    ),
    table!(
        PET,
        game_world_entity,
        |row| [row.owner_guid, 0],
        |ctx, guid| {
            let units = ctx.db.game_world_entity();
            guid != 0 && units.by_owner_guid().filter(guid).shared().next().is_some()
        },
        |row, guid| row.owner_guid = guid
    ),
    table!(
        OUTDOOR_SPELL,
        game_player_spell,
        |row| [row.character_guid, 0],
        crate::mount::knows_outdoor_passive,
        |row, guid| row.character_guid = guid
    ),
    Entry {
        bit: OUTDOOR_SET,
        watch: |ctx| {
            let bonuses = ctx.db.game_item_set_bonus();
            let sets = ctx.db.game_item_set_item();
            let items = ctx.db.game_item_instance();
            bonuses.on_write(|_, _| written(OUTDOOR_SET, None, None))
                && sets.on_write(|_, _| written(OUTDOOR_SET, None, None))
                && items.on_write(|before, after| {
                    let owner = |item: &ItemInstance| [item.owner_guid, 0];
                    written(OUTDOOR_SET, before.map(owner), after.map(owner));
                })
        },
        holds: crate::mount::may_wear_outdoor_set,
        #[cfg(feature = "conformance_test_fixture")]
        probe: probe!(
            game_item_set_bonus: |_, _| (),
            game_item_set_item: |_, _| (),
            game_item_instance: |row, guid| row.owner_guid = guid
        ),
    },
    table!(
        CAMERA,
        game_aoi_viewer,
        |row| [row.focus, 0],
        |ctx, guid| {
            let viewers = ctx.db.game_aoi_viewer();
            guid != 0 && viewers.by_focus().filter(guid).next().is_some()
        },
        |row, guid| row.focus = guid
    ),
    table!(
        GROUND_AREA,
        game_ground_area,
        |row| [row.caster_guid, 0],
        |ctx, guid| {
            let areas = ctx.db.game_ground_area();
            areas.by_caster().filter(guid).next().is_some()
        },
        |row, guid| row.caster_guid = guid
    ),
    table!(
        CAST,
        game_pending_cast,
        |row| [row.caster_guid, 0],
        |ctx, guid| {
            ctx.db
                .game_pending_cast()
                .by_caster()
                .filter(guid)
                .next()
                .is_some()
        },
        |row, guid| row.caster_guid = guid
    ),
    Entry {
        bit: AURA,
        watch: |ctx| {
            ctx.db.game_aura().on_write(|before, after| {
                let units = |aura: &Aura| [aura.target_guid, aura.caster_guid];
                let [before, after] = [before, after].map(|aura| aura.map(units));
                written(AURA | CHANNEL_AURA | RUN_SPEED, before, after);
            })
        },
        holds: |ctx, guid| crate::spell::auras_on(ctx, guid).any(|aura| aura.answers_moves(ctx)),
        #[cfg(feature = "conformance_test_fixture")]
        probe: probe!(game_aura: |row, guid| row.target_guid = guid),
    },
    Entry {
        bit: CHANNEL_AURA,
        // The entry before this one tells of both.
        watch: |_| true,
        holds: |ctx, guid| crate::spell::channel_auras(ctx, guid).next().is_some(),
        #[cfg(feature = "conformance_test_fixture")]
        probe: probe!(game_aura: |row, guid| row.caster_guid = guid),
    },
    Entry {
        bit: RUN_SPEED,
        // The entry of the Auras tells of it as well.
        watch: |ctx| {
            ctx.db.game_native_player().on_write(|before, after| {
                let character = |player: &NativePlayer| [player.character_guid, 0];
                written(RUN_SPEED, before.map(character), after.map(character));
            })
        },
        holds: |_, _| false,
        #[cfg(feature = "conformance_test_fixture")]
        probe: probe!(
            game_native_player: |row, guid| row.character_guid = guid,
            game_aura: |row, guid| row.target_guid = guid
        ),
    },
];

/// What the tables said when the Character last asked them.
#[derive(Clone, Copy)]
struct Word {
    holds: u32,
    /// Bits of the tables that were written since.
    unsure: u32,
    run_speed: f32,
}

const UNKNOWN: Word = Word {
    holds: 0,
    unsure: u32::MAX,
    run_speed: 0.0,
};

thread_local! {
    static WORDS: RefCell<FxHashMap<u64, Word>> = RefCell::default();
}

/// The question must have no answer and no effect while no table of `bits` knows the unit.
pub(crate) fn ask<T: Answer>(
    ctx: &ReducerContext,
    guid: u64,
    bits: u32,
    question: impl FnOnce() -> T,
) -> T {
    if may_have(ctx, guid, bits) {
        return question();
    }
    #[cfg(all(feature = "conformance_test_fixture", not(target_arch = "wasm32")))]
    {
        let writes = spacetimedb::native::writes();
        let silent = question().is_nothing() && spacetimedb::native::writes() == writes;
        let holding = asked(ctx, guid, bits);
        assert!(
            silent && holding == 0,
            "SPECIAL WORD AUDIT: {guid} has {holding:#x} of {bits:#x}"
        );
    }
    T::default()
}

pub(crate) trait Answer: Default {
    #[allow(dead_code, reason = "only the audit of a fixture build asks")]
    fn is_nothing(&self) -> bool;
}

impl Answer for () {
    fn is_nothing(&self) -> bool {
        true
    }
}

impl Answer for bool {
    fn is_nothing(&self) -> bool {
        !self
    }
}

impl<T> Answer for Option<T> {
    fn is_nothing(&self) -> bool {
        self.is_none()
    }
}

/// Whether no table that a move has to ask knows the Character.
pub(crate) fn is_plain(ctx: &ReducerContext, guid: u64) -> bool {
    !may_have(ctx, guid, !(PVP_TIMER | RUN_SPEED))
}

/// How fast the client of the Character runs.
pub(crate) fn run_speed(ctx: &ReducerContext, guid: u64) -> f32 {
    let read = || crate::modifiers::effective_move_speed(ctx, guid, speeds::RUN);
    if !super::follows() || lyracore_shared::guid::high(guid) != 0 {
        return read();
    }
    let word = WORDS.with_borrow(|words| words.get(&guid).copied());
    let mut word = word.unwrap_or(UNKNOWN);
    if word.unsure & RUN_SPEED != 0 {
        word.run_speed = read();
        word.unsure &= !RUN_SPEED;
        WORDS.with_borrow_mut(|words| words.insert(guid, word));
    }
    crate::pass::audit("run speed", || word.run_speed, read);
    word.run_speed
}

/// `false` is certain. It is always `true` for other units than Characters, and in WASM.
fn may_have(ctx: &ReducerContext, guid: u64, bits: u32) -> bool {
    if !super::follows() || lyracore_shared::guid::high(guid) != 0 {
        return true;
    }
    let word = WORDS.with_borrow(|words| words.get(&guid).copied());
    let mut word = word.unwrap_or(UNKNOWN);
    let ask = word.unsure & bits;
    if ask != 0 {
        word.holds = word.holds & !ask | asked(ctx, guid, ask);
        word.unsure &= !ask;
        WORDS.with_borrow_mut(|words| words.insert(guid, word));
    }
    word.holds & bits != 0
}

fn asked(ctx: &ReducerContext, guid: u64, bits: u32) -> u32 {
    let tables = TABLES.iter().filter(|table| table.bit & bits != 0);
    let holding = tables.filter(|table| (table.holds)(ctx, guid));
    holding.fold(0, |word, table| word | table.bit)
}

pub(super) fn watch(ctx: &ReducerContext) -> bool {
    TABLES.iter().all(|table| (table.watch)(ctx))
}

/// The Characters that a row was about and is about now, or two `None` when any can be meant.
fn written(bits: u32, before: Option<[u64; 2]>, after: Option<[u64; 2]>) {
    WORDS.with_borrow_mut(|words| {
        if before.is_none() && after.is_none() {
            words.values_mut().for_each(|word| word.unsure |= bits);
        }
        for guid in before.into_iter().chain(after).flatten() {
            if let Some(word) = words.get_mut(&guid) {
                word.unsure |= bits;
            }
        }
    });
}

pub(super) fn forget(guid: u64) {
    WORDS.with_borrow_mut(|words| words.remove(&guid));
}

pub(crate) fn start_over() {
    WORDS.take();
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUID: u64 = 7;

    fn know(guid: u64) {
        let word = Word {
            unsure: 0,
            ..UNKNOWN
        };
        WORDS.with_borrow_mut(|words| words.insert(guid, word));
    }

    fn unsure(guid: u64) -> u32 {
        WORDS.with_borrow(|words| words[&guid].unsure)
    }

    #[test]
    fn a_bit_belongs_to_one_table() {
        let bits = TABLES.iter().fold(0, |bits, table| {
            assert_eq!(table.bit.count_ones(), 1);
            assert_eq!(bits & table.bit, 0, "{:#x} twice", table.bit);
            bits | table.bit
        });
        assert_eq!(bits & CHANNELS, CHANNELS);
    }

    #[test]
    fn a_written_row_makes_its_old_and_its_new_character_unsure() {
        [GUID, 8, 9].into_iter().for_each(know);
        written(TRADE, Some([GUID, 0]), Some([8, 0]));
        assert_eq!([GUID, 8, 9].map(unsure), [TRADE, TRADE, 0]);
    }

    #[test]
    fn a_write_that_names_no_row_makes_every_character_unsure() {
        [GUID, 8].into_iter().for_each(know);
        written(TAXI, None, None);
        assert_eq!([GUID, 8].map(unsure), [TAXI, TAXI]);
    }

    /// The spell of an Aura says whether the Aura answers a move.
    #[test]
    fn a_written_spell_leaves_no_word_of_any_character() {
        know(GUID);
        crate::spell::movement::forget(&ReducerContext::__dummy());
        assert!(WORDS.with_borrow(FxHashMap::is_empty));
    }
}
