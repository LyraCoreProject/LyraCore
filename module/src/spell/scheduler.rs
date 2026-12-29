use spacetimedb::{log, reducer, ReducerContext, Table, TimeDuration, Timestamp};

use crate::creatures::twins;
use crate::world::power_pool::request_resurrected_power;
use crate::{game_world_entity, WorldEntity};
use lyracore_shared::spell::taxonomy::{PERIODIC_PERCENT_OF_MAX, PERIODIC_POWER_BURN};

use super::*;
use crate::{
    game_aura, game_ground_area_schedule, game_pending_cast, game_resurrect_request, game_spell,
    game_spell_effect, Aura, AuraSchedule, GroundAreaSchedule, PendingCast, PendingSpellImpact,
    ResurrectRequest, SpellCastEvent,
};

#[reducer]
pub(crate) fn fire_pending_cast(ctx: &ReducerContext, sched: PendingCast) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    // Release this cast identity before effect hooks can begin another cast.
    ctx.db
        .game_pending_cast()
        .scheduled_id()
        .delete(sched.scheduled_id);
    let result =
        crate::battleground::complete_opening(ctx, sched.scheduled_id, sched.spell_id, |object| {
            let mut request = sched.request();
            request.battleground_object = object;
            crate::vmap::with_query_cache(|| {
                complete_cast(ctx, &request, sched.began_at(), sched.scheduled_id)
            })
        });
    clear_dead_callback_cast_admission(ctx, sched.caster_guid, sched.spell_id);
    crate::native::spell::refresh_cast_target(
        ctx,
        sched.caster_guid,
        sched.spell_id,
        sched.target_guid,
    );
    if let Err(e) = &result {
        log::info!(
            "pending cast {} (spell {}, caster {}) did not resolve: {}",
            sched.scheduled_id,
            sched.spell_id,
            sched.caster_guid,
            e
        );
        if let Some(refusal) = e.item_refusal {
            crate::native::inventory::item_refused(ctx, sched.caster_guid, refusal);
        }
        if let Some(refusal) = e.pet_refusal {
            crate::native::pet::pet_refused(ctx, sched.caster_guid, refusal);
        }
        // The failed SMSG_CAST_RESULT names the refusing Gate (vmangos) and clears the cast bar.
        crate::SpellCastEvent::insert_at(
            ctx,
            SpellCastEvent {
                is_interrupted: true,
                failure_reason: e.reason.failure_code(),
                ..SpellCastEvent::signal(
                    ctx,
                    sched.caster_guid,
                    sched.spell_id,
                    SpellCastEventKind::Interrupt,
                )
            },
            crate::native::spell::GoDelivery::Interrupted {
                requested_spell: sched.extras.as_ref().and_then(|e| e.requested_spell),
            },
        );
    }
    crate::hooks::fire_on_cast_finished(
        ctx,
        &crate::hooks::CastFinishedPayload {
            caster_guid: sched.caster_guid,
            target_guid: sched.target_guid,
            scheduled_id: sched.scheduled_id,
            outcome: match result {
                Ok(()) => CastFinish::Resolved,
                Err(refusal) => CastFinish::Refused(refusal.into()),
            },
        },
    );
    if lyracore_shared::guid::high(sched.caster_guid) == lyracore_shared::guid::PET {
        crate::creatures::pet_spell::cast_if_due(ctx, sched.caster_guid);
    }
}

#[reducer]
pub fn fire_spell_impact(ctx: &ReducerContext, sched: PendingSpellImpact) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    crate::pass::run(ctx, || crate::spell::cast::land_spell_impact(ctx, sched));
}

pub(crate) fn do_cast_spell(
    ctx: &ReducerContext,
    caster: crate::WorldEntity,
    spell_id: u32,
    target_guid: u64,
) -> Result<(), crate::spell::CastGateRefusal> {
    if !knows_active_spell(ctx, caster.guid, spell_id) {
        return Err(format!("spell {spell_id} is not in the caster's spellbook").into());
    }
    let target = if target_guid == 0 {
        caster.guid
    } else {
        target_guid
    };
    begin_cast(
        ctx,
        &CastRequest {
            client_initiated: true,
            explicit_self: target_guid == caster.guid,
            ..CastRequest::new(caster.guid, spell_id, caster.level as u8, target)
        },
        CreatureSpellCasterAdmission::Living,
    )
    .map(|_| ())
}

pub(crate) fn apply_cast_spell_at(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    spell_id: u32,
    target_guid: u64,
    x: f32,
    y: f32,
    z: f32,
) -> Result<(), crate::spell::CastGateRefusal> {
    if !knows_active_spell(ctx, caster.guid, spell_id) {
        return Err(format!("spell {spell_id} is not in the caster's spellbook").into());
    }
    if !(x.is_finite() && y.is_finite() && z.is_finite()) {
        return Err(format!("cast_spell_at: non-finite ground point ({x},{y},{z})").into());
    }
    let target = if target_guid == 0 {
        caster.guid
    } else {
        target_guid
    };
    begin_cast(
        ctx,
        &CastRequest {
            client_initiated: true,
            explicit_self: target_guid == caster.guid,
            dest: Some((x, y, z)),
            ..CastRequest::new(caster.guid, spell_id, caster.level as u8, target)
        },
        CreatureSpellCasterAdmission::Living,
    )
    .map(|_| ())
}

fn return_to_resurrector(
    ctx: &ReducerContext,
    target: &WorldEntity,
    site: super::tables::ResurrectionSite,
) -> bool {
    let guid = target.guid;
    let mut map = site.map_id;
    let mut instance = site.instance_id;
    let mut pose = [site.x, site.y, site.z, site.orientation];
    if map != target.map_id
        && crate::instance::is_dungeon_map(map)
        && crate::native::instance_shard::queue_resurrection(ctx, guid, map, pose)
    {
        return true;
    }
    if map == target.map_id {
        instance = target.instance_id;
    } else if instance != 0
        && crate::instance::is_dungeon_map(map)
        && crate::instance::bound_run(ctx, guid, map) != Some(instance)
    {
        let Some(portal) = crate::areatrigger::resurrection_entrance(ctx, map) else {
            return false;
        };
        map = portal.target_map;
        pose = [portal.x, portal.y, portal.z, portal.o];
        instance = 0;
    }
    let Ok(remote) = crate::world::teleport_gate(ctx, guid, map, instance) else {
        return false;
    };
    if map != target.map_id && crate::instance::is_dungeon_map(map) && remote.is_none() {
        let Ok(run) = crate::instance::resolve_or_create_instance(ctx, guid, map) else {
            return false;
        };
        instance = run;
    }
    if let Err(refusal) = crate::world::teleport(ctx, guid, map, instance, pose) {
        log::info!("resurrection: {guid} revived in place: {refusal}");
        return false;
    }
    true
}

pub(crate) fn do_resurrect_response(
    ctx: &ReducerContext,
    target_guid: u64,
    accept: bool,
) -> Result<(), crate::Refusal> {
    let req = ctx
        .db
        .game_resurrect_request()
        .target_guid()
        .find(target_guid)
        .ok_or_else(|| "no pending resurrect offer".to_string())?;
    ResurrectRequest::delete(ctx, target_guid);
    if !accept {
        return Ok(());
    }
    let Some(target) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target_guid)
        .filter(|t| t.dead)
    else {
        return Ok(());
    };
    let (health, mana) = if req.health == 0 {
        resurrection_percent(&target, req.points)
    } else {
        (req.health, req.mana)
    };
    // Set the delayed operation before TeleportTo can trigger corpse-map revival.
    let mut row = crate::ghost::death(ctx, target_guid)
        .unwrap_or_else(|| crate::ghost::CharacterDeath::body(target_guid, false));
    row.accepted = Some(crate::ghost::OfferedVitals {
        health,
        mana,
        offered_run: req.site.map_or(0, |site| site.instance_id),
    });
    crate::ghost::save_death(ctx, row);
    let moved = req
        .site
        .is_some_and(|site| return_to_resurrector(ctx, &target, site));
    if awaiting_ack(
        moved,
        crate::native::is_teleporting(ctx, target_guid),
        crate::native::instance_shard::resurrection_pending(ctx, target_guid),
    ) {
        return Ok(());
    }
    if finish_delayed_resurrection(ctx, target_guid) && moved {
        crate::pvp::landed(ctx, target_guid);
    }
    Ok(())
}

fn awaiting_ack(moved: bool, teleporting: bool, admitting: bool) -> bool {
    moved && (teleporting || admitting)
}

pub(crate) fn finish_delayed_resurrection(ctx: &ReducerContext, guid: u64) -> bool {
    let Some(vitals) = crate::ghost::death(ctx, guid).and_then(|row| row.accepted) else {
        return false;
    };
    let Some(mut target) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|t| t.dead)
    else {
        return false;
    };
    target.health = vitals.health.min(target.max_health).max(1);
    target.set_each_pool(|pool| request_resurrected_power(pool, vitals.mana));
    target.update(ctx);
    crate::ghost::finish_resurrection(ctx, guid);
    true
}

pub(crate) fn cancel_repeat(ctx: &ReducerContext, guid: u64, spell_id: u32) {
    use crate::game_melee_attack;

    if ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(guid)
        .is_some_and(|row| {
            row.ranged_spell_id != 0 && (spell_id == 0 || row.ranged_spell_id == spell_id)
        })
    {
        crate::MeleeAttack::end_auto_repeat(ctx, guid);
    }
}

/// vmangos HandleCancelCastOpcode filters each non-melee slot by spell ID. The queued
/// melee strike is independent of that filter, even when the named cast already ended.
pub(crate) fn do_cancel_cast(ctx: &ReducerContext, guid: u64, spell_id: u32) {
    interrupt_non_melee_spells(ctx, guid, spell_id);
    crate::combat::queued_strike::interrupt_of(ctx, guid);
}

