//! OnSummon callbacks for item guardians and the Eye of Naxxramas.
use super::eventai::{self, FollowInstruction, MovementOperation, StartWaypoints, WalkingMode};
use crate::{game_melee_attack, game_world_entity, world, WorldEntity};
use spacetimedb::ReducerContext;

pub(super) fn tentacle(spell: u32, entry: u32) -> bool {
    (spell, entry) == (26391, 15901)
}

pub(super) fn stationary(entry: u32) -> bool {
    matches!(entry, 6066 | 7527)
}

fn helper_target(victim: Option<u64>, mut attackers: impl Iterator<Item = u64>) -> Option<u64> {
    victim.or_else(|| attackers.next())
}

pub(super) fn summoned(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: u32,
    entry: u32,
    guid: u64,
) {
    // TargetDummyScript::OnSummon runs after the AI casts its spawn taunt.
    if entry != 16111 && super::target_dummy::summon_entry(spell) == Some(entry) {
        if let Some(mut dummy) = ctx.db.game_world_entity().guid().find(guid) {
            dummy.faction_template = caster.faction_template;
            dummy.unit_flags = lyracore_shared::constants::unit_flags::PLAYER_CONTROLLED;
            dummy.update(ctx);
        }
    }
    if caster.entry == super::solenor::ENTRY && entry == 14761 && caster.target_guid != 0 {
        crate::combat::arm_creature_engagement(ctx, guid, caster.target_guid, false);
    }
    if entry == 8776 {
        let _ = eventai::mobility::set_react_state(ctx, guid, super::CreatureReactState::Defensive);
    } else if matches!(entry, 2675 | 8836) {
        let _ =
            eventai::mobility::set_react_state(ctx, guid, super::CreatureReactState::Aggressive);
    } else if stationary(entry) {
        eventai::mobility::set_guardian_stay(ctx, guid, true);
        let _ = eventai::mobility::set_react_state(ctx, guid, super::CreatureReactState::Passive);
    } else if tentacle(spell, entry) || entry == 11199 {
        // place_guardian saved the summon position before inserting the guardian.
        eventai::mobility::set_guardian_stay(ctx, guid, true);
    } else if spell == 16381 && entry == 10408 {
        let attacks = ctx.db.game_melee_attack();
        if let Some(target) = helper_target(
            attacks
                .attacker_guid()
                .find(caster.guid)
                .map(|a| a.target_guid),
            attacks
                .by_target()
                .filter(caster.guid)
                .map(|a| a.attacker_guid),
        ) {
            crate::combat::arm_creature_engagement(ctx, guid, target, true);
        }
    } else if spell == 17166 {
        yeti(ctx, guid);
    }
}

fn cannon_arc(heading: f32, dx: f32, dy: f32) -> bool {
    let (sin, cos) = heading.sin_cos();
    dx * cos + dy * sin >= (dx * sin - dy * cos).abs()
}

pub(super) fn cannons(ctx: &ReducerContext, scope: &super::TickScope) {
    use spacetimedb::rand::Rng;
    for gun in ctx.db.game_world_entity().by_entry().filter(11199u32) {
        if gun.dead
            || !scope.owns(gun.guid, gun.instance_id)
            || crate::spell::is_non_melee_spell_casting(ctx, gun.guid)
        {
            continue;
        }
        let at = world::position(ctx, &gun);
        let mut targets = Vec::new();
        for target in
            crate::helpers::area_candidates(ctx, gun.map_id, gun.instance_id, at.x, at.y, 40.)
        {
            if target.dead || target.guid == gun.guid {
                continue;
            }
            let to = world::position(ctx, &target);
            if cannon_arc(at.orientation, to.x - at.x, to.y - at.y)
                && world::distance_sq(ctx, &gun, &target) <= 1600.
                && crate::combat::valid_attack_target(ctx, &gun, &target)
                && crate::nav::unit_los(ctx, &gun, at.point(), target.guid, to.point())
            {
                targets.push(target.guid);
            }
        }
        if !targets.is_empty() {
            targets.sort_unstable();
            super::ahnqiraj::cast(
                ctx,
                &gun,
                17501,
                targets[ctx.rng().gen_range(0..targets.len())],
                crate::spell::CreatureSpellStartMode::Direct,
            );
        }
    }
}

