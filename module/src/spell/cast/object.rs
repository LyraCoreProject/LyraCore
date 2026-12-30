//! Casts without a Unit caster. The object owns the cast and supplies its grid.
use super::resolve::{CastOrigin, CastPhase};
use crate::creatures::{
    eventai::mobility::{self, SummonDespawn},
    SummonLocation,
};
use crate::spell::SpellCastEventKind;
use crate::{game_world_entity, GameObject, SpellCastEvent, WorldEntity};
use lyracore_protocol::codec::ExecuteLog;
use spacetimedb::ReducerContext;

fn launch(
    ctx: &ReducerContext,
    object: &GameObject,
    spell_id: u32,
    target: u64,
    visible: bool,
    hits: &[u64],
    misses: &[(u64, u8)],
) {
    if visible {
        crate::native::object::spell_go(ctx, object.guid, spell_id, target, hits, misses);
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
    launch(ctx, object, id, object.guid, visible, &[object.guid], &[]);
    match mobility::place_object_spell_summon(ctx, object, entry, location, id) {
        Ok(guid) if visible => crate::native::object::execute_log(
            ctx,
            object.guid,
            id,
            &[(0, ExecuteLog::Target { effect: 41, guid })],
        ),
        Ok(_) => {}
        Err(error) => spacetimedb::log::warn!("GameObject spell {id}: {error}"),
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
    let visible = CastOrigin::Triggered.sends_launch(&header);
    launch(ctx, egg, 17647, target, visible, &[target], &[]);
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
    match spawner.place_for_cast(ctx, egg.guid) {
        Ok(guid) if visible => crate::native::object::execute_log(
            ctx,
            egg.guid,
            17647,
            &[(0, ExecuteLog::Target { effect: 76, guid })],
        ),
        Ok(_) => {}
        Err(error) => spacetimedb::log::warn!("Onyxia egg {}: {error}", egg.guid),
    }
    resolved(ctx, egg.guid, 17647, target);
}

// GameObject::IsFriendlyTo uses the unit's owner and checks forced reaction
// and reputation before the object's directional faction-template relation.
fn friendly(ctx: &ReducerContext, faction: u32, unit: &WorldEntity) -> bool {
    use crate::game_faction_template;
    let owner = (unit.owner_guid != 0)
        .then(|| ctx.db.game_world_entity().guid().find(unit.owner_guid))
        .flatten();
    let unit = owner.as_ref().unwrap_or(unit);
    if unit.is_player() && unit.player_flags & lyracore_shared::constants::player_flags::GM != 0 {
        return true;
    }
    if faction == 0 {
        return false;
    }
    if unit.is_player() {
        if let Some(template) = ctx.db.game_faction_template().id().find(faction) {
            let rank = crate::reputation::ashbringer::forced_rank(ctx, unit.guid, template.faction)
                .or_else(|| {
                    crate::reputation::rank_and_war(ctx, unit.guid, template.faction)
                        .map(|(rank, _)| rank)
                });
            if let Some(rank) = rank {
                return rank >= 4;
            }
        }
    }
    crate::faction::is_friendly(ctx, faction, unit.faction_template)
}

fn in_object_area(origin: (f32, f32, f32), at: (f32, f32, f32), radius: f32) -> bool {
    (origin.0 - at.0).powi(2) + (origin.1 - at.1).powi(2) + (origin.2 - at.2).powi(2)
        <= radius.powi(2)
}

fn object_area(
    ctx: &ReducerContext,
    object: &GameObject,
    header: &crate::Spell,
    effect: &crate::SpellEffect,
) -> Vec<u64> {
    use crate::gameobject::game_gameobject_query;
    let faction = ctx
        .db
        .game_gameobject_query()
        .entry()
        .find(object.template_entry)
        .map_or(0, |row| row.faction);
    let fire = effect.kind == lyracore_shared::spell::taxonomy::E_SCRIPTED && effect.p1 == 7;
    let harmful = fire || effect.target == lyracore_shared::spell::taxonomy::T_AREA_ENEMY;
    let origin = (object.x, object.y, object.z);
    let radius = super::targeting::area_radius(effect);
    let mut hits: Vec<_> = crate::helpers::area_candidates(
        ctx,
        object.map_id,
        object.instance_id,
        object.x,
        object.y,
        radius + lyracore_shared::spatial::GRID_CELL_SIZE,
    )
    .into_iter()
    .filter(|u| {
        !u.dead
            && !crate::combat::immune_to_area(ctx, u)
            && (!fire || u.is_player())
            && if harmful {
                crate::combat::targetable_by((0, false), (u.unit_flags, u.is_player()))
                    && super::targeting::gm_allows_spell(ctx, u, header)
            } else {
                crate::combat::object_may_help(u)
            }
    })
    .filter(|u| {
        let at = crate::world::position(ctx, u).point();
        in_object_area(origin, at, super::targeting::area_reach(ctx, u, radius))
            && (friendly(ctx, faction, u) != harmful)
            && (header.attributes_ex_2 & crate::spell::tables::SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT
                != 0
                || crate::nav::object_to_unit_los(
                    ctx,
                    object.map_id,
                    object.instance_id,
                    origin,
                    at,
                ))
    })
    .map(|u| u.guid)
    .collect();
    hits.sort_unstable();
    hits
}

#[test]
fn a_world_buff_checks_three_dimensional_range_from_the_object() {
    let object = (10., 20., 30.);
    assert!(in_object_area(object, (13., 24., 30.), 5.));
    assert!(!in_object_area(object, (13., 24., 31.), 5.));
    assert!(!in_object_area(object, (0., 0., 0.), 5.));
}

// The first effect rolls the unit's hit. Later effects may overcome effect
// immunity, but cannot undo reflection or whole-spell immunity.
fn object_effect(
    outcomes: &mut Vec<(u64, u8)>,
    guid: u64,
    applies: bool,
    roll: impl FnOnce() -> u8,
) -> bool {
    use crate::spell::{CAST_MISS_IMMUNE2, CAST_MISS_NONE};
    let index = outcomes
        .iter()
        .position(|&(id, _)| id == guid)
        .unwrap_or_else(|| {
            let result = roll();
            outcomes.push((
                guid,
                if result == CAST_MISS_NONE && !applies {
                    CAST_MISS_IMMUNE2
                } else {
                    result
                },
            ));
            outcomes.len() - 1
        });
    let result = &mut outcomes[index].1;
    if *result == CAST_MISS_IMMUNE2 && applies {
        *result = CAST_MISS_NONE;
    }
    applies && *result == CAST_MISS_NONE
}

#[test]
fn reflected_object_spells_skip_every_effect_without_rerolling() {
    use crate::spell::{CAST_MISS_IMMUNE2, CAST_MISS_NONE, CAST_MISS_REFLECT};
    let mut outcomes = Vec::new();
    assert!(!object_effect(&mut outcomes, 1, true, || CAST_MISS_REFLECT));
    assert!(!object_effect(&mut outcomes, 1, true, || unreachable!()));
    assert!(object_effect(&mut outcomes, 2, true, || CAST_MISS_NONE));
    assert!(!object_effect(&mut outcomes, 3, false, || CAST_MISS_NONE));
    assert_eq!(outcomes[2].1, CAST_MISS_IMMUNE2);
    assert!(object_effect(&mut outcomes, 3, true, || unreachable!()));
    assert_eq!(
        outcomes,
        [
            (1, CAST_MISS_REFLECT),
            (2, CAST_MISS_NONE),
            (3, CAST_MISS_NONE)
        ]
    );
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
    let origin = if triggered {
        CastOrigin::Triggered
    } else {
        CastOrigin::Direct(CastPhase::Start)
    };
    // Spell::AddGOTarget merges effect masks by GUID. Retain the selected
    // objects through launch so earlier callbacks cannot retarget a later effect.
    let mut objects: Vec<(GameObject, u8)> = Vec::new();
    let mut indices = std::collections::HashMap::<u64, usize>::new();
    for e in &rank.effects {
        if e.kind == lyracore_shared::spell::taxonomy::E_SCRIPTED
            && e.p1 == 86
            && super::targeting::area_mode(ctx, e) == 52
        {
            for go in super::targeting::activation_area(
                ctx,
                object.map_id,
                object.instance_id,
                hdr.max_affected_targets,
                e,
                (object.x, object.y, object.z),
            ) {
                let index = *indices.entry(go.guid).or_insert_with(|| {
                    objects.push((go, 0));
                    objects.len() - 1
                });
                objects[index].1 |= 1 << e.effect_index;
            }
        }
    }
    let mut entries = Vec::new();
    let mut logs = super::resolve::UnitLogs::default();
    let mut landed = std::collections::BTreeSet::new();
    let mut capped = super::targeting::CappedPicks::default();
    let mut selections: Vec<_> = rank
        .effects
        .iter()
        .map(|effect| {
            if effect.kind == lyracore_shared::spell::taxonomy::E_SCRIPTED && effect.p1 == 86 {
                return Vec::new();
            }
            if effect.target != lyracore_shared::spell::taxonomy::T_AREA_ENEMY
                && super::targeting::area_mode(ctx, effect) != 30
                && !(effect.kind == lyracore_shared::spell::taxonomy::E_SCRIPTED && effect.p1 == 7)
            {
                return vec![target.guid];
            }
            let hits = object_area(ctx, object, hdr, effect);
            match super::targeting::affected_target_cap(hdr.max_affected_targets, effect, || {
                ctx.random()
            }) {
                Some(cap) => capped.pick(hits, cap, target.guid, || ctx.random()),
                None => hits,
            }
        })
        .collect();
    // The explicit cast target is independent of the units actually hit.
    let mut immunity = super::resolve::ImmuneRefusals::default();
    let mut outcomes = Vec::<(u64, u8)>::new();
    for (effect, selected) in rank.effects.iter().zip(&mut selections) {
        let borrowed = crate::spell::send_event::targetless(effect);
        selected.retain(|&guid| {
            let Some(recipient) = ctx.db.game_world_entity().guid().find(guid) else {
                return false;
            };
            if !super::targeting::gm_allows_spell(ctx, &recipient, hdr) {
                return false;
            }
            let applies = !spell::is_immune_to_effect(ctx, caster, &recipient, hdr, effect);
            if borrowed {
                return applies;
            }
            // SpellCaster::ProcDamageAndSpell_real only runs HandleTriggers for
            // unit casters, so an ownerless reflection spends no charges.
            object_effect(&mut outcomes, guid, applies, || {
                if crate::creatures::eventai::movement::evading(ctx, guid) {
                    spell::CAST_MISS_EVADE
                } else if immunity.refuses_spell(ctx, caster, guid, hdr, &rank.effects) {
                    spell::CAST_MISS_IMMUNE
                } else if super::resolve::reflects(ctx, caster, guid, hdr, effect) {
                    spell::CAST_MISS_REFLECT
                } else {
                    spell::CAST_MISS_NONE
                }
            })
        });
    }
    if super::resolve::fails_on_immunity(
        hdr.attributes_ex_2,
        outcomes.iter().map(|&(_, miss)| miss),
    ) {
        return;
    }
    let mut hits = Vec::new();
    let mut misses = Vec::new();
    for (guid, code) in outcomes {
        if code == spell::CAST_MISS_NONE {
            hits.push(guid);
        } else {
            misses.push((guid, code));
        }
    }
    hits.extend(objects.iter().map(|(go, _)| go.guid));
    launch(
        ctx,
        object,
        hdr.spell_id,
        target.guid,
        origin.sends_launch(hdr),
        &hits,
        &misses,
    );
    // One spell holder can have three effect rows but only one visible duration.
    let apply_hits = || {
        for (effect, hits) in rank.effects.iter().zip(selections) {
            for guid in hits {
                let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
                    continue;
                };
                // Spell.cpp:1744 uses the recipient as an ownerless object's
                // aura holder caster. Retain the object for scripts and logs.
                let holder_level = if effect.kind & spell::KIND_AURA_BIT != 0 {
                    unit.level as u8
                } else {
                    level
                };
                let points = spell::effect_amount(
                    effect.base_points,
                    effect.die_sides,
                    effect.per_level,
                    hdr.effect_level_delta(u32::from(level)),
                    ctx.random(),
                );
                let hit = spell::apply_effect(
                    ctx,
                    effect,
                    hdr,
                    (caster, caster),
                    guid,
                    target.guid,
                    holder_level,
                    points,
                    Some((object.x, object.y, object.z)),
                    (triggered, false, false),
                    &mut dr,
                    None,
                    None,
                    None,
                    false,
                    false,
                );
                super::resolve::record_execution(
                    &mut entries,
                    origin,
                    hdr,
                    &rank.effects,
                    effect,
                    &hit,
                );
                logs.add(guid, &hit);
                landed.insert(guid);
            }
        }
        // Spell.cpp:3839–3864 visits objects after unit effects.
        for (go, mask) in objects {
            for effect in &rank.effects {
                if mask & (1 << effect.effect_index) != 0 {
                    crate::gameobject::activate_by_spell(ctx, caster, &go, effect.p0);
                }
            }
        }
    };
    crate::pass::defer_health_updates(|| crate::native::aura::relay_scope(ctx, apply_hits));
    logs.log_each(ctx, caster, hdr);
    for guid in landed {
        super::resolve::on_unit_hit(ctx, caster, guid, rank);
    }
    crate::native::object::execute_log(ctx, caster, hdr.spell_id, &entries);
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