/// vmangos SpellCaster::InterruptNonMeleeSpells(false, spell_id) leaves launched
/// missiles and queued melee strikes alone. Each slot has its own spell filter.
pub(crate) fn interrupt_non_melee_spells(ctx: &ReducerContext, guid: u64, spell_id: u32) {
    let matches = |id| spell_id == 0 || spell_id == id;
    if pending_cast(ctx, guid).is_some_and(|cast| matches(cast.spell_id)) {
        interrupt_cast(ctx, guid);
    }
    cancel_repeat(ctx, guid, spell_id);
    for id in super::control::channel_spell_ids(ctx, guid) {
        if matches(id) {
            super::control::end_channel(ctx, guid, id);
        }
    }
}

/// vmangos HandleCancelChanneling ignores the packet ID and leaves triggered channels alone.
pub(crate) fn do_cancel_channel(ctx: &ReducerContext, guid: u64) {
    let triggered = super::control::triggered_channel(ctx, guid);
    for id in super::control::channel_spell_ids(ctx, guid) {
        if Some(id) != triggered {
            super::control::end_channel(ctx, guid, id);
        }
    }
}

pub(crate) fn do_cancel_aura(
    ctx: &ReducerContext,
    player_guid: u64,
    spell_id: u32,
) -> Result<(), crate::Refusal> {
    use lyracore_shared::constants::unit_flags::POSSESSED;
    use lyracore_shared::spell::taxonomy::{
        CAST_FLAG_AREA_AURA, CAST_FLAG_NO_AURA_CANCEL, CAST_FLAG_PET_AREA_AURA,
    };

    const NO_AURA_CANCEL: u32 = 0x80000000;
    const DO_NOT_DISPLAY: u32 = 0x80;

    if crate::ghost::is_ghost_spell(spell_id) {
        return Err("ghost effects end on resurrection".into());
    }
    let spell = ctx
        .db
        .game_spell()
        .spell_id()
        .find(spell_id)
        .ok_or_else(|| format!("unknown spell {spell_id}"))?;
    if spell.attributes & (SPELL_ATTR_PASSIVE | NO_AURA_CANCEL | DO_NOT_DISPLAY) != 0
        || spell.cast_flags & CAST_FLAG_NO_AURA_CANCEL != 0
        || ctx
            .db
            .game_world_entity()
            .guid()
            .find(player_guid)
            .is_some_and(|player| player.unit_flags & POSSESSED != 0)
    {
        return Err(format!("spell {spell_id} cannot be cancelled").into());
    }
    if spell.negative() && !crate::spell::charm::may_cancel_possession(ctx, player_guid, spell_id) {
        return Err(format!("spell {spell_id} is a debuff and cannot be cancelled").into());
    }
    // HandleCancelAuraOpcode interrupts the matching channel even when only its target
    // holds an Aura. Ending a different spell would clear the active channel's delay.
    if spell.channelled() {
        if !super::control::channel_spell_ids(ctx, player_guid).contains(&spell_id) {
            return Err(format!("no active channel {spell_id} on the caller").into());
        }
        super::control::end_channel(ctx, player_guid, spell_id);
        return Ok(());
    }
    let area = spell.cast_flags & (CAST_FLAG_AREA_AURA | CAST_FLAG_PET_AREA_AURA) != 0;
    let mut cancelled: Vec<Aura> = auras_on(ctx, player_guid)
        .filter(|a| a.spell_id == spell_id && (!area || a.caster_guid == player_guid))
        .collect();
    if cancelled.is_empty() {
        return Err(format!("no cancelable aura {spell_id} on the caller").into());
    }
    // HandleModStealth: manually cancelling Rogue Stealth also ends Vanish.
    if spell.family_name == lyracore_shared::spell::taxonomy::SPELL_FAMILY_ROGUE
        && spell.family_flags & 0x0040_0000 != 0
        && cancelled.iter().any(|a| a.eff_kind == A_STEALTH)
    {
        cancelled.extend(
            auras_on(ctx, player_guid)
                .filter(|a| matches!(a.spell_id, 11327 | 11329) && a.spell_id != spell_id),
        );
    }
    super::proc::cancel_combustion(ctx, player_guid, &mut cancelled);
    super::tables::shed(ctx, cancelled, super::tables::Shed::Cancel);
    Ok(())
}

/// The targets a tick pass hit, each with the one Spell that dealt all its ticks, or zero when
/// several did. vmangos breaks at each tick, sparing that tick's Spell, so an Aura survives the
/// pass only when every tick on its unit was of its own Spell.
struct TickedSpells(std::collections::BTreeMap<u64, u32>);

impl TickedSpells {
    fn new() -> Self {
        Self(std::collections::BTreeMap::new())
    }

    /// Whether a tick of another Spell has already hit the target in this pass.
    fn hit_by_other_than(&self, target_guid: u64, spell_id: u32) -> bool {
        self.0
            .get(&target_guid)
            .is_some_and(|&ticked| ticked != spell_id)
    }

    fn note(&mut self, target_guid: u64, spell_id: u32) {
        self.0
            .entry(target_guid)
            .and_modify(|spared| {
                if *spared != spell_id {
                    *spared = 0;
                }
            })
            .or_insert(spell_id);
    }

    /// Folds absorbed ticks into the damaged targets and returns the targets that only absorbed.
    fn merge_absorbed(&mut self, absorbed: Self) -> Self {
        let mut absorbed_only = Self::new();
        for (target_guid, spell_id) in absorbed.0 {
            if self.0.contains_key(&target_guid) {
                self.note(target_guid, spell_id);
            } else {
                absorbed_only.0.insert(target_guid, spell_id);
            }
        }
        absorbed_only
    }

    fn into_targets(self) -> impl Iterator<Item = (u64, u32)> {
        self.0.into_iter()
    }
}

/// The Aura breaks a tick pass owes its targets, run once the pass has shed its expired Auras.
#[must_use]
pub(super) struct TickBreaks {
    damaged: TickedSpells,
    absorbed: TickedSpells,
}

impl TickBreaks {
    pub(super) fn apply(mut self, ctx: &ReducerContext) {
        let absorbed_only = self.damaged.merge_absorbed(self.absorbed);
        for (target_guid, spared_spell) in absorbed_only.into_targets() {
            break_auras_on_absorbed_hit(ctx, target_guid, 0, true, spared_spell);
        }
        for (target_guid, spared_spell) in self.damaged.into_targets() {
            break_auras_on_damage(ctx, target_guid, 0, true, spared_spell);
        }
    }
}

/// vmangos `Unit::Update` ticks a unit's Auras in spell id order and breaks at each tick, so an Aura
/// that an earlier tick of another Spell broke in this pass does not tick.
fn broken_earlier_in_pass(
    ctx: &ReducerContext,
    aura: &Aura,
    damaged: &TickedSpells,
    absorbed: &TickedSpells,
) -> bool {
    let by_damage = damaged.hit_by_other_than(aura.target_guid, aura.spell_id);
    let by_absorb = absorbed.hit_by_other_than(aura.target_guid, aura.spell_id);
    (by_damage || by_absorb)
        && aura.applied_at != crate::time::now(ctx)
        && crate::combat::reads::spell(ctx, aura.spell_id).is_some_and(|spell| {
            breaks_on_damage(spell.aura_interrupt) && (by_damage || spell.proc_flags == 0)
        })
}

// Aura::PeriodicTick uses four ticks per phase for Curse of Agony and two for Starshards.
// Keep a countdown on the aura because a late map update can discard whole periods.
pub(crate) fn progressive_ticks(spell: &crate::Spell) -> i32 {
    match spell.family_name {
        5 if spell.family_flags & 0x400 != 0 => 12,
        6 if spell.family_flags & 0x20_0000 != 0 => 6,
        _ => 0,
    }
}

fn percent_damage(max_health: u32, percent: i32) -> u32 {
    (u64::from(max_health) * percent.max(0) as u64 / 100).min(u64::from(u32::MAX)) as u32
}

#[test]
fn percent_damage_uses_the_current_maximum_and_truncates_whole_points() {
    assert_eq!(percent_damage(199, 5), 9);
    assert_eq!(percent_damage(200, 5), 10);
    assert_eq!(percent_damage(200, -1), 0);
}

fn periodic_damage(
    aura: &Aura,
    spell: &crate::Spell,
    base_points: i32,
    damage_done: impl FnOnce(f32) -> f32,
) -> f32 {
    // Aura::PeriodicTick recalculates Consecration from m_currentBasePoints.
    if spell.family_name == 10 && spell.family_flags & 0x20 != 0 {
        return damage_done(base_points as f32);
    }
    // Ignite stores the sum of unequal crit contributions, not a per-stack value.
    if aura.spell_id == super::proc::IGNITE {
        return aura.amount as f32;
    }
    let amount = crate::modifiers::stacked_amount(aura.amount, aura.stacks) as f32;
    if aura.amount_remaining <= 0 {
        return amount;
    }
    let (width, divisor) = match progressive_ticks(spell) {
        12 => (4, 2.0),
        6 => (2, 3.0),
        _ => return amount,
    };
    // Only the unmodified effect value participates in the adjustment.
    let phase = 1 - (aura.amount_remaining - 1) / width;
    amount + phase as f32 * (base_points as f32 / divisor)
}

fn tick_hit(spell_id: u32) -> crate::combat::Hit {
    crate::combat::Hit {
        periodic: true,
        ..crate::combat::Hit::spell(crate::combat::HitSource::Spell, spell_id, false)
    }
}

/// Whether the unit a channel Aura aims at, other than its caster, is dead or gone.
pub(super) fn channel_target_gone(ctx: &ReducerContext, aura: &Aura) -> bool {
    aura.channel_target != 0
        && aura.channel_target != aura.caster_guid
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(aura.channel_target)
            .is_none_or(|unit| unit.dead)
}

/// vmangos `Aura::Update`: the next tick is a period after the one dealt, unless the tick dealt
/// was more than a period late; then the timer restarts at zero and the backlog is dropped, so the
/// next tick falls on the next map update.
fn next_tick_after(dealt_micros: i64, period_ms: u32, now_micros: i64) -> i64 {
    let period = i64::from(period_ms) * 1000;
    if now_micros - dealt_micros > period {
        now_micros + 1
    } else {
        dealt_micros + period
    }
}

