//! vmangos PoolGroup::RollOne, shared by creature and GameObject pools.

/// Explicit shares consume the roll in source order even when a holder cannot win.
/// Only the unclaimed tail reaches the equal group. Multi-place pools ignore chances.
pub(crate) fn roll_one<'a, T>(
    limit: u32,
    entries: &'a [T],
    chance: impl Fn(&T) -> u32,
    eligible: impl Fn(&T) -> bool,
    draw: &mut impl FnMut() -> u64,
) -> Option<&'a T> {
    let chanced = |entry: &T| limit == 1 && chance(entry) != 0;
    if entries.iter().any(chanced) {
        let mut roll = (draw() % 10_000) as i64;
        for entry in entries.iter().filter(|entry| chanced(entry)) {
            roll -= i64::from(chance(entry));
            if roll < 0 && eligible(entry) {
                return Some(entry);
            }
        }
    }
    let equal: Vec<_> = entries
        .iter()
        .filter(|entry| !chanced(entry) && eligible(entry))
        .collect();
    (!equal.is_empty()).then(|| equal[(draw() % equal.len() as u64) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nested_roll_can_miss_or_pass_a_held_share_to_the_next_child() {
        let children = [3000, 5000];
        let pick = |roll| {
            roll_one(
                1,
                &children,
                |&chance| chance,
                |&chance| chance != 3000,
                &mut || roll,
            )
            .copied()
        };
        assert_eq!(pick(0), Some(5000));
        assert_eq!(pick(7999), Some(5000));
        assert_eq!(pick(8000), None);
    }
}
