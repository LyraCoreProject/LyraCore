use spacetimedb::{log, ReducerContext, ScheduleAt, Table, TimeDuration, Timestamp};

use super::depth::TriggerLink;

use super::resolve::{
    engage_refusing_unit, CastRequest, FollowUpInProgress, LoadedSpell, UnitLogs,
};
use super::targeting::{apply_effect, roll_spell_damage, SpellDamageRoll};
use crate::geometry::projectile_travel_ms;
use crate::spell::proc;
use crate::spell::source_behavior::MitigationRoll;
use crate::spell::tables::ImpactThreatTarget;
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

// Spell::CanDelaySpellDueToBatching. The source effects used for classification
// are retained at import, including cases where several DBC effects fold into one.
pub(super) fn batches(
    ctx: &ReducerContext,
    spell: &LoadedSpell,
    caster: u64,
    triggered: bool,
) -> bool {
    use crate::game_creature_ai_spell_metadata;
    use lyracore_shared::spell::taxonomy::E_INTERRUPT;
    let hdr = &spell.header;
    let metadata = ctx
        .db
        .game_creature_ai_spell_metadata()
        .spell_id()
        .find(hdr.spell_id);
    // An imported zero is authoritative. Only spells without the source
    // classification need the legacy crowd-control fallback.
    let crowd_control = metadata.is_none()
        && !hdr.channelled()
        && !spell.effects.iter().any(|e| e.kind == E_INTERRUPT)
        && crate::spell::stacking::dr_category(hdr, &spell.effects, false).is_some();
    batch_cast(
        metadata.map_or(0, |row| row.effect_delay),
        crowd_control,
        triggered,
        lyracore_shared::guid::high(caster) == 0,
    )
}

fn batch_cast(mode: u8, crowd_control: bool, triggered: bool, player: bool) -> bool {
    mode == 2 || (player && !triggered && (mode == 1 || crowd_control))
}

pub(super) fn batch_delay_micros(
    now: u64,
    own_target: bool,
    chain: bool,
    peaceful_creature: bool,
) -> u64 {
    const INTERVAL: u64 = crate::time::SPELL_BATCH_MS * 1000;
    if (own_target && !chain) || peaceful_creature {
        return 0;
    }
    INTERVAL - now % INTERVAL
}

/// Each unit a travelling spell reaches after its flight, with what lands there.
pub(super) struct SpellFlights<'a> {
    hdr: &'a Spell,
    request: &'a CastRequest,
    triggered: bool,
    aura_triggered: bool,
    batching: bool,
    // Each unit asked about, in first-asked order; `None` when the spell reaches it in the cast.
    flights: Vec<(u64, Option<PendingSpellImpact>)>,
}

impl<'a> SpellFlights<'a> {
    pub(super) fn new(
        hdr: &'a Spell,
        request: &'a CastRequest,
        triggered: bool,
        aura_triggered: bool,
        batching: bool,
    ) -> Self {
        Self {
            hdr,
            request,
            triggered,
            aura_triggered,
            batching,
            flights: Vec::new(),
        }
    }

    // GO already contains the miss. Keep the flight for combat, reacts and procs only.
    pub(super) fn defer_miss(
        &mut self,
        ctx: &ReducerContext,
        unit: u64,
        miss: u8,
        chain: bool,
    ) -> bool {
        if miss == crate::spell::CAST_MISS_NONE || miss == crate::spell::CAST_MISS_REFLECT {
            return false;
        }
        let Some(impact) = self.flight(ctx, unit, unit, chain) else {
            return false;
        };
        impact.launch_miss = miss;
        true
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
        if e.effect_index >= IMPACT_EFFECTS || (!self.batching && !lands_at_impact(e.kind)) {
            return false;
        }
        let Some(impact) = self.flight(ctx, selected, unit, e.chain_targets != 0) else {
            return false;
        };
        impact.targeted_mask |= 1 << e.effect_index;
        if matches!(e.kind, E_WEAPON_STRIKE | E_FINISHER_DAMAGE) {
            impact.is_crit |= weapon_crit.unwrap_or(false);
        }
        if e.kind == E_DAMAGE {
            let (crit, damage, roll) =
                roll_spell_damage(ctx, e, hdr, caster_guid, unit, points, weapon_crit);
            impact.store_launch_damage(damage, roll);
            impact.is_crit |= crit;
            // A health leech also heals its caster when the spell lands.
            if e.p1 > 0 {
                impact.effect_mask |= 1 << e.effect_index;
                *impact.points_mut(e.effect_index) = points;
            }
        } else {
            if matches!(e.kind, E_HEAL | E_HEAL_MAX_HEALTH) {
                impact.heal_crit = weapon_crit;
            }
            impact.effect_mask |= 1 << e.effect_index;
            *impact.points_mut(e.effect_index) = points;
        }
        true
    }