/// Whether the spell applies an Aura to a unit other than its caster.
pub(super) fn channel_aims_an_aura_away(ctx: &ReducerContext, spell_id: u32) -> bool {
    ctx.db
        .game_spell_effect()
        .by_spell()
        .filter(&spell_id)
        .any(|effect| {
            effect.kind & lyracore_shared::spell::taxonomy::KIND_AURA_BIT != 0
                && effect.target != lyracore_shared::spell::taxonomy::T_SELF
        })
}

fn tick_happiness(ctx: &ReducerContext, aura: &Aura, target: &WorldEntity) -> bool {
    // Aura::PeriodicTick checks school immunity again before every gain.
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(aura.caster_guid)
        .is_some()
    {
        let spell = crate::combat::reads::spell(ctx, aura.spell_id);
        if spell
            .is_some_and(|spell| school_refuses_spell(ctx, aura.caster_guid, target, &spell, false))
        {
            crate::native::combat::spell_or_damage_immune(
                ctx,
                aura.caster_guid,
                target.guid,
                aura.spell_id,
            );
            return false;
        }
    }
    crate::creatures::pet_care::modify_happiness(ctx, target.guid, aura.amount.max(0))
}

/// The log kind of a heal or energize tick, by whether it restores a percent of the maximum.
fn periodic_log_kind(aura: &Aura) -> SpellCastEventKind {
    if aura.eff_p1 == PERIODIC_PERCENT_OF_MAX {
        SpellCastEventKind::PercentPeriodicLog
    } else {
        SpellCastEventKind::PeriodicLog
    }
}

pub(crate) fn is_due_for_expiry(eff_kind: u8, expires_at: Timestamp, now: Timestamp) -> bool {
    expires_at <= now && eff_kind != A_STEALTH
}

/// Whether the Aura deals, heals, energizes or triggers on a tick still to come.
pub(crate) fn is_periodic_effect(aura: &Aura) -> bool {
    (matches!(
        aura.eff_kind,
        A_PERIODIC_DAMAGE
            | A_PERIODIC_HEAL
            | A_PERIODIC_ENERGIZE
            | A_PERIODIC_TRIGGER
            | A_PERIODIC_SELF_TRIGGER
    ) || scripted_aura::periodic(aura))
        && aura.period_ms > 0
        && aura.next_tick_micros > 0
}

/// vmangos `Aura::Update` ticks at `m_periodicTimer == 0`, so a periodic effect's tick due no later
/// than its Aura's end is owed, even to a pass after that end: Corruption's fourth tick lands at
/// its twelfth second. A charm's heartbeat or a channel's range check ends with its Aura.
pub(crate) fn owes_last_tick(aura: &Aura) -> bool {
    is_periodic_effect(aura)
        && aura.next_tick_micros <= aura.expires_at.to_micros_since_unix_epoch()
}

/// A creature charm can land between one-second Aura scans. Wake at its
/// heartbeat just like a periodic effect, but never owe a roll after expiry.
pub(super) fn needs_tick_wake(aura: &Aura) -> bool {
    owes_last_tick(aura)
        || (super::charm::projects(aura.eff_kind, aura.eff_p0)
            && aura.period_ms > 0
            && aura.next_tick_micros > 0
            && aura.next_tick_micros <= aura.expires_at.to_micros_since_unix_epoch())
}

/// Whether the pass at `now` ticks the Aura: up to its end, and past it only for a tick owed.
pub(super) fn ticks_at(aura: &Aura, now: Timestamp) -> bool {
    aura.period_ms > 0 && (aura.expires_at >= now || owes_last_tick(aura))
}

// Run periodic effects before expiry so the final tick at the boundary is delivered.
#[reducer]
pub fn tick_auras(ctx: &ReducerContext, _schedule: AuraSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    aura_pass(ctx);
}

pub(crate) fn aura_pass(ctx: &ReducerContext) {
    let _reads = crate::pass::hold_reads();
    crate::native::aura::relay_scope(ctx, || tick_auras_in_scope(ctx));
}

fn tick_auras_in_scope(ctx: &ReducerContext) {
    let now = crate::time::now(ctx);
    let now_micros = now.to_micros_since_unix_epoch();
    let auras = ctx.db.game_aura();
    super::sleep::follow(ctx, now_micros);

    let mut due: Vec<Aura> = auras
        .by_next_tick()
        .filter(1..=now_micros)
        .filter(|a| ticks_at(a, now))
        .filter(|a| !ground_area::gave(ctx, a.id))
        .collect();
    super::channel_cost::charge_per_second_costs(ctx, &mut due, now_micros);
    let breaks = tick_due(ctx, due);

    expire_due(ctx, now);
    super::periodic_tick::arm_next_expiry(ctx, now);
    // Break auras after cadence advancement to avoid advancing or deleting them twice.
    breaks.apply(ctx);
}

/// Run after periodic effects so a tick due at the duration boundary still lands.
pub(super) fn expire_due(ctx: &ReducerContext, now: Timestamp) {
    let auras = ctx.db.game_aura();
    let mut expired: Vec<Aura> = auras
        .by_expiry()
        .filter(..=now)
        .filter(|a| is_due_for_expiry(a.eff_kind, a.expires_at, now))
        // The catch-up pass still owes a tick older than the indexed wake.
        .filter(|a| !owes_last_tick(a) && !ground_area::gave(ctx, a.id))
        .collect();
    expired.sort_unstable_by_key(|a| (a.expires_at, a.id));
    // Player::UpdateMirrorTimers runs before Unit::Update removes expired holders.
    // This is a direct self hit for current health, with no absorb or durability loss.
    for aura in expired.iter().filter(|a| successful_feign(a)) {
        let guid = aura.target_guid;
        if ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|unit| unit.is_player() && !unit.dead && !unit.godmode && unit.health > 0)
            && feign_timer(&auras_on(ctx, guid).collect::<Vec<_>>())
                .is_some_and(|timer| timer.id == aura.id)
        {
            crate::combat::kill_player_by_hit(ctx, guid, guid, 0);
        }
    }
    super::tables::expire_auras(ctx, expired);
}

/// Totem::Update runs before timed unsummon, even if the Aura pass has not fired yet.
pub(crate) fn finish_totem_pulses(ctx: &ReducerContext, guid: u64) {
    let now = crate::time::now(ctx);
    let due: Vec<_> = auras_on(ctx, guid)
        .filter(|a| a.caster_guid == guid && a.eff_kind == A_PERIODIC_SELF_TRIGGER)
        .filter(|a| owes_last_tick(a) && a.next_tick_micros <= now.to_micros_since_unix_epoch())
        .collect();
    if !due.is_empty() {
        tick_due(ctx, due).apply(ctx);
    }
}

