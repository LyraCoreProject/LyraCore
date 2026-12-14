//! Visible aura limits. Rank whole holders only when the relevant range is full.
use super::{AuraPlacement, ReducerContext, Spell, Timestamp};
use crate::spell::cast::depth::ActiveHolder;
use crate::spell::tables::game_triggered_debuff;
use crate::{game_aura, game_spell, game_spell_effect};
use lyracore_shared::constants::tracer_spell::{AURA_SLOTS, BUFF_SLOT_COUNT};
use lyracore_shared::spell::taxonomy::*;

pub(super) fn make_room(
    ctx: &ReducerContext,
    hdr: &Spell,
    placement: &AuraPlacement,
) -> Option<u8> {
    let target = placement.target_guid;
    let range = if hdr.negative() {
        BUFF_SLOT_COUNT..AURA_SLOTS
    } else {
        0..BUFF_SLOT_COUNT
    };
    let score = |spell: &Spell, caster, item, expires: Timestamp, triggered| {
        if hdr.negative() {
            debuff_score(ctx, spell, triggered)
        } else {
            buff_score(
                expires.to_micros_since_unix_epoch() == i64::MAX,
                caster != target,
                item != 0,
            )
        }
    };
    let incoming = score(
        hdr,
        placement.caster_guid,
        placement.source_item,
        placement.expires,
        placement.triggered,
    );
    let auras = ctx.db.game_aura();
    let mut seen = [false; AURA_SLOTS as usize];
    let candidates = auras.by_target().filter(target).filter_map(|a| {
        if !range.contains(&a.slot) || std::mem::replace(&mut seen[a.slot as usize], true) {
            return None;
        }
        let spell = ctx.db.game_spell().spell_id().find(a.spell_id)?;
        if ActiveHolder::contains(ctx.timestamp, target, a.caster_guid, a.spell_id) {
            return None;
        }
        let triggered = hdr.negative()
            && ctx
                .db
                .game_triggered_debuff()
                .aura_id()
                .find(a.id)
                .is_some();
        let priority = score(
            &spell,
            a.caster_guid,
            a.item_guid(ctx),
            a.expires_at,
            triggered,
        );
        Some((priority, a.applied_at.to_micros_since_unix_epoch(), a.slot))
    });
    let slot = victim(
        candidates,
        incoming,
        crate::time::now(ctx).to_micros_since_unix_epoch(),
    )?;
    let displaced = auras
        .by_target()
        .filter(target)
        .filter(|a| a.slot == slot)
        .collect();
    crate::spell::shed_auras(ctx, displaced);
    // A removal callback may itself have filled this slot.
    (!auras.by_target().filter(target).any(|a| a.slot == slot)).then_some(slot)
}

fn victim(candidates: impl Iterator<Item = (u8, i64, u8)>, score: u8, now: i64) -> Option<u8> {
    let (priority, applied, slot) = candidates.min()?;
    ((priority, applied) < (score, now)).then_some(slot)
}

fn buff_score(permanent: bool, external: bool, item: bool) -> u8 {
    if permanent {
        3
    } else if external {
        2
    } else {
        u8::from(item)
    }
}

fn debuff_score(ctx: &ReducerContext, spell: &Spell, triggered: bool) -> u8 {
    if let Some(score) = override_score(
        spell.family_name,
        spell.family_flags,
        crate::spell::first_rank(ctx, spell.spell_id),
    ) {
        return score;
    }
    let mut score = 0;
    for effect in ctx.db.game_spell_effect().by_spell().filter(spell.spell_id) {
        // Expose Weakness returns before the triggered adjustment.
        if effect.kind == A_FLAG && effect.p1 == 127 {
            return 3;
        }
        score = score.max(effect_score(effect.kind, effect.p0, effect.p1));
    }
    origin_score(score, triggered, spell.channelled())
}

