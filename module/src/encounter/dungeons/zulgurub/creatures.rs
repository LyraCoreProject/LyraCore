//! Zul'Gurub ScriptedAI callbacks (vMaNGOS d9173eca). The named spell pass
//! owns combat timers. The totem may have no melee row of its own.
use super::super::dialogue;
use super::{encounter, get_encounter_data, jeklik, living, DONE, MAP};
use crate::creatures::{
    eventai::{
        mobility::{game_creature_ai_summon_origin, SummonDespawn},
        RelayFlagOperation,
    },
    place_temporary_summon,
    presentation::apply_relay_unit_flags,
    SummonLocation, TickScope,
};
use crate::spell::{self, CastRequest, CreatureSpellCasterAdmission};
use crate::{
    game_aura, game_gameobject, game_melee_attack, game_spell, game_world_entity, threat,
    WorldEntity,
};
use lyracore_shared::constants::unit_flags::NOT_SELECTABLE;
use spacetimedb::ReducerContext;

const JINDO: u32 = 11380;
const TOTEM: u32 = 15112;
const SHADE: u32 = 14986;
const SPIRIT: u32 = 15009;
const HEX: u32 = 17172;
const BRAIN_WASH: u32 = 24261;

// Only replace conflicting casts. Preserve any imported spawn, root, avoidance and evade rules.
pub(crate) fn replaces(entry: u32, rule: u64) -> bool {
    matches!((entry, rule), (TOTEM, 1511202) | (11352, 1135201 | 1135204))
}

pub(super) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    const SPAWNING: u32 = 2;
    let flags = match unit.entry {
        jeklik::RIDER => {
            jeklik::created(ctx, unit);
            NOT_SELECTABLE
        }
        SPIRIT => NOT_SELECTABLE | SPAWNING,
        SHADE => {
            spell::cast::resolve::apply_script_auras(ctx, 24307, unit.guid, unit, true);
            return;
        }
        _ => return,
    };
    if let Err(error) = apply_relay_unit_flags(ctx, unit.guid, flags, RelayFlagOperation::Add) {
        spacetimedb::log::warn!("Zul'Gurub spawn {}: {error}", unit.guid);
    }
}

pub(crate) fn combat(ctx: &ReducerContext, unit: &WorldEntity, engaged: bool) {
    match unit.entry {
        jeklik::BOSS => jeklik::combat(ctx, unit, engaged),
        JINDO if engaged => dialogue::say_by_guid(ctx, unit.guid, 10449),
        14510 => eggs(ctx, unit, engaged),
        _ => {}
    }
}

fn eggs(ctx: &ReducerContext, boss: &WorldEntity, engaged: bool) {
    const SPIDER: u32 = 15041;
    let at = crate::world::position(ctx, boss);
    let mut eggs: Vec<_> = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((179985u32, MAP, boss.instance_id))
        .filter(|egg| egg.state == u8::from(engaged))
        .filter_map(|egg| {
            let distance = (egg.x - at.x).powi(2) + (egg.y - at.y).powi(2) + (egg.z - at.z).powi(2);
            (distance <= 170.0_f32.powi(2)).then_some((distance, egg))
        })
        .collect();
    if !engaged {
        for (_, mut egg) in eggs {
            egg.state = 1;
            egg.update(ctx);
        }
        let origins = ctx.db.game_creature_ai_summon_origin();
        for spider in ctx.db.game_world_entity().by_entry().filter(SPIDER) {
            if spider.instance_id == boss.instance_id
                && origins
                    .creature_guid()
                    .find(spider.guid)
                    .is_some_and(|origin| origin.summoner_guid == boss.guid)
            {
                crate::creatures::despawn_creature_entity(ctx, spider.guid);
            }
        }
        return;
    }
    dialogue::say_by_guid(ctx, boss.guid, 10448);
    let request = CastRequest::new(boss.guid, 24083, boss.level as u8, boss.guid);
    let _ = spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living);
    let mut attackers = threat::ranked(ctx, boss.guid);
    // On an opening pull the melee row can precede the first threat row.
    if attackers.is_empty() {
        if let Some(row) = ctx.db.game_melee_attack().attacker_guid().find(boss.guid) {
            attackers.push((row.target_guid, 0));
        }
    }
    eggs.sort_by(|(a, left), (b, right)| a.total_cmp(b).then_with(|| left.guid.cmp(&right.guid)));
    for (_, mut egg) in eggs.into_iter().take(4) {
        egg.state = 0;
        let egg = egg.update(ctx);
        let location = SummonLocation {
            x: egg.x,
            y: egg.y,
            z: egg.z,
            orientation: 0.0,
            lifetime_ms: 15000,
            despawn: SummonDespawn::TimedOutOfCombat,
        };
        match place_temporary_summon(ctx, boss, SPIDER, location) {
            Ok(guid) => {
                if !attackers.is_empty() {
                    let target = attackers[ctx.random::<u32>() as usize % attackers.len()].0;
                    crate::combat::arm_creature_engagement(ctx, guid, target, true);
                }
            }
            Err(error) => spacetimedb::log::warn!("Mar'li egg {}: {error}", egg.guid),
        }
    }
}

