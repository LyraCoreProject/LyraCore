//! Dotted spans sample one call in 64 and stay out of the top-level duration sum.
use std::cell::RefCell;
use std::collections::BTreeMap;

use super::PassTimer;

thread_local! {
    static IDLE: RefCell<Option<BTreeMap<&'static str, u32>>> = const { RefCell::new(None) };
}

pub(super) fn idle<T>(enabled: bool, run: impl FnOnce() -> T) -> T {
    if !enabled {
        return run();
    }
    IDLE.replace(Some(BTreeMap::new()));
    let result = run();
    let counts = IDLE.take().unwrap_or_default();
    spacetimedb::log::info!("tick_creatures idle calls: {counts:?}");
    result
}

pub(crate) fn end(_timer: Option<PassTimer>) {}

pub(crate) fn span(name: &'static str) -> Option<PassTimer> {
    IDLE.with_borrow_mut(|counts| {
        let count = counts.as_mut()?.entry(name).or_default();
        let sample = count.is_multiple_of(64);
        *count += 1;
        sample.then(|| PassTimer::start(name))
    })
}

#[derive(Default, Debug)]
pub(super) struct Chase {
    pub attempts: u32,
    pub failures: u32,
    pub expansions: u32,
}