#[test]
fn crimson_cannon_only_fires_inside_its_owners_forward_quarter_turn() {
    assert!(cannon_arc(0., 10., 9.));
    assert!(!cannon_arc(0., 9., 10.));
    assert!(!cannon_arc(0., -1., 0.));
    assert!(cannon_arc(std::f32::consts::FRAC_PI_2, 0., 10.));
}

fn chase(area: u32) -> Option<(u32, u32)> {
    match area {
        541 => Some((10977, 6314)),
        976 => Some((7583, 6301)),
        2255 => Some((10978, 6306)),
        _ => None,
    }
}

fn yeti(ctx: &ReducerContext, guid: u64) {
    use crate::encounter::dungeons::dialogue::say_by_guid;
    let units = ctx.db.game_world_entity();
    let Some(yeti) = units.guid().find(guid) else {
        return;
    };
    say_by_guid(ctx, guid, 6327);
    say_by_guid(ctx, guid, 9055);
    let at = world::position(ctx, &yeti);
    let Some((entry, text)) =
        crate::terrain::area_id_at_height(ctx, yeti.map_id, at.x, at.y, at.z).and_then(chase)
    else {
        return;
    };
    let distance = |u: &WorldEntity| world::distance_sq(ctx, &yeti, u);
    let Some(npc) = units
        .by_entry()
        .filter(entry)
        .filter(|u| {
            !u.dead
                && crate::helpers::in_same_partition(u, yeti.map_id, yeti.instance_id)
                && distance(u) <= 900.
        })
        .min_by(|a, b| {
            distance(a)
                .total_cmp(&distance(b))
                .then(a.guid.cmp(&b.guid))
        })
    else {
        return;
    };
    eventai::movement::follow(
        ctx,
        guid,
        &npc,
        FollowInstruction {
            offset_bits: 0.6f32.to_bits(),
            angle_bits: std::f32::consts::PI.to_bits(),
            random_angle: false,
        },
    );
    say_by_guid(ctx, npc.guid, text);
    let revision = eventai::current_definition_revision(ctx, npc.guid);
    eventai::movement::apply(
        ctx,
        npc.guid,
        revision,
        MovementOperation::SetWalking(WalkingMode::RunByDefault),
    );
    eventai::movement::apply(
        ctx,
        npc.guid,
        revision,
        MovementOperation::StartWaypoints(StartWaypoints {
            origin: 0,
            point: 0,
            delay_ms: 0,
            repeat: false,
            guid: 0,
            entry: 0,
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn earthgrab_stays_passive_and_expires_on_the_guardian_clock_in_combat() {
        assert!(stationary(6066));
        assert!(!stationary(8836));
        assert_eq!(lyracore_shared::spell::companion_entry(8376), Some(6066));
        assert_eq!(
            eventai::mobility::summon_lifetime_after(false, 30_000, 30_000, 29_999),
            Some(1)
        );
        assert_eq!(
            eventai::mobility::summon_lifetime_after(false, 30_000, 1, 1),
            None
        );
    }
    #[test]
    fn rockwings_take_the_eyes_victim_then_its_first_attacker() {
        assert_eq!(helper_target(Some(4), [1, 2].into_iter()), Some(4));
        assert_eq!(helper_target(None, [1, 2].into_iter()), Some(1));
        assert_eq!(helper_target(None, std::iter::empty()), None);
    }
    #[test]
    fn tentacle_call_holds_only_the_summoned_tentacle_at_its_origin() {
        assert!(tentacle(26391, 15901));
        assert!(!tentacle(26391, 10408));
        assert!(!tentacle(16381, 15901));
    }
    #[test]
    fn yeti_chases_the_local_quest_npc_and_selects_their_response() {
        assert_eq!(chase(541), Some((10977, 6314)));
        assert_eq!(chase(976), Some((7583, 6301)));
        assert_eq!(chase(2255), Some((10978, 6306)));
        assert_eq!(chase(0), None);
    }
}
