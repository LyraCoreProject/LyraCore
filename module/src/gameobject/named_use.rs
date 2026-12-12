//! Template scripts invoked by GameObject::Use before ordinary type dispatch.
use spacetimedb::ReducerContext;

use super::{game_gameobject_trap, GameObject};
use crate::creatures::{eventai::mobility::SummonDespawn, place_temporary_summon, SummonLocation};
use crate::skill::{game_player_skill, skill_line::ENGINEERING};
use crate::{quest, spell, WorldEntity};

fn eligible_engineer(current: u16, permanent: i16, knows_recipe: bool) -> bool {
    !knows_recipe && i32::from(current) + i32::from(permanent) >= 300
}

pub(super) fn repair_bot(ctx: &ReducerContext, user: &WorldEntity) -> Result<(), String> {
    let Some(skill) = ctx
        .db
        .game_player_skill()
        .by_character()
        .filter(user.guid)
        .find(|skill| skill.skill_line == ENGINEERING)
    else {
        return Ok(());
    };
    // Player::GetSkillValueBase includes permanent bonuses but excludes temporary ones.
    let (_, permanent) = crate::skill::skill_bonuses(ctx, user.guid, ENGINEERING);
    if eligible_engineer(
        skill.current,
        permanent,
        spell::knows_spell(ctx, user.guid, 22704),
    ) {
        let cast = spell::CastRequest::new(user.guid, 22864, user.level as u8, user.guid);
        spell::begin_cast(ctx, &cast, spell::CreatureSpellCasterAdmission::Living)?;
    }
    Ok(())
}

pub(super) fn iruxos(ctx: &ReducerContext, user: &WorldEntity) -> Result<(), String> {
    let spirit = place_temporary_summon(
        ctx,
        user,
        11876,
        SummonLocation {
            x: -346.84,
            y: 1765.13,
            z: 138.39,
            orientation: 5.91,
            lifetime_ms: 15_000,
            despawn: SummonDespawn::TimedOutOfCombat,
        },
    )?;
    crate::combat::arm_creature_engagement(ctx, spirit, user.guid, true);
    Ok(())
}

pub(super) fn tablet_of_theka(ctx: &ReducerContext, player: u64, object: u64) {
    if quest::quest_is_incomplete(ctx, player, 2936) {
        quest::event_happened(ctx, player, 2936);
    }
    crate::native::object::text_menu(ctx, player, object, 1653);
}

pub(super) fn silithyst(
    ctx: &ReducerContext,
    user: &WorldEntity,
    object: GameObject,
) -> Result<(), String> {
    const CARRY: u32 = 29519;
    if spell::auras_on(ctx, user.guid).any(|a| a.spell_id == CARRY && a.effect_id & 3 == 0) {
        return Ok(());
    }
    spell::cast_triggered(ctx, user.guid, CARRY, user.level as u8, user.guid)?;
    if object.template_entry == 181597 {
        super::remove_from_script(ctx, &object)?;
    } else {
        super::deactivate_from_script(ctx, object, 0);
    }
    Ok(())
}

/// Even a pod with no spell consumes the interaction. Only a trapped pod deactivates.
pub(super) fn warpwood_pod(
    ctx: &ReducerContext,
    user: &WorldEntity,
    trap_entry: u32,
) -> Result<bool, String> {
    let Some(trap) = ctx
        .db
        .game_gameobject_trap()
        .entry()
        .find(trap_entry)
        .filter(|trap| trap.entry != 0 && trap.spell_id != 0)
    else {
        return Ok(false);
    };
    spell::cast_triggered(ctx, user.guid, trap.spell_id, user.level as u8, user.guid)?;
    Ok(true)
}

fn crate_roll(count: u32, kind: u32) -> (u32, u32) {
    (1 + count % 4, [10441, 10461, 10536][(kind % 3) as usize])
}

pub(super) fn supply_crate(ctx: &ReducerContext, user: &WorldEntity) -> Result<(), String> {
    let at = crate::world::position(ctx, user);
    // go_supply_crateAI rolls the species once, then offsets each creature independently.
    let (count, entry) = crate_roll(ctx.random(), ctx.random());
    for _ in 0..count {
        place_temporary_summon(
            ctx,
            user,
            entry,
            SummonLocation {
                x: at.x + (ctx.random::<u32>() % 3) as f32,
                y: at.y + (ctx.random::<u32>() % 3) as f32,
                z: at.z,
                orientation: 1.0,
                lifetime_ms: 3_600_000,
                despawn: SummonDespawn::WithCorpse,
            },
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repair_bot_checks_permanent_engineering_and_known_recipe() {
        assert!(!eligible_engineer(299, 0, false));
        assert!(eligible_engineer(300, 0, false));
        assert!(eligible_engineer(285, 15, false));
        assert!(!eligible_engineer(300, 15, true));
    }

    #[test]
    fn a_supply_crate_rolls_one_species_and_one_to_four_creatures() {
        for (kind, entry) in [(0, 10441), (1, 10461), (2, 10536)] {
            for count in 1..=4 {
                assert_eq!(crate_roll(count - 1, kind), (count, entry));
            }
        }
    }
}
