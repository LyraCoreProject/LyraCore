//! Measures where the time of a move goes: each rung takes one more thing out of it. Never merge this.
//!
//! LADDER=warm:length:settle:digits sets the rung of each window of calls after the first `warm`.
//! The first `settle` calls of a window run as they are, so that the rows agree again.
//! LADDER_RECORD=FILE writes what each move decides, and LADDER_TAPE=FILE answers from it.
use std::cell::RefCell;
use std::io::Write;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::OnceLock;

use spacetimedb::sats::bsatn;
use spacetimedb::{ReducerContext, Table};

use crate::native::{game_native_packet, NativePacket};
use crate::{game_world_entity, WorldEntity};

pub(crate) const BEFORE: u8 = 1;
pub(crate) const AFTER: u8 = 2;
pub(crate) const TRAPS: u8 = 3;
pub(crate) const UNDERMAP: u8 = 4;
pub(crate) const REST: u8 = 5;
pub(crate) const AREA: u8 = 6;
pub(crate) const SUBJECT: u8 = 7;
pub(crate) const WAKE: u8 = 8;
pub(crate) const SIGHT: u8 = 9;
pub(crate) const PACKETS: u8 = 10;
pub(crate) const GRANTS: u8 = 11;
pub(crate) const HOOKS: u8 = 12;
pub(crate) const SAVED: u8 = 13;
pub(crate) const UNIT: u8 = 14;
pub(crate) const PACKET_ROWS: u8 = 15;
pub(crate) const READS: u8 = 16;
pub(crate) const NOTHING: u8 = 17;

static RUNG: AtomicU8 = AtomicU8::new(0);

/// Whether the move that runs now leaves this out.
#[inline(always)]
pub(crate) fn cut(what: u8) -> bool {
    RUNG.load(Relaxed) >= what
}

struct Plan {
    warm: u64,
    length: u64,
    settle: u64,
    rungs: Vec<u8>,
    record: bool,
}

fn plan() -> Option<&'static Plan> {
    static PLAN: OnceLock<Option<Plan>> = OnceLock::new();
    let read = || {
        let text = std::env::var("LADDER").ok()?;
        let parts: Vec<&str> = text.split(':').collect();
        let number = |at: usize| parts[at].parse().unwrap();
        let rung = |c: char| c.to_digit(36).unwrap() as u8;
        Some(Plan {
            warm: number(0),
            length: number(1),
            settle: number(2),
            rungs: parts[3].chars().map(rung).collect(),
            record: std::env::var("LADDER_RECORD").is_ok(),
        })
    };
    PLAN.get_or_init(read).as_ref()
}

/// What a move decided, as words: see [`note_mover`] for the first ones.
#[derive(Default)]
struct Notes {
    mover: [u64; 7],
    own_gone: Vec<[u64; 2]>,
    own_new: Vec<[u64; 2]>,
    subject_gone: Vec<u64>,
    subject_new: Vec<u64>,
    packets: Vec<Vec<u8>>,
}

#[derive(Default)]
struct State {
    calls: u64,
    at: usize,
    guid: u64,
    notes: Notes,
    out: Option<std::io::BufWriter<std::fs::File>>,
    tape: Vec<u8>,
    /// Where the answers of each call start. 0 for a round.
    starts: Vec<u32>,
    sent: Vec<u8>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with_borrow_mut(f)
}

pub(crate) fn round() {
    if plan().is_some() {
        with(|s| s.calls += 1);
    }
}

pub(crate) struct Move;

impl Drop for Move {
    fn drop(&mut self) {
        RUNG.store(0, Relaxed);
        if plan().is_some_and(|plan| plan.record) {
            with(State::write);
        }
    }
}

pub(crate) fn begin() -> Move {
    let Some(plan) = plan() else { return Move };
    with(|s| {
        let call = s.calls;
        s.calls += 1;
        if let (true, Some(file)) = (s.starts.is_empty(), std::env::var_os("LADDER_TAPE")) {
            s.load(&std::fs::read(file).unwrap());
        }
        let window = call.checked_sub(plan.warm).map(|n| (n / plan.length, n % plan.length));
        let rung = match window {
            Some((window, n)) if n >= plan.settle => {
                plan.rungs[window as usize % plan.rungs.len()].min(NOTHING)
            }
            _ => 0,
        };
        if rung > 0 {
            s.at = s.starts[call as usize] as usize;
            assert!(s.at > 0, "no answers for call {call}");
        }
        s.sent.clear();
        RUNG.store(rung, Relaxed);
    });
    Move
}

/// The move is about this unit.
pub(crate) fn moves(guid: u64) {
    if plan().is_some() {
        with(|s| s.guid = guid);
    }
}

pub(crate) fn mover_is(guid: u64) -> bool {
    with(|s| s.guid == guid)
}

fn records() -> bool {
    plan().is_some_and(|plan| plan.record) && with(|s| s.guid != 0)
}

impl State {
    fn write(&mut self) {
        let notes = std::mem::take(&mut self.notes);
        self.guid = 0;
        let out = self.out.get_or_insert_with(|| {
            let file = std::env::var_os("LADDER_RECORD").unwrap();
            std::io::BufWriter::new(std::fs::File::create(file).unwrap())
        });
        let mut words = vec![self.calls - 1, 0];
        words.extend(notes.mover);
        words.extend([
            notes.own_gone.len() as u64,
            notes.own_new.len() as u64,
            notes.subject_gone.len() as u64,
            notes.subject_new.len() as u64,
            notes.packets.len() as u64,
        ]);
        words.extend(notes.own_gone.into_iter().chain(notes.own_new).flatten());
        words.extend(notes.subject_gone.into_iter().chain(notes.subject_new));
        let bytes: usize = notes.packets.iter().map(|p| p.len() + 4).sum();
        words[1] = (words.len() * 8 + bytes) as u64;
        for word in words {
            out.write_all(&word.to_le_bytes()).unwrap();
        }
        for packet in notes.packets {
            out.write_all(&(packet.len() as u32).to_le_bytes()).unwrap();
            out.write_all(&packet).unwrap();
        }
    }

