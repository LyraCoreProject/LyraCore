//! world_event_wareffort.cpp: the riflemen, both infantries and the Priestesses of the Moon
//! inherit npc_infantrymanAI::JustDied.
use crate::{encounter::dungeons::dialogue, game_world_entity, spell, WorldEntity};
use lyracore_shared::constants::unit_flags::IN_COMBAT;
use spacetimedb::ReducerContext;

pub(super) const TAUREN_RIFLEMAN: u32 = 15855;
const ORGRIMMAR_INFANTRY: u32 = 15853;
const IRONFORGE_INFANTRY: u32 = 15861;
const PRIESTESS: u32 = 15634;
const SAURFANG: u32 = 14720;
const VENGEANCE: u32 = 26331;

/// The entries whose script derives from npc_infantrymanAI.
pub(super) fn infantry(entry: u32) -> bool {
    matches!(
        entry,
        TAUREN_RIFLEMAN | ORGRIMMAR_INFANTRY | IRONFORGE_INFANTRY | PRIESTESS
    )
}

pub(super) fn infantry_died(ctx: &ReducerContext, guid: u64) {
    let units = ctx.db.game_world_entity();
    let Some(rifleman) = units.guid().find(guid) else {
        return;
    };
    if rifleman.entry == PRIESTESS && crate::game_events::running(ctx, 61) {
        respawn_home(ctx, &rifleman);
    }
    // FindNearestCreature picks a living speaker before checking combat or aura state.
    let Some(saurfang) = super::scourge::nearby(ctx, &rifleman, SAURFANG, 30)
        .first()
        .and_then(|&id| units.guid().find(id))
    else {
        return;
    };
    let Some(cast) = vengeance(&saurfang, spell::has_aura(ctx, saurfang.guid, VENGEANCE)) else {
        return;
    };
    crate::creatures::ignatz::say_to(ctx, saurfang.guid, 11525, guid);
    dialogue::say_to(
        ctx,
        saurfang,
        if ctx.random::<bool>() { 11526 } else { 11529 },
        guid,
    );
    let _ = spell::start_creature_spell(ctx, cast);
}

fn vengeance(saurfang: &WorldEntity, has_vengeance: bool) -> Option<spell::CreatureSpellStart> {
    (saurfang.unit_flags & IN_COMBAT != 0 && !has_vengeance).then_some(spell::CreatureSpellStart {
        caster_guid: saurfang.guid,
        caster_level: saurfang.level as u8,
        spell_id: VENGEANCE,
        mode: spell::CreatureSpellStartMode::Direct,
        target: spell::CreatureSpellTarget::Unit(saurfang.guid),
        interrupt_previous: false,
        admission: spell::CreatureSpellCasterAdmission::Living,
    })
}

#[test]
fn every_infantryman_script_calls_on_saurfang() {
    for entry in [15855, 15853, 15861, 15634] {
        assert!(infantry(entry));
    }
    assert!(!infantry(SAURFANG));
    assert!(!infantry(15854));
}

#[test]
fn only_fighting_saurfang_without_vengeance_attempts_a_direct_self_cast() {
    let mut speaker = WorldEntity::blank(42, 1, 0, [0.0; 4]);
    speaker.entry = SAURFANG;
    assert!(vengeance(&speaker, false).is_none());
    speaker.unit_flags |= IN_COMBAT;
    assert!(vengeance(&speaker, true).is_none());
    let cast = vengeance(&speaker, false).unwrap();
    assert_eq!(cast.spell_id, 26331);
    assert_eq!(cast.caster_guid, 42);
    assert_eq!(cast.target, spell::CreatureSpellTarget::Unit(42));
    assert_eq!(cast.mode, spell::CreatureSpellStartMode::Direct);
    assert_eq!(cast.admission, spell::CreatureSpellCasterAdmission::Living);
    assert!(!cast.interrupt_previous);
}

// The ten static spawns are consecutive. Their source order gives each
// priestess a stable one-based index across tick slices and respawns.
fn wave(guid: u64) -> Option<[f32; 3]> {
    let source = lyracore_shared::guid::creature_spawn_id(guid);
    if !(113010..=113019).contains(&source) {
        return None;
    }
    let i = (source - 113009) as f32;
    Some([
        -6952.21 + (-6968.14 + 6952.21) / 10.0 * i,
        955.01 + (926.90 - 955.01) / 10.0 * i,
        15.83 + (11.83 - 15.83) / 10.0 * i,
    ])
}

fn formation(x: f32, y: f32) -> super::FollowInstruction {
    let dx = x + 6985.67;
    let dy = y - 956.06;
    let distance = dx.hypot(dy);
    let angle = (dx / distance).asin() + std::f32::consts::PI;
    super::FollowInstruction {
        offset_bits: distance.to_bits(),
        angle_bits: angle.to_bits(),
        random_angle: false,
    }
}

fn set_home(ctx: &ReducerContext, unit: &WorldEntity, [x, y, z]: [f32; 3], facing: f32) {
    let z = crate::terrain::snap_z(ctx, unit.map_id, unit.instance_id, x, y, z);
    let [x, y, z, facing] = [x, y, z, facing].map(f32::to_bits);
    super::movement::apply(
        ctx,
        unit.guid,
        super::current_definition_revision(ctx, unit.guid),
        super::MovementOperation::SetHome(super::HomePosition::Provided(super::HomePose {
            x,
            y,
            z,
            facing,
        })),
    );
}

