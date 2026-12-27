use spacetimedb::{table, ReducerContext, Table};

use crate::creatures::eventai::movement::{evading, returning_home};
use crate::creatures::twins;
use crate::{game_spell, game_spell_effect, game_world_entity, WorldEntity};
use lyracore_shared::spell::taxonomy::A_DAMAGE_SHIELD;

use super::*;

#[table(
    accessor = game_creature_lethal_damage_floor,
    name = "volatile_game_creature_lethal_damage_floor",
)]
pub struct CreatureLethalDamageFloor {
    #[primary_key]
    #[unique]
    pub creature_guid: u64,
    pub definition_revision: u64,
    pub notification_sent: bool,
    #[default(1u32)]
    pub threshold: u32,
}

#[derive(Clone, Copy)]
pub(crate) struct FinalDamage {
    pub amount: u32,
    pub absorbed: u32,
    avoided: u32,
    lethal_prevented: bool,
}

pub(crate) fn set_lethal_damage_floor(
    ctx: &ReducerContext,
    creature_guid: u64,
    definition_revision: u64,
    enabled: bool,
) -> bool {
    set_damage_threshold(ctx, creature_guid, definition_revision, u32::from(enabled))
}

pub(crate) fn set_damage_threshold(
    ctx: &ReducerContext,
    creature_guid: u64,
    definition_revision: u64,
    threshold: u32,
) -> bool {
    let Some(creature) = ctx.db.game_world_entity().guid().find(creature_guid) else {
        return false;
    };
    if creature.is_player() || creature.dead {
        return false;
    }
    let floors = ctx.db.game_creature_lethal_damage_floor();
    // A script can explicitly switch off a template's initial protection.
    if threshold == 0
        && !creature.has_trait(lyracore_shared::constants::creature_traits::UNKILLABLE)
    {
        floors.creature_guid().delete(creature_guid);
        return true;
    }
    let row = CreatureLethalDamageFloor {
        creature_guid,
        definition_revision,
        notification_sent: false,
        threshold,
    };
    match floors.creature_guid().find(creature_guid) {
        Some(_) => {
            floors.creature_guid().update(row);
        }
        None => {
            floors.insert(row);
        }
    }
    true
}

pub(crate) fn clear_lethal_damage_floor(ctx: &ReducerContext, creature_guid: u64) {
    ctx.db
        .game_creature_lethal_damage_floor()
        .creature_guid()
        .delete(creature_guid);
}

pub(crate) fn clear_stale_lethal_damage_floor(
    ctx: &ReducerContext,
    creature_guid: u64,
    current_revision: u64,
) {
    let floors = ctx.db.game_creature_lethal_damage_floor();
    if floors
        .creature_guid()
        .find(creature_guid)
        .is_some_and(|row| row.definition_revision != current_revision)
    {
        floors.creature_guid().delete(creature_guid);
    }
}

pub(crate) fn final_damage(
    ctx: &ReducerContext,
    target_guid: u64,
    post_mitigation: u32,
) -> FinalDamage {
    let Some(target) = ctx.db.game_world_entity().guid().find(target_guid) else {
        return FinalDamage {
            amount: post_mitigation,
            absorbed: 0,
            avoided: 0,
            lethal_prevented: false,
        };
    };
    lethal_floor_amount(
        target.health,
        post_mitigation,
        damage_threshold(ctx, &target),
    )
}

pub(crate) fn damage_threshold(ctx: &ReducerContext, target: &WorldEntity) -> u32 {
    if target.is_player() || target.dead {
        return 0;
    }
    let base = u32::from(target.has_trait(lyracore_shared::constants::creature_traits::UNKILLABLE));
    let floors = ctx.db.game_creature_lethal_damage_floor();
    let Some(row) = floors.creature_guid().find(target.guid) else {
        return base;
    };
    if row.definition_revision
        != crate::creatures::current_definition_revision(ctx, target.guid).value
    {
        floors.creature_guid().delete(target.guid);
        return base;
    }
    row.threshold
}

// d9173eca Unit::DealDamage caps every hit, even when it would leave the victim alive.
fn lethal_floor_amount(health: u32, post_mitigation: u32, threshold: u32) -> FinalDamage {
    let lethal_prevented = threshold != 0 && is_lethal(health, post_mitigation);
    FinalDamage {
        amount: if threshold == 0 {
            post_mitigation
        } else {
            post_mitigation.min(health.saturating_sub(threshold))
        },
        absorbed: 0,
        avoided: 0,
        lethal_prevented,
    }
}

