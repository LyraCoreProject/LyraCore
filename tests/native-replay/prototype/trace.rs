use crate::{Serialize, bsatn};
use std::cell::RefCell;

type Effect = (String, String, Vec<u8>);

thread_local! {
    static TRACE: RefCell<Vec<Effect>> = const { RefCell::new(Vec::new()) };
}

pub fn record<T: Serialize>(op: &str, name: &str, value: &T) {
    TRACE.with_borrow_mut(|t| t.push((op.into(), name.into(), bsatn::to_vec(value).unwrap())));
}

pub fn take() -> Vec<u8> {
    TRACE.with_borrow_mut(|t| bsatn::to_vec(&std::mem::take(t)).unwrap())
}
