//! A timed open-lock cast at a battleground's GameObject, as vmangos `Spell::EffectOpenLock`.

use spacetimedb::{ReducerContext, Table};

use super::tables::{game_battleground_opening, BattlegroundOpening};
use crate::gameobject::{game_gameobject, game_gameobject_template, GameObject};
use crate::spell::{
    CastGateRefusal, CastRefusalKind, CastRefusalReason, CastRequest, CastStart,
    CreatureSpellCasterAdmission,
};
use crate::{game_spell, game_world_entity};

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
    let request = CastRequest {
        client_initiated: true,
        ..CastRequest::new(caster_guid, spell_id, level, caster_guid)
    };
    let start = crate::spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living)?;
    super::spells::opening_visual(ctx, caster_guid, level, spell_id, object);
    match start {
        CastStart::Started(cast) | CastStart::Waiting(cast) => {
            let openings = ctx.db.game_battleground_opening();
            openings.caster_guid().delete(caster_guid);
            openings.insert(BattlegroundOpening {
                caster_guid,
                scheduled_id: cast.scheduled_id,
                instance_id: object.instance_id,
                go_guid: object.guid,
            });
        }
        CastStart::Resolved => {
            finish_opening(ctx, caster_guid, spell_id, object);
        }
    }
    Ok(())
}

/// Runs `complete_cast`; an opening's GameObject then goes to the battleground's rules.
pub(crate) fn complete(
    ctx: &ReducerContext,
    scheduled_id: u64,
    spell_id: u32,
    complete_cast: impl FnOnce() -> Result<(), CastGateRefusal>,
) -> Result<(), CastGateRefusal> {
    let openings = ctx.db.game_battleground_opening();
    let Some(opening) = openings.scheduled_id().find(scheduled_id) else {
        return complete_cast();
    };
    openings.caster_guid().delete(opening.caster_guid);
    let object = held(ctx, opening.go_guid).ok_or_else(|| bad_target("the GameObject is gone"))?;
    check(
        ctx,
        opening.caster_guid,
        spell_id,
        &object,
        COMPLETION_LEEWAY_YD,
    )?;
    complete_cast()?;
    finish_opening(ctx, opening.caster_guid, spell_id, &object);
    Ok(())
}

fn finish_opening(ctx: &ReducerContext, caster_guid: u64, spell_id: u32, object: &GameObject) {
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
    let range_yd = ctx
        .db
        .game_spell()
        .spell_id()
        .find(spell_id)
        .map_or(0, |spell| spell.range_yd);
    let reach = (range_yd as f32 + leeway_yd).floor();
    let at = crate::world::position(ctx, &caster).point();
    let (dx, dy, dz) = (at.0 - object.x, at.1 - object.y, at.2 - object.z);
    if dx * dx + dy * dy + dz * dz > reach * reach {
        return Err(CastGateRefusal::new(
            CastRefusalKind::OutOfRange,
            CastRefusalReason::OutOfRange,
            "the GameObject is out of range",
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
