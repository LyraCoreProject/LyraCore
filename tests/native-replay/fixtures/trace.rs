use crate::{Serialize, bsatn};
use std::cell::{Cell, RefCell};

type Effect = (String, String, Vec<u8>);

thread_local! {
    static TRACE: RefCell<Vec<Effect>> = const { RefCell::new(Vec::new()) };
    static UNDO: Cell<bool> = const { Cell::new(false) };
}

pub fn undo() {
    UNDO.set(true);
}

pub fn end(result: Result<(), Box<str>>) -> Result<(), Box<str>> {
    if UNDO.take() {
        result.and(Err("undone by the replay".into()))
    } else {
        result
    }
}

pub fn record<T: Serialize>(op: &str, name: &str, value: &T) {
    TRACE.with_borrow_mut(|t| t.push((op.into(), name.into(), bsatn::to_vec(value).unwrap())));
}

pub fn take() -> Vec<u8> {
    TRACE.with_borrow_mut(|t| bsatn::to_vec(&std::mem::take(t)).unwrap())
}
