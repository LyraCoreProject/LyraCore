//! vmangos d9173eca AVCreateShredderScript::OnSummon.
// The possess trigger identifies the creation spell before the first CREATE.
pub(super) fn possession(spell: u32) -> Option<u32> {
    match spell {
        21544 => Some(21556),
        21565 => Some(21566),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{child, Summon};

    #[test]
    fn each_shredder_uses_its_factions_possession_spell() {
        for (spell, entry, possession) in [(21544, 13378, 21556), (21565, 13416, 21566)] {
            assert_eq!(child(spell), Some(Summon::Wild(entry, Some(0))));
            assert_eq!(super::possession(spell), Some(possession));
        }
    }
}
