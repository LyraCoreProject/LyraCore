//! Turns that wait for the next call. A turn changes only where a Character looks, so it needs no call
//! of its own. A World Session puts its turn here, and `Instance::invoke` hands all of them to the rules
//! inside the next call. They end with that call, unless it rolls back.

use parking_lot::Mutex;
use spacetimedb_lib::{ConnectionId, Identity, bsatn};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

static SHARDS: LazyLock<Mutex<HashMap<Identity, Arc<Turns>>>> = LazyLock::new(Default::default);

/// Where the last sample put the Character.
type Place = (f32, f32);

/// The connection, the MovementInfo, and the last sample before it if its player asks for the place too.
type Turn = (ConnectionId, Vec<u8>, Option<Place>);

#[derive(Default)]
pub struct Turns {
    /// Most calls find nothing here and take no lock.
    any: AtomicBool,
    list: Mutex<List>,
}

#[derive(Default)]
struct List {
    /// Oldest first.
    waiting: Vec<Turn>,
    /// The call that runs now has this many of them.
    handed_over: usize,
    /// These wait for the next call of their own player only.
    asked: Vec<Turn>,
    /// Who makes the call that runs now, if a turn waited before it.
    caller: Option<ConnectionId>,
}

/// Only the newest turn of a connection counts.
fn put(turns: &mut Vec<Turn>, from: usize, turn: Turn) {
    match turns[from..].iter_mut().find(|other| other.0 == turn.0) {
        Some(older) => *older = turn,
        None => turns.push(turn),
    }
}

impl Turns {
    /// They outlive a reload of the rules and a new writer.
    pub fn of(shard: Identity) -> Arc<Self> {
        SHARDS.lock().entry(shard).or_default().clone()
    }

    /// The next call, whoever makes it, brings the facing of this turn.
    pub fn wait(&self, connection: ConnectionId, movement_info: &[u8]) {
        let mut list = self.list.lock();
        let from = list.handed_over;
        put(
            &mut list.waiting,
            from,
            (connection, movement_info.to_vec(), None),
        );
        self.any.store(true, Ordering::Release);
    }

    /// The next call of this player brings its last turn again, with the place. Another call can
    /// have taken the facing already. The server can have moved the Character too, so the rules compare
    /// `sample` with the place that they know.
    pub fn ask(&self, connection: ConnectionId, movement_info: &[u8], sample: Place) {
        let mut list = self.list.lock();
        put(
            &mut list.asked,
            0,
            (connection, movement_info.to_vec(), Some(sample)),
        );
        self.any.store(true, Ordering::Release);
    }

    /// The arguments of `native_world_turns` before a call of `caller`, if it brings a turn.
    pub(super) fn hand_over(&self, caller: ConnectionId) -> Option<Vec<u8>> {
        if !self.any.load(Ordering::Acquire) {
            return None;
        }
        let mut list = self.list.lock();
        list.caller = Some(caller);
        list.handed_over = list.waiting.len();
        let own = list.asked.iter().filter(|turn| turn.0 == caller);
        let turns: Vec<&Turn> = list.waiting.iter().chain(own).collect();
        (!turns.is_empty()).then(|| bsatn::to_vec(&(turns,)).expect("turns are valid BSATN"))
    }

    /// The rules have what they were handed.
    pub(super) fn end(&self) {
        if self.any.load(Ordering::Acquire) {
            let mut list = self.list.lock();
            let handed_over = std::mem::take(&mut list.handed_over);
            let caller = list.caller.take();
            list.waiting.drain(..handed_over);
            list.asked.retain(|turn| Some(turn.0) != caller);
            let any = !list.waiting.is_empty() || !list.asked.is_empty();
            self.any.store(any, Ordering::Release);
        }
    }

    /// The call rolled back, so the next one gets its turns again.
    pub(super) fn keep(&self) {
        if self.any.load(Ordering::Acquire) {
            let mut list = self.list.lock();
            (list.handed_over, list.caller) = (0, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: ConnectionId = ConnectionId::from_u128(1);
    const TWO: ConnectionId = ConnectionId::from_u128(2);
    const SAMPLE: Place = (3., 4.);

    fn handed(turns: &Turns, caller: ConnectionId) -> Vec<Turn> {
        let args = turns.hand_over(caller);
        args.map_or_else(Vec::new, |args| {
            let (turns,): (Vec<Turn>,) = bsatn::from_slice(&args).unwrap();
            turns
        })
    }

    #[test]
    fn a_call_gets_the_newest_turn_of_each_connection_once() {
        let turns = Turns::default();
        assert_eq!(handed(&turns, TWO), []);
        turns.wait(ONE, &[1]);
        turns.wait(TWO, &[2]);
        turns.wait(ONE, &[3]);
        let both = [(ONE, vec![3], None), (TWO, vec![2], None)];
        assert_eq!(handed(&turns, TWO), both);
        turns.end();
        assert_eq!(handed(&turns, TWO), []);
    }

    #[test]
    fn a_turn_during_a_call_waits_for_the_one_after_it() {
        let turns = Turns::default();
        turns.wait(ONE, &[1]);
        handed(&turns, TWO);
        turns.wait(ONE, &[2]);
        turns.end();
        assert_eq!(handed(&turns, TWO), [(ONE, vec![2], None)]);
    }

    #[test]
    fn a_call_that_rolls_back_leaves_its_turns_to_the_next_one() {
        let turns = Turns::default();
        turns.wait(ONE, &[1]);
        turns.ask(TWO, &[4], SAMPLE);
        handed(&turns, TWO);
        turns.wait(TWO, &[2]);
        turns.keep();
        turns.wait(ONE, &[3]);
        let all = [
            (ONE, vec![3], None),
            (TWO, vec![2], None),
            (TWO, vec![4], Some(SAMPLE)),
        ];
        assert_eq!(handed(&turns, TWO), all);
    }

    #[test]
    fn a_turn_that_its_player_asks_for_waits_for_a_call_of_that_player() {
        let turns = Turns::default();
        turns.wait(ONE, &[1]);
        turns.ask(ONE, &[1], SAMPLE);
        assert_eq!(handed(&turns, TWO), [(ONE, vec![1], None)]);
        turns.end();
        assert!(turns.hand_over(TWO).is_none());
        turns.end();
        turns.ask(ONE, &[2], SAMPLE);
        assert_eq!(handed(&turns, ONE), [(ONE, vec![2], Some(SAMPLE))]);
        turns.end();
        assert!(turns.hand_over(ONE).is_none());
        // The call of another one runs while the player asks.
        assert!(turns.hand_over(TWO).is_none());
        turns.ask(ONE, &[3], SAMPLE);
        turns.end();
        assert_eq!(handed(&turns, ONE), [(ONE, vec![3], Some(SAMPLE))]);
    }

    #[test]
    fn each_shard_has_its_own_turns() {
        let [first, second] = [21, 22].map(|byte| Identity::from_byte_array([byte; 32]));
        Turns::of(first).wait(ONE, &[1]);
        assert_eq!(handed(&Turns::of(second), ONE), []);
        assert_eq!(handed(&Turns::of(first), TWO), [(ONE, vec![1], None)]);
    }
}
