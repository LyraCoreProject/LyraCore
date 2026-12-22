use lyracore_shared::spell::taxonomy::{
    CAST_FLAG_DISCOUNT_POWER_ON_MISS, CAST_FLAG_RANGED_AUTO_REPEAT, E_DISENCHANT, E_DISMISS_PET,
    E_DISPEL, E_ENCHANT_ITEM, T_AREA_ENEMY_AT_CASTER, T_CONE_ENEMY,
};
use lyracore_shared::spell_custom as custom;
use spacetimedb::{log, ReducerContext, Table, TimeDuration, Timestamp};

pub(crate) use super::cooldown::{
    record_spell_cooldown, start_global_cooldown, start_spell_cooldown,
};
use super::depth::TriggerLink;
use super::impact::SpellFlights;
use super::targeting::{
    affected_target_cap, aura_apply_amount, helps_units, CappedPicks, EffectHit,
};
use crate::combat::AttackOutcome;
use crate::geometry::{distance_3d, is_behind};
use crate::spell::tables::{
    SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT, SPELL_ATTR_EX3_ONLY_ON_PLAYER,
    SPELL_ATTR_EX_FAILURE_BREAKS_STEALTH, SPELL_ATTR_EX_NO_THREAT, SPELL_ATTR_ONLY_INDOORS,
    SPELL_ATTR_ONLY_OUTDOORS,
};
use crate::{game_creature_template, game_world_entity, WorldEntity};

use crate::{game_item_instance, game_item_template, game_spell_reagent, game_spell_tool};

use crate::spell::{
    apply_effect, aura_apply, break_channel, cost_gate_blocks, cost_refusal_reason, effect_amount,
    faction_target_violation, ground_area, is_stealthed, level_gate_blocks, recipe_reagents,
    select_targets, CastGateRefusal, CastHandle, CastRefusalKind, CastRefusalReason, CastStart,
    FormRefusal, ItemGrantOutcome, Selection, SpellCastEventKind, A_FLAG, A_MOUNTED,
    CAST_FLAG_COMBO_FINISHER, CAST_FLAG_INCAP_OPENER, CAST_FLAG_REQ_BEHIND, CAST_FLAG_REQ_DAGGER,
    CAST_FLAG_REQ_OVERPOWER, CAST_FLAG_REQ_REVENGE, CAST_FLAG_REQ_STEALTH, CAST_FLAG_WEAPON_PROCS,
    E_BLINK, E_CREATE_ITEM, E_DAMAGE, E_DISTRACT, E_DUEL, E_ENCHANT_ITEM_TEMPORARY,
    E_FINISHER_DAMAGE, E_INTERRUPT, E_NEXT_SWING, E_PICKPOCKET, E_SCRIPTED, E_SUMMON_GUARDIANS,
    E_SUMMON_HOSTILE, E_TAME_CREATURE, E_WEAPON_STRIKE, HUMANOID_TYPE, KIND_AURA_BIT,
    SPELLMOD_OP_CASTING_TIME, SPELL_ATTR_PASSIVE, SPELL_ATTR_USES_RANGED_SLOT, T_AREA_ALLY,
    T_AREA_ENEMY, T_AREA_NOT_HOSTILE, T_CASTER_PET, T_CHAIN_ALLY, T_CHAIN_ENEMY, T_GROUND_AREA,
    T_GROUND_AREA_AT_CASTER, T_GROUND_AREA_AT_TARGET_POSITION, T_PARTY_AREA, T_RAID_AREA,
    T_TARGET_ALLY, T_TARGET_ANY, T_TARGET_ENEMY, T_TARGET_GROUP_CLASS, T_TARGET_SUBGROUP,
};
use crate::{
    game_aura, game_global_cooldown, game_pending_cast, game_school_lockout, game_spell,
    game_spell_effect, game_spell_follow_up, PendingCast, Spell, SpellCastEvent, SpellEffect,
};

use crate::script_binding::game_script;

/// One cast as its caller asked for it. A timed cast stores it as a [`PendingCast`].
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CastRequest {
    pub extras: Option<crate::native::spell::CastExtras>,
    pub caster_guid: u64,
    pub spell_id: u32,
    pub level: u8,
    pub target_guid: u64,
    pub client_initiated: bool,
    /// Distinguish TARGET_FLAG_UNIT naming oneself from an empty mask.
    pub explicit_self: bool,
    pub dest: Option<(f32, f32, f32)>,
    pub item_target: Option<u64>,
    /// The battleground stores this separately and performs its own range and lock checks.
    pub battleground_object: Option<u64>,
    /// The item that started the cast; its spell charges decide what the cast takes from it.
    pub cast_item: Option<u64>,
    pub cooldown_category: Option<u32>,
    /// A creature's Spell List cast: its pass's due time in Unix milliseconds, the cast's clock.
    pub list_pass_ms: Option<u64>,
    /// An instant custom cast can launch from the Aura holder but credit its damage to the Aura caster.
    pub original_caster: Option<u64>,
    /// The `game_quest_reward_spell` row that this cast pays when it reaches the Character.
    pub quest_reward: Option<u64>,
}

impl CastRequest {
    pub(crate) fn new(caster_guid: u64, spell_id: u32, level: u8, target_guid: u64) -> Self {
        Self {
            caster_guid,
            spell_id,
            level,
            target_guid,
            client_initiated: false,
            explicit_self: false,
            extras: None,
            dest: None,
            item_target: None,
            battleground_object: None,
            cast_item: None,
            cooldown_category: None,
            list_pass_ms: None,
            original_caster: None,
            quest_reward: None,
        }
    }

    /// The time the cooldown and lockout Gates read; docs/schema.md#creature-spell-lists.
    fn clock(&self, ctx: &ReducerContext) -> Timestamp {
        self.list_pass_ms
            .and_then(|ms| i64::try_from(ms.saturating_mul(1_000)).ok())
            .map_or(
                crate::time::now(ctx),
                Timestamp::from_micros_since_unix_epoch,
            )
    }

    fn owned_cast_item(&self, ctx: &ReducerContext) -> Option<crate::ItemInstance> {
        self.cast_item
            .and_then(|guid| ctx.db.game_item_instance().guid().find(guid))
            .filter(|item| item.owner_guid == self.caster_guid)
    }

    fn is_item_cast(&self) -> bool {
        self.cast_item.is_some() || self.cooldown_category.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CastPhase {
    Start,
    Completion,
    /// A Trigger Child Cast, resolved at once inside its parent's effects.
    Trigger,
}

fn resets_melee(phase: CastPhase, interrupt_flags: u32, attributes_ex_2: u32) -> bool {
    // Spell::IsMeleeAttackResetSpell tests the interrupt bit even for instant spells.
    const INTERRUPT_COMBAT: u32 = 0x08;
    phase != CastPhase::Trigger
        && interrupt_flags & INTERRUPT_COMBAT != 0
        && attributes_ex_2 & super::cooldown::DO_NOT_RESET_COMBAT_TIMERS == 0
}

/// A `Spell` row and its effects in cast order.
pub(crate) struct LoadedSpell {
    pub header: Spell,
    pub effects: Vec<SpellEffect>,
}

pub(crate) enum MeleeLaunch {
    WeaponStrike,
    Resolved,
}

impl LoadedSpell {
    // SpellEntry.h:887. The importer retains aura and mixed effect rows.
    pub(crate) fn creature_melee_spell(&self, guid: u64) -> bool {
        lyracore_shared::guid::is_unit(guid) && self.header.attributes & 0x404 != 0
    }

    pub(crate) fn uses_strike_damage(&self) -> bool {
        queues_next_swing(&self.effects)
    }

    // Unit.cpp:2250–2257. Bind to the current victim and recheck power and
    // targets as at cast completion, without restarting the prepare GCD.
    pub(crate) fn finish_melee_spell(
        &self,
        ctx: &ReducerContext,
        caster: &WorldEntity,
        victim: u64,
    ) -> Result<MeleeLaunch, CastGateRefusal> {
        let request = CastRequest::new(
            caster.guid,
            self.header.spell_id,
            caster.level as u8,
            victim,
        );
        if self.uses_strike_damage() {
            // Spell.cpp:3647–3672. Even weapon strikes recheck the current
            // victim and caster at launch. The swing owns payment and damage.
            check_cast_gates(
                ctx,
                caster,
                self,
                &request,
                GateRun::Resolve(CastPhase::Completion),
            )?;
            return Ok(MeleeLaunch::WeaponStrike);
        }
        resolve_loaded_cast(
            ctx,
            &request,
            self,
            CastPhase::Completion,
            crate::time::now(ctx),
        )?;
        Ok(MeleeLaunch::Resolved)
    }

    fn dummy_adds_destination(&self) -> bool {
        use lyracore_shared::spell::taxonomy::admission::DUMMY_CASTER_DEST;
        self.header.admission_flags & DUMMY_CASTER_DEST != 0
            // Older imports omit the implicit pair on the final Judgement dummy.
            || (super::judgement::is_judgement_of_righteousness(&self.header)
                && self.effects.iter().any(|e| e.kind == E_SCRIPTED && e.effect_index == 2))
    }

    pub(crate) fn load(ctx: &ReducerContext, spell_id: u32) -> Result<Self, String> {
        let header = ctx
            .db
            .game_spell()
            .spell_id()
            .find(spell_id)
            .ok_or_else(|| format!("unknown spell {spell_id}"))?;
        let mut effects: Vec<SpellEffect> = ctx
            .db
            .game_spell_effect()
            .by_spell()
            .filter(&spell_id)
            .collect();
        // Interrupts must read the pending cast school before damage effects can clear the cast.
        effects.sort_by_key(|e| (e.kind != E_INTERRUPT, e.effect_index));
        Ok(Self { header, effects })
    }
}

/// Resolves a cast now, skipping its cast time.
pub(crate) fn resolve_cast(
    ctx: &ReducerContext,
    request: &CastRequest,
) -> Result<(), CastGateRefusal> {
    let spell = LoadedSpell::load(ctx, request.spell_id)?;
    resolve_loaded_cast(
        ctx,
        request,
        &spell,
        CastPhase::Start,
        crate::time::now(ctx),
    )
}

/// Resolves a Trigger Child Cast.
pub(crate) fn resolve_trigger_cast(
    ctx: &ReducerContext,
    request: &CastRequest,
) -> Result<(), CastGateRefusal> {
    let spell = LoadedSpell::load(ctx, request.spell_id)?;
    let result = resolve_loaded_cast(
        ctx,
        request,
        &spell,
        CastPhase::Trigger,
        crate::time::now(ctx),
    );
    if let Some((caster, spell, reason)) = trigger_child_failure(request, &result) {
        crate::native::summon::cast_refused(ctx, caster, spell, reason);
    }
    result
}

// SendCastResult suppresses triggered success only. The child has no bar to interrupt.
fn trigger_child_failure(
    request: &CastRequest,
    result: &Result<(), CastGateRefusal>,
) -> Option<(u64, u32, CastRefusalReason)> {
    let refusal = result.as_ref().err()?;
    Some((request.caster_guid, request.spell_id, refusal.reason))
}

#[test]
fn a_refused_trigger_reports_the_child_spell_to_its_caster_only() {
    let child = CastRequest::new(7, 42, 60, 9);
    assert_eq!(trigger_child_failure(&child, &Ok(())), None);
    for reason in [
        CastRefusalReason::BadTargets,
        CastRefusalReason::MissingReagent,
    ] {
        let result = Err(CastGateRefusal::other(reason, "refused"));
        assert_eq!(
            trigger_child_failure(&child, &result),
            Some((7, 42, reason))
        );
    }
}

fn report_missing_reagent(ctx: &ReducerContext, request: &CastRequest, refusal: &CastGateRefusal) {
    // MissingReagent maps to SPELL_FAILED_ITEM_NOT_READY. A trigger has no cast bar to interrupt.
    if refusal.reason == CastRefusalReason::MissingReagent {
        crate::native::summon::cast_refused(
            ctx,
            request.caster_guid,
            request.spell_id,
            refusal.reason,
        );
    }
}

/// Resolves a timed cast that came due; `began_at` is when it began and fixed its cast time.
pub(crate) fn complete_cast(
    ctx: &ReducerContext,
    request: &CastRequest,
    began_at: Timestamp,
    scheduled_id: u64,
) -> Result<(), CastGateRefusal> {
    // A caster gone at completion refuses with the live-entity message, before the spell lookup.
    let caster = crate::helpers::live_entity(ctx, request.caster_guid)?;
    let spell = LoadedSpell::load(ctx, request.spell_id)?;
    // Spell.cpp:3619–3629. Only a lost unit pointer cancels before CheckPower.
    // A corpse still on the map proceeds through the normal completion gates.
    use lyracore_shared::guid;
    let target = request.target_guid;
    if guid::is_unit(caster.guid)
        && spell.header.selects_unit()
        && target != 0
        && target != caster.guid
        && (guid::high(target) == 0 || guid::is_unit(target))
        && request.item_target.is_none()
        && request.battleground_object.is_none()
    {
        let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(target)
            .filter(|unit| {
                crate::helpers::in_same_partition(unit, caster.map_id, caster.instance_id)
            })
        else {
            crate::spell::control::cancel_preparation_global(ctx, caster.guid, scheduled_id);
            return Err(CastGateRefusal::other(
                CastRefusalReason::Interrupted,
                "the cast lost its unit target",
            ));
        };
        // Spell.cpp:3631–3641 and Unit.cpp:2780. SetInFront changes only
        // orientation. Do not stop a spline or switch the AI's melee victim.
        let from = crate::world::position(ctx, &caster);
        let to = crate::world::position(ctx, &unit);
        let angle = (to.y - from.y)
            .atan2(to.x - from.x)
            .rem_euclid(std::f32::consts::TAU);
        return crate::world::Position::with_cast_turn(ctx, caster, angle, |_| {
            resolve_loaded_cast(ctx, request, &spell, CastPhase::Completion, began_at)
        });
    }
    resolve_loaded_cast(ctx, request, &spell, CastPhase::Completion, began_at)
}

fn resolve_loaded_cast(
    ctx: &ReducerContext,
    request: &CastRequest,
    spell: &LoadedSpell,
    phase: CastPhase,
    began_at: Timestamp,
) -> Result<(), CastGateRefusal> {
    crate::pass::run(ctx, || {
        resolve_in_pass(ctx, request, spell, phase, began_at)
    })
}

fn resolve_in_pass(
    ctx: &ReducerContext,
    request: &CastRequest,
    spell: &LoadedSpell,
    phase: CastPhase,
    began_at: Timestamp,
) -> Result<(), CastGateRefusal> {
    let CastRequest {
        caster_guid,
        spell_id,
        ..
    } = *request;
    let link = TriggerLink::enter(ctx.timestamp, spell_id, false, 0)?;

    let mut caster = crate::helpers::live_entity(ctx, caster_guid)
        .map_err(|_| format!("caster {caster_guid} not in world"))?;

    let directed = crate::spell::dispel::directed(ctx, &caster, request.target_guid, spell);
    let spell = directed.as_ref().unwrap_or(spell);
    let (hdr, effects) = (&spell.header, spell.effects.as_slice());
    if phase != CastPhase::Completion {
        prepare_tonk_console(ctx, &caster, spell_id);
    }
    check_cast_gates(ctx, &caster, spell, request, GateRun::Resolve(phase))?;
    let queued = queues_next_swing(effects);
    let pays_cost = caster.pays_cost_in(hdr.power_type) && !request.is_item_cast() && !queued;
    let reagents = CastReagents::of(ctx, &caster, request, CastOrigin::Direct(phase));
    let cast_item = request
        .cast_item
        .filter(|_| !reagents.include_cast_item)
        .map(|item_guid| (item_guid, crate::items::cast_item_use_of(ctx, item_guid)));
    let used_up_item = cast_item
        .filter(|(_, item_use)| *item_use == crate::items::CastItemUse::UseUp)
        // Spell::TakeCastItem runs after immediate products are stored. Only
        // delayed effects can use a slot vacated at launch (Spell.cpp 3757, 3878).
        .filter(|_| {
            effects.iter().any(|e| e.kind == E_CREATE_ITEM)
                && delayed_effects(
                    hdr.speed_yps,
                    super::impact::batches(
                        ctx,
                        spell,
                        caster_guid,
                        CastOrigin::Direct(phase).is_triggered_for_launch(),
                    ),
                )
        })
        .map(|(item_guid, _)| item_guid);
    // Read the launch modifiers and casting item before effects or reagents can consume them.
    // A queued strike starts its cooldown at the swing.
    let source = request.owned_cast_item(ctx);
    let recovery = (caster.is_player() && !queued).then(|| {
        super::cooldown::recovery(
            ctx,
            &caster,
            hdr,
            request.cooldown_category,
            source.as_ref().map(|item| item.entry),
        )
    });
    let _item_values =
        crate::native::inventory::spell_values(ctx, request.caster_guid, request.item_target);
    let settled = settle_cast(ctx, spell, request, CastOrigin::Direct(phase))?;
    let mut craft = take_reagents(ctx, &caster, spell_id, effects, &reagents, used_up_item)?;
    if phase == CastPhase::Start {
        start_global_cooldown(ctx, &caster, hdr, request.clock(ctx));
    }
    // SpellCaster::MoveChannelledSpellWithCastTime replaces an existing
    // channel of this spell only after successful completion checks.
    if phase == CastPhase::Completion
        && hdr.channelled()
        && lyracore_shared::guid::is_unit(caster_guid)
        && crate::spell::control::channel_spell_ids(ctx, caster_guid).contains(&spell_id)
    {
        crate::spell::control::end_channel(ctx, caster_guid, spell_id);
    }
    let plan_takes_cast_item = craft
        .as_ref()
        .is_some_and(|craft| craft.used_up_item.is_some());
    // The GO precedes the cost, dismount and effect packets, so the client releases its cast slot.
    let mut launched = launch_cast(
        settled,
        &caster,
        request,
        craft.as_mut().filter(|_| !reagents.items.is_empty()),
        reagents.include_cast_item,
    );
    if let Some(timer) = &recovery {
        launched.row.cooldown_ms = timer.client_ms();
    }
    // A queued strike takes its modifiers at the swing, after it rolls all its targets.
    let modifier_charges = (!queued).then(|| {
        let charges = crate::spell::ModifierCharges::used_by(ctx, &caster, hdr, || {
            crate::spell::ModifiedCast {
                began_at,
                pays_cost,
                rolls_crit: launched.targets.reads_crit_modifier(),
            }
        });
        charges.reserve(&link);
        charges
    });
    // Charge the live row, so the cost write keeps whatever the target pass wrote.
    if let Ok(live) = crate::helpers::live_entity(ctx, caster_guid) {
        caster = live;
    }

    let player_cast = caster.is_player();
    // Flush the cost before effects so self-heals read the charged caster row.
    if pays_cost {
        let cost = crate::spell::spell_cost(ctx, &caster, hdr);
        if cost > 0 {
            charge_spell_cost(ctx, &mut caster, hdr, cost);
            launched.targets.paid_cost = cost;
            caster.update(ctx);
        }
    }

    let untriggered = phase != CastPhase::Trigger;
    // Dismount after charging power so the stale caster cannot overwrite the Mount Projection.
    if untriggered
        && player_cast
        && super::rules::needs_dismount(hdr.attributes)
        && !effects.iter().any(|e| e.kind == A_MOUNTED)
    {
        crate::mount::dismount(ctx, caster_guid);
    }

    // A cast with a cast time ended them at its start.
    if phase == CastPhase::Start {
        crate::spell::control::break_auras_on_action(ctx, caster_guid, hdr);
    }
    if untriggered {
        crate::spell::control::break_auras_on_cast_completion(ctx, caster_guid, hdr);
    }

    let target_guid = launched.row.target_guid;
    let target_miss = launched.row.miss_info;
    // Spell::DoSpellHitOnUnit calls AttackedBy before applying even a lethal hit.
    // Batched hits and missiles run this step on arrival instead.
    let immediate_hit = player_cast
        && !delayed_effects(hdr.speed_yps, launched.batching)
        && target_miss == crate::spell::CAST_MISS_NONE;
    if immediate_hit {
        retaliate_on_arrival(ctx, spell, caster_guid, target_guid, target_miss);
    }
    // A trap can damage the preparing caster inside Activate Object (86)
    // as well as Open Lock (33). The pending scheduler row is already gone.
    let interruptible = untriggered
        && hdr.cast_damage_response() == crate::spell::tables::DamageResponse::Cancelled
        && spell.effects.iter().any(|effect| {
            effect.kind == lyracore_shared::spell::taxonomy::E_OPEN_LOCK
                || (effect.kind == E_SCRIPTED && effect.p1 == 86)
        });
    if interruptible {
        TriggerLink::set_opening(Some((
            caster_guid,
            request.extras.as_ref().and_then(|e| e.requested_spell),
        )));
    }
    let impact_pending = run_spell_effects(
        ctx,
        spell,
        request,
        CastOrigin::Direct(phase),
        craft,
        launched,
        source.map(|item| item.entry),
    );
    if interruptible {
        TriggerLink::set_opening(None);
    }
    if let Some(charges) = modifier_charges {
        link.reserve_modifiers(Vec::new());
        charges.spend(ctx);
    }

    // vmangos Spell::TakeCastItem runs after SMSG_SPELL_GO and the effects.
    if let Some((item_guid, item_use)) = cast_item.filter(|_| !plan_takes_cast_item) {
        crate::items::take_cast_item(ctx, item_guid, item_use);
    }

    // Weapon strikes have their own ranged impact schedule. Misses use SpellFlights.
    let strike_pending = is_ranged_weapon_strike(hdr, effects)
        && hdr.speed_yps > 0.0
        && target_miss == crate::spell::CAST_MISS_NONE;
    if player_cast && !immediate_hit && !impact_pending && !strike_pending {
        retaliate_on_arrival(ctx, spell, caster_guid, target_guid, target_miss);
    }

    // A cooldown reset must leave its own newly started timer intact.
    if let Some(recovery) = recovery {
        recovery.start(ctx, caster_guid, spell_id);
    }

    // Spell::cast restarts the hands after immediate effects, before projectile impact.
    if resets_melee(phase, hdr.interrupt_flags, hdr.attributes_ex_2) {
        crate::combat::swing_clock::reset_after_cast(ctx, caster_guid);
    }

    crate::hooks::fire_on_cast_resolved(
        ctx,
        &crate::hooks::CastResolvedPayload {
            caster_guid,
            spell_id,
            target_guid,
        },
    );
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) enum CastOrigin {
    Direct(CastPhase),
    Triggered,
    /// A Proc or periodic trigger of an Aura; `source_spell` is the Aura's spell, and
    /// `raising_spell` the Spell whose hit raised a Proc Trigger, zero for none.
    AuraTriggered {
        source_spell: u32,
        raising_spell: u32,
        /// vmangos `m_triggeredByAuraBasePoints`: only its Judgement of Light heal script adds it.
        added_points: i32,
    },
    DeadCreatureCallbackTriggered,
    ChanceOnHit,
    /// A Triggered Cast that sends no cast packet.
    Unseen,
    /// A Hunter Trap's spell, which its owner casts with the trap as vmangos's original caster.
    Trap,
}

impl CastOrigin {
    fn is_triggered(self) -> bool {
        matches!(
            self,
            Self::Triggered
                | Self::AuraTriggered { .. }
                | Self::DeadCreatureCallbackTriggered
                | Self::ChanceOnHit
                | Self::Unseen
                | Self::Trap
        )
    }

    /// vmangos `Spell::m_IsTriggeredSpell`: a Triggered Cast or a Trigger Child Cast.
    fn is_triggered_for_launch(self) -> bool {
        self.is_triggered() || matches!(self, Self::Direct(CastPhase::Trigger))
    }

    fn added_points(self, effect_index: u8) -> i32 {
        match self {
            Self::AuraTriggered { added_points, .. } if effect_index == 0 => added_points,
            _ => 0,
        }
    }

    /// Whether the cast's hits raise no procs, as a Triggered Cast's hits; a trap's that can
    /// trigger raise them as a Spell's do.
    fn hits_as_triggered(self, hdr: &Spell) -> bool {
        self.is_triggered() && !(matches!(self, Self::Trap) && self.can_trigger(hdr))
    }

    // vmangos Spell::IsNeedSendToClient gates SMSG_SPELL_GO and the execute log.
    pub(crate) fn sends_launch(self, hdr: &Spell) -> bool {
        match self {
            Self::Unseen => false,
            _ if self.is_triggered_for_launch() => {
                hdr.visual_id != 0 || hdr.channelled() || hdr.speed_yps > 0.0
            }
            _ => true,
        }
    }

    // Eligibility for trap damage and activation.
    fn can_trigger(self, hdr: &Spell) -> bool {
        match self {
            Self::AuraTriggered { .. } => false,
            Self::ChanceOnHit => hdr.negative(),
            Self::Trap => crate::spell::proc::trap_cast_can_trigger(hdr),
            _ => true,
        }
    }

    /// vmangos `Spell::IsTriggeredByProc`: an Aura with proc flags fired a spell that is not
    /// marked NOT_A_PROC. A flying Spell is not one: vmangos `DoSpellHitOnUnit` starts combat for
    /// it on impact.
    fn raised_by_proc(self, ctx: &ReducerContext, hdr: &Spell) -> bool {
        let Self::AuraTriggered { source_spell, .. } = self else {
            return false;
        };
        hdr.attributes_ex_3 & crate::spell::tables::SPELL_ATTR_EX3_NOT_A_PROC == 0
            && hdr.speed_yps <= 0.0
            && ctx
                .db
                .game_spell()
                .spell_id()
                .find(source_spell)
                .is_some_and(|source| source.proc_flags != 0)
    }

    fn raising_spell(self) -> u32 {
        match self {
            Self::AuraTriggered { raising_spell, .. } => raising_spell,
            _ => 0,
        }
    }

    /// vmangos `Spell::CheckCast` lets a dead caster cast a triggered spell without a triggering
    /// Aura, as a trap's owner does; its effects on the caster, such as a Ground Area, land.
    fn allows_dead_self(self) -> bool {
        matches!(self, Self::DeadCreatureCallbackTriggered | Self::Trap)
    }

    fn is_completion(self) -> bool {
        matches!(self, Self::Direct(CastPhase::Completion))
    }
}

const SPELL_ATTR_EX2_DONT_BLOCK_MANA_REGEN: u32 = 0x0200_0000;

/// vmangos Spell::TakePower starts the five-second rule only for qualifying mana payments.
pub(crate) fn charge_spell_cost(
    ctx: &ReducerContext,
    caster: &mut WorldEntity,
    hdr: &Spell,
    cost: u32,
) {
    caster.spend_power(hdr.power_type, cost);
    if cost > 0
        && hdr.power_type == lyracore_shared::packing::power_type::MANA
        && hdr.attributes_ex_2 & SPELL_ATTR_EX2_DONT_BLOCK_MANA_REGEN == 0
    {
        let now_ms = crate::time::now_ms(ctx);
        caster.mana_regen_paused_until_ms = now_ms + 5000;
        caster.mana_regen_channel = if hdr.channelled() { hdr.spell_id } else { 0 };
    }
}

/// vmangos `Spell::DoAllEffectOnTarget`: the paid cost a SPELL_ATTR_EX_DISCOUNT_POWER_ON_MISS
/// Spell gives back for a target's `CAST_MISS_*` code, 82% rounded to nearest.
fn avoided_cost_refund(hdr: &Spell, cost: u32, miss: u8) -> u32 {
    use crate::spell::{
        CAST_MISS_DODGE, CAST_MISS_IMMUNE, CAST_MISS_IMMUNE2, CAST_MISS_MISS, CAST_MISS_PARRY,
    };
    use lyracore_shared::packing::power_type::{ENERGY, RAGE};
    let refunds = hdr.cast_flags & CAST_FLAG_DISCOUNT_POWER_ON_MISS != 0
        && match hdr.power_type {
            ENERGY => matches!(
                miss,
                CAST_MISS_MISS
                    | CAST_MISS_DODGE
                    | CAST_MISS_PARRY
                    | CAST_MISS_IMMUNE
                    | CAST_MISS_IMMUNE2
            ),
            RAGE => matches!(miss, CAST_MISS_DODGE | CAST_MISS_PARRY),
            _ => false,
        };
    if refunds {
        // vmangos lroundf(m_powerCost * 0.82f): single precision, halves away from zero.
        (cost as f32 * 0.82_f32).round() as u32
    } else {
        0
    }
}

/// Gives the caster back part of the cost it paid when the cast's target avoided it.
pub(crate) fn refund_avoided_cost(
    ctx: &ReducerContext,
    caster_guid: u64,
    hdr: &Spell,
    paid_cost: u32,
    miss: u8,
) {
    let refund = avoided_cost_refund(hdr, paid_cost, miss);
    if refund == 0 {
        return;
    }
    if let Some(mut caster) = ctx.db.game_world_entity().guid().find(caster_guid) {
        caster.gain_power(hdr.power_type, refund);
        caster.update(ctx);
    }
}

// Queuing emits no GO, which would release the client ability before its swing fires.
fn queues_next_swing(effects: &[SpellEffect]) -> bool {
    effects.iter().any(|e| e.kind == E_NEXT_SWING)
}

fn remember_hit_target(
    ordered: &mut Vec<u64>,
    seen: &mut std::collections::HashSet<u64>,
    guid: u64,
) {
    if guid != 0 && seen.insert(guid) {
        ordered.push(guid);
    }
}

/// Spell::DoAllEffectOnTarget credits the cast once per hit unit before SpellHit.
pub(super) fn on_unit_hit(ctx: &ReducerContext, caster: u64, target: u64, spell: &LoadedSpell) {
    let hdr = &spell.header;
    if !hdr.channelled() && hdr.cast_flags & CAST_FLAG_RANGED_AUTO_REPEAT == 0 {
        crate::quest::on_creature_spell_hit(ctx, caster, target, hdr.spell_id);
    }
    crate::creatures::tick::critter::spell_hit(ctx, caster, target, hdr, &spell.effects);
    if hdr.spell_id == 10101 {
        crate::encounter::dungeons::dire_maul::knock_away(ctx, caster, target);
    }
    crate::creatures::eventai_on_spell_hit(
        ctx,
        caster,
        target,
        hdr.spell_id,
        u32::from(hdr.school_mask),
    );
}

// Each landed target, in first-landing order, with the mask of the effect indexes that reached it.
fn remember_landed_effect(landed: &mut Vec<(u64, u8)>, guid: u64, effect_index: u8) {
    let bit = 1 << effect_index;
    match landed
        .iter_mut()
        .find(|(landed_guid, _)| *landed_guid == guid)
    {
        Some((_, mask)) => *mask |= bit,
        None if guid != 0 => landed.push((guid, bit)),
        None => {}
    }
}

fn delayed_effects(speed_yps: f32, batching: bool) -> bool {
    batching || speed_yps > 0.0
}

#[test]
fn only_delayed_effects_can_reuse_the_spent_cast_item_slot() {
    for (speed, batch, expected) in [(0.0, false, false), (0.0, true, true), (12.0, false, true)] {
        assert_eq!(delayed_effects(speed, batch), expected);
    }
}

/// A craft's storage plan, and the cast item it uses up through the plan or, if dropped, directly.
struct Craft {
    launch: Option<crate::native::spell::PreparedGo>,
    plan: crate::items::ItemStoragePlan,
    used_up_item: Option<u64>,
}

/// The items a player's cast must carry and gives up, as vmangos `Spell::CheckItems` and
/// `Spell::TakeReagents` count them.
struct CastReagents {
    tools: [u32; 2],
    items: Vec<(u32, u32)>,
    /// The cast item is one of the reagents, so it goes with them and not on its own.
    include_cast_item: bool,
}

impl CastReagents {
    fn of(
        ctx: &ReducerContext,
        caster: &WorldEntity,
        request: &CastRequest,
        origin: CastOrigin,
    ) -> Self {
        let mut reagents = Self {
            tools: [0, 0],
            items: Vec::new(),
            include_cast_item: false,
        };
        if !caster.is_player()
            || reagents_are_paid_elsewhere(
                origin,
                || {
                    request
                        .item_target
                        .and_then(|guid| ctx.db.game_item_instance().guid().find(guid))
                        .is_some_and(|item| item.owner_guid != caster.guid)
                },
                |source| has_first_reagent(ctx, source),
            )
        {
            return reagents;
        }
        reagents.tools = spell_tools(ctx, request.spell_id);
        reagents.items = recipe_reagents(ctx, request.spell_id);
        let cast_item = request
            .cast_item
            .filter(|_| !reagents.items.is_empty())
            .and_then(|item_guid| ctx.db.game_item_instance().guid().find(item_guid));
        if let Some(item) = cast_item {
            if let Some((_, count)) = reagents.items.iter_mut().find(|(e, _)| *e == item.entry) {
                reagents.include_cast_item = true;
                // vmangos takes one extra when the count is above one and the cast item is used up.
                if *count > 1
                    && crate::items::cast_item_use_of(ctx, item.guid)
                        == crate::items::CastItemUse::UseUp
                {
                    *count += 1;
                }
            }
        }
        reagents
    }

    fn check(
        &self,
        ctx: &ReducerContext,
        caster: &WorldEntity,
        spell_id: u32,
    ) -> Result<(), CastGateRefusal> {
        if !self.items.is_empty() {
            let mut plan = crate::items::ItemStoragePlan::read(ctx, caster.guid);
            self.take_from(ctx, &mut plan)
                .map_err(|refusal| self.missing(spell_id, refusal))?;
        }
        check_tools(self.tools, |entry| {
            crate::items::item_count(ctx, caster.guid, entry) > 0
        })
    }

    fn missing(&self, spell_id: u32, refusal: crate::actor::ActionRefusal) -> CastGateRefusal {
        CastGateRefusal::other(
            CastRefusalReason::MissingReagent,
            format!(
                "spell {spell_id} needs reagents {:?}: {}",
                self.items,
                String::from(refusal)
            ),
        )
    }

    fn take_from(
        &self,
        ctx: &ReducerContext,
        plan: &mut crate::items::ItemStoragePlan,
    ) -> Result<(), crate::actor::ActionRefusal> {
        self.items
            .iter()
            .try_for_each(|&(entry, count)| plan.consume_untraded(ctx, entry, count))
    }
}

fn spell_tools(ctx: &ReducerContext, spell_id: u32) -> [u32; 2] {
    ctx.db
        .game_spell_tool()
        .spell_id()
        .find(spell_id)
        .map_or([0, 0], |row| [row.first_item, row.second_item])
}

/// Short native routes such as fishing do not run the ordinary spell gates.
pub(crate) fn check_spell_tools(
    ctx: &ReducerContext,
    caster: u64,
    spell: u32,
) -> Result<(), CastGateRefusal> {
    check_tools(spell_tools(ctx, spell), |entry| {
        crate::items::item_count(ctx, caster, entry) > 0
    })
}

fn check_tools(tools: [u32; 2], carried: impl Fn(u32) -> bool) -> Result<(), CastGateRefusal> {
    for entry in tools {
        if entry != 0 && !carried(entry) {
            return Err(CastGateRefusal::other(
                CastRefusalReason::ItemGone,
                format!("missing spell tool {entry}"),
            ));
        }
    }
    Ok(())
}

/// vmangos `Spell::IgnoreItemRequirements`; CONTEXT.md "Triggered Cast" says whose reagents pay.
fn reagents_are_paid_elsewhere(
    origin: CastOrigin,
    targets_another_owners_item: impl FnOnce() -> bool,
    source_has_reagent: impl FnOnce(u32) -> bool,
) -> bool {
    if !origin.is_triggered_for_launch() || targets_another_owners_item() {
        return false;
    }
    match origin {
        CastOrigin::AuraTriggered { source_spell, .. } => source_has_reagent(source_spell),
        _ => true,
    }
}

fn has_first_reagent(ctx: &ReducerContext, spell_id: u32) -> bool {
    ctx.db
        .game_spell_reagent()
        .by_spell()
        .filter(&spell_id)
        .any(|reagent| reagent.id & 7 == 0)
}

pub(crate) enum TradeEnchant {
    Picked,
    Permanent(u32),
    Temporary { enchant: u32, duration_ms: u32 },
}

fn check_trade_enchant(
    temporary: bool,
    item_level: u8,
    base_level: u32,
    attributes_ex_2: u32,
    binds: bool,
) -> Result<(), CastGateRefusal> {
    const ENCHANT_OWN_ITEM_ONLY: u32 = 0x2000;
    if !temporary && u32::from(item_level) < base_level {
        return Err(CastGateRefusal::other(
            CastRefusalReason::TargetLevelTooLow,
            "item level below enchantment requirement",
        ));
    }
    if attributes_ex_2 & ENCHANT_OWN_ITEM_ONLY != 0 || binds {
        return Err(CastGateRefusal::other(
            CastRefusalReason::NotTradeable,
            "enchantment requires the caster's own item",
        ));
    }
    Ok(())
}

fn trade_pick_lock(effect: &SpellEffect) -> bool {
    effect.kind == lyracore_shared::spell::taxonomy::E_OPEN_LOCK && effect.p0 == 1
}

/// HandleAcceptTradeOpcode recreates the spell as a triggered cast. Only an
/// enchantment replaces the item's enchant ID.
pub(crate) fn trade_spell(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell_id: u32,
    item: &crate::ItemInstance,
    cast_item: Option<u64>,
    commit: bool,
) -> Result<TradeEnchant, CastGateRefusal> {
    use crate::game_item_enchantment;
    let invalid = || CastGateRefusal::other(CastRefusalReason::BadTargets, "invalid trade spell");
    if caster.dead
        || !caster.is_player()
        || item.owner_guid == caster.guid
        || !crate::items::is_carried_slot(item.slot)
        || (cast_item.is_none() && !crate::spell::knows_active_spell(ctx, caster.guid, spell_id))
    {
        return Err(invalid());
    }
    let spell = LoadedSpell::load(ctx, spell_id)?;
    let [effect] = spell.effects.as_slice() else {
        return Err(invalid());
    };
    let pick = trade_pick_lock(effect);
    let enchant = effect.p0.max(0) as u32;
    let temporary = effect.kind == E_ENCHANT_ITEM_TEMPORARY;
    let hdr = &spell.header;
    if !pick {
        if (!temporary && effect.kind != E_ENCHANT_ITEM) || enchant == 0 {
            return Err(invalid());
        }
        let template = ctx
            .db
            .game_item_template()
            .entry()
            .find(item.entry)
            .ok_or_else(invalid)?;
        if !matches!(template.class, 2 | 4) {
            return Err(invalid());
        }
        if let Some(reason) = item_target_failure(hdr, &template, item.slot) {
            return Err(CastGateRefusal::other(reason, "invalid enchantment target"));
        }
        check_trade_enchant(
            temporary,
            template.item_level,
            hdr.base_level,
            hdr.attributes_ex_2,
            false,
        )?;
        let enchantments = ctx.db.game_item_enchantment();
        let by_enchant = enchantments.by_enchant();
        let mut effects = by_enchant.filter(enchant).peekable();
        if effects.peek().is_none() {
            return Err(CastGateRefusal::other(
                CastRefusalReason::EnchantError,
                "missing enchantment",
            ));
        }
        if effects.any(|row| row.kind == lyracore_shared::item_property::SOULBIND) {
            return Err(CastGateRefusal::other(
                CastRefusalReason::NotTradeable,
                "enchantment binds the item",
            ));
        }
    }
    let mut request = CastRequest::new(caster.guid, spell_id, caster.level as u8, caster.guid);
    if !pick {
        request.item_target = Some(item.guid);
    }
    request.cast_item = cast_item;
    let source = request.owned_cast_item(ctx);
    if cast_item.is_some() {
        let source = source
            .as_ref()
            .filter(|item| crate::items::is_carried_slot(item.slot))
            .ok_or_else(invalid)?;
        let template = ctx
            .db
            .game_item_template()
            .entry()
            .find(source.entry)
            .ok_or_else(invalid)?;
        if !crate::items::equip::spells(&template).contains(&(spell_id, 0)) {
            return Err(invalid());
        }
        crate::items::check_can_use(ctx, caster, &template).map_err(|_| invalid())?;
        let category = crate::items::equip::use_category(&template, spell_id);
        if !crate::items::equip::spell_ready(ctx, caster.guid, spell_id, category) {
            return Err(CastGateRefusal::other(
                CastRefusalReason::NotReady,
                "trade item is on cooldown",
            ));
        }
        request.cooldown_category = Some(category);
        check_cast_item(ctx, &request, None)?;
    }
    let origin = CastOrigin::Triggered;
    if commit {
        let reagents = CastReagents::of(ctx, caster, &request, origin);
        take_reagents(ctx, caster, spell_id, &[], &reagents, None)?;
        if let Some(source) = source {
            super::cooldown::recovery(
                ctx,
                caster,
                hdr,
                request.cooldown_category,
                Some(source.entry),
            )
            .start(ctx, caster.guid, spell_id);
            if !reagents.include_cast_item {
                crate::items::take_cast_item(
                    ctx,
                    source.guid,
                    crate::items::cast_item_use_of(ctx, source.guid),
                );
            }
        }
    } else {
        check_cast_gates(
            ctx,
            caster,
            &spell,
            &request,
            GateRun::Resolve(CastPhase::Trigger),
        )?;
    }
    request.item_target = Some(item.guid);
    if !commit {
        // IgnoreItemRequirements needs to see the owner of the actual target.
        CastReagents::of(ctx, caster, &request, origin).check(ctx, caster, spell_id)?;
    }
    if pick {
        crate::items::pick_trade_lock(ctx, caster, effect, item, commit)?;
        return Ok(TradeEnchant::Picked);
    }
    if temporary {
        let draw = if commit {
            crate::conformance_rolls::draw(
                ctx,
                crate::conformance_rolls::RollStream::Caster(caster.guid),
            )
        } else {
            0
        };
        let seconds = effect_amount(
            effect.base_points,
            effect.die_sides,
            effect.per_level,
            hdr.effect_level_delta(caster.level),
            draw,
        );
        Ok(TradeEnchant::Temporary {
            enchant,
            duration_ms: (seconds.max(0) as u32).saturating_mul(1000),
        })
    } else {
        // EffectEnchantItemPerm trains by recipe even when the item belongs
        // to a trade partner. Validation and offer edits must never train.
        if commit {
            super::targeting::gain_recipe_skill(ctx, caster.guid, spell_id);
        }
        Ok(TradeEnchant::Permanent(enchant))
    }
}

/// Refuses a Triggered Cast whose reagents its caster lacks, and takes them otherwise.
fn take_triggered_reagents(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    request: &CastRequest,
    origin: CastOrigin,
) -> Result<(), CastGateRefusal> {
    let reagents = CastReagents::of(ctx, caster, request, origin);
    if reagents.tools != [0, 0] {
        reagents
            .check(ctx, caster, request.spell_id)
            .inspect_err(|refusal| report_missing_reagent(ctx, request, refusal))?;
    }
    take_reagents(ctx, caster, request.spell_id, &[], &reagents, None)
        .inspect_err(|refusal| report_missing_reagent(ctx, request, refusal))?;
    Ok(())
}

/// Commits a spell's reagents now; a Character's craft returns its plan to commit with its items.
fn take_reagents(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell_id: u32,
    effects: &[SpellEffect],
    reagents: &CastReagents,
    used_up_item: Option<u64>,
) -> Result<Option<Craft>, CastGateRefusal> {
    let crafts = caster.is_player() && effects.iter().any(|effect| effect.kind == E_CREATE_ITEM);
    if !crafts && reagents.items.is_empty() {
        return Ok(None);
    }
    let mut plan = crate::items::ItemStoragePlan::read(ctx, caster.guid);
    let used_up_item = used_up_item.filter(|_| crafts);
    if let Some(item_guid) = used_up_item {
        plan.use_up_one(item_guid).map_err(String::from)?;
    }
    reagents
        .take_from(ctx, &mut plan)
        .map_err(|refusal| reagents.missing(spell_id, refusal))?;
    plan.check_trade_offers(ctx).map_err(String::from)?;
    if crafts {
        return Ok(Some(Craft {
            plan,
            used_up_item,
            launch: None,
        }));
    }
    plan.commit(ctx).map_err(String::from)?;
    Ok(None)
}

pub(super) fn crafted_item_hit(
    spell_id: u32,
    result: Result<(), crate::actor::ActionRefusal>,
) -> EffectHit {
    if let Err(ref reason) = result {
        log::info!("craft {spell_id} refused: {reason:?}");
    }
    super::targeting::EffectHit {
        item: if result.is_ok() {
            ItemGrantOutcome::Granted
        } else {
            ItemGrantOutcome::Refused
        },
        ..Default::default()
    }
}

/// Each target's immunity: to the whole spell by mechanic or school before its hit roll, as vmangos
/// `SpellHitResult` decides it, and to each effect by mechanic whatever the roll.
#[derive(Default)]
pub(super) struct ImmuneRefusals {
    header: std::collections::HashMap<u64, bool>,
    units: std::collections::HashMap<u64, Option<WorldEntity>>,
    refused: std::collections::BTreeSet<u64>,
    exposed: std::collections::BTreeSet<u64>,
}

impl ImmuneRefusals {
    /// Whether the target is immune to the whole spell, asked once per target.
    pub(super) fn refuses_spell(
        &mut self,
        ctx: &ReducerContext,
        caster_guid: u64,
        target_guid: u64,
        hdr: &Spell,
        effects: &[SpellEffect],
    ) -> bool {
        if let Some(&refused) = self.header.get(&target_guid) {
            return refused;
        }
        let harmful = crate::spell::spell_is_harmful(hdr, effects);
        let refused = crate::spell::is_immune_to_spell(ctx, caster_guid, target_guid, hdr, effects)
            // vmangos tests a queued strike's school when its swing fires.
            || (!queues_next_swing(effects)
                && self.unit(ctx, target_guid).is_some_and(|unit| {
                    crate::spell::school_refuses_spell(ctx, caster_guid, unit, hdr, harmful)
                }));
        self.header.insert(target_guid, refused);
        refused
    }

    /// The target's world entity row, read once per cast.
    fn unit(&mut self, ctx: &ReducerContext, target_guid: u64) -> Option<&WorldEntity> {
        self.units
            .entry(target_guid)
            .or_insert_with(|| ctx.db.game_world_entity().guid().find(target_guid))
            .as_ref()
    }

    fn record(&mut self, target_guid: u64, immune: bool) {
        if immune {
            self.refused.insert(target_guid);
        } else {
            self.exposed.insert(target_guid);
        }
    }

    fn refused_by_header(&self, target_guid: u64) -> bool {
        self.header.get(&target_guid) == Some(&true)
    }

    fn refused_whole(&self, target_guid: u64) -> bool {
        self.refused_by_header(target_guid)
            || (self.refused.contains(&target_guid) && !self.exposed.contains(&target_guid))
    }

    fn whole_refusals(&self) -> Vec<u64> {
        let by_header = self.header.iter().filter(|(_, &immune)| immune);
        let mut guids: Vec<u64> = by_header
            .map(|(&guid, _)| guid)
            .chain(self.refused.iter().copied())
            .filter(|&guid| self.refused_whole(guid))
            .collect();
        guids.sort_unstable();
        guids.dedup();
        guids
    }

    /// The cast's miss code for a target: 7 for a header refusal and 8 when only effects were.
    fn miss(&self, target_guid: u64) -> Option<u8> {
        if self.refused_by_header(target_guid) {
            Some(crate::spell::CAST_MISS_IMMUNE)
        } else {
            self.refused_whole(target_guid)
                .then_some(crate::spell::CAST_MISS_IMMUNE2)
        }
    }
}

/// vmangos `Spell::DoAllEffectOnTarget` runs the proc pass for a unit a Spell lands on without
/// damage, and a hunter trap effect's pass raises PROC_FLAG_ON_TRAP_ACTIVATION.
fn raise_trap_activation_on_landing(
    ctx: &ReducerContext,
    origin: CastOrigin,
    spell: &LoadedSpell,
    caster_guid: u64,
    landed: &[(u64, u8)],
) {
    let hdr = &spell.header;
    if !origin.can_trigger(hdr)
        || !crate::spell::proc::is_hunter_trap_effect(hdr)
        || spell.effects.iter().any(|effect| effect.kind == E_DAMAGE)
    {
        return;
    }
    for &(unit_guid, _) in landed.iter().filter(|&&(unit, _)| unit != caster_guid) {
        crate::spell::proc::run_trap_activation_proc_pass(
            ctx,
            caster_guid,
            unit_guid,
            hdr.spell_id,
        );
    }
}

// vmangos checks NO_INITIAL_THREAT and THREAT_ONLY_ON_MISS on hit only (DoSpellHitOnUnit).
// A refusal of every effect (IMMUNE2) and an evade never provoke a counterattack.
fn spell_starts_combat(hdr: &Spell, miss: u8, aura_triggered: bool) -> bool {
    match miss {
        crate::spell::CAST_MISS_NONE => hdr.allows_initial_threat(),
        crate::spell::CAST_MISS_MISS
        | crate::spell::CAST_MISS_RESIST
        | crate::spell::CAST_MISS_DODGE
        | crate::spell::CAST_MISS_PARRY
        | crate::spell::CAST_MISS_BLOCK
        | crate::spell::CAST_MISS_IMMUNE => {
            hdr.attributes_ex & SPELL_ATTR_EX_FAILURE_BREAKS_STEALTH != 0
                || (hdr.attributes_ex & SPELL_ATTR_EX_NO_THREAT == 0
                    && (!aura_triggered || hdr.speed_yps > 0.0))
        }
        _ => false,
    }
}

// The immune proc pass is independent of whether the unit enters combat.
fn answer_whole_refusals(
    targets: &CastTargets,
    harmful: bool,
    can_trigger: bool,
    landed: &[(u64, u8)],
    in_flight: &[u64],
) {
    use crate::spell::{proc, CAST_MISS_EVADE};
    let (ctx, caster_guid, origin, spell) = (
        targets.ctx,
        targets.caster_guid,
        targets.origin,
        targets.spell,
    );
    let hdr = &spell.header;
    // The landed list combines effects, so a multi-effect spell raises one event per unit.
    let raise = |target, result| {
        if can_trigger {
            proc::run_no_damage_cast_pass(
                ctx,
                (caster_guid, target),
                spell,
                harmful,
                targets.is_secondary(target),
                result,
            );
        }
    };
    let answer = |t| {
        if harmful {
            engage_refusing_unit(
                ctx,
                caster_guid,
                t,
                hdr,
                targets.miss_info(t),
                matches!(origin, CastOrigin::AuraTriggered { .. }),
            );
        }
    };
    for t in targets.immunity.whole_refusals() {
        if in_flight.contains(&t) {
            continue;
        }
        raise(t, proc::CastHit::Refused(proc::PROC_EX_IMMUNE));
        answer(t);
    }
    for &t in &targets.rolled {
        if !in_flight.contains(&t)
            && targets.roll(t).refuses_spell()
            && !targets.immunity.refused_whole(t)
        {
            // Weapon rolls already ran in CastTargets::answer. Magic misses use
            // the same resist result as a projectile reaching its target.
            if matches!(targets.table, Some(HitTable::Spell))
                && targets.miss_info(t) == crate::spell::CAST_MISS_RESIST
            {
                raise(t, proc::CastHit::Refused(proc::PROC_EX_RESIST));
            }
            answer(t);
        }
    }
    for &target in &targets.units {
        if in_flight.contains(&target) || targets.miss_info(target) != CAST_MISS_EVADE {
            continue;
        }
        // CastTargets::answer already dispatched a non-triggered weapon roll.
        if !origin.is_triggered() && targets.answered.contains(&target) {
            continue;
        }
        raise(target, proc::CastHit::Refused(proc::PROC_EX_EVADE));
    }
    for &(target, mask) in landed {
        if !in_flight.contains(&target) {
            raise(target, proc::CastHit::Landed(mask));
        }
    }
}

pub(super) fn engage_refusing_unit(
    ctx: &ReducerContext,
    caster_guid: u64,
    unit_guid: u64,
    hdr: &Spell,
    miss: u8,
    aura_triggered: bool,
) {
    if unit_guid == caster_guid || !spell_starts_combat(hdr, miss, aura_triggered) {
        return;
    }
    if hdr.attributes_ex & SPELL_ATTR_EX_FAILURE_BREAKS_STEALTH != 0 {
        crate::spell::break_stealth(ctx, caster_guid);
    }
    let entities = ctx.db.game_world_entity();
    let (Some(caster), Some(unit)) = (
        entities.guid().find(caster_guid),
        entities.guid().find(unit_guid),
    ) else {
        return;
    };
    if unit.dead || !crate::combat::may_harm(ctx, &caster, &unit) {
        return;
    }
    if unit.is_player() {
        crate::combat::enter_combat_with(ctx, caster_guid, unit_guid);
        crate::combat::enter_combat(ctx, unit_guid);
    } else {
        crate::threat::engage_without_threat(ctx, unit_guid, caster_guid);
    }
}

pub(super) type TargetAdmissions =
    std::collections::HashMap<(u8, u64), Option<(AttackOutcome, bool)>>;

/// Each target's immunity and hit roll, settled before any effect runs (vmangos `AddUnitTarget`).
struct CastTargets<'a> {
    ctx: &'a ReducerContext,
    spell: &'a LoadedSpell,
    caster_guid: u64,
    level: u8,
    origin: CastOrigin,
    table: Option<HitTable>,
    // The main hand reports only its own victim, even if another effect chains.
    strike: Option<(u64, lyracore_protocol::codec::SwingContext)>,
    // vmangos rolls the main hand per target, landed or avoided; LyraCore skips Chance on Hit.
    rolls_weapon: bool,
    // One hit roll per target for the whole spell (CONTEXT.md "Cast Miss"); never the caster.
    rolls: std::collections::HashMap<u64, AttackOutcome>,
    // A reflected unit remains a GO miss. Its effects return to the caster once.
    reflected: std::collections::HashSet<u64>,
    reflect_result: u8,
    // Rolled targets in roll order, and those whose reacts and procs already ran.
    rolled: Vec<u64>,
    answered: std::collections::HashSet<u64>,
    // Units whose stealth and invisibility this cast's hit already settled.
    revealed: std::collections::HashSet<u64>,
    immunity: ImmuneRefusals,
    // Keyed by effect index and target; `None` when the target is immune to the whole spell.
    admitted: TargetAdmissions,
    // Admitted units in first-admission order, as vmangos `m_UniqueTargetInfo` lists them.
    units: Vec<u64>,
    weapon_targets: Vec<u64>,
    seen_weapon_targets: std::collections::HashSet<u64>,
    capped: CappedPicks,
    // The units each effect selected at settle, by effect index: vmangos fills a cast's target
    // map once, then applies its effects.
    selected: std::collections::HashMap<u8, Vec<u64>>,
    paid_cost: u32,
    /// Neither triggered nor from an item: vmangos `Spell::CheckTarget` picks units by rank.
    by_level: bool,
}

impl<'a> CastTargets<'a> {
    fn new(
        ctx: &'a ReducerContext,
        spell: &'a LoadedSpell,
        request: &CastRequest,
        origin: CastOrigin,
    ) -> Self {
        let (hdr, effects) = (&spell.header, spell.effects.as_slice());
        Self {
            ctx,
            spell,
            caster_guid: request.caster_guid,
            level: request.level,
            origin,
            table: HitTable::of(hdr, effects),
            strike: if origin.is_completion() && spell.creature_melee_spell(request.caster_guid) {
                crate::pass::unit(ctx, request.caster_guid)
                    .zip(crate::pass::unit(ctx, request.target_guid))
                    .map(|(a, b)| (b.guid, crate::combat::swing::strike_context(ctx, &a, &b)))
            } else {
                None
            },
            rolls_weapon: hdr.cast_flags & CAST_FLAG_WEAPON_PROCS != 0
                && !matches!(origin, CastOrigin::ChanceOnHit),
            rolls: std::collections::HashMap::new(),
            reflected: std::collections::HashSet::new(),
            reflect_result: crate::spell::CAST_MISS_NONE,
            rolled: Vec::new(),
            answered: std::collections::HashSet::new(),
            revealed: std::collections::HashSet::new(),
            immunity: ImmuneRefusals::default(),
            admitted: std::collections::HashMap::new(),
            units: Vec::new(),
            weapon_targets: Vec::new(),
            seen_weapon_targets: std::collections::HashSet::new(),
            capped: CappedPicks::default(),
            selected: std::collections::HashMap::new(),
            paid_cost: 0,
            by_level: !origin.is_triggered() && request.cast_item.is_none(),
        }
    }