/// Ticks each due Aura once, commits the deaths and advances each surviving Aura's cadence.
#[allow(clippy::too_many_lines)]
pub(super) fn tick_due(ctx: &ReducerContext, mut due: Vec<Aura>) -> TickBreaks {
    let auras = ctx.db.game_aura();
    let entities = ctx.db.game_world_entity();
    // vmangos ticks a unit's Auras in spell id order; this order also picks the killing blow.
    due.sort_unstable_by_key(|a| (a.spell_id, a.id));

    let mut pending: std::collections::HashMap<u64, u32> = std::collections::HashMap::new();
    let mut pending_power: std::collections::HashMap<u64, u32> = std::collections::HashMap::new();
    let mut pending_reserve_power: std::collections::HashMap<u64, u32> =
        std::collections::HashMap::new();
    let mut dot_damaged = TickedSpells::new();
    let mut dot_absorbed = TickedSpells::new();
    let mut periodic_hits = super::proc::PeriodicHits::new();
    let mut dying = std::collections::BTreeMap::new();
    let mut finishing_duels: std::collections::HashSet<u64> = std::collections::HashSet::new();
    let mut duel_losers: std::collections::HashSet<u64> = std::collections::HashSet::new();
    let mut duel_finishes: Vec<(u64, u64, u64)> = Vec::new();
    // Defer channel effects that may kill targets until folds and cadence updates finish.
    let mut channel_fires = Vec::new();
    let mut channel_end: Vec<u64> = Vec::new();
    let mut ray_charges = std::collections::HashMap::new();
    let mut doom_kills = Vec::new();
    let mut mark_explosions = Vec::new();
    let mut charm_ticks: Vec<u64> = Vec::new();
    let mut self_triggers: Vec<u64> = Vec::new();
    let mut targets_gone: Vec<(u64, u32)> = Vec::new();
    let now = crate::time::now(ctx);
    for a in &due {
        let _holder = super::cast::depth::ActiveHolder::enter(
            ctx.timestamp,
            a.target_guid,
            a.caster_guid,
            a.spell_id,
        );
        let Some(target) = crate::pass::unit(ctx, a.target_guid) else {
            continue;
        };
        if (target.dead && !scripted_aura::animal_link(a))
            || broken_earlier_in_pass(ctx, a, &dot_damaged, &dot_absorbed)
        {
            continue;
        }
        let spell = crate::combat::reads::spell(ctx, a.spell_id);
        if !super::source_behavior::channel_target_in_range(ctx, a, spell.as_deref()) {
            // vmangos finishes a channel at its end, so a pass after it deals no tick out of range
            // and breaks nothing: the caster may be casting its next spell.
            if a.expires_at < now {
                continue;
            }
            if channel_target_gone(ctx, a) {
                // vmangos `Spell::HasValidUnitPresentInTargetList`: a channel that puts all its
                // Auras on its caster, such as Arcane Missiles, needs only a living caster.
                if channel_aims_an_aura_away(ctx, a.spell_id) {
                    targets_gone.push((a.caster_guid, a.spell_id));
                }
            } else {
                break_channel(ctx, a.caster_guid);
                channel_end.push(a.id);
            }
            continue;
        }
        let log_spell = a.spell_id;
        let log_school = spell.as_ref().map_or(0, |s| s.school_mask);
        let improved;
        let (a, spell) = if a.eff_kind == A_PERIODIC_ENERGIZE && a.eff_p1 < 0 {
            if dying.contains_key(&a.target_guid)
                || dying.contains_key(&a.caster_guid)
                || i32::from(target.power_type()) != a.eff_p0
            {
                continue;
            }
            let Some(caster) = crate::pass::unit(ctx, a.caster_guid).filter(|c| !c.dead) else {
                continue;
            };
            let drained = super::leech::drain_power(
                ctx,
                a,
                &caster,
                &target,
                &mut pending_power,
                &mut pending_reserve_power,
            );
            dot_damaged.note(a.target_guid, a.spell_id);
            if a.spell_id == 21056 && pending_power[&a.target_guid] == 0 {
                mark_explosions.push((a.id, target.guid, target.level as u8));
            }
            let Some(damage) = super::leech::improved_drain(a, drained, auras_on(ctx, caster.guid))
            else {
                continue;
            };
            improved = damage;
            (
                &improved,
                crate::combat::reads::spell(ctx, improved.spell_id),
            )
        } else {
            (a, spell)
        };
        let burning = a.eff_kind == A_PERIODIC_ENERGIZE && a.eff_p1 >= PERIODIC_POWER_BURN;
        match a.eff_kind {
            A_PERIODIC_DAMAGE | A_PERIODIC_ENERGIZE
                if burning || a.eff_kind == A_PERIODIC_DAMAGE =>
            {
                // vmangos Aura::PeriodicTick: a gone caster ends the tick; a dead one ticks unless it leeches.
                let Some(caster) = crate::pass::unit(ctx, a.caster_guid) else {
                    continue;
                };
                let draining = !burning && super::leech::is_leech(a);
                if draining && (caster.dead || dying.contains_key(&a.caster_guid)) {
                    continue;
                }
                // An enemy-targeted periodic spell on its own caster came back by reflection.
                let effect = ctx.db.game_spell_effect().id().find(a.effect_id);
                let reflected = caster.guid == target.guid
                    && (a.spell_id == 13493
                        || effect.as_ref().is_some_and(|e| {
                            lyracore_shared::spell::taxonomy::harms_units(e.target)
                        }));
                if !reflected && !crate::combat::may_harm(ctx, &caster, &target) {
                    continue;
                }
                let duel_finish =
                    crate::combat::duel_finished_by(ctx, Some(&caster), &target, reflected);
                if duel_finish.is_some_and(|finish| finishing_duels.contains(&finish.duel_id)) {
                    continue;
                }
                if dying.contains_key(&a.target_guid) {
                    continue;
                }
                // vmangos Aura::PeriodicTick tests the unit's damage immunity on every tick.
                if spell.as_ref().is_some_and(|spell| {
                    crate::spell::school_refuses_spell(ctx, a.caster_guid, &target, spell, true)
                }) {
                    crate::native::combat::spell_or_damage_immune(
                        ctx,
                        a.caster_guid,
                        a.target_guid,
                        a.spell_id,
                    );
                    continue;
                }
                // DealDamageMods zeroes an evade tick, but PeriodicTick still raises both
                // harmful periodic flags without PROC_FLAG_TAKEN_ANY_DAMAGE.
                if crate::creatures::eventai::movement::evading(ctx, a.target_guid) {
                    periodic_hits.note(
                        a.caster_guid,
                        a.target_guid,
                        tick_hit(a.spell_id),
                        0,
                        target.health,
                        target.max_health,
                    );
                    continue;
                }
                let cur = pending
                    .get(&a.target_guid)
                    .copied()
                    .unwrap_or(target.health);
                let school = spell.as_ref().map_or(0, |s| s.school_mask);
                let enters_combat = crate::combat::spell_hit_enters_combat(
                    ctx,
                    a.caster_guid,
                    a.target_guid,
                    tick_hit(a.spell_id),
                );
                let mut hit = tick_hit(a.spell_id);
                let (after_resist, resisted, blocked) = if burning {
                    let Some((hdr, effect)) = spell.zip(effect) else {
                        continue;
                    };
                    if i32::from(target.power_type()) != a.eff_p0 {
                        continue;
                    }
                    let balance = pending_power.entry(target.guid).or_insert(target.power);
                    let drained = (*balance).min(a.amount.max(0) as u32);
                    *balance -= drained;
                    let base = bonuses::round_damage(
                        ctx,
                        target.guid,
                        drained as f32 * (a.eff_p1 - PERIODIC_POWER_BURN) as f32 / 100.0,
                    );
                    let (crit, original, roll) = super::cast::roll_spell_damage(
                        ctx,
                        &effect,
                        &hdr,
                        caster.guid,
                        target.guid,
                        base,
                        None,
                    );
                    let damage = roll.apply(original);
                    hit.original_spell_damage = original;
                    hit.crit = crit;
                    hit.blocked = damage.blocked != 0;
                    (damage.after_resist, damage.resisted, damage.blocked)
                } else {
                    let points = spell.zip(effect).map_or(a.amount, |(hdr, effect)| {
                        let damage = bonuses::spell_damage_taken(
                            ctx,
                            &hdr,
                            &effect,
                            a.caster_guid,
                            a.target_guid,
                            if a.eff_p1 == -1 {
                                percent_damage(
                                    target.max_health,
                                    crate::modifiers::stacked_amount(a.amount, a.stacks),
                                ) as f32
                            } else {
                                periodic_damage(a, &hdr, effect.base_points, |base| {
                                    bonuses::spell_damage_done_float(
                                        ctx,
                                        &hdr,
                                        &effect,
                                        a.caster_guid,
                                        a.target_guid,
                                        base,
                                        true,
                                    )
                                })
                            },
                            a.stacks,
                        );
                        bonuses::round_damage(ctx, a.target_guid, damage)
                    });
                    let points = if a.spell_id == 13493 {
                        let charge = super::death_ray::charge(ctx, a.target_guid, points);
                        ray_charges.insert(a.id, charge);
                        charge
                    } else {
                        points
                    };
                    hit.original_spell_damage = points.max(0) as u32;
                    let after_resist = resist_magic_damage(
                        ctx,
                        a.target_guid,
                        school,
                        (a.caster_guid, a.level as u32),
                        points,
                        a.spell_id,
                        true,
                    );
                    (
                        after_resist,
                        points.saturating_sub(after_resist).max(0) as u32,
                        0,
                    )
                };
                // vmangos CalculateDamageAbsorbAndResist drains shields after the resist.
                let incoming = after_resist.max(0) as u32;
                flush_pending_power(
                    ctx,
                    a.target_guid,
                    &mut pending_power,
                    &mut pending_reserve_power,
                );
                let target = crate::pass::unit(ctx, a.target_guid).unwrap_or(target);
                let left = crate::spell::absorb_incoming(
                    ctx,
                    caster.guid,
                    a.target_guid,
                    incoming,
                    crate::spell::damage_school_mask(school),
                    a.spell_id,
                    true,
                    |guid| {
                        // The share lands immediately. Earlier ticks on its recipient must
                        // reach the row first, or the batch would overwrite the transfer.
                        if dying.contains_key(&guid) {
                            return None;
                        }
                        flush_pending_power(
                            ctx,
                            guid,
                            &mut pending_power,
                            &mut pending_reserve_power,
                        );
                        let mut recipient = entities.guid().find(guid)?;
                        if let Some(health) = pending.remove(&guid) {
                            recipient.health = health;
                            return Some(recipient.update(ctx));
                        }
                        Some(recipient)
                    },
                );
                let absorbed = incoming - left;
                let amount = if target.godmode || target.redemption_killer.is_some() {
                    0
                } else {
                    left
                };
                if enters_combat {
                    crate::pvp::harmed(ctx, &caster, &target);
                    crate::combat::engage_hit_units(ctx, caster.guid, target.guid);
                }
                let tick_kind = if burning {
                    SpellCastEventKind::ProcLog
                } else if draining {
                    SpellCastEventKind::LeechLog
                } else {
                    SpellCastEventKind::PeriodicLog
                };
                crate::SpellCastEvent::insert(
                    ctx,
                    SpellCastEvent {
                        damage: amount,
                        school: crate::spell::school_index(log_school),
                        resisted,
                        blocked_amount: blocked,
                        is_crit: hit.crit,
                        absorbed,
                        ..SpellCastEvent::tick_log(
                            ctx,
                            a.caster_guid,
                            log_spell,
                            &target,
                            tick_kind,
                        )
                    },
                );
                if burning {
                    periodic_hits.note_burn(a, hit, amount, absorbed, cur, target.max_health);
                } else {
                    periodic_hits.note(
                        a.caster_guid,
                        a.target_guid,
                        hit,
                        amount,
                        cur,
                        target.max_health,
                    );
                }
                if amount > 0 {
                    dot_damaged.note(a.target_guid, a.spell_id);
                    twins::mirror(
                        ctx,
                        &target,
                        twins::Change::Damage(amount),
                        Some(&mut pending),
                    );
                    crate::encounter::dungeons::scholomance::damage(ctx, &target, amount);
                    crate::creatures::training_dummy::hit(ctx, &target, caster.guid);
                    crate::creatures::minion_casts::damage_taken(ctx, &target);
                    crate::creatures::maws::damage_taken(ctx, &target);
                    crate::creatures::ruins::damage_taken(ctx, &target);
                }
                let threshold = crate::combat::damage_threshold(ctx, &target).min(cur);
                let result =
                    crate::combat::damage_result(cur, amount, duel_finish, || threshold != 0);
                if amount > 0 {
                    crate::loot::tag::record_damage(ctx, &target, Some(&caster), amount, result);
                    crate::honor::damaged(ctx, Some(&caster), &target, amount);
                    if !target.is_player() && caster.is_player() {
                        crate::threat::add_hit_threat(
                            ctx,
                            a.target_guid,
                            a.caster_guid,
                            a.spell_id,
                            amount as f32,
                            false,
                        );
                    }
                } else if absorbed > 0 && !target.godmode {
                    dot_absorbed.note(a.target_guid, a.spell_id);
                }
                match result {
                    crate::combat::DamageResult::EndsDuel(finish) => {
                        pending.insert(a.target_guid, 1);
                        finishing_duels.insert(finish.duel_id);
                        duel_losers.insert(a.target_guid);
                        duel_finishes.push((finish.duel_id, finish.winner_guid, a.target_guid));
                    }
                    crate::combat::DamageResult::Floored => {
                        pending.insert(a.target_guid, threshold);
                        crate::combat::commit_death_prevention(ctx, a.target_guid, a.caster_guid);
                    }
                    crate::combat::DamageResult::Dies => {
                        let death = if target.is_player() {
                            PeriodicDeath::Character {
                                killer_guid: a.caster_guid,
                                spell_id: a.spell_id,
                            }
                        } else {
                            PeriodicDeath::Creature {
                                killer: crate::loot::tag::controlling_character(ctx, caster.guid),
                            }
                        };
                        if a.spell_id == 603 {
                            doom_kills.push((a.target_guid, caster.guid, caster.level as u8));
                        }
                        dying.insert(a.target_guid, death);
                        pending.remove(&a.target_guid);
                    }
                    crate::combat::DamageResult::Survives => {
                        pending.insert(
                            a.target_guid,
                            damaged_value(cur, amount as i32).max(threshold),
                        );
                    }
                }
                if draining {
                    let remaining = pending.get(&a.target_guid).copied().unwrap_or(0);
                    let healed = if duel_losers.contains(&a.caster_guid) {
                        0
                    } else {
                        super::leech::heal_caster(
                            ctx,
                            a,
                            &caster,
                            cur.saturating_sub(remaining),
                            &mut pending,
                        )
                    };
                    if caster.is_player() {
                        crate::SpellCastEvent::insert(
                            ctx,
                            SpellCastEvent {
                                healed,
                                ..SpellCastEvent::tick_log(
                                    ctx,
                                    a.caster_guid,
                                    a.spell_id,
                                    &caster,
                                    SpellCastEventKind::LeechHealLog,
                                )
                            },
                        );
                    }
                }
                let lost = pending
                    .get(&a.target_guid)
                    .map_or(0, |&health| cur.saturating_sub(health));
                if lost > 0
                    && a.caster_guid != a.target_guid
                    && target.is_player()
                    && crate::combat::is_rage_user(&target)
                {
                    let power = pending_power
                        .get(&a.target_guid)
                        .copied()
                        .unwrap_or(target.power);
                    let gained = crate::combat::damage::taken_rage(ctx, &target, lost);
                    pending_power.insert(
                        a.target_guid,
                        power.saturating_add(gained).min(target.max_power),
                    );
                }
            }
            A_PERIODIC_HEAL => {
                if dying.contains_key(&a.target_guid)
                    || duel_losers.contains(&a.target_guid)
                    || crate::pass::unit(ctx, a.caster_guid).is_none()
                {
                    continue;
                }
                let cur = pending
                    .get(&a.target_guid)
                    .copied()
                    .unwrap_or(target.health);
                let healing = crate::modifiers::stacked_amount(a.amount, a.stacks);
                // vmangos `Aura::PeriodicTick`: SPELL_AURA_OBS_MOD_HEALTH heals a percent of the
                // unit's maximum health.
                let healing = if a.eff_p1 == PERIODIC_PERCENT_OF_MAX {
                    target.max_health as f32 * healing.max(0) as f32 / 100.0
                } else {
                    healing as f32
                };
                let healing = spell
                    .zip(ctx.db.game_spell_effect().id().find(a.effect_id))
                    .map_or(healing as i32, |(hdr, effect)| {
                        bonuses::round_damage(
                            ctx,
                            a.target_guid,
                            bonuses::healing_taken(
                                ctx,
                                &hdr,
                                &effect,
                                a.target_guid,
                                healing,
                                a.stacks,
                            ),
                        )
                    });
                twins::mirror(
                    ctx,
                    &target,
                    twins::Change::Heal(healing.max(0) as u32),
                    Some(&mut pending),
                );
                let new_health = healed_value(cur, target.max_health, healing);
                pending.insert(a.target_guid, new_health);
                if cur < target.max_health {
                    crate::SpellCastEvent::insert_at(
                        ctx,
                        SpellCastEvent {
                            healed: healing.max(0) as u32,
                            ..SpellCastEvent::tick_log(
                                ctx,
                                a.caster_guid,
                                a.spell_id,
                                &target,
                                periodic_log_kind(a),
                            )
                        },
                        crate::native::spell::GoDelivery::Heal,
                    );
                }
                let was_full = cur == target.max_health;
                if a.spell_id == 20578 {
                    super::cannibalize::tick(ctx, std::rc::Rc::unwrap_or_clone(target), a.eff_p0);
                }
                let effective = new_health.saturating_sub(cur);
                let mut hit = tick_hit(a.spell_id);
                hit.original_spell_damage = healing.max(0) as u32;
                periodic_hits.note_heal(a, hit, effective, was_full);
                crate::threat::add_spell_heal_threat(
                    ctx,
                    a.caster_guid,
                    a.target_guid,
                    effective,
                    a.spell_id,
                    crate::threat::HealDelivery::Periodic,
                );
            }
            A_PERIODIC_ENERGIZE if a.eff_p1 == super::control::AURA_MOD_POWER_REGEN => {
                // ModifyPower affects only the active bar and emits no periodic spell log.
                if i32::from(target.power_type()) == a.eff_p0 && !dying.contains_key(&a.target_guid)
                {
                    let power = pending_power.entry(a.target_guid).or_insert(target.power);
                    *power = energized_value(*power, target.max_power, a.amount);
                }
            }
            A_PERIODIC_ENERGIZE => {
                use lyracore_shared::{
                    packing::power_type::HAPPINESS, spell::taxonomy::P_POWER_TYPE,
                };
                let (power_type, amount) =
                    if (a.eff_p0_kind, a.eff_p0) == (P_POWER_TYPE, i32::from(HAPPINESS)) {
                        if dying.contains_key(&a.target_guid) || !tick_happiness(ctx, a, &target) {
                            continue;
                        }
                        (HAPPINESS, a.amount)
                    } else {
                        let Some(pool) = target.energized_pool(a.eff_p0_kind, a.eff_p0) else {
                            continue;
                        };
                        let batch = if pool.power_type == target.power_type() {
                            &mut pending_power
                        } else {
                            &mut pending_reserve_power
                        };
                        // vmangos `Aura::PeriodicTick`: SPELL_AURA_OBS_MOD_MANA restores a percent of the
                        // unit's maximum mana.
                        let amount = if a.eff_p1 == PERIODIC_PERCENT_OF_MAX {
                            bonuses::round_damage(
                                ctx,
                                a.target_guid,
                                pool.max as f32 * a.amount.max(0) as f32 / 100.0,
                            )
                        } else {
                            a.amount
                        };
                        let cur = batch.get(&a.target_guid).copied().unwrap_or(pool.current);
                        let next = energized_value(cur, pool.max, amount);
                        batch.insert(a.target_guid, next);
                        crate::threat::add_periodic_power_threat(
                            ctx,
                            a.caster_guid,
                            a.target_guid,
                            a.spell_id,
                            pool.power_type,
                            next.saturating_sub(cur),
                        );
                        (pool.power_type, amount)
                    };
                crate::SpellCastEvent::insert(
                    ctx,
                    SpellCastEvent {
                        energized: amount.max(0) as u32,
                        power_type,
                        ..SpellCastEvent::tick_log(
                            ctx,
                            a.caster_guid,
                            a.spell_id,
                            &target,
                            periodic_log_kind(a),
                        )
                    },
                );
                if a.enters_combat {
                    crate::combat::enter_combat(ctx, a.caster_guid);
                }
            }
            A_PERIODIC_TRIGGER
                if spell
                    .as_ref()
                    .is_some_and(|s| s.cast_flags & CAST_FLAG_CHANNELED == 0) =>
            {
                self_triggers.push(a.id);
            }
            A_PERIODIC_TRIGGER => {
                let target_alive = crate::pass::unit(ctx, a.channel_target)
                    .map(|t| !t.dead)
                    .unwrap_or(false);
                if !target_alive {
                    targets_gone.push((a.caster_guid, a.spell_id));
                } else if is_action_blocked(ctx, a.caster_guid) {
                    channel_end.push(a.id);
                } else {
                    channel_fires.push(a.id);
                }
            }
            A_PERIODIC_SELF_TRIGGER => self_triggers.push(a.id),
            A_FLAG if scripted_aura::periodic(a) => self_triggers.push(a.id),
            // A charm Aura ticks for its heartbeat resist and the charmed Character's action.
            A_CONTROL => charm_ticks.push(a.id),
            _ => {}
        }
    }
    flush_pool(ctx, &pending, |e, v| e.health = v);
    flush_pool(ctx, &pending_power, |e, v| e.power = v);
    flush_pool(ctx, &pending_reserve_power, |e, v| e.reserve_power = v);
    for (duel_id, winner_guid, loser_guid) in duel_finishes {
        crate::duel::end_duel_fight(
            ctx,
            duel_id,
            crate::duel::completion_kind::WON,
            winner_guid,
            loser_guid,
        );
    }
    for (&guid, &death) in &dying {
        let killed = match death {
            PeriodicDeath::Character {
                killer_guid,
                spell_id,
            } => crate::combat::kill_player_by_hit(ctx, guid, killer_guid, spell_id),
            PeriodicDeath::Creature { killer } => crate::combat::kill_creature(ctx, guid, killer),
        };
        // A successful pet death can remove the unit row altogether.
        if !killed {
            doom_kills.retain(|&(victim, _, _)| victim != guid);
        }
    }
    // After the pooled writes, since a charmed Character's action moves and writes its body.
    for aura in charm_ticks.into_iter().filter_map(|id| auras.id().find(id)) {
        let target = crate::pass::unit(ctx, aura.target_guid).filter(|t| !t.dead);
        if target.is_some_and(|target| super::charm::tick(ctx, &aura, &target)) {
            channel_end.push(aura.id);
        }
    }
    // Death handling may delete or change due auras; advance only surviving rows.
    let now_micros = now.to_micros_since_unix_epoch();
    for a in due {
        let Some(mut a2) = crate::pass::current_aura(ctx, &a) else {
            continue;
        };
        // Keep the last child on the aura so a late scheduler pass advances by one
        // actual tick, even when it drops several periods of backlog.
        if a2.spell_id == 24834 && a2.eff_kind == A_PERIODIC_SELF_TRIGGER {
            a2.eff_p1 = next_whirl_child(a2.eff_p1);
        } else if a2.spell_id == 13493 {
            if let Some(charge) = ray_charges.get(&a.id) {
                a2.amount_remaining = a2.amount_remaining.saturating_add(*charge);
            }
        } else if a2.eff_kind == A_PERIODIC_DAMAGE && a2.amount_remaining > 0 {
            a2.amount_remaining -= 1;
        }
        a2.next_tick_micros = next_tick_after(a2.next_tick_micros, a2.period_ms, now_micros);
        a2.update(ctx);
    }
    periodic_hits.fire(ctx, |guid| dying.contains_key(&guid));

    let ended = channel_end
        .into_iter()
        .filter_map(|id| auras.id().find(id))
        .collect();
    shed_auras(ctx, ended);
    for (caster_guid, spell_id) in targets_gone {
        super::control::close_channel(ctx, caster_guid, spell_id);
    }
    // The marked unit casts the blast on itself. Its damage must see the committed pools.
    for (id, victim, level) in mark_explosions {
        if crate::pass::unit(ctx, victim).is_some_and(|unit| !unit.dead) {
            if let Err(err) = cast_triggered(ctx, victim, 21058, level, victim) {
                log::info!("Mark of Kazzak explosion failed for {victim}: {err}");
            }
        }
        if let Some(mark) = auras.id().find(id) {
            super::tables::expire_auras(ctx, vec![mark]);
        }
    }
    // Cast after cadence advances so the summon cannot re-enter the lethal tick.
    for (victim, caster, level) in doom_kills {
        if super::rolls::integer_roll(ctx, victim, 9) == 0 {
            if let Err(err) = cast_triggered(ctx, caster, 18662, level, caster) {
                log::info!("Curse of Doom summon failed for {caster}: {err}");
            }
        }
    }
    for id in channel_fires {
        // A death or damage cancellation earlier in this pass may have removed this holder.
        let Some(aura) = auras.id().find(id) else {
            continue;
        };
        let (source_spell, caster_guid, trigger_spell, level, channel_target) = (
            aura.spell_id,
            aura.caster_guid,
            aura.eff_p1 as u32,
            aura.level,
            aura.channel_target,
        );
        if trigger_spell == 0 || !crate::pass::unit(ctx, caster_guid).is_some_and(|c| !c.dead) {
            continue;
        }
        let _holder = super::cast::depth::ActiveHolder::enter(
            ctx.timestamp,
            aura.target_guid,
            caster_guid,
            source_spell,
        );
        let result = cast_periodic_trigger(
            ctx,
            source_spell,
            &CastRequest::new(caster_guid, trigger_spell, level, channel_target),
        );
        if let Err(e) = result {
            log::info!(
                "channel tick: caster {caster_guid}'s trigger {trigger_spell} at {channel_target} did not resolve: {e}"
            );
            // vmangos `Spell::CheckCast` sends a triggered tame's failure as well.
            if let Some(refusal) = e.pet_refusal {
                crate::native::pet::pet_refused(ctx, caster_guid, refusal);
            }
        }
    }
    for aura in self_triggers
        .into_iter()
        .filter_map(|id| auras.id().find(id))
    {
        let _holder = super::cast::depth::ActiveHolder::enter(
            ctx.timestamp,
            aura.target_guid,
            aura.caster_guid,
            aura.spell_id,
        );
        if aura.eff_kind == A_FLAG {
            scripted_aura::tick(ctx, &aura);
        } else {
            crate::encounter::blackrock_depths::exploding_heart::tick(ctx, aura, |aura| {
                fire_self_trigger(ctx, aura)
            });
        }
    }

    TickBreaks {
        damaged: dot_damaged,
        absorbed: dot_absorbed,
    }
}

