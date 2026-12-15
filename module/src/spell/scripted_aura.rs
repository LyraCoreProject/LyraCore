//! SpellAuras.cpp dummy effects and SpellAuraHolder::HandleCastOnAuraRemoval.
use lyracore_shared::constants::unit_flags;
use spacetimedb::{log, ReducerContext};

use super::{auras_on, cast_aura_triggered, cast_triggered, shed_auras, tables::Shed, A_FLAG};
use crate::{game_spell_effect, game_world_entity, Aura, WorldEntity};

pub(super) fn cast(
    ctx: &ReducerContext,
    caster: u64,
    target: u64,
    child: u32,
    source: Option<u32>,
) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(caster) else {
        return;
    };
    let level = unit.level as u8;
    let result = match source {
        Some(parent) => {
            cast_aura_triggered(ctx, parent, caster, child, level, target, 0).map_err(String::from)
        }
        None => cast_triggered(ctx, caster, child, level, target),
    };
    if let Err(err) = result {
        log::info!("aura child {child} from {caster} to {target} failed: {err}");
    }
}

pub(super) fn clear(ctx: &ReducerContext, target: u64, spell: u32) {
    let rows = auras_on(ctx, target)
        .filter(|a| a.spell_id == spell)
        .collect();
    shed_auras(ctx, rows);
}

const BESTIAL_WRATH: [u32; 4] = [24395, 24396, 24397, 26592];

fn shadowmeld_child(spell: u32, player: impl FnOnce() -> bool) -> Option<u32> {
    (spell == 20580 && player()).then_some(21009)
}

fn scorpid_stamina(script: i32, strength: i32) -> i32 {
    match script {
        2388..=2390 => strength * ((script - 2387) * 10) / 100,
        _ => 0,
    }
}

pub(super) fn linked_on_land(
    ctx: &ReducerContext,
    hdr: &crate::Spell,
    e: &crate::SpellEffect,
    caster: u64,
    target: u64,
    points: i32,
) {
    use super::cast::resolve::{custom_cast, CastOrigin, CastRequest};
    if let Some(child) = shadowmeld_child(hdr.spell_id, || {
        ctx.db
            .game_world_entity()
            .guid()
            .find(target)
            .is_some_and(|u| u.is_player())
    }) {
        cast(ctx, target, target, child, Some(hdr.spell_id));
        return;
    }
    match hdr.spell_id {
        19574 => {
            let Some(unit) = ctx.db.game_world_entity().guid().find(target) else {
                return;
            };
            for child in BESTIAL_WRATH {
                if !auras_on(ctx, target).any(|a| a.spell_id == 19574 && a.caster_guid == caster) {
                    break;
                }
                let req = CastRequest {
                    original_caster: Some(caster),
                    ..CastRequest::new(target, child, unit.level as u8, target)
                };
                if let Err(err) = super::cast_periodic_trigger(ctx, hdr.spell_id, &req) {
                    log::info!("Bestial Wrath {child} failed: {err}");
                }
            }
        }
        _ if hdr.family_name == 9
            && hdr.family_flags & 0x8000 != 0
            && e.kind == super::A_MOD_STAT
            && e.p0 == 0 =>
        {
            let Some(script) = auras_on(ctx, caster).find(|a| {
                a.eff_kind == A_FLAG && a.eff_p1 == 112 && matches!(a.eff_p0, 2388..=2390)
            }) else {
                return;
            };
            let stamina = scorpid_stamina(script.eff_p0, points);
            if stamina != 0 {
                let req = CastRequest::new(caster, 19486, script.level, target);
                if let Err(err) = custom_cast(ctx, req, CastOrigin::Triggered, stamina) {
                    log::info!("Improved Scorpid Sting failed: {err}");
                }
            }
        }
        _ => {}
    }
}

fn linked_child(spell: u32) -> Option<u32> {
    match spell {
        24658 => Some(24659),
        24661 => Some(24662),
        _ => None,
    }
}

/// Dragon marks, trinket stacks and the two effects of Hex of Jammal'an share display
/// names with their companions, but are independent spell holders.
pub(super) fn companions(a: u32, b: u32) -> bool {
    let wrath = |id| id == 19574 || BESTIAL_WRATH.contains(&id);
    if wrath(a) && wrath(b) {
        return true;
    }
    let pair = (a.min(b), a.max(b));
    matches!(pair, (12480, 12483) | (23182, 23183) | (25040, 25042))
        || linked_child(pair.0) == Some(pair.1)
}

pub(crate) fn temporary_health(spell: u32, kind: u8) -> bool {
    matches!(spell, 12976 | 23782) && kind == lyracore_shared::spell::taxonomy::A_MOD_HEALTH_POWER
}

fn shift_health(unit: &mut WorldEntity, delta: i32) {
    if !unit.dead && unit.health > 0 {
        unit.health = unit
            .health
            .saturating_add_signed(delta)
            .min(unit.max_health)
            .max(1);
    }
}

fn gift_heal(maximum: u32, draw: f32) -> i32 {
    (maximum as f32 * 0.15 + draw).floor() as i32
}

