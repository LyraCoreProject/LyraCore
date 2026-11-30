use spacetimedb::{log, reducer, ReducerContext, Table, TimeDuration, Timestamp};

use crate::world::power_pool::request_resurrected_power;
use crate::{game_world_entity, WorldEntity};

use super::*;
use crate::{
    game_aura, game_ground_area, game_ground_area_schedule, game_pending_cast,
    game_resurrect_request, game_spell, game_spell_effect, Aura, AuraSchedule, GroundArea,
    GroundAreaSchedule, PendingCast, PendingSpellImpact, ResurrectRequest, SpellCastEvent,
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
    let result = complete_cast(ctx, &sched.request(), sched.began_at());
    clear_dead_callback_cast_admission(ctx, sched.caster_guid, sched.spell_id);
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
        crate::SpellCastEvent::insert(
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
}

#[reducer]
pub fn fire_spell_impact(ctx: &ReducerContext, sched: PendingSpellImpact) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    crate::spell::cast::land_spell_impact(ctx, &sched);
}

pub(crate) fn do_cast_spell(
    ctx: &ReducerContext,
    caster: crate::WorldEntity,
    spell_id: u32,
    target_guid: u64,
) -> Result<(), crate::spell::CastGateRefusal> {
    if !knows_spell(ctx, caster.guid, spell_id) {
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
    if !knows_spell(ctx, caster.guid, spell_id) {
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
            dest: Some((x, y, z)),
            ..CastRequest::new(caster.guid, spell_id, caster.level as u8, target)
        },
        CreatureSpellCasterAdmission::Living,
    )
    .map(|_| ())
}

pub(crate) fn do_resurrect_response(
    ctx: &ReducerContext,
    target_guid: u64,
    accept: bool,
) -> Result<(), crate::Refusal> {
    let requests = ctx.db.game_resurrect_request();
    let req = requests
        .target_guid()
        .find(target_guid)
        .ok_or_else(|| "no pending resurrect offer".to_string())?;
    ResurrectRequest::delete(ctx, target_guid);
    if accept {
        if let Some(mut t) = ctx.db.game_world_entity().guid().find(target_guid) {
            if t.dead {
                let pct = req.points.clamp(1, 100) as u32;
                t.health = revive_amount(t.max_health, req.points);
                t.set_each_pool(|pool| request_resurrected_power(pool, pct));
                t.update(ctx);
                crate::ghost::finish_resurrection(ctx, target_guid);
            }
        }
    }
    Ok(())
}

pub(crate) fn do_cancel_cast(
    ctx: &ReducerContext,
    caster: crate::WorldEntity,
) -> Result<(), crate::Refusal> {
    interrupt_cast(ctx, caster.guid);
    break_channel(ctx, caster.guid);
    crate::combat::queued_strike::interrupt_of(ctx, caster.guid);
    Ok(())
}

pub(crate) fn do_cancel_aura(
    ctx: &ReducerContext,
    player_guid: u64,
    spell_id: u32,
) -> Result<(), crate::Refusal> {
    if crate::ghost::is_ghost_spell(spell_id) {
        return Err("ghost effects end on resurrection".into());
    }
    let spell = ctx.db.game_spell().spell_id().find(spell_id);
    if let Some(spell) = &spell {
        const NO_AURA_CANCEL: u32 = 0x80000000;
        const DO_NOT_DISPLAY: u32 = 0x80;
        if spell.attributes & (SPELL_ATTR_PASSIVE | NO_AURA_CANCEL | DO_NOT_DISPLAY) != 0
            || spell.cast_flags & lyracore_shared::spell::taxonomy::CAST_FLAG_NO_AURA_CANCEL != 0
        {
            return Err(format!("spell {spell_id} cannot be cancelled").into());
        }
        if spell.negative() {
            return Err(format!("spell {spell_id} is a debuff and cannot be cancelled").into());
        }
    }
    // vmangos HandleCancelAuraOpcode cancels only the canceller's own channel.
    let channelled = spell.is_some_and(|spell| spell.channelled());
    let cancelled: Vec<Aura> = auras_on(ctx, player_guid)
        .filter(|a| a.spell_id == spell_id && (!channelled || a.caster_guid == player_guid))
        .collect();
    if cancelled.is_empty() {
        return Err(format!("no cancelable aura {spell_id} on the caller").into());
    }
    shed_auras(ctx, cancelled);
    Ok(())
}