    /// The units the effect reaches, cut to its cap as vmangos `SetTargetMap` cuts them.
    fn select(
        &mut self,
        e: &SpellEffect,
        target_guid: u64,
        dest: Option<(f32, f32, f32)>,
    ) -> Vec<u64> {
        let (ctx, caster_guid, spell) = (self.ctx, self.caster_guid, self.spell);
        // Use the same jump count for the search radius, links and final cap.
        let chain;
        let e = if matches!(e.target, T_CHAIN_ENEMY | T_CHAIN_ALLY) {
            chain = SpellEffect {
                chain_targets: crate::spell::spell_modifier::jump_targets(
                    ctx,
                    caster_guid,
                    &spell.header,
                    e.chain_targets,
                ),
                ..*e
            };
            &chain
        } else {
            e
        };
        let selection = Selection {
            sight_from_dest: matches!(self.origin, CastOrigin::Trap),
            by_level: self.by_level,
        };
        let hits = select_targets(
            ctx,
            caster_guid,
            target_guid,
            e,
            dest,
            &spell.header,
            selection,
        );
        let draw = || {
            crate::conformance_rolls::draw(
                ctx,
                crate::conformance_rolls::RollStream::Caster(caster_guid),
            )
        };
        let Some(cap) = affected_target_cap(spell.header.max_affected_targets, e, draw) else {
            return hits;
        };
        if matches!(e.spell_id, 29213 | 26180 | 26052) && hits.len() > cap {
            let Some(caster) = ctx.db.game_world_entity().guid().find(caster_guid) else {
                return Vec::new();
            };
            let origin = crate::world::position(ctx, &caster);
            return super::targeting::nearest_targets(hits, cap, |guid| {
                ctx.db
                    .game_world_entity()
                    .guid()
                    .find(guid)
                    .map_or(f32::INFINITY, |target| {
                        crate::world::position(ctx, &target).dist_sq(&origin)
                    })
            });
        }
        let kept = if target_guid == 0 {
            caster_guid
        } else {
            target_guid
        };
        let mut picked = self.capped.pick(hits, cap, kept, draw);
        // OnCheckTarget follows SetTargetMap. Rejected units leave their slots empty.
        if matches!(e.spell_id, 25676 | 25754 | 26457 | 26559) {
            picked.retain(|&guid| {
                ctx.db
                    .game_world_entity()
                    .guid()
                    .find(guid)
                    .is_some_and(|unit| {
                        super::targeting::drain_mana_eligible(
                            unit.power_type(),
                            unit.power,
                            unit.max_power,
                        )
                    })
            });
        }
        picked
    }

    /// Admits every target the effects select now, before any effect changes the world.
    fn settle(&mut self, target_guid: u64, dest: Option<(f32, f32, f32)>, redirected: bool) {
        let spell = self.spell;
        for e in &spell.effects {
            if matches!(e.kind, E_ENCHANT_ITEM | E_DISENCHANT) {
                // SetTargetMap adds the item, not its owner, to these effects.
                continue;
            }
            let mut units = if redirected && e.target == T_CHAIN_ENEMY {
                vec![target_guid]
            } else {
                self.select(e, target_guid, dest)
            };
            units.retain(|&target| {
                let accepted = (target == self.caster_guid
                    || crate::pass::unit(self.ctx, target).is_none_or(|unit| {
                        super::targeting::gm_allows_spell(self.ctx, &unit, &spell.header)
                    }))
                    && super::encounter::accepts_target(
                        e.spell_id,
                        |id| crate::spell::has_aura(self.ctx, target, id),
                        || is_stealthed(self.ctx, target),
                    );
                if accepted && self.may_reach(e, target) {
                    self.admit(e, target);
                }
                accepted
            });
            self.selected.insert(e.effect_index, units);
        }
    }

    fn aims(&self, e: &SpellEffect, unit: u64) -> bool {
        self.selected
            .get(&e.effect_index)
            .is_some_and(|units| units.contains(&unit))
    }

    /// The units `e` selected at settle, less any an earlier effect killed if `e` skips the dead.
    fn settled(&self, e: &SpellEffect) -> Vec<u64> {
        let units = self
            .selected
            .get(&e.effect_index)
            .cloned()
            .unwrap_or_default();
        if gathers_living(e.target) {
            units
                .into_iter()
                .filter(|&t| {
                    is_alive(self.ctx, t) || super::targeting::script_corpse(self.ctx, e, t)
                })
                .collect()
        } else {
            units
        }
    }

    /// Whether a triggered cast may reach the target; any other cast may.
    fn may_reach(&self, e: &SpellEffect, t: u64) -> bool {
        !self.origin.is_triggered()
            // Silithyst and Emeriss summon wild objects at the dead carrier.
            || (matches!(self.spell.header.spell_id, crate::pvp::silithyst::DROP | 24904) && t == self.caster_guid)
            || crate::creatures::mandokir::revive_target(self.ctx, self.spell.header.spell_id, self.caster_guid, t)
            || triggered_target_admitted(self.origin, self.caster_guid, t, is_alive(self.ctx, t))
            || super::targeting::script_corpse(self.ctx, e, t)
    }

    /// The target's roll and effect immunity, or `None` when it is immune to the whole spell.
    /// A target that settle could not reach is admitted when an effect first reaches it.
    fn admit(&mut self, e: &SpellEffect, t: u64) -> Option<(AttackOutcome, bool)> {
        if let Some(admission) = self.admitted.get(&(e.effect_index, t)) {
            return *admission;
        }
        let (ctx, caster_guid, spell) = (self.ctx, self.caster_guid, self.spell);
        let hdr = &spell.header;
        if self.rolls_weapon && t != caster_guid {
            remember_hit_target(&mut self.weapon_targets, &mut self.seen_weapon_targets, t);
        }
        let new_target = !self.units.contains(&t);
        // vmangos SpellHitResult answers SPELL_MISS_EVADE before it tests immunity.
        let admission = if t != caster_guid && crate::creatures::eventai::movement::evading(ctx, t)
        {
            self.rolls.entry(t).or_insert(AttackOutcome::Evade);
            Some((AttackOutcome::Evade, false))
        } else if self
            .immunity
            .refuses_spell(ctx, caster_guid, t, hdr, &spell.effects)
        {
            None
        } else {
            if new_target && t != caster_guid && reflects(ctx, caster_guid, t, hdr, e) {
                // All reflections on this cast return to the same caster. Keep its immunity
                // out of the list of original targets that refused the spell.
                if self.reflected.is_empty() {
                    self.reflect_result =
                        reflected_hit_result(ctx, caster_guid, self.origin, spell);
                }
                self.reflected.insert(t);
                const SUPPRESS_TARGET_PROCS: u32 = 0x20000;
                if !matches!(self.origin, CastOrigin::Trap)
                    || hdr.attributes_ex_3 & SUPPRESS_TARGET_PROCS == 0
                {
                    crate::spell::proc::reflected_spell(ctx, caster_guid, t, hdr);
                }
            }
            let roll = match self.table {
                Some(table) if t != caster_guid && !self.reflected.contains(&t) => {
                    let level = self.level;
                    *self.rolls.entry(t).or_insert_with(|| {
                        self.rolled.push(t);
                        let strike = self
                            .strike
                            .as_mut()
                            .and_then(|(victim, context)| (*victim == t).then_some(context));
                        hit_roll(ctx, caster_guid, level, t, table, spell, strike)
                    })
                }
                _ => AttackOutcome::Normal,
            };
            let immune = self.immunity.unit(ctx, t).is_some_and(|unit| {
                crate::spell::is_immune_to_effect(ctx, caster_guid, unit, hdr, e)
            });
            self.immunity.record(t, immune);
            Some((roll, immune))
        };
        self.admitted.insert((e.effect_index, t), admission);
        if new_target {
            self.units.push(t);
        }
        admission
    }

    // Spell::HandleAddTargetTriggerAuras rolls once per hit unit, even if several effects hit.
    fn fire_target_triggers(&self) {
        let hdr = &self.spell.header;
        if hdr.family_flags == 0 || self.units.is_empty() {
            return;
        }
        let ctx = self.ctx;
        let caster = self.caster_guid;
        let triggers: Vec<_> = crate::spell::auras_on(ctx, caster)
            .filter(|a| a.eff_kind == A_FLAG && a.eff_p1 == 109)
            .filter(|a| {
                let mask = (u64::from(a.modifier_mask_high) << 32) | u64::from(a.eff_p0 as u32);
                mask & hdr.family_flags != 0
            })
            .collect();
        for aura in triggers {
            let Some(source) = ctx
                .db
                .game_spell()
                .spell_id()
                .find(aura.spell_id)
                .filter(|source| source.family_name == hdr.family_name)
            else {
                continue;
            };
            let Some(effect) = ctx.db.game_spell_effect().id().find(aura.effect_id) else {
                continue;
            };
            let child = effect.trigger_spell;
            if child == 0
                || child == hdr.spell_id
                || ctx.db.game_spell().spell_id().find(child).is_none()
            {
                continue;
            }
            for &unit in &self.units {
                let Some(target) =
                    trigger_target(self.miss_info(unit), self.reflect_result, unit, caster)
                else {
                    continue;
                };
                if hdr.attributes_ex_4 & 2 != 0
                    && ctx
                        .db
                        .game_world_entity()
                        .guid()
                        .find(caster)
                        .is_none_or(|u| u.target_guid != target)
                {
                    continue;
                }
                let alive = is_alive(ctx, target);
                if !alive
                    && (target == caster
                        || !ctx
                            .db
                            .game_spell_effect()
                            .by_spell()
                            .filter(child)
                            .any(|e| e.effect_index == 0 && e.target == crate::spell::T_SELF))
                {
                    continue;
                }
                // CalculateSpellEffectValue reads combo points before the finisher spends them.
                let draw = if effect.die_sides > 1 {
                    crate::conformance_rolls::draw(
                        ctx,
                        crate::conformance_rolls::RollStream::Caster(caster),
                    )
                } else {
                    0
                };
                let points = effect_amount(
                    effect.base_points,
                    effect.die_sides,
                    effect.per_level,
                    source.effect_level_delta(u32::from(self.level)),
                    draw,
                );
                let chance =
                    crate::combo::effect_points(ctx, &source, &effect, caster, target, points);
                if chance > 0
                    && (chance >= 100
                        || crate::spell::integer_roll(ctx, caster, 99) < chance as u32)
                {
                    let target = if alive { target } else { caster };
                    let _ = cast_aura_triggered(
                        ctx,
                        aura.spell_id,
                        caster,
                        child,
                        self.level,
                        target,
                        hdr.spell_id,
                    );
                }
            }
        }
    }

    // Spell::WriteSpellGoTargets lists real unit hits before unique object
    // hits. Object handlers borrow the caster for execution, not as a victim.
    fn launch_targets(&self, selected: u64, dest: Option<(f32, f32, f32)>) -> Vec<(u64, u8)> {
        use lyracore_shared::spell::taxonomy::{E_OPEN_LOCK, T_GAMEOBJECT};
        let explicit = crate::gameobject::is_gameobject_guid(selected)
            || lyracore_shared::guid::is_item(selected);
        let activation = |e: &SpellEffect| e.kind == E_SCRIPTED && e.p1 == 86;
        let mut hits = self.go_units();
        if !explicit
            && !self
                .spell
                .effects
                .iter()
                .any(|e| activation(e) || crate::spell::send_event::targetless(e))
        {
            return hits;
        }
        hits.retain(|&(unit, _)| {
            self.spell.effects.iter().any(|e| {
                e.target != T_GAMEOBJECT
                    && e.kind != E_OPEN_LOCK
                    && !activation(e)
                    // Spell.cpp:3952 runs a targetless event without a unit.
                    && !crate::spell::send_event::targetless(e)
                    && self.admitted.contains_key(&(e.effect_index, unit))
            })
        });
        for e in self.spell.effects.iter().filter(|e| activation(e)) {
            if let Some(caster) = crate::pass::unit(self.ctx, self.caster_guid) {
                for object in super::targeting::activation_targets(
                    self.ctx,
                    &caster,
                    &self.spell.header,
                    e,
                    dest,
                ) {
                    let id = crate::native::object::client_id(self.ctx, object.guid);
                    if !hits.iter().any(|&(guid, _)| guid == id) {
                        hits.push((id, crate::spell::CAST_MISS_NONE));
                    }
                }
            }
        }
        hits
    }

    /// Each admitted unit with the `CAST_MISS_*` code the GO reports for it.
    fn go_units(&self) -> Vec<(u64, u8)> {
        self.units.iter().map(|&t| (t, self.miss_info(t))).collect()
    }

    /// Runs the target's weapon-roll reacts and procs once, after the GO and the cost.
    fn answer(&mut self, t: u64) {
        if self.immunity.refused_whole(t) {
            return;
        }
        let Some(HitTable::Weapon { ranged }) = self.table else {
            return;
        };
        let Some(&roll) = self.rolls.get(&t) else {
            return;
        };
        if self.answered.insert(t) {
            let hit = (!self.origin.is_triggered()).then(|| {
                let source = if ranged {
                    crate::combat::HitSource::Ranged
                } else {
                    crate::combat::HitSource::MeleeSpell
                };
                let hit = crate::combat::Hit::spell(source, self.spell.header.spell_id, false);
                if self.is_secondary(t) {
                    hit.as_secondary_target()
                } else {
                    hit
                }
            });
            answer_weapon_roll(self.ctx, self.caster_guid, t, roll, hit);
        }
    }

    /// Ends the unit's stealth and invisibility once, when the cast first lands an effect on it.
    fn reveal(&mut self, t: u64) {
        if self.revealed.insert(t) {
            crate::spell::reveal_on_spell_hit(self.ctx, &self.spell.header, self.caster_guid, t);
        }
    }

    /// Answers the rolled targets that no effect reached after the target pass.
    fn answer_rest(&mut self) {
        for t in self.rolled.clone() {
            self.answer(t);
        }
    }

    /// Gives back part of the paid cost once for each target that avoided the cast.
    fn refund_avoided_cost(&self) {
        if self.paid_cost == 0 {
            return;
        }
        for &t in &self.units {
            refund_avoided_cost(
                self.ctx,
                self.caster_guid,
                &self.spell.header,
                self.paid_cost,
                self.miss_info(t),
            );
        }
    }

    fn roll(&self, t: u64) -> AttackOutcome {
        self.rolls.get(&t).copied().unwrap_or(AttackOutcome::Normal)
    }

    /// vmangos `m_targetNum > 1`: the unit is not the first the cast reached.
    fn is_secondary(&self, t: u64) -> bool {
        self.units.first().is_some_and(|&first| first != t)
    }

    // Spell::AddUnitTarget rolls a separate crit even on a magic miss. A weapon hit
    // supplies its own crit outcome.
    fn reads_crit_modifier(&self) -> bool {
        let hdr = &self.spell.header;
        if !crate::spell::rolls_modified_crit(hdr, &self.spell.effects) {
            return false;
        }
        if !matches!(
            hdr.damage_class,
            crate::spell::proc::DAMAGE_CLASS_MELEE | crate::spell::proc::DAMAGE_CLASS_RANGED
        ) {
            return !self.units.is_empty();
        }
        self.units.iter().any(|&guid| {
            self.ctx
                .db
                .game_world_entity()
                .guid()
                .find(guid)
                .is_some_and(|unit| {
                    crate::spell::weapon_reads_crit(
                        self.roll(guid),
                        unit.is_player() && !unit.is_standing_up(),
                    )
                })
        })
    }

    fn cast_end(&self, primary: u64, harmful: bool) -> Option<bool> {
        let hdr = &self.spell.header;
        crate::spell::proc::cast_end(
            self.ctx,
            (self.caster_guid, primary),
            self.spell,
            harmful,
            self.units
                .contains(&primary)
                .then(|| self.miss_info(primary)),
            || {
                self.weapon_crit(primary).or_else(|| {
                    crate::spell::can_crit(hdr, &self.spell.effects).then(|| {
                        super::targeting::landed_crit(
                            self.ctx,
                            hdr,
                            self.caster_guid,
                            primary,
                            None,
                        )
                    })
                })
            },
        )
    }

    /// The crit a weapon roll decided for the target, or `None` when its hit rolls its own crit.
    fn weapon_crit(&self, t: u64) -> Option<bool> {
        let weapon = matches!(self.table, Some(HitTable::Weapon { .. }));
        let roll = self.rolls.get(&t).filter(|_| weapon)?;
        Some(*roll == AttackOutcome::Crit)
    }

    /// The `CAST_MISS_*` code the GO reports for the target.
    fn miss_info(&self, t: u64) -> u8 {
        if self.reflected.contains(&t) {
            return crate::spell::CAST_MISS_REFLECT;
        }
        self.immunity.miss(t).unwrap_or_else(|| {
            cast_miss(
                self.roll(t),
                matches!(self.table, Some(HitTable::Weapon { .. })),
            )
        })
    }
}

// Spell::handle_immediate defers GO for these two effects. Delayed spells send it at launch.
fn go_after_effects(hdr: &Spell, effects: &[SpellEffect]) -> bool {
    hdr.speed_yps <= 0.0
        && effects.iter().any(|effect| {
            effect.kind == lyracore_shared::spell::taxonomy::E_INSTAKILL
                || (effect.kind == E_SCRIPTED && matches!(effect.p1, 1 | 46))
        })
}

/// A cast whose targets are settled, with a pending GO for an instant kill or spawn.
struct Launched<'a> {
    last_thrown: Option<u64>,
    dest: Option<(f32, f32, f32)>,
    targets: CastTargets<'a>,
    row: SpellCastEvent,
    pending_go: Option<crate::native::spell::PreparedGo>,
    batching: bool,
}

// Object keys ride in the non-unit slot. Keep the unit used by effects
// separate from the object the client selected in START and GO.
fn cast_packet_target(ctx: &ReducerContext, request: &CastRequest) -> u64 {
    request
        .battleground_object
        .or(request.item_target)
        .map_or(request.target_guid, |id| {
            if crate::gameobject::is_gameobject_guid(id) {
                crate::native::object::client_id(ctx, id)
            } else {
                id
            }
        })
}

fn can_ground(hdr: &Spell) -> bool {
    const NO_REDIRECTION: u32 = 0x8;
    const SUPPRESS_TARGET_PROCS: u32 = 0x20000;
    const ABILITY: u32 = 0x10;
    const POISON: u8 = 4;
    (hdr.damage_class == 1 || hdr.visual_id == 7250)
        && hdr.dispel_type != POISON
        && hdr.attributes & ABILITY == 0
        && hdr.attributes_ex & NO_REDIRECTION == 0
        && hdr.attributes_ex_3 & SUPPRESS_TARGET_PROCS == 0
}

fn magnet_target(ctx: &ReducerContext, spell: &LoadedSpell, request: &CastRequest) -> Option<u64> {
    if request.target_guid == 0
        || !can_ground(&spell.header)
        || !spell
            .effects
            .iter()
            .any(|e| matches!(e.target, T_TARGET_ENEMY | T_CHAIN_ENEMY))
    {
        return None;
    }
    for aura in crate::spell::auras_on(ctx, request.target_guid).filter(|a| {
        a.eff_kind == A_FLAG
            && a.eff_p1 == 96
            && a.caster_guid != a.target_guid
            && a.expires_at > crate::time::now(ctx)
    }) {
        let entities = ctx.db.game_world_entity();
        let caster = entities.guid().find(request.caster_guid)?;
        let Some(unit) = entities.guid().find(aura.caster_guid) else {
            continue;
        };
        if unit.dead
            || unit.is_flying()
            || (caster.map_id, caster.instance_id) != (unit.map_id, unit.instance_id)
            || (!unit.is_player()
                && spell.header.attributes_ex_3 & SPELL_ATTR_EX3_ONLY_ON_PLAYER != 0)
            || !super::targeting::gm_allows_spell(ctx, &unit, &spell.header)
            || check_targeted_los(ctx, &caster, spell, unit.guid).is_err()
        {
            continue;
        }
        crate::spell::area_aura::spend_magnet(ctx, aura);
        return Some(unit.guid);
    }
    None
}

#[test]
fn grounding_accepts_magic_and_the_visual_exception_but_excludes_poison_and_abilities() {
    let mut hdr = Spell::blank(133, "Fireball");
    hdr.damage_class = 1;
    assert!(can_ground(&hdr));
    hdr.dispel_type = 4;
    assert!(!can_ground(&hdr));
    hdr.dispel_type = 0;
    hdr.attributes = 0x10;
    assert!(!can_ground(&hdr));
    hdr.attributes = 0;
    hdr.attributes_ex = 8;
    assert!(!can_ground(&hdr));
    hdr.attributes_ex = 0;
    hdr.attributes_ex_3 = 0x20000;
    assert!(!can_ground(&hdr));
    hdr.attributes_ex_3 = 0;
    hdr.damage_class = 0;
    assert!(!can_ground(&hdr));
    hdr.visual_id = 7250;
    assert!(can_ground(&hdr));
}

