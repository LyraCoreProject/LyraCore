//! What one Account and one address may ask of the Realm. `docs/lan-play.md` explains the limits.
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// The original client sends 1,000 requests in one frame when an addon looks up 1,000 Items.
const REQUEST_BURST: u32 = 3_000;
const REQUESTS_PER_SECOND: u32 = 200;
const MOVEMENT_BURST: u32 = 400;
const MOVEMENT_PER_SECOND: u32 = 200;
/// A World Session may take this much of the Module's one writer at once, then one part in four.
const MODULE_TIME_BURST: Duration = Duration::from_secs(2);
const MODULE_TIME_PARTS: u32 = 4;
const LOGON_BURST: u32 = 30;
const LOGON_REQUESTS_PER_SECOND: u32 = 2;
/// Above a full raid behind one router or VPN address, with some links that were lost.
const ADDRESS_CONNECTIONS: u32 = 100;
const ADDRESS_OPENINGS_PER_SECOND: u32 = 5;
const REPORT_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Limit {
    Requests,
    Movement,
    ModuleTime,
}

impl std::fmt::Display for Limit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Requests => write!(formatter, "request limit"),
            Self::Movement => write!(formatter, "movement limit"),
            Self::ModuleTime => write!(formatter, "Module time limit"),
        }
    }
}

/// An allowance that refills with time. A cost is the time that its refill takes.
struct Budget {
    burst: Duration,
    refilled_at: Instant,
    reported_at: Option<Instant>,
}

impl Budget {
    fn new(burst: Duration, now: Instant) -> Self {
        Self {
            burst,
            refilled_at: now,
            reported_at: None,
        }
    }

    fn of(count: u32, per_second: u32, now: Instant) -> Self {
        Self::new(refill(per_second) * count, now)
    }

    fn charge(&mut self, cost: Duration, now: Instant) {
        self.refilled_at = self.refilled_at.max(now) + cost;
    }

    /// How long until the burst covers what was charged.
    fn wait(&self, now: Instant) -> Duration {
        self.refilled_at
            .saturating_duration_since(now)
            .saturating_sub(self.burst)
    }

    fn report_due(&self, now: Instant) -> bool {
        self.reported_at
            .is_none_or(|at| now.duration_since(at) >= REPORT_INTERVAL)
    }

    /// Whether a new Budget would be the same.
    fn unused(&self, now: Instant) -> bool {
        self.refilled_at <= now && self.report_due(now)
    }

    /// Whether to write a log line: once each `REPORT_INTERVAL`.
    fn report(&mut self, now: Instant) -> bool {
        let due = self.report_due(now);
        if due {
            self.reported_at = Some(now);
        }
        due
    }
}

fn refill(per_second: u32) -> Duration {
    Duration::from_secs(1) / per_second
}

/// The wait before the Host may handle a packet, and the limits that need a log line.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Slowdown {
    pub wait: Duration,
    pub report: Vec<Limit>,
}

pub(super) struct Allowance {
    requests: Budget,
    request_refill: Duration,
    movement: Budget,
    module_time: Budget,
}

impl Allowance {
    fn world(now: Instant) -> Self {
        Self::new(REQUEST_BURST, REQUESTS_PER_SECOND, now)
    }

    pub(super) fn logon(now: Instant) -> Self {
        Self::new(LOGON_BURST, LOGON_REQUESTS_PER_SECOND, now)
    }

    fn new(burst: u32, per_second: u32, now: Instant) -> Self {
        Self {
            requests: Budget::of(burst, per_second, now),
            request_refill: refill(per_second),
            movement: Budget::of(MOVEMENT_BURST, MOVEMENT_PER_SECOND, now),
            module_time: Budget::new(MODULE_TIME_BURST * MODULE_TIME_PARTS, now),
        }
    }

    pub(super) fn receive(&mut self, movement: bool, now: Instant) -> Slowdown {
        let (limit, budget, cost) = if movement {
            (
                Limit::Movement,
                &mut self.movement,
                refill(MOVEMENT_PER_SECOND),
            )
        } else {
            (Limit::Requests, &mut self.requests, self.request_refill)
        };
        budget.charge(cost, now);
        let mut slowdown = Slowdown::default();
        for (limit, budget) in [(limit, budget), (Limit::ModuleTime, &mut self.module_time)] {
            let wait = budget.wait(now);
            if !wait.is_zero() && budget.report(now) {
                slowdown.report.push(limit);
            }
            slowdown.wait = slowdown.wait.max(wait);
        }
        slowdown
    }

