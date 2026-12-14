use spacetimedb::{ReducerContext, ScheduleAt, Table, TimeDuration, Timestamp};

use super::depth::TriggerLink;

use super::resolve::{engage_refusing_unit, CastRequest, LoadedSpell, UnitLogs};
use super::targeting::{apply_effect, roll_spell_damage, SpellDamageRoll};
use crate::geometry::projectile_travel_ms;
use crate::spell::proc;
use crate::spell::{
    CAST_MISS_EVADE, E_DAMAGE, E_ENERGIZE, E_FINISHER_DAMAGE, E_HEAL, E_HEAL_MAX_HEALTH,
    E_JUDGEMENT, E_POWER_BURN, E_WEAPON_STRIKE, KIND_AURA_BIT,
};
use crate::{
    game_pending_spell_impact, game_world_entity, PendingSpellImpact, Spell, SpellEffect,
    SpellImpactEvent, WorldEntity,
};

// `PendingSpellImpact` holds the points of effects 0 to 2, as many as vmangos `MAX_EFFECT_INDEX`.
const IMPACT_EFFECTS: u8 = 3;

/// Each unit a travelling spell reaches after its flight, with what lands there.
pub(super) struct SpellFlights<'a> {
    hdr: &'a Spell,
    request: &'a CastRequest,
    triggered: bool,
    aura_triggered: bool,
    // Each unit asked about, in first-asked order; `None` when the spell reaches it in the cast.
    flights: Vec<(u64, Option<PendingSpellImpact>)>,
}

impl<'a> SpellFlights<'a> {
    pub(super) fn new(
        hdr: &'a Spell,
        request: &'a CastRequest,
        triggered: bool,
        aura_triggered: bool,
    ) -> Self {
        Self {
            hdr,
            request,
            triggered,
            aura_triggered,
            flights: Vec::new(),
        }
    }

    /// Whether the effect lands on the unit when the spell arrives, recording it for the impact.
    /// A damage effect rolls its crit, resist and block now.
    pub(super) fn defer(
        &mut self,
        ctx: &ReducerContext,
        e: &SpellEffect,
        selected: u64,
        unit: u64,
        points: i32,
        weapon_crit: Option<bool>,
    ) -> bool {
        let (hdr, caster_guid) = (self.hdr, self.request.caster_guid);
        if e.effect_index >= IMPACT_EFFECTS || !lands_at_impact(e.kind) {
            return false;
        }
        let Some(impact) = self.flight(ctx, selected, unit) else {
            return false;
        };
        if e.kind == E_DAMAGE {
            let roll = roll_spell_damage(ctx, e, hdr, caster_guid, unit, points, weapon_crit);
            impact.add_damage(roll.after_resist, roll.resisted, roll.blocked);
            impact.is_crit |= roll.is_crit;
            // A health leech also heals its caster when the spell lands.
            if e.p1 > 0 {
                impact.effect_mask |= 1 << e.effect_index;
                *impact.points_mut(e.effect_index) = points;
            }
        } else {
            if e.kind == E_HEAL {
                impact.heal_crit = weapon_crit;
            }
            impact.effect_mask |= 1 << e.effect_index;
            *impact.points_mut(e.effect_index) = points;
        }
        true
    }

    /// Schedules each impact, and returns the units they fly to and the scheduled impacts.
    pub(super) fn launch(
        self,
        ctx: &ReducerContext,
        can_trigger: bool,
        is_secondary: impl Fn(u64) -> bool,
    ) -> (Vec<u64>, Vec<u64>) {
        let (mut in_flight, mut scheduled) = (Vec::new(), Vec::new());
        for mut impact in self.flights.into_iter().filter_map(|(_, impact)| impact) {
            impact.can_trigger = can_trigger;
            impact.secondary_target = is_secondary(impact.target_guid);
            in_flight.push(impact.target_guid);
            scheduled.push(
                ctx.db
                    .game_pending_spell_impact()
                    .insert(impact)
                    .scheduled_id,
            );
        }
        (in_flight, scheduled)
    }