/// The targets a tick pass hit, each with the one Spell that dealt all its ticks, or zero when
/// several did. A tick spares its own Aura only for a target no other Spell ticked; the
/// `cast_and_interrupt` Ledger gap "Two damage-breakable Auras" gives vmangos's per-tick order.
struct TickedSpells(std::collections::HashMap<u64, u32>);

impl TickedSpells {
    fn new() -> Self {
        Self(std::collections::HashMap::new())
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

fn tick_hit(spell_id: u32) -> crate::combat::Hit {
    crate::combat::Hit {
        periodic: true,
        ..crate::combat::Hit::spell(crate::combat::HitSource::Spell, spell_id, false)
    }
}

/// Whether the unit a channel Aura aims at, other than its caster, is dead or gone.
fn channel_target_gone(ctx: &ReducerContext, aura: &Aura) -> bool {
    aura.channel_target != 0
        && aura.channel_target != aura.caster_guid
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(aura.channel_target)
            .is_none_or(|unit| unit.dead)
}

pub(crate) fn is_due_for_expiry(eff_kind: u8, expires_at: Timestamp, now: Timestamp) -> bool {
    expires_at <= now && eff_kind != A_STEALTH
}

// Run periodic effects before expiry so the final tick at the boundary is delivered.
#[reducer]
#[allow(clippy::too_many_lines)]
pub fn tick_auras(ctx: &ReducerContext, _schedule: AuraSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let now = crate::time::now(ctx);
    let now_micros = now.to_micros_since_unix_epoch();
    let auras = ctx.db.game_aura();
    let entities = ctx.db.game_world_entity();

    let mut due: Vec<Aura> = auras
        .by_next_tick()
        .filter(1..=now_micros)
        .filter(|a| a.expires_at >= now && a.period_ms > 0)
        .collect();
    // Aura id order determines killing-blow credit when several DoTs share a target.
    due.sort_unstable_by_key(|a| a.id);
    super::channel_cost::charge_per_second_costs(ctx, &mut due, now_micros);

    let mut pending: std::collections::HashMap<u64, u32> = std::collections::HashMap::new();
    let mut pending_power: std::collections::HashMap<u64, u32> = std::collections::HashMap::new();
    let mut pending_reserve_power: std::collections::HashMap<u64, u32> =
        std::collections::HashMap::new();
    let mut dot_damaged = TickedSpells::new();
    let mut dot_absorbed = TickedSpells::new();
    let mut dying: std::collections::HashMap<u64, PeriodicDeath> = std::collections::HashMap::new();
    let mut finishing_duels: std::collections::HashSet<u64> = std::collections::HashSet::new();
    let mut duel_losers: std::collections::HashSet<u64> = std::collections::HashSet::new();
    let mut duel_finishes: Vec<(u64, u64, u64)> = Vec::new();
    // Defer channel effects that may kill targets until folds and cadence updates finish.
    let mut channel_fires: Vec<(u32, u64, u32, u8, u64)> = Vec::new();
    let mut channel_end: Vec<u64> = Vec::new();
    let mut targets_gone: Vec<(u64, u32)> = Vec::new();
    for a in &due {
        let Some(target) = entities.guid().find(a.target_guid) else {
            continue;
        };
        if target.dead {
            continue;
        }
        if !crate::spell::source_behavior::channel_target_in_range(ctx, a) {
            if channel_target_gone(ctx, a) {
                targets_gone.push((a.caster_guid, a.spell_id));
            } else {
                break_channel(ctx, a.caster_guid);
                channel_end.push(a.id);
            }
            continue;
        }
        match a.eff_kind {
            A_PERIODIC_DAMAGE => {
                // vmangos Aura::PeriodicTick: a gone caster ends the tick; a dead one ticks unless it leeches.
                let Some(caster) = entities.guid().find(a.caster_guid) else {
                    continue;
                };
                let draining = super::leech::is_leech(a);
                if draining && (caster.dead || dying.contains_key(&a.caster_guid)) {
                    continue;
                }
                if !crate::combat::may_harm(ctx, &caster, &target) {
                    continue;
                }
                let duel_finish = crate::combat::duel_finished_by(ctx, Some(&caster), &target);
                if duel_finish.is_some_and(|finish| finishing_duels.contains(&finish.duel_id)) {
                    continue;
                }
                // vmangos DealDamageMods zeroes a periodic tick on an evading creature.
                if dying.contains_key(&a.target_guid)
                    || crate::creatures::eventai::movement::returning_home(ctx, a.target_guid)
                {
                    continue;
                }
                let spell = ctx.db.game_spell().spell_id().find(a.spell_id);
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
                let points = spell
                    .zip(ctx.db.game_spell_effect().id().find(a.effect_id))
                    .map_or(a.amount, |(hdr, effect)| {
                        let damage = bonuses::spell_damage_taken(
                            ctx,
                            &hdr,
                            &effect,
                            a.caster_guid,
                            a.target_guid,
                            crate::modifiers::stacked_amount(a.amount, a.stacks) as f32,
                            a.stacks,
                        );
                        bonuses::round_damage(ctx, a.target_guid, damage)
                    });
                let after_resist = resist_magic_damage(
                    ctx,
                    a.target_guid,
                    school,
                    a.level as u32,
                    points,
                    a.spell_id,
                    true,
                );
                // vmangos CalculateDamageAbsorbAndResist drains shields after the resist.
                let incoming = after_resist.max(0) as u32;
                flush_pending_power(
                    ctx,
                    a.target_guid,
                    &mut pending_power,
                    &mut pending_reserve_power,
                );
                let target = entities.guid().find(a.target_guid).unwrap_or(target);
                let left = crate::spell::absorb_incoming(
                    ctx,
                    a.target_guid,
                    incoming,
                    crate::spell::damage_school_mask(school),
                );
                let absorbed = incoming - left;
                let amount = if target.godmode { 0 } else { left };
                if enters_combat {
                    crate::pvp::harmed(ctx, &caster, &target);
                    crate::combat::engage_hit_units(ctx, caster.guid, target.guid);
                }
                let tick_kind = if draining {
                    SpellCastEventKind::LeechLog
                } else {
                    SpellCastEventKind::PeriodicLog
                };
                crate::SpellCastEvent::insert(
                    ctx,
                    SpellCastEvent {
                        damage: amount,
                        school: crate::spell::school_index(school),
                        resisted: points.saturating_sub(after_resist).max(0) as u32,
                        absorbed,
                        ..SpellCastEvent::tick_log(
                            ctx,
                            a.caster_guid,
                            a.spell_id,
                            &target,
                            tick_kind,
                        )
                    },
                );
                if amount > 0 {
                    dot_damaged.note(a.target_guid, a.spell_id);
                    if !target.is_player() && caster.is_player() {
                        crate::threat::add_threat(
                            ctx,
                            a.target_guid,
                            a.caster_guid,
                            crate::threat::threat_from_damage(ctx, a.spell_id, amount),
                        );
                    }
                } else if absorbed > 0 && !target.godmode {
                    dot_absorbed.note(a.target_guid, a.spell_id);
                }
                let result = crate::combat::damage_result(cur, amount, duel_finish, || {
                    crate::combat::lethal_floor_protects(ctx, a.target_guid)
                });
                match result {
                    crate::combat::DamageResult::EndsDuel(finish) => {
                        pending.insert(a.target_guid, 1);
                        finishing_duels.insert(finish.duel_id);
                        duel_losers.insert(a.target_guid);
                        duel_finishes.push((finish.duel_id, finish.winner_guid, a.target_guid));
                    }
                    crate::combat::DamageResult::Floored => {
                        pending.insert(a.target_guid, 1);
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
                                killer: caster.is_player().then_some(a.caster_guid),
                            }
                        };
                        dying.insert(a.target_guid, death);
                        pending.remove(&a.target_guid);
                    }
                    crate::combat::DamageResult::Survives => {
                        pending.insert(a.target_guid, damaged_value(cur, amount as i32));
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
                    let gained = crate::combat::rage_from_damage(lost, false);
                    pending_power.insert(a.target_guid, (power + gained).min(target.max_power));
                }
            }
            A_PERIODIC_HEAL => {
                if dying.contains_key(&a.target_guid)
                    || duel_losers.contains(&a.target_guid)
                    || entities.guid().find(a.caster_guid).is_none()
                {
                    continue;
                }
                let cur = pending
                    .get(&a.target_guid)
                    .copied()
                    .unwrap_or(target.health);
                let healing = crate::modifiers::stacked_amount(a.amount, a.stacks);
                let healing = ctx
                    .db
                    .game_spell()
                    .spell_id()
                    .find(a.spell_id)
                    .zip(ctx.db.game_spell_effect().id().find(a.effect_id))
                    .map_or(healing, |(hdr, effect)| {
                        bonuses::round_damage(
                            ctx,
                            a.target_guid,
                            bonuses::healing_taken(
                                ctx,
                                &hdr,
                                &effect,
                                a.target_guid,
                                healing as f32,
                                a.stacks,
                            ),
                        )
                    });
                let new_health = healed_value(cur, target.max_health, healing);
                pending.insert(a.target_guid, new_health);
                if cur < target.max_health {
                    crate::SpellCastEvent::insert(
                        ctx,
                        SpellCastEvent {
                            healed: healing.max(0) as u32,
                            ..SpellCastEvent::tick_log(
                                ctx,
                                a.caster_guid,
                                a.spell_id,
                                &target,
                                SpellCastEventKind::PeriodicLog,
                            )
                        },
                    );
                }
                let effective = new_health.saturating_sub(cur);
                crate::threat::add_spell_heal_threat(
                    ctx,
                    a.caster_guid,
                    a.target_guid,
                    effective,
                    a.spell_id,
                    crate::threat::HealDelivery::Periodic,
                );
            }
            A_PERIODIC_ENERGIZE => {
                let Some(pool) = target.energized_pool(a.eff_p0_kind, a.eff_p0) else {
                    continue;
                };
                let batch = if pool.power_type == target.power_type() {
                    &mut pending_power
                } else {
                    &mut pending_reserve_power
                };
                let cur = batch.get(&a.target_guid).copied().unwrap_or(pool.current);
                batch.insert(a.target_guid, energized_value(cur, pool.max, a.amount));
                crate::SpellCastEvent::insert(
                    ctx,
                    SpellCastEvent {
                        energized: a.amount.max(0) as u32,
                        power_type: pool.power_type,
                        ..SpellCastEvent::tick_log(
                            ctx,
                            a.caster_guid,
                            a.spell_id,
                            &target,
                            SpellCastEventKind::PeriodicLog,
                        )
                    },
                );
                if a.enters_combat {
                    crate::combat::enter_combat(ctx, a.caster_guid);
                }
            }
            A_PERIODIC_TRIGGER => {
                let target_alive = entities
                    .guid()
                    .find(a.channel_target)
                    .map(|t| !t.dead)
                    .unwrap_or(false);
                if !target_alive {
                    targets_gone.push((a.caster_guid, a.spell_id));
                } else if is_action_blocked(ctx, a.caster_guid) {
                    channel_end.push(a.id);
                } else {
                    channel_fires.push((
                        a.spell_id,
                        a.caster_guid,
                        a.eff_p1 as u32,
                        a.level,
                        a.channel_target,
                    ));
                }
            }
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
        match death {
            PeriodicDeath::Character {
                killer_guid,
                spell_id,
            } => {
                crate::combat::kill_player_by_hit(ctx, guid, killer_guid, spell_id);
            }
            PeriodicDeath::Creature { killer } => {
                crate::combat::kill_creature(ctx, guid, killer);
            }
        }
    }
    // Death handling may delete or change due auras; advance only surviving rows.
    for a in due {
        let Some(mut a2) = auras.id().find(a.id) else {
            continue;
        };
        a2.next_tick_micros += (a2.period_ms as i64) * 1000;
        a2.update(ctx);
    }

    let ended = channel_end
        .into_iter()
        .filter_map(|id| auras.id().find(id))
        .collect();
    shed_auras(ctx, ended);
    for (caster_guid, spell_id) in targets_gone {
        super::control::close_channel(ctx, caster_guid, spell_id);
    }
    for (source_spell, caster_guid, trigger_spell, level, channel_target) in channel_fires {
        // A death or a damage-cancelled channel earlier in this pass may have ended the channel.
        if trigger_spell == 0
            || !entities.guid().find(caster_guid).is_some_and(|c| !c.dead)
            || !auras
                .by_caster()
                .filter(caster_guid)
                .any(|aura| aura.spell_id == source_spell)
        {
            continue;
        }
        let result = cast_aura_triggered(
            ctx,
            source_spell,
            caster_guid,
            trigger_spell,
            level,
            channel_target,
        );
        if let Err(e) = result {
            log::info!(
                "channel tick: caster {caster_guid}'s trigger {trigger_spell} at {channel_target} did not resolve: {e}"
            );
        }
    }

    let expired: Vec<Aura> = auras
        .by_expiry()
        .filter(..=now)
        .filter(|a| is_due_for_expiry(a.eff_kind, a.expires_at, now))
        .collect();
    log::debug!(
        "tick_auras: expiry index scan visited {} of {} total aura rows",
        expired.len(),
        auras.count()
    );
    shed_auras(ctx, expired);

    // Break auras after cadence advancement to avoid advancing or deleting them twice.
    let absorbed_only = dot_damaged.merge_absorbed(dot_absorbed);
    for (target_guid, spared_spell) in absorbed_only.into_targets() {
        break_auras_on_absorbed_hit(ctx, target_guid, 0, true, spared_spell);
    }
    for (target_guid, spared_spell) in dot_damaged.into_targets() {
        break_auras_on_damage(ctx, target_guid, 0, true, spared_spell);
    }
    area_aura::spread(ctx);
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
    let entities = ctx.db.game_world_entity();
    for (&guid, &value) in pool {
        if let Some(mut target) = entities.guid().find(guid) {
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
    let now = crate::time::now(ctx);
    let now_micros = now.to_micros_since_unix_epoch();
    let areas = ctx.db.game_ground_area();
    let entities = ctx.db.game_world_entity();

    let mut expired: Vec<GroundArea> = Vec::new();
    let mut due: Vec<GroundArea> = Vec::new();
    for a in areas.iter() {
        let expires_micros = a.expires_at.to_micros_since_unix_epoch();
        match classify_ground_tick(a.next_tick_micros, a.period_ms, expires_micros, now_micros) {
            GroundTickStatus::Fire => due.push(a),
            GroundTickStatus::Reap => expired.push(a),
            GroundTickStatus::Wait => {}
        }
    }
    for area in &expired {
        crate::spell::cast::end_ground_area(ctx, area);
    }

    for a in &due {
        // A death earlier in this pass may have ended the channel.
        if areas.id().find(a.id).is_none() {
            continue;
        }
        let caster = entities.guid().find(a.caster_guid);
        let r2 = a.radius_yd * a.radius_yd;
        let targets: Vec<WorldEntity> =
            crate::helpers::area_candidates(ctx, a.map_id, a.instance_id, a.x, a.y, a.radius_yd)
                .into_iter()
                .filter(|c| !c.dead && c.guid != a.caster_guid)
                .filter(|c| !crate::creatures::eventai::movement::returning_home(ctx, c.guid))
                .filter_map(|c| {
                    let at = crate::world::position(ctx, &c);
                    let (dx, dy, dz) = (at.x - a.x, at.y - a.y, at.z - a.z);
                    if dx * dx + dy * dy + dz * dz > r2 {
                        return None;
                    }
                    caster
                        .as_ref()
                        .is_some_and(|caster| crate::combat::area_may_harm(ctx, caster, &c))
                        .then_some(c)
                })
                .collect();

        let source = ctx
            .db
            .game_spell()
            .spell_id()
            .find(a.spell_id)
            .zip(ctx.db.game_spell_effect().id().find(a.effect_id));
        for target in targets {
            let t = target.guid;
            if crate::combat::ground_area_enters_combat(ctx, a.caster_guid, t, a.spell_id) {
                crate::combat::engage_hit_units(ctx, a.caster_guid, t);
            }
            let immune = source.as_ref().map_or_else(
                || crate::spell::immune_to_school(ctx, &target, a.school_mask),
                |(header, _)| {
                    crate::spell::school_refuses_spell(ctx, a.caster_guid, &target, header, true)
                },
            );
            if immune {
                crate::native::combat::spell_log_miss(
                    ctx,
                    a.caster_guid,
                    t,
                    a.spell_id,
                    crate::spell::CAST_MISS_IMMUNE,
                );
                continue;
            }
            let points = source.as_ref().map_or(a.amount, |(header, effect)| {
                let damage = bonuses::spell_damage_taken(
                    ctx,
                    header,
                    effect,
                    a.caster_guid,
                    t,
                    a.amount as f32,
                    1,
                );
                bonuses::round_damage(ctx, t, damage)
            });
            let resisted = resist_magic_damage(
                ctx,
                t,
                a.school_mask,
                caster.as_ref().map_or(0, |caster| caster.level),
                points,
                a.spell_id,
                true,
            );
            let (dealt, absorbed) = crate::combat::deal_damage(
                ctx,
                a.caster_guid,
                t,
                resisted,
                crate::spell::damage_school_mask(a.school_mask),
                crate::combat::Hit::periodic(),
            );
            if dealt > 0 || absorbed > 0 || points > resisted {
                crate::SpellCastEvent::insert(
                    ctx,
                    crate::SpellCastEvent {
                        target_guid: t,
                        damage: dealt,
                        school: crate::spell::school_index(a.school_mask),
                        resisted: (points.max(0) as u32).saturating_sub(resisted.max(0) as u32),
                        absorbed,
                        is_proc_log: true,
                        ..crate::SpellCastEvent::signal(
                            ctx,
                            a.caster_guid,
                            a.spell_id,
                            SpellCastEventKind::ProcLog,
                        )
                    },
                );
            }
        }
    }

    for a in &due {
        if let Some(mut fresh) = areas.id().find(a.id) {
            fresh.next_tick_micros += (fresh.period_ms as i64) * 1000;
            areas.id().update(fresh);
        }
    }

    if areas.count() == 0 {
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
            scheduled_at: crate::time::schedule_interval(ctx, TimeDuration::from_micros(500_000)),
        });
}

#[derive(PartialEq, Debug)]
pub(crate) enum GroundTickStatus {
    Fire,
    Reap,
    Wait,
}

// Compare scheduled tick time with expiry so late polling still delivers the final tick.
pub(crate) fn classify_ground_tick(
    next_tick_micros: i64,
    period_ms: u32,
    expires_micros: i64,
    now_micros: i64,
) -> GroundTickStatus {
    if period_ms > 0
        && next_tick_micros != 0
        && now_micros >= next_tick_micros
        && next_tick_micros <= expires_micros
    {
        GroundTickStatus::Fire
    } else if next_tick_micros == 0 || next_tick_micros > expires_micros {
        GroundTickStatus::Reap
    } else {
        GroundTickStatus::Wait
    }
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
        });
    Ok(())
}

#[cfg(test)]
mod expiry_tests {
    use super::*;