fn priest(aspect: u32) -> Option<u32> {
    match aspect {
        24687 => Some(jeklik::BOSS),
        24688 => Some(14507),
        24686 => Some(14510),
        24689 => Some(14509),
        24690 => Some(14515),
        _ => None,
    }
}

pub(crate) fn cast_enabled(ctx: &ReducerContext, boss: &WorldEntity, spell: u32) -> bool {
    if spell == 24262 {
        return boss.map_id == MAP
            && boss.instance_id != 0
            && threat::ranked(ctx, boss.guid).len() >= 2;
    }
    priest(spell).and_then(encounter).is_none_or(|id| {
        boss.map_id == MAP
            && boss.instance_id != 0
            && get_encounter_data(ctx, boss.instance_id, id) != DONE
    })
}

pub(crate) fn cast_started(ctx: &ReducerContext, unit: &WorldEntity, spell: u32) {
    // 24262 is instant. The importer leaves unslotted totem effects as scripted.
    if (unit.entry, spell) == (JINDO, 24262) {
        if let Some(header) = ctx.db.game_spell().spell_id().find(spell) {
            if let Err(error) = crate::creatures::eventai::mobility::place_totem(
                ctx,
                unit,
                TOTEM,
                4000,
                header.duration_ms,
                None,
                spell,
            ) {
                spacetimedb::log::warn!("Brain Wash Totem: {error}");
            }
        }
    }
    if matches!((unit.entry, spell), (15114, 22421) | (11352, 11130 | 16508)) {
        threat::scale_all_threat(
            ctx,
            threat::ScaleAllThreat {
                creature_guid: unit.guid,
                percent: -100,
            },
        );
    }
}

// SelectAttackingTarget rolls once over the entire list, including pets.
// An unsuitable draw waits for another update, even if other players qualify.
fn brain_wash_target(
    ranked: &[(u64, i64)],
    roll: impl FnOnce() -> u32,
    player: impl FnOnce(u64) -> bool,
    mut has: impl FnMut(u64, u32) -> bool,
) -> Option<u64> {
    if ranked.len() < 2 {
        return None;
    }
    let (guid, _) = ranked[roll() as usize % ranked.len()];
    (player(guid) && !has(guid, HEX) && !has(guid, BRAIN_WASH)).then_some(guid)
}

fn brain_wash(ctx: &ReducerContext, totem: &WorldEntity) {
    let units = ctx.db.game_world_entity();
    let Some(boss) =
        living(ctx, totem, JINDO).filter(|boss| crate::combat::is_engaged(ctx, boss.guid))
    else {
        crate::creatures::despawn_creature_entity(ctx, totem.guid);
        return;
    };
    if spell::is_non_melee_spell_casting(ctx, totem.guid)
        || ctx.db.game_aura().by_caster().filter(totem.guid).any(|a| {
            a.spell_id == BRAIN_WASH && units.guid().find(a.target_guid).is_some_and(|p| !p.dead)
        })
    {
        return;
    }
    let Some(target) = brain_wash_target(
        &threat::ranked(ctx, boss.guid),
        || ctx.random(),
        |guid| units.guid().find(guid).is_some_and(|unit| unit.is_player()),
        |guid, spell| spell::has_aura(ctx, guid, spell),
    ) else {
        return;
    };
    let request = CastRequest::new(totem.guid, BRAIN_WASH, totem.level as u8, target);
    let _ = spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living);
}

