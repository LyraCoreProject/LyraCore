//! Build 5875 fields shared by CREATE and later VALUES. Keep the stored unit's
//! flags separate so a departing aura cannot clear a template or logout bit.
use crate::{game_spell, game_world_entity, Aura, WorldEntity};
use lyracore_protocol::codec::{
    self,
    update_mask::{idx, UpdateMaskValues},
};
use lyracore_shared::{
    constants::{player_flags, unit_flags, unit_vis_flags},
    spell::taxonomy::*,
};
use spacetimedb::ReducerContext;

const CONFUSED: u32 = 0x0040_0000;
const FLEEING: u32 = 0x0080_0000;

fn source(a: &Aura) -> i32 {
    match a.eff_kind {
        A_CONTROL | A_FLAG | A_IMMUNITY => a.eff_p1 & 0xff,
        A_STEALTH => 16,
        // The importer stores Detect Amore's only spell as an inert aura.
        A_INERT if a.spell_id == 26802 => 170,
        _ => 0,
    }
}

pub(in crate::native) fn private_flags(auras: impl Iterator<Item = Aura>) -> u8 {
    auras.fold(0, |flags, a| {
        flags
            | match source(&a) {
                16 => 0x20,
                18 => 0x40,
                170 => 1,
                _ => 0,
            }
    })
}

pub(in crate::native) fn dynamic(auras: impl Iterator<Item = Aura>, viewer: u64) -> u32 {
    auras.fold(0, |flags, a| {
        flags
            | match source(&a) {
                66 => lyracore_shared::constants::unit_dynamic_flags::DEAD,
                68 if a.caster_guid == viewer => 2,
                121 => 0x10,
                _ => 0,
            }
    })
}

#[derive(Default)]
struct Header {
    frost: bool,
    seal: bool,
    purges: bool,
}

pub(in crate::native) struct Fields {
    pub flags: u32,
    pub bytes: u32,
    pub state: u32,
    pub scale: f32,
    pub speed: f32,
}

impl Fields {
    pub(in crate::native) fn read(ctx: &ReducerContext, unit: &WorldEntity, rows: &[Aura]) -> Self {
        Self::fold(
            rows,
            unit.unit_flags & unit_flags::TAXI_FLIGHT != 0,
            || crate::combat::is_totem(ctx, unit),
            |id| {
                ctx.db
                    .game_spell()
                    .spell_id()
                    .find(id)
                    .map_or_else(Header::default, |spell| Header {
                        frost: spell.school_mask & 0x10 != 0,
                        seal: crate::spell::cast::is_seal(&spell),
                        purges: !spell.negative() && spell.attributes_ex & 0x8000 != 0,
                    })
            },
        )
    }

    fn fold(
        rows: &[Aura],
        taxi: bool,
        totem: impl FnOnce() -> bool,
        header: impl Fn(u32) -> Header,
    ) -> Self {
        let mut flags = 0;
        let mut bytes = 0;
        let mut state = 0;
        let mut scale = 1.0;
        let mut fearless = false;
        for a in rows {
            let spell = header(a.spell_id);
            if spell.seal {
                state |= 16;
            }
            // Prevention flags and creep live on the unit. Projecting them here
            // would also change the previous snapshot and hide the flag change.
            match source(a) {
                5 => flags |= CONFUSED,
                7 => flags |= FLEEING,
                12 | 26 if !taxi => {
                    if source(a) == 12 {
                        flags |= unit_flags::STUNNED;
                    }
                    if spell.frost {
                        state |= 8;
                    }
                }
                39 if spell.purges => flags |= 0x8000_0000,
                61 => {
                    scale *=
                        1.0 + crate::modifiers::stacked_amount(a.amount, a.stacks) as f32 / 100.0
                }
                92 => fearless = true,
                93 => flags |= 0x0001_0000,
                95 => bytes |= unit_vis_flags::GHOST,
                100 => flags |= 0x0800_0000,
                120 => bytes |= 0x0400_0000,
                _ => {}
            }
        }
        if fearless {
            flags &= !FLEEING;
        }
        if flags & (FLEEING | CONFUSED) != 0 && totem() {
            flags &= !(FLEEING | CONFUSED);
        }
        let speed = crate::modifiers::cast_speed_multiplier(
            rows.iter()
                .filter(|a| a.eff_kind == A_MOD_SPEED && a.eff_p0 == i32::from(SPEED_CAST))
                .map(|a| crate::modifiers::stacked_amount(a.amount, a.stacks)),
        );
        Self {
            flags,
            bytes,
            state,
            scale,
            speed,
        }
    }