// Spell.cpp:2993-3023. A zero radius index places the point at the caster.
fn minion_point([x, y, z, o]: [f32; 4], radius: f32, target: u32) -> (f32, f32, f32) {
    let eighths = match target {
        41 => 7.,
        42 => 5.,
        43 => 3.,
        32 | 44 => 1.,
        _ => unreachable!(),
    };
    let (sin, cos) = (o + eighths * std::f32::consts::FRAC_PI_4).sin_cos();
    (x + radius * cos, y + radius * sin, z)
}

#[test]
fn minion_target_32_uses_the_caster_for_radius_zero() {
    assert_eq!(minion_point([5., -2., 1., 0.], 0., 32), (5., -2., 1.));
    let (x, y, _) = minion_point([0.; 4], 2., 32);
    assert!(x > 1.4 && y > 1.4);
}

#[test]
fn totem_launch_destinations_follow_the_four_caster_quadrants() {
    for (target, front, left) in [
        (41, true, false),
        (42, false, false),
        (43, false, true),
        (44, true, true),
    ] {
        let (x, y, z) = minion_point([0., 0., 2., 0.], 2., target);
        assert_eq!((x > 0., y > 0., z), (front, left, 2.));
        assert_eq!(minion_point([1., 2., 3., 4.], 0., target), (1., 2., 3.));
    }
}

pub(super) fn fails_on_immunity(
    attributes: u32,
    mut misses: impl ExactSizeIterator<Item = u8>,
) -> bool {
    use crate::spell::{CAST_MISS_IMMUNE, CAST_MISS_IMMUNE2};
    const FAIL_ON_ALL_TARGETS_IMMUNE: u32 = 1 << 21;
    attributes & FAIL_ON_ALL_TARGETS_IMMUNE != 0
        && misses.len() != 0
        && misses.all(|result| matches!(result, CAST_MISS_IMMUNE | CAST_MISS_IMMUNE2))
}

#[test]
fn only_flagged_nonempty_immune_selections_fail() {
    use crate::spell::{
        CAST_MISS_IMMUNE, CAST_MISS_IMMUNE2, CAST_MISS_NONE, CAST_MISS_REFLECT, CAST_MISS_RESIST,
    };
    let fails = |codes: &[u8]| fails_on_immunity(1 << 21, codes.iter().copied());
    assert!(!fails(&[]));
    assert!(fails(&[CAST_MISS_IMMUNE]));
    assert!(fails(&[CAST_MISS_IMMUNE2, CAST_MISS_IMMUNE]));
    for other in [CAST_MISS_NONE, CAST_MISS_RESIST, CAST_MISS_REFLECT] {
        assert!(!fails(&[CAST_MISS_IMMUNE2, other]));
    }
    assert!(!fails_on_immunity(0, [CAST_MISS_IMMUNE].into_iter()));
}

struct SettledCast<'a> {
    targets: CastTargets<'a>,
    magnet: Option<u64>,
    dest: Option<(f32, f32, f32)>,
    directional_first: bool,
}

/// Settle once before consumables and cooldowns commit.
fn settle_cast<'a>(
    ctx: &'a ReducerContext,
    spell: &'a LoadedSpell,
    request: &CastRequest,
    origin: CastOrigin,
) -> Result<SettledCast<'a>, CastGateRefusal> {
    let hdr = &spell.header;
    let mut targets = CastTargets::new(ctx, spell, request, origin);
    let magnet = magnet_target(ctx, spell, request);
    let target_guid = magnet.unwrap_or(request.target_guid);
    // Spell.cpp:310-327,2980-3023. A directional B replaces caster source A.
    // Compute the collision point once so GO and EffectTransmitted agree.
    let directional = spell
        .effects
        .iter()
        .filter(|e| {
            matches!(super::targeting::area_mode(ctx, e), 32 | 41..=44 | 47..=50)
                && e.kind != E_DUEL
        })
        .min_by_key(|e| e.effect_index);
    // Spell.cpp:3130-3140. TRANS_DOOR at caster destination rolls once,
    // before later effects test whether a destination already exists.
    let transmitted = spell.effects.iter().find(|e| {
        e.kind == lyracore_shared::spell::taxonomy::E_SUMMON_OBJECT
            && hdr.admission_flags & lyracore_shared::spell::taxonomy::admission::SELF_RANGE == 0
            && super::targeting::area_mode(ctx, e) == 18
    });
    let dest = if transmitted.is_some() {
        crate::pass::unit(ctx, request.caster_guid)
            .map(|unit| {
                let (x, y, z) = crate::world::position(ctx, &unit).point();
                let [x, y, z] = crate::nav::ground_point(ctx, unit.map_id, [x, y, z], 5.0, || {
                    ctx.random::<f32>()
                })
                .unwrap_or([x, y, z]);
                (x, y, z)
            })
            .or(request.dest)
    } else {
        request.dest.or_else(|| {
            super::scripted_effect::destination(
                ctx,
                directional?,
                request.caster_guid,
                target_guid,
                None,
            )
            .flatten()
        })
    };
    targets.settle(target_guid, dest, magnet.is_some());
    if fails_on_immunity(
        hdr.attributes_ex_2,
        targets.units.iter().map(|&t| targets.miss_info(t)),
    ) {
        return Err(CastGateRefusal::other(
            CastRefusalReason::Immune,
            "all targets immune",
        ));
    }
    Ok(SettledCast {
        targets,
        magnet,
        dest,
        directional_first: directional.is_some_and(|e| e.effect_index == 0),
    })
}

fn launch_cast<'a>(
    settled: SettledCast<'a>,
    caster: &WorldEntity,
    request: &CastRequest,
    craft: Option<&mut Craft>,
    cast_item_is_reagent: bool,
) -> Launched<'a> {
    let SettledCast {
        targets,
        magnet,
        dest,
        directional_first,
    } = settled;
    let (ctx, spell, origin) = (targets.ctx, targets.spell, targets.origin);
    let hdr = &spell.header;
    let target_guid = magnet.unwrap_or(request.target_guid);
    // Spell.cpp:3695,3987–3998. A creature's timer is visible to its
    // immediate effects, including casts triggered by another spell.
    let cooldown_ms = if !caster.is_player() && !spell.uses_strike_damage() {
        super::cooldown::start_creature_recovery(ctx, caster, hdr)
    } else {
        hdr.cooldown_ms
    };
    let row = SpellCastEvent {
        target_guid: magnet.unwrap_or_else(|| cast_packet_target(ctx, request)),
        is_completion: origin.is_completion(),
        miss_info: targets.miss_info(target_guid),
        cooldown_ms,
        client_initiated: request.client_initiated,
        ..SpellCastEvent::signal(
            ctx,
            request.caster_guid,
            hdr.spell_id,
            SpellCastEventKind::Go,
        )
    };
    // A queued strike sends its GO when its swing fires.
    let batching = super::impact::batches(
        ctx,
        spell,
        request.caster_guid,
        origin.is_triggered_for_launch(),
    );
    let mut pending_go = None;
    let mut last_thrown = None;
    if !queues_next_swing(&spell.effects) {
        if takes_ammo(hdr)
            && crate::pass::unit(ctx, request.caster_guid).is_some_and(|unit| unit.is_player())
        {
            last_thrown = crate::combat::spend_ranged_ammo(ctx, request.caster_guid);
        }
        let go = if origin.sends_launch(hdr) {
            let triggered = origin.is_triggered_for_launch();
            crate::native::spell::prepare_launch(
                ctx,
                &row,
                request.dest,
                &targets.launch_targets(row.target_guid, dest),
                triggered,
                targets.reflect_result,
                crate::native::spell::LaunchSelection {
                    item: request.cast_item,
                    // TakeReagents clears m_CastItem even when another copy remains
                    // in the stack. A craft commits its reagent plan just before GO.
                    clear_item_on_go: cast_item_is_reagent
                        || (request.cast_item.is_some() && request.owned_cast_item(ctx).is_none()),
                    explicit_self: request.explicit_self,
                    extras: request.extras.clone(),
                    // SetTargetMap generates these points after START, before GO.
                    source: if (hdr.first_unit_target == 22 && !directional_first) || {
                        use crate::game_creature_ai_spell_metadata;
                        ctx.db
                            .game_creature_ai_spell_metadata()
                            .spell_id()
                            .find(hdr.spell_id)
                            .is_some_and(|m| m.later_source)
                    } {
                        crate::pass::unit(ctx, request.caster_guid)
                            .map(|unit| crate::world::position(ctx, &unit).point())
                    } else {
                        None
                    },
                    minion: if dest != request.dest {
                        dest
                    } else if matches!(hdr.first_unit_target, 32 | 41..=44)
                        && dest.is_none()
                        && !spell
                            .effects
                            .iter()
                            .any(|e| e.effect_index == 0 && e.kind == E_DUEL)
                    {
                        crate::pass::unit(ctx, request.caster_guid).map(|unit| {
                            let [x, y, z, o] = crate::world::position(ctx, &unit).pose();
                            // MovePositionToFirstCollision starts its path at the caster
                            // and aims one collision height above the destination.
                            // UpdateAllowedPositionZ projects it back onto a known floor.
                            let (dx, dy, _) = minion_point(
                                [x, y, z, o],
                                spell
                                    .effects
                                    .iter()
                                    .find(|e| e.effect_index == 0)
                                    .map_or(0., |e| e.radius_yd),
                                hdr.first_unit_target,
                            );
                            let elevated = z + crate::combat::reach::collision_height(ctx, &unit);
                            let height = crate::terrain::walking_z(
                                ctx,
                                unit.map_id,
                                unit.instance_id,
                                dx,
                                dy,
                                z,
                                elevated,
                            );
                            (dx, dy, height)
                        })
                    } else if dest.is_none() && spell.dummy_adds_destination() {
                        crate::pass::unit(ctx, request.caster_guid)
                            .map(|unit| crate::world::position(ctx, &unit).point())
                    } else {
                        None
                    },
                },
            )
        } else if targets
            .units
            .first()
            .is_some_and(|&t| targets.miss_info(t) != crate::spell::CAST_MISS_NONE)
        {
            crate::native::spell::prepare_miss(
                request.caster_guid,
                hdr.spell_id,
                &targets.go_units(),
            )
        } else {
            None
        };
        if let Some(craft) = craft {
            craft.launch = go;
        } else if !batching && go_after_effects(hdr, &spell.effects) {
            // Spell::cast acknowledges success before handle_immediate,
            // even when the effects must run before SendSpellGo.
            pending_go = go.map(|mut go| {
                go.acknowledge(ctx);
                go
            });
        } else if let Some(go) = go {
            go.send(ctx);
        }
    }
    if spell
        .effects
        .iter()
        .any(|effect| effect.kind == crate::spell::E_CHARGE)
    {
        super::targeting::charge_to_target(ctx, request.caster_guid, target_guid, hdr, batching);
    }
    Launched {
        last_thrown,
        dest,
        targets,
        row,
        pending_go,
        batching,
    }
}

fn direct_tame_channel(hdr: &Spell, effects: &[SpellEffect]) -> bool {
    hdr.channelled()
        && hdr.duration_ms > 0
        && effects.iter().any(|effect| effect.kind == E_TAME_CREATURE)
        && !effects
            .iter()
            .any(|effect| effect.kind & KIND_AURA_BIT != 0)
}

fn trigger_target(miss: u8, reflected: u8, unit: u64, caster: u64) -> Option<u64> {
    match miss {
        crate::spell::CAST_MISS_NONE => Some(unit),
        crate::spell::CAST_MISS_REFLECT if reflected == crate::spell::CAST_MISS_NONE => {
            Some(caster)
        }
        _ => None,
    }
}

// Spell::DoSpellHitOnUnit and the miss path answer at arrival. A charm changes sides.
pub(super) fn retaliate_on_arrival(
    ctx: &ReducerContext,
    spell: &LoadedSpell,
    caster_guid: u64,
    target_guid: u64,
    miss: u8,
) {
    if spell.effects.iter().any(|e| names_enemy(e.target))
        && !spell
            .effects
            .iter()
            .any(crate::spell::charm::is_charm_effect)
        && spell_starts_combat(&spell.header, miss, false)
    {
        crate::spell::effects::arm_spell_retaliation(ctx, caster_guid, target_guid);
    }
}

/// Returns whether an impact is pending for the explicit target.
#[expect(
    clippy::too_many_lines,
    reason = "Keep spell effect execution in target and callback order"
)]
fn run_spell_effects(
    ctx: &ReducerContext,
    spell: &LoadedSpell,
    request: &CastRequest,
    origin: CastOrigin,
    mut craft: Option<Craft>,
    launched: Launched<'_>,
    cast_item_entry: Option<u32>,
) -> bool {
    let delivery = crate::native::combat::damage_log(ctx);
    let Launched {
        last_thrown,
        dest,
        mut targets,
        row: launch,
        pending_go,
        batching,
    } = launched;
    let request = &CastRequest {
        target_guid: launch.target_guid,
        dest,
        ..request.clone()
    };
    let (caster_guid, target_guid) = (request.caster_guid, request.target_guid);
    let effect_caster = request.original_caster.unwrap_or(caster_guid);
    let level = request.level;
    let (hdr, effects) = (&spell.header, spell.effects.as_slice());
    super::execute::on_cast(ctx, spell, request);
    super::scripted_effect::on_cast(ctx, request);
    let harmful = crate::spell::spell_is_harmful(hdr, effects);
    let can_trigger =
        crate::spell::proc::cast_can_trigger(origin, request.is_item_cast(), hdr, harmful);
    let primary = if target_guid == 0 {
        caster_guid
    } else {
        target_guid
    };
    let cast_crit = if can_trigger && !queues_next_swing(effects) {
        targets.cast_end(primary, harmful)
    } else {
        None
    };
    let selected_effect = super::scripted_effect::selected_effect(hdr.spell_id, |max| {
        super::scripted_effect::caster_roll(ctx, caster_guid, max)
    });
    let (mut landed, mut taken) = (Vec::new(), Vec::new());
    if hdr.channelled() {
        targets.fire_target_triggers();
        // Spell::SendChannelStart sends the private bar before the public chain.
        if hdr.announces_chain_at_launch() || direct_tame_channel(hdr, effects) {
            crate::native::aura::channel_started(ctx, caster_guid, hdr.spell_id, hdr.duration_ms);
        }
        if hdr.announces_chain_at_launch() {
            // Only an item cast whose first effect targets the caster includes the caster.
            let include_caster = request.cast_item.is_some()
                && matches!(
                    targets.admitted.get(&(0, caster_guid)),
                    Some(Some((_, false)))
                );
            crate::native::spell::channel_targets(
                ctx,
                caster_guid,
                hdr.spell_id,
                &targets.units,
                include_caster,
            );
        }
        crate::spell::record_channel_origin(
            ctx,
            caster_guid,
            hdr.spell_id,
            origin.is_triggered() || matches!(origin, CastOrigin::Direct(CastPhase::Trigger)),
        );
    }
    let triggered = origin.hits_as_triggered(hdr);
    let mut unit_logs = UnitLogs::default();
    let mut execute_entries = Vec::new();
    let mut item_grants = 0;
    let mut item_refused = false;
    let mut shield_targets = std::collections::BTreeSet::new();
    let mut slain = std::collections::BTreeSet::new();
    let aura_triggered = matches!(origin, CastOrigin::AuraTriggered { .. });
    let mut dr = crate::spell::stacking::DrHits::new(hdr, effects, aura_triggered);
    let queued = queues_next_swing(effects);
    let delayed = delayed_effects(hdr.speed_yps, batching);
    let object = if ordinary_object(effects) {
        resolved_object(ctx, request).ok()
    } else {
        None
    };
    let mut flights = SpellFlights::new(hdr, request, triggered, aura_triggered, batching);
    crate::native::aura::relay_scope(ctx, || {
        // HandleDelayedSpellLaunch visits every GO unit once, including immune misses.
        if delayed {
            for &unit in &targets.units {
                crate::spell::control::break_auras_on_hostile_action(ctx, caster_guid, unit);
            }
        }
        // Spell::DoAllEffectOnTarget attaches the holder only after its effects.
        // Food triggers and DruidEnrageScript both install a child buff first.
        // Keep the original indices for admission, rolls and effect logs.
        let food = hdr.aura_interrupt & crate::spell::control::BREAK_ON_STANDING != 0;
        // Spell.cpp:1808 installs the holder before CalculateSpellDamage (1398).
        // Missiles instead snapshot damage at launch, before their auras land.
        let immediate_damage = !delayed && effects.iter().any(|e| e.kind == E_DAMAGE);
        let early = |e: &&SpellEffect| {
            use lyracore_shared::spell::taxonomy::{
                A_MOD_DAMAGE_TAKEN, A_MOD_DAMAGE_TAKEN_FLAT, E_TRIGGER,
            };
            (food && e.kind == E_TRIGGER)
                || (hdr.spell_id == 5229 && e.effect_index == 1 && e.kind == E_SCRIPTED)
                || (immediate_damage
                    && matches!(e.kind, A_MOD_DAMAGE_TAKEN_FLAT | A_MOD_DAMAGE_TAKEN))
        };
        let pending = if food || hdr.spell_id == 5229 || immediate_damage {
            effects
        } else {
            &[]
        };
        for e in pending
            .iter()
            .filter(early)
            .chain(effects.iter().filter(|e| !early(e)))
        {
            // EffectKnockBack belongs to the swing and uses its actual victim and hit table.
            if queued && e.kind == lyracore_shared::spell::taxonomy::E_KNOCK_BACK {
                continue;
            }
            if selected_effect.is_some_and(|index| e.effect_index != index) {
                continue;
            }
            if matches!(e.kind, E_ENCHANT_ITEM | E_DISENCHANT) {
                if let Some(item) = request
                    .item_target
                    .and_then(|guid| ctx.db.game_item_instance().guid().find(guid))
                    .filter(|item| item.owner_guid == caster_guid)
                {
                    if e.kind == E_ENCHANT_ITEM {
                        crate::professions::set_permanent_enchant(
                            ctx,
                            caster_guid,
                            item,
                            e.p0 as u32,
                        );
                    } else if let Err(error) = crate::loot::disenchant(ctx, caster_guid, item) {
                        log::warn!("Disenchant failed after item validation: {error}");
                        continue;
                    }
                    super::targeting::gain_recipe_skill(ctx, caster_guid, hdr.spell_id);
                }
                continue;
            }
            // Object events have no unit target. Route the resolved object once,
            // before falling back to the per-unit effect loop.
            if e.target == lyracore_shared::spell::taxonomy::T_GAMEOBJECT
                && e.kind == lyracore_shared::spell::taxonomy::E_SEND_EVENT
            {
                if let Some(go) = &object {
                    crate::spell::send_event::send(ctx, caster_guid, go.guid, 0, e);
                }
                continue;
            }
            if crate::encounter::dungeons::blackrock_spire::rookery::freeze(
                ctx,
                caster_guid,
                hdr.spell_id,
                e.effect_index,
                request.item_target,
            ) {
                continue;
            }
            let ground = ground_area::places_area(e);
            let draw = if ground {
                // Persistent area dice are rolled separately when each unit enters.
                0
            } else {
                crate::conformance_rolls::draw(
                    ctx,
                    crate::conformance_rolls::RollStream::Caster(caster_guid),
                )
            };
            let points = effect_amount(
                e.base_points,
                e.die_sides,
                e.per_level,
                hdr.effect_level_delta(level as u32),
                draw,
            ) + origin.added_points(e.effect_index);
            if ground {
                if targets.may_reach(e, caster_guid) {
                    ground_area::place(ctx, e, hdr, caster_guid, target_guid, points, dest);
                }
                continue;
            }
            let points = crate::spell::grobbulus::explosion_points(
                e.spell_id,
                e.effect_index,
                points,
                aura_triggered,
            );
            let points = super::encounter::split_meteor(
                e.spell_id,
                e.effect_index,
                points,
                &targets.admitted,
                |guid| {
                    targets.immunity.unit(ctx, guid).is_some_and(|unit| {
                        crate::spell::is_immune_to_effect(ctx, caster_guid, unit, hdr, e)
                    })
                },
            );
            let step = if matches!(e.target, T_CHAIN_ENEMY | T_CHAIN_ALLY) {
                crate::spell::spell_modifier::chain_step(ctx, caster_guid, hdr, e.effect_index)
            } else {
                1.0
            };
            // SpellEntry::CalculateCustomCoefficient counts every target, even a
            // miss. Spell::DoSpellHitOnUnit advances base points only on a hit.
            let scale_bonus = step != 1.0
                && hdr.family_name == crate::spell::shaman::SHAMAN
                && hdr.family_flags & 0x142 != 0;
            let mut coefficient = e.bonus_coefficient;
            let mut multiplier = 1.0;
            for t in targets.settled(e) {
                let scaled;
                let e = if scale_bonus {
                    scaled = SpellEffect {
                        bonus_coefficient: coefficient,
                        ..*e
                    };
                    coefficient *= step;
                    &scaled
                } else {
                    e
                };
                if !targets.may_reach(e, t) {
                    continue;
                }
                let admission = targets.admit(e, t);
                if delayed && flights.defer_miss(ctx, t, targets.miss_info(t), e.chain_targets != 0)
                {
                    targets.answered.insert(t);
                    continue;
                }
                // A travelling spell flags the caster only when it reaches the unit.
                if !delayed && t != caster_guid && !aura_triggered {
                    crate::pvp::spell_targeted(ctx, caster_guid, t, hdr, e);
                }
                let Some((roll, immune)) = admission else {
                    continue;
                };
                if !delayed || roll.refuses_spell() {
                    targets.answer(t);
                }
                if roll.refuses_spell() {
                    continue;
                }
                if immune {
                    log::info!(
                        "spell {} effect {} refused: unit {t} is immune to its mechanic",
                        hdr.spell_id,
                        e.effect_index
                    );
                    continue;
                }
                let selected = t;
                let reflected = targets.reflected.contains(&selected);
                if reflected && targets.reflect_result != crate::spell::CAST_MISS_NONE {
                    continue;
                }
                let t = if reflected { caster_guid } else { selected };
                // vmangos applies a cast's auras before its damage, and the death strips them.
                if e.kind & KIND_AURA_BIT != 0 && slain.contains(&t) {
                    continue;
                }
                // Tanaris Field Sampling consumes the sample even when it yields no item.
                if e.kind == E_CREATE_ITEM
                    && matches!(hdr.spell_id, 11759..=11761)
                    && e.effect_index == 0
                    && super::scripted_effect::caster_roll(ctx, caster_guid, 99) >= 50
                {
                    continue;
                }
                let alive = is_alive(ctx, t);
                let points = crate::combo::effect_points(ctx, hdr, e, caster_guid, t, points);
                let points = if e.kind == crate::spell::E_HEAL
                    && crate::spell::bonuses::scripted_heal_child(hdr).is_some()
                {
                    // EffectScriptEffect rounds the parent once before casting 19993.
                    // effect_amount already included the whole part of the level bonus.
                    let growth = e.per_level * hdr.effect_level_delta(level as u32) as f32;
                    let value = crate::spell::spell_modifier::scripted_heal_value(
                        ctx,
                        caster_guid,
                        hdr,
                        e,
                        points as f32 + growth.fract(),
                    );
                    crate::spell::bonuses::round_damage(ctx, t, value * multiplier)
                } else {
                    let points = crate::spell::spell_modifier::effect_points(
                        ctx,
                        caster_guid,
                        hdr,
                        e,
                        points,
                    );
                    if multiplier == 1.0 {
                        points
                    } else {
                        (points as f32 * multiplier) as i32
                    }
                };
                multiplier *= step;
                // Damage is rolled and combined at launch. Other deferred effects
                // check the target's current resistance when the missile arrives.
                if e.kind == E_DAMAGE && super::targeting::effect_resisted(ctx, t, hdr, e) {
                    continue;
                }
                let crit = if selected == primary {
                    cast_crit.or_else(|| targets.weapon_crit(selected))
                } else {
                    targets.weapon_crit(selected)
                };
                let hit = if flights.defer(ctx, e, selected, t, points, crit) {
                    targets.answered.insert(selected);
                    EffectHit::in_flight()
                } else if e.kind != E_DAMAGE && super::targeting::effect_resisted(ctx, t, hdr, e) {
                    continue;
                } else if let (E_CREATE_ITEM, Some(craft)) =
                    (e.kind, craft.as_mut().filter(|_| t == caster_guid))
                {
                    let product = crate::spell::warlock::product(ctx, caster_guid, e);
                    crafted_item_hit(hdr.spell_id, craft.plan.create_item(ctx, product, points))
                } else {
                    if delayed && t != caster_guid && !aura_triggered {
                        crate::pvp::spell_targeted(ctx, caster_guid, t, hdr, e);
                    }
                    if delayed {
                        targets.answer(selected);
                    }
                    targets.reveal(t);
                    if e.kind == E_SCRIPTED && e.script_id == 0 {
                        if crate::spell::priest::touch_dummy(e) {
                            crate::spell::priest::touch_of_weakness(ctx, request, origin, t);
                        }
                        crate::spell::shaman::scripted_effect(
                            ctx, request, origin, hdr, e, t, points,
                        );
                    }
                    apply_effect(
                        ctx,
                        e,
                        hdr,
                        (caster_guid, effect_caster),
                        t,
                        target_guid,
                        level,
                        points,
                        dest,
                        (triggered, can_trigger),
                        &mut dr,
                        crit,
                        request.item_target,
                        request.cast_item,
                        targets.is_secondary(selected),
                        reflected,
                    )
                };
                if alive && !is_alive(ctx, t) {
                    slain.insert(t);
                }
                if hit.dealt > 0 || hit.absorbed > 0 || hit.blocked > 0 || hit.resisted > 0 {
                    crate::spell::control::break_auras_on_direct_damage(ctx, effect_caster, t);
                }
                record_execution(&mut execute_entries, origin, hdr, effects, e, &hit);
                match hit.item {
                    ItemGrantOutcome::None => {}
                    ItemGrantOutcome::Granted if t == caster_guid && craft.is_some() => {
                        item_grants += 1
                    }
                    ItemGrantOutcome::Granted => {
                        super::targeting::gain_recipe_skill(ctx, t, hdr.spell_id)
                    }
                    ItemGrantOutcome::Refused => item_refused |= t == caster_guid,
                }
                if t != caster_guid && hit.dealt > 0 && hdr.cast_flags & CAST_FLAG_WEAPON_PROCS != 0
                {
                    shield_targets.insert(t);
                }
                if hit.was_taken() {
                    remember_landed_effect(&mut taken, t, e.effect_index);
                }
                remember_landed_effect(&mut landed, t, e.effect_index);
                unit_logs.add(t, &hit);
            }
        }
    });
    if hdr.channelled() {
        crate::spell::periodic_tick::start_visual(ctx, caster_guid, hdr);
    }
    if let Some(ms) = flights.explicit_flight_ms(ctx) {
        if effects
            .iter()
            .any(|e| targets.aims(e, target_guid) && crate::spell::effect_is_harmful(hdr, e))
        {
            crate::combat::engage::launch_hostile_missile(ctx, caster_guid, target_guid, ms);
        }
    }
    let (in_flight, scheduled) = flights.launch(
        ctx,
        can_trigger,
        harmful,
        &landed,
        &mut targets.weapon_targets,
        |unit| targets.units.first().is_some_and(|&first| first != unit),
    );
    let impact_pending = in_flight.contains(&target_guid);
    // SpellCaster::SetCurrentCastedSpell: a non-triggered cast takes the generic slot, which a
    // travelling spell keeps until another generic cast replaces it.
    if !origin.is_triggered_for_launch()
        && !hdr.channelled()
        && !queued
        && hdr.cast_flags & CAST_FLAG_RANGED_AUTO_REPEAT == 0
    {
        crate::spell::control::hold_generic_launch(ctx, caster_guid, hdr.spell_id, scheduled);
    }
    targets.answer_rest();
    targets.refund_avoided_cost();
    answer_whole_refusals(&targets, harmful, can_trigger, &landed, &in_flight);
    raise_trap_activation_on_landing(ctx, origin, spell, caster_guid, &landed);
    if !hdr.channelled() {
        targets.fire_target_triggers();
    }
    // Spend after every effect has read the points; vmangos keeps them when a finisher misses.
    if hdr.cast_flags & CAST_FLAG_COMBO_FINISHER != 0
        && !targets.roll(target_guid).refuses_spell()
        && targets.immunity.miss(target_guid).is_none()
    {
        crate::combo::spend_combo(ctx, caster_guid);
    }
    // Items have no unit hit. Group the successful unlock with any other effects.
    if (matches!(origin, CastOrigin::Direct(_)) || cast_item_entry.is_some())
        && request.item_target.is_some()
    {
        let unlocked = crate::items::unlock_item_target(
            ctx,
            caster_guid,
            effects,
            request.item_target,
            cast_item_entry,
        );
        if logs_execution(origin, hdr, effects) {
            execute_entries.extend(unlocked);
        }
    }
    if let Some(guid) = last_thrown {
        crate::items::use_up_one(ctx, guid);
    }
    let finish_items = |craft: Option<Craft>| {
        finish_item_creation(
            ctx,
            caster_guid,
            hdr.spell_id,
            craft,
            item_grants,
            item_refused,
            &execute_entries,
        );
    };
    if queued {
        finish_items(craft);
        return impact_pending;
    }
    if !harmful || in_flight.is_empty() {
        if landed.iter().any(|(target, _)| !in_flight.contains(target)) {
            crate::threat::add_table_threat(ctx, caster_guid, hdr.spell_id, &landed);
        }
    } else {
        let arrived: Vec<_> = landed
            .iter()
            .copied()
            .filter(|(target, _)| !in_flight.contains(target))
            .collect();
        if !arrived.is_empty() {
            crate::threat::add_table_threat(ctx, caster_guid, hdr.spell_id, &arrived);
        }
    }
    if hdr.cast_flags & CAST_FLAG_RANGED_AUTO_REPEAT == 0 {
        if hdr.channelled() {
            crate::quest::channel::begin(ctx, caster_guid, hdr, &landed, object.as_ref());
        } else if let Some(object) = object {
            if let Some(player) = crate::loot::tag::controlling_character(ctx, caster_guid) {
                crate::quest::on_gameobject_cast(ctx, player, &object, hdr.spell_id);
            }
        }
    }
    // A unit the spell is still flying to sees the hit when the impact lands.
    retain_arrivals(&mut landed, &in_flight);
    for &(target, _) in &landed {
        on_unit_hit(ctx, caster_guid, target, spell);
    }
    if let Some(owed) = request.quest_reward {
        crate::quest::reward_spell::arrived(ctx, owed, spell, &taken, |e, unit| {
            targets.aims(e, unit)
        });
    }
    if matches!(origin, CastOrigin::Unseen) {
        cast_follow_up(ctx, request, &landed);
        return impact_pending;
    }
    if let Some(go) = pending_go {
        // The instakill log is already on the wire. Finish the death
        // sequence before the deferred GO, unlike aggregate damage logs.
        drop(delivery);
        go.send(ctx);
    }
    let selected = unit_logs.take_for_launch(caster_guid, effect_caster, target_guid);
    let mut launch = launch;
    // Spell.cpp:1289,1425. Report the same roll after GO even for an aura-only hit.
    let delivery = if let Some((_, context)) =
        targets.strike.filter(|(victim, _)| *victim == target_guid)
    {
        launch.strike_swing_report = crate::combat::queued_strike::swing_report(Some(hdr)) as u8;
        launch.swing_hit_info = match launch.miss_info {
            crate::spell::CAST_MISS_IMMUNE | crate::spell::CAST_MISS_IMMUNE2 => {
                AttackOutcome::Immune
            }
            crate::spell::CAST_MISS_EVADE => AttackOutcome::Evade,
            _ => targets.roll(target_guid),
        }
        .wire();
        crate::native::spell::GoDelivery::Strike {
            context,
            launched: true,
        }
    } else {
        selected.delivery()
    };
    crate::SpellCastEvent::insert_at(
        ctx,
        SpellCastEvent {
            damage: selected.damage,
            healed: selected.healed.unwrap_or_default(),
            school: crate::spell::school_index(hdr.school_mask),
            is_crit: selected.crit,
            resisted: selected.resisted,
            absorbed: selected.absorbed,
            blocked_amount: selected.blocked,
            energized: selected.energized,
            power_type: selected.power_type,
            ..launch
        },
        delivery,
    );
    unit_logs.log_each(ctx, effect_caster, hdr);
    finish_items(craft);
    finish_weapon_hits(ctx, caster_guid, targets.weapon_targets, shield_targets);
    cast_follow_up(ctx, request, &landed);
    impact_pending
}

/// What a cast's effects did to one unit.
#[derive(Clone, Copy, Default)]
struct UnitLog {
    damage: u32,
    healed: Option<u32>,
    resisted: u32,
    absorbed: u32,
    blocked: u32,
    energized: u32,
    power_type: u8,
    crit: bool,
}

impl UnitLog {
    fn delivery(&self) -> crate::native::spell::GoDelivery {
        use crate::native::spell::GoDelivery;
        if self.healed.is_some() {
            GoDelivery::Heal
        } else {
            GoDelivery::Sent
        }
    }
}

/// Each unit a cast's effects reached, in first-landing order.
#[derive(Default)]
pub(super) struct UnitLogs(Vec<(u64, UnitLog)>);

impl UnitLogs {
    pub(super) fn add(&mut self, unit: u64, hit: &EffectHit) {
        let at = match self.0.iter().position(|&(logged, _)| logged == unit) {
            Some(at) => at,
            None => {
                self.0.push((unit, UnitLog::default()));
                self.0.len() - 1
            }
        };
        let log = &mut self.0[at].1;
        log.damage = log.damage.saturating_add(hit.dealt);
        if let Some(heal) = hit.healed {
            log.healed = Some(log.healed.unwrap_or_default().saturating_add(heal));
        }
        log.resisted = log.resisted.saturating_add(hit.resisted);
        log.absorbed = log.absorbed.saturating_add(hit.absorbed);
        log.blocked = log.blocked.saturating_add(hit.blocked);
        if hit.energized > 0 {
            log.energized = log.energized.saturating_add(hit.energized);
            log.power_type = hit.power_type;
        }
        log.crit |= hit.crit;
    }

    // Keep the holder on the GO. Leave a different damage source's hit for log_each.
    fn take_for_launch(&mut self, caster: u64, source: u64, unit: u64) -> UnitLog {
        if caster != source {
            return UnitLog::default();
        }
        self.0
            .iter()
            .position(|&(logged, _)| logged == unit)
            .map_or_else(UnitLog::default, |at| self.0.remove(at).1)
    }

    /// vmangos logs the damage and healing of every unit a spell hits, not only its target's.
    pub(super) fn log_each(self, ctx: &ReducerContext, caster_guid: u64, hdr: &Spell) {
        for (unit, log) in self.0 {
            let logs_damage =
                log.damage > 0 || log.absorbed > 0 || log.resisted > 0 || log.blocked > 0;
            if !logs_damage && log.healed.is_none() {
                continue;
            }
            crate::SpellCastEvent::insert_at(
                ctx,
                SpellCastEvent {
                    target_guid: unit,
                    damage: log.damage,
                    healed: log.healed.unwrap_or_default(),
                    school: crate::spell::school_index(hdr.school_mask),
                    is_crit: log.crit,
                    resisted: log.resisted,
                    absorbed: log.absorbed,
                    blocked_amount: log.blocked,
                    is_proc_log: true,
                    ..SpellCastEvent::signal(
                        ctx,
                        caster_guid,
                        hdr.spell_id,
                        SpellCastEventKind::ProcLog,
                    )
                },
                log.delivery(),
            );
            // Spell.cpp:1429,1456 logs the hit before Unit.cpp:918-922 cancels the opener.
            if crate::gameobject::is_gameobject_guid(caster_guid)
                && (log.damage > 0 || log.absorbed > 0)
                && hdr.attributes_ex_3 & crate::combat::damage::SPELL_ATTR_EX3_TREAT_AS_PERIODIC
                    == 0
            {
                if let Some((id, requested)) = TriggerLink::interrupt_opening(ctx.timestamp, unit) {
                    crate::spell::control::report_interruption(ctx, unit, id, requested);
                }
            }
        }
    }
}

thread_local! {
    // The reducer timestamp of a Follow-up Cast on the call stack; a stale one never matches.
    static FOLLOW_UP_IN_PROGRESS: std::cell::Cell<Option<spacetimedb::Timestamp>> =
        const { std::cell::Cell::new(None) };
}

fn retain_arrivals(landed: &mut Vec<(u64, u8)>, in_flight: &[u64]) {
    landed.retain(|(target, _)| !in_flight.contains(target));
}

pub(super) struct FollowUpInProgress;

impl FollowUpInProgress {
    pub(super) fn active(at: spacetimedb::Timestamp) -> bool {
        FOLLOW_UP_IN_PROGRESS.with(|cell| cell.get() == Some(at))
    }

    pub(super) fn enter(at: spacetimedb::Timestamp) -> Option<Self> {
        FOLLOW_UP_IN_PROGRESS.with(|cell| {
            (cell.get() != Some(at)).then(|| {
                cell.set(Some(at));
                Self
            })
        })
    }
}

impl Drop for FollowUpInProgress {
    fn drop(&mut self) {
        FOLLOW_UP_IN_PROGRESS.with(|cell| cell.set(None));
    }
}

// Read docs/schema.md#follow-up-casts for its timing and its loop limit.
fn cast_follow_up(ctx: &ReducerContext, request: &CastRequest, landed: &[(u64, u8)]) {
    crate::spell::cannibalize::finish(ctx, request);
    crate::spell::priest::finish_holy_nova(ctx, request);
    // WolfsheadHelmScript::OnSuccessfulFinish runs even without a landed unit.
    if request.spell_id == 17770 {
        let caster = request.caster_guid;
        if let Err(err) = cast_triggered(ctx, caster, 29940, request.level, caster) {
            log::info!("Wolfshead Helm could not grant energy: {err}");
        }
    }
    follow_up_hits(
        ctx,
        request.spell_id,
        request.caster_guid,
        request.level,
        landed,
    );
}

