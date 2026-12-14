//! UBRSFreezeRookeryEggScript in vmangos instance_blackrock_spire.cpp.
use spacetimedb::ReducerContext;

pub(crate) fn freezes_egg(spell: u32) -> bool {
    matches!(spell, 15748 | 16028)
}

fn replace<T>(
    spell: u32,
    index: u8,
    target: impl FnOnce() -> Option<(T, bool)>,
    activate: impl FnOnce(T),
) -> bool {
    if index != 0 || !freezes_egg(spell) {
        return false;
    }
    let Some((egg, ready)) = target() else {
        return false;
    };
    if ready {
        activate(egg);
    }
    true
}

pub(crate) fn freeze(
    ctx: &ReducerContext,
    caster: u64,
    spell: u32,
    index: u8,
    target: Option<u64>,
) -> bool {
    replace(
        spell,
        index,
        || {
            let guid = target.filter(|&guid| crate::gameobject::is_gameobject_guid(guid))?;
            let egg = crate::gameobject::usable_go(ctx, caster, guid).ok()?;
            Some((egg, !crate::gameobject::door_or_button_active(ctx, guid)))
        },
        |(egg, template)| crate::gameobject::use_alternative_door_or_button(ctx, egg, &template),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_freezes_replace_only_effect_zero_even_when_the_egg_is_active() {
        for spell in [15748, 16028] {
            let mut activated = None;
            assert!(replace(
                spell,
                0,
                || Some((9, true)),
                |egg| activated = Some(egg)
            ));
            assert_eq!(activated, Some(9));
            assert!(replace(spell, 0, || Some((9, false)), |_| panic!()));
            assert!(!replace(spell, 1, || Some((9, true)), |_| panic!()));
            assert!(!replace(spell, 0, || None, |_: u64| panic!()));
        }
        assert!(!replace(15749, 0, || Some((9, true)), |_| panic!()));
    }
}