pub(crate) fn doctor_died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    let Some(doctor) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(death.creature_guid)
        .filter(|unit| unit.map_id == MAP)
    else {
        return;
    };
    let victim = if death.killer_guid != 0 {
        death.killer_guid
    } else {
        death.current_target_guid
    };
    if victim == 0 {
        return;
    }
    let at = crate::world::position(ctx, &doctor);
    let location = SummonLocation {
        x: at.x,
        y: at.y,
        z: at.z,
        orientation: at.orientation,
        lifetime_ms: 25000,
        despawn: SummonDespawn::TimedOrDead,
    };
    match place_temporary_summon(ctx, &doctor, SPIRIT, location) {
        Ok(guid) => {
            crate::combat::arm_creature_engagement(ctx, guid, victim, true);
        }
        Err(error) => spacetimedb::log::warn!("Voodoo Spirit: {error}"),
    }
}

fn explode(ctx: &ReducerContext, spirit: &WorldEntity, victim: u64) {
    let Some(target) = ctx.db.game_world_entity().guid().find(victim) else {
        return;
    };
    let reach = 5.0
        + crate::combat::reach::bounding_radius(ctx, spirit)
        + crate::combat::reach::bounding_radius(ctx, &target);
    if !target.dead
        && target.instance_id == spirit.instance_id
        && target.map_id == MAP
        && crate::world::distance_sq(ctx, spirit, &target) < reach * reach
    {
        let _ = spell::cast_triggered(ctx, victim, 24050, target.level as u8, victim);
        crate::creatures::despawn_creature_entity(ctx, spirit.guid);
    }
}

pub(crate) fn update(ctx: &ReducerContext, scope: &TickScope) {
    for entry in [TOTEM, SHADE, SPIRIT, jeklik::BOSS, jeklik::RIDER] {
        for unit in ctx.db.game_world_entity().by_entry().filter(entry) {
            if unit.dead
                || unit.map_id != MAP
                || unit.instance_id == 0
                || !scope.owns(unit.guid, unit.instance_id)
            {
                continue;
            }
            if matches!(entry, jeklik::BOSS | jeklik::RIDER) {
                jeklik::update(ctx, &unit);
                continue;
            }
            if entry == TOTEM {
                brain_wash(ctx, &unit);
                continue;
            }
            let Some(attack) = ctx.db.game_melee_attack().attacker_guid().find(unit.guid) else {
                continue;
            };
            if entry == SPIRIT {
                explode(ctx, &unit, attack.target_guid);
            } else if spell::has_aura(ctx, attack.target_guid, HEX) {
                threat::scale_selected_threat(
                    ctx,
                    threat::ScaleSelectedThreat {
                        creature_guid: unit.guid,
                        source_guid: attack.target_guid,
                        percent: -100,
                    },
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brain_wash_needs_two_attackers_and_does_not_reroll_rejected_picks() {
        let attackers = [(1, 90), (2, 70), (3, 0), (4, 0), (5, 0)];
        let pick = |n: usize, roll| {
            brain_wash_target(
                &attackers[..n],
                || roll,
                |guid| guid != 3,
                |guid, spell| matches!((guid, spell), (2, HEX) | (4, BRAIN_WASH)),
            )
        };
        assert_eq!(pick(1, 0), None);
        assert_eq!(pick(2, 0), Some(1));
        for roll in 1..=3 {
            assert_eq!(pick(5, roll), None);
        }
        assert_eq!(pick(5, 4), Some(5));
    }

    #[test]
    fn each_aspect_uses_its_priests_instance_field() {
        for (spell, field) in [(24686, 4), (24687, 2), (24688, 3), (24689, 6), (24690, 1)] {
            assert_eq!(
                priest(spell).and_then(encounter),
                Some(super::super::key(MAP, field))
            );
        }
    }

    #[test]
    fn native_casts_leave_the_totems_other_rules_alone() {
        assert!(replaces(TOTEM, 1511202));
        for id in [1511201, 1511204, 1511205, 1511206] {
            assert!(!replaces(TOTEM, id));
        }
        assert!(replaces(11352, 1135204));
        assert!(!replaces(11352, 1511202));
    }
}