    // Spell.cpp:3768-3784. Use the actual selected unit before reflection.
    pub(super) fn explicit_flight_ms(&self, ctx: &ReducerContext) -> Option<u64> {
        let target = self.request.target_guid;
        if self.hdr.speed_yps <= 0.
            || target == self.request.caster_guid
            || !self.hdr.allows_initial_threat()
        {
            return None;
        }
        let (_, impact) = self
            .flights
            .iter()
            .find(|(selected, _)| *selected == target)?;
        let ScheduleAt::Time(at) = impact.as_ref()?.scheduled_at else {
            return None;
        };
        let due = crate::time::scheduled_time(ctx, at).to_micros_since_unix_epoch();
        let delay = due - crate::time::now(ctx).to_micros_since_unix_epoch();
        (delay > 0).then_some(delay as u64 / 1000)
    }

    /// Schedules each impact, and returns the units they fly to and the scheduled impacts.
    pub(super) fn launch(
        mut self,
        ctx: &ReducerContext,
        can_trigger: bool,
        harmful: bool,
        landed: &[(u64, u8)],
        weapon_targets: &mut Vec<u64>,
        is_secondary: impl Fn(u64) -> bool,
    ) -> (Vec<u64>, Vec<u64>) {
        let (mut in_flight, mut scheduled) = (Vec::new(), Vec::new());
        if !landed.is_empty()
            && (harmful
                || landed.iter().all(|(guid, _)| {
                    self.flights.iter().any(|(_, flight)| {
                        flight.as_ref().is_some_and(|hit| hit.target_guid == *guid)
                    })
                }))
        {
            let flights = self
                .flights
                .iter_mut()
                .filter_map(|(_, flight)| flight.as_mut());
            assign_threat(flights, landed, harmful, |at| {
                crate::time::scheduled_time(ctx, at)
            });
        }
        for mut impact in self.flights.into_iter().filter_map(|(_, impact)| impact) {
            impact.can_trigger = can_trigger;
            impact.weapon_procs = weapon_targets.contains(&impact.target_guid);
            weapon_targets.retain(|&target| target != impact.target_guid);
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
        chain: bool,
    ) -> Option<&mut PendingSpellImpact> {
        let at = match self.flights.iter().position(|(guid, _)| *guid == selected) {
            Some(at) => at,
            None => {
                let impact = self.impact_toward(ctx, selected, unit, chain);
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
        chain: bool,
    ) -> Option<PendingSpellImpact> {
        let (hdr, request) = (self.hdr, self.request);
        let projectile = hdr.speed_yps > 0.0 && selected != request.caster_guid;
        if !projectile && !self.batching {
            return None;
        }
        let entities = ctx.db.game_world_entity();
        let caster = entities.guid().find(request.caster_guid)?;
        let target = entities.guid().find(selected)?;
        if !crate::helpers::in_same_partition(&target, caster.map_id, caster.instance_id) {
            return None;
        }
        let now = crate::time::now(ctx);
        let mut delay = if projectile {
            let distance = crate::world::distance_sq(ctx, &caster, &target).sqrt();
            i64::from(projectile_travel_ms(distance, hdr.speed_yps)) * 1000
        } else {
            batch_delay_micros(
                crate::time::now_micros(ctx),
                selected == request.caster_guid,
                chain,
                !target.is_player() && hdr.attributes_ex & 0x100 != 0,
            ) as i64
        };
        if delay == 0 {
            return None;
        }
        // Spell::AddUnitTarget adds half the outbound delay on reflection.
        if selected != unit {
            delay += delay / 2000 * 1000;
        }
        let due = now
            .checked_add(TimeDuration::from_micros(delay))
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
            suppress_follow_up: FollowUpInProgress::active(reducer),
            launch_damage: 0,
            block_value: 0,
            resist_quarters: 0,
            resist_dither: 0,
            launch_miss: 0,
            targeted_mask: 0,
            weapon_procs: false,
            threat_targets: None,
            raised_by_proc: self.triggered && TriggerLink::innermost_raised_by_proc(reducer),
            heal_crit: None,
            quest_reward: request.quest_reward,
        }
    }
}

// Harmful table threat waits for each recipient's relation check at arrival.
fn assign_threat<'a>(
    flights: impl Iterator<Item = &'a mut PendingSpellImpact>,
    landed: &[(u64, u8)],
    harmful: bool,
    due: impl Fn(Timestamp) -> Timestamp,
) {
    let mut flights: Vec<_> = flights.collect();
    if flights.is_empty() {
        return;
    }
    for &(unit, mask) in landed {
        let first = flights
            .iter_mut()
            .filter(|impact| !harmful || impact.target_guid == unit)
            .min_by_key(|impact| match impact.scheduled_at {
                ScheduleAt::Time(at) => due(at).to_micros_since_unix_epoch(),
                ScheduleAt::Interval(_) => i64::MAX,
            });
        if let Some(first) = first {
            first
                .threat_targets
                .get_or_insert_with(Vec::new)
                .push(ImpactThreatTarget { unit, mask });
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

    fn store_launch_damage(&mut self, damage: u32, roll: MitigationRoll) {
        if !self.carries_damage {
            self.block_value = roll.block_value;
            self.resist_quarters = roll.quarters;
            self.resist_dither = roll.dither;
        }
        self.carries_damage = true;
        self.launch_damage = self.launch_damage.saturating_add(damage);
        self.mitigate_combined_damage(0);
    }

    fn mitigate_combined_damage(&mut self, burn: u32) {
        let roll = MitigationRoll {
            block_value: self.block_value,
            quarters: self.resist_quarters,
            dither: self.resist_dither,
        };
        let hit = roll.apply(self.launch_damage.saturating_add(burn));
        self.after_resist = hit.after_resist;
        self.resisted = hit.resisted;
        self.blocked = hit.blocked;
    }

    fn roll_weapon_procs(&self, ctx: &ReducerContext) {
        if self.weapon_procs {
            crate::spell::chance_on_hit::roll_chance_on_hit(
                ctx,
                self.caster_guid,
                self.target_guid,
                crate::items::equip_slot::MAINHAND,
            );
        }
    }

    fn raise_proc(
        &self,
        ctx: &ReducerContext,
        spell: &LoadedSpell,
        harmful: bool,
        result: proc::CastHit,
    ) {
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
    let _delivery = crate::native::combat::damage_log(ctx);
    // A child cast by an impact inherits the same follow-up guard as a synchronous child.
    let _guard = impact
        .suppress_follow_up
        .then(|| FollowUpInProgress::enter(ctx.timestamp));
    crate::spell::control::generic_impact_landed(ctx, impact.caster_guid, impact.scheduled_id);
    if let Some(owed) = impact.quest_reward {
        let effects = LoadedSpell::load(ctx, impact.spell_id).and_then(|spell| {
            crate::quest::reward_spell::effects_to_cast(ctx, owed, &spell, |e| {
                impact.points(e.effect_index)
            })
        });
        match effects {
            Ok(effects) => impact.effect_mask &= effects,
            Err(reason) => {
                log::info!("spell {} lands without effect: {reason}", impact.spell_id);
                return;
            }
        }
    }
    let entities = ctx.db.game_world_entity();
    let caster = entities.guid().find(impact.caster_guid);
    let same_partition = |unit: &WorldEntity| {
        caster.as_ref().is_none_or(|caster| {
            crate::helpers::in_same_partition(unit, caster.map_id, caster.instance_id)
        })
    };
    let target = entities
        .guid()
        .find(impact.target_guid)
        .filter(same_partition);
    if target.is_none() && impact.threat_targets.is_none() {
        return;
    }
    let spell = LoadedSpell::load(ctx, impact.spell_id).ok();
    let harmful = impact.carries_damage
        || spell
            .as_ref()
            .is_some_and(|spell| crate::spell::spell_is_harmful(&spell.header, &spell.effects));
    // DoSpellHitOnUnit tests friendliness, even if launch eligibility (PvP or taxi) changed.
    let is_friendly = |unit: &WorldEntity| {
        caster.as_ref().is_some_and(|caster| {
            crate::combat::relation(ctx, caster, unit) == crate::combat::Relation::Friendly
        })
    };
    let friendly = target.as_ref().is_some_and(is_friendly);
    if let Some(targets) = impact.threat_targets.take() {
        let landed = impact_threat_targets(targets, |guid| {
            if guid == impact.target_guid {
                return target.is_some() && (!harmful || !friendly);
            }
            // Flights saved before per-target threat can still carry several recipients.
            entities
                .guid()
                .find(guid)
                .filter(same_partition)
                .is_some_and(|unit| !harmful || !is_friendly(&unit))
        });
        if !landed.is_empty() {
            crate::threat::add_table_threat(ctx, impact.caster_guid, impact.spell_id, &landed);
        }
    }
    let Some(target) = target else {
        return;
    };
    if impact.launch_miss != crate::spell::CAST_MISS_NONE {
        if let Some(spell) = &spell {
            super::resolve::answer_missed_impact(ctx, &impact, spell, harmful);
            impact.roll_weapon_procs(ctx);
        }
        return;
    }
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
            .is_some_and(|caster| crate::spell::hidden_without_detection(ctx, caster, &target))
    {
        log_evade(ctx, &impact);
        return;
    }
    if !impact.aura_triggered && impact.caster_guid != target.guid {
        if let Some(spell) = &spell {
            for effect in &spell.effects {
                if effect.effect_index < IMPACT_EFFECTS
                    && impact.targeted_mask & (1 << effect.effect_index) != 0
                {
                    crate::pvp::spell_targeted(
                        ctx,
                        impact.caster_guid,
                        target.guid,
                        &spell.header,
                        effect,
                    );
                }
            }
        }
    }
    // Resolve hostility after delayed hit checks but before damage can kill the victim.
    if let Some(spell) = &spell {
        if !impact.triggered
            && !target.dead
            && impact.cast_target_guid == target.guid
            && !target.is_flying()
            && caster.as_ref().is_some_and(|unit| unit.is_player())
        {
            super::resolve::retaliate_on_arrival(
                ctx,
                spell,
                impact.caster_guid,
                target.guid,
                impact.launch_miss,
            );
        }
    }
    let mut logs = UnitLogs::default();
    let (landed, refused) = spell.as_ref().map_or((0, 0), |spell| {
        crate::native::aura::relay_scope(ctx, || {
            apply_impact_effects(ctx, &mut impact, &target, spell, &mut logs)
        })
    });
    if let (Some(owed), Some(spell)) = (impact.quest_reward, &spell) {
        let taken = [(impact.target_guid, landed & !refused)];
        crate::quest::reward_spell::arrived(ctx, owed, spell, &taken, |_, _| true);
    }
    if target.dead || target.is_flying() {
        log_absorbed_impact(ctx, &impact);
    } else if impact.carries_damage {
        deal_impact_damage(ctx, &impact);
    }
    impact.roll_weapon_procs(ctx);
    if let Some(spell) = spell
        .as_ref()
        .filter(|_| impact.carries_damage || landed != 0)
    {
        if !impact.carries_damage {
            impact.raise_proc(ctx, spell, harmful, proc::CastHit::Landed(landed));
        }
        let hdr = &spell.header;
        super::resolve::on_unit_hit(ctx, impact.caster_guid, impact.target_guid, spell);
        logs.log_each(ctx, impact.caster_guid, hdr);
        super::resolve::follow_up_hits(
            ctx,
            impact.spell_id,
            impact.caster_guid,
            impact.level,
            &[(impact.target_guid, landed)],
        );
    }
}

fn impact_threat_targets(
    targets: Vec<ImpactThreatTarget>,
    mut may_receive_threat: impl FnMut(u64) -> bool,
) -> Vec<(u64, u8)> {
    targets
        .into_iter()
        .filter(|hit| may_receive_threat(hit.unit))
        .map(|hit| (hit.unit, hit.mask))
        .collect()
}

/// DoSpellHitOnUnit applies the effects before DoAllEffectOnTarget deals the damage. Returns a bit
/// for each effect that landed, and for each of those that the target did not take.
fn apply_impact_effects(
    ctx: &ReducerContext,
    impact: &mut PendingSpellImpact,
    target: &WorldEntity,
    LoadedSpell { header, effects }: &LoadedSpell,
    logs: &mut UnitLogs,
) -> (u8, u8) {
    let mut execute_entries = Vec::new();
    let mut burn_damage = 0u32;
    let (mut landed, mut refused) = (0, 0);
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
            (impact.triggered, impact.can_trigger),
            &mut dr,
            match e.kind {
                E_WEAPON_STRIKE | E_FINISHER_DAMAGE => Some(impact.is_crit),
                E_HEAL | E_HEAL_MAX_HEALTH => impact.heal_crit,
                _ => None,
            },
            None,
            None,
            impact.secondary_target,
            caster_guid == target_guid && impact.cast_target_guid != caster_guid,
        );
        // A positive flight speed makes even a triggered launch visible.
        super::resolve::record_execution(
            &mut execute_entries,
            super::resolve::CastOrigin::Triggered,
            header,
            effects,
            e,
            &hit,
        );
        if matches!(hit.item, crate::spell::ItemGrantOutcome::Granted) {
            super::targeting::gain_recipe_skill(ctx, target_guid, header.spell_id);
        }
        logs.add(target_guid, &hit);
        landed |= 1 << e.effect_index;
        if !hit.was_taken() {
            refused |= 1 << e.effect_index;
        }
    }

    crate::native::spell::execute_log(ctx, impact.caster_guid, header.spell_id, &execute_entries);
    if burn_damage > 0 {
        if impact.launch_damage > 0 {
            impact.mitigate_combined_damage(burn_damage);
        } else {
            // A standalone burn has no launch roll. Preserve older flights' stored damage.
            let (damage, roll) = crate::spell::source_behavior::mitigate_spell(
                ctx,
                header,
                impact.caster_guid,
                target.guid,
                burn_damage as f32,
            );
            let hit = roll.apply(damage);
            impact.carries_damage = true;
            impact.after_resist = impact.after_resist.saturating_add(hit.after_resist);
            impact.resisted = impact.resisted.saturating_add(hit.resisted);
            impact.blocked = impact.blocked.saturating_add(hit.blocked);
        }
    }
    (landed, refused)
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
    impact.raise_proc(
        ctx,
        spell,
        harmful,
        proc::CastHit::Refused(proc::PROC_EX_IMMUNE),
    );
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
    fn a_duel_projectile_gives_no_threat_to_a_unit_that_became_friendly_in_flight() {
        let former_opponent = 2;
        let hostile = 3;
        let targets = vec![
            ImpactThreatTarget {
                unit: former_opponent,
                mask: 1,
            },
            ImpactThreatTarget {
                unit: hostile,
                mask: 5,
            },
        ];
        assert_eq!(
            impact_threat_targets(targets, |unit| unit == hostile),
            vec![(hostile, 5)]
        );
    }

    #[test]
    fn player_effects_share_the_next_batch_except_self_and_peaceful_creatures() {
        assert!(batch_cast(1, false, false, true));
        assert!(batch_cast(0, true, false, true));
        assert!(!batch_cast(1, false, true, true));
        assert!(!batch_cast(1, false, false, false));
        assert!(batch_cast(2, false, true, false));
        for now in [400_000, 400_001, 650_000, 799_999] {
            assert_eq!(now + batch_delay_micros(now, false, false, false), 800_000);
        }
        assert_eq!(batch_delay_micros(0, true, false, false), 0);
        assert_eq!(batch_delay_micros(0, true, true, false), 400_000);
        assert_eq!(batch_delay_micros(0, false, true, true), 0);
    }

    #[test]
    fn each_duel_flight_carries_its_own_table_threat_once() {
        let at = Timestamp::from_micros_since_unix_epoch;
        let spell = Spell::blank(133, "Fireball");
        let request = CastRequest::new(1, spell.spell_id, 60, 2);
        let flights = SpellFlights::new(&spell, &request, false, false, false);
        let mut hits = [
            flights.scheduled_impact(at(1), 2, ScheduleAt::Time(at(50))),
            flights.scheduled_impact(at(1), 3, ScheduleAt::Time(at(20))),
            flights.scheduled_impact(at(1), 2, ScheduleAt::Time(at(40))),
        ];
        hits[1].launch_miss = crate::spell::CAST_MISS_DODGE;
        assign_threat(hits.iter_mut(), &[(2, 5), (4, 1)], true, |at| at);
        assert!(hits[0].threat_targets.is_none());
        assert!(hits[1].threat_targets.is_none());
        let threats = hits[2].threat_targets.as_ref().unwrap();
        assert_eq!(threats.len(), 1);
        assert_eq!((threats[0].unit, threats[0].mask), (2, 5));
    }

    #[test]
    fn the_first_arrival_carries_table_threat_once_even_when_it_missed() {
        let at = Timestamp::from_micros_since_unix_epoch;
        let spell = Spell::blank(2061, "Flash Heal");
        let request = CastRequest::new(1, spell.spell_id, 60, 2);
        let flights = SpellFlights::new(&spell, &request, false, false, false);
        let mut hits = [
            flights.scheduled_impact(at(1), 2, ScheduleAt::Time(at(50))),
            flights.scheduled_impact(at(1), 3, ScheduleAt::Time(at(20))),
        ];
        hits[1].launch_miss = crate::spell::CAST_MISS_DODGE;
        assign_threat(hits.iter_mut(), &[(2, 5)], false, |at| at);
        assert!(hits[0].threat_targets.is_none());
        let threats = hits[1].threat_targets.as_ref().unwrap();
        assert_eq!(threats.len(), 1);
        assert_eq!((threats[0].unit, threats[0].mask), (2, 5));
    }

    #[test]
    fn power_burn_and_launch_damage_share_one_block_and_one_partial_resist() {
        let at = Timestamp::from_micros_since_unix_epoch(12);
        let spell = Spell::blank(17631, "Wail of Souls");
        let request = CastRequest::new(1, spell.spell_id, 60, 2);
        let flights = SpellFlights::new(&spell, &request, false, false, false);
        let mut missile = flights.scheduled_impact(at, 2, ScheduleAt::Time(at));
        missile.store_launch_damage(
            7,
            MitigationRoll {
                block_value: 10,
                quarters: 1,
                dither: 0,
            },
        );
        assert_eq!((missile.after_resist, missile.blocked), (0, 7));
        missile.mitigate_combined_damage(15);
        assert_eq!(
            (missile.after_resist, missile.blocked, missile.resisted),
            (9, 10, 3)
        );
    }

    #[test]
    fn a_follow_up_missile_keeps_the_loop_guard_across_reducers() {
        let at = Timestamp::from_micros_since_unix_epoch(12);
        let spell = Spell::blank(16783, "Shadow Bolt");
        let request = CastRequest::new(1, spell.spell_id, 60, 2);
        let flights = SpellFlights::new(&spell, &request, true, false, false);
        let launch = || flights.scheduled_impact(at, 2, ScheduleAt::Time(at));
        assert!(!launch().suppress_follow_up);
        let guard = FollowUpInProgress::enter(at).unwrap();
        let missile = launch();
        drop(guard);
        assert!(missile.suppress_follow_up);
        let later = Timestamp::from_micros_since_unix_epoch(24);
        let _guard = FollowUpInProgress::enter(later).unwrap();
        assert!(FollowUpInProgress::enter(later).is_none());
    }

    #[test]
    fn proc_missile_spares_the_raising_spell_after_the_cast_stack_unwinds() {
        let at = Timestamp::from_micros_since_unix_epoch(12);
        let spell = Spell::blank(16783, "Shadow Bolt");
        let request = CastRequest::new(1, spell.spell_id, 60, 2);
        let flights = SpellFlights::new(&spell, &request, true, true, false);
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