    fn mask(&self, unit: &WorldEntity) -> UpdateMaskValues {
        let mut mask = UpdateMaskValues::new();
        let bytes = unit.unit_bytes_1 | self.bytes;
        mask.set_u32(idx::UNIT_FLAGS, unit.unit_flags | self.flags)
            .set_u32(idx::UNIT_AURASTATE, unit.aura_state | self.state)
            .set_u32(
                idx::UNIT_BYTES_1,
                if unit.is_player() {
                    codec::client_unit_bytes_1(bytes, unit.unit_bytes_0)
                } else {
                    bytes
                },
            )
            .set_f32(idx::OBJECT_SCALE_X, unit.scale_x * self.scale)
            .set_f32(
                idx::UNIT_MOD_CAST_SPEED,
                if self.speed < 0.001 { 0.0 } else { self.speed },
            );
        mask
    }

    pub(in crate::native) fn apply(&self, unit: &mut WorldEntity) {
        unit.unit_flags |= self.flags;
        unit.unit_bytes_1 |= self.bytes;
        unit.aura_state |= self.state;
        unit.scale_x *= self.scale;
    }
}

pub(in crate::native) fn held(ctx: &ReducerContext, unit: &WorldEntity) -> Fields {
    Fields::read(
        ctx,
        unit,
        &crate::spell::auras_on(ctx, unit.guid).collect::<Vec<_>>(),
    )
}

pub(in crate::native) fn ghost(ctx: &ReducerContext, guid: u64) -> u32 {
    if crate::spell::auras_on(ctx, guid).any(|a| source(&a) == 95) {
        player_flags::GHOST
    } else {
        0
    }
}