pub(super) fn follow_up_hits(
    ctx: &ReducerContext,
    spell_id: u32,
    caster_guid: u64,
    level: u8,
    landed: &[(u64, u8)],
) {
    if landed.is_empty() {
        return;
    }
    let Some(follow_up) = ctx.db.game_spell_follow_up().spell_id().find(spell_id) else {
        return;
    };
    let Some(_in_progress) = FollowUpInProgress::enter(ctx.timestamp) else {
        log::info!(
            "spell {spell_id} follow-up {} skipped: it descends from a Follow-up Cast",
            follow_up.follow_up_spell_id
        );
        return;
    };
    let Ok(spell) = LoadedSpell::load(ctx, follow_up.follow_up_spell_id) else {
        log::warn!(
            "spell {spell_id} follow-up {} has no spell row",
            follow_up.follow_up_spell_id
        );
        return;
    };
    for &(target_guid, _) in landed {
        let request = CastRequest::new(caster_guid, spell.header.spell_id, level, target_guid);
        if let Err(reason) =
            cast_triggered_with_origin(ctx, &request, &spell, CastOrigin::Triggered)
        {
            log::info!(
                "spell {spell_id} follow-up {} refused on {target_guid}: {reason}",
                spell.header.spell_id
            );
        }
    }
}

// A deferred grant has no outcome at launch. EffectCreateItem logs even a refused item
// once it runs, while a projectile that never lands has no entry.
pub(super) fn record_execution(
    logs: &mut Vec<(u8, lyracore_protocol::codec::ExecuteLog)>,
    origin: CastOrigin,
    hdr: &Spell,
    effects: &[SpellEffect],
    effect: &SpellEffect,
    hit: &EffectHit,
) {
    if let Some((index, item)) = creation_log_entry(origin, hdr, effects, effect, hit.item) {
        logs.push((index, lyracore_protocol::codec::ExecuteLog::Item(item)));
    }
    if !hit.execute.is_empty() && logs_execution(origin, hdr, effects) {
        logs.extend(
            hit.execute
                .iter()
                .map(|&entry| (effect.effect_index, entry)),
        );
    }
}

fn creation_log_entry(
    origin: CastOrigin,
    hdr: &Spell,
    effects: &[SpellEffect],
    effect: &SpellEffect,
    outcome: ItemGrantOutcome,
) -> Option<(u8, u32)> {
    if matches!(outcome, ItemGrantOutcome::None) || !logs_execution(origin, hdr, effects) {
        return None;
    }
    Some((effect.effect_index, effect.p0.max(0) as u32))
}

// Spell::_handle_immediate_phase suppresses the execute log for the entire spell.
fn logs_execution(origin: CastOrigin, hdr: &Spell, effects: &[SpellEffect]) -> bool {
    origin.sends_launch(hdr)
        && !crate::spell::warlock::scripted_healthstone(hdr.spell_id)
        && !effects
            .iter()
            .any(|e| matches!(e.kind, E_DAMAGE | E_FINISHER_DAMAGE))
}

fn finish_item_creation(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    craft: Option<Craft>,
    item_grants: u32,
    mut item_refused: bool,
    execute_entries: &[(u8, lyracore_protocol::codec::ExecuteLog)],
) {
    if let Some(Craft {
        plan,
        used_up_item,
        mut launch,
    }) = craft
    {
        let mut send = || {
            if let Some(go) = launch.take() {
                go.send(ctx);
            }
        };
        if !item_refused {
            if let Err(reason) = plan.commit_craft(ctx, used_up_item, &mut send) {
                log::info!("craft {spell_id} refused: {reason:?}");
                item_refused = true;
            }
        }
        // A refused product drops the plan, but the cast went off and still uses up its item.
        if item_refused {
            send();
            if let Some(item_guid) = used_up_item {
                crate::items::use_up_one(ctx, item_guid);
            }
        }
    }
    if !item_refused {
        for _ in 0..item_grants {
            super::targeting::gain_recipe_skill(ctx, caster_guid, spell_id);
        }
    }
    crate::native::spell::execute_log(ctx, caster_guid, spell_id, execute_entries);
}