    fn load(&mut self, file: &[u8]) {
        self.tape = file.to_vec();
        let mut at = 0;
        while at < self.tape.len() {
            let (call, len) = (self.word(at) as usize, self.word(at + 8) as usize);
            self.starts.resize(self.starts.len().max(call + 1), 0);
            // The words of the mover start behind these two, so no start is 0.
            self.starts[call] = at as u32 + 16;
            at += len;
        }
    }

    fn word(&self, at: usize) -> u64 {
        u64::from_le_bytes(self.tape[at..at + 8].try_into().unwrap())
    }

    /// The word `n` of the answers for this move.
    fn answer(&self, n: usize) -> u64 {
        self.word(self.at + 8 * n)
    }

    fn counts(&self) -> [usize; 5] {
        std::array::from_fn(|i| self.answer(7 + i) as usize)
    }

    fn packets(&self) -> (usize, usize) {
        let [a, b, c, d, packets] = self.counts();
        (self.at + 8 * (12 + 2 * (a + b) + c + d), packets)
    }
}

pub(crate) fn flush() {
    with(|s| {
        if let Some(out) = &mut s.out {
            out.flush().unwrap();
        }
    });
}

/// What the place and the rest rules made of the mover.
pub(crate) fn note_mover(mover: &WorldEntity) {
    if !records() {
        return;
    }
    with(|s| {
        s.notes.mover[..6].copy_from_slice(&[
            mover.zone_id.into(),
            mover.xp.into(),
            mover.level.into(),
            mover.resting.into(),
            mover.unit_flags.into(),
            mover.player_flags.into(),
        ])
    });
}

pub(crate) fn rest_of(mover: &mut WorldEntity) {
    with(|s| {
        mover.resting = s.answer(3) != 0;
        mover.unit_flags = s.answer(4) as u32;
        mover.player_flags = s.answer(5) as u32;
    });
}

pub(crate) fn area_of(mover: &mut WorldEntity) {
    with(|s| {
        mover.zone_id = s.answer(0) as u32;
        mover.xp = s.answer(1) as u32;
        mover.level = s.answer(2) as u32;
    });
}

/// The mover's row of its eye was stored.
pub(crate) fn note_eye() {
    if records() {
        with(|s| s.notes.mover[6] = 1);
    }
}

pub(crate) fn eye_moves() -> bool {
    with(|s| s.answer(6) != 0)
}

pub(crate) fn note_own(viewer: u64, gone: Vec<[u64; 2]>, new: Vec<[u64; 2]>) {
    if records() && mover_is(viewer) {
        with(|s| {
            s.notes.own_gone.extend(gone);
            s.notes.own_new.extend(new);
        });
    }
}

pub(crate) fn note_subject(guid: u64, gone: Vec<u64>, new: Vec<u64>) {
    if records() && mover_is(guid) {
        with(|s| {
            s.notes.subject_gone.extend(gone);
            s.notes.subject_new.extend(new);
        });
    }
}

/// The subjects that the mover loses and gains.
pub(crate) fn own() -> [Vec<[u64; 2]>; 2] {
    with(|s| {
        let [gone, new, ..] = s.counts();
        let pair = |n: usize| [s.answer(12 + 2 * n), s.answer(13 + 2 * n)];
        [(0..gone).map(pair).collect(), (gone..gone + new).map(pair).collect()]
    })
}

/// The viewers that lose and gain the mover.
pub(crate) fn others() -> [Vec<u64>; 2] {
    with(|s| {
        let [a, b, gone, new, _] = s.counts();
        let one = |n: usize| s.answer(12 + 2 * (a + b) + n);
        [(0..gone).map(one).collect(), (gone..gone + new).map(one).collect()]
    })
}

/// Every packet that a move can send goes through here.
pub(crate) fn packet(ctx: &ReducerContext, packet: NativePacket) -> u64 {
    if cut(PACKETS) {
        return 0;
    }
    if records() {
        let bytes = bsatn::to_vec(&packet).unwrap();
        with(|s| s.notes.packets.push(bytes));
    }
    ctx.db.game_native_packet().insert_shared(packet).id
}

/// Sends the recorded packets as rows, or as bytes in one buffer.
pub(crate) fn send_recorded(ctx: &ReducerContext) {
    with(|s| {
        let (mut at, packets) = s.packets();
        let State { tape, sent, .. } = s;
        for _ in 0..packets {
            let len = u32::from_le_bytes(tape[at..at + 4].try_into().unwrap()) as usize;
            let bytes = &tape[at + 4..at + 4 + len];
            if cut(PACKET_ROWS) {
                sent.extend_from_slice(bytes);
            } else {
                let row = bsatn::from_slice::<NativePacket>(bytes).unwrap();
                ctx.db.game_native_packet().insert_shared(row);
            }
            at += 4 + len;
        }
    });
}

/// The write of the mover's row without what the rules do around it.
pub(crate) fn bare_update(ctx: &ReducerContext, mut mover: WorldEntity) -> WorldEntity {
    let units = ctx.db.game_world_entity();
    let saves = !cut(SAVED)
        && units
            .guid()
            .find_shared(mover.guid)
            .is_some_and(|old| crate::character::owned(&old) != crate::character::owned(&mover));
    mover.stamp_simulation();
    let mover = units.guid().update(mover);
    if saves {
        crate::character::checkpoint_entity(ctx, &mover);
    }
    mover
}
