use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::CAST_FLAG_JUDGEMENT_OF_COMMAND;
use spacetimedb::{log, ReducerContext};

use super::resolve::{resolve_trigger_cast, CastRequest};
use crate::{game_spell, game_spell_effect, game_world_entity, Spell};

const SPELL_FAMILY_PALADIN: u8 = 10;
// vmangos SpellEntry::IsSealSpell: CF_PALADIN_SEAL_OF_THE_CRUSADER, _SEAL_OF_COMMAND and _SEALS.
const SEAL_FAMILY_FLAGS: u64 = 0x0000_0200 | 0x0200_0000 | 0x0800_0000;
// vmangos CF_PALADIN_JUDGEMENT_OF_RIGHTEOUSNESS; every spell with it has icon 25.
const CF_PALADIN_JUDGEMENT_OF_RIGHTEOUSNESS: u64 = 0x0000_0400;
// vmangos reads a Seal's Judgement from its third effect, EFFECT_INDEX_2.
const JUDGEMENT_EFFECT_INDEX: u8 = 2;

/// vmangos `Spell::EffectScriptEffect` for Judgement: the caster's Seal ends and the caster casts
/// the Judgement the Seal names at the target. Without such a Seal nothing happens.
pub(super) fn cast_seal_judgement(ctx: &ReducerContext, caster_guid: u64, target_guid: u64) {
    let entities = ctx.db.game_world_entity();
    let (Some(caster), Some(target)) = (
        entities.guid().find(caster_guid),
        entities.guid().find(target_guid),
    ) else {
        return;
    };
    if target.dead {
        return;
    }
    let Some((seal, judgement)) = crate::spell::auras_on(ctx, caster_guid)
        .find_map(|aura| seal_judgement(ctx, aura.spell_id).map(|spell| (aura.spell_id, spell)))
    else {
        return;
    };
    crate::spell::shed_auras(
        ctx,
        crate::spell::auras_on(ctx, caster_guid)
            .filter(|aura| aura.spell_id == seal)
            .collect(),
    );
    let level = u8::try_from(caster.level).unwrap_or(u8::MAX);
    if let Err(err) = resolve_trigger_cast(
        ctx,
        &CastRequest::new(caster_guid, judgement, level, target_guid),
    ) {
        log::info!("Seal {seal} Judgement {judgement} at {target_guid} did not resolve: {err}");
    }
}

/// vmangos `SPELL_SEAL`: a caster holds one Seal at a time.
pub(super) fn is_seal(hdr: &Spell) -> bool {
    hdr.family_name == SPELL_FAMILY_PALADIN && hdr.family_flags & SEAL_FAMILY_FLAGS != 0
}

/// vmangos `Spell::DoAllEffectOnTarget` gives Judgement of Righteousness the melee ability proc
/// flags, though it is a magic Spell.
pub(super) fn is_judgement_of_righteousness(hdr: &Spell) -> bool {
    hdr.family_name == SPELL_FAMILY_PALADIN
        && hdr.family_flags & CF_PALADIN_JUDGEMENT_OF_RIGHTEOUSNESS != 0
}

/// The Judgement spell a Seal names, vmangos `CalculateSimpleValue(EFFECT_INDEX_2)` above 1.
fn seal_judgement(ctx: &ReducerContext, spell_id: u32) -> Option<u32> {
    ctx.db
        .game_spell()
        .spell_id()
        .find(spell_id)
        .filter(is_seal)?;
    ctx.db
        .game_spell_effect()
        .id()
        .find(packed_spell_effect_id(spell_id, JUDGEMENT_EFFECT_INDEX))
        .and_then(|effect| u32::try_from(effect.base_points).ok())
        .filter(|&judgement| judgement > 1)
}

/// vmangos `PaladinJudgementOfCommandDamageScript` halves the base damage against a target that is
/// not stunned.
pub(super) fn base_points_against(
    ctx: &ReducerContext,
    hdr: &Spell,
    target_guid: u64,
    points: i32,
) -> i32 {
    if hdr.cast_flags & CAST_FLAG_JUDGEMENT_OF_COMMAND != 0
        && !crate::spell::is_stunned(ctx, target_guid)
    {
        points / 2
    } else {
        points
    }
}