fn finish_weapon_hits(
    ctx: &ReducerContext,
    caster_guid: u64,
    weapon_targets: Vec<u64>,
    shield_targets: std::collections::BTreeSet<u64>,
) {
    for target in weapon_targets {
        crate::spell::chance_on_hit::roll_chance_on_hit(
            ctx,
            caster_guid,
            target,
            crate::items::equip_slot::MAINHAND,
        );
    }
    for target in shield_targets {
        crate::combat::damage_shield::reflect(ctx, caster_guid, target);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HitTable {
    Spell,
    Weapon { ranged: bool },
}

impl HitTable {
    /// The table vmangos `SpellCaster::SpellHitResult` picks by damage class; `None` rolls no hit.
    /// A queued strike rolls when its swing fires.
    fn of(hdr: &Spell, effects: &[SpellEffect]) -> Option<Self> {
        let harmful = hdr.negative()
            || effects.iter().any(|e| {
                matches!(
                    e.kind,
                    E_DAMAGE | E_WEAPON_STRIKE | E_FINISHER_DAMAGE | E_PICKPOCKET
                )
            });
        if !harmful || queues_next_swing(effects) {
            return None;
        }
        Self::by_class(hdr.damage_class)
    }

    fn by_class(class: u8) -> Option<Self> {
        match class {
            crate::spell::proc::DAMAGE_CLASS_MAGIC => Some(Self::Spell),
            crate::spell::proc::DAMAGE_CLASS_MELEE => Some(Self::Weapon { ranged: false }),
            crate::spell::proc::DAMAGE_CLASS_RANGED => Some(Self::Weapon { ranged: true }),
            _ => None,
        }
    }
}

// SpellEntry::IsReflectableSpell and SpellCaster::SpellHitResult check reflection
// after evade and whole-spell immunity and before a resist roll.
fn reflectable(hdr: &Spell, effect: &SpellEffect) -> bool {
    const IS_ABILITY: u32 = 0x10;
    const NO_REFLECTION: u32 = 0x80;
    hdr.damage_class == crate::spell::proc::DAMAGE_CLASS_MAGIC
        && hdr.attributes
            & (IS_ABILITY | SPELL_ATTR_PASSIVE | crate::spell::control::SPELL_ATTR_NO_IMMUNITIES)
            == 0
        && hdr.attributes_ex & NO_REFLECTION == 0
        && crate::spell::effect_is_harmful(hdr, effect)
}

#[test]
fn only_eligible_harmful_magic_can_reflect() {
    let mut spell = Spell::blank(1, "Trap");
    let mut effect = SpellEffect::blank(1, 0);
    spell.damage_class = crate::spell::proc::DAMAGE_CLASS_MAGIC;
    effect.target = T_TARGET_ENEMY;
    assert!(reflectable(&spell, &effect));
    spell.attributes_ex = 0x80;
    assert!(!reflectable(&spell, &effect));
    spell.attributes_ex = 0;
    effect.target = T_TARGET_ALLY;
    assert!(!reflectable(&spell, &effect));
}

pub(super) fn reflects(
    ctx: &ReducerContext,
    caster: u64,
    target: u64,
    hdr: &Spell,
    effect: &SpellEffect,
) -> bool {
    if !reflectable(hdr, effect) {
        return false;
    }
    let chance: i32 = crate::spell::auras_on(ctx, target)
        .filter(|a| {
            ((a.eff_kind == lyracore_shared::spell::taxonomy::A_REFLECT_SCHOOL
                && a.eff_p0 & i32::from(hdr.school_mask) != 0)
                || (a.eff_kind == crate::spell::A_FLAG && a.eff_p1 == 28))
                && a.expires_at > crate::time::now(ctx)
        })
        .map(|a| crate::modifiers::AuraAmount::from(&a).total())
        .sum();
    chance >= 100
        || (chance > 0 && super::scripted_effect::caster_roll(ctx, caster, 99) < chance as u32)
}

// SpellHitResult on the caster checks evade and immunity before its self-hit
// shortcut. A trap has no unit to return to.
fn reflected_hit_result(
    ctx: &ReducerContext,
    caster: u64,
    origin: CastOrigin,
    spell: &LoadedSpell,
) -> u8 {
    if matches!(origin, CastOrigin::Trap) {
        return crate::spell::CAST_MISS_IMMUNE;
    }
    if crate::creatures::eventai::movement::evading(ctx, caster) {
        return crate::spell::CAST_MISS_EVADE;
    }
    if ImmuneRefusals::default().refuses_spell(ctx, caster, caster, &spell.header, &spell.effects) {
        return crate::spell::CAST_MISS_IMMUNE;
    }
    crate::spell::CAST_MISS_NONE
}

/// A damage proc rolls against its victim without reflection or a second cast.
/// The aura's application target can be friendly even though its damage is hostile.
pub(crate) fn damage_proc_refused(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target: &WorldEntity,
    spell: &LoadedSpell,
) -> bool {
    let hdr = &spell.header;
    crate::creatures::eventai::movement::returning_home(ctx, target.guid)
        || crate::spell::is_immune_to_spell(ctx, caster.guid, target.guid, hdr, &spell.effects)
        || crate::spell::school_refuses_spell(ctx, caster.guid, target, hdr, true)
        || (caster.guid != target.guid
            && HitTable::by_class(hdr.damage_class).is_some_and(|table| {
                hit_roll(
                    ctx,
                    caster.guid,
                    caster.level.min(255) as u8,
                    target.guid,
                    table,
                    spell,
                    None,
                )
                .refuses_spell()
            }))
}

fn hit_roll(
    ctx: &ReducerContext,
    caster_guid: u64,
    level: u8,
    target_guid: u64,
    table: HitTable,
    spell: &LoadedSpell,
    strike: Option<&mut lyracore_protocol::codec::SwingContext>,
) -> AttackOutcome {
    let HitTable::Weapon { ranged } = table else {
        return if super::targeting::spell_misses(
            ctx,
            caster_guid,
            level,
            target_guid,
            &spell.header,
        ) {
            AttackOutcome::Miss
        } else {
            AttackOutcome::Normal
        };
    };
    let entities = ctx.db.game_world_entity();
    match (
        entities.guid().find(caster_guid),
        entities.guid().find(target_guid),
    ) {
        (Some(caster), Some(target)) => {
            let attack_type = if ranged {
                crate::combat::AttackType::Ranged
            } else {
                crate::combat::AttackType::Melee
            };
            let (roll, chances) = crate::combat::roll_attack(
                ctx,
                &caster,
                &target,
                attack_type,
                Some(
                    if strike.is_some() {
                        crate::combat::DeliveredSpell::queued_strike(Some(&spell.header))
                    } else {
                        crate::combat::DeliveredSpell::cast(&spell.header)
                    }
                    .crits_through(&spell.effects),
                ),
                crate::combat::target_faces(ctx, &caster, &target),
            );
            if let Some(context) = strike {
                context.can_dodge = chances.dodge > 0;
                context.can_parry = chances.parry > 0;
            }
            roll
        }
        _ => AttackOutcome::Normal,
    }
}

pub(super) fn answer_missed_impact(
    ctx: &ReducerContext,
    impact: &crate::PendingSpellImpact,
    spell: &LoadedSpell,
    harmful: bool,
) {
    use crate::spell::{
        proc, CAST_MISS_BLOCK, CAST_MISS_DODGE, CAST_MISS_EVADE, CAST_MISS_IMMUNE,
        CAST_MISS_IMMUNE2, CAST_MISS_MISS, CAST_MISS_PARRY, CAST_MISS_RESIST,
    };
    let (caster, unit) = (impact.caster_guid, impact.target_guid);
    let miss = impact.launch_miss;
    let roll = match miss {
        CAST_MISS_DODGE => AttackOutcome::Dodge,
        CAST_MISS_PARRY => AttackOutcome::Parry,
        CAST_MISS_BLOCK => AttackOutcome::Block,
        CAST_MISS_MISS => AttackOutcome::Miss,
        CAST_MISS_RESIST => AttackOutcome::Resist,
        CAST_MISS_IMMUNE | CAST_MISS_IMMUNE2 => AttackOutcome::Immune,
        _ => AttackOutcome::Evade,
    };
    if let Some(result) = match roll {
        AttackOutcome::Immune => Some(proc::PROC_EX_IMMUNE),
        AttackOutcome::Resist => Some(proc::PROC_EX_RESIST),
        AttackOutcome::Evade if miss == CAST_MISS_EVADE => Some(proc::PROC_EX_EVADE),
        _ => None,
    } {
        if impact.can_trigger {
            proc::run_no_damage_cast_pass(
                ctx,
                (caster, unit),
                spell,
                harmful,
                impact.secondary_target,
                proc::CastHit::Refused(result),
            );
        }
    } else if let Some(HitTable::Weapon { ranged }) = HitTable::of(&spell.header, &spell.effects) {
        let hit = impact.can_trigger.then(|| {
            let source = if ranged {
                crate::combat::HitSource::Ranged
            } else {
                crate::combat::HitSource::MeleeSpell
            };
            let mut hit = crate::combat::Hit::spell(source, impact.spell_id, false);
            hit.delayed = true;
            hit.secondary_target = impact.secondary_target;
            hit
        });
        answer_weapon_roll(ctx, caster, unit, roll, hit);
    }
    if harmful {
        engage_refusing_unit(
            ctx,
            caster,
            unit,
            &spell.header,
            miss,
            impact.aura_triggered,
        );
    }
}

/// The reacts and unlanded procs a weapon roll arms, as vmangos `Spell::DoAllEffectOnTarget`.
/// `hit` is the weapon roll's proc hit, `None` for a triggered cast, which raises no proc.
fn answer_weapon_roll(
    ctx: &ReducerContext,
    caster_guid: u64,
    target_guid: u64,
    roll: AttackOutcome,
    hit: Option<crate::combat::Hit>,
) {
    let entities = ctx.db.game_world_entity();
    if entities.guid().find(caster_guid).is_none() || entities.guid().find(target_guid).is_none() {
        return;
    }
    arm_avoidance_reacts(ctx, caster_guid, target_guid, roll);
    if let Some(hit) = hit {
        crate::spell::proc::run_unlanded_proc_pass(
            ctx,
            caster_guid,
            target_guid,
            &hit,
            roll,
            (0, 0),
        );
    }
}

fn arm_avoidance_reacts(
    ctx: &ReducerContext,
    caster_guid: u64,
    target_guid: u64,
    roll: AttackOutcome,
) {
    use crate::combat::{arm_react, ReactKind};
    if roll == AttackOutcome::Dodge {
        arm_react(ctx, caster_guid, ReactKind::Overpower);
    }
    match roll {
        AttackOutcome::Dodge | AttackOutcome::Parry | AttackOutcome::Block => {
            arm_react(
                ctx,
                target_guid,
                ReactKind::Defense {
                    attacker: caster_guid,
                    outcome: roll,
                },
            );
        }
        AttackOutcome::Normal
        | AttackOutcome::Crit
        | AttackOutcome::Miss
        | AttackOutcome::Glancing
        | AttackOutcome::Crushing
        | AttackOutcome::Immune
        | AttackOutcome::Resist
        | AttackOutcome::Evade => {}
    }
}

/// A magic roll's miss is a resist, as vmangos `MagicSpellHitResult` returns it.
pub(crate) fn cast_miss(roll: AttackOutcome, weapon: bool) -> u8 {
    match roll {
        AttackOutcome::Dodge => crate::spell::CAST_MISS_DODGE,
        AttackOutcome::Parry => crate::spell::CAST_MISS_PARRY,
        AttackOutcome::Miss if weapon => crate::spell::CAST_MISS_MISS,
        AttackOutcome::Miss | AttackOutcome::Resist => crate::spell::CAST_MISS_RESIST,
        AttackOutcome::Immune => crate::spell::CAST_MISS_IMMUNE,
        AttackOutcome::Evade => crate::spell::CAST_MISS_EVADE,
        AttackOutcome::Block => crate::spell::CAST_MISS_BLOCK,
        AttackOutcome::Normal
        | AttackOutcome::Crit
        | AttackOutcome::Glancing
        | AttackOutcome::Crushing => crate::spell::CAST_MISS_NONE,
    }
}

/// The targets whose selection skips a dead unit: all but the caster and the unit the cast names.
fn gathers_living(target: u8) -> bool {
    matches!(
        target,
        T_CASTER_PET
            | T_PARTY_AREA
            | T_RAID_AREA
            | T_TARGET_SUBGROUP
            | T_CHAIN_ALLY
            | T_TARGET_GROUP_CLASS
            | T_AREA_ENEMY
            | T_AREA_ALLY
            | T_AREA_NOT_HOSTILE
            | T_CHAIN_ENEMY
            | T_CONE_ENEMY
            | T_AREA_ENEMY_AT_CASTER
    )
}

fn is_alive(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .is_some_and(|e| !e.dead)
}

fn triggered_target_admitted(
    origin: CastOrigin,
    caster_guid: u64,
    target_guid: u64,
    target_alive: bool,
) -> bool {
    target_alive || (origin.allows_dead_self() && target_guid == caster_guid)
}

pub(crate) fn cast_triggered(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    level: u8,
    target_guid: u64,
) -> Result<(), String> {
    LoadedSpell::load(ctx, spell_id)?
        .cast_triggered(ctx, caster_guid, level, target_guid)
        .map_err(String::from)
}

impl LoadedSpell {
    /// A custom cast can replace base points on its own copy of the effects.
    pub(crate) fn cast_triggered(
        &self,
        ctx: &ReducerContext,
        caster_guid: u64,
        level: u8,
        target_guid: u64,
    ) -> Result<(), CastGateRefusal> {
        cast_triggered_with_origin(
            ctx,
            &CastRequest::new(caster_guid, self.header.spell_id, level, target_guid),
            self,
            CastOrigin::Triggered,
        )
    }
}

/// A Hunter Trap's spell, which the trap's owner casts at the unit that sprang it. The request's
/// `dest` is the trap, where vmangos `Spell::GetCastingObject` centres the spell's areas.
pub(crate) fn cast_from_trap(ctx: &ReducerContext, request: &CastRequest) -> Result<(), String> {
    let spell = LoadedSpell::load(ctx, request.spell_id)?;
    cast_triggered_with_origin(ctx, request, &spell, CastOrigin::Trap).map_err(String::from)
}

/// A unit's Triggered Cast on itself that the Aura update alone shows, such as a creature's addon
/// Aura or Honorless Target.
pub(crate) fn cast_unseen_on_self(
    ctx: &ReducerContext,
    unit_guid: u64,
    spell_id: u32,
    level: u8,
) -> Result<(), String> {
    cast_self_aura(ctx, unit_guid, spell_id, level, CastOrigin::Unseen)
}

pub(crate) fn cast_self_aura(
    ctx: &ReducerContext,
    unit_guid: u64,
    spell_id: u32,
    level: u8,
    origin: CastOrigin,
) -> Result<(), String> {
    let mut spell = LoadedSpell::load(ctx, spell_id)?;
    // A passive Aura of no duration holds until removed, as in `apply_spell_auras`.
    if spell.header.attributes & SPELL_ATTR_PASSIVE != 0 && spell.header.duration_ms == 0 {
        spell.header.duration_ms = u32::MAX;
    }
    cast_triggered_with_origin(
        ctx,
        &CastRequest::new(unit_guid, spell_id, level, unit_guid),
        &spell,
        origin,
    )
    .map_err(String::from)
}

/// `raising_spell` is the Spell whose hit raised the Proc Trigger casting it, zero for none.
pub(crate) fn cast_aura_triggered(
    ctx: &ReducerContext,
    source_spell: u32,
    caster_guid: u64,
    spell_id: u32,
    level: u8,
    target_guid: u64,
    raising_spell: u32,
) -> Result<(), CastGateRefusal> {
    cast_aura_trigger(
        ctx,
        &CastRequest::new(caster_guid, spell_id, level, target_guid),
        CastOrigin::AuraTriggered {
            source_spell,
            raising_spell,
            added_points: 0,
        },
    )
}

/// A Judgement's reward, which the attacker casts on itself with the Judgement Aura's amount added.
pub(crate) fn cast_judgement_reward(
    ctx: &ReducerContext,
    judgement: &crate::Aura,
    attacker_guid: u64,
    reward: u32,
    level: u8,
    raising_spell: u32,
) -> Result<(), CastGateRefusal> {
    cast_aura_trigger(
        ctx,
        &CastRequest::new(attacker_guid, reward, level, attacker_guid),
        CastOrigin::AuraTriggered {
            source_spell: judgement.spell_id,
            raising_spell,
            added_points: judgement.amount,
        },
    )
}

/// The cast of a periodic trigger Aura's tick, a channel's or a Ground Area's.
pub(crate) fn cast_periodic_trigger(
    ctx: &ReducerContext,
    source_spell: u32,
    request: &CastRequest,
) -> Result<(), CastGateRefusal> {
    let activation = crate::creatures::silithus_summons::Activation::prepare(
        ctx,
        request.caster_guid,
        source_spell,
        request.spell_id,
    )?;
    cast_aura_trigger(
        ctx,
        request,
        CastOrigin::AuraTriggered {
            source_spell,
            raising_spell: 0,
            added_points: 0,
        },
    )?;
    if let Some(activation) = activation {
        activation.activate(ctx, request.caster_guid)?;
    }
    Ok(())
}

pub(in crate::spell) fn custom_cast(
    ctx: &ReducerContext,
    request: CastRequest,
    origin: CastOrigin,
    amount: i32,
) -> Result<(), String> {
    let mut spell = LoadedSpell::load(ctx, request.spell_id)?;
    let first = spell
        .effects
        .iter_mut()
        .find(|e| e.effect_index == 0)
        .ok_or("custom cast lacks effect zero")?;
    first.base_points = amount;
    cast_triggered_with_origin(ctx, &request, &spell, origin).map_err(String::from)
}

pub(in crate::spell) fn cast_aura_trigger(
    ctx: &ReducerContext,
    request: &CastRequest,
    origin: CastOrigin,
) -> Result<(), CastGateRefusal> {
    let spell = LoadedSpell::load(ctx, request.spell_id)?;
    cast_triggered_with_origin(ctx, request, &spell, origin)
}

pub(crate) fn cast_chance_on_hit(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    level: u8,
    target_guid: u64,
    item_guid: u64,
) -> Result<(), String> {
    let spell = LoadedSpell::load(ctx, spell_id)?;
    let mut request = CastRequest::new(caster_guid, spell_id, level, target_guid);
    request.cast_item = Some(item_guid);
    cast_triggered_with_origin(ctx, &request, &spell, CastOrigin::ChanceOnHit).map_err(String::from)
}

impl LoadedSpell {
    /// Later on-use slots share the original item even if the direct cast spent its last copy.
    pub(crate) fn trigger_item_use(
        &self,
        ctx: &ReducerContext,
        request: &CastRequest,
        entry: u32,
    ) -> Result<(), CastGateRefusal> {
        let caster = request.caster_guid;
        if checks_ground_point(&self.effects, request.dest) {
            let unit = crate::helpers::live_entity(ctx, caster)?;
            let check = GateCheck {
                ctx,
                caster: &unit,
                spell: self,
                request,
                run: GateRun::Resolve(CastPhase::Trigger),
                target: None,
            };
            check.gate(CastGate::GroundPointLineOfSight)?;
            check.gate(CastGate::GroundPointRange)?;
            check.gate(CastGate::Guardian)?;
        }
        check_item_target(ctx, request, &self.effects, true)?;
        crate::items::check_item_lock(
            ctx,
            caster,
            &self.effects,
            request.item_target,
            Some(entry),
            true,
        )?;
        cast_triggered_with_item_entry(ctx, request, self, CastOrigin::Triggered, Some(entry))
    }
}

/// Preserve a triggered spell's destination or cast item without taking another charge.
pub(crate) fn cast_trigger_request(
    ctx: &ReducerContext,
    request: &CastRequest,
) -> Result<(), String> {
    let spell = LoadedSpell::load(ctx, request.spell_id)?;
    cast_triggered_with_origin(ctx, request, &spell, CastOrigin::Triggered).map_err(String::from)
}

pub(in crate::spell) fn cast_triggered_with_origin(
    ctx: &ReducerContext,
    request: &CastRequest,
    spell: &LoadedSpell,
    origin: CastOrigin,
) -> Result<(), CastGateRefusal> {
    cast_triggered_with_item_entry(ctx, request, spell, origin, None)
}

/// The spell with only those effects that the quest reward has still to give.
fn owed_part_of(
    ctx: &ReducerContext,
    request: &CastRequest,
    owed: u64,
    spell: &LoadedSpell,
) -> Result<LoadedSpell, String> {
    let header = &spell.header;
    let caster = request.caster_guid;
    // The highest roll, with the changes that `run_spell_effects` makes to it.
    let most = |e: &SpellEffect| {
        let points = effect_amount(
            e.base_points,
            e.die_sides,
            e.per_level,
            header.effect_level_delta(u32::from(request.level)),
            e.die_sides.max(1) as u32 - 1,
        );
        let points =
            crate::combo::effect_points(ctx, header, e, caster, request.target_guid, points);
        crate::spell::spell_modifier::effect_points(ctx, caster, header, e, points)
    };
    let owed = crate::quest::reward_spell::effects_to_cast(ctx, owed, spell, most)?;
    let effects = spell.effects.iter();
    Ok(LoadedSpell {
        header: header.clone(),
        effects: effects
            .filter(|e| owed & (1 << e.effect_index) != 0)
            .cloned()
            .collect(),
    })
}

fn cast_triggered_with_item_entry(
    ctx: &ReducerContext,
    request: &CastRequest,
    spell: &LoadedSpell,
    origin: CastOrigin,
    cast_item_entry: Option<u32>,
) -> Result<(), CastGateRefusal> {
    let caster_guid = request.caster_guid;
    let _link = TriggerLink::enter(
        ctx.timestamp,
        request.spell_id,
        origin.raised_by_proc(ctx, &spell.header),
        origin.raising_spell(),
    )?;
    let caster = ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster_guid)
        .ok_or_else(|| format!("caster {caster_guid} not in world"))?;
    let owed_part;
    let spell = if let Some(owed) = request.quest_reward {
        owed_part = owed_part_of(ctx, request, owed, spell)?;
        &owed_part
    } else {
        spell
    };
    let directed = crate::spell::dispel::directed(ctx, &caster, request.target_guid, spell);
    let spell = directed.as_ref().unwrap_or(spell);
    prepare_tonk_console(ctx, &caster, request.spell_id);
    check_unit_target(
        ctx,
        &caster,
        &spell.header,
        &spell.effects,
        request.target_guid,
    )?;
    if request.spell_id == 26656 {
        crate::mount::check_battle_tank(ctx, &caster, true)?;
    }
    if spell.effects.iter().any(|effect| effect.kind == A_MOUNTED) {
        crate::mount::check_mount_cast(ctx, &caster, &spell.header, true)?;
    } else if let Err(refusal) = super::rules::location(ctx, &caster, &spell.header) {
        // Spell::CheckCast checks the location even on a triggered cast. A
        // scripted child has no cast bar and reports its own result privately.
        if caster.is_player() && !matches!(origin, CastOrigin::Unseen) {
            crate::native::summon::cast_refused(ctx, caster_guid, request.spell_id, refusal.reason);
        }
        return Err(refusal);
    }
    // Spell.cpp:609-613,2850-2855,3681-3692. Missing mandatory
    // script targets finish the whole triggered spell before a sibling
    // effect can activate an object. DONT_REPORT still has a wire result.
    if spell.header.first_unit_target == 38
        && spell.effects.iter().any(|effect| {
            effect.effect_index == 0
                && effect.target == lyracore_shared::spell::taxonomy::T_SCRIPTED
                && select_targets(
                    ctx,
                    caster_guid,
                    request.target_guid,
                    effect,
                    request.dest,
                    &spell.header,
                    Selection::default(),
                )
                .is_empty()
        })
    {
        if caster.is_player() && !matches!(origin, CastOrigin::Unseen) {
            crate::native::summon::cast_refused(
                ctx,
                caster_guid,
                request.spell_id,
                CastRefusalReason::Unreported,
            );
        }
        return Err(CastGateRefusal::other(
            CastRefusalReason::Unreported,
            "no scripted target for triggered spell",
        ));
    }
    let _item_values =
        crate::native::inventory::spell_values(ctx, request.caster_guid, request.item_target);
    let settled = settle_cast(ctx, spell, request, origin).inspect_err(|refusal| {
        if caster.is_player() && !matches!(origin, CastOrigin::Unseen) {
            crate::native::summon::cast_refused(ctx, caster_guid, request.spell_id, refusal.reason);
        }
    })?;
    take_triggered_reagents(ctx, &caster, request, origin)?;
    if let Some(entry) =
        cast_item_entry.or_else(|| request.owned_cast_item(ctx).map(|item| item.entry))
    {
        super::cooldown::triggered_item(ctx, &caster, &spell.header, entry);
    }
    let launched = launch_cast(settled, &caster, request, None, false);
    run_spell_effects(ctx, spell, request, origin, None, launched, cast_item_entry);
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CreatureSpellStartMode {
    Direct,
    Triggered,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CreatureSpellCasterAdmission {
    Living,
    DeadCreatureCallback,
}

#[spacetimedb::table(accessor = game_creature_dead_callback_cast_admission)]
pub struct CreatureDeadCallbackCastAdmission {
    #[primary_key]
    #[unique]
    pub caster_guid: u64,
    pub spell_id: u32,
}

fn dead_callback_cast_admitted(ctx: &ReducerContext, caster_guid: u64, spell_id: u32) -> bool {
    ctx.db
        .game_creature_dead_callback_cast_admission()
        .caster_guid()
        .find(caster_guid)
        .is_some_and(|admission| admission.spell_id == spell_id)
}

fn put_dead_callback_cast_admission(ctx: &ReducerContext, caster_guid: u64, spell_id: u32) {
    let admissions = ctx.db.game_creature_dead_callback_cast_admission();
    let admission = CreatureDeadCallbackCastAdmission {
        caster_guid,
        spell_id,
    };
    if admissions.caster_guid().find(caster_guid).is_some() {
        admissions.caster_guid().update(admission);
    } else {
        admissions.insert(admission);
    }
}

pub(crate) fn clear_dead_callback_cast_admission(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
) {
    let admissions = ctx.db.game_creature_dead_callback_cast_admission();
    if admissions
        .caster_guid()
        .find(caster_guid)
        .is_some_and(|admission| admission.spell_id == spell_id)
    {
        admissions.caster_guid().delete(caster_guid);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CreatureSpellTarget {
    Unit(u64),
    None,
    CasterArea,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CreatureSpellStart {
    pub caster_guid: u64,
    pub caster_level: u8,
    pub spell_id: u32,
    pub mode: CreatureSpellStartMode,
    pub target: CreatureSpellTarget,
    pub interrupt_previous: bool,
    pub admission: CreatureSpellCasterAdmission,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CreatureSpellRoute {
    mode: CreatureSpellStartMode,
    target_guid: u64,
    interrupt_previous: bool,
    admission: CreatureSpellCasterAdmission,
}

fn creature_spell_route(request: CreatureSpellStart) -> CreatureSpellRoute {
    CreatureSpellRoute {
        mode: request.mode,
        target_guid: match request.target {
            CreatureSpellTarget::Unit(guid) => guid,
            CreatureSpellTarget::None | CreatureSpellTarget::CasterArea => 0,
        },
        interrupt_previous: request.interrupt_previous,
        admission: request.admission,
    }
}

pub(crate) fn start_creature_spell(
    ctx: &ReducerContext,
    request: CreatureSpellStart,
) -> Result<(), String> {
    start_creature_cast(ctx, request, None)
}

/// Starts a Spell List slot's cast, whose clock is the due time of its pass.
pub(crate) fn start_list_spell(
    ctx: &ReducerContext,
    request: CreatureSpellStart,
    pass_ms: u64,
) -> Result<(), String> {
    start_creature_cast(ctx, request, Some(pass_ms))
}

fn start_creature_cast(
    ctx: &ReducerContext,
    request: CreatureSpellStart,
    list_pass_ms: Option<u64>,
) -> Result<(), String> {
    let route = creature_spell_route(request);
    let spell = LoadedSpell::load(ctx, request.spell_id)?;
    // SpellCaster::CastSpell sets a supplied unit target even when it is the caster.
    // Destination spells use the target's position instead.
    const TARGET_FLAG_DEST_LOCATION: u32 = 0x40;
    let cast = CastRequest {
        explicit_self: route.target_guid == request.caster_guid
            && spell.header.required_targets & TARGET_FLAG_DEST_LOCATION == 0,
        list_pass_ms,
        ..CastRequest::new(
            request.caster_guid,
            request.spell_id,
            request.caster_level,
            route.target_guid,
        )
    };
    if route.interrupt_previous {
        if route.mode == CreatureSpellStartMode::Direct {
            let caster = ctx
                .db
                .game_world_entity()
                .guid()
                .find(request.caster_guid)
                .ok_or_else(|| format!("unknown caster {}", request.caster_guid))?;
            check_cast_gates(
                ctx,
                &caster,
                &spell,
                &cast,
                GateRun::InterruptPrecheck(route.admission),
            )?;
        }
        TriggerLink::check(ctx.timestamp, request.spell_id)?;
        crate::spell::break_channel(ctx, request.caster_guid);
    }
    match route.mode {
        CreatureSpellStartMode::Direct => begin_loaded_cast(ctx, &cast, &spell, route.admission)
            .map(|_| ())
            .map_err(Into::into),
        CreatureSpellStartMode::Triggered => {
            let origin = match route.admission {
                CreatureSpellCasterAdmission::Living => CastOrigin::Triggered,
                CreatureSpellCasterAdmission::DeadCreatureCallback => {
                    CastOrigin::DeadCreatureCallbackTriggered
                }
            };
            cast_triggered_with_origin(ctx, &cast, &spell, origin).map_err(String::from)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GateRun {
    /// A creature's interrupting cast, checked before it breaks the caster's channel.
    InterruptPrecheck(CreatureSpellCasterAdmission),
    /// A bot's cast readiness.
    Readiness(CreatureSpellCasterAdmission),
    Start(CreatureSpellCasterAdmission),
    Resolve(CastPhase),
}

impl GateRun {
    /// vmangos `Spell::CheckCast(strict)`: only the check at timed cast completion is not strict.
    fn is_strict(self) -> bool {
        self != Self::Resolve(CastPhase::Completion)
    }

    fn is_trigger_child(self) -> bool {
        self == Self::Resolve(CastPhase::Trigger)
    }
}

/// One cast Gate; [`cast_gate_order`] decides which Gates a run checks and in what order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CastGate {
    Standing,
    SpellReady,
    CasterAlive,
    CasterLevel,
    GlobalCooldown,
    NonCombat,
    Form,
    Stealth,
    Water,
    Mount,
    ReactWindow,
    Movement,
    TargetPartition,
    AuraInterruptTarget,
    TargetLevel,
    TaxiTarget,
    LineOfSight,
    PeacefulTarget,
    BuffRank,
    Tap,
    PlayerTarget,
    CasterPet,
    HumanoidTarget,
    TargetFaction,
    TargetImmunity,
    Behind,
    GroundPointLineOfSight,
    Location,
    Dagger,
    CastItem,
    SpellFocus,
    Reagents,
    ProductStorage,
    ItemTarget,
    RangedWeapon,
    Range,
    Facing,
    GroundPointRange,
    Power,
    CasterControl,
    Tame,
    Guardian,
    SummonTarget,
    SomethingToDispel,
    EffectData,
}

/// vmangos `Spell::CheckCast` order, cut down to the Gates LyraCore has.
const CHECK_CAST_ORDER: [CastGate; 45] = [
    CastGate::Standing,
    CastGate::SpellReady,
    CastGate::CasterAlive,
    CastGate::CasterLevel,
    CastGate::GlobalCooldown,
    CastGate::NonCombat,
    CastGate::Form,
    CastGate::Stealth,
    CastGate::Water,
    CastGate::Mount,
    CastGate::ReactWindow,
    CastGate::Movement,
    CastGate::TargetPartition,
    CastGate::AuraInterruptTarget,
    CastGate::TargetLevel,
    CastGate::TaxiTarget,
    CastGate::LineOfSight,
    CastGate::PeacefulTarget,
    CastGate::BuffRank,
    CastGate::Tap,
    CastGate::PlayerTarget,
    CastGate::CasterPet,
    CastGate::HumanoidTarget,
    CastGate::TargetFaction,
    CastGate::TargetImmunity,
    CastGate::Behind,
    CastGate::GroundPointLineOfSight,
    CastGate::Location,
    CastGate::Dagger,
    CastGate::CastItem,
    CastGate::SpellFocus,
    CastGate::Reagents,
    CastGate::ProductStorage,
    CastGate::ItemTarget,
    CastGate::RangedWeapon,
    CastGate::Range,
    CastGate::Facing,
    CastGate::GroundPointRange,
    CastGate::Power,
    CastGate::CasterControl,
    CastGate::Tame,
    CastGate::Guardian,
    CastGate::SummonTarget,
    CastGate::SomethingToDispel,
    CastGate::EffectData,
];

impl CastGate {
    /// vmangos `Spell::CheckCast` runs these only when `!m_IsTriggeredSpell`.
    fn skipped_by_trigger_child(self) -> bool {
        matches!(
            self,
            Self::Standing
                | Self::SpellReady
                | Self::CasterAlive
                | Self::GlobalCooldown
                | Self::NonCombat
                | Self::Form
                | Self::Stealth
                | Self::Water
                | Self::LineOfSight
                | Self::PeacefulTarget
                | Self::BuffRank
                | Self::Tap
                | Self::PlayerTarget
                | Self::ProductStorage
                | Self::Range
                | Self::Facing
                | Self::GroundPointRange
                | Self::Power
                | Self::CasterControl
                | Self::SomethingToDispel
        )
    }

    fn runs_in(self, run: GateRun) -> bool {
        if run.is_trigger_child() && self.skipped_by_trigger_child() {
            return false;
        }
        match self {
            Self::GlobalCooldown
            | Self::NonCombat
            | Self::Form
            | Self::Stealth
            | Self::PeacefulTarget
            | Self::PlayerTarget => run.is_strict(),
            // A completion checks power before every other Gate instead.
            Self::Power => run.is_strict(),
            // An instant checked line of sight at Start.
            Self::LineOfSight => matches!(
                run,
                GateRun::Readiness(_) | GateRun::Start(_) | GateRun::Resolve(CastPhase::Completion)
            ),
            Self::ItemTarget | Self::GroundPointLineOfSight | Self::GroundPointRange => {
                matches!(run, GateRun::Start(_) | GateRun::Resolve(_))
            }
            _ => true,
        }
    }
}

/// The Gates a run checks in order; a completion leads with power.
fn cast_gate_order(run: GateRun) -> impl Iterator<Item = CastGate> {
    let completion_first: &[CastGate] = if run.is_strict() {
        &[]
    } else {
        &[CastGate::Power]
    };
    completion_first.iter().copied().chain(
        CHECK_CAST_ORDER
            .into_iter()
            .filter(move |gate| gate.runs_in(run)),
    )
}

// Gate order decides which Refusal the client sees when two Gates would both refuse.
fn check_cast_gates(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &LoadedSpell,
    request: &CastRequest,
    run: GateRun,
) -> Result<(), CastGateRefusal> {
    let target = (request.target_guid != caster.guid)
        .then(|| ctx.db.game_world_entity().guid().find(request.target_guid))
        .flatten();
    let check = GateCheck {
        ctx,
        caster,
        spell,
        request,
        run,
        target: target.as_ref(),
    };
    cast_gate_order(run).try_for_each(|gate| check.gate(gate))?;
    if spell
        .effects
        .iter()
        .any(|effect| effect.kind == E_SCRIPTED && effect.p1 == 95)
    {
        crate::professions::check_skinning(
            ctx,
            caster,
            check.target,
            run == GateRun::Resolve(CastPhase::Completion),
        )?;
    }
    check_hunter_reaction(
        caster,
        request.spell_id,
        request.target_guid,
        crate::time::now_ms(ctx),
    )?;
    check_quest_item_script(
        request.spell_id,
        caster.is_player(),
        check.target.map(|unit| unit.entry),
        |aura| crate::spell::has_aura(ctx, caster.guid, aura),
        |event| crate::map_event::active(ctx, caster.map_id, caster.instance_id, event),
    )?;
    crate::spell::warlock::check_life_tap(ctx, caster, spell)?;
    if crate::spell::warlock::conflagrate(request.spell_id) {
        let unit = if request.target_guid == caster.guid {
            Some(caster)
        } else {
            check.target
        };
        crate::spell::warlock::check_conflagrate(ctx, caster.guid, unit.map(|u| u.guid))?;
    }
    Ok(())
}

fn check_pickpocket(
    target: Option<&WorldEntity>,
    has_pockets: impl FnOnce(u32) -> bool,
) -> Result<(), CastGateRefusal> {
    let Some(creature) =
        target.filter(|unit| !unit.dead && !unit.is_player() && !unit.has_character_owner())
    else {
        return Err(CastGateRefusal::new(
            CastRefusalKind::BadTargets,
            CastRefusalReason::BadTargets,
            "Pick Pocket requires a creature without a player owner",
        ));
    };
    if !has_pockets(creature.entry) {
        return Err(CastGateRefusal::other(
            CastRefusalReason::TargetNoPockets,
            "target has no pockets",
        ));
    }
    Ok(())
}

// spell_hunter.cpp checks the last attacker of the matching reaction even on completion.
fn check_hunter_reaction(
    caster: &WorldEntity,
    spell: u32,
    target: u64,
    now_ms: u64,
) -> Result<(), CastGateRefusal> {
    let (attacker, until) = match spell {
        1495 | 14269..=14271 => (caster.defense_target, caster.revenge_until_ms),
        19306 | 20909 | 20910 => (caster.hunter_parry_target, caster.hunter_parry_until_ms),
        _ => return Ok(()),
    };
    if target != 0 && target == attacker && crate::combat::react_window_active(until, now_ms) {
        return Ok(());
    }
    Err(CastGateRefusal::new(
        CastRefusalKind::BadTargets,
        CastRefusalReason::BadTargets,
        "spell requires the attacker that opened the Hunter's reaction",
    ))
}

// The quest items check again at completion, after the ordinary cast gates.
fn check_quest_item_script(
    spell: u32,
    player: bool,
    target_entry: Option<u32>,
    has_aura: impl Fn(u32) -> bool,
    event_active: impl FnOnce(u32) -> bool,
) -> Result<(), CastGateRefusal> {
    match spell {
        18153 if has_aura(18172) => Err(CastGateRefusal::other(
            CastRefusalReason::ItemNotReady,
            "Kodo Kombobulator already granted quest credit",
        )),
        16072 if event_active(3938) => Err(CastGateRefusal::other(
            CastRefusalReason::NotReady,
            "The Blackwood Corrupted event is already active",
        )),
        25720 if player && !has_aura(25688) => Err(CastGateRefusal::other(
            CastRefusalReason::TargetAuraState,
            "Place Loot requires Narain's Turban",
        )),
        21050 if target_entry != Some(13016) => Err(CastGateRefusal::new(
            CastRefusalKind::BadTargets,
            CastRefusalReason::BadTargets,
            "Melodious Rapture requires a Deeprun Rat",
        )),
        _ => Ok(()),
    }
}

fn water_refusal(flags: u32, swimming: bool, deep: bool) -> Option<CastRefusalReason> {
    use lyracore_shared::spell_custom::{BREAK_IN_WATER, BREAK_ON_LAND};
    if flags & BREAK_IN_WATER != 0 && (swimming || deep) {
        Some(CastRefusalReason::MountInDeepWater)
    } else if flags & BREAK_ON_LAND != 0 && !(swimming && deep) {
        Some(CastRefusalReason::OnlyUnderwater)
    } else {
        None
    }
}

#[test]
fn travel_and_aquatic_form_check_both_swimming_and_water_depth() {
    use lyracore_shared::spell_custom::{BREAK_IN_WATER, BREAK_ON_LAND};
    for (swimming, deep) in [(false, false), (true, false), (false, true), (true, true)] {
        assert_eq!(
            water_refusal(BREAK_IN_WATER, swimming, deep).is_none(),
            !swimming && !deep
        );
        assert_eq!(
            water_refusal(BREAK_ON_LAND, swimming, deep).is_none(),
            swimming && deep
        );
    }
}

fn terrain_refusal(attributes: u32, indoors: impl FnOnce() -> bool) -> Option<CastRefusalReason> {
    if attributes & (SPELL_ATTR_ONLY_INDOORS | SPELL_ATTR_ONLY_OUTDOORS) == 0 {
        return None;
    }
    match indoors() {
        true if attributes & SPELL_ATTR_ONLY_OUTDOORS != 0 => Some(CastRefusalReason::MountIndoors),
        false if attributes & SPELL_ATTR_ONLY_INDOORS != 0 => Some(CastRefusalReason::OnlyIndoors),
        _ => None,
    }
}

// Object.cpp:1986 and UnitDefines.h:59. Facing is waived strictly inside
// 1.4 yards, measured between the centers rather than the hitboxes.
pub(crate) fn spell_faces_target(orientation: f32, dx: f32, dy: f32) -> bool {
    dx * dx + dy * dy < 1.4 * 1.4
        || crate::geometry::in_arc(orientation, (dx, dy), std::f32::consts::PI)
}

#[test]
fn spell_facing_waives_only_close_targets_and_includes_the_side() {
    assert!(spell_faces_target(0.0, -1.39, 0.0));
    assert!(!spell_faces_target(0.0, -1.4, 0.0));
    assert!(!spell_faces_target(0.0, -1.0, 1.0));
    assert!(spell_faces_target(0.0, 0.0, 3.0));
    assert!(spell_faces_target(0.0, 3.0, 0.0));
}

struct GateCheck<'a> {
    ctx: &'a ReducerContext,
    caster: &'a WorldEntity,
    spell: &'a LoadedSpell,
    request: &'a CastRequest,
    run: GateRun,
    /// The unit target other than the caster, when it is in the world.
    target: Option<&'a WorldEntity>,
}

impl GateCheck<'_> {
    #[expect(
        clippy::too_many_lines,
        reason = "Keep cast gate dispatch exhaustive and aligned with the gate order"
    )]
    fn gate(&self, gate: CastGate) -> Result<(), CastGateRefusal> {
        let (ctx, caster, spell, request) = (self.ctx, self.caster, self.spell, self.request);
        let (hdr, effects) = (&spell.header, spell.effects.as_slice());
        let (spell_id, target_guid) = (request.spell_id, request.target_guid);
        let aims_at_ground_point = checks_ground_point(effects, request.dest);
        match gate {
            CastGate::Standing => check_standing(caster, hdr),
            CastGate::SpellReady => check_spell_ready(ctx, caster, hdr, request, self.run),
            CastGate::CasterAlive => self.check_caster_alive(),
            CastGate::CasterLevel => {
                // HandleUseItemOpcode checks the item's required level before starting its spell.
                if request.cast_item.is_none()
                    && level_gate_blocks(caster.is_player(), hdr.spell_level, request.level)
                {
                    return Err(CastGateRefusal::other(
                        CastRefusalReason::LevelTooLow,
                        format!(
                            "spell {spell_id} requires level {} (caster is level {})",
                            hdr.spell_level, request.level
                        ),
                    ));
                }
                Ok(())
            }
            CastGate::GlobalCooldown => check_global_cooldown(ctx, hdr, request),
            CastGate::Form => check_form(ctx, caster, spell),
            CastGate::Stealth => {
                // Check stealth before cast acceptance breaks it.
                const SPELL_ATTR_ONLY_STEALTHED: u32 = 0x0002_0000;
                if (hdr.attributes & SPELL_ATTR_ONLY_STEALTHED != 0
                    || hdr.cast_flags & CAST_FLAG_REQ_STEALTH != 0)
                    && !is_stealthed(ctx, caster.guid)
                {
                    return Err(CastGateRefusal::other(
                        CastRefusalReason::NotStealthed,
                        format!(
                            "spell {spell_id} requires stealth (caster {} is not stealthed)",
                            caster.guid
                        ),
                    ));
                }
                Ok(())
            }
            CastGate::Water => {
                if hdr.custom_flags
                    & (lyracore_shared::spell_custom::BREAK_IN_WATER
                        | lyracore_shared::spell_custom::BREAK_ON_LAND)
                    != 0
                {
                    let at = crate::world::position(ctx, caster);
                    let deep =
                        crate::terrain::liquid_at(ctx, caster.map_id, at).is_some_and(|liquid| {
                            crate::breath::swimming_depth(
                                at.z,
                                liquid.level,
                                crate::combat::reach::collision_height(ctx, caster),
                            )
                        });
                    if let Some(reason) = water_refusal(
                        hdr.custom_flags,
                        caster.movement_flags & lyracore_shared::movement_flags::SWIMMING != 0,
                        deep,
                    ) {
                        return Err(CastGateRefusal::other(
                            reason,
                            "spell requires different water depth",
                        ));
                    }
                }
                Ok(())
            }
            CastGate::NonCombat => {
                if hdr.non_combat()
                    && caster.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0
                {
                    return Err(CastGateRefusal::other(
                        CastRefusalReason::AffectingCombat,
                        format!("spell {spell_id} cannot be cast in combat"),
                    ));
                }
                Ok(())
            }
            CastGate::Mount => self.check_mount(),
            CastGate::ReactWindow => {
                super::rules::caster_state(ctx, caster, hdr.caster_aura_state)?;
                check_react_window(ctx, caster, hdr)
            }
            CastGate::Movement => {
                check_movement(caster, hdr)?;
                use lyracore_shared::spell::taxonomy::admission::*;
                if caster.is_player()
                    && hdr.admission_flags & CORRUPTED_MIND != 0
                    && !request.is_item_cast()
                    && !self.run.is_trigger_child()
                    && crate::spell::auras_on(ctx, caster.guid).any(|a| {
                        a.eff_kind == crate::spell::A_FLAG && a.eff_p1 == 112 && a.eff_p0 == 4327
                    })
                {
                    return Err(CastGateRefusal::other(
                        CastRefusalReason::Fizzle,
                        "Corrupted Mind prevents this cast",
                    ));
                }
                crate::creatures::hunter_pet::check_active_pet(ctx, caster, hdr)
            }
            CastGate::TargetPartition
                if (target_guid == caster.guid || names_no_target(request))
                    && hdr.admission_flags
                        & (lyracore_shared::spell::taxonomy::admission::FIRE_SHIELD
                            | lyracore_shared::spell::taxonomy::admission::ARCANE_MISSILES)
                        != 0 =>
            {
                Err(CastGateRefusal::other(
                    CastRefusalReason::BadTargets,
                    "this spell cannot target its caster",
                ))
            }
            CastGate::TargetPartition
                if matches!(
                    spell_id,
                    9455 | 14806 | 19773 | 21794 | 21866 | 23015 | 27583
                ) && super::targeting::nearby_script_target(
                    ctx,
                    caster.guid,
                    target_guid,
                    hdr,
                )
                .is_none() =>
            {
                Err(CastGateRefusal::other(
                    CastRefusalReason::BadTargets,
                    "no matching scripted creature".to_string(),
                ))
            }
            CastGate::TargetPartition => match self.target {
                // World coordinates are meaningful only within the same map and instance.
                Some(target)
                    if (caster.map_id, caster.instance_id)
                        != (target.map_id, target.instance_id) =>
                {
                    Err(CastGateRefusal::new(
                        CastRefusalKind::OtherPartition,
                        CastRefusalReason::OutOfRange,
                        format!(
                            "target on another map (caster {} != target {})",
                            caster.map_id, target.map_id
                        ),
                    ))
                }
                _ => Ok(()),
            },
            CastGate::AuraInterruptTarget => {
                if !hdr.negative() && applies_aura(effects) && !is_area_effect(effects) {
                    super::rules::aura_strength(
                        ctx,
                        if target_guid == 0 {
                            caster.guid
                        } else {
                            target_guid
                        },
                        spell_id,
                    )?;
                }
                check_aura_interrupt_target(ctx, &spell.header, effects, caster.guid, target_guid)
            }
            CastGate::TargetLevel => {
                if let Some(unit) = self
                    .target
                    .or_else(|| (target_guid == caster.guid).then_some(caster))
                {
                    super::rules::death_only(hdr, !unit.dead, self.run.is_trigger_child())?;
                }
                let level = if target_guid == caster.guid {
                    Some(caster.level)
                } else {
                    self.target.map(|target| target.level)
                };
                level.map_or(Ok(()), |level| {
                    crate::spell::source_behavior::check_target_level(hdr.min_target_level, level)?;
                    super::rules::maximum_level(hdr.max_target_level, level)
                })
            }
            CastGate::TaxiTarget => check_taxi_target(self.target, effects),
            CastGate::LineOfSight => check_targeted_los(ctx, caster, spell, target_guid),
            CastGate::PeacefulTarget => check_peaceful_target(hdr, effects, self.target),
            CastGate::BuffRank => {
                const ALLOW_LOW_LEVEL_BUFF: u32 = 0x8;
                if let Some(target) = self.target.filter(|target| {
                    caster.is_player()
                        && !request.is_item_cast()
                        && hdr.attributes_ex_2 & ALLOW_LOW_LEVEL_BUFF == 0
                        && target.level + 10 < u32::from(hdr.spell_level)
                        && crate::spell::area_aura::selects_buff_rank(spell)
                        && crate::spell::stacking::rank_of(ctx, spell_id) != 0
                }) {
                    return crate::spell::source_behavior::check_target_level(
                        u32::from(hdr.spell_level).saturating_sub(10),
                        target.level,
                    );
                }
                Ok(())
            }
            CastGate::Tap => match self.target {
                Some(target) => super::rules::tap(ctx, caster, target, hdr),
                None => Ok(()),
            },
            CastGate::PlayerTarget => match self.target {
                Some(target)
                    if hdr.attributes_ex_3 & SPELL_ATTR_EX3_ONLY_ON_PLAYER != 0
                        && !target.is_player()
                        && !is_area_effect(effects)
                        && effects.iter().any(|effect| targets_unit(effect.target)) =>
                {
                    Err(CastGateRefusal::other(
                        CastRefusalReason::BadTargets,
                        format!("spell {spell_id} requires a player target"),
                    ))
                }
                _ => Ok(()),
            },
            CastGate::CasterPet if aims_at_caster_pet(effects) => {
                let ignores_los = hdr.attributes_ex_2 & SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT != 0;
                crate::creatures::check_caster_pet(ctx, caster, ignores_los)
            }
            CastGate::CasterPet => Ok(()),
            CastGate::HumanoidTarget => match self.target {
                Some(target) if !super::rules::creature_allowed(ctx, hdr, target) => {
                    Err(CastGateRefusal::other(
                        if target.is_player() {
                            CastRefusalReason::TargetIsPlayer
                        } else {
                            CastRefusalReason::BadTargets
                        },
                        "spell cannot affect this creature type",
                    ))
                }
                Some(target)
                    if hdr.cast_flags & CAST_FLAG_INCAP_OPENER != 0
                        && !is_humanoid(ctx, target) =>
                {
                    Err(CastGateRefusal::other(
                        CastRefusalReason::BadTargets,
                        format!("spell {spell_id} can only target a Humanoid ({target_guid})"),
                    ))
                }
                _ => Ok(()),
            },
            CastGate::TargetFaction => {
                check_target_faction(ctx, caster, self.target, effects, target_guid, spell_id)
            }
            CastGate::TargetImmunity => check_target_aura_state(ctx, spell, caster.guid, request),
            CastGate::Behind => self.check_position(),
            CastGate::GroundPointLineOfSight
                if aims_at_ground_point
                    && hdr.attributes_ex_2 & SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT == 0 =>
            {
                check_ground_point_los(ctx, caster, request.dest)
            }
            CastGate::GroundPointLineOfSight => Ok(()),
            CastGate::Location => {
                if !effects.iter().any(|e| e.kind == A_MOUNTED) {
                    super::rules::location(ctx, caster, hdr)?;
                }
                if !self.run.is_trigger_child()
                    && caster.is_player()
                    && caster.is_flying()
                    && super::rules::needs_dismount(hdr.attributes)
                {
                    return Err(CastGateRefusal::other(
                        CastRefusalReason::NotOnTaxi,
                        "cannot cast in flight",
                    ));
                }
                Ok(())
            }
            CastGate::Dagger if caster.is_player() && hdr.equipped_item_class < 0 => {
                check_dagger(ctx, caster.guid, hdr)
            }
            CastGate::Dagger => Ok(()),
            CastGate::SpellFocus => check_spell_focus(ctx, caster, hdr, effects),
            CastGate::CastItem => {
                if !caster.is_player() {
                    return check_creature_weapon(effects, || {
                        crate::spell::is_disarmed(ctx, caster.guid)
                            && crate::creatures::presentation::has_weapon(ctx, caster.guid, false)
                    });
                }
                let completion = if self.run == GateRun::Resolve(CastPhase::Completion) {
                    let unit = if target_guid == caster.guid {
                        Some(caster)
                    } else {
                        self.target
                    };
                    unit.map(|target| (target, effects))
                } else {
                    None
                };
                check_cast_item(ctx, request, completion)?;
                check_item_requirements(ctx, request, hdr, self.run.is_trigger_child())
            }
            CastGate::Reagents => self.check_reagents(),
            CastGate::ProductStorage => self.check_product_storage(),
            CastGate::ItemTarget => {
                check_item_target(ctx, request, effects, self.run.is_strict())?;
                let resolves = matches!(
                    self.run,
                    GateRun::Resolve(CastPhase::Start | CastPhase::Completion)
                );
                crate::items::check_item_lock(
                    ctx,
                    caster.guid,
                    effects,
                    request.item_target,
                    request.owned_cast_item(ctx).map(|item| item.entry),
                    resolves,
                )
            }
            CastGate::RangedWeapon => {
                if caster.is_player() && is_ranged_weapon_strike(hdr, effects) {
                    check_ranged_weapon(ctx, caster.guid, hdr)?;
                }
                Ok(())
            }
            CastGate::Range => self.check_range(),
            CastGate::Facing => self.check_facing(),
            CastGate::GroundPointRange => self.check_ground_range(aims_at_ground_point),
            CastGate::Power => check_power(ctx, caster, spell, request),
            CastGate::CasterControl => {
                if let Some(reason) = crate::spell::immunity_purge::caster_control_reason(
                    ctx,
                    caster,
                    hdr,
                    effects,
                    // Spell::prepare calculates cast time only after its strict check.
                    !self.run.is_strict(),
                    || school_locked(ctx, request, hdr),
                ) {
                    return Err(CastGateRefusal::new(
                        CastRefusalKind::CannotAct,
                        reason,
                        format!("caster {} cannot act ({reason:?})", caster.guid),
                    ));
                }
                Ok(())
            }
            // vmangos checks a tame and a charm in one switch of `Spell::CheckCast`.
            CastGate::Tame => {
                let unit = self.target.or_else(|| {
                    (target_guid == caster.guid
                        && request.item_target.is_none()
                        && (request.dest.is_none() || request.explicit_self))
                        .then_some(caster)
                });
                super::rules::aura_target(
                    ctx,
                    caster,
                    hdr.admission_flags,
                    unit,
                    request.is_item_cast(),
                )?;
                if hdr.target_aura_state == 2 {
                    let victim = self
                        .target
                        .or_else(|| (target_guid == caster.guid).then_some(caster));
                    super::rules::low_health_target(victim)?;
                }
                super::rules::effect_checks(
                    ctx,
                    caster,
                    hdr,
                    effects,
                    self.target,
                    self.run.is_strict(),
                    self.run.is_trigger_child(),
                )?;
                crate::creatures::check_pet_gates(ctx, caster, hdr, effects, target_guid).and_then(
                    |()| crate::spell::charm::check(ctx, caster, hdr, effects, target_guid),
                )
            }
            CastGate::Guardian => effects
                .iter()
                .filter(|effect| effect.kind == E_SUMMON_GUARDIANS)
                .try_for_each(|effect| crate::creatures::guardian::check(ctx, caster, effect)),
            CastGate::SummonTarget => self.check_summon_target(),
            CastGate::SomethingToDispel => self.check_something_to_dispel(),
            CastGate::EffectData => check_effect_data(ctx, caster, spell),
        }
    }

    fn check_mount(&self) -> Result<(), CastGateRefusal> {
        if self.spell.header.spell_id == 26656 {
            crate::mount::check_battle_tank(self.ctx, self.caster, self.run.is_trigger_child())?;
        }
        check_reindeer(self.ctx, self.caster.guid, self.spell.header.spell_id)?;
        // Mounts have their own ordered death, water and terrain checks.
        if !self.spell.effects.iter().any(|e| e.kind == A_MOUNTED) {
            let caster = self.caster;
            if caster.is_player() {
                if let Some(reason) = terrain_refusal(self.spell.header.attributes, || {
                    let at = crate::world::position(self.ctx, caster);
                    crate::vmap::is_indoor(self.ctx, caster.map_id, at.x, at.y, at.z)
                })
                .filter(|_| !crate::auth::is_game_master(self.ctx, caster.guid))
                {
                    return Err(CastGateRefusal::other(
                        reason,
                        "spell cannot be cast in this location",
                    ));
                }
            }
            return Ok(());
        }
        crate::mount::check_mount_cast(
            self.ctx,
            self.caster,
            &self.spell.header,
            self.run.is_trigger_child(),
        )
    }

    fn check_product_storage(&self) -> Result<(), CastGateRefusal> {
        let recipient = product_recipient(&self.spell.effects, self.caster, self.target)?;
        product_storage(
            self.ctx,
            self.caster.guid,
            recipient,
            self.spell,
            self.request.level,
        )
        .map_err(|refusal| CastGateRefusal {
            item_refusal: Some(refusal),
            ..CastGateRefusal::other(
                CastRefusalReason::Unreported,
                format!(
                    "spell {} product cannot be stored: {}",
                    self.request.spell_id,
                    refusal.as_tag()
                ),
            )
        })
    }

    fn check_reagents(&self) -> Result<(), CastGateRefusal> {
        let (ctx, caster) = (self.ctx, self.caster);
        let phase = match self.run {
            GateRun::Resolve(phase) => phase,
            _ => CastPhase::Start,
        };
        CastReagents::of(ctx, caster, self.request, CastOrigin::Direct(phase)).check(
            ctx,
            caster,
            self.request.spell_id,
        )
    }

    /// vmangos `Spell::CheckRange` measures a spell aimed at the caster's pet to the pet.
    fn check_range(&self) -> Result<(), CastGateRefusal> {
        let (ctx, caster, hdr) = (self.ctx, self.caster, &self.spell.header);
        let pet = aims_at_caster_pet(&self.spell.effects)
            .then(|| crate::creatures::caster_pet(ctx, caster))
            .flatten();
        let Some(target) = pet.as_ref().or(self.target) else {
            return Ok(());
        };
        use lyracore_shared::spell::taxonomy::admission::*;
        if hdr.admission_flags & SELF_RANGE != 0 {
            return Ok(());
        }
        if hdr.admission_flags & COMBAT_RANGE != 0 {
            if target.guid == caster.guid
                || self.spell.uses_strike_damage()
                || self.spell.creature_melee_spell(caster.guid)
            {
                return Ok(());
            }
            if !self.faces(target) {
                return Err(CastGateRefusal::other(
                    CastRefusalReason::NotInFront,
                    "target must be in front of caster",
                ));
            }
            let moving = (caster.is_player() || target.is_player())
                && exceeds_leeway_speed(ctx, caster)
                && exceeds_leeway_speed(ctx, target);
            let modifier = crate::spell::source_behavior::modified_range(ctx, caster, hdr, 5.) - 5.;
            let reach = combat_reach(ctx, caster) + combat_reach(ctx, target);
            let distance = crate::world::position(ctx, caster)
                .dist_2d_sq(&crate::world::position(ctx, target));
            if !combat_spell_reaches(distance, reach, modifier, moving) {
                return Err(CastGateRefusal::new(
                    CastRefusalKind::OutOfRange,
                    CastRefusalReason::OutOfRange,
                    "outside combat reach",
                ));
            }
            return Ok(());
        }
        let minimum = unit_minimum(hdr.min_range_yd, caster.guid, target.guid);
        if hdr.range_yd == 0 && !minimum {
            return Ok(());
        }
        let dist = crate::world::distance_sq(ctx, caster, target).sqrt();
        use crate::combat::reach::combat_reach;
        let reach = combat_reach(ctx, caster) + combat_reach(ctx, target);
        if hdr.range_yd > 0 {
            let mut allowance = range_leeway_yd(self.run.is_strict(), caster.is_player());
            if (caster.is_player() || target.is_player())
                && exceeds_leeway_speed(ctx, caster)
                && exceeds_leeway_speed(ctx, target)
            {
                allowance += 2.66;
            }
            let range = crate::spell::source_behavior::modified_range(
                ctx,
                caster,
                hdr,
                hdr.range_yd as f32,
            );
            check_cast_range(RangeTarget::Unit, dist, range, reach + allowance)?;
        }
        if minimum {
            check_min_range("target", dist, hdr.min_range_yd, reach)?;
        }
        Ok(())
    }

    fn check_ground_range(&self, aims_at_ground_point: bool) -> Result<(), CastGateRefusal> {
        let (ctx, caster, hdr) = (self.ctx, self.caster, &self.spell.header);
        use lyracore_shared::spell::taxonomy::admission::*;
        if hdr.admission_flags & SELF_RANGE != 0
            || (hdr.admission_flags & COMBAT_RANGE != 0 && self.target.is_some())
        {
            return Ok(());
        }
        if !aims_at_ground_point && self.request.dest.is_none() {
            return Ok(());
        }
        let (x, y, z) = ground_point(self.request.dest)?;
        if !destination_only(self.request) {
            return Ok(());
        }
        let minimum = hdr.min_range_yd > 0.0;
        let at = crate::world::position(ctx, caster);
        let dist = distance_3d(at.x, at.y, at.z, x, y, z);
        let radius = crate::combat::reach::bounding_radius(ctx, caster);
        if hdr.range_yd > 0 {
            let allowance = range_leeway_yd(self.run.is_strict(), caster.is_player());
            let range = crate::spell::source_behavior::modified_range(
                ctx,
                caster,
                hdr,
                hdr.range_yd as f32,
            );
            check_cast_range(RangeTarget::Point, dist, range, radius + allowance)?;
        }
        if minimum {
            check_min_range("ground point", dist, hdr.min_range_yd, radius)?;
        }
        Ok(())
    }

    /// vmangos `Spell::CheckCast` with `SpellInternal::IsNonPeriodicDispel`.
    fn check_something_to_dispel(&self) -> Result<(), CastGateRefusal> {
        let effects = &self.spell.effects;
        if effects.is_empty()
            || !effects
                .iter()
                .all(|effect| effect.kind == E_DISPEL && effect.p1 == 0 && effect.radius_yd == 0.0)
        {
            return Ok(());
        }
        let target =
            if self.request.target_guid == self.caster.guid || names_no_target(self.request) {
                Some(self.caster)
            } else {
                self.target
            };
        target
            .ok_or(CastRefusalReason::NothingToDispel)
            .and_then(|target| {
                crate::spell::check_dispel_target(self.ctx, self.caster, target, self.spell)
            })
            .map_err(|reason| {
                CastGateRefusal::other(
                    reason,
                    format!(
                        "spell {} cannot dispel on {}",
                        self.request.spell_id, self.request.target_guid
                    ),
                )
            })
    }

    fn check_summon_target(&self) -> Result<(), CastGateRefusal> {
        // Ritual of Summoning places its portal for the caster's selection.
        // Its eventual summon spell checks the participant again independently.
        let ritual = self.request.spell_id == 698;
        let target_guid = if ritual {
            self.caster.target_guid
        } else if self
            .spell
            .effects
            .iter()
            .any(|effect| effect.kind == crate::spell::E_SUMMON_PLAYER)
        {
            self.request.target_guid
        } else {
            return Ok(());
        };
        let admission = crate::summoning_ritual::summon_refusal(self.ctx, self.caster, target_guid);
        // The script checks combat after membership and before dungeon or battleground restrictions.
        if ritual
            && admission != Err(CastRefusalReason::BadTargets)
            && self
                .ctx
                .db
                .game_world_entity()
                .guid()
                .find(target_guid)
                .is_some_and(|target| {
                    target.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0
                })
        {
            return Err(CastGateRefusal::other(
                CastRefusalReason::TargetInCombat,
                "ritual target is in combat",
            ));
        }
        admission.map_err(|reason| {
            CastGateRefusal::other(
                reason,
                format!(
                    "spell {} cannot summon {target_guid}",
                    self.request.spell_id
                ),
            )
        })
    }

    fn check_caster_alive(&self) -> Result<(), CastGateRefusal> {
        let caster = self.caster;
        let allow_dead_creature = match self.run {
            GateRun::InterruptPrecheck(admission)
            | GateRun::Readiness(admission)
            | GateRun::Start(admission) => {
                admission == CreatureSpellCasterAdmission::DeadCreatureCallback
            }
            GateRun::Resolve(_) => {
                dead_callback_cast_admitted(self.ctx, caster.guid, self.request.spell_id)
            }
        };
        if caster_life_allows(caster.is_player(), caster.dead, allow_dead_creature) {
            return Ok(());
        }
        Err(CastGateRefusal::new(
            CastRefusalKind::Dead,
            CastRefusalReason::CasterDead,
            format!("caster {} is dead", caster.guid),
        ))
    }

    fn check_facing(&self) -> Result<(), CastGateRefusal> {
        let caster = self.caster;
        match self.target {
            Some(target)
                if (caster.is_player()
                    && self.spell.header.admission_flags
                        & (lyracore_shared::spell::taxonomy::admission::SELF_RANGE
                            | lyracore_shared::spell::taxonomy::admission::COMBAT_RANGE)
                        == 0
                    && self.spell.header.custom_flags & custom::FACE_TARGET != 0
                    || super::friend_or_foe::needs_facing(
                        self.ctx,
                        caster,
                        target,
                        &self.spell.effects,
                    ))
                    && !self.faces(target) =>
            {
                Err(CastGateRefusal::other(
                    CastRefusalReason::NotInFront,
                    "target must be in front of caster",
                ))
            }
            _ => Ok(()),
        }
    }

    fn faces(&self, target: &WorldEntity) -> bool {
        let caster_at = crate::world::Position::for_cast(self.ctx, self.caster);
        let target_at = crate::world::position(self.ctx, target);
        spell_faces_target(
            caster_at.orientation,
            target_at.x - caster_at.x,
            target_at.y - caster_at.y,
        )
    }

    fn check_position(&self) -> Result<(), CastGateRefusal> {
        let (caster, hdr) = (self.caster, &self.spell.header);
        let target_guid = self.request.target_guid;
        if target_guid == caster.guid {
            return Ok(());
        }
        let requires_behind = hdr.cast_flags & CAST_FLAG_REQ_BEHIND != 0;
        if requires_behind || hdr.custom_flags & custom::BEHIND_TARGET != 0 {
            if let Some(target) = self.target {
                let caster_at = crate::world::position(self.ctx, caster);
                let target_at = crate::world::position(self.ctx, target);
                if !is_behind(
                    caster_at.x,
                    caster_at.y,
                    target_at.x,
                    target_at.y,
                    target_at.orientation,
                ) {
                    return Err(CastGateRefusal::other(
                        CastRefusalReason::NotBehind,
                        format!(
                            "spell {} must be cast from BEHIND the target ({target_guid})",
                            hdr.spell_id
                        ),
                    ));
                }
            } else if requires_behind {
                return Err(
                    format!("spell {} target {target_guid} not in world", hdr.spell_id).into(),
                );
            }
        }
        check_gouge(self.ctx, hdr, caster, self.target)
    }
}

// Spell::CheckCast identifies Gouge by the complete attribute word.
const GOUGE_ATTRIBUTES: u32 = 0x0015_0010;

impl LoadedSpell {
    /// Only a position failure that wins over all earlier gates sends SendInterrupted.
    /// Check the arc first so successful casts need no second pass through the gates.
    pub(crate) fn position_refusal(
        &self,
        ctx: &ReducerContext,
        caster: &WorldEntity,
        target_guid: u64,
    ) -> Option<CastRefusalReason> {
        if self.header.cast_flags & CAST_FLAG_REQ_BEHIND == 0
            && self.header.custom_flags & custom::BEHIND_TARGET == 0
            && self.header.attributes != GOUGE_ATTRIBUTES
        {
            return None;
        }
        let target = ctx.db.game_world_entity().guid().find(target_guid)?;
        let request = CastRequest::new(
            caster.guid,
            self.header.spell_id,
            caster.level as u8,
            target_guid,
        );
        let check = GateCheck {
            ctx,
            caster,
            spell: self,
            request: &request,
            run: GateRun::Start(CreatureSpellCasterAdmission::Living),
            target: Some(&target),
        };
        let failure = check.check_position().err()?;
        cast_gate_order(check.run)
            .take_while(|gate| *gate != CastGate::Behind)
            .try_for_each(|gate| check.gate(gate))
            .ok()?;
        Some(failure.reason)
    }
}

fn check_gouge(
    ctx: &ReducerContext,
    hdr: &Spell,
    caster: &WorldEntity,
    other: Option<&WorldEntity>,
) -> Result<(), CastGateRefusal> {
    if hdr.attributes == GOUGE_ATTRIBUTES {
        if let Some(target) = other {
            return check_gouge_arc(
                crate::world::position(ctx, caster),
                crate::world::position(ctx, target),
            );
        }
    }
    Ok(())
}

fn check_gouge_arc(
    caster: crate::world::Position,
    target: crate::world::Position,
) -> Result<(), CastGateRefusal> {
    if crate::geometry::in_arc(
        target.orientation,
        (caster.x - target.x, caster.y - target.y),
        std::f32::consts::PI,
    ) {
        return Ok(());
    }
    Err(CastGateRefusal::other(
        CastRefusalReason::CasterNotInFront,
        "caster must be in front of target",
    ))
}

fn check_reindeer(ctx: &ReducerContext, caster: u64, spell: u32) -> Result<(), CastGateRefusal> {
    if spell == 25860 && !crate::spell::auras_on(ctx, caster).any(|a| a.eff_kind == A_MOUNTED) {
        return Err(CastGateRefusal::other(
            CastRefusalReason::OnlyMounted,
            "Reindeer Transformation requires a mount",
        ));
    }
    Ok(())
}

fn check_unit_target(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    hdr: &Spell,
    effects: &[SpellEffect],
    target_guid: u64,
) -> Result<(), CastGateRefusal> {
    check_reindeer(ctx, caster.guid, hdr.spell_id)?;
    check_movement(caster, hdr)?;
    check_aura_interrupt_target(ctx, hdr, effects, caster.guid, target_guid)?;
    let other = (target_guid != caster.guid && target_guid != 0)
        .then(|| ctx.db.game_world_entity().guid().find(target_guid))
        .flatten();
    check_taxi_target(other.as_ref(), effects)?;
    check_target_faction(
        ctx,
        caster,
        other.as_ref(),
        effects,
        target_guid,
        hdr.spell_id,
    )?;
    super::rules::check_disarm(ctx, effects, other.as_ref())?;
    check_gouge(ctx, hdr, caster, other.as_ref())
}

fn applies_aura(effects: &[SpellEffect]) -> bool {
    effects
        .iter()
        .any(|effect| effect.kind & KIND_AURA_BIT != 0)
}

/// Approximates vmangos `IsAreaOfEffectSpell`: one target per effect, adds 29 and 54, misses 52.
pub(crate) fn is_area_spell(ctx: &ReducerContext, spell_id: u32) -> bool {
    let effects: Vec<SpellEffect> = ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(&spell_id)
        .collect();
    is_area_effect(&effects)
}

pub(crate) fn is_area_effect(effects: &[SpellEffect]) -> bool {
    effects.iter().any(|effect| {
        matches!(
            effect.target,
            T_AREA_ENEMY
                | T_AREA_ALLY
                | T_AREA_NOT_HOSTILE
                | T_CONE_ENEMY
                | T_PARTY_AREA
                | T_RAID_AREA
                | T_TARGET_SUBGROUP
                | T_TARGET_GROUP_CLASS
                | T_GROUND_AREA
                | T_GROUND_AREA_AT_CASTER
                | T_GROUND_AREA_AT_TARGET_POSITION
        )
    })
}

// vmangos Spell::CheckCast refuses a single-target Aura the current form or mount would cancel.
fn check_aura_interrupt_target(
    ctx: &ReducerContext,
    hdr: &Spell,
    effects: &[SpellEffect],
    caster_guid: u64,
    target_guid: u64,
) -> Result<(), CastGateRefusal> {
    let on_form = crate::spell::breaks_on_shapeshift(hdr.aura_interrupt);
    let on_mount = hdr.aura_interrupt & crate::spell::control::BREAK_ON_MOUNT != 0;
    if !(on_form || on_mount) || !applies_aura(effects) || is_area_effect(effects) {
        return Ok(());
    }
    let unit_guid = if target_guid == 0 {
        caster_guid
    } else {
        target_guid
    };
    if on_form
        && crate::form::active_form(ctx, unit_guid).is_some_and(|form| form.acts_as_shapeshifted)
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::BadTargets,
            format!(
                "spell {} cannot target unit {unit_guid} in a Form that acts as shapeshifted",
                hdr.spell_id
            ),
        ));
    }
    if on_mount
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(unit_guid)
            .is_some_and(|unit| unit.mount_display_id != 0)
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::BadTargets,
            format!(
                "spell {} cannot target mounted unit {unit_guid}",
                hdr.spell_id
            ),
        ));
    }
    Ok(())
}

