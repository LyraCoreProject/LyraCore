use lyracore_shared::{constants::player_flags, packing::power_type};
use spacetimedb::ReducerContext;

use super::{auras_on, A_SELF_RESURRECT, E_SELF_RESURRECT};
use crate::game_world_entity;
use crate::{
    game_self_resurrect_option, game_spell, game_spell_cd, game_spell_effect, SelfResurrectOption,
};

const TWISTING_NETHER_PASSIVE: u32 = 23701;
const TWISTING_NETHER: u32 = 23700;
const REINCARNATION_PASSIVE: u32 = 20608;
const REINCARNATION: u32 = 21169;

// Record the option before death removes the Soulstone aura.
pub(crate) fn record_self_resurrect_option(ctx: &ReducerContext, character_guid: u64) {
    let mut chosen = None;
    for aura in auras_on(ctx, character_guid) {
        // Player::SelectResurrectionSpellId lets a successful roll replace a
        // Soulstone and skips later Soulstones once Twisting Nether wins.
        if aura.spell_id == TWISTING_NETHER_PASSIVE
            && aura.eff_kind == super::A_FLAG
            && super::rolls::integer_roll(ctx, character_guid, 99) < 10
        {
            chosen = Some(TWISTING_NETHER);
            break;
        }
        if aura.eff_kind == A_SELF_RESURRECT && aura.eff_p0 > 0 {
            chosen = chosen.max(Some(aura.eff_p0 as u32));
        }
    }
    let chosen =
        chosen.or_else(|| reincarnation_ready(ctx, character_guid).then_some(REINCARNATION));
    SelfResurrectOption::set(ctx, character_guid, chosen);
}

fn reincarnation_ready(ctx: &ReducerContext, character_guid: u64) -> bool {
    super::knows_spell(ctx, character_guid, REINCARNATION_PASSIVE)
        && ctx.db.game_spell().spell_id().find(REINCARNATION).is_some()
        && prepare_self_resurrect_reagents(ctx, character_guid, REINCARNATION).is_ok()
}

fn prepare_self_resurrect_reagents(
    ctx: &ReducerContext,
    character_guid: u64,
    spell_id: u32,
) -> Result<crate::items::ItemStoragePlan, crate::Refusal> {
    if ctx
        .db
        .game_spell_cd()
        .by_caster()
        .filter(&character_guid)
        .any(|cd| cd.spell_id == spell_id && cd.ready_at > crate::time::now(ctx))
    {
        return Err("self-resurrection spell is on cooldown".into());
    }
    let _ = crate::helpers::live_entity(ctx, character_guid)?;
    let mut plan = crate::items::ItemStoragePlan::read(ctx, character_guid);
    for (entry, count) in super::recipe_reagents(ctx, spell_id) {
        plan.consume(entry, count).map_err(String::from)?;
    }
    Ok(plan)
}

pub(crate) fn do_self_resurrect(
    ctx: &ReducerContext,
    character_guid: u64,
) -> Result<(), crate::Refusal> {
    let entities = ctx.db.game_world_entity();
    let mut character = entities
        .guid()
        .find(character_guid)
        .ok_or_else(|| "caller not in world".to_string())?;
    if !character.dead {
        return Err("caller is not dead".into());
    }
    if character.player_flags & player_flags::GHOST != 0 {
        return Err("caller is a ghost".into());
    }
    let option = ctx
        .db
        .game_self_resurrect_option()
        .character_guid()
        .find(character_guid)
        .ok_or_else(|| "no Self-Resurrection Option".to_string())?;
    let effect = ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(&option.spell_id)
        .find(|e| e.kind == E_SELF_RESURRECT)
        .ok_or_else(|| format!("spell {} has no self-resurrect effect", option.spell_id))?;

    let header = ctx
        .db
        .game_spell()
        .spell_id()
        .find(option.spell_id)
        .ok_or_else(|| format!("no such spell {}", option.spell_id))?;
    if option.spell_id == REINCARNATION
        && !super::knows_spell(ctx, character_guid, REINCARNATION_PASSIVE)
    {
        return Err("Reincarnation requires the learned spell".into());
    }
    let reagents = prepare_self_resurrect_reagents(ctx, character_guid, option.spell_id)?;
    reagents.commit(ctx).map_err(String::from)?;
    super::cast::start_spell_cooldown(ctx, character_guid, option.spell_id, header.cooldown_ms);

    let max_health = character.max_health;
    let vitals = |pool: crate::world::power_pool::PowerPool| {
        self_resurrect_vitals(
            max_health,
            pool.max,
            pool.power_type,
            effect.base_points,
            effect.p0,
        )
    };
    let health = vitals(character.shown_pool()).0;
    character.set_each_pool(|pool| vitals(pool).1);
    character.health = health;
    character.update(ctx);
    crate::ghost::finish_resurrection(ctx, character_guid);
    crate::native::spell::spell_cooldown(ctx, character_guid, option.spell_id, header.cooldown_ms);
    Ok(())
}

pub(crate) fn self_resurrect_vitals(
    max_health: u32,
    max_power: u32,
    power_kind: u8,
    base_points: i32,
    flat_mana: i32,
) -> (u32, u32) {
    let percent_of =
        |max: u32| (u64::from(max) * u64::from(base_points.unsigned_abs()) / 100) as u32;
    let (health, mana) = if base_points < 0 {
        (base_points.unsigned_abs(), flat_mana.max(0) as u32)
    } else {
        (percent_of(max_health), percent_of(max_power))
    };
    let power = match power_kind {
        power_type::MANA => mana.min(max_power),
        power_type::ENERGY => max_power,
        _ => 0,
    };
    (health.min(max_health).max(1), power)
}

pub(crate) fn clear_resurrect_request_and_option(ctx: &ReducerContext, character_guid: u64) {
    crate::ResurrectRequest::delete(ctx, character_guid);
    SelfResurrectOption::set(ctx, character_guid, None);
}

#[cfg(test)]
mod tests {
    use super::self_resurrect_vitals;
    use lyracore_shared::packing::power_type::{ENERGY, MANA, RAGE};

    // Minor Soulstone 3026 stores raw base -401 for 400 health and 700 mana.
    #[test]
    fn a_negative_base_is_flat_health_and_flat_mana() {
        assert_eq!(
            self_resurrect_vitals(1000, 600, MANA, -400, 700),
            (400, 600)
        );
        assert_eq!(
            self_resurrect_vitals(1000, 2000, MANA, -400, 700),
            (400, 700)
        );
    }

    // Reincarnation 21169 stores raw base 19 for 20 percent of each maximum.
    #[test]
    fn a_positive_base_is_a_percent_of_max() {
        assert_eq!(self_resurrect_vitals(1000, 600, MANA, 20, 0), (200, 120));
    }

    #[test]
    fn health_stays_within_one_and_max() {
        assert_eq!(self_resurrect_vitals(0, 0, MANA, -400, 700), (1, 0));
        assert_eq!(self_resurrect_vitals(300, 0, MANA, -400, 700), (300, 0));
        assert_eq!(self_resurrect_vitals(1000, 600, MANA, 0, 0), (1, 0));
    }

    #[test]
    fn rage_comes_back_empty_and_energy_full() {
        assert_eq!(self_resurrect_vitals(1000, 1000, RAGE, -400, 700), (400, 0));
        assert_eq!(
            self_resurrect_vitals(1000, 100, ENERGY, -400, 700),
            (400, 100)
        );
        assert_eq!(self_resurrect_vitals(1000, 100, ENERGY, 20, 0), (200, 100));
    }
}
