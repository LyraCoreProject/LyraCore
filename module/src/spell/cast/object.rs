//! Casts without a Unit caster. The object owns the cast and supplies its grid.
use super::resolve::CastOrigin;
use crate::creatures::{
    eventai::mobility::{self, SummonDespawn},
    SummonLocation,
};
use crate::spell::SpellCastEventKind;
use crate::{GameObject, SpellCastEvent};
use spacetimedb::ReducerContext;

fn launch(ctx: &ReducerContext, object: &GameObject, spell_id: u32, target: u64, visible: bool) {
    if visible {
        crate::native::object::spell_go(ctx, object.guid, spell_id, target);
    }
    SpellCastEvent::insert_at(
        ctx,
        SpellCastEvent {
            target_guid: target,
            map_id: object.map_id,
            instance_id: object.instance_id,
            grid_x: object.grid_x,
            grid_y: object.grid_y,
            ..SpellCastEvent::signal(ctx, object.guid, spell_id, SpellCastEventKind::Go)
        },
        crate::native::spell::GoDelivery::Sent,
    );
}

fn resolved(ctx: &ReducerContext, caster_guid: u64, spell_id: u32, target_guid: u64) {
    crate::hooks::fire_on_cast_resolved(
        ctx,
        &crate::hooks::CastResolvedPayload {
            caster_guid,
            spell_id,
            target_guid,
        },
    );
}

// GoCircle casts 28344 on itself. The world spell has one EffectSummonWild
// at radius zero. This effect is not a Unit's focus-gated hostile summon.
fn wild_summon(
    spell_id: u32,
    duration: u32,
    [x, y, z, orientation]: [f32; 4],
) -> Option<(u32, SummonLocation)> {
    let entry = match spell_id {
        17646 => 11262,
        28344 => 16136,
        _ => return None,
    };
    Some((
        entry,
        SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: duration,
            despawn: if duration == 0 {
                SummonDespawn::WithCorpse
            } else {
                SummonDespawn::TimedDeath
            },
        },
    ))
}

pub(crate) fn summon(ctx: &ReducerContext, object: &GameObject, id: u32) {
    use crate::game_spell;
    let header = ctx.db.game_spell().spell_id().find(id);
    let duration = header.as_ref().map_or(0, |s| s.duration_ms);
    let Some((entry, location)) = wild_summon(
        id,
        duration,
        [object.x, object.y, object.z, object.orientation],
    ) else {
        return;
    };
    let visible = header
        .as_ref()
        .is_some_and(|h| CastOrigin::Triggered.sends_launch(h));
    launch(ctx, object, id, object.guid, visible);
    if let Err(error) = mobility::place_object_spell_summon(ctx, object, entry, location, id) {
        spacetimedb::log::warn!("GameObject spell {id}: {error}");
    }
    resolved(ctx, object.guid, id, object.guid);
}

// An environmental trap casts at its own position. Inserting the spawner
// synchronously invokes instance_onyxia_lair::OnObjectCreate.
pub(crate) fn hatch(ctx: &ReducerContext, egg: &GameObject, target: u64) {
    use crate::{game_spell, gameobject::script::ObjectSummon};
    let Some(header) = ctx.db.game_spell().spell_id().find(17647) else {
        return;
    };
    launch(
        ctx,
        egg,
        17647,
        target,
        CastOrigin::Triggered.sends_launch(&header),
    );
    let spawner = ObjectSummon {
        entry: 176510,
        seconds: if header.duration_ms == u32::MAX {
            0
        } else {
            header.duration_ms / 1000
        },
        x_bits: 0,
        y_bits: 0,
        z_bits: 0,
        orientation_bits: 0,
    };
    if let Err(error) = spawner.place(ctx, egg.guid) {
        spacetimedb::log::warn!("Onyxia egg {}: {error}", egg.guid);
    }
    resolved(ctx, egg.guid, 17647, target);
}

/// The object has already selected a single unit target. There is no
/// player caster to check, charge, or use as the source of a SpellHit.
pub(crate) fn on_unit(
    ctx: &ReducerContext,
    object: &GameObject,
    rank: &crate::spell::LoadedSpell,
    target: &crate::WorldEntity,
) {
    cast_on_unit(ctx, object, rank, target, true);
}

pub(crate) fn cast_on_unit(
    ctx: &ReducerContext,
    object: &GameObject,
    rank: &crate::spell::LoadedSpell,
    target: &crate::WorldEntity,
    triggered: bool,
) {
    use crate::spell;
    let hdr = &rank.header;
    let caster = object.guid;
    let level = hdr.spell_level.max(1);
    let mut dr = spell::stacking::DrHits::new(hdr, &rank.effects, false);
    launch(
        ctx,
        object,
        hdr.spell_id,
        target.guid,
        !triggered || CastOrigin::Triggered.sends_launch(hdr),
    );
    let mut landed = false;
    for effect in &rank.effects {
        if spell::is_immune_to_effect(ctx, caster, target, hdr, effect) {
            continue;
        }
        let points = spell::effect_amount(
            effect.base_points,
            effect.die_sides,
            effect.per_level,
            u32::from(level),
            hdr.spell_level,
            hdr.max_level,
            ctx.random(),
        );
        spell::apply_effect(
            ctx,
            effect,
            hdr,
            (caster, caster),
            target.guid,
            target.guid,
            level,
            points,
            Some((object.x, object.y, object.z)),
            triggered,
            &mut dr,
            None,
            None,
            None,
            false,
            false,
        );
        landed = true;
    }
    if landed {
        super::resolve::on_unit_hit(ctx, caster, target.guid, rank);
    }
    resolved(ctx, caster, hdr.spell_id, target.guid);
}

#[test]
fn the_invasion_circle_spell_summons_one_shard_at_the_casting_object() {
    let point = [4.0, 5.0, 6.0, 1.2];
    let (entry, location) = wild_summon(28344, 0, point).unwrap();
    assert_eq!(entry, 16136);
    assert_eq!(
        [location.x, location.y, location.z, location.orientation],
        point
    );
    assert!(matches!(location.despawn, SummonDespawn::WithCorpse));
    assert!(wild_summon(28345, 0, point).is_none());
}

#[test]
fn whelp_spell_summons_at_the_spawner_with_its_spell_duration() {
    let at = [-13., 22., 45., 1.5];
    let (entry, location) = wild_summon(17646, 60000, at).unwrap();
    assert_eq!(entry, 11262);
    assert_eq!(
        [location.x, location.y, location.z, location.orientation],
        at
    );
    assert_eq!(location.lifetime_ms, 60000);
    assert_eq!(location.despawn, SummonDespawn::TimedDeath);
    assert!(wild_summon(17647, 60000, at).is_none());
}
