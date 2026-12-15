//! Battleground open-lock and insignia casts recheck the object or body on completion.

use lyracore_shared::{
    battleground::status,
    constants::{player_flags, unit_flags},
    guid,
};
use spacetimedb::{ReducerContext, Table};

use super::tables::{game_battleground_opening, BattlegroundOpening};
use crate::gameobject::{game_gameobject, game_gameobject_template, GameObject};
use crate::spell::{
    CastGateRefusal, CastRefusalKind, CastRefusalReason, CastRequest, CastStart,
    CreatureSpellCasterAdmission,
};
use crate::{game_corpse, game_spell, game_spell_effect, game_world_entity, WorldEntity};

/// vmangos `Spell::CheckRange` leeway at start and end; the sum is floored to whole yards.
const START_LEEWAY_YD: f32 = 1.25;
const COMPLETION_LEEWAY_YD: f32 = 6.25;

/// Starts the cast at `go_guid` when a battleground holds it and it has a lock; `None` otherwise.
pub(crate) fn start(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    level: u8,
    go_guid: u64,
) -> Option<Result<(), CastGateRefusal>> {
    let object = held(ctx, go_guid)?;
    Some(begin(ctx, caster_guid, spell_id, level, &object))
}

fn begin(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    level: u8,
    object: &GameObject,
) -> Result<(), CastGateRefusal> {
    // vmangos `Spell::CheckCast` dismounts a mounted player before it checks the target.
    crate::mount::dismount(ctx, caster_guid);
    check(ctx, caster_guid, spell_id, object, START_LEEWAY_YD)?;
    let resolved = cast(
        ctx,
        caster_guid,
        spell_id,
        level,
        object.instance_id,
        object.guid,
        None,
    )?;
    super::spells::opening_visual(ctx, caster_guid, level, spell_id, object);
    if resolved {
        finish_opening(ctx, caster_guid, spell_id, object);
    }
    Ok(())
}

// A pending cast carries a GameObject or corpse GUID. The latter stays stable across release.
fn opening_object(target: u64) -> Option<u64> {
    guid::is_gameobject(target).then_some(target)
}

#[test]
fn opening_keeps_the_banner_separate_from_an_insignia_corpse() {
    let banner = guid::compose(guid::GAMEOBJECT, 19);
    assert_eq!(opening_object(banner), Some(banner));
    assert_eq!(opening_object(guid::compose(guid::CORPSE, 19)), None);
}

fn cast(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    level: u8,
    instance_id: u64,
    go_guid: u64,
    extras: Option<crate::native::spell::CastExtras>,
) -> Result<bool, CastGateRefusal> {
    let request = CastRequest {
        battleground_object: opening_object(go_guid),
        extras,
        client_initiated: true,
        ..CastRequest::new(caster_guid, spell_id, level, caster_guid)
    };
    match crate::spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living)? {
        CastStart::Started(cast) | CastStart::Waiting(cast) => {
            let openings = ctx.db.game_battleground_opening();
            openings.caster_guid().delete(caster_guid);
            openings.insert(BattlegroundOpening {
                caster_guid,
                scheduled_id: cast.scheduled_id,
                instance_id,
                go_guid,
            });
            Ok(false)
        }
        CastStart::Resolved => Ok(true),
    }
}

pub(crate) fn start_insignia(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell_id: u32,
    target: u64,
    extras: Option<crate::native::spell::CastExtras>,
) -> Result<(), CastGateRefusal> {
    let victim_guid = match guid::high(target) {
        0 => target,
        guid::CORPSE => {
            ctx.db
                .game_corpse()
                .guid()
                .find(target)
                .filter(|body| !body.is_bones && body.insignia)
                .ok_or_else(|| bad_target("the corpse has no insignia"))?
                .owner_guid
        }
        _ => return Err(bad_target("expected a dead Character or corpse")),
    };
    let victim = check_insignia(ctx, caster, victim_guid, spell_id, START_LEEWAY_YD)?;
    if cast(
        ctx,
        caster.guid,
        spell_id,
        caster.level as u8,
        caster.instance_id,
        crate::corpse::corpse_guid_for(victim_guid),
        extras,
    )? {
        remove_insignia(ctx, caster.guid, spell_id, &victim)?;
    }
    Ok(())
}