// Aura::TriggerSpell indexes Shadow Bolt Whirl by GetAuraTicks() % 8. The
// counter includes this tick, so the first pulse uses slot one.
fn next_whirl_child(previous: i32) -> i32 {
    match previous {
        24820..=24822 | 24835..=24837 => previous + 1,
        24823 => 24835,
        24838 => 24820,
        _ => 24821,
    }
}

// SPELL_ATTR_WEARER_CASTS_PROC_TRIGGER transfers credit to the holder.
fn periodic_credit(attributes: u32, caster: u64) -> Option<u64> {
    (attributes & 0x800 == 0).then_some(caster)
}

fn mortal_strike_in_range(distance_sq: f32, range: u32, radii: f32) -> bool {
    let reach = range as f32 + radii;
    distance_sq < reach * reach
}

fn bronze_stuns(roll: impl FnOnce(u32) -> u32) -> bool {
    roll(3) == 0
}

// Aura::TriggerSpell checks rocket boots once per tick and chooses a fresh
// Forsaken skill each time. The fifteen child IDs skip 7052.
fn periodic_child_spell(source: u32, child: u32, roll: impl FnOnce(u32) -> u32) -> Option<u32> {
    match source {
        7054 => Some(match roll(14) {
            14 => 7053,
            n => 7038 + n,
        }),
        8892 | 13141 => (roll(99) == 0).then_some(child),
        _ => Some(child),
    }
}