pub(super) fn relay(
    ctx: &ReducerContext,
    guid: u64,
    before: &[Aura],
    now: &[Aura],
    changed: &[Aura],
) {
    // Most ticks only refresh a holder. Avoid reading all the unit's spell
    // headers unless a changed effect can contribute to a visible field.
    let empathy = now.iter().any(super::super::health::is_empathy);
    if !empathy
        && !changed.iter().any(|a| {
            matches!(
                source(a),
                5 | 7
                    | 12
                    | 16
                    | 18
                    | 26
                    | 39
                    | 61
                    | 66
                    | 68
                    | 92
                    | 93
                    | 95
                    | 100
                    | 120
                    | 121
                    | 170
            ) || (a.eff_kind == A_MOD_SPEED && a.eff_p0 == i32::from(SPEED_CAST))
                || ctx
                    .db
                    .game_spell()
                    .spell_id()
                    .find(a.spell_id)
                    .is_some_and(|s| crate::spell::cast::is_seal(&s))
        })
    {
        return;
    }
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let old = Fields::read(ctx, &unit, before);
    let new = Fields::read(ctx, &unit, now);
    let mut mask = new.mask(&unit).changed_from(&old.mask(&unit));
    if (new.flags ^ old.flags) & unit_flags::STUNNED != 0 {
        mask.set_u64(
            idx::UNIT_TARGET,
            super::super::spell::visible_target(ctx, &unit),
        );
    }
    if !mask.is_empty() {
        let (op, body) = codec::build_values_update_raw(guid, &mask);
        super::super::visibility::broadcast(ctx, guid, op, body, false);
    }
    if changed.iter().any(|a| matches!(source(a), 66 | 68 | 121)) {
        super::super::visibility::loot_flags(ctx, &unit);
    }
    if empathy {
        super::super::health::empathy_changed(ctx, &unit, now);
    }
    if !unit.is_player() {
        return;
    }
    if (new.bytes ^ old.bytes) & unit_vis_flags::GHOST != 0 {
        super::super::visibility::refresh_player_flags(ctx, guid);
    }
    if super::super::has_world_session(ctx, guid) && !super::super::is_world_porting(ctx, guid) {
        let flags = private_flags(now.iter().cloned());
        if flags != private_flags(before.iter().cloned()) {
            let mut mask = UpdateMaskValues::new();
            mask.set_bytes(
                idx::PLAYER_FIELD_BYTES2,
                crate::honor::view(ctx, guid).rank_progress,
                flags,
                0,
                0,
            );
            let (op, body) = codec::build_values_update_raw(guid, &mask);
            super::super::send_raw_to_character(ctx, guid, op, body);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aura(kind: u8, source: i32) -> Aura {
        Aura {
            eff_kind: kind,
            eff_p1: source,
            ..super::super::tests::row(1, 1, 0)
        }
    }

    fn fields(rows: &[Aura]) -> Fields {
        Fields::fold(rows, false, || false, |_| Header::default())
    }

    #[test]
    fn fear_suppression_leaves_confusion_and_totems_show_neither() {
        let mut rows = vec![aura(A_CONTROL, 5), aura(A_CONTROL, 7)];
        assert_eq!(fields(&rows).flags, 0xc00000);
        assert_eq!(
            Fields::fold(&rows, false, || true, |_| Header::default()).flags,
            0
        );
        rows.push(aura(A_FLAG, 92));
        assert_eq!(fields(&rows).flags, 0x400000);
    }

    #[test]
    fn stun_ignores_taxi_and_preserves_logout_stun_on_removal() {
        let rows = [aura(A_CONTROL, 12)];
        assert_eq!(
            Fields::fold(&rows, true, || false, |_| Header::default()).flags,
            0
        );
        assert_eq!(fields(&rows).flags, 0x40000);
        let mut unit = crate::helpers::tests::entity(1, 0, 0, 0, 0);
        unit.unit_flags = unit_flags::STUNNED;
        assert!(fields(&[])
            .mask(&unit)
            .changed_from(&fields(&rows).mask(&unit))
            .is_empty());
    }

    #[test]
    fn disarm_does_not_mask_the_stored_flag_change() {
        let rows = [aura(A_DISARM, 0), aura(A_DISARM, 0)];
        let mut unit = crate::helpers::tests::entity(1, 0, 0, 0, 0);
        unit.unit_flags = 0;
        fields(&rows).apply(&mut unit);
        assert_eq!(unit.unit_flags, 0);
        unit.unit_flags = unit_flags::DISARMED;
        fields(&rows[1..]).apply(&mut unit);
        assert_eq!(unit.unit_flags, unit_flags::DISARMED);
    }

    #[test]
    fn held_prevention_auras_preserve_the_unit_flag_transition() {
        for (source, bits) in [(25, 0x20000), (27, 0x2000), (60, 0x22000)] {
            let held = fields(&[aura(A_FLAG, source)]);
            let mut previous = crate::helpers::tests::entity(1, 0, 0, 0, 0);
            previous.unit_flags = 0;
            let mut current = previous.clone();
            current.unit_flags = bits;
            held.apply(&mut previous);
            held.apply(&mut current);
            assert_eq!((previous.unit_flags, current.unit_flags), (0, bits));
        }
    }

    #[test]
    fn only_purging_school_immunity_adds_immune_beside_unattackable() {
        let rows = [aura(A_FLAG, 93), aura(A_IMMUNITY, 0x127)];
        assert_eq!(fields(&rows).flags, 0x10000);
        assert_eq!(
            Fields::fold(
                &rows,
                false,
                || false,
                |_| Header {
                    purges: true,
                    ..Default::default()
                }
            )
            .flags,
            0x80010000
        );
    }

    #[test]
    fn stealth_creep_is_public_while_glow_and_amore_share_the_private_byte() {
        let rows = [aura(A_STEALTH, 0), aura(A_FLAG, 18), aura(A_FLAG, 170)];
        assert_eq!(fields(&rows).bytes, 0);
        assert_eq!(private_flags(rows.iter().cloned()), 0x61);
        assert_eq!(private_flags(rows.into_iter().skip(1)), 0x41);
    }

    #[test]
    fn detect_magic_sets_auras_visible_without_touching_visibility_bytes() {
        let magic = fields(&[aura(A_FLAG, 100)]);
        assert_eq!((magic.flags, magic.bytes), (0x08000000, 0));
        assert_eq!(fields(&[]).flags, 0);
    }

    #[test]
    fn untrackable_and_creep_clear_independently() {
        let rows = [aura(A_FLAG, 120), aura(A_FLAG, 16)];
        let mut unit = crate::helpers::tests::entity(1, 0, 0, 0, 0);
        unit.unit_bytes_1 = unit_vis_flags::CREEP;
        assert_eq!(fields(&rows).mask(&unit).get(138), Some(0x06000000));
        assert_eq!(fields(&rows[1..]).mask(&unit).get(138), Some(0x02000000));
        unit.unit_bytes_1 = 0;
        assert_eq!(fields(&rows).mask(&unit).get(138), Some(0x04000000));
    }

    #[test]
    fn ghost_removal_keeps_form_and_stand_state() {
        let mut unit = crate::helpers::tests::entity(1, 0, 0, 0, 0);
        unit.unit_bytes_1 = 0x00110003;
        let shown = fields(&[aura(A_FLAG, 95)]).mask(&unit);
        assert_eq!(shown.get(138), Some(0x01110003));
        assert_eq!(
            fields(&[]).mask(&unit).changed_from(&shown).get(138),
            Some(0x00110003)
        );
    }

    #[test]
    fn stalked_is_caster_only_and_empathy_shows_special_info() {
        let rows = [aura(A_FLAG, 68), aura(A_FLAG, 121)];
        assert_eq!(dynamic(rows.iter().cloned(), 42), 0x12);
        assert_eq!(dynamic(rows.into_iter(), 43), 0x10);
    }

    #[test]
    fn resisted_feign_also_shows_dead_until_removal() {
        for source in [66, 66 | 0x100] {
            assert_eq!(dynamic([aura(A_FLAG, source)].into_iter(), 43), 0x20);
        }
        assert_eq!(dynamic(std::iter::empty(), 43), 0);
    }

    #[test]
    fn cast_speed_delta_restores_one_after_haste() {
        let mut haste = aura(A_MOD_SPEED, 0);
        haste.eff_p0 = i32::from(SPEED_CAST);
        haste.amount = 25;
        let unit = crate::helpers::tests::entity(1, 0, 0, 0, 0);
        let shown = fields(&[haste]).mask(&unit);
        assert_eq!(shown.get(145), Some(0.8f32.to_bits()));
        assert_eq!(
            fields(&[]).mask(&unit).changed_from(&shown).get(145),
            Some(1f32.to_bits())
        );
    }

    #[test]
    fn scale_multiplies_the_current_model_and_clears_to_its_base() {
        let mut size = aura(A_FLAG, 61);
        size.amount = 50;
        let mut unit = crate::helpers::tests::entity(1, 0, 0, 0, 0);
        unit.scale_x = 2.0;
        let shown = fields(&[size]).mask(&unit);
        assert_eq!(shown.get(4), Some(3f32.to_bits()));
        assert_eq!(
            fields(&[]).mask(&unit).changed_from(&shown).get(4),
            Some(2f32.to_bits())
        );
    }

    #[test]
    fn frost_stuns_and_roots_share_frozen_beside_judgement() {
        let rows = [aura(A_CONTROL, 12), aura(A_CONTROL, 26)];
        for slice in [&rows[..], &rows[1..]] {
            assert_eq!(
                Fields::fold(
                    slice,
                    false,
                    || false,
                    |_| Header {
                        frost: true,
                        seal: true,
                        purges: false
                    }
                )
                .state,
                24
            );
            assert_eq!(fields(slice).state, 0);
        }
    }
}