fn check_insignia(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    victim_guid: u64,
    spell_id: u32,
    leeway: f32,
) -> Result<WorldEntity, CastGateRefusal> {
    let (battle, looter) = super::participation(ctx, caster.guid)
        .filter(|(bg, player)| {
            player.entered
                && !caster.dead
                && caster.instance_id == bg.instance_id
                && u32::from(bg.status) == status::IN_PROGRESS
        })
        .ok_or_else(|| bad_target("not fighting in a battleground"))?;
    let victim = ctx
        .db
        .game_world_entity()
        .guid()
        .find(victim_guid)
        .filter(|unit| {
            unit.dead && unit.map_id == caster.map_id && unit.instance_id == battle.instance_id
        })
        .filter(|_| {
            super::player(ctx, victim_guid).is_some_and(|p| {
                p.entered && p.instance_id == battle.instance_id && p.side != looter.side
            })
        })
        .ok_or_else(|| bad_target("expected a dead enemy"))?;
    let at = if victim.player_flags & player_flags::GHOST != 0 {
        let body = ctx
            .db
            .game_corpse()
            .guid()
            .find(crate::corpse::corpse_guid_for(victim_guid))
            .filter(|body| {
                !body.is_bones
                    && body.insignia
                    && body.instance_id == battle.instance_id
                    && body.map_id == caster.map_id
            })
            .ok_or_else(|| bad_target("the corpse has no insignia"))?;
        (body.x, body.y, body.z)
    } else if victim.unit_flags & unit_flags::SKINNABLE != 0 {
        crate::world::position(ctx, &victim).point()
    } else {
        return Err(bad_target("the Character has no insignia"));
    };
    check_range(ctx, caster, spell_id, at, leeway)?;
    Ok(victim)
}

// Player::RemovedInsignia forces release before converting the body to lootable bones.
fn remove_insignia(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    victim: &WorldEntity,
) -> Result<(), CastGateRefusal> {
    crate::ghost::do_repop(ctx, victim.guid)?;
    let source = crate::corpse::corpse_guid_for(victim.guid);
    crate::native::death::skinned(ctx, victim.guid);
    crate::corpse::make_bones(ctx, source, true);
    let loot_id = super::participation(ctx, victim.guid)
        .and_then(|(bg, _)| super::template(ctx, bg.kind))
        .map_or(0, |template| template.player_loot_id);
    crate::loot::stock_insignia(ctx, source, victim.level, loot_id);
    crate::native::loot::show_private_window(ctx, caster_guid, source);
    if let Some(effect) = ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(spell_id)
        .find(|e| e.kind == crate::spell::E_SCRIPTED && e.p1 == 116)
    {
        let entry = lyracore_protocol::codec::ExecuteLog::Target {
            effect: 116,
            guid: victim.guid,
        };
        crate::native::spell::execute_log(
            ctx,
            caster_guid,
            spell_id,
            &[(effect.effect_index, entry)],
        );
    }
    Ok(())
}

/// Runs `complete_cast`; an opening's GameObject then goes to the battleground's rules.
pub(crate) fn complete(
    ctx: &ReducerContext,
    scheduled_id: u64,
    spell_id: u32,
    complete_cast: impl FnOnce(Option<u64>) -> Result<(), CastGateRefusal>,
) -> Result<(), CastGateRefusal> {
    let openings = ctx.db.game_battleground_opening();
    let Some(opening) = openings.scheduled_id().find(scheduled_id) else {
        return complete_cast(None);
    };
    openings.caster_guid().delete(opening.caster_guid);
    if guid::high(opening.go_guid) == guid::CORPSE {
        let caster = ctx
            .db
            .game_world_entity()
            .guid()
            .find(opening.caster_guid)
            .filter(|caster| caster.instance_id == opening.instance_id)
            .ok_or_else(|| bad_target("the Character left the battleground"))?;
        let victim = check_insignia(
            ctx,
            &caster,
            guid::low(opening.go_guid),
            spell_id,
            COMPLETION_LEEWAY_YD,
        )?;
        complete_cast(None)?;
        return remove_insignia(ctx, caster.guid, spell_id, &victim);
    }
    let object = held(ctx, opening.go_guid).ok_or_else(|| bad_target("the GameObject is gone"))?;
    check(
        ctx,
        opening.caster_guid,
        spell_id,
        &object,
        COMPLETION_LEEWAY_YD,
    )?;
    complete_cast(opening_object(opening.go_guid))?;
    finish_opening(ctx, opening.caster_guid, spell_id, &object);
    Ok(())
}