    fn flight(
        &mut self,
        ctx: &ReducerContext,
        selected: u64,
        unit: u64,
    ) -> Option<&mut PendingSpellImpact> {
        let at = match self.flights.iter().position(|(guid, _)| *guid == selected) {
            Some(at) => at,
            None => {
                let impact = self.impact_toward(ctx, selected, unit);
                self.flights.push((selected, impact));
                self.flights.len() - 1
            }
        };
        self.flights[at].1.as_mut()
    }

    /// An empty impact due when the spell reaches the unit, or `None` when it lands in the cast.
    fn impact_toward(
        &self,
        ctx: &ReducerContext,
        selected: u64,
        unit: u64,
    ) -> Option<PendingSpellImpact> {
        let (hdr, request) = (self.hdr, self.request);
        if hdr.speed_yps <= 0.0 || selected == request.caster_guid {
            return None;
        }
        let entities = ctx.db.game_world_entity();
        let caster = entities.guid().find(request.caster_guid)?;
        let target = entities.guid().find(selected)?;
        if !crate::helpers::in_same_partition(&target, caster.map_id, caster.instance_id) {
            return None;
        }
        let distance = crate::world::distance_sq(ctx, &caster, &target).sqrt();
        let mut travel_ms = projectile_travel_ms(distance, hdr.speed_yps);
        // Spell::AddUnitTarget adds half the outbound delay on reflection.
        if selected != unit {
            travel_ms = travel_ms.saturating_add(travel_ms / 2);
        }
        if travel_ms == 0 {
            return None;
        }
        let now = crate::time::now(ctx);
        let due = now
            .checked_add(TimeDuration::from_micros(i64::from(travel_ms) * 1000))
            .unwrap_or(now);
        Some(self.scheduled_impact(ctx.timestamp, unit, crate::time::schedule_time(ctx, due)))
    }

    fn scheduled_impact(
        &self,
        reducer: Timestamp,
        unit: u64,
        scheduled_at: ScheduleAt,
    ) -> PendingSpellImpact {
        let (hdr, request) = (self.hdr, self.request);
        PendingSpellImpact {
            scheduled_id: 0,
            scheduled_at,
            caster_guid: request.caster_guid,
            target_guid: unit,
            spell_id: hdr.spell_id,
            school_index: crate::spell::school_index(hdr.school_mask),
            is_crit: false,
            resisted: 0,
            after_resist: 0,
            triggered: self.triggered,
            blocked: 0,
            carries_damage: false,
            effect_mask: 0,
            level: request.level,
            cast_target_guid: request.target_guid,
            effect_0_points: 0,
            effect_1_points: 0,
            effect_2_points: 0,
            aura_triggered: self.aura_triggered,
            can_trigger: false,
            secondary_target: false,
            raising_spell: if self.triggered {
                TriggerLink::innermost_raising_spell(reducer)
            } else {
                0
            },
            raised_by_proc: self.triggered && TriggerLink::innermost_raised_by_proc(reducer),
            heal_crit: None,
        }
    }
}

/// A weapon, Judgement or finisher strike keeps its own path; every other effect waits for impact.
fn lands_at_impact(kind: u8) -> bool {
    !matches!(kind, E_WEAPON_STRIKE | E_JUDGEMENT | E_FINISHER_DAMAGE)
}

impl PendingSpellImpact {
    fn points_mut(&mut self, effect_index: u8) -> &mut i32 {
        match effect_index {
            0 => &mut self.effect_0_points,
            1 => &mut self.effect_1_points,
            _ => &mut self.effect_2_points,
        }
    }

    fn points(&self, effect_index: u8) -> i32 {
        match effect_index {
            0 => self.effect_0_points,
            1 => self.effect_1_points,
            _ => self.effect_2_points,
        }
    }

    fn lands(&self, e: &SpellEffect) -> bool {
        e.effect_index < IMPACT_EFFECTS && self.effect_mask & (1 << e.effect_index) != 0
    }

    fn add_damage(&mut self, after_resist: i32, resisted: u32, blocked: u32) {
        self.carries_damage = true;
        self.after_resist = self.after_resist.saturating_add(after_resist);
        self.resisted = self.resisted.saturating_add(resisted);
        self.blocked = self.blocked.saturating_add(blocked);
    }