const FROST_TRAP_AURA: u32 = 13810;

/// vmangos `Aura::TriggerSpell` for a non-channel or persistent area Aura: the unit holding the Aura casts the
/// trigger spell at itself, unless banished, or in combat for a spell only cast in peace.
fn fire_self_trigger(ctx: &ReducerContext, aura: &Aura) {
    let trigger_spell = aura.eff_p1 as u32;
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(aura.target_guid)
        .filter(|unit| !unit.dead)
    else {
        return;
    };
    if super::school_immunity::isolated(ctx, unit.guid) {
        return;
    }
    if super::shaman::missing_trigger(ctx, aura.spell_id, trigger_spell, unit.guid) {
        return;
    }
    crate::encounter::dungeons::naxxramas::thaddius::periodic(ctx, &unit, aura.spell_id);
    if aura.spell_id == 1010 && !super::warlock::reapply_idiocy(ctx, aura.caster_guid, unit.guid) {
        return;
    }
    if aura.spell_id == 23170
        && !bronze_stuns(|max| super::rolls::integer_roll(ctx, unit.guid, max))
    {
        return;
    }
    if aura.spell_id == 28522 {
        if has_aura(ctx, unit.guid, 31800) {
            return;
        }
        if let Err(err) = cast_triggered(ctx, unit.guid, 31800, unit.level as u8, unit.guid) {
            log::info!("Icebolt immunity failed for {}: {err}", unit.guid);
        }
    }
    if aura.spell_id == FROST_TRAP_AURA {
        super::proc::run_trap_activation_proc_pass(ctx, aura.caster_guid, unit.guid, aura.spell_id);
    }
    let in_combat = unit.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0;
    let peaceful_only = |spell_id: u32| {
        ctx.db
            .game_spell()
            .spell_id()
            .find(spell_id)
            .is_some_and(|spell| spell.non_combat())
    };
    if trigger_spell == 0 {
        super::periodic_child::missing_child(ctx, aura, unit);
        return;
    }
    let Some(trigger_spell) = periodic_child_spell(aura.spell_id, trigger_spell, |max| {
        super::rolls::integer_roll(ctx, unit.guid, max)
    }) else {
        return;
    };
    if in_combat && peaceful_only(trigger_spell) {
        return;
    }
    let level = unit.level.min(u32::from(u8::MAX)) as u8;
    if super::shaman::mana_tide(ctx, aura, &unit, level) {
        return;
    }
    let holder = unit.guid;
    let request = if aura.spell_id == 9347 {
        use crate::game_melee_attack;
        let Some(victim) = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(holder)
            .and_then(|a| ctx.db.game_world_entity().guid().find(a.target_guid))
            .filter(|v| !v.dead && v.map_id == unit.map_id)
        else {
            return;
        };
        let Some(child) = ctx.db.game_spell().spell_id().find(trigger_spell) else {
            return;
        };
        use crate::combat::reach::bounding_radius;
        let radii = bounding_radius(ctx, &unit) + bounding_radius(ctx, &victim);
        if !mortal_strike_in_range(
            crate::world::distance_sq(ctx, &unit, &victim),
            child.range_yd,
            radii,
        ) {
            return;
        }
        // Aura::TriggerSpell selects the victim before setting triggerCaster.
        // Mortal Strike has SPELL_ATTR_WEARER_CASTS_PROC_TRIGGER, so the holder
        // still gets credit even though the victim casts the child on itself.
        CastRequest {
            original_caster: Some(holder),
            ..CastRequest::new(victim.guid, trigger_spell, victim.level as u8, victim.guid)
        }
    } else {
        let mut request = CastRequest::new(holder, trigger_spell, level, holder);
        if aura.caster_guid != holder && aura.caster_guid != 0 {
            let attributes = ctx
                .db
                .game_spell()
                .spell_id()
                .find(aura.spell_id)
                .map_or(0, |s| s.attributes);
            request.original_caster = periodic_credit(attributes, aura.caster_guid);
        }
        request
    };
    if matches!(aura.spell_id, 25026 | 25027)
        && !super::periodic_child::pay_ten_mana(ctx, aura, unit)
    {
        return;
    }
    if let Err(e) = cast_periodic_trigger(ctx, aura.spell_id, &request) {
        log::info!(
            "periodic trigger: unit {holder}'s trigger {trigger_spell} did not resolve: {e}"
        );
    }
}

#[derive(Clone, Copy)]
enum PeriodicDeath {
    Character { killer_guid: u64, spell_id: u32 },
    Creature { killer: Option<u64> },
}

type PendingPower = std::collections::HashMap<u64, u32>;

