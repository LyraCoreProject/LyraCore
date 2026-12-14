//! The tutorial hints an Account has dismissed: eight words of one bit per hint, shared by every
//! Character of the Account as vmangos `WorldSession::m_tutorials` is.

use spacetimedb::{table, ReducerContext, Table};

const WORDS: usize = 8;

/// One row per Account with a dismissed hint; no row means every tutorial still shows. `flags`
/// always holds `WORDS` words.
#[table(accessor = game_account_tutorial)]
pub struct AccountTutorial {
    #[primary_key]
    pub account_id: u64,
    pub flags: Vec<u32>,
}

pub(crate) fn flags(ctx: &ReducerContext, account_id: u64) -> [u32; WORDS] {
    let mut words = [0; WORDS];
    if let Some(row) = ctx.db.game_account_tutorial().account_id().find(account_id) {
        for (word, stored) in words.iter_mut().zip(row.flags) {
            *word = stored;
        }
    }
    words
}

pub(crate) fn has_row(ctx: &ReducerContext, account_id: u64) -> bool {
    ctx.db
        .game_account_tutorial()
        .account_id()
        .find(account_id)
        .is_some()
}

/// vmangos `HandleTutorialFlagOpcode`: hint `flag` is bit `flag % 32` of word `flag / 32`; a hint
/// beyond the eighth word changes nothing.
fn with_flag(mut words: [u32; WORDS], flag: u32) -> [u32; WORDS] {
    if let Some(word) = words.get_mut((flag / 32) as usize) {
        *word |= 1 << (flag % 32);
    }
    words
}

/// Keeps a row only while a hint is dismissed.
pub(crate) fn store(ctx: &ReducerContext, account_id: u64, words: [u32; WORDS]) {
    let rows = ctx.db.game_account_tutorial();
    let held = rows.account_id().find(account_id).is_some();
    let row = AccountTutorial {
        account_id,
        flags: words.to_vec(),
    };
    match (words == [0; WORDS], held) {
        (true, true) => {
            rows.account_id().delete(account_id);
        }
        (true, false) => {}
        (false, true) => {
            rows.account_id().update(row);
        }
        (false, false) => {
            rows.insert(row);
        }
    }
}

pub(crate) fn dismiss(ctx: &ReducerContext, account_id: u64, flag: u32) {
    store(ctx, account_id, with_flag(flags(ctx, account_id), flag));
}

/// vmangos `HandleTutorialClearOpcode` marks every hint seen.
pub(crate) fn dismiss_all(ctx: &ReducerContext, account_id: u64) {
    store(ctx, account_id, [u32::MAX; WORDS]);
}

/// vmangos `HandleTutorialResetOpcode` shows every hint again.
pub(crate) fn reset(ctx: &ReducerContext, account_id: u64) {
    store(ctx, account_id, [0; WORDS]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flag_sets_its_bit_in_its_word() {
        assert_eq!(with_flag([0; WORDS], 0), [1, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(with_flag([0; WORDS], 33), [0, 2, 0, 0, 0, 0, 0, 0]);
        assert_eq!(
            with_flag([0, 0, 0, 0, 0, 0, 0, 1], 255),
            [0, 0, 0, 0, 0, 0, 0, 0x8000_0001]
        );
    }

    #[test]
    fn a_flag_past_the_eighth_word_changes_nothing() {
        assert_eq!(with_flag([5; WORDS], 256), [5; WORDS]);
        assert_eq!(with_flag([5; WORDS], u32::MAX), [5; WORDS]);
    }

    #[test]
    fn a_flag_keeps_the_hints_already_dismissed() {
        assert_eq!(with_flag([0b100, 0, 0, 0, 0, 0, 0, 0], 0)[0], 0b101);
    }
}