fn origin_score(score: u8, triggered: bool, channelled: bool) -> u8 {
    if triggered {
        if score > 2 {
            2
        } else {
            0
        }
    } else {
        score.max(u8::from(channelled))
    }
}

fn effect_score(kind: u8, misc: i32, source: i32) -> u8 {
    match kind {
        // Control and flag effects retain their original Spell.dbc aura type in p1.
        A_CONTROL | A_FLAG if matches!(source, 2 | 5 | 6 | 7 | 10 | 11 | 12) => 4,
        A_FLAG if matches!(source, 68 | 75 | 92 | 127 | 179) => 3,
        A_MOD_SPEED if misc == i32::from(SPEED_SWING) => 3,
        A_MOD_COMBAT if misc == i32::from(COMBAT_THREAT) => 4,
        A_MOD_COMBAT if misc == i32::from(COMBAT_ATTACK_POWER) => 3,
        A_MOD_RESISTANCE
        | A_DISARM
        | A_MOD_DAMAGE_TAKEN
        | A_MOD_DAMAGE_TAKEN_FLAT
        | A_MOD_DAMAGE_DONE_FLAT
        | A_MOD_HEALING_TAKEN => 3,
        A_PERIODIC_DAMAGE => 1,
        _ => 0,
    }
}

// SpellAuraHolder::CalculateForDebuffLimit checks family masks before first-rank exceptions.
fn override_score(family: u8, flags: u64, first: u32) -> Option<u8> {
    const WARRIOR: u8 = 4;
    Some(match family {
        SPELL_FAMILY_ROGUE if flags & (1 << 3) != 0 => 1,
        SPELL_FAMILY_ROGUE if flags & ((1 << 8) | (1 << 20)) != 0 => 2,
        WARRIOR if flags & (1 << 5) != 0 => 2,
        SPELL_FAMILY_DRUID if flags & ((1 << 12) | (1 << 23)) != 0 => 2,
        WARRIOR if flags & ((1 << 1) | (1 << 7) | (1 << 14) | (1 << 25) | (1 << 27)) != 0 => 3,
        SPELL_FAMILY_ROGUE if flags & ((1 << 19) | (1 << 21) | (1 << 25)) != 0 => 3,
        SPELL_FAMILY_DRUID if flags & (1 << 13) != 0 => 3,
        WARRIOR if flags & (1 << 17) != 0 => 4,
        SPELL_FAMILY_DRUID if flags & (1 << 3) != 0 => 4,
        _ => match first {
            118 | 133 | 339 | 605 | 710 | 1604 | 2094 | 2908 | 3355 | 3409 | 3600 | 4066 | 4067
            | 4069 | 4507 | 5246 | 5484 | 5530 | 6358 | 6770 | 6788 | 8034 | 8056 | 8122 | 9672
            | 11201 | 11366 | 12328 | 12421 | 12562 | 12721 | 13237 | 13318 | 13327 | 13526
            | 13747 | 13752 | 13808 | 14251 | 14308 | 14309 | 14914 | 15235 | 15487 | 16406
            | 16454 | 17153 | 17196 | 17407 | 17483 | 17484 | 17504 | 17511 | 18075 | 18093
            | 18118 | 18202 | 18223 | 18798 | 19229 | 19410 | 19755 | 19784 | 19872 | 19970
            | 19971 | 19972 | 19973 | 19974 | 19975 | 20066 | 20586 | 21151 | 21159 | 21162
            | 24375 | 24388 | 24394 => 0,
            453 | 1714 | 1833 | 2096 | 2974 | 3043 | 5917 | 7922 | 9658 | 10578 | 11103 | 11113
            | 16413 | 16415 | 17330 | 17506 | 17639 | 18289 | 18425 | 18469 | 18498 | 19821
            | 20184 | 20511 | 22639 | 23023 | 28272 => 1,
            67 | 172 | 348 | 589 | 702 | 980 | 1978 | 2818 | 2943 | 2944 | 8050 | 8921 | 9035
            | 11374 | 12579 | 12654 | 12766 | 13003 | 13797 | 15258 | 16528 | 16928 | 17315
            | 17877 | 18265 | 19249 | 19251 | 19252 | 19253 | 19254 | 21992 | 23415 | 23577
            | 23605 | 24640 | 26017 | 26018 => 2,
            10 | 116 | 120 | 122 | 355 | 603 | 676 | 689 | 704 | 770 | 853 | 1120 | 1130 | 1161
            | 1490 | 1510 | 1543 | 2120 | 2637 | 2855 | 3034 | 4068 | 5116 | 5138 | 5209 | 5570
            | 5740 | 5760 | 5782 | 6789 | 8692 | 10797 | 11071 | 11398 | 12323 | 12543 | 12798
            | 12809 | 13218 | 13810 | 13812 | 15268 | 15286 | 15407 | 16857 | 16914 | 16922
            | 17364 | 17794 | 17862 | 18656 | 19185 | 19503 | 19675 | 19769 | 20006 | 20116
            | 20185 | 20186 | 20188 | 20253 | 20300 | 20301 | 20302 | 20303 | 20344 | 20345
            | 20346 | 20354 | 20355 | 20549 | 20614 | 20615 | 21152 | 21183 | 22959 | 23454
            | 23694 | 24423 | 25999 | 26573 => 3,
            6136 | 6795 | 7321 | 16597 | 17331 | 20005 | 24322 | 24323 | 25177 | 25178 | 25180
            | 25181 | 25183 | 27648 | 28732 => 4,
            _ => return None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permanent_external_and_item_buffs_outrank_ordinary_self_buffs() {
        assert_eq!(buff_score(true, true, true), 3);
        assert_eq!(buff_score(false, true, true), 2);
        assert_eq!(buff_score(false, false, true), 1);
        assert_eq!(buff_score(false, false, false), 0);
        let buffs = [(2, 10, 0), (1, 20, 1), (1, 15, 2)];
        assert_eq!(victim(buffs.into_iter(), 0, 30), None);
        assert_eq!(victim(buffs.into_iter(), 1, 30), Some(2));
        assert_eq!(victim(buffs.into_iter(), 1, 15), None);
    }

    #[test]
    fn triggered_debuffs_lose_priority_and_nested_callbacks_protect_their_holders() {
        assert_eq!(origin_score(4, true, false), 2);
        assert_eq!(origin_score(2, true, true), 0);
        assert_eq!(origin_score(0, false, true), 1);
        let at = Timestamp::UNIX_EPOCH;
        let outer = ActiveHolder::enter(at, 1, 2, 3);
        let inner = ActiveHolder::enter(at, 1, 2, 4);
        assert!(ActiveHolder::contains(at, 1, 2, 3));
        assert!(!ActiveHolder::contains(at, 1, 5, 3));
        drop(inner);
        assert!(!ActiveHolder::contains(at, 1, 2, 4));
        assert!(ActiveHolder::contains(at, 1, 2, 3));
        drop(outer);
        assert!(!ActiveHolder::contains(at, 1, 2, 3));
    }

    #[test]
    fn debuff_limit_prefers_control_and_honors_family_and_rank_overrides() {
        assert_eq!(override_score(SPELL_FAMILY_ROGUE, 8, 0), Some(1));
        assert_eq!(override_score(4, 1 << 17, 0), Some(4));
        assert_eq!(override_score(0, 0, 2094), Some(0));
        assert_eq!(override_score(0, 0, 172), Some(2));
        assert_eq!(override_score(0, 0, 355), Some(3));
        assert_eq!(effect_score(A_CONTROL, M_STUN, 12), 4);
        assert_eq!(effect_score(A_CONTROL, M_ROOT, 26), 0);
        let debuffs = (32..48).map(|slot| (if slot == 45 { 1 } else { 4 }, 10, slot));
        assert_eq!(victim(debuffs, 2, 20), Some(45));
    }
}