    #[test]
    fn is_due_for_expiry_never_reaps_stealth() {
        let expires_at = Timestamp::from_micros_since_unix_epoch(1_000_000);
        let long_past = Timestamp::from_micros_since_unix_epoch(50_000_000);
        assert!(!is_due_for_expiry(A_STEALTH, expires_at, expires_at));
        assert!(!is_due_for_expiry(A_STEALTH, expires_at, long_past));
        assert!(is_due_for_expiry(A_MOD_STAT, expires_at, long_past));
    }
}

#[cfg(test)]
mod ground_tick_tests {
    use super::*;

    fn simulate(period_ms: u32, duration_ms: u32, poll_ms: i64, phase_us: i64) -> u32 {
        let period_us = period_ms as i64 * 1000;
        let expires = duration_ms as i64 * 1000;
        let mut next_tick = period_us;
        let mut fires = 0u32;
        let mut now = phase_us;
        loop {
            match classify_ground_tick(next_tick, period_ms, expires, now) {
                GroundTickStatus::Fire => {
                    fires += 1;
                    next_tick += period_us;
                }
                GroundTickStatus::Reap => break,
                GroundTickStatus::Wait => now += poll_ms * 1000,
            }
        }
        fires
    }

    #[test]
    fn every_scheduled_tick_fires_regardless_of_poll_phase() {
        for phase_us in [0, 1, 250_000, 499_999, 500_000, 750_000] {
            assert_eq!(
                simulate(1000, 8000, 500, phase_us),
                8,
                "phase {phase_us}us dropped/added a tick",
            );
        }
    }

    #[test]
    fn coarser_poll_than_period_still_lands_all_ticks() {
        assert_eq!(simulate(2000, 8000, 500, 123_000), 4);
        assert_eq!(simulate(500, 8000, 700, 40_000), 16);
    }

    #[test]
    fn classify_boundaries() {
        assert_eq!(
            classify_ground_tick(8000, 1000, 8000, 8000),
            GroundTickStatus::Fire
        );
        assert_eq!(
            classify_ground_tick(8001, 1000, 8000, 9000),
            GroundTickStatus::Reap
        );
        assert_eq!(
            classify_ground_tick(2000, 1000, 8000, 1500),
            GroundTickStatus::Wait
        );
        assert_eq!(
            classify_ground_tick(0, 1000, 8000, 5000),
            GroundTickStatus::Reap
        );
    }
}
