//! Death removal in Aura::HandlePeriodicTriggerSpell and Aura::HandleDummy.
use spacetimedb::{log, ReducerContext};

use super::{
    cast::resolve::{apply_script_auras, CastOrigin},
    cast_aura_triggered, cast_triggered,
    tables::Shed,
};
use crate::{
    game_spell, game_world_entity, helpers::in_same_partition, Aura, Spell, SpellCastEvent,
    WorldEntity,
};

#[derive(Debug, PartialEq, Eq)]
enum Trigger {
    Explosion,
    Mushroom,
    Mark(u32),
}

fn trigger(spell: u32, index: u8, cause: Shed) -> Option<Trigger> {
    if cause != Shed::Death {
        return None;
    }
    // Only the periodic effect of Burning Adrenaline explodes. The other
    // two rows can be removed in either order without firing it again.
    match (spell, index) {
        (23620, 2) => Some(Trigger::Explosion),
        (24906, 0) => Some(Trigger::Mushroom),
        (25042, 0) => Some(Trigger::Mark(25040)),
        (23183, 0) => Some(Trigger::Mark(23182)),
        _ => None,
    }
}

// ObjectAccessor::GetUnit searches players globally and creatures on the target's map.
fn mark_caster(target: &WorldEntity, caster: Option<WorldEntity>) -> Option<WorldEntity> {
    caster.filter(|unit| {
        unit.is_player() || in_same_partition(unit, target.map_id, target.instance_id)
    })
}

// Nature self-casts even if the original caster vanished. Frost checks GetCaster first.
fn show_mark(child: &Spell, has_caster: bool) -> bool {
    (child.spell_id == 25040 || has_caster) && CastOrigin::Triggered.sends_launch(child)
}

// HandleChannelDeathItem pays the aura caster, who need not have dealt the killing blow.
// A simultaneous Drain Soul and Shadowburn grant just one shard to that Warlock.
pub(super) fn death_items(ctx: &ReducerContext, shed: &[Aura]) {
    use crate::{combat::SOUL_SHARD_ENTRY, game_creature_template};
    let mut shards = std::collections::BTreeSet::new();
    for a in shed
        .iter()
        .filter(|a| a.eff_kind == super::A_FLAG && a.eff_p1 == 86 && a.amount > 0 && a.eff_p0 > 0)
    {
        let Some(caster) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(a.caster_guid)
            .filter(|c| c.is_player())
        else {
            continue;
        };
        let Some(victim) = ctx.db.game_world_entity().guid().find(a.target_guid) else {
            continue;
        };
        if !in_same_partition(&caster, victim.map_id, victim.instance_id) {
            continue;
        }
        let item = a.eff_p0 as u32;
        if item == SOUL_SHARD_ENTRY {
            if crate::xp::is_grey_kill(caster.level, victim.level) || !shards.insert(caster.guid) {
                continue;
            }
            if !victim.is_player()
                && (victim.owner_guid != 0
                    || victim.no_kill_reward
                    || !crate::loot::tag::tapped_by(ctx, victim.guid, caster.guid)
                    || ctx
                        .db
                        .game_creature_template()
                        .entry()
                        .find(victim.entry)
                        .is_some_and(|t| {
                            !t.gives_kill_xp()
                                || t.creature_type == lyracore_shared::spell::taxonomy::TOTEM_TYPE
                        }))
            {
                continue;
            }
        }
        if let Err(reason) =
            crate::items::request_grant_item(ctx, caster.guid, item, a.amount as u32, None)
        {
            log::debug!(
                "death item {item} for {} refused: {}",
                caster.guid,
                reason.detail
            );
        }
    }
}