// Spell::CheckCast checks standing-cancelled auras even on trigger children.
// Auto-repeat has its own route and permits toggling while moving.
fn check_movement(caster: &WorldEntity, hdr: &Spell) -> Result<(), CastGateRefusal> {
    if caster.is_player()
        && caster.movement_flags & lyracore_shared::movement_flags::MASK_MOVING != 0
        && hdr.aura_interrupt & crate::spell::control::BREAK_ON_STANDING != 0
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::Moving,
            "cannot cast while moving",
        ));
    }
    Ok(())
}

fn check_peaceful_target(
    hdr: &Spell,
    effects: &[SpellEffect],
    other: Option<&WorldEntity>,
) -> Result<(), CastGateRefusal> {
    const SPELL_ATTR_EX_ONLY_PEACEFUL_TARGETS: u32 = 0x100;
    if (hdr.attributes_ex & SPELL_ATTR_EX_ONLY_PEACEFUL_TARGETS != 0
        || hdr.cast_flags & CAST_FLAG_INCAP_OPENER != 0)
        && other.is_some_and(|unit| {
            unit.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0
        })
        && effects.iter().any(|effect| targets_unit(effect.target))
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::TargetAffectingCombat,
            format!("spell {} cannot target a unit IN COMBAT", hdr.spell_id),
        ));
    }
    Ok(())
}

fn check_taxi_target(
    other: Option<&WorldEntity>,
    effects: &[SpellEffect],
) -> Result<(), CastGateRefusal> {
    if other.is_some_and(WorldEntity::is_flying)
        && effects.iter().any(|effect| targets_unit(effect.target))
        && !effects
            .iter()
            .any(|effect| effect.kind == crate::spell::E_SUMMON_PLAYER)
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::BadTargets,
            "a taxi passenger cannot be a spell target",
        ));
    }
    Ok(())
}

/// An enemy target that reads the unit the cast names; a cone or an area at the caster reads none,
/// as vmangos `CheckCast` checks the named unit for an explicit negative target only.
fn names_enemy(target: u8) -> bool {
    matches!(target, T_TARGET_ENEMY | T_AREA_ENEMY | T_CHAIN_ENEMY)
}

fn check_target_faction(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    other: Option<&WorldEntity>,
    effects: &[SpellEffect],
    target_guid: u64,
    spell_id: u32,
) -> Result<(), CastGateRefusal> {
    if effects.iter().any(|e| e.kind == E_SCRIPTED && e.p1 == 75)
        && !other.is_some_and(|u| {
            !u.dead
                && !u.is_player()
                && ctx
                    .db
                    .game_creature_template()
                    .entry()
                    .find(u.entry)
                    .is_some_and(|t| {
                        t.creature_type == lyracore_shared::spell::taxonomy::MECHANICAL_TYPE
                    })
        })
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::BadTargets,
            "expected a living mechanical target",
        ));
    }
    if effects.iter().any(|effect| effect.kind == E_PICKPOCKET) {
        check_pickpocket(other, |entry| {
            ctx.db
                .game_creature_template()
                .entry()
                .find(entry)
                .is_some_and(|t| t.pickpocket_loot_id != 0)
        })?;
    }
    super::execute::check_target(ctx, spell_id, target_guid)?;
    // Target kinds determine faction eligibility; is_negative only describes aura polarity.
    if target_guid == caster.guid {
        return Ok(());
    }
    // Inert DBC markers can name ally targets even when the spell is hostile. A spell of flag
    // Auras alone, such as Unending Breath, names its targets with them, as vmangos reads every
    // effect's target.
    let only_flags = effects.iter().all(|e| e.kind == A_FLAG);
    let counts = |e: &&SpellEffect| e.kind != E_DUEL && (only_flags || e.kind != A_FLAG);
    let hits_enemy = effects.iter().filter(counts).any(|e| names_enemy(e.target));
    let hits_ally = effects
        .iter()
        .filter(counts)
        .any(|e| helps_units(e.target) && !crate::spell::priest::holy_nova_party_effect(e));
    if !(hits_enemy || hits_ally) {
        return Ok(());
    }
    let Some(target) = other else {
        return Ok(());
    };
    // vmangos `Unit::IsTargetableBy`: a caster no Character controls cannot single out a unit in
    // feign death for a harmful spell.
    let singles_out = effects
        .iter()
        .filter(counts)
        .any(|e| matches!(e.target, T_TARGET_ENEMY | T_CHAIN_ENEMY));
    let feigning = singles_out
        && !crate::spell::control::controlled_by_a_character(ctx, caster.guid)
        && crate::spell::control::feigns_death(ctx, target_guid);
    let friendly = !crate::combat::may_harm(ctx, caster, target)
        || (hits_enemy && !crate::combat::spell_targetable(ctx, caster, target, !singles_out))
        || feigning;
    let hostile = !crate::combat::may_help(ctx, caster, target);
    match faction_target_violation(hits_enemy, hits_ally, friendly, hostile) {
        Some(class) => Err(CastGateRefusal::other(
            CastRefusalReason::BadTargets,
            format!("spell {spell_id} targets {class}, so it cannot be cast on unit {target_guid}"),
        )),
        None => Ok(()),
    }
}

fn is_humanoid(ctx: &ReducerContext, target: &WorldEntity) -> bool {
    target.is_player()
        || ctx
            .db
            .game_creature_template()
            .entry()
            .find(target.entry)
            .is_some_and(|t| t.creature_type == HUMANOID_TYPE)
}

/// vmangos `Spell::CheckCast` reads a cooldown for a player only: a slot's repeat delay paces it.
fn paced_by_spell_list(ctx: &ReducerContext, request: &CastRequest, run: GateRun) -> bool {
    request.list_pass_ms.is_some()
        || (run == GateRun::Resolve(CastPhase::Completion)
            && crate::creatures::spell_list::is_casting(ctx, request.caster_guid, request.spell_id))
}

// vmangos d9173eca Spell::CheckCast, before cooldowns on both strict and final checks.
pub(crate) fn check_standing(caster: &WorldEntity, hdr: &Spell) -> Result<(), CastGateRefusal> {
    const ALLOW_WHILE_SITTING: u32 = 0x0800_0000;
    if caster.is_standing_up() || hdr.attributes & ALLOW_WHILE_SITTING != 0 {
        Ok(())
    } else {
        Err(CastGateRefusal::other(
            CastRefusalReason::NotStanding,
            "the caster must be standing",
        ))
    }
}

// vmangos `SpellCaster::IsSpellReady`: the spell's own cooldown, then its school lockout.
fn check_spell_ready(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    hdr: &Spell,
    request: &CastRequest,
    run: GateRun,
) -> Result<(), CastGateRefusal> {
    let caster_guid = caster.guid;
    let spell_id = hdr.spell_id;
    if hdr.attributes & SPELL_ATTR_PASSIVE == 0
        && hdr.cast_flags & CAST_FLAG_RANGED_AUTO_REPEAT == 0
        && crate::creatures::spell_list::uses_spell_cooldown(caster, || {
            crate::creatures::guardian::is_guardian(ctx, caster_guid)
        })
        && !paced_by_spell_list(ctx, request, run)
        && !crate::items::equip::spell_ready(
            ctx,
            caster_guid,
            spell_id,
            request.cooldown_category.unwrap_or(hdr.category),
        )
    {
        return Err(CastGateRefusal::new(
            CastRefusalKind::Cooldown,
            CastRefusalReason::NotReady,
            "spell not ready (cooldown)".to_string(),
        ));
    }
    if caster.is_player()
        && hdr.attributes & SPELL_ATTR_PASSIVE == 0
        && hdr.cast_flags & CAST_FLAG_RANGED_AUTO_REPEAT == 0
        && hdr.silenceable()
        && school_locked(ctx, request, hdr)
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::SchoolLocked,
            format!(
                "spell {spell_id} school {} is locked (interrupted) for caster {caster_guid}",
                hdr.school_mask
            ),
        ));
    }
    Ok(())
}

fn school_locked(ctx: &ReducerContext, request: &CastRequest, hdr: &Spell) -> bool {
    school_locked_at(ctx, request.caster_guid, hdr, request.clock(ctx))
}

pub(crate) fn school_locked_at(
    ctx: &ReducerContext,
    caster: u64,
    hdr: &Spell,
    now: Timestamp,
) -> bool {
    ctx.db
        .game_school_lockout()
        .by_caster()
        .filter(&caster)
        .any(|r| r.school & hdr.school_mask != 0 && r.until > now)
}

fn check_form(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &LoadedSpell,
) -> Result<(), CastGateRefusal> {
    let (hdr, spell_id) = (&spell.header, spell.header.spell_id);
    if crate::form::locked(ctx, caster.guid)
        && spell
            .effects
            .iter()
            .any(|effect| effect.kind == lyracore_shared::spell::taxonomy::A_SHAPESHIFT)
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::NotShapeshift,
            format!("spell {spell_id} cannot change a Form an Aura locks"),
        ));
    }
    let form = crate::form::shapeshift_state(ctx, caster);
    let requirement =
        crate::spell::FormRequirement::of(ctx, spell_id, form.map(|form| form.form_id));
    if let Some(refusal) = hdr.form_refusal(requirement, form) {
        let reason = match refusal {
            FormRefusal::NotShapeshift => CastRefusalReason::NotShapeshift,
            FormRefusal::OnlyShapeshift => CastRefusalReason::WrongStance,
        };
        return Err(CastGateRefusal::other(
            reason,
            format!("spell {spell_id} cannot be cast in the caster's current form ({form:?})"),
        ));
    }
    Ok(())
}

fn check_react_window(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    hdr: &Spell,
) -> Result<(), CastGateRefusal> {
    let spell_id = hdr.spell_id;
    let now_ms = crate::time::now_ms(ctx);
    if hdr.cast_flags & CAST_FLAG_REQ_OVERPOWER != 0
        && !crate::combat::react_window_active(caster.overpower_until_ms, now_ms)
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::ReactWindowClosed,
            format!(
                "spell {spell_id} requires an Overpower window (the target must have dodged your swing)"
            ),
        ));
    }
    if hdr.cast_flags & CAST_FLAG_REQ_REVENGE != 0
        && !crate::combat::react_window_active(caster.revenge_until_ms, now_ms)
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::ReactWindowClosed,
            format!(
                "spell {spell_id} requires a Revenge window (you must have dodged/parried/blocked)"
            ),
        ));
    }
    Ok(())
}

fn check_creature_weapon(
    effects: &[SpellEffect],
    disarmed_weapon: impl FnOnce() -> bool,
) -> Result<(), CastGateRefusal> {
    if effects.iter().any(|effect| effect.kind == E_WEAPON_STRIKE) && disarmed_weapon() {
        return Err(CastGateRefusal::other(
            CastRefusalReason::EquippedItem,
            "creature cannot use its weapon",
        ));
    }
    Ok(())
}

const REQUIRES_MAIN_HAND: u32 = 0x400;
const REQUIRES_OFF_HAND: u32 = 0x0100_0000;

fn equipment_failure(flags: u32, triggered: bool) -> CastRefusalReason {
    if triggered {
        CastRefusalReason::Unreported
    } else if flags & REQUIRES_MAIN_HAND != 0 {
        CastRefusalReason::EquippedItemClassMainhand
    } else if flags & REQUIRES_OFF_HAND != 0 {
        CastRefusalReason::EquippedItemClassOffhand
    } else {
        CastRefusalReason::EquippedItemClass
    }
}

// Item::IsFitToSpellRequirements includes the Minor Agility cloak data exception.
fn fits_spell(hdr: &Spell, template: &crate::ItemTemplate) -> bool {
    let fits =
        |mask: u32, value: u8| mask == 0 || mask & 1u32.checked_shl(value.into()).unwrap_or(0) != 0;
    if hdr.equipped_item_class != -1 {
        if hdr.spell_id == 13419 && template.inventory_type == crate::items::invtype::CLOAK {
            return true;
        }
        if (hdr.spell_id != 13419 && hdr.equipped_item_class != i32::from(template.class))
            || !fits(hdr.equipped_item_subclass_mask, template.subclass)
        {
            return false;
        }
    }
    hdr.cast_flags & lyracore_shared::spell::taxonomy::CAST_FLAG_ITEM_TARGET == 0
        || fits(hdr.equipped_item_inventory_mask, template.inventory_type)
}

fn item_target_failure(
    hdr: &Spell,
    template: &crate::ItemTemplate,
    slot: u8,
) -> Option<CastRefusalReason> {
    const HELD_ITEM_ONLY: u32 = 0x200;
    if !fits_spell(hdr, template) {
        Some(CastRefusalReason::EquippedItemClass)
    } else if hdr.attributes & HELD_ITEM_ONLY != 0 && slot != crate::items::equip_slot::MAINHAND {
        Some(CastRefusalReason::MainhandEmpty)
    } else {
        None
    }
}

fn check_item_requirements(
    ctx: &ReducerContext,
    request: &CastRequest,
    hdr: &Spell,
    triggered: bool,
) -> Result<(), CastGateRefusal> {
    use crate::items::equip_slot::{MAINHAND, OFFHAND, RANGED};
    if let Some(guid) = request
        .item_target
        .filter(|&g| !crate::gameobject::is_gameobject_guid(g))
    {
        let item = ctx.db.game_item_instance().guid().find(guid);
        let trade = item
            .as_ref()
            .is_some_and(|i| crate::trade::is_enchant_target(ctx, request.caster_guid, i));
        let fail = |reason| {
            CastGateRefusal::other(
                if triggered && !trade {
                    CastRefusalReason::Unreported
                } else {
                    reason
                },
                "invalid spell item target",
            )
        };
        let item = item
            .filter(|i| i.owner_guid == request.caster_guid || trade)
            .ok_or_else(|| fail(CastRefusalReason::ItemGone))?;
        let template = ctx
            .db
            .game_item_template()
            .entry()
            .find(item.entry)
            .ok_or_else(|| fail(CastRefusalReason::ItemGone))?;
        if let Some(reason) = item_target_failure(hdr, &template, item.slot) {
            return Err(fail(reason));
        }
        return Ok(());
    }
    if hdr.equipped_item_class < 0 {
        return Ok(());
    }
    let offhand = hdr.attributes_ex_3 & REQUIRES_OFF_HAND != 0;
    let ranged = hdr.attributes & SPELL_ATTR_USES_RANGED_SLOT != 0;
    let fits = crate::items::equipped_items(ctx, request.caster_guid).any(|item| {
        let slot = item.slot;
        let candidate = if hdr.equipped_item_class == 2 {
            slot == RANGED
                || (slot == MAINHAND && !offhand)
                || (slot == OFFHAND && (ranged || offhand))
        } else {
            hdr.equipped_item_class == 4 && (slot < MAINHAND || matches!(slot, OFFHAND | RANGED))
        };
        candidate
            && ctx
                .db
                .game_item_template()
                .entry()
                .find(item.entry)
                .is_some_and(|t| !crate::items::item_is_broken(&t, &item) && fits_spell(hdr, &t))
    });
    if !fits {
        return Err(CastGateRefusal::other(
            equipment_failure(hdr.attributes_ex_3, triggered),
            "required equipment is missing",
        ));
    }
    Ok(())
}

fn check_dagger(
    ctx: &ReducerContext,
    caster_guid: u64,
    hdr: &Spell,
) -> Result<(), CastGateRefusal> {
    if hdr.cast_flags & CAST_FLAG_REQ_DAGGER == 0 {
        return Ok(());
    }
    let has_dagger =
        crate::items::item_in_slot(ctx, caster_guid, crate::items::equip_slot::MAINHAND)
            .and_then(|inst| {
                let tmpl = ctx.db.game_item_template().entry().find(inst.entry)?;
                if crate::items::item_is_broken(&tmpl, &inst) {
                    return None;
                }
                Some(
                    tmpl.class == lyracore_shared::constants::starter_item::CLASS_WEAPON
                        && tmpl.subclass == crate::items::weapon_subclass::DAGGER,
                )
            })
            .unwrap_or(false);
    if !has_dagger {
        return Err(CastGateRefusal::other(
            CastRefusalReason::EquippedItemClassMainhand,
            format!(
                "spell {} requires a dagger equipped in the main hand (caster {caster_guid})",
                hdr.spell_id
            ),
        ));
    }
    Ok(())
}

fn missing_combo_reason(class: u8) -> CastRefusalReason {
    const WARRIOR: u8 = 1;
    if class == WARRIOR {
        CastRefusalReason::BadTargets
    } else {
        CastRefusalReason::NoComboPoints
    }
}

fn cost_requires_pool(
    pool: u8,
    player: bool,
    pet: impl FnOnce() -> bool,
    has_mana: impl FnOnce() -> bool,
) -> bool {
    use lyracore_shared::packing::power_type::{HEALTH, MANA};
    player || pool == HEALTH || (pool == MANA && has_mana()) || pet()
}

fn valid_cost_pool(pool: u8) -> bool {
    crate::world::power_pool::is_power_type(pool)
        || pool == lyracore_shared::packing::power_type::HEALTH
}

// vmangos `Spell::CheckPower`: combo points, then power.
fn check_power(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &LoadedSpell,
    request: &CastRequest,
) -> Result<(), CastGateRefusal> {
    let (hdr, effects) = (&spell.header, spell.effects.as_slice());
    let (spell_id, target_guid, caster_guid) = (hdr.spell_id, request.target_guid, caster.guid);
    if request.is_item_cast() {
        return Ok(());
    }
    if caster.is_player()
        && hdr.cast_flags & CAST_FLAG_COMBO_FINISHER != 0
        && spends_points_on_target(effects)
        && crate::combo::combo_points(ctx, caster_guid, target_guid) == 0
    {
        return Err(CastGateRefusal::other(
            missing_combo_reason(caster.class()),
            format!("spell {spell_id} needs combo points on target {target_guid}"),
        ));
    }
    if !valid_cost_pool(hdr.power_type) {
        return Err(CastGateRefusal::other(
            CastRefusalReason::Unreported,
            "unknown spell power type",
        ));
    }
    let power = caster.spendable_power(hdr.power_type);
    let cost = crate::spell::spell_cost(ctx, caster, hdr);
    let refuses = cost_requires_pool(
        hdr.power_type,
        caster.is_player(),
        || {
            crate::creatures::pet::is_pet(caster.guid, caster.owner_guid, || {
                crate::creatures::guardian::is_guardian(ctx, caster.guid)
            })
        },
        || caster.refuses_short_cost_in(hdr.power_type),
    );
    if cost_gate_blocks(refuses, power, cost) {
        return Err(CastGateRefusal::new(
            CastRefusalKind::InsufficientPower,
            cost_refusal_reason(hdr.power_type),
            format!("not enough power: have {power}, need {cost}"),
        ));
    }
    Ok(())
}

fn check_spell_focus(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    hdr: &Spell,
    effects: &[SpellEffect],
) -> Result<(), CastGateRefusal> {
    if hdr.spell_focus != 0
        && crate::creatures::spell_focus_near(ctx, caster, hdr.spell_focus, 10.0).is_none()
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::RequiresSpellFocus,
            "missing required spell focus",
        ));
    }
    effects
        .iter()
        .filter(|effect| effect.kind == E_SUMMON_HOSTILE)
        .try_for_each(|effect| {
            crate::creatures::check_hostile_summon(ctx, caster, hdr, effect).map(|_| ())
        })?;
    crate::spell::send_event::check_focus(ctx, caster, effects)
}

fn check_effect_data(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &LoadedSpell,
) -> Result<(), CastGateRefusal> {
    let (spell_id, effects) = (spell.header.spell_id, spell.effects.as_slice());
    // CheckScriptTargeting makes nearby object targets optional except for these quest spells.
    if matches!(spell_id, 15958 | 16447 | 24973)
        && effects.iter().any(|e| {
            e.kind == E_SCRIPTED
                && e.p1 == 86
                && super::targeting::activation_target(ctx, caster, &spell.header, e).is_none()
        })
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::BadTargets,
            "required spell object missing",
        ));
    }
    for effect in effects.iter().filter(|effect| effect.kind == E_BLINK) {
        if caster.is_player() && crate::battleground::blink_refused(ctx, caster.guid) {
            return Err(CastGateRefusal::other(
                CastRefusalReason::TryAgain,
                "Blink is unavailable until the battleground opens",
            ));
        }
        if effect.radius_yd <= 0.0 {
            return Err(CastGateRefusal::other(
                CastRefusalReason::Unreported,
                format!(
                    "spell {spell_id} (Blink) effect {} has no radius — teleport distance is unauthored data",
                    effect.effect_index
                ),
            ));
        }
    }
    if let Some(e) = effects.iter().find(|e| {
        e.kind == E_SCRIPTED
            && e.script_id != 0
            && !ctx
                .db
                .game_script()
                .script_id()
                .find(e.script_id)
                .is_some_and(|script| script.enabled)
    }) {
        return Err(CastGateRefusal::other(
            CastRefusalReason::Unreported,
            format!(
                "spell {spell_id} effect {} names script {} which is missing or disabled",
                e.effect_index, e.script_id
            ),
        ));
    }
    Ok(())
}

fn check_global_cooldown(
    ctx: &ReducerContext,
    hdr: &Spell,
    request: &CastRequest,
) -> Result<(), CastGateRefusal> {
    let (caster_guid, now) = (request.caster_guid, request.clock(ctx));
    if global_cooldown_end(ctx, caster_guid, hdr.gcd_category, now).is_some() {
        return Err(CastGateRefusal::new(
            CastRefusalKind::Cooldown,
            CastRefusalReason::NotReady,
            "spell not ready (global cooldown)".to_string(),
        ));
    }
    Ok(())
}

/// When the caster's global cooldown in `category` ends; `None` when none runs at `now`.
pub(crate) fn global_cooldown_end(
    ctx: &ReducerContext,
    caster_guid: u64,
    category: u32,
    now: Timestamp,
) -> Option<Timestamp> {
    ctx.db
        .game_global_cooldown()
        .by_caster_category()
        .filter((caster_guid, category))
        .map(|cooldown| cooldown.ready_at)
        .filter(|ready_at| now < *ready_at)
        .max()
}

/// An effect aimed at the caster's pet; the importer aims Dismiss Pet at the caster instead.
fn aims_at_caster_pet(effects: &[SpellEffect]) -> bool {
    effects
        .iter()
        .any(|effect| effect.target == T_CASTER_PET || effect.kind == E_DISMISS_PET)
}

fn targets_unit(target: u8) -> bool {
    matches!(
        target,
        T_TARGET_ENEMY
            | T_TARGET_ALLY
            | T_TARGET_ANY
            | T_AREA_ENEMY
            | T_AREA_ALLY
            | T_CHAIN_ENEMY
            | T_PARTY_AREA
            | T_RAID_AREA
            | T_AREA_NOT_HOSTILE
            | T_TARGET_SUBGROUP
            | T_CHAIN_ALLY
            | T_TARGET_GROUP_CLASS
            | T_GROUND_AREA
    )
}

fn targeted_los_applies(
    caster_guid: u64,
    target_guid: u64,
    hdr: &Spell,
    effects: &[SpellEffect],
) -> bool {
    target_guid != 0
        && target_guid != caster_guid
        && hdr.attributes_ex_2 & SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT == 0
        && effects.iter().any(|effect| targets_unit(effect.target))
}

fn check_targeted_los(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &LoadedSpell,
    target_guid: u64,
) -> Result<(), CastGateRefusal> {
    if !targeted_los_applies(caster.guid, target_guid, &spell.header, &spell.effects) {
        return Ok(());
    }
    let Some(target) = ctx.db.game_world_entity().guid().find(target_guid) else {
        return Ok(());
    };
    if (caster.map_id, caster.instance_id) != (target.map_id, target.instance_id) {
        return Ok(());
    }
    if !crate::nav::unit_los(
        ctx,
        caster,
        crate::world::position(ctx, caster).point(),
        target.guid,
        crate::world::position(ctx, &target).point(),
    ) {
        return Err(CastGateRefusal::new(
            CastRefusalKind::NoLineOfSight,
            CastRefusalReason::NoLineOfSight,
            format!("target {target_guid} is not in line of sight"),
        ));
    }
    Ok(())
}

pub(crate) fn check_cast_start_gates(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &LoadedSpell,
    target_guid: u64,
    admission: CreatureSpellCasterAdmission,
) -> Result<(), CastGateRefusal> {
    let request = CastRequest::new(
        caster.guid,
        spell.header.spell_id,
        caster.level as u8,
        target_guid,
    );
    check_cast_gates(ctx, caster, spell, &request, GateRun::Readiness(admission))
}

/// The Gates of a living creature's Spell List cast, read at the due time of its pass.
pub(crate) fn check_list_cast_gates(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &LoadedSpell,
    target_guid: u64,
    pass_ms: u64,
) -> Result<(), CastGateRefusal> {
    let request = CastRequest {
        list_pass_ms: Some(pass_ms),
        ..CastRequest::new(
            caster.guid,
            spell.header.spell_id,
            caster.level as u8,
            target_guid,
        )
    };
    let run = GateRun::Readiness(CreatureSpellCasterAdmission::Living);
    check_cast_gates(ctx, caster, spell, &request, run)
}

// Spell::CheckRange gives a completion extra distance independently of movement.
fn range_leeway_yd(strict: bool, caster_is_player: bool) -> f32 {
    match (strict, caster_is_player) {
        (true, true) => 1.25,
        (false, true) => 6.25,
        (true, false) => 0.0,
        (false, false) => 2.25,
    }
}

// Unit::GetXZFlagBasedSpeed uses lateral movement, not jumping or turning.
// The 1.12 walking, backward and backward swimming speeds are all below 4.97.
fn moving_fast(flags: u32, run: impl FnOnce() -> f32, swim: impl FnOnce() -> f32) -> bool {
    use lyracore_shared::movement_flags::{BACKWARD, STEERING, SWIMMING, WALK_MODE};
    if flags & STEERING == 0 || flags & BACKWARD != 0 {
        return false;
    }
    if flags & SWIMMING != 0 {
        swim() > 4.97
    } else {
        flags & WALK_MODE == 0 && run() > 4.97
    }
}

fn exceeds_leeway_speed(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    use crate::creatures::tick::game_creature_spline;
    use lyracore_shared::constants::speeds;
    let flags = if unit.is_player() {
        unit.movement_flags
    } else {
        ctx.db
            .game_creature_spline()
            .guid()
            .find(unit.guid)
            .map_or(0, |leg| {
                crate::combat::reach::leg_movement_flags(leg.dur_ms, leg.run)
            })
    };
    moving_fast(
        flags,
        || {
            if unit.is_player() {
                crate::native::movement_orders::confirmed(
                    ctx,
                    unit.guid,
                    lyracore_protocol::codec::ObservedSpeed::Run,
                )
                .unwrap_or_else(|| speeds::RUN * (unit.run_speed_mult_bp as f32 / 10_000.0))
            } else {
                crate::modifiers::effective_move_speed(
                    ctx,
                    unit.guid,
                    crate::modifiers::creature_run_speed(ctx, unit),
                )
            }
        },
        || {
            crate::native::movement_orders::confirmed(
                ctx,
                unit.guid,
                lyracore_protocol::codec::ObservedSpeed::Swim,
            )
            .unwrap_or_else(|| {
                crate::modifiers::swim_speed(
                    speeds::SWIM,
                    crate::modifiers::aura_amounts(ctx, unit.guid),
                )
            })
        },
    )
}

fn check_ground_point_los(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    dest: Option<(f32, f32, f32)>,
) -> Result<(), CastGateRefusal> {
    let point = ground_point(dest)?;
    let caster_at = crate::world::position(ctx, caster).point();
    if !crate::nav::unit_los(ctx, caster, caster_at, 0, point) {
        return Err(CastGateRefusal::new(
            CastRefusalKind::NoLineOfSight,
            CastRefusalReason::NoLineOfSight,
            "ground point is not in line of sight".to_string(),
        ));
    }
    Ok(())
}

/// Distract and target dummies require a point. Ground areas can also target a unit.
fn checks_ground_point(effects: &[SpellEffect], dest: Option<(f32, f32, f32)>) -> bool {
    requires_ground_point(effects)
        || (dest.is_some() && effects.iter().any(ground_area::places_area))
}

pub(crate) fn requires_ground_point(effects: &[SpellEffect]) -> bool {
    effects.iter().any(|effect| {
        effect.kind == E_DISTRACT
            || (effect.kind == lyracore_shared::spell::taxonomy::E_ADD_FARSIGHT
                && effect.target == lyracore_shared::spell::taxonomy::T_GROUND_AREA)
            || matches!(effect.spell_id, 1122 | 24670 | 4100 | 21688 | 14814)
            || (effect.kind == E_SUMMON_GUARDIANS
                && crate::creatures::target_dummy::summon_entry(effect.spell_id).is_some())
    })
}

fn ground_point(dest: Option<(f32, f32, f32)>) -> Result<(f32, f32, f32), CastGateRefusal> {
    dest.ok_or_else(|| {
        CastGateRefusal::new(
            CastRefusalKind::BadTargets,
            CastRefusalReason::BadTargets,
            "spell can only target a ground point".to_string(),
        )
    })
}

// Spell::CheckRange tests a destination alone only when all three coordinates are nonzero.
// apply_cast_spell_at represents an absent unit target by the caster.
fn destination_only(request: &CastRequest) -> bool {
    (request.target_guid == 0 || request.target_guid == request.caster_guid)
        && request.item_target.is_none()
        && request
            .dest
            .is_some_and(|(x, y, z)| x != 0.0 && y != 0.0 && z != 0.0)
}

fn unit_minimum(minimum: f32, caster: u64, target: u64) -> bool {
    minimum > 0.0 && caster != target
}

// GetCombatDistance discounts both units' reaches. IsWithinDist3d adds just the caster's
// bounding radius for a point. Neither minimum gets the extra yards allowed at completion.
fn check_min_range(what: &str, dist: f32, minimum: f32, size: f32) -> Result<(), CastGateRefusal> {
    if dist < minimum + size {
        return Err(CastGateRefusal::new(
            CastRefusalKind::OutOfRange,
            CastRefusalReason::TooClose,
            format!("{what} too close ({dist:.1} yd < {minimum} + {size:.1} yd)"),
        ));
    }
    Ok(())
}

enum RangeTarget {
    Unit,
    Point,
}

fn check_cast_range(
    target: RangeTarget,
    dist: f32,
    range_yd: f32,
    leeway_yd: f32,
) -> Result<(), CastGateRefusal> {
    let limit = range_yd + leeway_yd;
    let (what, outside) = match target {
        RangeTarget::Unit => ("target", dist > limit),
        RangeTarget::Point => ("ground point", dist >= limit),
    };
    if outside {
        return Err(CastGateRefusal::new(
            CastRefusalKind::OutOfRange,
            CastRefusalReason::OutOfRange,
            format!("{what} out of range ({dist:.1} yd, limit {limit:.1} yd)"),
        ));
    }
    Ok(())
}

// vmangos `PrepareForSpellSystem` aims a cast that names no unit, item or ground point at its
// caster (TARGET_FLAG_SELF).
fn names_no_target(request: &CastRequest) -> bool {
    request.target_guid == 0 && request.dest.is_none() && request.item_target.is_none()
}

fn check_target_aura_state(
    ctx: &ReducerContext,
    spell: &LoadedSpell,
    caster_guid: u64,
    request: &CastRequest,
) -> Result<(), CastGateRefusal> {
    let target_guid = if names_no_target(request) {
        caster_guid
    } else {
        request.target_guid
    };
    let (hdr, effects) = (&spell.header, spell.effects.as_slice());
    let Some(target) = (target_guid != 0)
        .then(|| ctx.db.game_world_entity().guid().find(target_guid))
        .flatten()
    else {
        return Ok(());
    };
    let refusal = |immune_to: &str| {
        Err(CastGateRefusal::other(
            CastRefusalReason::TargetAuraState,
            format!(
                "spell {} is refused: unit {target_guid} is immune to its {immune_to}",
                hdr.spell_id
            ),
        ))
    };
    super::druid::check_target(ctx, hdr.spell_id, target_guid)?;
    if crate::spell::refuses_helpful_spell(ctx, caster_guid, target_guid, hdr, effects) {
        return refusal("mechanic, dispel type or carried flag");
    }
    if !crate::spell::spell_is_harmful(hdr, effects)
        && crate::spell::school_refuses_spell(ctx, caster_guid, &target, hdr, false)
    {
        return refusal("school");
    }
    Ok(())
}

// SpellEntry::GetWeaponAttackType and Spell::TakeAmmo. Ranged spells
// can apply an aura or deal spell damage without a weapon strike effect.
fn takes_ammo(hdr: &Spell) -> bool {
    use crate::spell::proc::{DAMAGE_CLASS_MELEE, DAMAGE_CLASS_RANGED};
    const AUTO_REPEAT: u32 = 0x20;
    !matches!(hdr.spell_id, 2094 | 13099 | 13119 | 23577)
        && match hdr.damage_class {
            DAMAGE_CLASS_MELEE => false,
            DAMAGE_CLASS_RANGED => true,
            _ => hdr.attributes_ex_2 & AUTO_REPEAT != 0,
        }
}

fn is_ranged_weapon_strike(hdr: &Spell, effects: &[SpellEffect]) -> bool {
    hdr.attributes & SPELL_ATTR_USES_RANGED_SLOT != 0
        && effects.iter().any(|e| e.kind == E_WEAPON_STRIKE)
}

fn ranged_requirement(
    weapon: Option<u8>,
    has_thrown: impl FnOnce() -> bool,
) -> Result<(), CastRefusalReason> {
    match weapon {
        None => Err(CastRefusalReason::EquippedItem),
        Some(crate::items::weapon_subclass::THROWN) if !has_thrown() => {
            Err(CastRefusalReason::NoAmmo)
        }
        _ => Ok(()),
    }
}

fn check_ranged_weapon(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell: &Spell,
) -> Result<(), CastGateRefusal> {
    use crate::items::weapon_subclass as ws;
    const SPELL_ATTR_NEED_EXOTIC_AMMO: u32 = 0x08;
    const ITEM_FLAG_EXOTIC: u32 = 0x08;
    let spell_id = spell.spell_id;
    let weapon = crate::combat::equipped_ranged_weapon(ctx, caster_guid).map(|profile| profile.3);
    ranged_requirement(weapon, || {
        let item = crate::items::item_in_slot(ctx, caster_guid, crate::items::equip_slot::RANGED);
        item.is_some_and(|weapon| {
            let offered = crate::trade::offered_items(ctx, caster_guid);
            ctx.db
                .game_item_instance()
                .by_owner_guid()
                .filter(&caster_guid)
                .any(|i| {
                    i.entry == weapon.entry
                        && crate::items::is_carried_slot(i.slot)
                        && i.stack_count > 0
                        && !offered.contains(&i.guid)
                })
        })
    })
    .map_err(|reason| {
        CastGateRefusal::other(
            reason,
            if reason == CastRefusalReason::NoAmmo {
                "no thrown weapon remaining"
            } else {
                "ranged weapon required"
            },
        )
    })?;
    if let Some(launcher @ (ws::BOW | ws::GUN | ws::CROSSBOW)) = weapon {
        // CheckItems tests the selected template before compatibility and stack count.
        if spell.attributes & SPELL_ATTR_NEED_EXOTIC_AMMO != 0 {
            let chosen = crate::client_state::ammo(ctx, caster_guid);
            if chosen != 0
                && ctx
                    .db
                    .game_item_template()
                    .entry()
                    .find(chosen)
                    .is_some_and(|ammo| ammo.item_flags & ITEM_FLAG_EXOTIC == 0)
            {
                return Err(CastGateRefusal::other(
                    CastRefusalReason::NeedExoticAmmo,
                    format!("spell {spell_id} needs exotic ammo (caster {caster_guid})"),
                ));
            }
        }
        if crate::combat::find_ammo(ctx, caster_guid, launcher).is_none() {
            return Err(CastGateRefusal::other(
                CastRefusalReason::NoAmmo,
                format!("spell {spell_id} needs ammo (caster {caster_guid})"),
            ));
        }
    }
    Ok(())
}

// Slice and Dice pairs a self aura with an enemy-targeted dummy, so dummies do not count.
fn spends_points_on_target(effects: &[SpellEffect]) -> bool {
    effects.iter().any(|e| {
        e.effect_index == 0
            && e.kind != E_SCRIPTED
            && matches!(
                e.target,
                T_TARGET_ENEMY | T_TARGET_ALLY | T_TARGET_ANY | T_CHAIN_ALLY | T_TARGET_GROUP_CLASS
            )
    })
}

fn caster_life_allows(is_player: bool, dead: bool, dead_callback: bool) -> bool {
    !dead || (dead_callback && !is_player)
}

// Spell::CheckItems checks the selected instance for trade and charges, but
// Player::HasItemCount accepts any carried, untraded copy of the same entry.
fn check_cast_item(
    ctx: &ReducerContext,
    request: &CastRequest,
    completion: Option<(&WorldEntity, &[crate::SpellEffect])>,
) -> Result<(), CastGateRefusal> {
    let Some(item_guid) = request.cast_item else {
        return Ok(());
    };
    let offered = crate::trade::offered_items(ctx, request.caster_guid);
    let Some(item) = request.owned_cast_item(ctx).filter(|item| {
        !offered.contains(&item.guid)
            && (crate::items::is_carried_slot(item.slot) || crate::items::is_bank_slot(item.slot))
    }) else {
        return Err(CastGateRefusal::other(
            CastRefusalReason::ItemGone,
            format!("the cast item {item_guid} is gone"),
        ));
    };
    if crate::items::is_bank_slot(item.slot)
        && !lyracore_shared::item::CARRIED_SLOTS
            .into_iter()
            .flat_map(|slots| crate::items::items_in_slots(ctx, request.caster_guid, slots))
            .any(|copy| {
                copy.entry == item.entry && copy.stack_count > 0 && !offered.contains(&copy.guid)
            })
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::ItemNotReady,
            format!("no available carried copy of item {}", item.entry),
        ));
    }
    let template = ctx.db.game_item_template().entry().find(item.entry);
    check_cast_charges(
        template.as_ref(),
        crate::items::spent_charges(ctx, item_guid),
    )?;
    if let (Some(template), Some((unit, effects))) = (template.as_ref(), completion) {
        crate::items::check_consumable_completion(template, unit, effects)?;
    }
    Ok(())
}

fn check_cast_charges(
    template: Option<&crate::ItemTemplate>,
    spent: u32,
) -> Result<(), CastGateRefusal> {
    let template = template.ok_or_else(|| {
        CastGateRefusal::other(
            CastRefusalReason::ItemNotReady,
            "missing cast item template",
        )
    })?;
    if !crate::items::charges_remain(template, spent) {
        return Err(CastGateRefusal::other(
            CastRefusalReason::NoChargesRemain,
            "the cast item has no charges left",
        ));
    }
    Ok(())
}