    /// One request costs at most the burst: `time` is elapsed time, which a stalled machine makes long.
    pub(super) fn used_module(&mut self, time: Duration, now: Instant) {
        let cost = time.min(MODULE_TIME_BURST) * MODULE_TIME_PARTS;
        self.module_time.charge(cost, now);
    }

    fn unused(&self, now: Instant) -> bool {
        [&self.requests, &self.movement, &self.module_time]
            .iter()
            .all(|budget| budget.unused(now))
    }
}

/// An Account's Allowance, which its next World Session takes over.
#[derive(Clone)]
pub(super) struct SharedAllowance(Arc<Mutex<Allowance>>);

impl SharedAllowance {
    pub(super) fn lock(&self) -> MutexGuard<'_, Allowance> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Default)]
pub(super) struct Accounts(Mutex<HashMap<String, SharedAllowance>>);

impl Accounts {
    pub(super) fn allowance(&self, username: &str, now: Instant) -> SharedAllowance {
        let mut accounts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        accounts.retain(|_, allowance| {
            Arc::strong_count(&allowance.0) > 1 || !allowance.lock().unused(now)
        });
        accounts
            .entry(username.to_owned())
            .or_insert_with(|| SharedAllowance(Arc::new(Mutex::new(Allowance::world(now)))))
            .clone()
    }
}

struct Address {
    slots: Arc<Semaphore>,
    openings: Budget,
}

pub(super) enum Entry {
    /// The connection keeps the slot, which is None on loopback.
    Open(Option<OwnedSemaphorePermit>),
    Refused,
}

pub(super) struct Opening {
    pub entry: Entry,
    /// How long to wait before the Host handles the connection.
    pub wait: Duration,
    /// Whether the address needs a log line.
    pub report: bool,
}

/// The connections of each address to one listener. Loopback has no limit, for load tests.
#[derive(Default)]
pub(super) struct Addresses(HashMap<IpAddr, Address>);

impl Addresses {
    pub(super) fn open(&mut self, address: IpAddr, now: Instant) -> Opening {
        let address = address.to_canonical();
        if address.is_loopback() {
            return Opening {
                entry: Entry::Open(None),
                wait: Duration::ZERO,
                report: false,
            };
        }
        self.0.retain(|_, address| {
            address.slots.available_permits() < ADDRESS_CONNECTIONS as usize
                || !address.openings.unused(now)
        });
        let Address { slots, openings } = self.0.entry(address).or_insert_with(|| Address {
            slots: Arc::new(Semaphore::new(ADDRESS_CONNECTIONS as usize)),
            openings: Budget::of(ADDRESS_CONNECTIONS, ADDRESS_OPENINGS_PER_SECOND, now),
        });
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            return Opening {
                entry: Entry::Refused,
                wait: Duration::ZERO,
                report: openings.report(now),
            };
        };
        openings.charge(refill(ADDRESS_OPENINGS_PER_SECOND), now);
        let wait = openings.wait(now);
        Opening {
            entry: Entry::Open(Some(slot)),
            wait,
            report: !wait.is_zero() && openings.report(now),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAN: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 168, 1, 20));

    fn waits(allowance: &mut Allowance, movement: bool, count: u32, now: Instant) -> Duration {
        (0..count)
            .map(|_| allowance.receive(movement, now).wait)
            .max()
            .unwrap_or_default()
    }

    fn accepted(opening: Opening) -> (Duration, Option<OwnedSemaphorePermit>) {
        match opening.entry {
            Entry::Open(slot) => (opening.wait, slot),
            Entry::Refused => panic!("the address was refused"),
        }
    }

    #[test]
    fn an_addon_that_looks_up_a_thousand_items_is_not_slowed() {
        let now = Instant::now();
        assert_eq!(
            waits(&mut Allowance::world(now), false, 1_000, now),
            Duration::ZERO
        );
    }

    #[test]
    fn a_flood_is_slowed_to_the_rate_that_the_budget_refills() {
        let start = Instant::now();
        let mut allowance = Allowance::world(start);
        let mut now = start;
        for _ in 0..5_000 {
            now += allowance.receive(false, now).wait;
        }
        assert_eq!(now - start, Duration::from_secs(10));
    }