// A Mana Shield spends mana in the row, so the unit's batched power must reach it first.
fn flush_pending_power(
    ctx: &ReducerContext,
    guid: u64,
    pending_power: &mut PendingPower,
    pending_reserve_power: &mut PendingPower,
) {
    let (shown, reserve) = (
        pending_power.remove(&guid),
        pending_reserve_power.remove(&guid),
    );
    if shown.is_none() && reserve.is_none() {
        return;
    }
    if let Some(mut target) = ctx.db.game_world_entity().guid().find(guid) {
        target.power = shown.unwrap_or(target.power);
        target.reserve_power = reserve.unwrap_or(target.reserve_power);
        target.update(ctx);
    }
}

// Re-read each entity so flushing power preserves the earlier health flush.
fn flush_pool(
    ctx: &ReducerContext,
    pool: &std::collections::HashMap<u64, u32>,
    set: impl Fn(&mut WorldEntity, u32),
) {
    let mut changes: Vec<_> = pool.iter().collect();
    changes.sort_unstable_by_key(|&(&guid, _)| guid);
    for (&guid, &value) in changes {
        if let Some(mut target) = ctx.db.game_world_entity().guid().find(guid) {
            set(&mut target, value);
            target.update(ctx);
        }
    }
}

#[reducer]
pub fn tick_ground_areas(ctx: &ReducerContext, _schedule: GroundAreaSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let spreading = crate::vmap::with_query_cache(|| {
        crate::nav::with_cell_cache(|| {
            crate::native::aura::relay_scope(ctx, || {
                ground_area::run_pass(ctx);
                area_aura::spread(ctx)
            })
        })
    });
    if !spreading && !ground_area::any_placed(ctx) {
        let schedules = ctx.db.game_ground_area_schedule();
        let ids: Vec<u64> = schedules.iter().map(|s| s.scheduled_id).collect();
        for id in ids {
            schedules.scheduled_id().delete(id);
        }
    }
}

pub(crate) fn arm_ground_area_tick(ctx: &ReducerContext) {
    if ctx.db.game_ground_area_schedule().count() > 0 {
        return;
    }
    ctx.db
        .game_ground_area_schedule()
        .insert(GroundAreaSchedule {
            scheduled_id: 0,
            scheduled_at: crate::time::schedule_interval(
                ctx,
                TimeDuration::from_micros(ground_area::PASS_MICROS),
            ),
        });
}

#[cfg(feature = "conformance_test_fixture")]
#[reducer]
pub fn debug_stage_virtual_spell_impact(
    ctx: &ReducerContext,
    caster_guid: u64,
    target_guid: u64,
    damage: i32,
    delay_micros: i64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if !crate::time::is_virtual(ctx) || delay_micros <= 0 {
        return Err("spell impact requires a running virtual clock and positive delay".into());
    }
    use crate::game_pending_spell_impact;

    let due = crate::time::now(ctx)
        .checked_add(TimeDuration::from_micros(delay_micros))
        .ok_or("spell impact due time overflows")?;
    ctx.db
        .game_pending_spell_impact()
        .insert(PendingSpellImpact {
            scheduled_id: 0,
            scheduled_at: crate::time::schedule_time(ctx, due),
            caster_guid,
            target_guid,
            spell_id: 6136,
            school_index: 0,
            is_crit: false,
            resisted: 0,
            after_resist: damage,
            triggered: false,
            blocked: 0,
            carries_damage: true,
            effect_mask: 0,
            level: 0,
            cast_target_guid: target_guid,
            effect_0_points: 0,
            effect_1_points: 0,
            effect_2_points: 0,
            aura_triggered: false,
            can_trigger: true,
            raising_spell: 0,
            heal_crit: None,
            raised_by_proc: false,
            secondary_target: false,
            suppress_follow_up: false,
            launch_damage: 0,
            block_value: 0,
            resist_quarters: 0,
            resist_dither: 0,
            launch_miss: 0,
            targeted_mask: 0,
            weapon_procs: false,
            threat_targets: None,
        });
    Ok(())
}

#[cfg(test)]
mod expiry_tests {
    use super::*;

    #[test]
    fn simultaneous_ticks_break_auras_in_target_order() {
        let mut damaged = TickedSpells::new();
        let mut absorbed = TickedSpells::new();
        for guid in [9, 7, 3, 5] {
            damaged.note(guid, 1);
        }
        for guid in [8, 6, 4, 3, 2] {
            absorbed.note(guid, 2);
        }
        let absorbed_only = damaged.merge_absorbed(absorbed);
        assert_eq!(
            absorbed_only.into_targets().collect::<Vec<_>>(),
            [(2, 2), (4, 2), (6, 2), (8, 2)]
        );
        assert_eq!(
            damaged.into_targets().collect::<Vec<_>>(),
            [(3, 0), (5, 1), (7, 1), (9, 1)]
        );
    }

    #[test]
    fn is_due_for_expiry_never_reaps_stealth() {
        let expires_at = Timestamp::from_micros_since_unix_epoch(1_000_000);
        let long_past = Timestamp::from_micros_since_unix_epoch(50_000_000);
        assert!(!is_due_for_expiry(A_STEALTH, expires_at, expires_at));
        assert!(!is_due_for_expiry(A_STEALTH, expires_at, long_past));
        assert!(is_due_for_expiry(A_MOD_STAT, expires_at, long_past));
    }

    fn periodic(eff_kind: u8, next_tick_micros: i64) -> Aura {
        Aura {
            id: 1,
            target_guid: 7,
            caster_guid: 3,
            spell_id: 1515,
            slot: 0,
            level: 10,
            flags: 0,
            applied_at: Timestamp::from_micros_since_unix_epoch(0),
            expires_at: Timestamp::from_micros_since_unix_epoch(20_000_000),
            effect_id: 1515 << 2,
            eff_kind,
            amount: 0,
            eff_p0: 0,
            eff_p0_kind: 0,
            eff_p1: 13481,
            period_ms: 20_000,
            amount_remaining: 0,
            stacks: 1,
            next_tick_micros,
            channel_target: 7,
            enters_combat: false,
            proc_flags: 0,
            proc_chance: 0,
            proc_ppm: 0.0,
            proc_ex: 0,
            proc_school_mask: 0,
            proc_family_name: 0,
            proc_family_flags: 0,
            proc_charges: 0,
            proc_icd_ms: 0,
            proc_ready_micros: 0,
            modifier_mask_high: 0,
        }
    }

    #[test]
    fn login_preserves_duration_and_restarts_the_periodic_timer() {
        use super::super::tables::PausedAura;
        let at = Timestamp::from_micros_since_unix_epoch;
        let mut aura = periodic(A_PERIODIC_HEAL, 12_000_000);
        aura.period_ms = 5000;
        let saved = PausedAura::pause(&mut aura, at(9_000_000)).unwrap();
        assert!(!owes_last_tick(&aura));
        assert!(!is_due_for_expiry(
            aura.eff_kind,
            aura.expires_at,
            at(49_000_000)
        ));
        assert!(saved.resume(&mut aura, at(49_000_000), 0));
        assert_eq!(aura.next_tick_micros, 54_000_000);
        assert_eq!(aura.expires_at, at(60_000_000));
        assert_eq!(aura.applied_at, at(40_000_000));
    }

    #[test]
    fn real_time_auras_age_by_whole_clock_seconds_and_skip_expired_ticks() {
        use super::super::tables::PausedAura;
        let at = Timestamp::from_micros_since_unix_epoch;
        let mut aura = periodic(A_PERIODIC_DAMAGE, 12_000_000);
        aura.period_ms = 3000;
        let saved = PausedAura::pause(&mut aura, at(9_900_000)).unwrap();
        assert_eq!(aura.next_tick_micros, 0);
        let mut expired = aura.clone();
        assert!(saved.resume(&mut aura, at(10_100_000), 4));
        assert_eq!(aura.expires_at, at(19_200_000));
        assert_eq!(aura.next_tick_micros, 13_100_000);
        assert!(!saved.resume(&mut expired, at(20_000_000), 4));
    }

    #[test]
    fn publish_repair_defers_a_new_periodic_timer_until_login() {
        use super::super::tables::PausedAura;
        let at = Timestamp::from_micros_since_unix_epoch;
        let mut aura = periodic(A_PERIODIC_HEAL, 0);
        aura.period_ms = 0;
        let mut saved = PausedAura::pause(&mut aura, at(9_000_000)).unwrap();
        super::super::repair::repair_tick(&mut aura, Some(&mut saved), 3000, at(20_000_000));
        assert_eq!(aura.next_tick_micros, 0);
        assert!(saved.resume(&mut aura, at(49_000_000), 0));
        assert_eq!(aura.next_tick_micros, 52_000_000);
    }

    #[test]
    fn a_permanent_periodic_aura_stops_waking_while_logged_out() {
        use super::super::tables::PausedAura;
        let at = Timestamp::from_micros_since_unix_epoch;
        let mut aura = periodic(A_PERIODIC_HEAL, 12_000_000);
        aura.expires_at = at(i64::MAX);
        let saved = PausedAura::pause(&mut aura, at(9_000_000)).unwrap();
        assert_eq!(aura.next_tick_micros, 0);
        assert!(PausedAura::pause(&mut aura, at(10_000_000)).is_none());
        assert!(saved.resume(&mut aura, at(49_000_000), 4));
        assert_eq!(aura.expires_at, at(i64::MAX));
        assert_eq!(aura.next_tick_micros, 69_000_000);
    }

    #[test]
    fn feign_death_only_kills_at_the_longest_successful_timers_expiry() {
        let mut longest = periodic(A_FLAG, 0);
        longest.eff_p1 = 66;
        let mut short = longest.clone();
        short.id = 2;
        short.expires_at = Timestamp::from_micros_since_unix_epoch(10_000_000);
        let mut resisted = longest.clone();
        resisted.eff_p1 |= 0x100;
        resisted.id = 3;
        resisted.expires_at = Timestamp::from_micros_since_unix_epoch(30_000_000);
        let rows = [short, longest, resisted];
        let timer = feign_timer(&rows).unwrap();
        assert!(timer.expires_at > rows[0].expires_at);
        assert_eq!(timer.id, rows[1].id);
        assert!(feign_timer(&rows[2..]).is_none());
        assert!(feign_timer(&[]).is_none());
    }