fn finish_opening(ctx: &ReducerContext, caster_guid: u64, spell_id: u32, object: &GameObject) {
    // EffectOpenLock returns before logging a flag stand or a battleground banner.
    use crate::gameobject::game_gameobject_query;
    use lyracore_shared::{constants::go_type, spell::taxonomy::E_OPEN_LOCK};
    let flag = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
        .is_some_and(|template| {
            template.type_id == go_type::FLAG_STAND
                || (template.type_id == go_type::BUTTON
                    && ctx
                        .db
                        .game_gameobject_query()
                        .entry()
                        .find(object.template_entry)
                        .is_some_and(|query| query.data.get(4).is_some_and(|&v| v != 0)))
        });
    if !flag {
        if let Some(effect) = ctx
            .db
            .game_spell_effect()
            .by_spell()
            .filter(spell_id)
            .find(|e| e.kind == E_OPEN_LOCK)
        {
            let guid = crate::gameobject::script::client_id(ctx, object);
            crate::native::spell::execute_log(
                ctx,
                caster_guid,
                spell_id,
                &[crate::items::lock_log(&effect, guid)],
            );
        }
    }
    // AV_BeaconInvocationObjectAI consumes the object only after the channel succeeds.
    // GameObject::delete also cancels the pending flyer.
    if super::shared::alterac_beacon(object.template_entry).is_some() {
        let _ = crate::gameobject::despawn_from_relay(ctx, object.guid);
        return;
    }
    if super::object_used(ctx, caster_guid, object) {
        super::spells::opened_banner(ctx, caster_guid, object);
        crate::quest::on_gameobject_cast(ctx, caster_guid, object, spell_id);
    }
}

fn held(ctx: &ReducerContext, go_guid: u64) -> Option<GameObject> {
    let object = ctx.db.game_gameobject().guid().find(go_guid)?;
    let locked = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
        .is_some_and(|template| template.lock_id != 0);
    // Player-placed beacons have no battleground event row.
    let beacon =
        object.map_id == 30 && super::shared::alterac_beacon(object.template_entry).is_some();
    (locked && (beacon || super::holds(ctx, &object))).then_some(object)
}

/// vmangos `Spell::CheckCast` for `SPELL_EFFECT_OPEN_LOCK` in a battleground, and `CheckRange`.
fn check(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    object: &GameObject,
    leeway_yd: f32,
) -> Result<(), CastGateRefusal> {
    let (battleground, player) = super::participation(ctx, caster_guid)
        .ok_or_else(|| bad_target("not in a battleground"))?;
    if battleground.instance_id != object.instance_id || object.despawned {
        return Err(bad_target("the GameObject is not ready"));
    }
    if !super::battle::can_use_objects(ctx, &player) {
        return Err(CastGateRefusal::other(
            CastRefusalReason::TryAgain,
            "the Character cannot use a battleground object now",
        ));
    }
    let caster = ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster_guid)
        .ok_or_else(|| bad_target("the Character is not in the world"))?;
    check_range(
        ctx,
        &caster,
        spell_id,
        (object.x, object.y, object.z),
        leeway_yd,
    )
}

fn check_range(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell_id: u32,
    target: (f32, f32, f32),
    leeway_yd: f32,
) -> Result<(), CastGateRefusal> {
    let range_yd = ctx
        .db
        .game_spell()
        .spell_id()
        .find(spell_id)
        .map_or(0, |spell| spell.range_yd);
    let reach = (range_yd as f32 + leeway_yd).floor();
    let at = crate::world::position(ctx, caster).point();
    let (dx, dy, dz) = (at.0 - target.0, at.1 - target.1, at.2 - target.2);
    if dx * dx + dy * dy + dz * dz > reach * reach {
        return Err(CastGateRefusal::new(
            CastRefusalKind::OutOfRange,
            CastRefusalReason::OutOfRange,
            "the target is out of range",
        ));
    }
    Ok(())
}

fn bad_target(message: &str) -> CastGateRefusal {
    CastGateRefusal::new(
        CastRefusalKind::BadTargets,
        CastRefusalReason::BadTargets,
        message,
    )
}