pub(in crate::creatures) fn update(ctx: &ReducerContext, scope: &crate::creatures::TickScope) {
    use crate::game_creature_spawn;
    let battle = crate::game_events::running(ctx, 61);
    let attack = battle || crate::game_events::running(ctx, 59);
    let units = ctx.db.game_world_entity();
    for unit in units
        .by_entry()
        .filter(&PRIESTESS)
        .filter(|u| !u.dead && scope.owns(u.guid, u.instance_id))
    {
        if unit.unit_flags & IN_COMBAT == 0
            && !spell::is_action_blocked(ctx, unit.guid)
            && !super::movement::returning_home(ctx, unit.guid)
            && engage_visible_enemy(ctx, &unit)
        {
            continue;
        }
        if !attack {
            continue;
        }
        let Some(at) = ctx
            .db
            .game_creature_spawn()
            .guid()
            .find(unit.guid)
            .and_then(|s| wave(crate::creatures::source_of(&s)))
        else {
            continue;
        };
        if super::movement::intent_of(ctx, &unit)
            .and_then(|i| i.home)
            .is_none()
        {
            set_home(ctx, &unit, at, 2.62);
            if let Some(arrival) = super::edges::move_targeted_home(ctx, &unit) {
                super::edges::eventai_arrived_home(ctx, unit.guid, arrival);
            }
        }
        if battle
            && unit.unit_flags & IN_COMBAT == 0
            && super::movement::script_follow(ctx, &unit).is_none()
        {
            follow(ctx, &unit);
        }
    }
}

// The normal proximity pass sees players and their companions. The
// infantry also attacks hostile creatures in the incoming waves.
fn engage_visible_enemy(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    let at = crate::world::position(ctx, unit);
    let target =
        crate::helpers::area_candidates(ctx, unit.map_id, unit.instance_id, at.x, at.y, 90.0)
            .into_iter()
            .filter(|u| u.guid != unit.guid && !u.dead && !u.is_player() && u.owner_guid == 0)
            .filter_map(|u| {
                let pos = crate::world::position(ctx, &u);
                let d = pos.dist_sq(&at);
                (d <= 90.0 * 90.0
                    && crate::combat::is_hostile_target(ctx, unit, &u)
                    && crate::nav::has_los(
                        ctx,
                        unit.map_id,
                        unit.instance_id,
                        (at.x, at.y, at.z),
                        (pos.x, pos.y, pos.z),
                    ))
                .then_some((d, u.guid))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let Some((_, target)) = target else {
        return false;
    };
    crate::combat::answer_creature_help(ctx, unit.guid, target);
    true
}

fn follow(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    let Some(home) = super::movement::intent_of(ctx, unit).and_then(|i| i.home) else {
        return false;
    };
    let units = ctx.db.game_world_entity();
    if let Some(mut rider) = units
        .guid()
        .find(unit.guid)
        .filter(|u| u.mount_display_id != 9695)
    {
        rider.mount_display_id = 9695;
        rider.update(ctx);
    }
    let Some(leader) = super::scourge::nearby(ctx, unit, SAURFANG, 400)
        .first()
        .and_then(|&guid| units.guid().find(guid))
    else {
        return false;
    };
    let at = home.point();
    super::movement::follow(ctx, unit.guid, &leader, formation(at.x, at.y))
}

// SetRespawnNearSaurfang uses the saved formation offset directly as
// world coordinates. The source does not add the leader's X and Y here.
fn respawn_home(ctx: &ReducerContext, rider: &WorldEntity) {
    let Some(home) = super::movement::intent_of(ctx, rider).and_then(|i| i.home) else {
        return;
    };
    let Some(leader) = super::scourge::nearby(ctx, rider, SAURFANG, 400)
        .first()
        .and_then(|&guid| ctx.db.game_world_entity().guid().find(guid))
    else {
        return;
    };
    let at = home.point();
    let order = formation(at.x, at.y);
    let distance = f32::from_bits(order.offset_bits);
    let angle = f32::from_bits(order.angle_bits);
    let leader_home = super::movement::intent_of(ctx, &leader).and_then(|i| i.home);
    let pos = crate::world::position(ctx, &leader);
    let (z, facing) = leader_home.map_or((pos.z, pos.orientation), |h| {
        (f32::from_bits(h.z), f32::from_bits(h.facing))
    });
    set_home(
        ctx,
        rider,
        [distance * angle.sin(), distance * angle.cos(), z],
        facing,
    );
}

pub(super) fn resume(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    unit.entry == PRIESTESS && crate::game_events::running(ctx, 61) && follow(ctx, unit)
}

pub(super) fn ready(ctx: &ReducerContext, guid: u64) {
    if let Some(mut unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| u.entry == PRIESTESS)
    {
        unit.emote_state = 313;
        unit.update(ctx);
    }
}

#[test]
fn priestesses_take_ten_wave_positions_then_follow_behind_saurfang() {
    assert!(wave(113009).is_none());
    assert!(wave(113020).is_none());
    for source in 113010..=113019 {
        let [x, y, _] = wave(lyracore_shared::guid::creature(PRIESTESS, source)).unwrap();
        let follow = formation(x, y);
        let angle = f32::from_bits(follow.angle_bits);
        let distance = f32::from_bits(follow.offset_bits);
        assert!((distance * angle.sin() + x + 6985.67).abs() < 0.001);
        assert!((distance * angle.cos() - y + 956.06).abs() < 0.001);
    }
    let [x, y, z] = wave(113019).unwrap();
    assert!((x + 6968.14).abs() < 0.001 && (y - 926.90).abs() < 0.001 && (z - 11.83).abs() < 0.001);
}
