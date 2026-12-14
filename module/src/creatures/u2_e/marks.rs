//! boss_four_horsemen.cpp, SpellHitTarget runs after the aura stacks.
use super::*;

fn damage(entry: u32, id: u32, stacks: u8) -> Option<i32> {
    let mark = match entry {
        16062 | 16775 => 28834,
        16063 | 16777 => 28835,
        16064 | 16778 => 28832,
        16065 | 16776 => 28833,
        _ => return None,
    };
    if id != mark {
        return None;
    }
    match stacks {
        0 | 1 => None,
        2 => Some(250),
        3 => Some(1000),
        4 => Some(3000),
        n => Some(1000 * i32::from(n)),
    }
}

pub(super) fn hit(ctx: &ReducerContext, caster: u64, target: u64, id: u32) {
    let Some(rider) = ctx.db.game_world_entity().guid().find(caster) else {
        return;
    };
    let Some(aura) = spell::auras_on(ctx, target).find(|a| a.spell_id == id) else {
        return;
    };
    let Some(amount) = damage(rider.entry, id, aura.stacks) else {
        return;
    };
    let Ok(mut mark) = spell::LoadedSpell::load(ctx, 28836) else {
        return;
    };
    if let Some(effect) = mark.effects.iter_mut().find(|e| e.effect_index == 0) {
        effect.base_points = amount;
        let _ = mark.cast_triggered(ctx, caster, rider.level as u8, target);
    }
}

#[test]
fn a_rider_or_its_spirit_triggers_damage_only_for_its_own_stacked_mark() {
    for (entry, ghost, id) in [
        (16062, 16775, 28834),
        (16063, 16777, 28835),
        (16064, 16778, 28832),
        (16065, 16776, 28833),
    ] {
        for caster in [entry, ghost] {
            assert_eq!(damage(caster, id, 1), None);
            assert_eq!(damage(caster, id, 2), Some(250));
            assert_eq!(damage(caster, id, 3), Some(1000));
            assert_eq!(damage(caster, id, 4), Some(3000));
            assert_eq!(damage(caster, id, 5), Some(5000));
            assert_eq!(damage(caster, id + 1, 2), None);
        }
    }
}