    fn raise_proc(&self, ctx: &ReducerContext, spell: &LoadedSpell, harmful: bool, result: u32) {
        if self.can_trigger {
            proc::run_no_damage_cast_pass(
                ctx,
                (self.caster_guid, self.target_guid),
                spell,
                harmful,
                self.secondary_target,
                result,
            );
        }
    }

    fn hit(&self) -> crate::combat::Hit {
        use crate::combat::{Hit, HitSource};
        let source = if self.triggered {
            HitSource::Triggered
        } else {
            HitSource::Spell
        };
        Hit {
            delayed: true,
            reflected: self.caster_guid == self.target_guid,
            secondary_target: self.secondary_target,
            raising_spell: self.raising_spell,
            raised_by_proc: self.raised_by_proc,
            ..Hit::spell(source, self.spell_id, self.is_crit)
        }
    }

    fn damage_roll(&self) -> SpellDamageRoll {
        SpellDamageRoll {
            is_crit: self.is_crit,
            after_resist: self.after_resist,
            resisted: self.resisted,
            blocked: self.blocked,
        }
    }
}

/// Lands a travelling spell on its unit, as vmangos `CheckAtDelay` and `DoAllEffectOnTarget` do.
pub(crate) fn land_spell_impact(ctx: &ReducerContext, mut impact: PendingSpellImpact) {
    crate::spell::control::generic_impact_landed(ctx, impact.caster_guid, impact.scheduled_id);
    let entities = ctx.db.game_world_entity();
    let Some(target) = entities.guid().find(impact.target_guid) else {
        return;
    };
    let caster = entities.guid().find(impact.caster_guid);
    // A caster that changes partition drops its impacts; this refuses a target that changed it.
    if caster.as_ref().is_some_and(|caster| {
        !crate::helpers::in_same_partition(&target, caster.map_id, caster.instance_id)
    }) {
        return;
    }
    let spell = LoadedSpell::load(ctx, impact.spell_id).ok();
    let harmful = impact.carries_damage
        || spell
            .as_ref()
            .is_some_and(|spell| crate::spell::spell_is_harmful(&spell.header, &spell.effects));
    // CheckAtDelay overrides immunity with evade. The launch damage still reaches
    // DealDamageMods, which reports the remaining damage as absorbed.
    if crate::creatures::eventai::movement::evading(ctx, target.guid) {
        log_absorbed_impact(ctx, &impact);
        return;
    }
    if let Some(spell) = &spell {
        let LoadedSpell { header, effects } = spell;
        if crate::spell::is_immune_to_spell(ctx, impact.caster_guid, target.guid, header, effects)
            || crate::spell::school_refuses_spell(ctx, impact.caster_guid, &target, header, harmful)
        {
            answer_immune_impact(ctx, &impact, &target, spell, harmful);
            return;
        }
    }
    // DoSpellHitOnUnit tests friendliness, even if launch eligibility (PvP or taxi) changed.
    let friendly = caster.as_ref().is_some_and(|caster| {
        crate::combat::relation(ctx, caster, &target) == crate::combat::Relation::Friendly
    });
    if harmful && friendly && impact.caster_guid != target.guid {
        log_evade(ctx, &impact);
        return;
    }
    // DoSpellHitOnUnit checks launch damage before applying the impact's auras.
    if impact.carries_damage && !target.dead && impact.damage_roll().deals_damage() {
        crate::spell::control::break_auras_on_hostile_action(
            ctx,
            impact.caster_guid,
            impact.target_guid,
        );
    }
    if let Some(spell) = &spell {
        crate::spell::reveal_on_spell_hit(
            ctx,
            &spell.header,
            impact.caster_guid,
            impact.target_guid,
        );
    }
    if !friendly
        && impact.cast_target_guid == target.guid
        && caster
            .as_ref()
            .is_some_and(|caster| crate::spell::control::hidden_at_impact(ctx, caster, &target))
    {
        log_evade(ctx, &impact);
        return;
    }
    let mut logs = UnitLogs::default();
    let landed = spell.as_ref().map_or(0, |spell| {
        crate::native::aura::relay_scope(ctx, || {
            apply_impact_effects(ctx, &mut impact, &target, spell, &mut logs)
        })
    });
    if target.dead || target.is_flying() {
        log_absorbed_impact(ctx, &impact);
    } else if impact.carries_damage {
        deal_impact_damage(ctx, &impact);
    }
    if let Some(spell) = spell
        .as_ref()
        .filter(|_| impact.carries_damage || landed != 0)
    {
        if !impact.carries_damage && proc::non_damaging_fear(spell, landed) {
            impact.raise_proc(ctx, spell, harmful, proc::PROC_EX_NORMAL_HIT);
        }
        let hdr = &spell.header;
        super::resolve::on_unit_hit(ctx, impact.caster_guid, impact.target_guid, spell);
        logs.log_each(ctx, impact.caster_guid, hdr);
    }
}

