use lyracore_shared::constants::tracer_spell::{AURA_SLOTS, BUFF_SLOT_COUNT};
use lyracore_shared::spell::taxonomy::{A_STEALTH, CAST_FLAG_PET_AREA_AURA, SPELL_ATTR_PASSIVE};
use lyracore_shared::spell_custom::SINGLE_TARGET_AURA;
use spacetimedb::sats::bsatn;
use spacetimedb::{table, ReducerContext, Table, Timestamp};

use crate::{game_spell, Aura, Spell};

/// An Aura of a pet at its last save, kept for its next build as vmangos `pet_aura` is.
#[table(
    accessor = game_hunter_pet_aura,
    index(accessor = by_pet, btree(columns = [pet_id])),
    index(accessor = by_owner, btree(columns = [owner_guid]))
)]
struct HunterPetAura {
    #[primary_key]
    #[auto_inc]
    id: u64,
    /// Zero identifies the owner's current permanent summon, as on PetBar.
    pet_id: u64,
    owner_guid: u64,
    saved_at: Timestamp,
    /// The BSATN Aura row, followed by the cast item GUID for an item Aura.
    aura: Vec<u8>,
}

crate::outside_table_catalog!(game_hunter_pet_aura);

crate::character_owned!(delete, fn sweep_delete_game_hunter_pet_aura(ctx, character_guid) {
    let saved: Vec<u64> = ctx
        .db
        .game_hunter_pet_aura()
        .by_owner()
        .filter(&character_guid)
        .map(|row| row.id)
        .collect();
    for id in saved {
        ctx.db.game_hunter_pet_aura().id().delete(id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_hunter_pet_aura(ctx, character_guid, io) {
    table = game_hunter_pet_aura,
    by = by_owner,
    remint = id,
});

/// vmangos `Pet::_SaveAuras`: replaces the pet's saved Auras with those it holds now.
pub(crate) fn save(ctx: &ReducerContext, pet_id: u64, live: &crate::WorldEntity, died: bool) {
    take_saved(ctx, live.owner_guid, pet_id);
    let saved_at = crate::time::now(ctx);
    let held: Vec<Aura> = crate::spell::auras_on(ctx, live.guid).collect();
    let spells = ctx.db.game_spell();
    for aura in &held {
        let Some(spell) = spells.spell_id().find(aura.spell_id) else {
            continue;
        };
        if died && !crate::spell::aura_survives_death(&spell) {
            continue;
        }
        let stealths = held
            .iter()
            .any(|other| other.spell_id == aura.spell_id && other.eff_kind == A_STEALTH);
        let copy = crate::spell::area_aura::is_copy(ctx, aura.id)
            || crate::spell::ground_area::gave(ctx, aura.id);
        if stealths || copy || !kept_by_pet(&spell, aura.caster_guid == live.guid) {
            continue;
        }
        let Ok(mut encoded) = bsatn::to_vec(aura) else {
            continue;
        };
        let item = aura.item_guid(ctx);
        if item != 0 {
            encoded.extend(item.to_le_bytes());
        }
        ctx.db.game_hunter_pet_aura().insert(HunterPetAura {
            id: 0,
            pet_id,
            owner_guid: live.owner_guid,
            saved_at,
            aura: encoded,
        });
    }
}

/// Rebuild the imported effect from this Realm's spell data, then use the ordinary
/// saved-pet path so only harmful Auras age while the Hunter waits to call the pet.
pub(crate) fn migrate(
    ctx: &ReducerContext,
    owner_guid: u64,
    pet: &crate::character_migration::MigratedHunterPet,
    caster_guid: u64,
    item_guid: u64,
    saved: &crate::character_migration::MigratedPetAura,
) -> Result<(), String> {
    use crate::game_spell_effect;
    use lyracore_shared::spell::taxonomy::{
        A_ABSORB, A_PERIODIC_DAMAGE, KIND_AURA_BIT, P_COMBAT_PERCENT,
    };
    let target_guid = lyracore_shared::guid::character_pet(owner_guid);
    let Some(spell) = ctx.db.game_spell().spell_id().find(saved.spell_id) else {
        return Ok(());
    };
    if !kept_by_pet(&spell, caster_guid == target_guid) || saved.effect_index >= 3 {
        return Ok(());
    }
    let Some(effect) = ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(saved.spell_id)
        .find(|e| {
            e.effect_index == saved.effect_index
                && e.kind & KIND_AURA_BIT != 0
                && e.kind != A_STEALTH
        })
    else {
        return Ok(());
    };
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let saved_at = i64::try_from(pet.saved_at_secs)
        .unwrap_or(i64::MAX)
        .saturating_mul(1_000_000)
        .min(now);
    let elapsed = i64::from(
        saved
            .max_duration_ms
            .saturating_sub(saved.duration_ms)
            .max(0),
    ) * 1000;
    let expires = match saved.duration_ms {
        -1 => i64::MAX,
        ms if ms > 0 => saved_at.saturating_add(i64::from(ms) * 1000),
        _ => return Ok(()),
    };
    let amount = if saved.amount == 0 {
        effect.base_points
    } else if effect.p0_kind == P_COMBAT_PERCENT {
        saved.amount.saturating_mul(100)
    } else {
        saved.amount
    };
    let proc = crate::spell::proc::freeze_profile(ctx, &spell, caster_guid, effect.effect_index);
    let aura = Aura {
        id: 0,
        target_guid,
        caster_guid,
        spell_id: spell.spell_id,
        slot: if spell.negative() { BUFF_SLOT_COUNT } else { 0 },
        level: pet.level as u8,
        flags: crate::spell::cast::aura_flags(&spell, effect.effect_index),
        applied_at: at(saved_at.saturating_sub(elapsed)),
        expires_at: at(expires),
        effect_id: effect.id,
        eff_kind: effect.kind,
        amount,
        eff_p0: effect.p0,
        eff_p0_kind: effect.p0_kind,
        eff_p1: crate::spell::cast::frozen_eff_p1(&effect),
        period_ms: saved.period_ms,
        amount_remaining: match effect.kind {
            A_ABSORB => amount.max(0),
            A_PERIODIC_DAMAGE => crate::spell::scheduler::progressive_ticks(&spell),
            _ => 0,
        },
        stacks: saved.stacks.clamp(1, spell.max_stacks.max(1)),
        next_tick_micros: if saved.period_ms == 0 {
            0
        } else {
            saved_at.saturating_add(i64::from(saved.period_ms) * 1000)
        },
        channel_target: 0,
        enters_combat: effect.enters_combat,
        proc_flags: proc.flags,
        proc_chance: proc.chance,
        proc_ppm: proc.ppm,
        proc_ex: proc.proc_ex,
        proc_school_mask: proc.school_mask,
        proc_family_name: proc.family_name,
        proc_family_flags: proc.family_flags,
        proc_charges: saved.charges.min(proc.charges),
        proc_icd_ms: proc.icd_ms,
        proc_ready_micros: 0,
        modifier_mask_high: effect.modifier_mask_high,
    };
    let mut encoded =
        bsatn::to_vec(&aura).map_err(|err| format!("cannot encode migrated pet Aura: {err}"))?;
    if item_guid != 0 {
        encoded.extend(item_guid.to_le_bytes());
    }
    ctx.db.game_hunter_pet_aura().insert(HunterPetAura {
        id: 0,
        pet_id: owner_guid,
        owner_guid,
        saved_at: at(saved_at),
        aura: encoded,
    });
    Ok(())
}

// Older rows have no item GUID. Reject partial rows and unknown suffixes.
fn decode_saved_aura(bytes: &[u8]) -> Option<(Aura, u64)> {
    let mut rest = bytes;
    if let Ok(aura) = bsatn::from_reader::<Aura>(&mut rest) {
        let item = if rest.is_empty() {
            0
        } else {
            u64::from_le_bytes(rest.try_into().ok()?)
        };
        return Some((aura, item));
    }
    let mut rest = bytes;
    let legacy = bsatn::from_reader::<crate::spell::tables::LegacyAura>(&mut rest).ok()?;
    rest.is_empty().then(|| (legacy.into(), 0))
}

pub(super) fn take_saved(ctx: &ReducerContext, owner: u64, pet_id: u64) -> Vec<HunterPetAura> {
    let table = ctx.db.game_hunter_pet_aura();
    let saved: Vec<_> = table
        .by_owner()
        .filter(owner)
        .filter(|row| row.pet_id == pet_id)
        .collect();
    for row in &saved {
        table.id().delete(row.id);
    }
    saved
}

/// vmangos `Pet::_LoadAuras`: gives the built pet `pet_guid` the Auras `pet_id` was saved with.
pub(crate) fn restore(ctx: &ReducerContext, owner: u64, pet_id: u64, pet_guid: u64) {
    let saved = take_saved(ctx, owner, pet_id);
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    crate::native::aura::relay_scope(ctx, || {
        for row in saved {
            let Some((aura, item)) = decode_saved_aura(&row.aura) else {
                spacetimedb::log::warn!(
                    "Hunter pet {pet_id}: saved Aura {} no longer decodes and is dropped",
                    row.id
                );
                continue;
            };
            let Some(spell) = ctx.db.game_spell().spell_id().find(aura.spell_id) else {
                continue;
            };
            let held: Vec<(u8, u32)> = crate::spell::auras_on(ctx, pet_guid)
                .map(|held| (held.slot, held.spell_id))
                .collect();
            let Some(slot) = restored_slot(aura.slot, aura.spell_id, &held) else {
                continue;
            };
            let saved_at = row.saved_at.to_micros_since_unix_epoch();
            let Some(aura) = restored(aura, pet_guid, slot, !spell.negative(), saved_at, now)
            else {
                continue;
            };
            let projections = crate::spell::AuraProjections::for_effect(
                aura.spell_id,
                aura.eff_kind,
                aura.eff_p0,
                aura.eff_p1,
            );
            aura.insert_from_item(ctx, item);
            projections.refresh(ctx, pet_guid);
        }
    });
}

pub(super) fn forget(ctx: &ReducerContext, pet_id: u64) {
    let saved: Vec<u64> = ctx
        .db
        .game_hunter_pet_aura()
        .by_pet()
        .filter(&pet_id)
        .map(|row| row.id)
        .collect();
    for id in saved {
        ctx.db.game_hunter_pet_aura().id().delete(id);
    }
}

/// vmangos saves no passive or channelled Aura, no pet area Aura and no single-target Aura that
/// another unit cast.
fn kept_by_pet(spell: &Spell, cast_by_pet: bool) -> bool {
    spell.attributes & SPELL_ATTR_PASSIVE == 0
        && !spell.channelled()
        && spell.cast_flags & CAST_FLAG_PET_AREA_AURA == 0
        && (cast_by_pet || spell.custom_flags & SINGLE_TARGET_AURA == 0)
}

/// The saved slot, or the first free one of its buff or debuff range when another spell holds it.
fn restored_slot(saved: u8, spell_id: u32, held: &[(u8, u32)]) -> Option<u8> {
    if saved >= AURA_SLOTS {
        return Some(saved);
    }
    let mut range = if saved < BUFF_SLOT_COUNT {
        0..BUFF_SLOT_COUNT
    } else {
        BUFF_SLOT_COUNT..AURA_SLOTS
    };
    if let Some(&(slot, _)) = held
        .iter()
        .find(|(slot, spell)| *spell == spell_id && range.contains(slot))
    {
        return Some(slot);
    }
    if !held.iter().any(|(slot, _)| *slot == saved) {
        return Some(saved);
    }
    range.find(|slot| !held.iter().any(|(taken, _)| taken == slot))
}

/// A saved Aura on the built pet: a positive Aura's timeline waits while the pet is away, and a
/// negative one's runs on, so it has lost the ticks it missed or is gone if it ran out.
fn restored(
    mut aura: Aura,
    pet_guid: u64,
    slot: u8,
    positive: bool,
    saved_at: i64,
    now: i64,
) -> Option<Aura> {
    let never = aura.expires_at.to_micros_since_unix_epoch() == i64::MAX;
    let away = now.saturating_sub(saved_at).max(0);
    let shift = |micros: i64| {
        if micros == 0 {
            0
        } else {
            micros.saturating_add(away)
        }
    };
    if positive {
        aura.applied_at = at(shift(aura.applied_at.to_micros_since_unix_epoch()));
        if !never {
            aura.expires_at = at(shift(aura.expires_at.to_micros_since_unix_epoch()));
        }
        aura.proc_ready_micros = shift(aura.proc_ready_micros);
    } else {
        if !never {
            // vmangos Pet::_LoadAuras compares whole seconds left at the save with whole seconds
            // away, so a debuff under a second from its end is gone even after no time away.
            let left_ms = (aura.expires_at.to_micros_since_unix_epoch() - saved_at).max(0) / 1_000;
            let away_s = (now.div_euclid(1_000_000) - saved_at.div_euclid(1_000_000)).max(0);
            if left_ms / 1_000 <= away_s {
                return None;
            }
            aura.expires_at = at(now.saturating_add((left_ms - away_s * 1_000) * 1_000));
        }
    }
    if aura.next_tick_micros != 0 {
        aura.next_tick_micros = crate::spell::cast::first_tick_micros(
            aura.spell_id,
            aura.eff_kind,
            aura.eff_p1,
            now,
            aura.period_ms,
        );
    }
    if aura.caster_guid == aura.target_guid {
        aura.caster_guid = pet_guid;
    }
    aura.id = 0;
    aura.target_guid = pet_guid;
    aura.slot = slot;
    Some(aura)
}

fn at(micros: i64) -> Timestamp {
    Timestamp::from_micros_since_unix_epoch(micros)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PET: u64 = 0xF130_0000_0000_0007;
    const PRIEST: u64 = 9;
    const SAVED_AT: i64 = 1_000_000_000;
    const AWAY: i64 = 30_000_000;

    fn aura(caster_guid: u64, expires_in: i64, next_tick_in: i64, period_ms: u32) -> Aura {
        Aura {
            id: 41,
            target_guid: PET,
            caster_guid,
            spell_id: 1243,
            slot: 3,
            level: 1,
            flags: 0,
            applied_at: at(SAVED_AT - 10_000_000),
            expires_at: at(SAVED_AT + expires_in),
            effect_id: 1243 << 2,
            eff_kind: 0,
            amount: 3,
            eff_p0: 0,
            eff_p0_kind: 0,
            eff_p1: 0,
            period_ms,
            amount_remaining: 0,
            stacks: 1,
            next_tick_micros: if next_tick_in == 0 {
                0
            } else {
                SAVED_AT + next_tick_in
            },
            channel_target: 0,
            enters_combat: false,
            proc_flags: 0,
            proc_chance: 0,
            proc_ppm: 0.0,
            proc_ex: 0,
            proc_school_mask: 0,
            proc_family_name: 0,
            proc_family_flags: 0,
            proc_charges: 0,
            proc_icd_ms: 0,
            proc_ready_micros: 0,
            modifier_mask_high: 0,
        }
    }

    #[test]
    fn a_saved_aura_row_round_trips_every_aura_field() {
        // A new `Aura` field fails to compile here: docs/danger-zones.md "Hunter pet Aura migration".
        let Aura {
            id,
            target_guid,
            caster_guid,
            spell_id,
            slot,
            level,
            flags,
            applied_at,
            expires_at,
            effect_id,
            eff_kind,
            amount,
            eff_p0,
            eff_p0_kind,
            eff_p1,
            period_ms,
            amount_remaining,
            stacks,
            next_tick_micros,
            channel_target,
            enters_combat,
            proc_flags,
            proc_chance,
            proc_ppm,
            proc_ex,
            proc_school_mask,
            proc_family_name,
            proc_family_flags,
            proc_charges,
            proc_icd_ms,
            proc_ready_micros,
            modifier_mask_high,
        } = aura(PRIEST, 60_000_000, 2_000_000, 3_000);
        let saved = bsatn::to_vec(&Aura {
            id,
            target_guid,
            caster_guid,
            spell_id,
            slot,
            level,
            flags,
            applied_at,
            expires_at,
            effect_id,
            eff_kind,
            amount,
            eff_p0,
            eff_p0_kind,
            eff_p1,
            period_ms,
            amount_remaining,
            stacks,
            next_tick_micros,
            channel_target,
            enters_combat,
            proc_flags,
            proc_chance,
            proc_ppm,
            proc_ex,
            proc_school_mask,
            proc_family_name,
            proc_family_flags,
            proc_charges,
            proc_icd_ms,
            proc_ready_micros,
            modifier_mask_high,
        })
        .expect("an Aura encodes");
        let legacy = &saved[..saved.len() - std::mem::size_of::<u32>()];
        let (back, item) =
            decode_saved_aura(legacy).expect("a pre-mask Aura gets the table default");
        assert_eq!(item, 0);
        assert_eq!(bsatn::to_vec(&back).unwrap(), saved);
        let (back, item) = decode_saved_aura(&saved).expect("a saved Aura decodes");
        assert_eq!(item, 0);
        assert_eq!(bsatn::to_vec(&back).expect("an Aura encodes"), saved);
        assert!(decode_saved_aura(&legacy[..legacy.len() - 1]).is_none());
    }

    #[test]
    fn a_positive_aura_keeps_the_time_it_had_left_while_the_pet_was_away() {
        let back = restored(
            aura(PRIEST, 60_000_000, 1_000_000, 3_000),
            PET,
            3,
            true,
            SAVED_AT,
            SAVED_AT + AWAY,
        )
        .expect("a buff with time left returns");
        assert_eq!(back.next_tick_micros, SAVED_AT + AWAY + 3_000_000);
        assert_eq!(
            back.expires_at.to_micros_since_unix_epoch(),
            SAVED_AT + AWAY + 60_000_000
        );
        assert_eq!(
            back.applied_at.to_micros_since_unix_epoch(),
            SAVED_AT + AWAY - 10_000_000
        );
        assert_eq!(
            (back.id, back.target_guid, back.caster_guid),
            (0, PET, PRIEST)
        );
    }

    #[test]
    fn a_negative_aura_runs_on_while_the_pet_is_away_and_skips_the_ticks_it_missed() {
        let back = restored(
            aura(PRIEST, 60_000_000, 2_000_000, 3_000),
            PET,
            3,
            false,
            SAVED_AT,
            SAVED_AT + AWAY,
        )
        .expect("a debuff with time left returns");
        assert_eq!(
            back.expires_at.to_micros_since_unix_epoch(),
            SAVED_AT + 60_000_000
        );
        assert_eq!(back.next_tick_micros, SAVED_AT + 33_000_000);
    }

    #[test]
    fn a_negative_aura_that_ran_out_while_the_pet_was_away_is_gone() {
        let spent = aura(PRIEST, 20_000_000, 0, 0);
        assert!(restored(spent, PET, 3, false, SAVED_AT, SAVED_AT + AWAY).is_none());
    }

    #[test]
    fn a_negative_aura_under_a_second_from_its_end_is_gone_even_after_no_time_away() {
        let ending = aura(PRIEST, 800_000, 0, 0);
        assert!(restored(ending, PET, 3, false, SAVED_AT, SAVED_AT + 100_000).is_none());
        let back = restored(
            aura(PRIEST, 1_500_000, 0, 0),
            PET,
            3,
            false,
            SAVED_AT,
            SAVED_AT + 100_000,
        )
        .expect("a debuff with a whole second left returns");
        assert_eq!(
            back.expires_at.to_micros_since_unix_epoch(),
            SAVED_AT + 100_000 + 1_500_000,
            "vmangos keeps the milliseconds left at the save when no whole second has passed"
        );
    }

    #[test]
    fn an_aura_without_expiry_returns_without_expiry() {
        for positive in [true, false] {
            let mut lasting = aura(PET, 0, 0, 0);
            lasting.expires_at = at(i64::MAX);
            let back = restored(lasting, PET, 3, positive, SAVED_AT, SAVED_AT + AWAY)
                .expect("a lasting Aura returns");
            assert_eq!(back.expires_at.to_micros_since_unix_epoch(), i64::MAX);
        }
    }

    #[test]
    fn a_restored_aura_keeps_its_slot_unless_another_spell_holds_it() {
        assert_eq!(restored_slot(3, 1243, &[]), Some(3));
        assert_eq!(restored_slot(3, 1243, &[(3, 1243)]), Some(3));
        assert_eq!(restored_slot(3, 1243, &[(3, 99), (0, 98)]), Some(1));
        assert_eq!(restored_slot(40, 1243, &[(40, 99)]), Some(32));
        assert_eq!(restored_slot(u8::MAX, 1243, &[(3, 99)]), Some(u8::MAX));
        let full: Vec<(u8, u32)> = (0..BUFF_SLOT_COUNT).map(|slot| (slot, 99)).collect();
        assert_eq!(restored_slot(3, 1243, &full), None);
    }

    #[test]
    fn the_pet_keeps_no_passive_channelled_pet_area_or_foreign_single_target_aura() {
        let buff = Spell::blank(1243, "Power Word: Fortitude");
        assert!(kept_by_pet(&buff, false));
        let passive = Spell {
            attributes: SPELL_ATTR_PASSIVE,
            ..Spell::blank(1, "passive")
        };
        let channel = Spell {
            cast_flags: lyracore_shared::spell::taxonomy::CAST_FLAG_CHANNELED,
            ..Spell::blank(2, "channel")
        };
        let pet_area = Spell {
            cast_flags: CAST_FLAG_PET_AREA_AURA,
            ..Spell::blank(3, "pet area")
        };
        let single = Spell {
            custom_flags: SINGLE_TARGET_AURA,
            ..Spell::blank(4, "single target")
        };
        for spell in [&passive, &channel, &pet_area] {
            assert!(!kept_by_pet(spell, true), "{}", spell.name);
        }
        assert!(!kept_by_pet(&single, false));
        assert!(kept_by_pet(&single, true));
    }
}