fn product_recipient<'a>(
    effects: &[SpellEffect],
    caster: &'a WorldEntity,
    target: Option<&'a WorldEntity>,
) -> Result<&'a WorldEntity, CastGateRefusal> {
    if caster.is_player()
        && effects.iter().any(|e| {
            e.effect_index == 0
                && e.kind == E_CREATE_ITEM
                && matches!(e.target, T_TARGET_ALLY | T_TARGET_ANY | T_TARGET_ENEMY)
        })
    {
        if let Some(target) = target {
            if !target.is_player() {
                return Err(CastGateRefusal::other(
                    CastRefusalReason::BadTargets,
                    "item recipient must be a player",
                ));
            }
            return Ok(target);
        }
    }
    Ok(caster)
}

/// vmangos `Spell::CheckItems`: roll effect zero independently of the eventual creation.
fn product_storage(
    ctx: &ReducerContext,
    caster_guid: u64,
    recipient: &WorldEntity,
    spell: &LoadedSpell,
    level: u8,
) -> Result<(), lyracore_shared::item::ItemRefusal> {
    let Some(effect) = spell
        .effects
        .iter()
        .find(|effect| effect.effect_index == 0 && effect.kind == E_CREATE_ITEM)
        .filter(|_| recipient.is_player())
    else {
        return Ok(());
    };
    let hdr = &spell.header;
    let count = effect_amount(
        effect.base_points,
        effect.die_sides,
        effect.per_level,
        hdr.effect_level_delta(u32::from(level)),
        if effect.die_sides > 1 {
            crate::conformance_rolls::draw(
                ctx,
                crate::conformance_rolls::RollStream::Caster(caster_guid),
            )
        } else {
            0
        },
    )
    .max(1) as u32;
    let product = ctx
        .db
        .game_item_template()
        .entry()
        .find(crate::spell::warlock::product(ctx, recipient.guid, effect))
        .ok_or(lyracore_shared::item::ItemRefusal::ItemNotFound)?;
    crate::items::ItemStoragePlan::read(ctx, recipient.guid).can_store_new(ctx, &product, count)
}

pub(crate) fn targets_object(effects: &[SpellEffect]) -> bool {
    effects
        .iter()
        .any(|e| e.target == lyracore_shared::spell::taxonomy::T_GAMEOBJECT)
}

// Open Lock grants credit only when its object actually opens, including timed openings.
fn ordinary_object(effects: &[SpellEffect]) -> bool {
    targets_object(effects)
        && !effects
            .iter()
            .any(|e| e.kind == lyracore_shared::spell::taxonomy::E_OPEN_LOCK)
}

fn resolved_object(
    ctx: &ReducerContext,
    request: &CastRequest,
) -> Result<crate::GameObject, CastGateRefusal> {
    object_in_range(ctx, request, false)
}

fn object_in_range(
    ctx: &ReducerContext,
    request: &CastRequest,
    strict: bool,
) -> Result<crate::GameObject, CastGateRefusal> {
    use crate::game_gameobject;
    let missing =
        || CastGateRefusal::other(CastRefusalReason::BadTargets, "missing GameObject target");
    let guid = request
        .item_target
        .filter(|&g| crate::gameobject::is_gameobject_guid(g))
        .ok_or_else(missing)?;
    let caster = crate::helpers::live_entity(ctx, request.caster_guid)?;
    let object = ctx
        .db
        .game_gameobject()
        .guid()
        .find(guid)
        .filter(|go| {
            !go.despawned
                && go.map_id == caster.map_id
                && go.instance_id == caster.instance_id
                && crate::gameobject::script::visible_in_world(ctx, caster.guid, go.guid)
        })
        .ok_or_else(missing)?;
    let hdr = ctx
        .db
        .game_spell()
        .spell_id()
        .find(request.spell_id)
        .ok_or_else(missing)?;
    let at = crate::world::position(ctx, &caster);
    let distance = distance_3d(at.x, at.y, at.z, object.x, object.y, object.z);
    let radius = crate::combat::reach::bounding_radius(ctx, &caster);
    if hdr.range_yd > 0 {
        let range =
            crate::spell::source_behavior::modified_range(ctx, &caster, &hdr, hdr.range_yd as f32);
        check_cast_range(
            RangeTarget::Point,
            distance,
            range,
            radius + range_leeway_yd(strict, caster.is_player()),
        )?;
    } else {
        crate::gameobject::usable_go(ctx, caster.guid, guid).map_err(|_| missing())?;
    }
    Ok(object)
}

// vmangos Spell::CheckCast refuses a temporary enchantment without an item it may enchant.
fn check_item_target(
    ctx: &ReducerContext,
    request: &CastRequest,
    effects: &[SpellEffect],
    strict: bool,
) -> Result<(), CastGateRefusal> {
    if ordinary_object(effects) {
        object_in_range(ctx, request, strict)?;
    }
    if effects.iter().any(|effect| effect.kind == E_DISENCHANT) {
        let invalid = || {
            CastGateRefusal::other(
                CastRefusalReason::CannotDisenchant,
                "item cannot be disenchanted",
            )
        };
        let item = request
            .item_target
            .and_then(|guid| ctx.db.game_item_instance().guid().find(guid))
            .filter(|item| {
                crate::items::is_carried_slot(item.slot)
                    && !crate::trade::item_is_offered(ctx, request.caster_guid, item.guid)
            })
            .ok_or_else(invalid)?;
        crate::loot::disenchant_id(ctx, request.caster_guid, &item).map_err(|_| invalid())?;
    }
    let heavy_kit = request.spell_id == 2833;
    let permanent = effects.iter().find(|e| e.kind == E_ENCHANT_ITEM);
    if !heavy_kit
        && permanent.is_none()
        && !effects.iter().any(|e| e.kind == E_ENCHANT_ITEM_TEMPORARY)
    {
        return Ok(());
    }
    let missing = || {
        CastGateRefusal::other(
            CastRefusalReason::ItemGone,
            "enchantment needs a carried item target",
        )
    };
    let item = request
        .item_target
        .and_then(|guid| ctx.db.game_item_instance().guid().find(guid))
        .filter(|item| {
            crate::items::is_carried_slot(item.slot)
                && (item.owner_guid == request.caster_guid
                    || crate::trade::is_enchant_target(ctx, request.caster_guid, item))
        })
        .ok_or_else(missing)?;
    if let Some(effect) = permanent {
        if item.owner_guid == request.caster_guid {
            if crate::trade::item_is_offered(ctx, item.owner_guid, item.guid) {
                return Err(CastGateRefusal::other(
                    CastRefusalReason::NotTradeable,
                    "item offered in trade",
                ));
            }
            if !crate::items::is_known_enchant(ctx, effect.p0 as u32) {
                return Err(CastGateRefusal::other(
                    CastRefusalReason::EnchantError,
                    "missing permanent enchantment",
                ));
            }
        }
    }
    if permanent.is_some() || heavy_kit {
        let template = ctx
            .db
            .game_item_template()
            .entry()
            .find(item.entry)
            .ok_or_else(missing)?;
        if heavy_kit {
            check_heavy_armor_kit(template.item_level)?;
        } else if ctx
            .db
            .game_spell()
            .spell_id()
            .find(request.spell_id)
            .is_some_and(|spell| u32::from(template.item_level) < spell.base_level)
        {
            return Err(CastGateRefusal::other(
                CastRefusalReason::TargetLevelTooLow,
                "item level below enchantment requirement",
            ));
        }
    }
    Ok(())
}

fn check_heavy_armor_kit(item_level: u8) -> Result<(), CastGateRefusal> {
    if item_level < 15 {
        return Err(CastGateRefusal::other(
            CastRefusalReason::TargetLevelTooLow,
            "Heavy Armor Kit requires item level 15",
        ));
    }
    Ok(())
}

// DarkmoonSteamTonkControlConsoleScript::OnInit frees the pet slot before the
// summon gates. Keep a Hunter pet current so it can return on world entry.
fn prepare_tonk_console(ctx: &ReducerContext, caster: &WorldEntity, spell_id: u32) {
    if crate::spell::tonk::releases_pet(spell_id, caster.is_player(), || {
        crate::creatures::pet_of(ctx, caster.guid).is_some()
    }) {
        crate::creatures::despawn_pets_on_departure(ctx, caster.guid);
    }
}

pub(crate) fn begin_cast(
    ctx: &ReducerContext,
    request: &CastRequest,
    admission: CreatureSpellCasterAdmission,
) -> Result<CastStart, CastGateRefusal> {
    let spell = LoadedSpell::load(ctx, request.spell_id)?;
    begin_loaded_cast(ctx, request, &spell, admission)
}

pub(crate) fn begin_loaded_cast(
    ctx: &ReducerContext,
    request: &CastRequest,
    spell: &LoadedSpell,
    admission: CreatureSpellCasterAdmission,
) -> Result<CastStart, CastGateRefusal> {
    let CastRequest {
        caster_guid,
        spell_id,
        ..
    } = *request;
    let hdr = &spell.header;

    let caster = crate::helpers::live_entity(ctx, caster_guid)?;
    let directed = crate::spell::dispel::directed(ctx, &caster, request.target_guid, spell);
    let spell = directed.as_ref().unwrap_or(spell);
    prepare_tonk_console(ctx, &caster, spell_id);
    check_cast_gates(ctx, &caster, spell, request, GateRun::Start(admission)).map_err(
        |mut refusal| {
            // Item use otherwise collapses these spell script refusals to an inventory error.
            if request.is_item_cast()
                && matches!(
                    (spell_id, refusal.reason),
                    (2833, CastRefusalReason::TargetLevelTooLow)
                        | (16072, CastRefusalReason::NotReady)
                )
            {
                refusal.item_refusal = Some(lyracore_shared::item::ItemRefusal::CastRefused {
                    spell: spell_id,
                    reason: refusal.reason.failure_code(),
                });
            }
            refusal
        },
    )?;
    TriggerLink::check(ctx.timestamp, spell_id)?;
    crate::spell::charm::dismiss_before_cast(ctx, &caster, hdr, &spell.effects);

    let cast_time = || {
        crate::spell::spell_modified_value(
            ctx,
            caster_guid,
            SPELLMOD_OP_CASTING_TIME,
            hdr,
            hdr.ranked_cast_time(ctx, &caster),
        )
    };

    // Spell.cpp:3432–3441,7613. A direct creature channel with a windup
    // first occupies the generic slot. Recasting the same channel leaves
    // the old one ticking until the new preparation succeeds.
    let channel_cast = (hdr.channelled()
        && admission == CreatureSpellCasterAdmission::Living
        && lyracore_shared::guid::is_unit(caster_guid))
    .then(cast_time);
    // SpellCaster::SetCurrentCastedSpell leaves the channel running when
    // a strike takes the separate CURRENT_MELEE_SPELL slot.
    let melee = admission == CreatureSpellCasterAdmission::Living
        && spell.creature_melee_spell(caster_guid);
    if !melee && !spell.uses_strike_damage() {
        if channel_cast.is_some_and(|ms| ms != 0)
            && crate::spell::control::channel_spell_ids(ctx, caster_guid).contains(&spell_id)
        {
            crate::spell::control::interrupt_cast(ctx, caster_guid);
        } else {
            break_channel(ctx, caster_guid);
        }
    }
    if admission == CreatureSpellCasterAdmission::DeadCreatureCallback {
        put_dead_callback_cast_admission(ctx, caster_guid, spell_id);
    }

    let cast_ms = channel_cast.unwrap_or_else(cast_time);
    if melee {
        // SpellCaster.cpp:1917 and Spell.cpp:3482–3494,4104. Direct AI casts,
        // pet commands and autocasts share the melee slot. No generic wake.
        crate::combat::queued_strike::interrupt_of(ctx, caster_guid);
        crate::combat::queued_strike::queue(ctx, caster_guid, spell_id);
        super::cooldown::start_queued_global(ctx, caster_guid, hdr, request.clock(ctx));
        announce_start(ctx, request, hdr, cast_ms);
        return Ok(CastStart::Resolved);
    }

    // InstantCastScript resets the timer for Big Bronze Bomb and Goblin Mortar on start.
    let instant = cast_ms == 0 || matches!(spell_id, 4067 | 13237);
    if instant || (hdr.channelled() && channel_cast.is_none()) {
        let result =
            resolve_loaded_cast(ctx, request, spell, CastPhase::Start, crate::time::now(ctx));
        clear_dead_callback_cast_admission(ctx, caster_guid, spell_id);
        return result.map(|_| CastStart::Resolved);
    }

    if caster.is_player()
        && super::rules::needs_dismount(hdr.attributes)
        && !spell.effects.iter().any(|e| e.kind == A_MOUNTED)
    {
        crate::mount::dismount(ctx, caster_guid);
    }
    let fire_at = crate::time::now(ctx)
        .checked_add(TimeDuration::from_micros((cast_ms as i64) * 1000))
        .unwrap_or(crate::time::now(ctx));
    let pending = ctx.db.game_pending_cast();
    let stale: Vec<u64> = pending
        .by_caster()
        .filter(&caster_guid)
        .map(|p| p.scheduled_id)
        .collect();
    for id in stale {
        pending.scheduled_id().delete(id);
    }
    // The preparing cast replaces a travelling spell in the generic slot.
    crate::spell::control::release_generic_launch(ctx, caster_guid);
    let cast = pending.insert(PendingCast::scheduled(
        request,
        crate::time::schedule_time(ctx, fire_at),
        cast_ms,
        crate::time::now(ctx),
    ));
    super::cooldown::start_cast_global(ctx, &caster, hdr, request.clock(ctx), cast.scheduled_id);
    announce_start(ctx, request, hdr, cast_ms);
    Ok(CastStart::Started(CastHandle::from_row(ctx, cast)))
}

// Spell.cpp:3472 stops a pet when preparing a channel.
fn stop_channeling_pet(ctx: &ReducerContext, guid: u64) {
    let Some(pet) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    if crate::creatures::pet::is_pet(guid, pet.owner_guid, || {
        crate::creatures::guardian::is_guardian(ctx, guid)
    }) {
        crate::creatures::leg::stop_interruptible(ctx, pet);
    }
}

fn announce_start(ctx: &ReducerContext, request: &CastRequest, hdr: &Spell, cast_ms: u32) {
    let caster_guid = request.caster_guid;
    let spell_id = request.spell_id;
    crate::spell::control::break_auras_on_action(ctx, caster_guid, hdr);
    if cast_ms != 0 && hdr.channelled() && lyracore_shared::guid::is_unit(caster_guid) {
        stop_channeling_pet(ctx, caster_guid);
    }
    crate::SpellCastEvent::insert_at(
        ctx,
        SpellCastEvent {
            target_guid: cast_packet_target(ctx, request),
            cast_time_ms: cast_ms,
            ..SpellCastEvent::signal(ctx, caster_guid, spell_id, SpellCastEventKind::Start)
        },
        crate::native::spell::GoDelivery::Start {
            explicit_self: request.explicit_self,
            extras: request.extras.clone(),
            item: request.cast_item,
            destination: request.dest,
        },
    );
}

#[cfg(test)]
mod ground_point_tests {
    use super::*;

    #[test]
    fn a_direct_tame_announces_its_channel_at_launch_without_a_periodic_aura() {
        let mut hdr = Spell {
            cast_flags: crate::spell::CAST_FLAG_CHANNELED,
            duration_ms: 10_000,
            ..Spell::blank(1515, "Tame")
        };
        let tame = SpellEffect {
            kind: E_TAME_CREATURE,
            ..SpellEffect::blank(1515, 0)
        };
        let periodic = SpellEffect {
            kind: crate::spell::A_PERIODIC_TRIGGER,
            ..SpellEffect::blank(1515, 0)
        };
        assert!(direct_tame_channel(&hdr, std::slice::from_ref(&tame)));
        assert!(!direct_tame_channel(&hdr, &[periodic]));
        hdr.cast_flags = 0;
        assert!(!direct_tame_channel(&hdr, &[tame]));
    }

    #[test]
    fn only_immediate_instakill_and_spawn_send_go_after_effects() {
        for (kind, p1, deferred) in [
            (lyracore_shared::spell::taxonomy::E_INSTAKILL, 0, true),
            (E_SCRIPTED, 1, true),
            (E_SCRIPTED, 46, true),
            (E_SCRIPTED, 77, false),
            (E_DAMAGE, 1, false),
        ] {
            let mut hdr = Spell::blank(11504, "Test");
            let effects = [
                SpellEffect::blank(11504, 0),
                SpellEffect {
                    kind,
                    p1,
                    ..SpellEffect::blank(11504, 1)
                },
            ];
            assert_eq!(go_after_effects(&hdr, &effects), deferred);
            hdr.speed_yps = 10.0;
            assert!(!go_after_effects(&hdr, &effects));
        }
    }

    #[test]
    fn follow_ups_visit_only_units_that_already_arrived() {
        let mut hits = vec![(1, 3), (2, 5), (3, 1), (4, 2)];
        retain_arrivals(&mut hits, &[2, 4]);
        assert_eq!(hits, [(1, 3), (3, 1)]);
    }

    fn reach(dist: f32, strict: bool, caster_is_player: bool) -> Result<(), CastGateRefusal> {
        check_cast_range(
            RangeTarget::Point,
            dist,
            30.0,
            0.5 + range_leeway_yd(strict, caster_is_player),
        )
    }

    #[test]
    fn hunter_reactions_track_independent_attackers_and_expire_after_four_seconds() {
        use crate::combat::ReactKind;
        let mut hunter = crate::helpers::tests::entity(7, 0, 0, 0, 0);
        hunter.unit_bytes_0 = lyracore_shared::packing::unit_bytes_0(4, 3, 0, 0);
        let defense = |attacker, outcome| ReactKind::Defense { attacker, outcome };
        assert!(check_hunter_reaction(&hunter, 1495, 8, 0).is_err());
        defense(8, AttackOutcome::Dodge).arm(&mut hunter, 100);
        defense(9, AttackOutcome::Parry).arm(&mut hunter, 200);
        for rank in [1495, 14269, 14270, 14271] {
            assert!(check_hunter_reaction(&hunter, rank, 8, 4099).is_ok());
            assert_eq!(
                check_hunter_reaction(&hunter, rank, 9, 4099)
                    .unwrap_err()
                    .reason,
                CastRefusalReason::BadTargets
            );
            assert!(check_hunter_reaction(&hunter, rank, 8, 4100).is_err());
        }
        defense(8, AttackOutcome::Dodge).arm(&mut hunter, 4100);
        defense(10, AttackOutcome::Block).arm(&mut hunter, 4101);
        assert!(check_hunter_reaction(&hunter, 1495, 10, 4101).is_ok());
        assert!(check_hunter_reaction(&hunter, 1495, 8, 4101).is_err());
        for rank in [19306, 20909, 20910] {
            assert!(check_hunter_reaction(&hunter, rank, 9, 4199).is_ok());
            assert!(check_hunter_reaction(&hunter, rank, 10, 4199).is_err());
            assert!(check_hunter_reaction(&hunter, rank, 9, 4200).is_err());
        }
        assert!(check_hunter_reaction(&hunter, 2973, 8, 4200).is_ok());
    }

    #[test]
    fn partner_enchants_check_binding_ownership_and_permanent_item_level() {
        let check = |temporary, level, flags, binds| {
            check_trade_enchant(temporary, level, 15, flags, binds).map_err(|error| error.reason)
        };
        assert_eq!(
            check(false, 14, 0, false),
            Err(CastRefusalReason::TargetLevelTooLow)
        );
        assert_eq!(check(true, 14, 0, false), Ok(()));
        for temporary in [false, true] {
            assert_eq!(check(temporary, 15, 0, false), Ok(()));
            assert_eq!(
                check(temporary, 15, 0x2000, false),
                Err(CastRefusalReason::NotTradeable)
            );
            assert_eq!(
                check(temporary, 15, 0, true),
                Err(CastRefusalReason::NotTradeable)
            );
        }
    }

    #[test]
    fn heavy_armor_kit_accepts_item_level_fifteen_and_above() {
        assert_eq!(
            check_heavy_armor_kit(14).unwrap_err().reason,
            CastRefusalReason::TargetLevelTooLow
        );
        assert!(check_heavy_armor_kit(15).is_ok());
        assert!(check_heavy_armor_kit(16).is_ok());
    }

    #[test]
    fn kodo_kombobulator_checks_the_credit_aura_on_the_caster() {
        let check =
            |aura| check_quest_item_script(18153, true, None, |id| id == aura, |_| panic!());
        assert_eq!(
            check(18172).unwrap_err().reason,
            CastRefusalReason::ItemNotReady
        );
        assert!(check(18153).is_ok());
    }

    #[test]
    fn purify_and_place_food_checks_the_blackwood_map_event() {
        let check = |active| {
            check_quest_item_script(16072, true, None, |_| panic!(), |event| event == active)
        };
        assert_eq!(check(3938).unwrap_err().reason, CastRefusalReason::NotReady);
        assert!(check(3937).is_ok());
    }

    #[test]
    fn explicit_object_hits_exclude_open_lock_and_ordinary_unit_effects() {
        let mut hit = SpellEffect::blank(111, 0);
        assert!(!ordinary_object(std::slice::from_ref(&hit)));
        hit.target = lyracore_shared::spell::taxonomy::T_GAMEOBJECT;
        assert!(ordinary_object(std::slice::from_ref(&hit)));
        let mut lock = SpellEffect::blank(111, 1);
        lock.kind = lyracore_shared::spell::taxonomy::E_OPEN_LOCK;
        assert!(!ordinary_object(&[hit, lock]));
    }

    #[test]
    fn trade_pick_lock_admits_lockpicking_but_not_other_openers_or_enchants() {
        let mut pick = SpellEffect::blank(1804, 0);
        pick.kind = lyracore_shared::spell::taxonomy::E_OPEN_LOCK;
        pick.p0 = 1;
        assert!(trade_pick_lock(&pick));
        for kind in [0, 2, 3] {
            pick.p0 = kind;
            assert!(!trade_pick_lock(&pick));
        }
        pick.p0 = 1;
        pick.kind = lyracore_shared::spell::taxonomy::E_ENCHANT_ITEM;
        assert!(!trade_pick_lock(&pick));
    }

    #[test]
    fn both_spell_tools_must_be_carried_and_empty_slots_are_ignored() {
        assert!(check_tools([0, 0], |_| unreachable!()).is_ok());
        for tools in [[5060, 0], [0, 5060], [5956, 5060]] {
            assert_eq!(
                check_tools(tools, |id| id == 5956).unwrap_err().reason,
                CastRefusalReason::ItemGone
            );
            assert!(check_tools(tools, |id| matches!(id, 5956 | 5060)).is_ok());
        }
    }

    #[test]
    fn triggered_reagents_are_required_for_another_owners_item_even_with_a_paying_source() {
        let aura = CastOrigin::AuraTriggered {
            source_spell: 42,
            raising_spell: 0,
            added_points: 0,
        };
        for origin in [
            CastOrigin::Triggered,
            CastOrigin::Direct(CastPhase::Trigger),
            aura,
        ] {
            assert!(!reagents_are_paid_elsewhere(origin, || true, |_| panic!()));
            assert!(reagents_are_paid_elsewhere(
                origin,
                || false,
                |source| source == 42
            ));
        }
        assert!(!reagents_are_paid_elsewhere(aura, || false, |_| false));
        assert!(!reagents_are_paid_elsewhere(
            CastOrigin::Direct(CastPhase::Start),
            || panic!(),
            |_| panic!()
        ));
    }

    #[test]
    fn pickpocket_checks_ownership_before_the_template_loot_id() {
        let mut target = WorldEntity::blank(123, 0, 0, [0.0; 4]);
        target.entry = 14428;
        assert!(check_pickpocket(Some(&target), |entry| entry == 14428).is_ok());
        assert_eq!(
            check_pickpocket(Some(&target), |_| false)
                .unwrap_err()
                .reason,
            CastRefusalReason::TargetNoPockets
        );
        target.owner_guid = 1;
        assert_eq!(
            check_pickpocket(Some(&target), |_| panic!())
                .unwrap_err()
                .reason,
            CastRefusalReason::BadTargets
        );
        target.owner_guid = 0;
        target.type_mask = lyracore_shared::constants::type_mask::PLAYER_BIT;
        for unit in [Some(&target), None] {
            assert_eq!(
                check_pickpocket(unit, |_| panic!()).unwrap_err().reason,
                CastRefusalReason::BadTargets
            );
        }
    }

    #[test]
    fn quest_items_check_the_turban_on_players_and_the_flutes_selected_rat() {
        let turban = |player, aura| {
            check_quest_item_script(25720, player, None, |id| id == aura, |_| panic!())
        };
        assert_eq!(
            turban(true, 0).unwrap_err().reason,
            CastRefusalReason::TargetAuraState
        );
        assert!(turban(true, 25688).is_ok());
        assert!(turban(false, 0).is_ok());
        let flute = |entry| check_quest_item_script(21050, true, entry, |_| panic!(), |_| panic!());
        for entry in [None, Some(13015)] {
            assert_eq!(
                flute(entry).unwrap_err().reason,
                CastRefusalReason::BadTargets
            );
        }
        assert!(flute(Some(13016)).is_ok());
    }

    #[test]
    fn terrain_restrictions_only_query_the_map_for_restricted_spells() {
        assert_eq!(terrain_refusal(0, || panic!()), None);
        assert_eq!(terrain_refusal(SPELL_ATTR_ONLY_INDOORS, || true), None);
        assert_eq!(terrain_refusal(SPELL_ATTR_ONLY_OUTDOORS, || false), None);
        assert_eq!(
            terrain_refusal(SPELL_ATTR_ONLY_INDOORS, || false),
            Some(CastRefusalReason::OnlyIndoors)
        );
        assert_eq!(
            terrain_refusal(SPELL_ATTR_ONLY_OUTDOORS, || true),
            Some(CastRefusalReason::MountIndoors)
        );
    }

    #[test]
    fn mines_and_target_dummies_require_a_ground_point() {
        let mut summon = effects(E_SUMMON_GUARDIANS);
        summon[0].spell_id = 5200;
        assert!(!checks_ground_point(&summon, None));
        for id in [4071, 4072, 19805, 27661, 4100, 21688] {
            summon[0].spell_id = id;
            assert!(checks_ground_point(&summon, None));
            assert!(checks_ground_point(&summon, Some((1., 2., 3.))));
        }
    }

    #[test]
    fn a_distract_without_a_ground_point_is_a_bad_target() {
        let refusal = ground_point(None).unwrap_err();
        assert_eq!(refusal.refusal.kind, CastRefusalKind::BadTargets);
        assert_eq!(refusal.reason, CastRefusalReason::BadTargets);
        assert!(
            refusal
                .refusal
                .message
                .contains("only target a ground point"),
            "{refusal}"
        );
    }

    fn effects(kind: u8) -> Vec<SpellEffect> {
        let mut effect = SpellEffect::blank(1, 0);
        effect.kind = kind;
        vec![effect]
    }

    fn ground_area_effects() -> Vec<SpellEffect> {
        let mut effect = SpellEffect::blank(1, 0);
        effect.kind = crate::spell::A_PERIODIC_DAMAGE;
        effect.target = crate::spell::T_GROUND_AREA;
        vec![effect]
    }

    #[test]
    fn a_ground_area_cast_at_a_ground_point_takes_the_ground_point_gates() {
        // Blizzard, Flamestrike and the other ground areas a client places.
        assert!(checks_ground_point(
            &ground_area_effects(),
            Some((0.0, 0.0, 0.0))
        ));
        // A creature's cast at a unit, and Consecration.
        assert!(!checks_ground_point(&ground_area_effects(), None));
        assert!(checks_ground_point(&effects(E_DISTRACT), None));
        assert!(!checks_ground_point(
            &effects(E_DAMAGE),
            Some((0.0, 0.0, 0.0))
        ));
    }

    #[test]
    fn a_missing_template_and_spent_charges_have_distinct_results() {
        assert_eq!(
            check_cast_charges(None, 0).unwrap_err().reason,
            CastRefusalReason::ItemNotReady
        );
        let mut item = crate::ItemTemplate::blank(1, "Rod");
        item.spellid_1 = 1;
        item.spellcharges_1 = 1;
        assert_eq!(
            check_cast_charges(Some(&item), 1).unwrap_err().reason,
            CastRefusalReason::NoChargesRemain
        );
        assert!(check_cast_charges(Some(&item), 0).is_ok());
    }

    #[test]
    fn ranged_requirements_distinguish_missing_thrown_and_wand() {
        use crate::items::weapon_subclass::{THROWN, WAND};
        assert_eq!(
            ranged_requirement(None, || true),
            Err(CastRefusalReason::EquippedItem)
        );
        assert_eq!(
            ranged_requirement(Some(THROWN), || false),
            Err(CastRefusalReason::NoAmmo)
        );
        assert!(ranged_requirement(Some(THROWN), || true).is_ok());
        assert!(ranged_requirement(Some(WAND), || false).is_ok());
    }

    #[test]
    fn an_explicit_product_recipient_must_be_a_player() {
        let mut caster = WorldEntity::blank(1, 0, 0, [0.0; 4]);
        caster.type_mask = lyracore_shared::constants::type_mask::PLAYER;
        let mut target = WorldEntity::blank(2, 0, 0, [0.0; 4]);
        target.type_mask = lyracore_shared::constants::type_mask::CREATURE;
        let mut create = effects(E_CREATE_ITEM);
        create[0].target = T_TARGET_ALLY;
        assert_eq!(
            product_recipient(&create, &caster, Some(&target))
                .err()
                .unwrap()
                .reason,
            CastRefusalReason::BadTargets
        );
        target.type_mask = caster.type_mask;
        assert_eq!(
            product_recipient(&create, &caster, Some(&target))
                .unwrap()
                .guid,
            target.guid
        );
    }

    #[test]
    fn disarmed_creatures_need_a_weapon_only_for_weapon_strikes() {
        assert!(check_creature_weapon(&effects(E_DAMAGE), || true).is_ok());
        assert!(check_creature_weapon(&effects(E_WEAPON_STRIKE), || false).is_ok());
        assert_eq!(
            check_creature_weapon(&effects(E_WEAPON_STRIKE), || true)
                .unwrap_err()
                .reason,
            CastRefusalReason::EquippedItem
        );
    }

    #[test]
    fn triggered_equipment_failures_are_silent_before_hand_selection() {
        assert_eq!(
            equipment_failure(REQUIRES_MAIN_HAND, true),
            CastRefusalReason::Unreported
        );
        assert_eq!(
            equipment_failure(REQUIRES_MAIN_HAND, false),
            CastRefusalReason::EquippedItemClassMainhand
        );
        assert_eq!(
            equipment_failure(REQUIRES_OFF_HAND, false),
            CastRefusalReason::EquippedItemClassOffhand
        );
        assert_eq!(
            equipment_failure(0, false),
            CastRefusalReason::EquippedItemClass
        );
    }

    #[test]
    fn item_fit_precedes_the_held_item_slot_and_allows_minor_agility_cloaks() {
        let mut spell = Spell::blank(1, "Enchant");
        spell.equipped_item_class = 2;
        spell.attributes = 0x200;
        let mut template = crate::ItemTemplate::blank(1, "Target");
        template.class = 4;
        assert_eq!(
            item_target_failure(&spell, &template, 23),
            Some(CastRefusalReason::EquippedItemClass)
        );
        template.class = 2;
        assert_eq!(
            item_target_failure(&spell, &template, 23),
            Some(CastRefusalReason::MainhandEmpty)
        );
        assert_eq!(item_target_failure(&spell, &template, 15), None);
        spell.spell_id = 13419;
        template.class = 4;
        template.inventory_type = crate::items::invtype::CLOAK;
        assert!(fits_spell(&spell, &template));
    }

    #[test]
    fn minimum_range_exempts_only_self_and_zero_minimum() {
        assert!(unit_minimum(8.0, 1, 2));
        assert!(!unit_minimum(8.0, 1, 1));
        assert!(!unit_minimum(0.0, 1, 2));
    }

    #[test]
    fn invalid_cost_pools_exclude_health_and_include_the_first_unknown_type() {
        assert!(valid_cost_pool(4));
        assert!(valid_cost_pool(254));
        assert!(!valid_cost_pool(5));
        assert!(!valid_cost_pool(255));
    }

    #[test]
    fn pets_require_even_an_absent_pool_while_creatures_only_require_existing_mana() {
        assert!(cost_requires_pool(3, false, || true, || false));
        assert!(!cost_requires_pool(3, false, || false, || true));
        assert!(!cost_requires_pool(0, false, || false, || false));
        assert!(cost_requires_pool(0, false, || false, || true));
    }

    #[test]
    fn a_later_enemy_effect_does_not_make_a_self_finisher_require_a_combo_target() {
        let mut later = SpellEffect::blank(1, 1);
        later.kind = E_DAMAGE;
        later.target = T_TARGET_ENEMY;
        assert!(!spends_points_on_target(&[later]));
    }

    #[test]
    fn a_warriors_missing_combo_target_is_a_bad_target() {
        assert_eq!(missing_combo_reason(1), CastRefusalReason::BadTargets);
        assert_eq!(missing_combo_reason(4), CastRefusalReason::NoComboPoints);
    }

    #[test]
    fn minimum_range_allows_the_boundary_without_completion_leeway() {
        for size in [3.0, 0.375] {
            let refusal = check_min_range("target", 7.99 + size, 8.0, size).unwrap_err();
            assert_eq!(refusal.reason, CastRefusalReason::TooClose);
            assert!(check_min_range("target", 8.0 + size, 8.0, size).is_ok());
        }
    }

    #[test]
    fn only_a_destination_alone_with_nonzero_coordinates_checks_the_point_minimum() {
        let mut request = CastRequest::new(1, 10, 1, 1);
        for point in [(0., 1., 1.), (1., 0., 1.), (1., 1., 0.)] {
            request.dest = Some(point);
            assert!(!destination_only(&request));
        }
        request.dest = Some((-1., 1., 1.));
        assert!(destination_only(&request));
        request.target_guid = 2;
        assert!(!destination_only(&request));
        request.target_guid = 0;
        request.item_target = Some(3);
        assert!(!destination_only(&request));
    }

    #[test]
    fn spell_range_uses_combat_reach_and_movement_above_the_speed_threshold() {
        use lyracore_shared::movement_flags::{
            BACKWARD, FORWARD, JUMPING, STRAFE_LEFT, SWIMMING, WALK_MODE,
        };
        let fast = |flags, speed| moving_fast(flags, || speed, || 4.72);
        assert!(fast(FORWARD, 7.0));
        assert!(fast(STRAFE_LEFT, 4.98));
        assert!(!fast(FORWARD, 4.97));
        for flags in [
            0,
            JUMPING,
            BACKWARD,
            FORWARD | WALK_MODE,
            FORWARD | SWIMMING,
        ] {
            assert!(!fast(flags, 7.0));
        }
        assert!(moving_fast(FORWARD | SWIMMING, || panic!(), || 5.0));
        let allowance = range_leeway_yd(true, true) + 1.5 + 5.0;
        assert!(check_cast_range(RangeTarget::Unit, 37.75, 30.0, allowance).is_ok());
        assert!(check_cast_range(RangeTarget::Unit, 37.76, 30.0, allowance).is_err());
    }

    #[test]
    fn a_ground_point_inside_the_range_passes() {
        assert!(reach(30.0, true, true).is_ok());
    }

    #[test]
    fn a_ground_point_inside_the_leeway_passes() {
        assert!(reach(31.74, true, true).is_ok());
    }

    #[test]
    fn a_ground_point_beyond_the_leeway_is_out_of_range() {
        let refusal = reach(31.75, true, true).unwrap_err();
        assert_eq!(refusal.refusal.kind, CastRefusalKind::OutOfRange);
        assert_eq!(refusal.reason, CastRefusalReason::OutOfRange);
        assert!(
            refusal.refusal.message.contains("out of range"),
            "{refusal}"
        );
    }

    #[test]
    fn a_player_completion_reaches_5_yd_further_than_its_start() {
        assert!(reach(36.74, false, true).is_ok());
        assert!(reach(36.75, false, true).is_err());
    }

    #[test]
    fn a_creature_completion_reaches_2_25_yd_further_than_its_start() {
        assert!(reach(30.49, true, false).is_ok());
        assert!(reach(30.5, true, false).is_err());
        assert!(reach(32.74, false, false).is_ok());
        assert!(reach(32.75, false, false).is_err());
    }
}

#[cfg(test)]
mod gate_order_tests {
    use super::*;
    use CastGate as G;

    #[test]
    fn only_direct_combat_interrupt_spells_restart_melee_at_launch() {
        assert!(resets_melee(CastPhase::Start, 0x08, 0));
        assert!(resets_melee(CastPhase::Completion, 0x0f, 0x10000));
        assert!(!resets_melee(CastPhase::Trigger, 0x08, 0));
        assert!(!resets_melee(CastPhase::Completion, 0x07, 0));
        assert!(!resets_melee(CastPhase::Start, 0x08, 0x20000));
    }

    const LIVING: CreatureSpellCasterAdmission = CreatureSpellCasterAdmission::Living;
    const START: GateRun = GateRun::Start(LIVING);
    const COMPLETION: GateRun = GateRun::Resolve(CastPhase::Completion);

    fn order(run: GateRun) -> Vec<CastGate> {
        cast_gate_order(run).collect()
    }

    fn assert_before(run: GateRun, first: CastGate, later: &[CastGate]) {
        let order = order(run);
        let at = |gate| order.iter().position(|&g| g == gate);
        let first_at = at(first).unwrap_or_else(|| panic!("{run:?} skips {first:?}"));
        for &gate in later {
            let later_at = at(gate).unwrap_or_else(|| panic!("{run:?} skips {gate:?}"));
            assert!(
                first_at < later_at,
                "{run:?} checks {gate:?} before {first:?}"
            );
        }
    }

    #[test]
    fn sitting_blocks_direct_and_channel_casts_but_not_triggers_or_sitting_spells() {
        let mut unit = crate::helpers::tests::entity(1, 0, 0, 0, 0);
        let mut spell = Spell::blank(8004, "Lesser Healing Wave");
        for flags in [0, lyracore_shared::spell::taxonomy::CAST_FLAG_CHANNELED] {
            spell.cast_flags = flags;
            for state in 0..=8 {
                unit.unit_bytes_1 = 0x100 | state;
                spell.attributes = 0;
                if matches!(state, 0 | 7) {
                    assert!(check_standing(&unit, &spell).is_ok());
                } else {
                    assert_eq!(
                        check_standing(&unit, &spell).unwrap_err().reason,
                        CastRefusalReason::NotStanding
                    );
                }
                spell.attributes = 0x0800_0000;
                assert!(check_standing(&unit, &spell).is_ok());
            }
        }
        for run in [START, COMPLETION, GateRun::Resolve(CastPhase::Start)] {
            assert_before(run, G::Standing, &[G::SpellReady]);
        }
        assert!(!order(GateRun::Resolve(CastPhase::Trigger)).contains(&G::Standing));
    }