    #[test]
    fn a_late_area_aura_copy_takes_the_modified_radius_and_the_sources_tick() {
        assert_eq!(area_aura::modified_radius(7.5, (2, 20)), 11.4);
        assert_eq!(area_aura::modified_radius(0.0, (2, 20)), 2.0);
        let source = periodic(A_PERIODIC_HEAL, 12_000_000);
        let mut copy = periodic(A_PERIODIC_HEAL, 12_800_000);
        assert!(area_aura::synchronize(&source, &mut copy));
        assert_eq!(copy.next_tick_micros, 12_000_000);
        assert!(!area_aura::synchronize(&source, &mut copy));
        let mut range_check = periodic(A_CONTROL, 12_800_000);
        assert!(!area_aura::synchronize(&source, &mut range_check));
    }

    #[test]
    fn improved_drain_uses_the_highest_rank_and_truncates_the_drained_fraction() {
        let drain = periodic(A_PERIODIC_ENERGIZE, 1);
        let rank = |spell_id| Aura {
            spell_id,
            effect_id: u64::from(spell_id) << 2,
            ..drain.clone()
        };
        let damage = |ranks: Vec<Aura>| {
            super::super::leech::improved_drain(&drain, 19, ranks.into_iter()).unwrap()
        };
        assert_eq!(damage(vec![rank(17864)]).amount, 2);
        let tick = damage(vec![rank(18393), rank(17864)]);
        assert_eq!((tick.spell_id, tick.amount), (18393, 5));
        assert_eq!(tick.target_guid, drain.target_guid);
        assert!(!super::super::leech::is_leech(&tick));
    }

    #[test]
    fn consecration_recalculates_each_tick_independently_of_entry_damage() {
        for id in [26573, 20116, 20922, 20923, 20924] {
            let mut spell = crate::Spell::blank(id, "Consecration");
            spell.family_name = 10;
            spell.family_flags = 32;
            let mut aura = periodic(A_PERIODIC_DAMAGE, 1);
            for entry in [12, 18] {
                aura.amount = entry;
                for bonus in [2., 8., 0.] {
                    assert_eq!(
                        periodic_damage(&aura, &spell, 10, |base| base + bonus),
                        10. + bonus
                    );
                }
            }
            spell.family_flags = 0;
            assert_eq!(periodic_damage(&aura, &spell, 10, |_| unreachable!()), 18.);
        }
    }

    #[test]
    fn agony_and_starshards_adjust_only_the_base_damage_in_three_phases() {
        for (family_name, family_flags, width, base, step) in
            [(5, 0x400, 4, 7, 3.5), (6, 0x20_0000, 2, 27, 9.0)]
        {
            let spell = crate::Spell {
                family_name,
                family_flags,
                ..crate::Spell::blank(1, "Periodic damage")
            };
            let mut aura = periodic(A_PERIODIC_DAMAGE, 1);
            aura.amount = 40;
            aura.amount_remaining = progressive_ticks(&spell);
            for expected in [40.0 - step, 40.0, 40.0 + step] {
                for _ in 0..width {
                    assert_eq!(
                        periodic_damage(&aura, &spell, base, |_| unreachable!()),
                        expected
                    );
                    aura.amount_remaining -= 1;
                }
            }
            assert_eq!(aura.amount_remaining, 0);
        }
        assert_eq!(progressive_ticks(&crate::Spell::blank(1, "Other")), 0);
    }

    #[test]
    fn whirl_wraps_after_eight_pulses_and_bronze_rolls_on_each_tick() {
        let mut last = 0;
        for expected in [
            24821, 24822, 24823, 24835, 24836, 24837, 24838, 24820, 24821,
        ] {
            last = next_whirl_child(last);
            assert_eq!(last, expected);
        }
        for roll in 0..=3 {
            assert_eq!(
                bronze_stuns(|max| {
                    assert_eq!(max, 3);
                    roll
                }),
                roll == 0
            );
        }
    }

    #[test]
    fn a_periodic_aura_owes_each_tick_due_no_later_than_its_end() {
        let kinds = [
            A_PERIODIC_DAMAGE,
            A_PERIODIC_HEAL,
            A_PERIODIC_ENERGIZE,
            A_PERIODIC_TRIGGER,
            A_PERIODIC_SELF_TRIGGER,
        ];
        for kind in kinds {
            assert!(owes_last_tick(&periodic(kind, 20_000_000)));
            assert!(!owes_last_tick(&periodic(kind, 20_000_001)));
        }
        let never_placed = periodic(A_PERIODIC_DAMAGE, 0);
        assert!(!owes_last_tick(&never_placed));
        let held_asleep = periodic(A_PERIODIC_SELF_TRIGGER, -10_000_000);
        assert!(!owes_last_tick(&held_asleep) && !needs_tick_wake(&held_asleep));
    }

    #[test]
    fn a_charm_landing_between_aura_scans_wakes_for_each_live_heartbeat() {
        let at = Timestamp::from_micros_since_unix_epoch;
        let mut aura = Aura {
            applied_at: at(5_600_000),
            eff_p0: lyracore_shared::spell::taxonomy::M_CHARM,
            period_ms: 5_000,
            ..periodic(A_CONTROL, 10_600_000)
        };
        assert!(needs_tick_wake(&aura));
        assert!(!owes_last_tick(&aura));
        aura.next_tick_micros = next_tick_after(aura.next_tick_micros, aura.period_ms, 10_600_000);
        assert_eq!(aura.next_tick_micros, 15_600_000);
        assert!(needs_tick_wake(&aura));
        assert!(!ticks_at(&aura, at(20_000_001)));
        aura.next_tick_micros = next_tick_after(aura.next_tick_micros, aura.period_ms, 15_600_000);
        assert!(!needs_tick_wake(&aura));
        aura.next_tick_micros = 0;
        assert!(!needs_tick_wake(&aura));
    }

    #[test]
    fn a_charm_or_a_channels_range_check_owes_no_tick_past_its_end() {
        let end = Timestamp::from_micros_since_unix_epoch(20_000_000);
        let past_end = Timestamp::from_micros_since_unix_epoch(20_500_000);
        let range_check = Aura {
            period_ms: 100,
            ..periodic(A_MOD_SPEED, 19_900_000)
        };
        for aura in [periodic(A_CONTROL, 20_000_000), range_check] {
            assert!(!owes_last_tick(&aura));
            assert!(ticks_at(&aura, end));
            assert!(!ticks_at(&aura, past_end));
        }
        assert!(ticks_at(&periodic(A_PERIODIC_DAMAGE, 20_000_000), past_end));
    }

    #[test]
    fn scripted_dummy_timers_owe_their_final_tick_only_on_the_scripted_effect() {
        let mut aura = periodic(A_FLAG, 20_000_000);
        aura.spell_id = 6946;
        aura.period_ms = 5000;
        aura.effect_id = lyracore_package_delta::packed_spell_effect_id(6946, 0);
        assert!(owes_last_tick(&aura));
        aura.effect_id = lyracore_package_delta::packed_spell_effect_id(6946, 1);
        assert!(!owes_last_tick(&aura));
        aura.spell_id = 6758;
        aura.effect_id = lyracore_package_delta::packed_spell_effect_id(6758, 0);
        assert!(!owes_last_tick(&aura));
    }

    #[test]
    fn a_charm_a_range_check_or_an_unplaced_tick_is_left_to_the_aura_pass() {
        assert!(is_periodic_effect(&periodic(
            A_PERIODIC_TRIGGER,
            20_000_000
        )));
        let range_check = Aura {
            period_ms: 100,
            ..periodic(A_MOD_SPEED, 19_900_000)
        };
        let unplaced = periodic(A_PERIODIC_HEAL, 0);
        for aura in [periodic(A_CONTROL, 20_000_000), range_check, unplaced] {
            assert!(!is_periodic_effect(&aura));
        }
    }

    #[test]
    fn a_tick_more_than_a_period_late_drops_the_backlog() {
        // Corruption's 3 s period: a tick dealt on time or up to a period late keeps the cadence.
        assert_eq!(next_tick_after(3_000_000, 3000, 3_000_000), 6_000_000);
        assert_eq!(next_tick_after(3_000_000, 3000, 6_000_000), 6_000_000);
        // After a stall the next tick waits for the next map update, not the missed ones.
        assert_eq!(next_tick_after(3_000_000, 3000, 30_000_000), 30_000_001);
    }

    #[test]
    fn rocket_boot_malfunctions_take_one_of_a_hundred_rolls_per_tick() {
        for (source, child) in [(8892, 8897), (13141, 13158)] {
            for n in 0..100 {
                assert_eq!(
                    periodic_child_spell(source, child, |max| {
                        assert_eq!(max, 99);
                        n
                    }),
                    (n == 0).then_some(child)
                );
            }
        }
        assert_eq!(
            periodic_child_spell(29402, 29421, |_| panic!("ordinary ticks need no roll")),
            Some(29421)
        );
    }

    #[test]
    fn forsaken_skills_draws_fifteen_children_skipping_7052() {
        let choices = (0..15).filter_map(|n| {
            periodic_child_spell(7054, 7038, |max| {
                assert_eq!(max, 14);
                n
            })
        });
        assert!(choices.eq((7038..=7051).chain([7053])));
    }

    #[test]
    fn ground_area_children_keep_source_credit_unless_the_wearer_owns_the_trigger() {
        assert_eq!(periodic_credit(0, 42), Some(42));
        assert_eq!(periodic_credit(0x800, 42), None);
    }
    #[test]
    fn mortal_strike_uses_child_range_plus_both_radii_with_an_open_boundary() {
        assert!(mortal_strike_in_range(35., 5, 1.));
        assert!(!mortal_strike_in_range(36., 5, 1.));
        assert!(!mortal_strike_in_range(35., 5, 0.));
    }
}

#[cfg(test)]
mod resurrection_tests {
    #[test]
    fn resurrection_waits_for_admission_and_teleport_acknowledgement() {
        assert!(super::awaiting_ack(true, true, false));
        assert!(super::awaiting_ack(true, false, true));
        assert!(!super::awaiting_ack(true, false, false));
        assert!(!super::awaiting_ack(false, false, false));
    }
}