/// DoSpellHitOnUnit applies the effects before DoAllEffectOnTarget deals the damage.
fn apply_impact_effects(
    ctx: &ReducerContext,
    impact: &mut PendingSpellImpact,
    target: &WorldEntity,
    LoadedSpell { header, effects }: &LoadedSpell,
    logs: &mut UnitLogs,
) -> u8 {
    let mut created_items = Vec::new();
    let mut burn_damage = 0u32;
    let mut landed = 0;
    let mut dr = crate::spell::stacking::DrHits::new(header, effects, impact.aura_triggered);
    for e in effects.iter().filter(|e| impact.lands(e)) {
        let (caster_guid, target_guid) = (impact.caster_guid, impact.target_guid);
        if (e.kind != E_DAMAGE && super::targeting::effect_resisted(ctx, target_guid, header, e))
            || (target.dead && refused_by_dead_unit(e.kind))
            || crate::spell::is_immune_to_effect(ctx, caster_guid, target, header, e)
        {
            continue;
        }
        let points = impact.points(e.effect_index);
        // The damage was rolled at launch and lands with the impact; only the leech heal is left.
        if e.kind == E_DAMAGE {
            super::targeting::leech_to_caster(ctx, header, e, caster_guid, target_guid, points);
            landed |= 1 << e.effect_index;
            continue;
        }
        if e.kind == E_ENERGIZE {
            super::targeting::energize(
                ctx,
                e,
                caster_guid,
                target_guid,
                points,
                |power, amount| {
                    crate::native::spell::energize_at_impact(
                        ctx,
                        caster_guid,
                        target_guid,
                        header.spell_id,
                        power,
                        amount,
                    );
                },
            );
            landed |= 1 << e.effect_index;
            continue;
        }
        // EffectPowerBurn adds damage at impact. It never sends an energize log.
        if e.kind == E_POWER_BURN {
            if let Some(burn) = super::targeting::burn_mana(ctx, target_guid, points, e.p1) {
                burn_damage = burn_damage.saturating_add(burn);
                landed |= 1 << e.effect_index;
            }
            continue;
        }
        let hit = apply_effect(
            ctx,
            e,
            header,
            (caster_guid, caster_guid),
            target_guid,
            impact.cast_target_guid,
            impact.level,
            points,
            None,
            impact.triggered,
            &mut dr,
            if e.kind == E_HEAL {
                impact.heal_crit
            } else {
                None
            },
            None,
            None,
            false,
            caster_guid == target_guid,
        );
        // A positive flight speed makes even a triggered launch visible.
        if let Some(item) = super::resolve::creation_log_entry(
            super::resolve::CastOrigin::Triggered,
            header,
            effects,
            e,
            hit.item,
        ) {
            created_items.push(item);
        }
        if matches!(hit.item, crate::spell::ItemGrantOutcome::Granted) {
            super::targeting::gain_recipe_skill(ctx, target_guid, header.spell_id);
        }
        logs.add(target_guid, &hit);
        landed |= 1 << e.effect_index;
    }

    crate::native::spell::item_creation_log(
        ctx,
        impact.caster_guid,
        header.spell_id,
        &created_items,
    );
    if burn_damage > 0 {
        let burn = crate::spell::source_behavior::mitigate_spell(
            ctx,
            header,
            impact.caster_guid,
            target.guid,
            burn_damage as f32,
        );
        impact.add_damage(burn.after_resist, burn.resisted, burn.blocked);
    }
    landed
}