    #[test]
    fn requests_do_not_use_the_movement_budget() {
        let now = Instant::now();
        let mut allowance = Allowance::world(now);
        assert!(!waits(&mut allowance, false, 3_001, now).is_zero());
        assert_eq!(waits(&mut allowance, true, 400, now), Duration::ZERO);
        assert!(!allowance.receive(true, now).wait.is_zero());
    }

    #[test]
    fn module_time_above_the_burst_costs_four_times_as_long() {
        let now = Instant::now();
        let mut allowance = Allowance::world(now);
        allowance.used_module(Duration::from_secs(2), now);
        assert_eq!(allowance.receive(false, now), Slowdown::default());
        allowance.used_module(Duration::from_millis(100), now);
        assert_eq!(
            allowance.receive(true, now),
            Slowdown {
                wait: Duration::from_millis(400),
                report: vec![Limit::ModuleTime]
            }
        );
    }

    #[test]
    fn one_very_long_request_does_not_silence_a_player() {
        let now = Instant::now();
        let mut allowance = Allowance::world(now);
        allowance.used_module(MODULE_TIME_BURST, now);
        allowance.used_module(Duration::from_secs(3_600), now);
        let wait = allowance.receive(false, now).wait;
        assert_eq!(wait, Duration::from_secs(8));
        assert!(wait < crate::native_world::SILENCE_LIMIT);
    }

    #[test]
    fn a_limit_is_reported_once_a_minute() {
        let start = Instant::now();
        let mut allowance = Allowance::world(start);
        waits(&mut allowance, false, 3_000, start);
        assert_eq!(allowance.receive(false, start).report, [Limit::Requests]);
        assert!(allowance.receive(false, start).report.is_empty());
        let later = start + Duration::from_secs(61);
        waits(&mut allowance, false, 3_000, later);
        assert_eq!(allowance.receive(false, later).report, [Limit::Requests]);
    }

    #[test]
    fn a_new_world_session_takes_over_what_its_account_used() {
        let now = Instant::now();
        let accounts = Accounts::default();
        waits(
            &mut accounts.allowance("ONE", now).lock(),
            false,
            3_000,
            now,
        );
        assert_eq!(
            accounts
                .allowance("TWO", now)
                .lock()
                .receive(false, now)
                .wait,
            Duration::ZERO
        );
        assert!(!accounts
            .allowance("ONE", now)
            .lock()
            .receive(false, now)
            .wait
            .is_zero());
        let later = now + Duration::from_secs(120);
        accounts.allowance("TWO", later);
        assert_eq!(accounts.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn an_address_holds_a_bounded_number_of_connections() {
        let now = Instant::now();
        let mut addresses = Addresses::default();
        let mut slots: Vec<_> = (0..100)
            .map(|_| accepted(addresses.open(LAN, now)))
            .collect();
        assert!(slots
            .iter()
            .all(|(wait, slot)| wait.is_zero() && slot.is_some()));
        for report in [true, false] {
            let refused = addresses.open(LAN, now);
            assert!(matches!(refused.entry, Entry::Refused));
            assert_eq!(refused.report, report);
        }
        let neighbour = "192.168.1.21".parse().unwrap();
        assert!(accepted(addresses.open(neighbour, now)).0.is_zero());
        slots.pop();
        let mapped = "::ffff:192.168.1.20".parse().unwrap();
        let (wait, _slot) = accepted(addresses.open(mapped, now));
        assert_eq!(wait, Duration::from_millis(200));
    }

    #[test]
    fn loopback_has_no_limit() {
        let now = Instant::now();
        let mut addresses = Addresses::default();
        for _ in 0..1_000 {
            let (wait, slot) = accepted(addresses.open("127.0.0.1".parse().unwrap(), now));
            assert!(wait.is_zero() && slot.is_none());
        }
    }

    #[test]
    fn an_address_that_left_is_forgotten() {
        let now = Instant::now();
        let mut addresses = Addresses::default();
        drop(addresses.open(LAN, now));
        addresses.open(
            "192.168.1.21".parse().unwrap(),
            now + Duration::from_secs(1),
        );
        assert_eq!(addresses.0.len(), 1);
    }
}
