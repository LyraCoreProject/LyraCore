use super::*;
use crate::host::native::Turns;

const ONE: ConnectionId = ConnectionId::from_u128(1);
const TWO: ConnectionId = ConnectionId::from_u128(2);

impl Shard {
    fn turns(&self) -> Arc<Turns> {
        Turns::of(self.db.database_identity())
    }

    /// What the rules know of the turns.
    fn known(&self) -> Vec<(u64, u32)> {
        let rows = self.sql("SELECT * FROM volatile_live").unwrap().rows;
        let mut known: Vec<_> = rows
            .iter()
            .map(|row| bsatn::from_slice(&row.to_bsatn_vec().unwrap()).unwrap())
            .collect();
        known.sort_unstable();
        known
    }
}

#[test]
#[ignore = "requires native-module cdylib"]
fn turns_reach_the_rules_inside_the_next_call() -> Result<()> {
    let shard = Shard::new()?;
    // The first call saves nothing and ends without a commit.
    for (next, value) in [("notice", None), ("put", Some(5))] {
        shard.turns().wait(ONE, &[31]);
        shard.turns().wait(TWO, &[32]);
        assert_eq!(shard.known(), []);
        shard.call(next, value)?;
        let own = value.map(|value| (7, value));
        let expected: Vec<_> = [(1, 31), (2, 32)].into_iter().chain(own).collect();
        assert_eq!(shard.known(), expected);
        // Nothing hands them over again.
        shard.sql("DELETE FROM volatile_live")?;
        shard.call("notice", None)?;
        assert_eq!(shard.known(), [], "after {next}");
    }
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn a_call_that_fails_leaves_its_turns_to_the_next_one() -> Result<()> {
    let shard = Shard::new()?;
    for failure in ["fail", "conflict"] {
        shard.turns().wait(ONE, &[33]);
        assert!(shard.call(failure, None).is_err());
        assert_eq!(shard.known(), []);
        shard.call("notice", None)?;
        assert_eq!(shard.known(), [(1, 33)], "after {failure}");
        shard.sql("DELETE FROM volatile_live")?;
    }
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn turns_that_the_rules_refuse_fail_one_call_only() -> Result<()> {
    let shard = Shard::new()?;
    shard.turns().wait(ONE, &[]);
    let refused = shard.call("notice", None).unwrap_err();
    assert_eq!(refused.to_string(), "no such turn");
    shard.call("notice", None)
}

#[test]
#[ignore = "requires native-module cdylib"]
fn a_turn_that_its_player_asks_for_reaches_the_rules_with_its_own_call() -> Result<()> {
    let shard = Shard::new()?;
    let call = |caller| {
        let call = shard.host.call_reducer(
            Identity::ZERO,
            Some(caller),
            None,
            None,
            None,
            "notice",
            FunctionArgs::Nullary,
        );
        shard.runtime.block_on(call)?.outcome.into_result()
    };
    shard.turns().ask(ONE, &[34], (3., 4.));
    call(TWO)?;
    assert_eq!(shard.known(), []);
    call(ONE)?;
    assert_eq!(shard.known(), [(101, 34)]);
    Ok(())
}