fn log_evade(ctx: &ReducerContext, impact: &PendingSpellImpact) {
    crate::native::combat::spell_log_miss(
        ctx,
        impact.caster_guid,
        impact.target_guid,
        impact.spell_id,
        CAST_MISS_EVADE,
    );
}

fn log_absorbed_impact(ctx: &ReducerContext, impact: &PendingSpellImpact) {
    if impact.carries_damage {
        log_impact_damage(
            ctx,
            impact,
            0,
            impact.after_resist.max(0) as u32,
            impact.resisted,
        );
    }
}

fn refused_by_dead_unit(kind: u8) -> bool {
    kind & KIND_AURA_BIT != 0
        || matches!(kind, E_HEAL | E_HEAL_MAX_HEALTH | E_ENERGIZE | E_POWER_BURN)
}

/// vmangos `DoAllEffectOnTarget` for an immune unit: no effect lands, the unit absorbs the damage
/// left after its block, and only a harmful spell draws the unit into combat.
fn answer_immune_impact(
    ctx: &ReducerContext,
    impact: &PendingSpellImpact,
    target: &WorldEntity,
    spell: &LoadedSpell,
    harmful: bool,
) {
    if impact.carries_damage && !target.dead {
        let unblocked = u32::try_from(impact.after_resist).unwrap_or(0);
        log_impact_damage(ctx, impact, 0, unblocked.saturating_add(impact.resisted), 0);
    }
    impact.raise_proc(ctx, spell, harmful, proc::PROC_EX_IMMUNE);
    if !harmful {
        return;
    }
    engage_refusing_unit(
        ctx,
        impact.caster_guid,
        impact.target_guid,
        &spell.header,
        crate::spell::CAST_MISS_IMMUNE,
        impact.aura_triggered,
    );
}

fn deal_impact_damage(ctx: &ReducerContext, impact: &PendingSpellImpact) {
    let roll = impact.damage_roll();
    let (dealt, absorbed) = if roll.deals_damage() {
        crate::combat::deal_blocked_spell_damage(
            ctx,
            impact.caster_guid,
            impact.target_guid,
            roll.after_resist,
            roll.blocked,
            crate::spell::spell_school_mask(ctx, impact.spell_id),
            roll.attribute_damage(impact.hit()),
        )
    } else {
        (0, 0)
    };
    log_impact_damage(ctx, impact, dealt, absorbed, roll.resisted);
}

fn log_impact_damage(
    ctx: &ReducerContext,
    impact: &PendingSpellImpact,
    dealt: u32,
    absorbed: u32,
    resisted: u32,
) {
    let (map_id, instance_id, grid_x, grid_y) = crate::helpers::grid_of(ctx, impact.caster_guid);
    SpellImpactEvent::insert(
        ctx,
        SpellImpactEvent {
            id: 0,
            caster_guid: impact.caster_guid,
            target_guid: impact.target_guid,
            spell_id: impact.spell_id,
            created_at: crate::time::now(ctx),
            damage: dealt,
            school: impact.school_index,
            is_crit: impact.is_crit,
            resisted,
            absorbed,
            map_id,
            instance_id,
            grid_x,
            grid_y,
            blocked: impact.blocked,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_missile_spares_the_raising_spell_after_the_cast_stack_unwinds() {
        let at = Timestamp::from_micros_since_unix_epoch(12);
        let spell = Spell::blank(16783, "Shadow Bolt");
        let request = CastRequest::new(1, spell.spell_id, 60, 2);
        let flights = SpellFlights::new(&spell, &request, true, true);
        let link = TriggerLink::enter(at, spell.spell_id, true, 122).unwrap();
        let missile = flights.scheduled_impact(at, 2, ScheduleAt::Time(at));
        drop(link);
        assert_eq!(TriggerLink::innermost_raising_spell(at), 0);
        assert_eq!(missile.hit().spared_spell(), 122);
        assert!(missile.hit().raised_by_proc);
        let ordinary = flights.scheduled_impact(at, 2, ScheduleAt::Time(at));
        assert_eq!(ordinary.hit().spared_spell(), 16783);
        assert!(!ordinary.hit().raised_by_proc);
    }
}