// The maximum has already been projected. Removal reverses this order.
pub(super) fn health_gained(ctx: &ReducerContext, target: u64, spell: u32, points: i32) {
    use super::cast::resolve::{custom_cast, CastOrigin, CastRequest};
    let Ok(mut unit) = crate::helpers::live_entity(ctx, target) else {
        return;
    };
    shift_health(&mut unit, points);
    let unit = unit.update(ctx);
    if spell == 23782 {
        let req = CastRequest::new(target, 23783, unit.level as u8, target);
        let amount = gift_heal(unit.max_health, ctx.random());
        if let Err(err) = custom_cast(ctx, req, CastOrigin::Triggered, amount) {
            log::info!("Gift of Life heal failed: {err}");
        }
    }
}

fn permanent_feign(unit: &mut WorldEntity, apply: bool) {
    use lyracore_shared::constants::unit_dynamic_flags;
    if apply {
        unit.dynamic_flags |= unit_dynamic_flags::DEAD;
    } else {
        unit.dynamic_flags &= !unit_dynamic_flags::DEAD;
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ResumeMotion {
    Chase(u64),
    Default,
}

fn after_feign(controlled: bool, stay: bool, victim: Option<u64>) -> Option<ResumeMotion> {
    if controlled {
        return None;
    }
    Some(
        victim
            .filter(|_| !stay)
            .map_or(ResumeMotion::Default, ResumeMotion::Chase),
    )
}

fn restore_after_feign(ctx: &ReducerContext, unit: &WorldEntity) {
    use crate::creatures::{cycle, eventai::movement, patrol, pet};
    use crate::game_melee_attack;
    let victim = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(unit.guid)
        .map(|row| row.target_guid);
    let stay = unit.has_character_owner() && pet::orders(ctx, unit.owner_guid).0 == pet::CMD_STAY;
    match after_feign(super::is_fleeing_or_confused(ctx, unit.guid), stay, victim) {
        Some(ResumeMotion::Chase(target)) => cycle::start_pet_chase(ctx, unit, target),
        Some(ResumeMotion::Default) => {
            movement::restore_bottom(ctx, unit.guid);
            patrol::resume(ctx, unit.guid);
        }
        None => {}
    }
}

fn sentry_view(apply: bool, mut totems: impl Iterator<Item = (u64, Option<u8>)>) -> u64 {
    if !apply {
        return 0;
    }
    totems
        .find_map(|(guid, slot)| (slot == Some(3)).then_some(guid))
        .unwrap_or(0)
}

fn sentry_totem(ctx: &ReducerContext, target: u64, apply: bool) {
    let units = ctx.db.game_world_entity();
    if !units
        .guid()
        .find(target)
        .is_some_and(|unit| unit.is_player())
    {
        return;
    }
    let owned = units.by_owner_guid().filter(target).map(|unit| {
        (
            unit.guid,
            crate::creatures::eventai::mobility::totem_slot(ctx, unit.guid),
        )
    });
    crate::native::charm::far_sight(ctx, target, sentry_view(apply, owned));
}

fn stone_caster(unit: &mut WorldEntity, apply: bool) -> bool {
    if unit.is_player() {
        return false;
    }
    if apply {
        unit.unit_flags |= unit_flags::NOT_SELECTABLE;
    } else {
        unit.unit_flags &= !unit_flags::NOT_SELECTABLE;
    }
    true
}

fn stoned(ctx: &ReducerContext, caster: u64, apply: bool) {
    if let Some(mut unit) = ctx.db.game_world_entity().guid().find(caster) {
        if stone_caster(&mut unit, apply) {
            if apply {
                crate::creatures::leg::stop(ctx, &mut unit);
            }
            unit.update(ctx);
        }
    }
}

fn stoneform(unit: &mut WorldEntity, apply: bool) {
    // MAX_UNIT_STAND_STATE, including the out-of-range visual used by the gargoyle.
    unit.unit_bytes_1 = (unit.unit_bytes_1 & !0xff) | if apply { 10 } else { 0 };
    if apply {
        unit.unit_flags |= unit_flags::NOT_SELECTABLE;
    } else {
        unit.unit_flags &= !unit_flags::NOT_SELECTABLE;
    }
}

fn next_phase(phase: u8) -> u8 {
    // SCRIPT_COMMAND_SET_PHASE refuses a phase outside the 32-bit mask.
    if phase < 31 {
        phase + 1
    } else {
        phase
    }
}

fn dance(spell: u32, player: bool, combat: bool) -> bool {
    matches!(spell, 24984 | 25165) || (spell == 6758 && player && !combat)
}

pub(super) fn applied(ctx: &ReducerContext, spell: u32, caster: u64, target: u64) {
    let units = ctx.db.game_world_entity();
    match spell {
        6606 | 16093 | 14915 | 26681 | 26682 => {
            super::delayed_script::aura_changed(ctx, spell, target, true)
        }
        6758 | 24984 | 25165 => {
            if let Some(unit) = units.guid().find(target) {
                if dance(
                    spell,
                    unit.is_player(),
                    unit.unit_flags & unit_flags::IN_COMBAT != 0,
                ) {
                    let _ = crate::creatures::rest::play_emote(ctx, unit, 10, 0);
                }
            }
        }
        6495 => sentry_totem(ctx, target, true),
        10255 => stoned(ctx, caster, true),
        11920 if units.guid().find(caster).is_some_and(|u| !u.is_player()) => {
            crate::threat::scale_selected_threat(
                ctx,
                crate::threat::ScaleSelectedThreat {
                    creature_guid: caster,
                    source_guid: target,
                    percent: -50,
                },
            );
        }
        12623
            if units
                .guid()
                .find(target)
                .is_some_and(|u| crate::creatures::eventai::runs_eventai(ctx, &u)) =>
        {
            crate::creatures::eventai::mobility::change_state(ctx, target, |state| {
                state.phase = next_phase(state.phase);
            });
        }
        13139 => {
            cast(ctx, caster, caster, 13138, Some(spell));
            clear(ctx, caster, spell);
        }
        13910 => {
            if let Some(player) = units.guid().find(target).filter(|unit| unit.is_player()) {
                if let Some(speaker) = units.guid().find(caster) {
                    crate::encounter::dungeons::dialogue::say_to(ctx, speaker, 5428, target);
                }
                super::cast::start_self(ctx, &player, 13909);
            }
        }
        22646 => cast(ctx, caster, caster, 13360, None),
        26234 => {
            cast(ctx, caster, caster, 21107, None);
            cast(ctx, caster, caster, 21859, None);
            clear(ctx, caster, spell);
        }
        29266 if units.guid().find(target).is_some_and(|u| !u.is_player()) => {
            if let Some(unit) = units.guid().find(target) {
                super::sanctuary::interrupt_casts_on(ctx, &unit, false);
            }
            super::interrupt_cast(ctx, target);
            crate::combat::disengage_keeping_tag(ctx, target);
            crate::threat::clear_for_unit(ctx, target);
            if let Some(mut unit) = units.guid().find(target) {
                crate::creatures::leg::stop(ctx, &mut unit);
                permanent_feign(&mut unit, true);
                unit.update(ctx);
            }
        }
        29153 => {
            if let Some(mut unit) = units.guid().find(target) {
                stoneform(&mut unit, true);
                unit.update(ctx);
            }
        }
        _ => {
            if let Some(child) = linked_child(spell) {
                cast(ctx, caster, target, child, None);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Removal {
    Sleep,
    Sting,
    Itch(u32),
    ItemCast(u32),
    Shake,
    Hex,
    Clear(u32),
    Stand,
}

fn removal(spell: u32, cause: Shed) -> Option<Removal> {
    match spell {
        11826 if cause == Shed::Expiry => Some(Removal::ItemCast(11828)),
        24002 | 24003 if cause == Shed::Expiry => Some(Removal::Sleep),
        26180 if cause == Shed::Dispel => Some(Removal::Sting),
        25185 if cause == Shed::Expiry => Some(Removal::Itch(25187)),
        26077 if cause == Shed::Expiry => Some(Removal::Itch(26078)),
        12774 if cause != Shed::Death => Some(Removal::Shake),
        12479 => Some(Removal::Hex),
        29153 => Some(Removal::Stand),
        _ => linked_child(spell).map(Removal::Clear),
    }
}

fn item_child(
    caster: &WorldEntity,
    target: u64,
    child: u32,
    cast_item: Option<u64>,
) -> Option<super::cast::CastRequest> {
    caster.is_player().then(|| super::cast::CastRequest {
        cast_item,
        ..super::cast::CastRequest::new(caster.guid, child, caster.level as u8, target)
    })
}

#[derive(Debug, PartialEq, Eq)]
enum UndyingDestination {
    DieHere,
    SafeLocation(u32),
}

fn undying_destination(
    cause: Shed,
    caster: &WorldEntity,
    flying: bool,
    linked: impl FnOnce() -> bool,
) -> Option<UndyingDestination> {
    if cause != Shed::Expiry
        || !caster.is_player()
        || caster.dead
        || caster.health == 0
        || caster.unit_flags & unit_flags::IN_COMBAT != 0
        || flying
    {
        return None;
    }
    Some(if linked() {
        UndyingDestination::DieHere
    } else if crate::graveyard::team_for_race(caster.race()) == 67 {
        UndyingDestination::SafeLocation(10)
    } else {
        UndyingDestination::SafeLocation(4)
    })
}

fn undying_soul(ctx: &ReducerContext, guid: u64, cause: Shed) {
    use crate::graveyard::game_graveyard;
    let units = ctx.db.game_world_entity();
    let Some(caster) = units.guid().find(guid) else {
        return;
    };
    let Some(destination) =
        undying_destination(cause, &caster, crate::taxi::is_in_flight(ctx, guid), || {
            let at = crate::world::position(ctx, &caster);
            crate::graveyard::linked_graveyard(
                ctx,
                caster.map_id,
                [at.x, at.y, at.z],
                caster.race(),
            )
            .is_some()
        })
    else {
        return;
    };
    super::apply_spell_auras(ctx, crate::ghost::RESURRECTION_SICKNESS_SPELL, guid, 1, 1);
    let UndyingDestination::SafeLocation(destination) = destination else {
        if !caster.godmode {
            crate::combat::kill_player_by_hit(ctx, guid, guid, 0);
        }
        return;
    };
    if let (Some(grave), Some(mut player)) = (
        ctx.db.game_graveyard().id().find(destination),
        units.guid().find(guid),
    ) {
        player.health = 1;
        player.update(ctx);
        if let Err(err) = crate::world::teleport(
            ctx,
            guid,
            grave.map_id,
            0,
            [grave.x, grave.y, grave.z, grave.o],
        ) {
            log::info!("Undying Soul could not move {guid}: {err}");
        }
    }
}

pub(super) fn removed(ctx: &ReducerContext, aura: &Aura, cause: Shed, cast_item: Option<u64>) {
    if aura.eff_kind == A_FLAG && aura.eff_p1 == 192 && aura.eff_p0 > 0 {
        clear(ctx, aura.target_guid, aura.eff_p0 as u32);
    }
    if animal_link(aura) {
        if let Some(animal) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(aura.caster_guid)
            .filter(|u| !u.is_player() && !u.dead)
        {
            let _ = crate::creatures::eventai::mobility::force_despawn(ctx, animal.guid, 2000);
        }
    }
    if aura.spell_id == 20939 && aura.eff_kind == A_FLAG {
        undying_soul(ctx, aura.caster_guid, cause);
    }
    if aura.spell_id == 13493 && aura.eff_kind == super::A_PERIODIC_DAMAGE {
        super::death_ray::removed(ctx, aura, cause);
    }
    super::grobbulus::removed(ctx, aura, cause);
    if aura.spell_id == 6495 && aura.eff_kind == A_FLAG {
        sentry_totem(ctx, aura.target_guid, false);
    }
    if aura.spell_id == 10255 && aura.eff_kind == A_FLAG {
        stoned(ctx, aura.caster_guid, false);
    }
    if matches!(aura.spell_id, 26681 | 26682) && aura.eff_kind == A_FLAG {
        super::delayed_script::aura_changed(ctx, aura.spell_id, aura.target_guid, false);
    }
    if temporary_health(aura.spell_id, aura.eff_kind) {
        if let Some(mut unit) = ctx.db.game_world_entity().guid().find(aura.target_guid) {
            shift_health(&mut unit, aura.amount.saturating_neg());
            unit.update(ctx);
        }
    }
    if aura.spell_id == 29266 && !super::feigns_death(ctx, aura.target_guid) {
        if let Some(mut unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(aura.target_guid)
            .filter(|u| !u.is_player() && !u.dead)
        {
            permanent_feign(&mut unit, false);
            let unit = unit.update(ctx);
            restore_after_feign(ctx, &unit);
        }
    }
    if aura.effect_id & 3 == 0 {
        if aura.spell_id == 20578 {
            super::cannibalize::end(ctx, aura.target_guid);
        }
        if let Some(amp) =
            crate::encounter::dungeons::naxxramas::thaddius::amplification(aura.spell_id)
        {
            clear(ctx, aura.target_guid, amp);
        }
        if let Some(child) = shadowmeld_child(aura.spell_id, || {
            ctx.db
                .game_world_entity()
                .guid()
                .find(aura.target_guid)
                .is_some_and(|u| u.is_player())
        }) {
            clear(ctx, aura.target_guid, child);
            return;
        }
        match aura.spell_id {
            19574 => shed_auras(
                ctx,
                auras_on(ctx, aura.target_guid)
                    .filter(|a| {
                        BESTIAL_WRATH.contains(&a.spell_id) && a.caster_guid == aura.caster_guid
                    })
                    .collect(),
            ),
            _ if aura.eff_kind == super::A_MOD_STAT && aura.eff_p0 == 0 => {
                use crate::game_spell;
                if ctx
                    .db
                    .game_spell()
                    .spell_id()
                    .find(aura.spell_id)
                    .is_some_and(|h| h.family_name == 9 && h.family_flags & 0x8000 != 0)
                {
                    clear(ctx, aura.target_guid, 19486);
                }
            }
            _ => {}
        }
    }
    let Some(action) = removal(aura.spell_id, cause) else {
        return;
    };
    let caster = aura.caster_guid;
    let target = aura.target_guid;
    // A holder can contain several effects. Cast only after its last row is gone.
    if auras_on(ctx, target).any(|a| a.spell_id == aura.spell_id && a.caster_guid == caster) {
        return;
    }
    let units = ctx.db.game_world_entity();
    match action {
        Removal::Sleep => cast(ctx, target, target, 24004, None),
        Removal::Sting => {
            let source = if units.guid().find(caster).is_some() {
                caster
            } else {
                target
            };
            cast(ctx, source, target, 26233, None);
        }
        Removal::ItemCast(child) => {
            use crate::game_item_instance;
            let Some(unit) = units.guid().find(caster) else {
                return;
            };
            let item = cast_item.filter(|guid| {
                ctx.db
                    .game_item_instance()
                    .guid()
                    .find(*guid)
                    .is_some_and(|item| item.owner_guid == caster)
            });
            if let Some(request) = item_child(&unit, target, child, item) {
                if let Err(err) = super::cast_periodic_trigger(ctx, aura.spell_id, &request) {
                    log::info!(
                        "expired aura {} failed to cast {child}: {err}",
                        aura.spell_id
                    );
                }
            }
        }
        Removal::Itch(child) => cast(ctx, caster, target, child, None),
        Removal::Shake => cast(ctx, caster, caster, 12816, None),
        Removal::Hex => {
            for child in [12480, 12483] {
                cast(ctx, caster, target, child, Some(aura.spell_id));
            }
        }
        Removal::Clear(child) => clear(ctx, target, child),
        Removal::Stand => {
            if let Some(mut unit) = units.guid().find(target) {
                stoneform(&mut unit, false);
                unit.update(ctx);
            }
        }
    }
}

pub(super) fn period(spell: u32, kind: u8, index: u8) -> Option<u32> {
    match (spell, kind, index) {
        (21051 | 21827 | 21863, A_FLAG, _) => Some(2000),
        (20556, A_FLAG, 0) => Some(1000),
        (23410, A_FLAG, 0) => Some(5000),
        (6946 | 7057 | 16336, A_FLAG, 0) => Some(5000),
        (8067, A_FLAG, _) => Some(10000),
        (21094 | 23487, A_FLAG, _) => Some(5000),
        (29705 | 29726 | 29727, A_FLAG, _) => Some(3000),
        (24596, A_FLAG, _) => Some(1000),
        _ => None,
    }
}

pub(super) fn periodic(aura: &Aura) -> bool {
    // The low two bits of the packed spell effect key hold its index.
    period(aura.spell_id, aura.eff_kind, (aura.effect_id & 3) as u8).is_some()
}

fn periodic_child(spell: u32, combat: bool, mut roll: impl FnMut(u32) -> u32) -> Option<u32> {
    match spell {
        24596 if combat => match roll(99) {
            0..=6 => Some(8379),
            7..=13 => Some(6869),
            _ => None,
        },
        6946 | 7057 | 16336 if roll(99) < 5 => Some(match spell {
            6946 => 6945,
            7057 => 7067,
            _ => 16335 - roll(1),
        }),
        _ => None,
    }
}

fn party_emote(moving: bool, roll: impl FnOnce(u32) -> u32) -> u32 {
    [21, 4, 19, 11, 94][roll(if moving { 3 } else { 4 }) as usize]
}

// A holder can contribute several effect rows, but counts only once.
fn two_ribbons(rows: impl Iterator<Item = (u32, u64)>) -> bool {
    let mut ribbons = rows.filter(|(spell, _)| matches!(spell, 29705 | 29726 | 29727));
    let Some(first) = ribbons.next() else {
        return false;
    };
    ribbons.any(|holder| holder != first)
}

fn separated(ctx: &ReducerContext, aura: &Aura, target: &WorldEntity) -> bool {
    use crate::combat::reach::bounding_radius;
    let Some(caster) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(aura.caster_guid)
        .filter(|c| !c.dead)
    else {
        return false;
    };
    let Some(effect) = ctx.db.game_spell_effect().id().find(aura.effect_id) else {
        return false;
    };
    // WorldObject::IsWithinDistInMap uses both bounding radii and a strict upper bound.
    let limit = effect.radius_yd + bounding_radius(ctx, &caster) + bounding_radius(ctx, target);
    caster.map_id != target.map_id
        || caster.instance_id != target.instance_id
        || crate::world::distance_sq(ctx, &caster, target) >= limit * limit
}

// These links must check a dead player even if the aura survived death.
pub(super) fn animal_link(aura: &Aura) -> bool {
    aura.eff_kind == A_FLAG && matches!(aura.spell_id, 21827 | 21863)
}

fn animal_in_range(distance_sq: f32, radii: f32) -> bool {
    distance_sq < (50.0 + radii).powi(2)
}

fn follows(ctx: &ReducerContext, animal: &WorldEntity) -> bool {
    use crate::creatures::eventai::movement;
    movement::script_follow(ctx, animal).is_some() || movement::follow_target(ctx, animal).is_some()
}

fn animal_tick(ctx: &ReducerContext, aura: &Aura, player: &WorldEntity) {
    use crate::combat::reach::bounding_radius;
    use crate::creatures::eventai::{mobility, movement, FollowInstruction};
    use crate::creatures::tick::game_creature_spline;
    let Some(animal) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(aura.caster_guid)
        .filter(|u| !u.is_player())
    else {
        shed_auras(ctx, vec![aura.clone()]);
        return;
    };
    if animal.dead
        || player.dead
        || !crate::helpers::in_same_partition(&animal, player.map_id, player.instance_id)
        || !animal_in_range(
            crate::world::distance_sq(ctx, &animal, player),
            bounding_radius(ctx, &animal) + bounding_radius(ctx, player),
        )
    {
        // Removal normally arms two seconds. Losing the link uses the shorter timer.
        shed_auras(ctx, vec![aura.clone()]);
        let _ = mobility::force_despawn(ctx, animal.guid, 1000);
        return;
    }
    if follows(ctx, &animal)
        || animal.unit_flags & unit_flags::IN_COMBAT != 0
        || movement::chase(ctx, animal.guid).is_some()
        || movement::returning_home(ctx, animal.guid)
        || super::is_fleeing_or_confused(ctx, animal.guid)
        || ctx
            .db
            .game_creature_spline()
            .guid()
            .find(animal.guid)
            .is_some_and(|leg| leg.inform_point.is_some() || leg.back_off_from != 0)
    {
        return;
    }
    movement::follow(
        ctx,
        animal.guid,
        player,
        FollowInstruction {
            offset_bits: 3.0f32.to_bits(),
            angle_bits: 0,
            random_angle: false,
        },
    );
}

pub(super) fn tick(ctx: &ReducerContext, aura: &Aura) {
    use crate::creatures::tick::game_creature_spline;

    let target = aura.target_guid;
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target)
        .filter(|u| !u.dead || animal_link(aura))
    else {
        return;
    };
    match aura.spell_id {
        21051 if !unit.is_player() => {
            if !follows(ctx, &unit) {
                let _ = crate::creatures::eventai::mobility::force_despawn(ctx, target, 1);
            }
            return;
        }
        21827 | 21863 if unit.is_player() => return animal_tick(ctx, aura, &unit),
        20556 => return super::raid_scripts::trust(ctx, aura),
        23410 => return super::raid_scripts::wild_magic(ctx, &unit),
        21094 | 23487 => {
            if separated(ctx, aura, &unit) {
                let child = if aura.spell_id == 21094 { 21095 } else { 23492 };
                cast(ctx, target, target, child, None);
            }
            return;
        }
        29705 | 29726 | 29727 => {
            if two_ribbons(auras_on(ctx, target).map(|row| (row.spell_id, row.caster_guid))) {
                cast(ctx, target, aura.caster_guid, 29175, None);
            }
            return;
        }
        _ => {}
    }
    let roll = |max| super::rolls::integer_roll(ctx, target, max);
    if aura.spell_id == 8067 {
        let moving = unit.movement_flags & lyracore_shared::movement_flags::MASK_MOVING != 0
            || crate::world::leg_in_flight(
                &unit,
                ctx.db.game_creature_spline().guid().find(target).as_ref(),
                crate::time::now_micros(ctx),
            );
        let _ = crate::creatures::rest::play_emote(ctx, unit, party_emote(moving, roll), 0);
        return;
    }
    let combat = unit.unit_flags & unit_flags::IN_COMBAT != 0;
    if let Some(child) = periodic_child(aura.spell_id, combat, roll) {
        let source = matches!(aura.spell_id, 6946 | 24596).then_some(aura.spell_id);
        cast(ctx, target, target, child, source);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undying_soul_only_expires_on_a_living_grounded_player_outside_combat() {
        let mut caster = WorldEntity::blank(1, 0, 0, [0.; 4]);
        caster.type_mask |= lyracore_shared::constants::type_mask::PLAYER_BIT;
        caster.health = 1;
        caster.dead = false;
        assert_eq!(
            undying_destination(Shed::Expiry, &caster, false, || true),
            Some(UndyingDestination::DieHere)
        );
        assert_eq!(
            undying_destination(Shed::Expiry, &caster, false, || false),
            Some(UndyingDestination::SafeLocation(4))
        );
        caster.unit_bytes_0 = 2;
        assert_eq!(
            undying_destination(Shed::Expiry, &caster, false, || false),
            Some(UndyingDestination::SafeLocation(10))
        );
        assert_eq!(
            undying_destination(Shed::Dispel, &caster, false, || true),
            None
        );
        assert_eq!(
            undying_destination(Shed::Expiry, &caster, true, || true),
            None
        );
        caster.unit_flags |= unit_flags::IN_COMBAT;
        assert_eq!(
            undying_destination(Shed::Expiry, &caster, false, || true),
            None
        );
        caster.unit_flags = 0;
        caster.dead = true;
        assert_eq!(
            undying_destination(Shed::Expiry, &caster, false, || true),
            None
        );
    }

    #[test]
    fn temporary_health_is_spent_before_the_maximum_falls_and_never_revives() {
        use lyracore_shared::spell::taxonomy::A_MOD_HEALTH_POWER;
        assert!(temporary_health(12976, A_MOD_HEALTH_POWER));
        assert!(temporary_health(23782, A_MOD_HEALTH_POWER));
        assert!(!temporary_health(23783, A_MOD_HEALTH_POWER));
        assert!(!temporary_health(12976, A_FLAG));
        let mut unit = WorldEntity::blank(1, 0, 0, [0.0; 4]);
        unit.max_health = 1150;
        unit.health = 800;
        shift_health(&mut unit, 150);
        assert_eq!(unit.health, 950);
        assert_eq!(gift_heal(unit.max_health, 0.4), 172);
        assert_eq!(gift_heal(unit.max_health, 0.6), 173);
        shift_health(&mut unit, -150);
        assert_eq!(unit.health, 800);
        unit.health = 150;
        shift_health(&mut unit, -150);
        assert_eq!(unit.health, 1);
        unit.health = 0;
        shift_health(&mut unit, -150);
        assert_eq!(unit.health, 0);
    }

    #[test]
    fn shadowmeld_links_elusiveness_only_for_a_player() {
        assert_eq!(shadowmeld_child(20580, || true), Some(21009));
        assert_eq!(shadowmeld_child(20580, || false), None);
        assert_eq!(
            shadowmeld_child(21009, || panic!("child cannot recurse")),
            None
        );
    }
    #[test]
    fn bestial_wrath_immunities_coexist_with_the_parent_and_each_other() {
        for child in BESTIAL_WRATH {
            assert!(companions(19574, child));
            assert!(!companions(19575, child));
            for other in BESTIAL_WRATH {
                assert!(companions(other, child));
            }
        }
    }

    #[test]
    fn scorpid_stamina_scales_the_signed_strength_penalty_by_talent_rank() {
        assert_eq!(
            [2387, 2388, 2389, 2390, 2391].map(|script| scorpid_stamina(script, -39)),
            [0, -3, -7, -11, 0]
        );
    }
    #[test]
    fn dragon_pulses_leave_their_persistent_marks_intact() {
        for (mark, pulse) in [(23182, 23183), (25040, 25042)] {
            assert!(companions(mark, pulse));
            assert!(companions(pulse, mark));
        }
        assert!(!companions(23182, 25042));
    }

    #[test]
    fn expiry_of_11826_keeps_the_players_original_item_and_target() {
        assert_eq!(removal(11826, Shed::Expiry), Some(Removal::ItemCast(11828)));
        for cause in [Shed::Death, Shed::Cancel, Shed::Dispel, Shed::Removal] {
            assert_eq!(removal(11826, cause), None);
        }
        let mut caster = WorldEntity::blank(7, 0, 0, [0.; 4]);
        assert!(item_child(&caster, 9, 11828, Some(12)).is_none());
        caster.type_mask = lyracore_shared::constants::type_mask::PLAYER;
        for item in [Some(12), None] {
            let child = item_child(&caster, 9, 11828, item).unwrap();
            assert_eq!(
                (
                    child.caster_guid,
                    child.target_guid,
                    child.spell_id,
                    child.cast_item
                ),
                (7, 9, 11828, item)
            );
        }
    }

    #[test]
    fn expiry_dispel_and_death_choose_distinct_removal_casts() {
        for cause in [
            Shed::Expiry,
            Shed::Dispel,
            Shed::Death,
            Shed::Removal,
            Shed::EndingChannel,
            Shed::BeforeProjection,
        ] {
            for poison in [24002, 24003] {
                assert_eq!(
                    removal(poison, cause),
                    (cause == Shed::Expiry).then_some(Removal::Sleep)
                );
            }
            for (spell, child) in [(25185, 25187), (26077, 26078)] {
                assert_eq!(
                    removal(spell, cause),
                    (cause == Shed::Expiry).then_some(Removal::Itch(child))
                );
            }
            assert_eq!(
                removal(26180, cause),
                (cause == Shed::Dispel).then_some(Removal::Sting)
            );
            assert_eq!(removal(12479, cause), Some(Removal::Hex));
            assert_eq!(
                removal(12774, cause),
                (cause != Shed::Death).then_some(Removal::Shake)
            );
        }
    }

    #[test]
    fn animal_links_check_every_two_seconds_and_measure_fifty_yards_between_edges() {
        for spell in [21051, 21827, 21863] {
            assert_eq!(period(spell, A_FLAG, 0), Some(2000));
            assert_eq!(period(spell, super::super::A_PERIODIC_DAMAGE, 0), None);
        }
        assert!(animal_in_range(51.9f32.powi(2), 2.0));
        assert!(!animal_in_range(52.0f32.powi(2), 2.0));
    }

    #[test]
    fn ribbon_ticks_count_holders_instead_of_effects() {
        for spell in [29705, 29726, 29727] {
            assert_eq!(period(spell, A_FLAG, 1), Some(3000));
        }
        assert!(!two_ribbons(
            [(29705, 1), (29705, 1), (29715, 2)].into_iter()
        ));
        assert!(two_ribbons([(29705, 1), (29705, 2)].into_iter()));
        assert!(two_ribbons([(29726, 1), (29727, 1)].into_iter()));
        for spell in [21094, 23487] {
            assert_eq!(period(spell, A_FLAG, 0), Some(5000));
            assert_eq!(
                period(spell, lyracore_shared::spell::taxonomy::A_INERT, 0),
                None
            );
        }
    }

    #[test]
    fn periodic_curses_roll_once_before_choosing_a_phantom() {
        for (spell, child) in [(6946, 6945), (7057, 7067), (16336, 16335)] {
            assert_eq!(period(spell, A_FLAG, 0), Some(5000));
            assert_eq!(period(spell, A_FLAG, 1), None);
            for first in 0..100 {
                let mut draws = vec![99];
                if spell == 16336 && first < 5 {
                    draws.insert(0, 1);
                }
                let result = periodic_child(spell, false, |max| {
                    assert_eq!(draws.pop(), Some(max));
                    if max == 99 {
                        first
                    } else {
                        0
                    }
                });
                assert!(draws.is_empty());
                assert_eq!(result, (first < 5).then_some(child));
            }
        }
        assert_eq!(periodic_child(16336, true, |_| 1), Some(16334));
    }

    #[test]
    fn venom_uses_one_combat_roll_and_party_time_dances_only_at_rest() {
        assert_eq!(period(24596, A_FLAG, 0), Some(1000));
        assert_eq!(period(8067, A_FLAG, 0), Some(10000));
        assert_eq!(periodic_child(24596, false, |_| panic!()), None);
        for roll in 0..100 {
            let mut draws = 0;
            let result = periodic_child(24596, true, |max| {
                assert_eq!(max, 99);
                draws += 1;
                roll
            });
            assert_eq!(draws, 1);
            assert_eq!(
                result,
                [Some(8379), Some(6869), None][(roll / 7).min(2) as usize]
            );
        }
        for moving in [true, false] {
            let max = if moving { 3 } else { 4 };
            for index in 0..=max {
                assert_eq!(
                    party_emote(moving, |limit| {
                        assert_eq!(limit, max);
                        index
                    }),
                    [21, 4, 19, 11, 94][index as usize]
                );
            }
        }
    }

    #[test]
    fn leaving_permanent_feign_preserves_control_and_stay_before_resuming_chase() {
        assert_eq!(after_feign(true, false, Some(7)), None);
        assert_eq!(
            after_feign(false, true, Some(7)),
            Some(ResumeMotion::Default)
        );
        assert_eq!(after_feign(false, false, None), Some(ResumeMotion::Default));
        assert_eq!(
            after_feign(false, false, Some(7)),
            Some(ResumeMotion::Chase(7))
        );
    }

    #[test]
    fn permanent_feign_sets_and_clears_the_dead_display_without_killing_the_creature() {
        let mut unit = WorldEntity::blank(1, 0, 0, [0.; 4]);
        unit.dynamic_flags = 1;
        permanent_feign(&mut unit, true);
        assert_eq!(
            unit.dynamic_flags,
            1 | lyracore_shared::constants::unit_dynamic_flags::DEAD
        );
        assert!(!unit.dead);
        permanent_feign(&mut unit, false);
        assert_eq!(unit.dynamic_flags, 1);
    }
    #[test]
    fn sentry_view_uses_only_the_air_totem_and_resets_without_it_or_on_removal() {
        let owned = [(7, None), (8, Some(1)), (9, Some(3))];
        assert_eq!(sentry_view(true, owned.into_iter()), 9);
        assert_eq!(sentry_view(true, owned.into_iter().take(2)), 0);
        assert_eq!(sentry_view(false, owned.into_iter()), 0);
    }

    #[test]
    fn stoned_holds_only_the_creature_caster_and_releases_selectability() {
        let mut unit = WorldEntity::blank(1, 0, 0, [0.; 4]);
        unit.unit_flags = unit_flags::IN_COMBAT;
        assert!(stone_caster(&mut unit, true));
        assert_eq!(
            unit.unit_flags,
            unit_flags::IN_COMBAT | unit_flags::NOT_SELECTABLE
        );
        assert!(stone_caster(&mut unit, false));
        assert_eq!(unit.unit_flags, unit_flags::IN_COMBAT);
        unit.type_mask = lyracore_shared::constants::type_mask::PLAYER;
        assert!(!stone_caster(&mut unit, true));
        assert_eq!(unit.unit_flags, unit_flags::IN_COMBAT);
    }

    #[test]
    fn stoneform_changes_only_the_stand_byte_and_selectability() {
        let mut unit = WorldEntity::blank(1, 0, 0, [0.; 4]);
        unit.unit_bytes_1 = 0x12345607;
        unit.unit_flags = unit_flags::IN_COMBAT;
        stoneform(&mut unit, true);
        assert_eq!(unit.unit_bytes_1, 0x1234560a);
        assert_eq!(
            unit.unit_flags,
            unit_flags::IN_COMBAT | unit_flags::NOT_SELECTABLE
        );
        stoneform(&mut unit, false);
        assert_eq!(unit.unit_bytes_1, 0x12345600);
        assert_eq!(unit.unit_flags, unit_flags::IN_COMBAT);
    }

    #[test]
    fn suppression_stops_at_the_last_phase_and_only_party_fever_checks_combat() {
        assert_eq!(next_phase(0), 1);
        assert_eq!(next_phase(30), 31);
        assert_eq!(next_phase(31), 31);
        assert!(dance(6758, true, false));
        assert!(!dance(6758, false, false));
        assert!(!dance(6758, true, true));
        assert!(dance(24984, false, true));
        assert!(dance(25165, false, true));
    }
}