pub(crate) fn commit_death_prevention(
    ctx: &ReducerContext,
    creature_guid: u64,
    attacker_guid: u64,
) {
    let floors = ctx.db.game_creature_lethal_damage_floor();
    let Some(mut row) = floors.creature_guid().find(creature_guid) else {
        return;
    };
    if row.notification_sent {
        return;
    }
    row.notification_sent = true;
    floors.creature_guid().update(row);
    crate::hooks::fire_on_death_prevented(
        ctx,
        &crate::hooks::DeathPreventedPayload {
            creature_guid,
            attacker_guid,
        },
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HitSource {
    MainHand,
    OffHand,
    Ranged,
    MeleeSpell,
    Spell,
    Triggered,
    DamageShield,
    SplitDamage,
}

impl HitSource {
    pub(crate) fn is_weapon(self) -> bool {
        matches!(self, Self::MainHand | Self::OffHand | Self::Ranged)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Hit {
    pub source: HitSource,
    /// Unit::DealDamage's DIRECT_DAMAGE, independent of weapon proc classification.
    pub direct_damage: bool,
    pub spell_id: u32,
    pub crit: bool,
    pub blocked: bool,
    /// Direct spell damage before block, resist and absorb, for spell proc scripts.
    pub original_spell_damage: u32,
    pub periodic: bool,
    /// The missile already passed its impact checks, including friendliness.
    pub delayed: bool,
    /// A reflected spell returns to its own caster without another hostility check.
    pub reflected: bool,
    /// A unit after the first that one cast reached, vmangos `m_targetNum > 1`.
    pub secondary_target: bool,
    /// The victim was a Character that did not stand when the hit struck.
    pub seated_victim: bool,
    /// The proc pass raised the cast that deals the hit, vmangos `Spell::IsTriggeredByProc`.
    pub raised_by_proc: bool,
    /// The Spell whose hit raised the Proc Trigger that cast this hit's Spell, zero for none.
    pub raising_spell: u32,
}

impl Hit {
    pub(crate) fn weapon(source: HitSource, crit: bool) -> Self {
        Self::spell(source, 0, crit)
    }

    pub(crate) fn spell(source: HitSource, spell_id: u32, crit: bool) -> Self {
        Self {
            source,
            direct_damage: source.is_weapon() && spell_id == 0,
            spell_id,
            crit,
            blocked: false,
            original_spell_damage: 0,
            periodic: false,
            delayed: false,
            reflected: false,
            secondary_target: false,
            seated_victim: false,
            raised_by_proc: false,
            raising_spell: 0,
        }
    }

    // SpellEffects.cpp:283 uses DIRECT_DAMAGE for the remaining health.
    // Retain the spell identity for proc, combat and weapon skill checks.
    pub(crate) fn instant_kill(spell_id: u32) -> Self {
        Self {
            direct_damage: true,
            ..Self::spell(HitSource::Spell, spell_id, false)
        }
    }

    /// A queued strike's hit: a main-hand hit that carries the strike's Spell id.
    pub(crate) fn is_queued_strike(&self) -> bool {
        self.source == HitSource::MainHand && self.spell_id != 0
    }

    pub(crate) fn raised_by_proc(self) -> Self {
        Self {
            raised_by_proc: true,
            ..self
        }
    }

    pub(crate) fn raised_by_spell(self, raising_spell: u32) -> Self {
        Self {
            raising_spell,
            ..self
        }
    }

    /// vmangos `Unit::DealDamage`: a landed hit spares the Auras of the Spell whose hit raised the
    /// Proc Trigger that cast it, and otherwise those of its own Spell.
    pub(crate) fn spared_spell(&self) -> u32 {
        if self.raising_spell != 0 {
            self.raising_spell
        } else {
            self.spell_id
        }
    }

    pub(crate) fn as_secondary_target(self) -> Self {
        Self {
            secondary_target: true,
            ..self
        }
    }

    pub(crate) fn on_seated_victim(self, seated_victim: bool) -> Self {
        Self {
            seated_victim,
            ..self
        }
    }

    pub(crate) fn with_block(self, blocked: u32) -> Self {
        Self {
            blocked: blocked > 0,
            ..self
        }
    }
}

pub(crate) struct HitOutcome {
    pub killed: bool,
    pub duel_completed: bool,
}

impl HitOutcome {
    pub(crate) fn combat_ended(self) -> bool {
        self.killed || self.duel_completed
    }
}

pub(crate) fn is_lethal(health: u32, dmg: u32) -> bool {
    dmg > 0 && health <= dmg
}

/// The Duel that a hit ends, with its winner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DuelFinish {
    pub(crate) duel_id: u64,
    pub(crate) winner_guid: u64,
    /// The winner, its unit or a reflected spell leaves the loser at 1 health.
    pub(crate) spares_loser: bool,
}

/// vmangos `Unit::DealDamage` ends the Duel of a duelist that any unit, or none, hits to 1 health
/// or less, from the challenge on. Reflected damage also spares the losing caster.
pub(crate) fn duel_finished_by(
    ctx: &ReducerContext,
    attacker: Option<&WorldEntity>,
    target: &WorldEntity,
    reflected: bool,
) -> Option<DuelFinish> {
    if !target.is_player() {
        return None;
    }
    let duel = crate::duel::duel_involving(ctx, target.guid)?;
    let winner_guid = crate::duel::opponent_in(&duel, target.guid);
    let spares_loser = reflected
        || attacker
            .and_then(|attacker| crate::pvp::affecting_character(ctx, attacker))
            .is_some_and(|attacking| attacking.guid == winner_guid);
    Some(DuelFinish {
        duel_id: duel.id,
        winner_guid,
        spares_loser,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DamageResult {
    Survives,
    EndsDuel(DuelFinish),
    Floored,
    Dies,
}

/// vmangos `Unit::DealDamage` tests `damage + 1 >= health` for a duelist, so the loser keeps 1 health.
fn leaves_one_health_or_less(health: u32, dmg: u32) -> bool {
    dmg > 0 && dmg.saturating_add(1) >= health
}

/// What `dmg` does to a unit at `health`. `floored` is asked only for a lethal hit on a unit outside
/// a Duel: the Lethal Damage Floor protects creatures, never a duelist.
pub(crate) fn damage_result(
    health: u32,
    dmg: u32,
    duel: Option<DuelFinish>,
    floored: impl FnOnce() -> bool,
) -> DamageResult {
    let lethal = is_lethal(health, dmg);
    match duel {
        Some(finish) if leaves_one_health_or_less(health, dmg) => {
            if finish.spares_loser || !lethal {
                DamageResult::EndsDuel(finish)
            } else {
                DamageResult::Dies
            }
        }
        _ if !lethal => DamageResult::Survives,
        _ => {
            if floored() {
                DamageResult::Floored
            } else {
                DamageResult::Dies
            }
        }
    }
}

pub(crate) fn is_killing_blow(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target: &WorldEntity,
    dmg: u32,
) -> bool {
    let attacker = ctx.db.game_world_entity().guid().find(attacker_guid);
    let duel = duel_finished_by(ctx, attacker.as_ref(), target, false);
    damage_result(target.health, dmg, duel, || false) == DamageResult::Dies
}

// Absorb before lethal checks and godmode so even a zeroed hit drains shields.
pub(crate) fn fold_incoming_damage(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
    rolled: u32,
    school_mask: u8,
    spell_id: u32,
) -> (u32, u32) {
    let entities = ctx.db.game_world_entity();
    let outgoing_pct =
        crate::modifiers::combat_field_bonus(ctx, attacker_guid, crate::spell::COMBAT_DMG_DONE);
    let incoming = crate::spell::apply_damage_pct(rolled, outgoing_pct);
    let dealt = crate::spell::absorb_incoming(
        ctx,
        attacker_guid,
        target_guid,
        incoming,
        school_mask,
        spell_id,
        false,
        |guid| entities.guid().find(guid),
    );
    let dealt = landed_amount(entities.guid().find(target_guid).as_ref(), dealt);
    (dealt, incoming - dealt)
}

// A godmode target takes no damage; the rule applies when damage lands.
fn landed_amount(target: Option<&WorldEntity>, amount: u32) -> u32 {
    if target.is_some_and(|target| target.godmode) {
        0
    } else {
        amount
    }
}

// vmangos rewards a Character taken rage for health lost to another unit, weapon or not.
pub(crate) fn taken_rage(ctx: &ReducerContext, target: &WorldEntity, lost: u32) -> u32 {
    const BERSERKER_RAGE: u32 = 18499;
    let now = crate::time::now(ctx);
    let berserker = crate::spell::auras_on(ctx, target.guid).any(|aura| {
        aura.spell_id == BERSERKER_RAGE
            && aura.effect_id == lyracore_package_delta::packed_spell_effect_id(BERSERKER_RAGE, 0)
            && aura.expires_at > now
    });
    rage_from_damage(target.level, lost, false, berserker)
}

// GameObject.cpp:533-537 sends owned traps through their owner. For an object
// caster SpellCaster.cpp:1880-1886 delegates DealDamage to the victim itself.
// Keep the original spell source for mitigation and the combat log.
fn damage_dealer(source: u64, victim: u64) -> u64 {
    if crate::gameobject::is_gameobject_guid(source) {
        victim
    } else {
        source
    }
}

fn reward_taken_rage(
    ctx: &ReducerContext,
    target: &mut WorldEntity,
    attacker_guid: u64,
    health_before: u32,
) {
    if attacker_guid != target.guid && target.is_player() && is_rage_user(target) {
        let lost = health_before.saturating_sub(target.health);
        let gain = taken_rage(ctx, target, lost);
        target.power = target.power.saturating_add(gain).min(target.max_power);
    }
}

// The original attacker deals the share as DOT damage, without another outgoing bonus,
// hostility check or proc event. The log reports only absorbs from DealDamageMods.
pub(crate) fn land_split_damage(
    ctx: &ReducerContext,
    attacker_guid: u64,
    caster: &WorldEntity,
    spell_id: u32,
    school_mask: u8,
    (amount, absorbed): (u32, u32),
    periodic: bool,
) {
    let prevented = caster.is_flying() || returning_home(ctx, caster.guid);
    let dealt = if prevented { 0 } else { amount };
    let (map_id, instance_id, grid_x, grid_y) = crate::helpers::grid_of(ctx, attacker_guid);
    crate::SpellImpactEvent::insert_split(
        ctx,
        periodic,
        crate::SpellImpactEvent {
            id: 0,
            caster_guid: attacker_guid,
            target_guid: caster.guid,
            spell_id,
            created_at: crate::time::now(ctx),
            damage: dealt,
            school: crate::spell::school_index(school_mask),
            is_crit: false,
            resisted: 0,
            absorbed: amount - dealt,
            map_id,
            instance_id,
            grid_x,
            grid_y,
            blocked: 0,
        },
    );
    let mut damage = final_damage(ctx, caster.guid, landed_amount(Some(caster), dealt));
    damage.absorbed = absorbed;
    apply_hit(
        ctx,
        attacker_guid,
        caster.guid,
        damage,
        Hit::spell(HitSource::SplitDamage, spell_id, false),
    );
}

// NecroticShard::DamageTaken permits the shard and its own faction's death spells.
fn accepts_damage(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
    hit: &Hit,
) -> bool {
    if hit.spell_id == 18788 && hit.source == HitSource::Spell {
        return target.owner_guid == attacker.guid;
    }
    // Mark of Kazzak explodes from the victim onto its friendly area (targets 22/30).
    if hit.source == HitSource::Triggered && hit.spell_id == 21058 {
        return !target.is_flying() && super::may_help(ctx, attacker, target);
    }
    if matches!(target.entry, 16136 | 16172) && !target.is_player() {
        return attacker.faction_template == target.faction_template;
    }
    hit.delayed
        || (hit.reflected && attacker.guid == target.guid)
        || may_harm(ctx, attacker, target)
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep hit mitigation, absorption and lethal damage callbacks in resolution order"
)]
pub(crate) fn apply_hit(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
    damage: FinalDamage,
    hit: Hit,
) -> HitOutcome {
    let miss = HitOutcome {
        killed: false,
        duel_completed: false,
    };
    let entities = ctx.db.game_world_entity();
    let Some(mut target) = entities.guid().find(target_guid) else {
        return miss;
    };
    // vmangos `DealDamageMods` zeroes damage to an evading creature.
    if target.dead || target.redemption_killer.is_some() || evading(ctx, target_guid) {
        return miss;
    }
    let weapon = hit.source.is_weapon();
    let attacker = entities.guid().find(attacker_guid);
    let dmg = if matches!(target.entry, 14484 | 14485)
        && attacker.as_ref().is_some_and(|a| a.entry == 14489)
    {
        use spacetimedb::rand::Rng;
        ctx.rng().gen_range(80..=105)
    } else {
        damage.amount
    };
    // vmangos transfers damage and retaliates without another hostility check.
    let indirect = matches!(hit.source, HitSource::DamageShield | HitSource::SplitDamage);
    if !indirect
        && attacker
            .as_ref()
            .is_some_and(|attacker| !accepts_damage(ctx, attacker, &target, &hit))
    {
        return miss;
    }
    // vmangos Unit::DealDamage flags even a fully absorbed hit; a weapon flags at its swing.
    if !indirect && !weapon {
        if let Some(attacker) = &attacker {
            crate::pvp::harmed(ctx, attacker, &target);
        }
    }
    let reward_dealt_rage = |credit| {
        if hit.direct_damage
            && attacker_guid != target_guid
            && attacker
                .as_ref()
                .is_some_and(|a| a.is_player() && is_rage_user(a))
        {
            if let Some(mut fresh) = entities.guid().find(attacker_guid) {
                let gain = rage_from_damage(fresh.level, credit, true, false);
                fresh.power = fresh.power.saturating_add(gain).min(fresh.max_power);
                fresh.update(ctx);
            }
        }
    };
    if attacker.is_some() && attacker_guid != target_guid && (dmg != 0 || damage.absorbed != 0) {
        crate::creatures::aq_actors::attacked(ctx, &target);
    }
    if weapon && !target.godmode {
        refresh_victim_leash(ctx, attacker_guid, target_guid);
    }
    if dmg == 0 && !damage.lethal_prevented {
        if damage.avoided > 0 {
            // Unit::DealDamage truncates 75% of the prevented damage before Player::RewardRage.
            reward_dealt_rage((u64::from(damage.avoided) * 3 / 4) as u32);
        }
        // vmangos `Unit::DealDamage` still breaks Auras and cancels casts under a hit absorbed whole.
        if damage.absorbed > 0 && !target.godmode {
            if let Some(attacker) = &attacker {
                crate::spell::proc::practice_attack(ctx, attacker, &target, &hit);
            }
            if attacker.is_some() && !target.is_player() {
                crate::creatures::tick::critter::hit(ctx, target_guid, attacker_guid);
            }
            let periodic = is_periodic(ctx, hit);
            crate::spell::break_auras_on_absorbed_hit(
                ctx,
                target_guid,
                if weapon { attacker_guid } else { 0 },
                periodic,
                hit.spared_spell(),
            );
            if !periodic {
                crate::spell::interrupt_on_absorbed_hit(ctx, target_guid);
            }
        }
        return miss;
    }
    let reward_source = crate::loot::tag::controlling_character(ctx, attacker_guid);
    let target_is_player = target.is_player();
    if damage.lethal_prevented && dmg == 0 {
        super::wear::wear_for_landed_damage(ctx, attacker.as_ref(), target_guid, target_is_player);
        commit_death_prevention(ctx, target_guid, attacker_guid);
        return miss;
    }
    crate::encounter::dungeons::scholomance::damage(ctx, &target, dmg);
    twins::mirror(ctx, &target, twins::Change::Damage(dmg), None);
    crate::creatures::anubisath::damage_taken(ctx, &mut target);
    if let Some(source) = attacker.as_ref() {
        crate::creatures::training_dummy::hit(ctx, &target, source.guid);
        crate::creatures::minion_casts::damage_taken(ctx, &target);
    }
    crate::creatures::maws::damage_taken(ctx, &target);
    crate::creatures::dire_maul_reactions::damage_taken(ctx, &target);
    crate::creatures::ruins::damage_taken(ctx, &target);
    crate::creatures::u2_e::damage_taken(ctx, &target, attacker.as_ref());
    crate::creatures::vekniss::damage_taken(ctx, &target);
    if crate::creatures::tapoke::prevent_damage(ctx, &target, dmg)
        || crate::creatures::stormwind_duels::prevent_damage(ctx, &target, attacker.as_ref(), dmg)
    {
        return miss;
    }
    if crate::instance::molten_core::reactions::prevent_damage(ctx, &mut target, dmg) {
        return miss;
    }
    let duel = duel_finished_by(ctx, attacker.as_ref(), &target, hit.reflected);
    // resolve_damage has already applied the Lethal Damage Floor.
    let result = damage_result(target.health, dmg, duel, || false);
    if crate::loot::tag::record_damage(ctx, &target, attacker.as_ref(), dmg, result) {
        // Preserve the tap when this pre-hit snapshot writes the new health.
        target.dynamic_flags |= lyracore_shared::constants::unit_dynamic_flags::TAPPED;
    }
    crate::honor::damaged(ctx, attacker.as_ref(), &target, dmg);
    reward_dealt_rage(dmg);

    if !target_is_player {
        if let Some(attacker) = &attacker {
            crate::spell::proc::practice_attack(ctx, attacker, &target, &hit);
        }
    }

    let periodic = is_periodic(ctx, hit);
    let dealer = damage_dealer(attacker_guid, target_guid);
    if let DamageResult::EndsDuel(finish) = result {
        let before = target.health;
        target.health = 1;
        reward_taken_rage(ctx, &mut target, dealer, before);
        target.update(ctx);
        // vmangos `Unit::DealDamage` breaks the loser's Auras and pushes back its cast and channel
        // before the Duel ends.
        crate::spell::break_auras_on_damage(ctx, target_guid, 0, periodic, hit.spared_spell());
        if !periodic {
            crate::spell::pushback_on_damage(ctx, target_guid, dealer);
        }
        super::wear::wear_for_landed_damage(ctx, attacker.as_ref(), target_guid, target_is_player);
        crate::duel::end_duel_fight(
            ctx,
            finish.duel_id,
            crate::duel::completion_kind::WON,
            finish.winner_guid,
            target_guid,
        );
        crate::spell::proc::run_proc_pass(
            ctx,
            attacker_guid,
            target_guid,
            &hit,
            true,
            (dmg, damage.absorbed),
        );
        return HitOutcome {
            killed: false,
            duel_completed: true,
        };
    }
    if result == DamageResult::Dies {
        crate::native::combat::during_death(|| {
            if target_is_player {
                super::death::kill_player_by_hit(ctx, target_guid, attacker_guid, hit.spell_id);
            } else {
                super::death::kill_creature_by(
                    ctx,
                    target_guid,
                    attacker.as_ref().map(|_| attacker_guid),
                    reward_source,
                );
            }
        });
        crate::spell::proc::run_proc_pass(
            ctx,
            attacker_guid,
            target_guid,
            &hit,
            false,
            (dmg, damage.absorbed),
        );
        return HitOutcome {
            killed: true,
            duel_completed: false,
        };
    }
    let accrues_threat = !target_is_player
        && (reward_source.is_some()
            || attacker
                .as_ref()
                .is_some_and(|unit| !unit.dead && answers_attack(ctx, unit, &target)));
    if target_is_player && reward_source.is_none() {
        if let Some(attacker) = &attacker {
            crate::spell::proc::practice_attack(ctx, attacker, &target, &hit);
        }
    }
    let before = target.health;
    target.health = crate::spell::damaged_value(target.health, dmg as i32);
    crate::encounter::dungeons::naxxramas::kel_thuzad::request_aid(ctx, &target);
    reward_taken_rage(ctx, &mut target, dealer, before);
    target.update(ctx);
    if !weapon
        && !periodic
        && !indirect
        && attacker_guid != target_guid
        && attacker
            .as_ref()
            .is_some_and(|unit| unit.is_player() && !unit.dead && unit.health > 0)
    {
        super::engage::remember_spell_victim(ctx, attacker_guid, target_guid);
    }
    super::wear::wear_for_landed_damage(ctx, attacker.as_ref(), target_guid, target_is_player);
    if damage.lethal_prevented {
        commit_death_prevention(ctx, target_guid, attacker_guid);
    }
    if weapon {
        engage_passive_creature(ctx, target_guid, attacker_guid);
    }

    crate::spell::break_auras_on_damage(
        ctx,
        target_guid,
        if weapon { attacker_guid } else { 0 },
        periodic,
        hit.spared_spell(),
    );
    // vmangos `Unit::DealDamage` neither delays nor cancels a cast or channel for DOT damage.
    if !periodic {
        crate::spell::pushback_on_damage(ctx, target_guid, dealer);
    }
    if !target_is_player && attacker.is_some() {
        crate::creatures::tick::critter::hit(ctx, target_guid, attacker_guid);
    }
    if accrues_threat {
        crate::threat::add_hit_threat(
            ctx,
            target_guid,
            attacker_guid,
            hit.spell_id,
            dmg as f32,
            hit.crit,
        );
        // A periodic tick adds threat but does not repeat the cast's AttackedBy.
        if !weapon && !indirect && !periodic {
            crate::spell::arm_spell_retaliation(ctx, attacker_guid, target_guid);
        }
    }
    crate::spell::proc::run_proc_pass(
        ctx,
        attacker_guid,
        target_guid,
        &hit,
        true,
        (dmg, damage.absorbed),
    );
    HitOutcome {
        killed: false,
        duel_completed: false,
    }
}

/// Damage after outgoing and taken modifiers, absorbs, godmode and the Lethal Damage Floor.
#[derive(Clone, Copy)]
pub(crate) struct ResolvedDamage {
    damage: FinalDamage,
}

impl ResolvedDamage {
    pub(super) fn with_avoided_damage(
        mut self,
        ctx: &ReducerContext,
        attacker_guid: u64,
        avoided: u32,
    ) -> Self {
        if avoided > 0 {
            let pct = crate::modifiers::combat_field_bonus(
                ctx,
                attacker_guid,
                crate::spell::COMBAT_DMG_DONE,
            );
            self.damage.avoided = crate::spell::apply_damage_pct(avoided, pct);
        }
        self
    }

    pub(crate) fn amount(self) -> u32 {
        self.damage.amount
    }

    pub(crate) fn absorbed(self) -> u32 {
        self.damage.absorbed
    }

    pub(crate) fn land(
        self,
        ctx: &ReducerContext,
        attacker_guid: u64,
        target_guid: u64,
        hit: Hit,
    ) -> HitOutcome {
        let outcome = apply_hit(ctx, attacker_guid, target_guid, self.damage, hit);
        if hit.source.is_weapon() && !outcome.killed && !outcome.duel_completed {
            crate::creatures::pet::attacked_by(ctx, target_guid, attacker_guid);
        }
        outcome
    }
}

pub(crate) fn resolve_damage(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
    rolled: u32,
    school_mask: u8,
    spell_id: u32,
) -> ResolvedDamage {
    let (dealt, absorbed) = fold_incoming_damage(
        ctx,
        attacker_guid,
        target_guid,
        rolled,
        school_mask,
        spell_id,
    );
    ResolvedDamage {
        damage: FinalDamage {
            absorbed,
            ..final_damage(ctx, target_guid, dealt)
        },
    }
}

/// A projectile's damage, folded at launch; godmode applies at launch and impact, the floor at impact.
#[derive(Clone, Copy)]
pub(crate) struct FrozenDamage {
    amount: u32,
    absorbed: u32,
}

impl FrozenDamage {
    pub(crate) fn launch(
        ctx: &ReducerContext,
        attacker_guid: u64,
        target_guid: u64,
        rolled: u32,
        school_mask: u8,
        spell_id: u32,
    ) -> Self {
        let (amount, absorbed) = fold_incoming_damage(
            ctx,
            attacker_guid,
            target_guid,
            rolled,
            school_mask,
            spell_id,
        );
        Self { amount, absorbed }
    }

    pub(crate) fn stored(amount: u32, absorbed: u32) -> Self {
        Self { amount, absorbed }
    }

    pub(crate) fn amount(self) -> u32 {
        self.amount
    }

    pub(crate) fn absorbed(self) -> u32 {
        self.absorbed
    }

    pub(crate) fn resolve(self, ctx: &ReducerContext, target: &WorldEntity) -> ResolvedDamage {
        ResolvedDamage {
            damage: FinalDamage {
                absorbed: self.absorbed,
                ..final_damage(ctx, target.guid, landed_amount(Some(target), self.amount))
            },
        }
    }
}

/// Spell and triggered damage: a dead or unharmable target takes nothing. Non-periodic damage,
/// even 0, ends the attacker's stealth. Returns the damage dealt and the amount absorbed.
pub(crate) fn deal_damage(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
    basis: i32,
    school_mask: u8,
    hit: Hit,
) -> (u32, u32) {
    let entities = ctx.db.game_world_entity();
    let Some(target) = entities.guid().find(target_guid) else {
        return (0, 0);
    };
    if target.dead || target.redemption_killer.is_some() || evading(ctx, target_guid) {
        return (0, 0);
    }
    if entities
        .guid()
        .find(attacker_guid)
        .is_some_and(|attacker| !accepts_damage(ctx, &attacker, &target, &hit))
    {
        return (0, 0);
    }
    if !is_periodic(ctx, hit) {
        crate::spell::break_stealth(ctx, attacker_guid);
    }
    // Enter combat before a lethal hit, which removes the target.
    if spell_hit_enters_combat(ctx, attacker_guid, target_guid, hit) {
        engage_hit_units(ctx, attacker_guid, target_guid);
    }
    let resolved = resolve_damage(
        ctx,
        attacker_guid,
        target_guid,
        basis.max(0) as u32,
        school_mask,
        hit.spell_id,
    );
    if resolved.amount() == 0 && !resolved.damage.lethal_prevented {
        if resolved.absorbed() > 0 {
            resolved.land(ctx, attacker_guid, target_guid, hit);
        }
        return (0, resolved.absorbed());
    }
    resolved.land(ctx, attacker_guid, target_guid, hit);
    (resolved.amount(), resolved.absorbed())
}

fn unit_may_enter_combat_with(ctx: &ReducerContext, attacker_guid: u64, target_guid: u64) -> bool {
    damage_dealer(attacker_guid, target_guid) != target_guid
        && !ctx
            .db
            .game_world_entity()
            .guid()
            .find(target_guid)
            .is_some_and(|target| target.godmode)
}

/// vmangos `Unit::DealDamage` ShouldEnterCombat: any spell hit, whatever its damage, enters combat
/// unless it hits the unit itself or a unit in godmode, comes from a proc or a damage shield, or is
/// a periodic hit of a Spell that is not channelled.
pub(crate) fn spell_hit_enters_combat(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
    hit: Hit,
) -> bool {
    if !unit_may_enter_combat_with(ctx, attacker_guid, target_guid)
        || hit.raised_by_proc
        || hit.source == HitSource::DamageShield
        || spell_has_damage_shield(ctx, hit.spell_id)
    {
        return false;
    }
    !is_periodic(ctx, hit)
        || ctx
            .db
            .game_spell()
            .spell_id()
            .find(hit.spell_id)
            .is_some_and(|spell| spell.channelled())
}

const SPELL_ATTR_EX2_NOT_AN_ACTION: u32 = 0x1000_0000;

/// Whether a Ground Area enters combat with a unit it reaches (docs/schema.md#ground-areas).
pub(crate) fn ground_area_enters_combat(
    ctx: &ReducerContext,
    caster_guid: u64,
    target_guid: u64,
    spell_id: u32,
) -> bool {
    unit_may_enter_combat_with(ctx, caster_guid, target_guid)
        && !spell_has_damage_shield(ctx, spell_id)
        && ctx
            .db
            .game_spell()
            .spell_id()
            .find(spell_id)
            .is_some_and(|spell| {
                spell.allows_initial_threat()
                    && spell.attributes_ex_2 & SPELL_ATTR_EX2_NOT_AN_ACTION == 0
            })
}

fn spell_has_damage_shield(ctx: &ReducerContext, spell_id: u32) -> bool {
    ctx.db
        .game_spell_effect()
        .by_spell()
        .filter(&spell_id)
        .any(|effect| effect.kind == A_DAMAGE_SHIELD)
}

fn leash_recipient(aggressor: u64, victim: u64) -> Option<u64> {
    (aggressor != victim && lyracore_shared::guid::is_unit(victim)).then_some(victim)
}

fn refresh_victim_leash(ctx: &ReducerContext, aggressor: u64, victim: u64) {
    if let Some(guid) = leash_recipient(aggressor, victim) {
        refresh_leash(ctx, guid);
    }
}

#[test]
fn only_the_creature_receiving_aggression_extends_its_leash() {
    let wolf = lyracore_shared::guid::creature(1, 1);
    let boar = lyracore_shared::guid::creature(2, 1);
    assert_eq!(leash_recipient(wolf, 1), None);
    assert_eq!(leash_recipient(1, wolf), Some(wolf));
    assert_eq!(leash_recipient(wolf, boar), Some(boar));
    assert_eq!(leash_recipient(wolf, wolf), None);
}

/// vmangos `SetInCombatWithAggressor` and `SetInCombatWithVictim`.
pub(crate) fn engage_hit_units(ctx: &ReducerContext, attacker_guid: u64, target_guid: u64) {
    refresh_victim_leash(ctx, attacker_guid, target_guid);
    engage_passive_creature(ctx, target_guid, attacker_guid);
    super::engage::enter_hit_combat(ctx, attacker_guid, target_guid);
    crate::creatures::pet::attacked_by(ctx, target_guid, attacker_guid);
}

/// What environmental damage did to a Character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnvironmentalHit {
    /// Nothing landed: the Character is gone, dead or in godmode, or the damage was 0.
    Unhurt,
    /// The Character lost health and lives.
    Hurt,
    /// The hit killed the Character.
    Killed,
}

/// vmangos `Player::EnvironmentalDamage`; docs/schema.md#environmental-damage gives its reactions.
pub(crate) fn deal_environmental_damage(
    ctx: &ReducerContext,
    victim_guid: u64,
    dmg: u32,
    log: fn(&ReducerContext, u64, u32),
) -> EnvironmentalHit {
    environmental_hit(
        ctx,
        victim_guid,
        dmg,
        crate::spell::SCHOOL_MASK_PHYSICAL,
        log,
    )
}

pub(crate) fn environmental_hit(
    ctx: &ReducerContext,
    victim_guid: u64,
    dmg: u32,
    school: u8,
    log: impl FnOnce(&ReducerContext, u64, u32),
) -> EnvironmentalHit {
    let entities = ctx.db.game_world_entity();
    let hurtable = || {
        entities.guid().find(victim_guid).filter(|victim| {
            !victim.dead
                && victim.redemption_killer.is_none()
                && !victim.godmode
                && !crate::spell::immune_to_school(ctx, victim, school)
        })
    };
    if hurtable().is_none() {
        return EnvironmentalHit::Unhurt;
    }
    // Player::EnvironmentalDamage logs the whole hit before death or a duel can cap it.
    log(ctx, victim_guid, dmg);
    crate::spell::break_stealth(ctx, victim_guid);
    let Some(mut victim) = hurtable().filter(|_| dmg > 0) else {
        return EnvironmentalHit::Unhurt;
    };
    let before = victim.health;
    let duel = duel_finished_by(ctx, Some(&victim), &victim, false);
    let finish = match damage_result(before, dmg, duel, || false) {
        DamageResult::Dies => {
            super::death::kill_player(ctx, victim_guid, victim_guid);
            return EnvironmentalHit::Killed;
        }
        DamageResult::EndsDuel(finish) => {
            victim.health = 1;
            Some(finish)
        }
        DamageResult::Survives | DamageResult::Floored => {
            victim.health = before - dmg;
            None
        }
    };
    victim.update(ctx);
    crate::spell::break_auras_on_damage(ctx, victim_guid, 0, false, 0);
    crate::spell::pushback_on_damage(ctx, victim_guid, victim_guid);
    if let Some(finish) = finish {
        crate::duel::end_duel_fight(
            ctx,
            finish.duel_id,
            crate::duel::completion_kind::WON,
            finish.winner_guid,
            victim_guid,
        );
    }
    EnvironmentalHit::Hurt
}

/// vmangos `Player::EnvironmentalDamage`: immunity to SPELL_SCHOOL_MASK_NORMAL stops all of it.
pub(crate) fn immune_to_environmental_damage(ctx: &ReducerContext, victim: &WorldEntity) -> bool {
    crate::spell::immune_to_school(ctx, victim, crate::spell::SCHOOL_MASK_PHYSICAL)
}

// vmangos SPELL_ATTR_EX3_TREAT_AS_PERIODIC, kept in `attributes_ex_3`.
pub(crate) const SPELL_ATTR_EX3_TREAT_AS_PERIODIC: u32 = 0x0200_0000;

// An Aura tick, or a spell vmangos DealSpellDamage deals as DOT, keeps stealth.
fn is_periodic(ctx: &ReducerContext, hit: Hit) -> bool {
    hit.periodic
        || hit.source == HitSource::SplitDamage
        || (hit.spell_id != 0
            && ctx
                .db
                .game_spell()
                .spell_id()
                .find(hit.spell_id)
                .is_some_and(|spell| spell.attributes_ex_3 & SPELL_ATTR_EX3_TREAT_AS_PERIODIC != 0))
}

#[cfg(feature = "debug_reducers")]
mod fixtures;

#[cfg(test)]
mod lethality_tests {
    use super::{damage_result, lethal_floor_amount, DamageResult, DuelFinish};

    const FROM_OPPONENT: Option<DuelFinish> = Some(DuelFinish {
        duel_id: 7,
        winner_guid: 2,
        spares_loser: true,
    });
    const FROM_THIRD_PARTY: Option<DuelFinish> = Some(DuelFinish {
        duel_id: 7,
        winner_guid: 2,
        spares_loser: false,
    });

    fn ends_duel(finish: Option<DuelFinish>) -> DamageResult {
        DamageResult::EndsDuel(finish.expect("a Duel"))
    }

    #[test]
    fn a_percentage_threshold_caps_nonlethal_hits_without_healing_or_notifying() {
        let hit = lethal_floor_amount(50, 40, 30);
        assert_eq!(hit.amount, 20);
        assert!(!hit.lethal_prevented);
        assert_eq!(lethal_floor_amount(20, 5, 30).amount, 0);
        let lethal = lethal_floor_amount(50, 60, 30);
        assert_eq!(lethal.amount, 20);
        assert!(lethal.lethal_prevented);
    }

    #[test]
    fn lethal_floor_changes_only_protected_lethal_damage() {
        assert_eq!(lethal_floor_amount(10, 4, 1).amount, 4);
        assert_eq!(lethal_floor_amount(10, 10, 0).amount, 10);
        assert_eq!(lethal_floor_amount(10, 10, 1).amount, 9);
        assert_eq!(lethal_floor_amount(1, 20, 1).amount, 0);
    }

    #[test]
    fn damage_below_health_or_zero_leaves_the_unit_alive() {
        assert_eq!(
            damage_result(10, 8, FROM_OPPONENT, || true),
            DamageResult::Survives
        );
        assert_eq!(
            damage_result(10, 8, FROM_THIRD_PARTY, || true),
            DamageResult::Survives
        );
        assert_eq!(damage_result(10, 9, None, || true), DamageResult::Survives);
        assert_eq!(damage_result(10, 0, None, || false), DamageResult::Survives);
        assert_eq!(
            damage_result(10, 0, FROM_OPPONENT, || false),
            DamageResult::Survives
        );
        assert_eq!(
            damage_result(10, 0, FROM_THIRD_PARTY, || false),
            DamageResult::Survives
        );
    }

    #[test]
    fn a_lethal_hit_from_a_duel_opponent_ends_the_duel_before_any_floor() {
        assert_eq!(
            damage_result(10, 10, FROM_OPPONENT, || true),
            ends_duel(FROM_OPPONENT)
        );
        assert_eq!(
            damage_result(10, 50, FROM_OPPONENT, || true),
            ends_duel(FROM_OPPONENT)
        );
    }

    #[test]
    fn a_hit_that_leaves_a_duelist_at_one_health_ends_the_duel_whoever_deals_it() {
        for finish in [FROM_OPPONENT, FROM_THIRD_PARTY] {
            assert_eq!(damage_result(10, 9, finish, || true), ends_duel(finish));
            assert_eq!(damage_result(2, 1, finish, || true), ends_duel(finish));
        }
    }

    #[test]
    fn a_lethal_hit_from_a_third_party_kills_a_duelist() {
        assert_eq!(
            damage_result(10, 10, FROM_THIRD_PARTY, || false),
            DamageResult::Dies
        );
        assert_eq!(
            damage_result(10, 50, FROM_THIRD_PARTY, || false),
            DamageResult::Dies
        );
        assert_eq!(
            damage_result(1, 1, FROM_THIRD_PARTY, || false),
            DamageResult::Dies
        );
    }

    #[test]
    fn the_floor_is_never_asked_for_a_hit_on_a_duelist() {
        for finish in [FROM_OPPONENT, FROM_THIRD_PARTY] {
            damage_result(10, 50, finish, || {
                panic!("the floor does not protect a duelist")
            });
        }
    }

    #[test]
    fn a_lethal_hit_outside_a_duel_is_floored_or_kills() {
        assert_eq!(damage_result(10, 50, None, || true), DamageResult::Floored);
        assert_eq!(damage_result(10, 10, None, || false), DamageResult::Dies);
    }

    #[test]
    fn the_floor_is_not_asked_for_a_hit_that_does_not_kill() {
        for finish in [None, FROM_THIRD_PARTY] {
            let asked = std::cell::Cell::new(false);
            damage_result(10, 9, finish, || {
                asked.set(true);
                true
            });
            assert!(!asked.get());
        }
    }
}