pub(super) fn removed(ctx: &ReducerContext, aura: &Aura, cause: Shed) {
    let Some(action) = trigger(aura.spell_id, (aura.effect_id & 3) as u8, cause) else {
        return;
    };
    let units = ctx.db.game_world_entity();
    let Some(target) = units.guid().find(aura.target_guid) else {
        return;
    };
    let guid = target.guid;
    let level = target.level as u8;
    let result = match action {
        Trigger::Explosion => cast_triggered(ctx, guid, 23478, level, guid),
        // spell_mod permits Summon Putrid Mushroom to be cast while dead.
        Trigger::Mushroom => cast_aura_triggered(ctx, aura.spell_id, guid, 24904, level, guid, 0)
            .map_err(String::from),
        Trigger::Mark(child) => {
            // The dead unit self-casts, but SpellCaster::CastSpell inherits
            // the aura caster. Frost checks GetCaster before casting, and
            // EffectApplyAura needs that original caster for either mark.
            // Place the persistent dummy directly since ordinary triggered
            // casts skip dead recipients.
            let original = mark_caster(&target, units.guid().find(aura.caster_guid));
            if let Some(header) = ctx
                .db
                .game_spell()
                .spell_id()
                .find(child)
                .filter(|spell| show_mark(spell, original.is_some()))
            {
                let launch = SpellCastEvent {
                    target_guid: guid,
                    cooldown_ms: header.cooldown_ms,
                    ..SpellCastEvent::signal(ctx, guid, child, super::SpellCastEventKind::Go)
                };
                crate::native::spell::cast_launch(
                    ctx,
                    &launch,
                    None,
                    &[(guid, 0)],
                    true,
                    super::CAST_MISS_NONE,
                );
            }
            if let Some(caster) = original {
                apply_script_auras(ctx, child, guid, &caster, false);
            }
            return;
        }
    };
    if let Err(error) = result {
        log::info!("death trigger {} on {guid} failed: {error}", aura.spell_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn death_marks_show_visible_self_casts_with_a_caster_guard_only_for_frost() {
        for id in [25040, 23182] {
            let mut child = Spell::blank(id, "Mark");
            assert!(!show_mark(&child, true));
            child.visual_id = 1;
            assert!(show_mark(&child, true));
            assert_eq!(show_mark(&child, false), id == 25040);
        }
    }

    #[test]
    fn adrenaline_explodes_once_from_the_periodic_effect() {
        let actions: Vec<_> = [1, 2, 0]
            .into_iter()
            .filter_map(|index| trigger(23620, index, Shed::Death))
            .collect();
        assert_eq!(actions, [Trigger::Explosion]);
    }

    #[test]
    fn dragon_pulses_choose_the_mushroom_or_persistent_mark() {
        assert_eq!(trigger(24906, 0, Shed::Death), Some(Trigger::Mushroom));
        assert_eq!(trigger(25042, 0, Shed::Death), Some(Trigger::Mark(25040)));
        assert_eq!(trigger(23183, 0, Shed::Death), Some(Trigger::Mark(23182)));
        for child in [24904, 25040, 23182, 23478] {
            assert_eq!(trigger(child, 0, Shed::Death), None);
        }
    }

    #[test]
    fn marks_require_a_resolvable_caster_even_when_the_dragon_is_dead() {
        let target = WorldEntity::blank(1, 1, 0, [0.; 4]);
        assert!(mark_caster(&target, None).is_none());
        let mut dragon = WorldEntity::blank(2, 1, 0, [0.; 4]);
        dragon.dead = true;
        assert!(mark_caster(&target, Some(dragon)).is_some());
        let other = WorldEntity::blank(3, 1, 2, [0.; 4]);
        assert!(mark_caster(&target, Some(other)).is_none());
    }

    #[test]
    fn ordinary_removal_never_fires_death_triggers() {
        for (spell, index) in [(23620, 2), (24906, 0), (25042, 0), (23183, 0)] {
            for cause in [
                Shed::Removal,
                Shed::Expiry,
                Shed::Dispel,
                Shed::Cancel,
                Shed::EndingChannel,
                Shed::BeforeProjection,
            ] {
                assert_eq!(trigger(spell, index, cause), None);
            }
        }
    }
}