    #[test]
    fn standing_cancelled_auras_refuse_moving_players_in_every_cast_phase() {
        use lyracore_shared::movement_flags::{FORWARD, JUMPING, PITCH_DOWN, TURN_LEFT};
        let mut caster = crate::helpers::tests::entity(1, 0, 0, 0, 0);
        let mut food = Spell::blank(433, "Food");
        food.aura_interrupt = crate::spell::control::BREAK_ON_STANDING;
        caster.movement_flags = FORWARD;
        assert!(check_movement(&caster, &food).is_ok());
        caster.type_mask = lyracore_shared::constants::type_mask::PLAYER_BIT;
        for flags in [FORWARD, JUMPING, PITCH_DOWN] {
            caster.movement_flags = flags;
            assert_eq!(
                check_movement(&caster, &food).unwrap_err().reason,
                CastRefusalReason::Moving
            );
        }
        caster.movement_flags = TURN_LEFT;
        assert!(check_movement(&caster, &food).is_ok());
        caster.movement_flags = FORWARD;
        food.aura_interrupt = 0;
        assert!(check_movement(&caster, &food).is_ok());
        for run in [START, COMPLETION, GateRun::Resolve(CastPhase::Trigger)] {
            assert_before(run, G::ReactWindow, &[G::Movement]);
            assert_before(run, G::Movement, &[G::AuraInterruptTarget]);
        }
    }

    #[test]
    fn peaceful_targets_use_the_attribute_only_at_start_and_skip_caster_only_effects() {
        let mut target = crate::helpers::tests::entity(2, 0, 0, 0, 0);
        let mut duel = Spell::blank(7266, "Duel");
        duel.attributes_ex = 0x100;
        let mut effects = [SpellEffect::blank(7266, 0)];
        effects[0].kind = E_DUEL;
        effects[0].target = T_TARGET_ANY;
        assert!(check_peaceful_target(&duel, &effects, Some(&target)).is_ok());
        target.unit_flags |= lyracore_shared::constants::unit_flags::IN_COMBAT;
        assert_eq!(
            check_peaceful_target(&duel, &effects, Some(&target))
                .unwrap_err()
                .reason,
            CastRefusalReason::TargetAffectingCombat
        );
        assert!(check_peaceful_target(&duel, &effects, None).is_ok());
        effects[0].target = crate::spell::T_SELF;
        assert!(check_peaceful_target(&duel, &effects, Some(&target)).is_ok());
        assert_before(START, G::LineOfSight, &[G::PeacefulTarget]);
        assert!(!order(COMPLETION).contains(&G::PeacefulTarget));
    }

    #[test]
    fn summon_player_bypasses_the_taxi_target_refusal_even_as_a_later_effect() {
        let mut target = crate::helpers::tests::entity(2, 0, 0, 0, 0);
        target.unit_flags |= lyracore_shared::constants::unit_flags::TAXI_FLIGHT;
        let mut effects = [SpellEffect::blank(1, 0), SpellEffect::blank(1, 1)];
        effects[0].target = T_TARGET_ALLY;
        assert_eq!(
            check_taxi_target(Some(&target), &effects)
                .unwrap_err()
                .reason,
            CastRefusalReason::BadTargets
        );
        effects[1].kind = crate::spell::E_SUMMON_PLAYER;
        assert!(check_taxi_target(Some(&target), &effects).is_ok());
    }

    #[test]
    fn gouge_checks_the_targets_inclusive_front_arc_even_at_close_range() {
        let at = |x, y, orientation| crate::world::Position {
            x,
            y,
            z: 0.0,
            orientation,
        };
        let target = at(0.0, 0.0, 0.0);
        assert!(check_gouge_arc(at(0.0, 1.0, 0.0), target).is_ok());
        assert!(check_gouge_arc(at(1.0, 0.0, 0.0), target).is_ok());
        assert_eq!(
            check_gouge_arc(at(-0.1, 0.0, 0.0), target)
                .unwrap_err()
                .reason,
            CastRefusalReason::CasterNotInFront
        );
        assert!(check_gouge_arc(at(-0.1, 0.0, 0.0), at(0.0, 0.0, std::f32::consts::PI)).is_ok());
    }

    #[test]
    fn a_start_checks_cooldown_then_death_then_the_global_cooldown_first() {
        assert_eq!(
            order(START)[..5],
            [
                G::Standing,
                G::SpellReady,
                G::CasterAlive,
                G::CasterLevel,
                G::GlobalCooldown
            ]
        );
        assert_before(
            START,
            G::GlobalCooldown,
            &[G::Mount, G::Behind, G::Facing, G::CasterControl, G::Tame],
        );
    }

    #[test]
    fn a_non_combat_spell_in_combat_is_refused_before_its_form() {
        assert_before(START, G::NonCombat, &[G::Form, G::Mount]);
    }

    #[test]
    fn form_and_stealth_come_before_every_target_gate() {
        for gate in [G::Form, G::Stealth] {
            assert_before(
                START,
                gate,
                &[G::TargetLevel, G::LineOfSight, G::TargetImmunity, G::Range],
            );
        }
    }

    #[test]
    fn aura_interrupt_flags_are_checked_before_target_level_and_for_trigger_children() {
        assert_before(
            START,
            G::AuraInterruptTarget,
            &[G::TargetLevel, G::TaxiTarget],
        );
        for run in [COMPLETION, GateRun::Resolve(CastPhase::Trigger)] {
            assert_before(run, G::AuraInterruptTarget, &[G::TargetLevel]);
        }
    }

    #[test]
    fn target_level_taxi_line_of_sight_and_faction_come_before_immunity() {
        assert_before(START, G::TargetLevel, &[G::TaxiTarget, G::LineOfSight]);
        assert_before(START, G::TaxiTarget, &[G::LineOfSight]);
        assert_before(START, G::PeacefulTarget, &[G::BuffRank]);
        assert_before(START, G::BuffRank, &[G::PlayerTarget]);
        assert_before(COMPLETION, G::LineOfSight, &[G::BuffRank]);
        assert_before(START, G::PlayerTarget, &[G::CasterPet, G::TargetFaction]);
        assert_before(START, G::TargetFaction, &[G::TargetImmunity]);
        assert_before(START, G::TargetImmunity, &[G::Behind]);
    }

    #[test]
    fn line_of_sight_comes_before_items_range_power_and_caster_control() {
        for run in [START, COMPLETION] {
            assert_before(
                run,
                G::LineOfSight,
                &[
                    G::Behind,
                    G::Dagger,
                    G::RangedWeapon,
                    G::Range,
                    G::Facing,
                    G::CasterControl,
                ],
            );
        }
        assert_before(START, G::LineOfSight, &[G::Power]);
    }

    #[test]
    fn missing_reagents_precede_power_at_start_but_follow_it_at_completion() {
        assert_before(START, G::Reagents, &[G::Power]);
        assert_before(COMPLETION, G::Power, &[G::Reagents]);
    }

    #[test]
    fn items_come_before_range_and_range_before_facing() {
        assert_before(START, G::Behind, &[G::Dagger, G::ItemTarget, G::Range]);
        for run in [START, COMPLETION] {
            assert_before(run, G::CastItem, &[G::SpellFocus, G::ItemTarget, G::Range]);
            assert_before(run, G::SpellFocus, &[G::ProductStorage]);
            assert_before(run, G::ProductStorage, &[G::ItemTarget, G::Range]);
        }
        assert_before(
            START,
            G::ItemTarget,
            &[G::Range, G::Power, G::CasterControl],
        );
        assert_before(START, G::Range, &[G::Facing, G::GroundPointRange]);
        assert_before(START, G::GroundPointLineOfSight, &[G::GroundPointRange]);
    }

    #[test]
    fn the_caster_pet_gate_follows_the_target_checks_and_precedes_creature_type_and_range() {
        for run in [START, COMPLETION, GateRun::Resolve(CastPhase::Trigger)] {
            assert_before(run, G::TaxiTarget, &[G::CasterPet]);
            assert_before(
                run,
                G::CasterPet,
                &[G::HumanoidTarget, G::TargetFaction, G::Tame],
            );
        }
        assert_before(START, G::PeacefulTarget, &[G::CasterPet]);
        assert_before(START, G::CasterPet, &[G::Range, G::Power]);
    }

    #[test]
    fn power_comes_before_caster_control_and_the_effect_gates() {
        assert_before(START, G::GroundPointRange, &[G::Power]);
        assert_before(START, G::Power, &[G::CasterControl]);
        assert_before(
            START,
            G::CasterControl,
            &[G::Tame, G::Guardian, G::SummonTarget, G::EffectData],
        );
        assert_before(
            START,
            G::SummonTarget,
            &[G::SomethingToDispel, G::EffectData],
        );
    }

    #[test]
    fn water_and_tap_repeat_at_completion_but_skip_triggered_casts() {
        for gate in [G::Water, G::Tap] {
            assert!(order(COMPLETION).contains(&gate));
            assert!(!order(GateRun::Resolve(CastPhase::Trigger)).contains(&gate));
        }
        assert_before(START, G::BuffRank, &[G::Tap]);
        assert_before(START, G::Tap, &[G::PlayerTarget, G::Location]);
        assert_before(START, G::Location, &[G::CastItem]);
    }

    #[test]
    fn a_completion_checks_power_before_every_other_gate() {
        let order = order(COMPLETION);
        assert_eq!(order[0], G::Power);
        assert_eq!(order.iter().filter(|&&g| g == G::Power).count(), 1);
    }

    #[test]
    fn a_completion_skips_the_checks_vmangos_runs_only_when_strict() {
        let order = order(COMPLETION);
        for gate in [
            G::GlobalCooldown,
            G::NonCombat,
            G::Form,
            G::Stealth,
            G::PeacefulTarget,
            G::PlayerTarget,
        ] {
            assert!(!order.contains(&gate), "completion checks {gate:?}");
            assert!(
                cast_gate_order(START).any(|g| g == gate),
                "start skips {gate:?}"
            );
        }
        assert!(!COMPLETION.is_strict());
        assert!(GateRun::Resolve(CastPhase::Start).is_strict());
    }

    #[test]
    fn a_trigger_child_cast_skips_the_gates_vmangos_runs_only_for_an_untriggered_spell() {
        let trigger = order(GateRun::Resolve(CastPhase::Trigger));
        for gate in [
            G::Standing,
            G::SpellReady,
            G::CasterAlive,
            G::GlobalCooldown,
            G::NonCombat,
            G::Form,
            G::Stealth,
            G::PeacefulTarget,
            G::BuffRank,
            G::PlayerTarget,
            G::ProductStorage,
            G::LineOfSight,
            G::Range,
            G::Facing,
            G::GroundPointRange,
            G::Power,
            G::CasterControl,
            G::SomethingToDispel,
        ] {
            assert!(
                !trigger.contains(&gate),
                "a Trigger Child Cast checks {gate:?}"
            );
        }
        assert!(GateRun::Resolve(CastPhase::Trigger).is_strict());
    }

    #[test]
    fn both_phases_keep_one_order() {
        let moved = [
            G::GlobalCooldown,
            G::NonCombat,
            G::Form,
            G::Stealth,
            G::PeacefulTarget,
            G::PlayerTarget,
            G::Power,
        ];
        let start: Vec<_> = order(START)
            .into_iter()
            .filter(|gate| !moved.contains(gate))
            .collect();
        let completion: Vec<_> = order(COMPLETION)
            .into_iter()
            .filter(|gate| !moved.contains(gate))
            .collect();
        assert_eq!(start, completion);
    }

    #[test]
    fn each_run_checks_only_the_gates_its_request_can_answer() {
        assert_eq!(order(START), CHECK_CAST_ORDER);
        let precheck = order(GateRun::InterruptPrecheck(LIVING));
        let readiness = order(GateRun::Readiness(LIVING));
        let instant_resolve = order(GateRun::Resolve(CastPhase::Start));
        for gate in [
            G::ItemTarget,
            G::GroundPointLineOfSight,
            G::GroundPointRange,
        ] {
            assert!(
                !precheck.contains(&gate) && !readiness.contains(&gate),
                "{gate:?}"
            );
            assert!(instant_resolve.contains(&gate), "{gate:?}");
        }
        assert!(!precheck.contains(&G::LineOfSight));
        assert!(readiness.contains(&G::LineOfSight));
        assert!(!instant_resolve.contains(&G::LineOfSight));
    }
}

#[cfg(test)]
mod companion_los_tests {
    use super::*;
    use crate::spell::{T_SCRIPTED, T_SELF};

    #[test]
    fn los_target_kinds_exclude_self_and_scripted_spells() {
        for target in [
            T_TARGET_ENEMY,
            T_TARGET_ALLY,
            T_TARGET_ANY,
            T_AREA_ENEMY,
            T_AREA_ALLY,
            T_CHAIN_ENEMY,
            T_PARTY_AREA,
            T_RAID_AREA,
            T_AREA_NOT_HOSTILE,
            T_TARGET_SUBGROUP,
            T_CHAIN_ALLY,
            T_TARGET_GROUP_CLASS,
            T_GROUND_AREA,
        ] {
            assert!(targets_unit(target));
        }
        assert!(!targets_unit(T_GROUND_AREA_AT_CASTER));
        assert!(!targets_unit(T_GROUND_AREA_AT_TARGET_POSITION));
        assert!(!targets_unit(T_SELF));
        assert!(!targets_unit(T_SCRIPTED));
    }

    #[test]
    fn a_spell_that_ignores_line_of_sight_skips_the_check() {
        let effects = [SpellEffect {
            target: T_TARGET_ENEMY,
            ..SpellEffect::blank(133, 0)
        }];
        let mut header = Spell::blank(133, "Fixture");
        assert!(targeted_los_applies(1, 2, &header, &effects));
        assert!(!targeted_los_applies(1, 1, &header, &effects));
        header.attributes_ex_2 = SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT;
        assert!(!targeted_los_applies(1, 2, &header, &effects));
    }
}

pub(crate) fn passive_applies_effect_kind(kind: u8) -> bool {
    kind & KIND_AURA_BIT != 0
}

pub(crate) fn apply_spell_auras(
    ctx: &ReducerContext,
    spell_id: u32,
    target_guid: u64,
    level: u8,
    rank: u8,
) {
    place_spell_auras(ctx, spell_id, target_guid, level, AuraGrant::Rank(rank));
}

/// As vmangos `CastCustomSpell` with another Aura's `m_amount` as the first base points: effect 0
/// holds `amount` unconverted.
pub(crate) fn apply_spell_auras_with_amount(
    ctx: &ReducerContext,
    spell_id: u32,
    target_guid: u64,
    level: u8,
    amount: i32,
) {
    place_spell_auras(
        ctx,
        spell_id,
        target_guid,
        level,
        AuraGrant::FirstEffect(amount),
    );
}

/// Map::ScriptCommand_AddAura places only aura effects, without starting a spell cast.
pub(crate) fn apply_script_auras(
    ctx: &ReducerContext,
    spell_id: u32,
    recipient: u64,
    caster: &WorldEntity,
    permanent: bool,
) {
    apply_script_aura_flags(ctx, spell_id, recipient, caster, u8::from(permanent) * 8);
}

pub(crate) fn apply_script_aura_flags(
    ctx: &ReducerContext,
    spell_id: u32,
    recipient: u64,
    caster: &WorldEntity,
    flags: u8,
) {
    place_spell_auras(
        ctx,
        spell_id,
        recipient,
        caster.level as u8,
        AuraGrant::Script {
            caster: caster.guid,
            flags,
        },
    );
}

enum AuraGrant {
    Rank(u8),
    FirstEffect(i32),
    Script { caster: u64, flags: u8 },
}

fn place_spell_auras(
    ctx: &ReducerContext,
    spell_id: u32,
    target_guid: u64,
    level: u8,
    grant: AuraGrant,
) {
    let Some(hdr) = ctx.db.game_spell().spell_id().find(spell_id) else {
        log::info!("apply_spell_auras: unknown spell {spell_id}");
        return;
    };
    if !matches!(grant, AuraGrant::Script { .. })
        && hdr.outdoor_passive()
        && crate::mount::indoors_for_passive(ctx, target_guid)
    {
        return;
    }
    place_loaded_auras(ctx, hdr, target_guid, level, grant);
}

/// The movement check already resolved terrain at the packet position, which may be newer
/// than the persisted heartbeat snapshot.
pub(crate) fn apply_outdoor_passive(ctx: &ReducerContext, spell: Spell, unit: &WorldEntity) {
    place_loaded_auras(ctx, spell, unit.guid, unit.level as u8, AuraGrant::Rank(1));
}

fn place_loaded_auras(
    ctx: &ReducerContext,
    mut hdr: Spell,
    target_guid: u64,
    level: u8,
    grant: AuraGrant,
) {
    let spell_id = hdr.spell_id;
    let (caster, rank, first_effect_amount, permanent) = match grant {
        AuraGrant::Rank(rank) => (target_guid, rank, None, hdr.duration_ms == 0),
        AuraGrant::FirstEffect(amount) => (target_guid, 1, Some(amount), hdr.duration_ms == 0),
        AuraGrant::Script { caster, flags } => {
            use lyracore_shared::spell_custom::{NEGATIVE, POSITIVE};
            // Unit::AddAura overrides only this holder. Positive wins when both bits are set.
            if flags & 1 != 0 {
                hdr.custom_flags = (hdr.custom_flags & !NEGATIVE) | POSITIVE;
            } else if flags & 2 != 0 {
                hdr.custom_flags = (hdr.custom_flags & !POSITIVE) | NEGATIVE;
            }
            if flags & 4 != 0 {
                hdr.attributes |= SPELL_ATTR_PASSIVE;
            }
            (caster, 1, None, flags & 8 != 0)
        }
    };
    // Passive duration zero means permanent. Scripts override duration only for ADD_AURA_PERMANENT.
    if permanent {
        hdr.duration_ms = u32::MAX;
    }
    let effects: Vec<SpellEffect> = ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(&spell_id)
        .filter(|e| passive_applies_effect_kind(e.kind))
        .collect();
    if effects.is_empty() {
        log::info!(
            "apply_spell_auras: spell {spell_id} has no aura-kind effects — nothing applied"
        );
        return;
    }
    crate::native::aura::relay_scope(ctx, || {
        for e in effects {
            match first_effect_amount.filter(|_| e.effect_index == 0) {
                Some(amount) => {
                    aura_apply_amount(
                        ctx,
                        &e,
                        &hdr,
                        caster,
                        target_guid,
                        target_guid,
                        level,
                        amount,
                        0,
                        false,
                        None,
                    );
                }
                None => aura_apply(
                    ctx,
                    &e,
                    &hdr,
                    caster,
                    target_guid,
                    target_guid,
                    level,
                    // Shapeshift boosts and learned passives use the caster's level,
                    // just like cast auras. Keep explicit custom amounts above intact.
                    effect_amount(
                        i32::from(rank) * e.base_points,
                        e.die_sides,
                        e.per_level,
                        hdr.effect_level_delta(u32::from(level)),
                        if e.die_sides > 1 {
                            crate::conformance_rolls::draw(
                                ctx,
                                crate::conformance_rolls::RollStream::Caster(caster),
                            )
                        } else {
                            0
                        },
                    ),
                    0,
                ),
            }
        }
    });
}

pub(crate) fn apply_item_auras(
    ctx: &ReducerContext,
    header: &Spell,
    wearer: &WorldEntity,
    item: u64,
    entry: u32,
    effect_mask: u8,
) {
    let guid = wearer.guid;
    let level = wearer.level as u8;
    let mut started = false;
    let mut header = header.clone();
    if header.equip_passive() && (header.duration_index == 0 || header.visual_id == 0) {
        header.duration_ms = u32::MAX;
    } else if header.duration_ms < 200 {
        header.duration_ms = 300;
    }
    crate::native::aura::relay_scope(ctx, || {
        for effect in ctx
            .db
            .game_spell_effect()
            .by_spell()
            .filter(header.spell_id)
            .filter(|effect| {
                effect_mask & (1 << effect.effect_index) != 0
                    && effect.equip_supported
                    && passive_applies_effect_kind(effect.kind)
            })
        {
            if ctx
                .db
                .game_aura()
                .by_target()
                .filter(guid)
                .any(|aura| aura.effect_id == effect.id && aura.item_guid(ctx) == item)
            {
                continue;
            }
            if !started {
                super::cooldown::triggered_item(ctx, wearer, &header, entry);
                started = true;
            }
            let points = effect_amount(
                effect.base_points,
                effect.die_sides,
                effect.per_level,
                header.effect_level_delta(level as u32),
                ctx.random::<u32>(),
            );
            aura_apply(ctx, &effect, &header, guid, guid, guid, level, points, item);
        }
    });
}

#[cfg(test)]
mod eventai_hit_tests {
    use super::*;
    use crate::spell::{A_CONTROL, T_SELF};

    fn effect(kind: u8) -> SpellEffect {
        SpellEffect {
            id: 1,
            spell_id: 1,
            effect_index: 0,
            kind,
            base_points: 0,
            die_sides: 0,
            per_level: 0.0,
            period_ms: 0,
            target: 0,
            radius_yd: 0.0,
            chain_targets: 0,
            trigger_spell: 0,
            effect_mechanic: 0,
            p0: 0,
            p0_kind: 0,
            p1: 0,
            script_id: 0,
            enters_combat: false,
            points_per_combo: 0.0,
            bonus_coefficient: -1.0,
            equip_supported: false,
            modifier_mask_high: 0,
        }
    }

    #[test]
    fn set_target_trigger_follows_only_successful_hits_and_reflections() {
        use crate::spell::{CAST_MISS_IMMUNE, CAST_MISS_NONE, CAST_MISS_REFLECT};
        assert_eq!(
            trigger_target(CAST_MISS_NONE, CAST_MISS_NONE, 10, 20),
            Some(10)
        );
        assert_eq!(
            trigger_target(CAST_MISS_REFLECT, CAST_MISS_NONE, 10, 20),
            Some(20)
        );
        assert_eq!(
            trigger_target(CAST_MISS_REFLECT, CAST_MISS_IMMUNE, 10, 20),
            None
        );
        assert_eq!(
            trigger_target(CAST_MISS_IMMUNE, CAST_MISS_NONE, 10, 20),
            None
        );
    }

    #[test]
    fn resolved_unit_targets_are_unique_and_keep_first_seen_order() {
        let mut ordered = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for guid in [20, 10, 20, 0, 30, 10] {
            remember_hit_target(&mut ordered, &mut seen, guid);
        }

        assert_eq!(ordered, vec![20, 10, 30]);
    }

    #[test]
    fn slice_and_dice_reads_held_points_and_kidney_shot_reads_the_target() {
        let aimed = |kind, target| SpellEffect {
            target,
            ..effect(kind)
        };
        let slice_and_dice = [aimed(E_SCRIPTED, T_TARGET_ENEMY), aimed(A_FLAG, T_SELF)];
        let kidney_shot = [aimed(A_CONTROL, T_TARGET_ENEMY)];
        assert!(!spends_points_on_target(&slice_and_dice));
        assert!(spends_points_on_target(&kidney_shot));
    }

    #[test]
    fn a_next_swing_effect_parks_instead_of_dispatching_at_queue_time() {
        assert!(queues_next_swing(&[effect(E_NEXT_SWING)]));
        assert!(!queues_next_swing(&[effect(E_DAMAGE)]));
        assert!(!queues_next_swing(&[]));
    }

    #[test]
    fn creature_spell_routes_keep_mode_target_shape_and_interrupt_intent() {
        let direct = creature_spell_route(CreatureSpellStart {
            caster_guid: 10,
            caster_level: 5,
            spell_id: 20,
            mode: CreatureSpellStartMode::Direct,
            target: CreatureSpellTarget::Unit(30),
            interrupt_previous: true,
            admission: CreatureSpellCasterAdmission::Living,
        });
        let triggered = creature_spell_route(CreatureSpellStart {
            caster_guid: 10,
            caster_level: 5,
            spell_id: 20,
            mode: CreatureSpellStartMode::Triggered,
            target: CreatureSpellTarget::CasterArea,
            interrupt_previous: false,
            admission: CreatureSpellCasterAdmission::DeadCreatureCallback,
        });

        assert_eq!(
            direct,
            CreatureSpellRoute {
                mode: CreatureSpellStartMode::Direct,
                target_guid: 30,
                interrupt_previous: true,
                admission: CreatureSpellCasterAdmission::Living,
            }
        );
        assert_eq!(
            triggered,
            CreatureSpellRoute {
                mode: CreatureSpellStartMode::Triggered,
                target_guid: 0,
                interrupt_previous: false,
                admission: CreatureSpellCasterAdmission::DeadCreatureCallback,
            }
        );
    }
}

#[cfg(test)]
mod cast_miss_tests {
    use super::*;

    #[test]
    fn initial_threat_flags_apply_only_on_hit_and_aura_refusals_need_speed() {
        use crate::spell::{CAST_MISS_IMMUNE, CAST_MISS_NONE};
        let direct = false;
        let aura = true;
        let mut spell = Spell::blank(10797, "Starshards");
        spell.attributes_ex_2 = 0x0048_0000;
        assert!(!spell_starts_combat(&spell, CAST_MISS_NONE, direct));
        assert!(spell_starts_combat(&spell, CAST_MISS_IMMUNE, direct));
        assert!(!spell_starts_combat(&spell, CAST_MISS_IMMUNE, aura));
        spell.speed_yps = 5.0;
        assert!(spell_starts_combat(&spell, CAST_MISS_IMMUNE, aura));

        spell.attributes_ex = SPELL_ATTR_EX_NO_THREAT;
        assert!(!spell_starts_combat(&spell, CAST_MISS_IMMUNE, aura));
        assert!(!spell_starts_combat(&spell, CAST_MISS_IMMUNE, direct));
        spell.attributes_ex |= SPELL_ATTR_EX_FAILURE_BREAKS_STEALTH;
        assert!(spell_starts_combat(&spell, CAST_MISS_IMMUNE, aura));

        let mut pick = Spell::blank(921, "Pick Pocket");
        pick.attributes_ex = 0x0022_1020;
        assert!(!spell_starts_combat(&pick, CAST_MISS_NONE, direct));
        assert!(spell_starts_combat(&pick, CAST_MISS_IMMUNE, direct));
    }

    fn refunding(power_type: u8, cost: u32) -> Spell {
        Spell {
            power_type,
            cost,
            cast_flags: CAST_FLAG_DISCOUNT_POWER_ON_MISS,
            ..Spell::blank(1766, "Kick")
        }
    }

    #[test]
    fn an_avoided_energy_spell_gives_back_82_percent_of_its_cost_rounded() {
        use crate::spell::{
            CAST_MISS_BLOCK, CAST_MISS_DODGE, CAST_MISS_EVADE, CAST_MISS_IMMUNE, CAST_MISS_IMMUNE2,
            CAST_MISS_MISS, CAST_MISS_NONE, CAST_MISS_PARRY,
        };
        use lyracore_shared::packing::power_type::ENERGY;
        let kick = refunding(ENERGY, 25);
        let refunds = [
            CAST_MISS_MISS,
            CAST_MISS_DODGE,
            CAST_MISS_PARRY,
            CAST_MISS_IMMUNE,
            CAST_MISS_IMMUNE2,
        ]
        .map(|miss| avoided_cost_refund(&kick, kick.cost, miss));
        assert_eq!(refunds, [21; 5], "lroundf(25 * 0.82) is 21");
        for miss in [CAST_MISS_NONE, CAST_MISS_BLOCK, CAST_MISS_EVADE] {
            assert_eq!(avoided_cost_refund(&kick, kick.cost, miss), 0);
        }
        assert_eq!(
            avoided_cost_refund(&refunding(ENERGY, 45), 45, CAST_MISS_DODGE),
            37
        );
    }

    #[test]
    fn an_avoided_rage_spell_gives_back_82_percent_only_when_dodged_or_parried() {
        use crate::spell::{CAST_MISS_BLOCK, CAST_MISS_DODGE, CAST_MISS_MISS, CAST_MISS_PARRY};
        use lyracore_shared::packing::power_type::RAGE;
        let heroic_strike = refunding(RAGE, 150);
        assert_eq!(
            avoided_cost_refund(&heroic_strike, heroic_strike.cost, CAST_MISS_DODGE),
            123
        );
        assert_eq!(
            avoided_cost_refund(&heroic_strike, heroic_strike.cost, CAST_MISS_PARRY),
            123
        );
        assert_eq!(
            avoided_cost_refund(&heroic_strike, heroic_strike.cost, CAST_MISS_MISS),
            0
        );
        assert_eq!(
            avoided_cost_refund(&heroic_strike, heroic_strike.cost, CAST_MISS_BLOCK),
            0
        );
    }

    #[test]
    fn only_a_spell_with_the_discount_attribute_or_an_energy_or_rage_cost_refunds() {
        use crate::spell::CAST_MISS_DODGE;
        use lyracore_shared::packing::power_type::{MANA, RAGE};
        let plain = Spell {
            cast_flags: 0,
            ..refunding(RAGE, 150)
        };
        assert_eq!(avoided_cost_refund(&plain, plain.cost, CAST_MISS_DODGE), 0);
        assert_eq!(
            avoided_cost_refund(&refunding(MANA, 150), 150, CAST_MISS_DODGE),
            0
        );
    }

    #[test]
    fn a_failed_magic_roll_is_a_resist_and_a_failed_weapon_roll_a_miss() {
        assert_eq!(
            cast_miss(AttackOutcome::Normal, false),
            crate::spell::CAST_MISS_NONE
        );
        assert_eq!(
            cast_miss(AttackOutcome::Crit, true),
            crate::spell::CAST_MISS_NONE
        );
        assert_eq!(
            cast_miss(AttackOutcome::Miss, false),
            crate::spell::CAST_MISS_RESIST
        );
        assert_eq!(
            cast_miss(AttackOutcome::Miss, true),
            crate::spell::CAST_MISS_MISS
        );
    }

    #[test]
    fn a_weapon_spell_reports_its_physical_avoidance() {
        assert_eq!(
            cast_miss(AttackOutcome::Resist, true),
            crate::spell::CAST_MISS_RESIST
        );
        assert_eq!(
            cast_miss(AttackOutcome::Dodge, true),
            crate::spell::CAST_MISS_DODGE
        );
        assert_eq!(
            cast_miss(AttackOutcome::Parry, true),
            crate::spell::CAST_MISS_PARRY
        );
        assert_eq!(
            cast_miss(AttackOutcome::Block, true),
            crate::spell::CAST_MISS_BLOCK
        );
    }
}

#[cfg(test)]
mod hit_table_tests {
    use super::*;

    fn table(damage_class: u8, is_negative: bool, kind: u8) -> Option<HitTable> {
        let hdr = Spell {
            damage_class,
            is_negative,
            ..Spell::blank(1, "hit table")
        };
        let effect = SpellEffect {
            kind,
            ..SpellEffect::blank(1, 0)
        };
        HitTable::of(&hdr, &[effect])
    }

    #[test]
    fn pick_pocket_rolls_for_resist_without_a_damage_effect() {
        assert_eq!(table(1, false, E_PICKPOCKET), Some(HitTable::Spell));
    }

    #[test]
    fn a_damage_spell_rolls_the_table_of_its_damage_class() {
        assert_eq!(table(1, true, E_DAMAGE), Some(HitTable::Spell));
        assert_eq!(
            table(2, true, E_DAMAGE),
            Some(HitTable::Weapon { ranged: false })
        );
        assert_eq!(
            table(3, true, E_DAMAGE),
            Some(HitTable::Weapon { ranged: true })
        );
        assert_eq!(table(0, true, E_DAMAGE), None);
    }

    #[test]
    fn a_weapon_strike_follows_its_damage_class_too() {
        assert_eq!(
            table(2, true, E_WEAPON_STRIKE),
            Some(HitTable::Weapon { ranged: false })
        );
        assert_eq!(table(1, true, E_WEAPON_STRIKE), Some(HitTable::Spell));
        assert_eq!(table(0, true, E_FINISHER_DAMAGE), None);
    }

    #[test]
    fn a_helpful_spell_and_a_queued_strike_roll_no_hit_at_cast() {
        assert_eq!(table(1, false, crate::spell::E_HEAL), None);
        assert_eq!(table(2, true, E_NEXT_SWING), None);
    }

    #[test]
    fn a_harmful_melee_spell_without_damage_rolls_the_weapon_table() {
        assert_eq!(
            table(2, true, crate::spell::A_MOD_SPEED),
            Some(HitTable::Weapon { ranged: false })
        );
    }
}

#[cfg(test)]
mod launch_packet_tests {
    use super::*;

    #[test]
    fn consume_reports_damage_once_under_the_original_caster() {
        let mut logs = UnitLogs::default();
        logs.add(
            7,
            &EffectHit {
                dealt: 10,
                ..Default::default()
            },
        );
        assert_eq!(logs.take_for_launch(7, 42, 7).damage, 0);
        assert_eq!(logs.take_for_launch(42, 42, 7).damage, 10);
        assert_eq!(logs.take_for_launch(42, 42, 7).damage, 0);
    }

    #[test]
    fn execute_logs_keep_scripted_spawn_order_and_skip_hidden_or_damaging_casts() {
        use lyracore_protocol::codec::ExecuteLog;
        let mut header = Spell::blank(21968, "Guardians");
        let effect = SpellEffect {
            kind: E_SCRIPTED,
            p1: 42,
            ..SpellEffect::blank(21968, 1)
        };
        let hit = EffectHit {
            execute: [31, 27, 49]
                .map(|guid| ExecuteLog::Target { effect: 42, guid })
                .to_vec(),
            ..EffectHit::default()
        };
        let mut entries = Vec::new();
        let effects = std::slice::from_ref(&effect);
        record_execution(
            &mut entries,
            CastOrigin::Triggered,
            &header,
            effects,
            &effect,
            &hit,
        );
        assert!(entries.is_empty());
        header.visual_id = 1;
        record_execution(
            &mut entries,
            CastOrigin::Triggered,
            &header,
            effects,
            &effect,
            &hit,
        );
        assert_eq!(
            entries,
            [
                (1, hit.execute[0]),
                (1, hit.execute[1]),
                (1, hit.execute[2])
            ]
        );
        let damage = SpellEffect {
            kind: E_DAMAGE,
            ..SpellEffect::blank(21968, 0)
        };
        entries.clear();
        record_execution(
            &mut entries,
            CastOrigin::Triggered,
            &header,
            &[damage],
            &effect,
            &hit,
        );
        assert!(entries.is_empty());
    }

    #[test]
    fn a_triggered_projectile_logs_creation_only_when_the_effect_runs() {
        let mut header = Spell::blank(8338, "Travelling grant");
        header.speed_yps = 12.0;
        let effect = SpellEffect {
            kind: E_CREATE_ITEM,
            p0: 5350,
            ..SpellEffect::blank(8338, 2)
        };
        let entry = |header: &Spell, outcome| {
            creation_log_entry(
                CastOrigin::Triggered,
                header,
                std::slice::from_ref(&effect),
                &effect,
                outcome,
            )
        };
        assert_eq!(entry(&header, ItemGrantOutcome::None), None);
        assert_eq!(entry(&header, ItemGrantOutcome::Granted), Some((2, 5350)));
        assert_eq!(entry(&header, ItemGrantOutcome::Refused), Some((2, 5350)));
        header.spell_id = 6201;
        assert_eq!(entry(&header, ItemGrantOutcome::Granted), None);
    }

    #[test]
    fn item_creation_logs_require_a_visible_launch_without_school_damage() {
        let mut header = Spell::blank(8338, "Create item");
        let created = SpellEffect {
            kind: E_CREATE_ITEM,
            ..SpellEffect::blank(8338, 2)
        };
        let effects = [
            SpellEffect {
                kind: E_DAMAGE,
                ..SpellEffect::blank(8338, 0)
            },
            created,
        ];
        assert!(logs_execution(
            CastOrigin::Direct(CastPhase::Start),
            &header,
            &effects[1..]
        ));
        assert!(!logs_execution(
            CastOrigin::Triggered,
            &header,
            &effects[1..]
        ));
        header.visual_id = 1;
        assert!(logs_execution(
            CastOrigin::Triggered,
            &header,
            &effects[1..]
        ));
        assert!(!logs_execution(CastOrigin::Triggered, &header, &effects));
        assert!(!logs_execution(
            CastOrigin::Direct(CastPhase::Start),
            &header,
            &effects
        ));
    }

    #[test]
    fn a_triggered_cast_with_no_visual_channel_or_speed_sends_no_launch() {
        let dummy = Spell::blank(18350, "Dummy Trigger");
        let triggered = [
            CastOrigin::AuraTriggered {
                source_spell: 13810,
                raising_spell: 0,
                added_points: 0,
            },
            CastOrigin::Triggered,
            CastOrigin::DeadCreatureCallbackTriggered,
            CastOrigin::ChanceOnHit,
            CastOrigin::Trap,
            CastOrigin::Direct(CastPhase::Trigger),
        ];
        assert!(triggered.iter().all(|origin| !origin.sends_launch(&dummy)));
        let shown = [
            Spell {
                visual_id: 1,
                ..dummy.clone()
            },
            Spell {
                cast_flags: crate::spell::CAST_FLAG_CHANNELED,
                ..dummy.clone()
            },
            Spell {
                speed_yps: 20.0,
                ..dummy.clone()
            },
        ];
        assert!(triggered
            .iter()
            .all(|origin| shown.iter().all(|hdr| origin.sends_launch(hdr))));
        assert!(!CastOrigin::Unseen.sends_launch(&shown[0]));
    }

    #[test]
    fn a_cast_that_is_not_triggered_always_sends_its_launch() {
        let dummy = Spell::blank(18350, "Dummy Trigger");
        assert!(CastOrigin::Direct(CastPhase::Start).sends_launch(&dummy));
    }
}

// vmangos Unit.cpp:10374 and Object.cpp:1874. Combat spells compare XY strictly.
fn combat_spell_reaches(horizontal_sq: f32, reach: f32, modifier: f32, moving: bool) -> bool {
    let limit = (reach + 1. + modifier + 4. / 3.).max(5.) + if moving { 2.66 } else { 0. };
    horizontal_sq < limit * limit
}

#[test]
fn combat_spell_range_has_a_strict_horizontal_edge_and_no_retry_allowance() {
    assert!(!combat_spell_reaches(25., 2., 0., false));
    assert!(combat_spell_reaches(24.99, 2., 0., false));
    assert!(!combat_spell_reaches(36., 3., 0., false));
    assert!(combat_spell_reaches(36., 3., 1., false));
    assert!(combat_spell_reaches(49., 3., 0., true));
}
