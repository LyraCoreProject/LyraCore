//! The Spell List pass. Before changing it, read docs/schema.md#creature-spell-lists.

pub(crate) mod named;

use lyracore_shared::creature_spell_list::{
    cast_flag, select_flag, PlayerTarget, SlotTarget, PASS_INTERVAL_MS,
};
use lyracore_shared::packing::power_type;

use crate::creatures::TickScope;
use crate::map_event::Participant;

// vmangos `GetTargetByType`: the search radius of a friend target whose spell has no range.
const DEFAULT_FRIEND_RADIUS_YD: u32 = 30;
// vmangos `GetTargetByType`: the health an injured friend lacks when the slot names no share.
const DEFAULT_MISSING_HEALTH_PCT: u32 = 50;

const INTERRUPTING: u16 = cast_flag::TRIGGERED | cast_flag::INTERRUPT_PREVIOUS;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ListCaster {
    pub guid: u64,
    pub list_id: u32,
    pub named: Option<named::Named>,
    pub victim: u64,
    /// Routing or feared: vmangos answers `SPELL_FAILED_FLEEING` and the pass changes nothing.
    pub fleeing: bool,
    pub slots: Vec<ListSlot>,
    /// A script can set the list before its first pass, leaving the slot timers empty.
    pub timers: Option<ListTimers>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ListSlot {
    pub script_id: u32,
    pub range_index: u32,
    pub spell_id: u32,
    pub probability: u8,
    pub target: SlotTarget,
    pub cast_flags: u16,
    pub initial_ms: (u32, u32),
    pub repeat_ms: (u32, u32),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ListTimers {
    pub next_pass_ms: u64,
    /// When each slot may cast next, in slot order.
    pub ready_ms: Vec<u64>,
    /// Even when already stationary, an attempted main spell writes both AI switches.
    pub main_attempted: bool,
    pub holds_position: bool,
    /// The cast-time spell the list last started; 0 when it started none.
    pub cast_spell_id: u32,
    /// When that cast ends, counted from its pass's due time.
    pub cast_ends_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Stance {
    Friendly,
    Neutral,
    Hostile,
}

/// A unit a slot may cast at, as the caster sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ListUnit {
    pub guid: u64,
    pub entry: u32,
    pub dead: bool,
    pub stance: Stance,
    pub is_character: bool,
    pub is_game_master: bool,
    pub is_totem: bool,
    pub is_pet: bool,
    pub power_type: u8,
    pub distance_yd: f32,
    pub combat_distance_yd: f32,
    pub in_melee_reach: bool,
    pub in_spell_range: bool,
    pub in_combat: bool,
    pub selectable: bool,
    /// `false` for a unit the caster may not harm, whatever its stance.
    pub attackable: bool,
    pub missing_health_pct: u32,
    /// Stunned, confused or fleeing: the part of vmangos `FriendlyCCedInRangeCheck` LyraCore has.
    pub controlled: bool,
    pub fights_victim: bool,
}

pub(crate) enum SlotRefusal {
    Distancing,
    Refused,
}

pub(crate) trait SpellListSink {
    fn arcing_remaining(&self, _guid: u64) -> u32 {
        0
    }
    fn alterac_special(&mut self, _guid: u64, _now: u64, _initial_whirlwind: Option<u64>) -> u64 {
        0
    }
    fn arena_invoke(&mut self, _guid: u64, _target: u64) -> bool {
        false
    }
    /// Fighting creatures due at `now_ms` or just finished distancing.
    fn due_list_casters(&self, scope: &TickScope, now_ms: u64) -> Vec<ListCaster>;
    fn list_caster_is_casting(&self, guid: u64) -> bool;
    /// The units on the caster's threat list, highest threat first.
    fn list_threat(&self, caster: u64, slot: &ListSlot) -> Vec<ListUnit>;
    /// Units within `radius_yd` of the caster, the caster included.
    fn list_units_near(&self, caster: &ListCaster, radius_yd: u32) -> Vec<ListUnit>;
    fn theldren_charge_target(&self, _caster: u64) -> Option<u64> {
        None
    }
    fn list_missing_health(&self, _guid: u64) -> u32 {
        0
    }
    fn list_spawn(&self, _caster: u64, _source: u64) -> Option<u64> {
        None
    }
    fn list_instance_creature(&self, _caster: u64, _key: u32) -> Option<u64> {
        None
    }
    fn list_event_unit(&self, _caster: u64, _event: u32, _role: Participant) -> Option<u64> {
        None
    }
    fn list_line_of_sight(&self, caster: u64, target: u64) -> bool;
    fn list_unit_has_aura(&self, guid: u64, spell_id: u32) -> bool;
    fn list_aura_stacks(&self, _guid: u64, _spell: u32) -> u8 {
        0
    }
    fn flee_with_emote(&mut self, _guid: u64) {}
    fn list_text(&mut self, _guid: u64, _text: u32) {}
    fn handle_twins_bug(&mut self, _guid: u64, _spell: u32) -> bool {
        false
    }
    fn consume_health(&mut self, _hunter: u64, _victim: u64) {}
    fn clear_romankhan_hits(&mut self, _guid: u64) {}
    fn resume_moam(&mut self, _guid: u64, _victim: u64) {}
    fn paralyzed(&mut self, _guid: u64) {}
    fn angerforge_alarm(&mut self, _guid: u64) {}
    fn evade_outside_alzzin_room(&mut self, _guid: u64) -> bool {
        false
    }
    fn alzzin_wave(&mut self, _guid: u64, _victim: u64) {}
    fn alzzin_remove_form(&mut self, _guid: u64, _spell: u32) {}
    fn summon_druid(&mut self, _guid: u64, _target: Option<u64>) {}
    fn taerar_banish(&mut self, _guid: u64, _active: bool) {}
    fn evade_outside_plague_wing(&mut self, _guid: u64) -> bool {
        false
    }
    fn evade_outside_home_area(&mut self, _guid: u64) -> bool {
        false
    }
    fn taerar_leash(&mut self, _guid: u64) {}
    fn list_attack_start(&mut self, _caster: u64, _target: u64) {}
    fn scale_victim_threat(&mut self, _caster: &ListCaster, _percent: i32) {}
    /// ScriptedAI::DoResetThreat, then direct threat of 1000 to 2000 on a random attacker.
    fn assign_random_threat(&mut self, _caster: &ListCaster) {}
    /// The caster's threat on its victim.
    fn victim_threat(&self, _caster: &ListCaster) -> i64 {
        0
    }
    /// vmangos `addThreatDirectly` on a player still in the caster's map.
    fn restore_threat(&mut self, _caster: u64, _target: u64, _amount: i64) {}
    fn swallow_soul(&mut self, _caster: u64, _target: u64) -> bool {
        true
    }
    /// The Gordok Brute puts its club away and emotes as it enrages.
    fn gordok_brute_enrage(&mut self, _guid: u64) {}
    /// A living unit below full health.
    fn list_unit_hurt(&self, _guid: u64) -> bool {
        false
    }
    /// Nerub'enkan's `DoSpawnCreature` scarabs, each sent after `target`.
    fn raise_scarabs(&mut self, _caster: u64, _entry: u32, _count: u32, _target: u64) {}
    fn summon_attacker(
        &mut self,
        _caster: u64,
        _entry: u32,
        _at: crate::creatures::SummonLocation,
        _target: u64,
    ) {
    }
    fn tendris_invoke(&mut self, _caster: &ListCaster) -> bool {
        false
    }
    fn guard_enraged(&mut self, _caster: &ListCaster) {}
    fn stop_ice_locked_guard(&mut self, _guid: u64) {}
    fn check_observer(&mut self, _caster: &ListCaster) {}
    fn observer_class(&self, _guid: u64) -> u32 {
        1
    }
    fn nearby_attacker(&self, _guid: u64, _range: f32) -> bool {
        false
    }
    fn jandice_split(&mut self, _guid: u64, _victim: u64) {}
    fn noxxion_split(&mut self, _guid: u64, _victim: u64) {}
    fn thermaplugg_update(&mut self, _guid: u64, _phase_change: bool, _announce: bool) {}
    fn list_owner(&self, guid: u64) -> Option<u64>;
    fn list_spell_range_yd(&self, spell_id: u32) -> u32;
    fn list_roll(&self) -> u32;
    /// vmangos `Creature::TryToCast`: the slot's cast flags and the checks a forced cast skips.
    fn check_list_slot(
        &self,
        caster: &ListCaster,
        slot: &ListSlot,
        target: u64,
    ) -> Result<(), SlotRefusal>;
    fn list_slot_allows(&self, caster: &ListCaster, slot: &ListSlot, target: u64) -> bool {
        self.check_list_slot(caster, slot, target).is_ok()
    }
    /// Ends the caster's cast or channel, and the global cooldown of the cast it ends.
    fn interrupt_list_caster(&mut self, guid: u64);
    /// Every cast Gate, with `pass_ms` as the clock of the cooldown and lockout Gates.
    fn list_gates_pass(
        &self,
        caster: &ListCaster,
        slot: &ListSlot,
        target: u64,
        pass_ms: u64,
    ) -> bool;
    /// Starts the cast; returns how long the caster stays in its cast or channel, 0 for neither.
    fn start_list_cast(
        &mut self,
        caster: &ListCaster,
        slot: &ListSlot,
        target: u64,
        pass_ms: u64,
    ) -> Option<u32>;
    fn store_list_timers(&mut self, caster: &ListCaster, timers: ListTimers);
}

pub(super) fn spell_lists<W: SpellListSink>(w: &mut W, scope: &TickScope, now_ms: u64) -> usize {
    let casters = w.due_list_casters(scope, now_ms);
    run_casters(w, casters, now_ms)
}

pub(super) fn run_casters<W: SpellListSink>(
    w: &mut W,
    mut casters: Vec<ListCaster>,
    now_ms: u64,
) -> usize {
    casters.sort_unstable_by_key(|c| c.guid);
    let visited = casters.len();
    for caster in casters {
        if let Some(named) = caster.named {
            named.update(w, &caster, now_ms);
            continue;
        }
        let mut timers = caster
            .timers
            .clone()
            .unwrap_or_else(|| armed(w, &caster.slots, now_ms));
        if timers.ready_ms.len() != caster.slots.len() {
            let fresh = armed(w, &caster.slots, now_ms);
            timers.next_pass_ms = fresh.next_pass_ms;
            timers.ready_ms = fresh.ready_ms;
        }
        // DistancingMovementGenerator::MovementInform checks ready spells on
        // arrival without postponing the next regular Spell List pass.
        let pass_ms = if timers.next_pass_ms > now_ms {
            now_ms
        } else {
            let due = pass_time(timers.next_pass_ms, now_ms);
            timers.next_pass_ms = due + PASS_INTERVAL_MS;
            due
        };
        timers.main_attempted = false;
        if !caster.fleeing {
            run_pass(w, &caster, &mut timers, PassClock { pass_ms, now_ms });
        }
        w.store_list_timers(&caster, timers);
    }
    visited
}

// vmangos counts a full interval at the first pass, so a slot is ready one interval early.
fn armed<W: SpellListSink>(w: &W, slots: &[ListSlot], now_ms: u64) -> ListTimers {
    ListTimers {
        next_pass_ms: now_ms,
        ready_ms: slots
            .iter()
            .map(|slot| now_ms + rolled(w, slot.initial_ms).saturating_sub(PASS_INTERVAL_MS))
            .collect(),
        main_attempted: false,
        holds_position: false,
        cast_spell_id: 0,
        cast_ends_ms: 0,
    }
}

/// When a due pass counts as run: at its due time, or now once it is a whole interval late.
fn pass_time(due_ms: u64, now_ms: u64) -> u64 {
    if now_ms.saturating_sub(due_ms) < PASS_INTERVAL_MS {
        due_ms
    } else {
        now_ms
    }
}

fn rolled<W: SpellListSink>(w: &W, (min_ms, max_ms): (u32, u32)) -> u64 {
    if max_ms <= min_ms {
        return u64::from(min_ms);
    }
    u64::from(min_ms) + u64::from(w.list_roll()) % (u64::from(max_ms - min_ms) + 1)
}

// vmangos `Spell::prepare` rolls only a non-zero chance, after every cast check.
fn chance_passes<W: SpellListSink>(w: &W, probability: u8) -> bool {
    probability == 0 || probability >= 100 || w.list_roll() % 100 < u32::from(probability)
}

#[derive(Clone, Copy)]
struct PassClock {
    /// The pass's due time, which the timers and the cooldown Gates count from.
    pass_ms: u64,
    now_ms: u64,
}

enum Attempt {
    Started { busy_ms: u32 },
    ChanceFailed,
    NoTarget,
    Distancing,
    Refused,
}

// A list cast that ended between the pass's due time and this firing was in progress for vmangos.
fn was_casting<W: SpellListSink>(w: &W, guid: u64, timers: &ListTimers, clock: PassClock) -> bool {
    w.list_caster_is_casting(guid)
        || (clock.pass_ms < timers.cast_ends_ms && timers.cast_ends_ms <= clock.now_ms)
}

fn run_pass<W: SpellListSink>(
    w: &mut W,
    caster: &ListCaster,
    timers: &mut ListTimers,
    clock: PassClock,
) {
    let pass_ms = clock.pass_ms;
    let mut cast_this_pass = false;
    for (index, slot) in caster.slots.iter().enumerate() {
        if timers
            .ready_ms
            .get(index)
            .is_none_or(|ready| *ready > pass_ms)
        {
            continue;
        }
        if slot.cast_flags & INTERRUPTING == 0
            && (cast_this_pass || was_casting(w, caster.guid, timers, clock))
        {
            continue;
        }
        let main_ranged = slot.cast_flags & cast_flag::MAIN_RANGED_SPELL != 0;
        match attempt(w, caster, slot, timers, pass_ms) {
            // CreatureAI.cpp:169–175 leaves both switches and the slot cooldown
            // alone on SPELL_FAILED_FLEEING, including a distancing run.
            Attempt::Distancing => continue,
            Attempt::Started { busy_ms } => {
                cast_this_pass = slot.cast_flags & cast_flag::TRIGGERED == 0;
                timers.ready_ms[index] = pass_ms + rolled(w, slot.repeat_ms);
                timers.holds_position |= main_ranged;
                if busy_ms > 0 {
                    timers.cast_spell_id = slot.spell_id;
                    timers.cast_ends_ms = pass_ms + u64::from(busy_ms);
                }
            }
            Attempt::ChanceFailed => {
                timers.ready_ms[index] = pass_ms + rolled(w, slot.repeat_ms);
                timers.holds_position &= !main_ranged;
            }
            Attempt::NoTarget | Attempt::Refused => timers.holds_position &= !main_ranged,
        }
        timers.main_attempted |= main_ranged;
    }
}

// vmangos order: `TryToCast`'s checks, the interrupt, `Spell::CheckCast`, then the chance roll.
fn attempt<W: SpellListSink>(
    w: &mut W,
    caster: &ListCaster,
    slot: &ListSlot,
    timers: &mut ListTimers,
    pass_ms: u64,
) -> Attempt {
    let Some(target) = slot_target(w, caster, slot) else {
        return Attempt::NoTarget;
    };
    if let Err(reason) = w.check_list_slot(caster, slot, target) {
        return match reason {
            SlotRefusal::Distancing => Attempt::Distancing,
            SlotRefusal::Refused => Attempt::Refused,
        };
    }
    if slot.cast_flags & cast_flag::INTERRUPT_PREVIOUS != 0 && w.list_caster_is_casting(caster.guid)
    {
        w.interrupt_list_caster(caster.guid);
        (timers.cast_spell_id, timers.cast_ends_ms) = (0, 0);
    }
    if !w.list_gates_pass(caster, slot, target, pass_ms) {
        return Attempt::Refused;
    }
    if !chance_passes(w, slot.probability) {
        return Attempt::ChanceFailed;
    }
    match w.start_list_cast(caster, slot, target, pass_ms) {
        Some(busy_ms) => Attempt::Started { busy_ms },
        None => Attempt::Refused,
    }
}

fn slot_target<W: SpellListSink>(w: &W, caster: &ListCaster, slot: &ListSlot) -> Option<u64> {
    let threat = |select_flags: u32, skipped: usize| -> Vec<ListUnit> {
        w.list_threat(caster.guid, slot)
            .into_iter()
            .skip(skipped)
            .filter(|unit| meets_selection(w, caster, unit, select_flags))
            .collect()
    };
    match slot.target {
        SlotTarget::Caster => Some(caster.guid),
        SlotTarget::Victim => {
            match (caster.named.map(|ai| ai.entry), slot.spell_id) {
                (Some(16059), 22911) => return w.theldren_charge_target(caster.guid),
                (Some(15620), 25821) => {
                    return w
                        .list_threat(caster.guid, slot)
                        .into_iter()
                        .find(|u| u.is_character && (5.0..30.0).contains(&u.distance_yd))
                        .map(|u| u.guid)
                }
                (Some(entry @ (15613 | 15615 | 16055)), _) => {
                    let radius = if entry == 16055 { 40 } else { 60 };
                    return named::arena::heal_target(w.list_units_near(caster, radius), |guid| {
                        w.list_missing_health(guid)
                    });
                }
                // Hand probes a random player after top threat, then hits the victim.
                (Some(9019), 17492) => {
                    pick(w, &threat(select_flag::PLAYER, 1))?;
                }
                _ => {}
            }
            (caster.victim != 0).then_some(caster.victim)
        }
        SlotTarget::SecondThreat { select_flags } => threat(select_flags, 1).first().map(guid_of),
        SlotTarget::LastThreat { select_flags } => threat(select_flags, 0).last().map(guid_of),
        SlotTarget::RandomThreat { select_flags }
            if caster
                .named
                .is_some_and(|ai| ai.mindslayer() || (ai.plugger() && slot.spell_id == 13338)) =>
        {
            let mut players = threat(select_flags, 0);
            players.retain(|player| player.in_spell_range);
            if slot.spell_id == 26048 {
                players.first().map(guid_of)
            } else {
                pick(w, &players)
            }
        }
        SlotTarget::RandomThreat { select_flags } => pick(w, &threat(select_flags, 0)),
        SlotTarget::RandomThreatNotTop { select_flags } => pick(w, &threat(select_flags, 1)),
        SlotTarget::NearestThreat { select_flags } => nearest(threat(select_flags, 0).into_iter()),
        // `Iterator::max_by` keeps the last of equal maxima; vmangos keeps the first.
        SlotTarget::FarthestThreat { select_flags } => threat(select_flags, 0)
            .into_iter()
            .rev()
            // Named farthest-target casts pass the spell to SelectAttackingTarget.
            .filter(|unit| unit.in_spell_range)
            .max_by(|a, b| a.combat_distance_yd.total_cmp(&b.combat_distance_yd))
            .map(|unit| unit.guid),
        SlotTarget::OwnerOrCaster => Some(w.list_owner(caster.guid).unwrap_or(caster.guid)),
        SlotTarget::Owner => w.list_owner(caster.guid),
        SlotTarget::CreatureByEntry {
            entry,
            radius_yd,
            random,
        } => {
            let candidates = w
                .list_units_near(caster, radius_yd)
                .into_iter()
                .filter(in_creature_search)
                .filter(|unit| !unit.dead && unit.entry == entry);
            if random {
                pick_near(w, candidates.filter(|unit| unit.guid != caster.guid))
            } else {
                nearest(candidates)
            }
        }
        SlotTarget::CreatureByGuid { spawn_id, entry } => w.list_spawn(
            caster.guid,
            lyracore_shared::guid::creature(entry, spawn_id),
        ),
        SlotTarget::InstanceCreature(key) => w.list_instance_creature(caster.guid, key),
        SlotTarget::MapEventSource(event) => {
            w.list_event_unit(caster.guid, event, Participant::Source)
        }
        SlotTarget::MapEventTarget(event) => {
            w.list_event_unit(caster.guid, event, Participant::Target)
        }
        SlotTarget::MapEventExtra { event, entry } => {
            w.list_event_unit(caster.guid, event, Participant::ExtraCreature(entry))
        }
        SlotTarget::NearestPlayer { radius_yd, kind } => {
            let radius = if radius_yd == 0 {
                w.list_spell_range_yd(slot.spell_id)
            } else {
                radius_yd
            };
            nearest(
                w.list_units_near(caster, radius)
                    .into_iter()
                    .filter(|unit| {
                        unit.is_character
                            && match kind {
                                PlayerTarget::Any => !unit.dead && !unit.is_game_master,
                                PlayerTarget::Hostile => {
                                    unit.stance == Stance::Hostile && unit.attackable
                                }
                                PlayerTarget::Friendly => unit.stance == Stance::Friendly,
                            }
                    }),
            )
        }
        SlotTarget::RandomFriend {
            radius_yd,
            except_caster,
        } => {
            let friends = friends(w, caster, slot, radius_yd, except_caster)
                .filter(|unit| unit.stance == Stance::Friendly && unit.in_combat)
                .filter(|unit| w.list_line_of_sight(caster.guid, unit.guid));
            pick_near(w, friends)
        }
        SlotTarget::InjuredFriend {
            radius_yd,
            missing_health_pct,
            except_caster,
        } => {
            let threshold = if missing_health_pct == 0 {
                DEFAULT_MISSING_HEALTH_PCT
            } else {
                missing_health_pct
            };
            friends(w, caster, slot, radius_yd, except_caster)
                .filter(|unit| unit.stance == Stance::Friendly && unit.fights_victim)
                .filter(|unit| unit.missing_health_pct > threshold)
                .max_by_key(|unit| (unit.missing_health_pct, std::cmp::Reverse(unit.guid)))
                .map(|unit| unit.guid)
        }
        SlotTarget::FriendMissingAura {
            radius_yd,
            spell_id,
            except_caster,
        } => friends(w, caster, slot, radius_yd, except_caster)
            .filter(in_creature_search)
            .filter(|unit| unit.in_combat && !w.list_unit_has_aura(unit.guid, spell_id))
            .map(|unit| unit.guid)
            .min(),
        SlotTarget::ControlledFriend { radius_yd } => friends(w, caster, slot, radius_yd, false)
            .filter(in_creature_search)
            .filter(|unit| unit.in_combat && unit.controlled)
            .map(|unit| unit.guid)
            .min(),
        SlotTarget::NotAUnit | SlotTarget::Unsupported => None,
    }
}

fn nearest(units: impl Iterator<Item = ListUnit>) -> Option<u64> {
    units
        .min_by(|a, b| {
            a.distance_yd
                .total_cmp(&b.distance_yd)
                .then(a.guid.cmp(&b.guid))
        })
        .map(|unit| unit.guid)
}

fn guid_of(unit: &ListUnit) -> u64 {
    unit.guid
}

// vmangos `Map::AddToGrid` keeps Characters and all Pets (including guardians) in world storage.
fn in_creature_search(unit: &ListUnit) -> bool {
    !unit.is_character && !unit.is_pet
}

fn pick<W: SpellListSink>(w: &W, units: &[ListUnit]) -> Option<u64> {
    (!units.is_empty()).then(|| units[w.list_roll() as usize % units.len()].guid)
}

/// Draws from units that an area search found, in GUID order.
fn pick_near<W: SpellListSink>(w: &W, units: impl Iterator<Item = ListUnit>) -> Option<u64> {
    let mut units: Vec<_> = units.collect();
    units.sort_unstable_by_key(guid_of);
    pick(w, &units)
}

/// The selectable units near the caster that are not hostile to it.
fn friends<'a, W: SpellListSink>(
    w: &'a W,
    caster: &'a ListCaster,
    slot: &ListSlot,
    radius_yd: u32,
    except_caster: bool,
) -> impl Iterator<Item = ListUnit> + 'a {
    let radius_yd = match (radius_yd, w.list_spell_range_yd(slot.spell_id)) {
        (0, 0) => DEFAULT_FRIEND_RADIUS_YD,
        (0, range_yd) => range_yd,
        (radius_yd, _) => radius_yd,
    };
    w.list_units_near(caster, radius_yd)
        .into_iter()
        .filter(move |unit| {
            !unit.dead
                && unit.selectable
                && unit.stance != Stance::Hostile
                && !(except_caster && unit.guid == caster.guid)
        })
}

/// Creature::MeetsSelectAttackingRequirement is shared by spell lists and EventAI.
pub(crate) struct AttackCandidate {
    pub is_character: bool,
    pub is_game_master: bool,
    pub is_totem: bool,
    pub is_pet: bool,
    pub power_type: u8,
    pub in_melee_reach: bool,
}

impl AttackCandidate {
    pub(crate) fn matches(&self, flags: u32) -> bool {
        ![
            (select_flag::PLAYER, !self.is_character),
            (select_flag::NO_TOTEM, self.is_totem),
            (select_flag::POWER_MANA, self.power_type != power_type::MANA),
            (
                select_flag::POWER_NOT_MANA,
                self.power_type == power_type::MANA,
            ),
            (select_flag::POWER_RAGE, self.power_type != power_type::RAGE),
            (
                select_flag::POWER_ENERGY,
                self.power_type != power_type::ENERGY,
            ),
            (select_flag::IN_MELEE_RANGE, !self.in_melee_reach),
            (select_flag::NOT_IN_MELEE_RANGE, self.in_melee_reach),
            (
                select_flag::PLAYER_NOT_GM,
                !self.is_character || self.is_game_master,
            ),
            (select_flag::PET, !self.is_pet),
            (select_flag::NOT_PLAYER, self.is_character),
        ]
        .iter()
        .any(|&(flag, fails)| flags & flag != 0 && fails)
    }
}

fn meets_selection<W: SpellListSink>(
    w: &W,
    caster: &ListCaster,
    unit: &ListUnit,
    flags: u32,
) -> bool {
    AttackCandidate {
        is_character: unit.is_character,
        is_game_master: unit.is_game_master,
        is_totem: unit.is_totem,
        is_pet: unit.is_pet,
        power_type: unit.power_type,
        in_melee_reach: unit.in_melee_reach,
    }.matches(flags)
        && unit.attackable
        // Most named scripts only check range after choosing their target.
        && (caster.named.is_some() || unit.in_spell_range)
        && (flags & select_flag::IN_LOS == 0 || w.list_line_of_sight(caster.guid, unit.guid))
}

#[cfg(test)]
mod tests {
    mod named_casts;

    use std::cell::{Cell, RefCell};
    use std::collections::{HashMap, HashSet, VecDeque};

    use super::*;
    use crate::creatures::TickSlice;

    const CREATURE: u64 = 10;
    const VICTIM: u64 = 20;
    const HEALER: u64 = 21;
    const FRIEND: u64 = 11;
    const T0: u64 = 100_000;

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Step {
        Invoke(u64),
        Gates(u32),
        Interrupt,
        Start(u32),
    }

    #[derive(Default)]
    struct Fight {
        missing_health: HashMap<u64, u32>,
        casters: Vec<ListCaster>,
        finished_distancing: bool,
        timers: RefCell<HashMap<u64, ListTimers>>,
        casting: RefCell<HashSet<u64>>,
        cast_ms: HashMap<u32, u32>,
        refused: RefCell<HashSet<u32>>,
        /// The global cooldown every cast starts, counted from its pass's due time.
        gcd_ms: u64,
        gcd_ready_ms: Cell<u64>,
        steps: RefCell<Vec<Step>>,
        threat: Vec<ListUnit>,
        near: Vec<ListUnit>,
        blind: HashSet<u64>,
        auras: HashSet<(u64, u32)>,
        owner: Option<u64>,
        ranges: HashMap<u32, u32>,
        searched_radius: Cell<u32>,
        rolls: RefCell<VecDeque<u32>>,
        casts: Vec<(u64, u32, u64)>,
        texts: Vec<(u64, u32)>,
        splits: Vec<(u64, u64)>,
        alarms: Vec<u64>,
        larvae: Vec<u64>,
        druids: Vec<Option<u64>>,
        banishments: Vec<bool>,
        leash_extensions: usize,
        outside_home: bool,
        source_spawn: Option<u64>,
        threat_changes: Vec<(u64, u64, i32)>,
        random_threats: Vec<u64>,
        consume_ticks: Vec<(u64, u64)>,
        reinforcements: Vec<(u64, u32, crate::creatures::SummonLocation, u64)>,
        can_invoke: bool,
        bug_attempts: Vec<u32>,
        guard_calls: Vec<(u64, u64)>,
        observer_checks: Vec<u64>,
        sunder_stacks: u8,
        sunder_spell: u32,
        flees: Vec<u64>,
        victim_threat: i64,
        hurt: HashSet<u64>,
        brute_enrages: Vec<u64>,
        restored_threat: Vec<(u64, u64, i64)>,
        scarabs: Vec<(u64, u32, u32, u64)>,
    }

    impl Fight {
        fn of(slots: Vec<ListSlot>) -> Self {
            Self {
                sunder_spell: 15572,
                casters: vec![ListCaster {
                    guid: CREATURE,
                    list_id: 1,
                    named: None,
                    victim: VICTIM,
                    fleeing: false,
                    slots,
                    timers: None,
                }],
                ..Self::default()
            }
        }

        fn rolling(self, rolls: impl IntoIterator<Item = u32>) -> Self {
            self.rolls.borrow_mut().extend(rolls);
            self
        }

        fn pass(&mut self, now_ms: u64) {
            spell_lists(self, &scope(), now_ms);
        }

        fn passes(&mut self, times_ms: impl IntoIterator<Item = u64>) {
            for now_ms in times_ms {
                self.pass(now_ms);
            }
        }

        fn timers(&self) -> ListTimers {
            self.timers.borrow()[&CREATURE].clone()
        }

        fn cast_spells(&self) -> Vec<u32> {
            self.casts.iter().map(|&(_, spell, _)| spell).collect()
        }
    }

    fn scope() -> TickScope {
        TickScope::CatchAll {
            dedicated: HashSet::new(),
            slice: TickSlice::WHOLE,
        }
    }

    impl SpellListSink for Fight {
        fn evade_outside_home_area(&mut self, _guid: u64) -> bool {
            self.outside_home
        }
        fn due_list_casters(&self, _scope: &TickScope, now_ms: u64) -> Vec<ListCaster> {
            let timers = self.timers.borrow();
            self.casters
                .iter()
                .map(|caster| ListCaster {
                    timers: timers.get(&caster.guid).cloned(),
                    ..caster.clone()
                })
                .filter(|caster| {
                    self.finished_distancing
                        || caster
                            .timers
                            .as_ref()
                            .is_none_or(|timers| timers.next_pass_ms <= now_ms)
                })
                .collect()
        }
        fn list_caster_is_casting(&self, guid: u64) -> bool {
            self.casting.borrow().contains(&guid)
        }
        fn list_missing_health(&self, guid: u64) -> u32 {
            self.missing_health.get(&guid).copied().unwrap_or_default()
        }
        fn list_threat(&self, _caster: u64, _slot: &ListSlot) -> Vec<ListUnit> {
            self.threat.clone()
        }
        fn list_units_near(&self, _caster: &ListCaster, radius_yd: u32) -> Vec<ListUnit> {
            self.searched_radius.set(radius_yd);
            self.near
                .iter()
                .filter(|unit| unit.distance_yd <= radius_yd as f32)
                .copied()
                .collect()
        }
        fn list_spawn(&self, caster: u64, source: u64) -> Option<u64> {
            if self.source_spawn == Some(source) {
                return Some(caster);
            }
            (caster == CREATURE && source == lyracore_shared::guid::creature(101, 77))
                .then_some(FRIEND)
        }
        fn list_instance_creature(&self, caster: u64, key: u32) -> Option<u64> {
            (caster == CREATURE && matches!(key, 6 | 11)).then_some(FRIEND)
        }
        fn list_event_unit(&self, caster: u64, event: u32, role: Participant) -> Option<u64> {
            if caster != CREATURE || event != 42 {
                return None;
            }
            match role {
                Participant::Source => Some(CREATURE),
                Participant::Target => Some(VICTIM),
                Participant::ExtraCreature(101) => Some(FRIEND),
                Participant::ExtraCreature(_) => None,
            }
        }
        fn list_line_of_sight(&self, _caster: u64, target: u64) -> bool {
            !self.blind.contains(&target)
        }
        fn list_unit_has_aura(&self, guid: u64, spell_id: u32) -> bool {
            self.auras.contains(&(guid, spell_id))
        }
        fn list_owner(&self, _guid: u64) -> Option<u64> {
            self.owner
        }
        fn list_spell_range_yd(&self, spell_id: u32) -> u32 {
            self.ranges.get(&spell_id).copied().unwrap_or(0)
        }
        fn list_text(&mut self, guid: u64, text: u32) {
            self.texts.push((guid, text));
        }
        fn angerforge_alarm(&mut self, guid: u64) {
            self.alarms.push(guid);
        }
        fn summon_druid(&mut self, guid: u64, target: Option<u64>) {
            assert_eq!(guid, CREATURE);
            self.druids.push(target);
        }
        fn taerar_banish(&mut self, guid: u64, active: bool) {
            assert_eq!(guid, CREATURE);
            self.banishments.push(active);
        }
        fn taerar_leash(&mut self, guid: u64) {
            assert_eq!(guid, CREATURE);
            self.leash_extensions += 1;
        }
        fn handle_twins_bug(&mut self, _guid: u64, spell: u32) -> bool {
            self.bug_attempts.push(spell);
            !self.near.is_empty()
        }
        fn resume_moam(&mut self, guid: u64, victim: u64) {
            self.auras.remove(&(guid, 25685));
            self.list_attack_start(guid, victim);
        }
        fn paralyzed(&mut self, guid: u64) {
            self.larvae.push(guid);
        }
        fn list_attack_start(&mut self, caster: u64, target: u64) {
            self.casters
                .iter_mut()
                .find(|c| c.guid == caster)
                .unwrap()
                .victim = target;
        }
        fn consume_health(&mut self, hunter: u64, victim: u64) {
            self.consume_ticks.push((hunter, victim));
        }
        fn scale_victim_threat(&mut self, caster: &ListCaster, percent: i32) {
            self.threat_changes
                .push((caster.guid, caster.victim, percent));
        }
        fn assign_random_threat(&mut self, caster: &ListCaster) {
            self.random_threats.push(caster.guid);
        }
        fn victim_threat(&self, _caster: &ListCaster) -> i64 {
            self.victim_threat
        }
        fn list_unit_hurt(&self, guid: u64) -> bool {
            self.hurt.contains(&guid)
        }
        fn gordok_brute_enrage(&mut self, guid: u64) {
            self.brute_enrages.push(guid);
        }
        fn restore_threat(&mut self, caster: u64, target: u64, amount: i64) {
            self.restored_threat.push((caster, target, amount));
        }
        fn raise_scarabs(&mut self, caster: u64, entry: u32, count: u32, target: u64) {
            self.scarabs.push((caster, entry, count, target));
        }
        fn alzzin_wave(&mut self, guid: u64, victim: u64) {
            self.splits.push((guid, victim));
        }
        fn jandice_split(&mut self, guid: u64, victim: u64) {
            self.splits.push((guid, victim));
        }
        fn noxxion_split(&mut self, guid: u64, victim: u64) {
            self.splits.push((guid, victim));
        }
        fn summon_attacker(
            &mut self,
            caster: u64,
            entry: u32,
            at: crate::creatures::SummonLocation,
            target: u64,
        ) {
            self.reinforcements.push((caster, entry, at, target));
        }
        fn tendris_invoke(&mut self, caster: &ListCaster) -> bool {
            if !self.can_invoke {
                return false;
            }
            self.steps.borrow_mut().push(Step::Invoke(caster.victim));
            true
        }
        fn guard_enraged(&mut self, caster: &ListCaster) {
            self.guard_calls.push((caster.guid, caster.victim));
        }
        fn stop_ice_locked_guard(&mut self, guid: u64) {
            self.timers.borrow_mut().remove(&guid);
        }
        fn check_observer(&mut self, caster: &ListCaster) {
            self.observer_checks.push(caster.victim);
        }
        fn flee_with_emote(&mut self, guid: u64) {
            self.flees.push(guid);
        }
        fn list_aura_stacks(&self, guid: u64, spell: u32) -> u8 {
            assert_eq!(guid, VICTIM);
            assert_eq!(spell, self.sunder_spell);
            self.sunder_stacks
        }
        fn list_roll(&self) -> u32 {
            self.rolls.borrow_mut().pop_front().unwrap_or(0)
        }
        fn check_list_slot(
            &self,
            _caster: &ListCaster,
            slot: &ListSlot,
            target: u64,
        ) -> Result<(), SlotRefusal> {
            (slot.cast_flags & cast_flag::AURA_NOT_PRESENT == 0
                || !self.list_unit_has_aura(target, slot.spell_id))
            .then_some(())
            .ok_or(SlotRefusal::Refused)
        }
        fn interrupt_list_caster(&mut self, guid: u64) {
            self.steps.borrow_mut().push(Step::Interrupt);
            self.casting.borrow_mut().remove(&guid);
            self.gcd_ready_ms.set(0);
        }
        fn list_gates_pass(
            &self,
            _caster: &ListCaster,
            slot: &ListSlot,
            _target: u64,
            pass_ms: u64,
        ) -> bool {
            self.steps.borrow_mut().push(Step::Gates(slot.spell_id));
            !self.refused.borrow().contains(&slot.spell_id) && pass_ms >= self.gcd_ready_ms.get()
        }
        fn start_list_cast(
            &mut self,
            caster: &ListCaster,
            slot: &ListSlot,
            target: u64,
            pass_ms: u64,
        ) -> Option<u32> {
            self.steps.borrow_mut().push(Step::Start(slot.spell_id));
            self.casts.push((caster.guid, slot.spell_id, target));
            self.gcd_ready_ms.set(pass_ms + self.gcd_ms);
            let cast_ms = self.cast_ms.get(&slot.spell_id).copied().unwrap_or(0);
            if cast_ms > 0 {
                self.casting.borrow_mut().insert(caster.guid);
            }
            Some(cast_ms)
        }
        fn store_list_timers(&mut self, caster: &ListCaster, timers: ListTimers) {
            self.timers.borrow_mut().insert(caster.guid, timers);
        }
    }

    fn slot(spell_id: u32) -> ListSlot {
        ListSlot {
            spell_id,
            script_id: 0,
            range_index: 0,
            probability: 100,
            target: SlotTarget::Victim,
            cast_flags: 0,
            initial_ms: (0, 0),
            repeat_ms: (10_000, 10_000),
        }
    }

    fn unit(guid: u64) -> ListUnit {
        ListUnit {
            guid,
            entry: 0,
            dead: false,
            stance: Stance::Hostile,
            is_character: true,
            is_game_master: false,
            is_totem: false,
            is_pet: false,
            power_type: power_type::MANA,
            distance_yd: 5.0,
            combat_distance_yd: 2.0,
            in_melee_reach: false,
            in_spell_range: true,
            in_combat: true,
            selectable: true,
            attackable: true,
            missing_health_pct: 0,
            controlled: false,
            fights_victim: true,
        }
    }

    fn friend(guid: u64) -> ListUnit {
        ListUnit {
            stance: Stance::Friendly,
            is_character: false,
            ..unit(guid)
        }
    }

    #[test]
    fn a_slot_without_a_first_delay_casts_on_the_first_pass_and_then_keeps_its_repeat_delay() {
        let mut fight = Fight::of(vec![slot(133)]);

        fight.passes([T0, T0 + 1_200, T0 + 9_600, T0 + 10_800]);

        assert_eq!(
            fight.casts,
            [(CREATURE, 133, VICTIM), (CREATURE, 133, VICTIM)],
            "the repeat delay of 10 s ends at the pass 10.8 s after the first cast"
        );
        assert_eq!(fight.timers().ready_ms, [T0 + 10_800 + 10_000]);
    }

    #[test]
    fn a_first_cast_comes_at_the_first_pass_within_one_interval_of_its_rolled_delay() {
        // vmangos: 5,000 ms loses 1,200 ms a pass and casts at 1,200 ms or less, at 4,800 ms.
        let mut fight = Fight::of(vec![ListSlot {
            initial_ms: (4_000, 6_000),
            ..slot(133)
        }])
        .rolling([1_000]);

        fight.passes((0..4).map(|pass| T0 + pass * 1_200));
        assert!(fight.casts.is_empty(), "3,600 ms is before 5,000 - 1,200");

        fight.pass(T0 + 4_800);
        assert_eq!(fight.cast_spells(), [133]);
    }

    #[test]
    fn setting_the_same_list_restarts_slot_delays_and_keeps_the_current_cast() {
        let mut fight = Fight::of(vec![slot(133)]);
        fight.cast_ms.insert(133, 2000);
        fight.pass(T0);
        let mut reset = fight.timers();
        reset.ready_ms.clear();
        reset.next_pass_ms = 0;
        fight.timers.borrow_mut().insert(CREATURE, reset);
        fight.casters[0].slots[0].initial_ms = (3000, 3000);
        fight.pass(T0 + 500);
        assert_eq!(fight.timers().ready_ms, [T0 + 2300]);
        assert_eq!(fight.timers().cast_spell_id, 133);
        assert_eq!(fight.timers().cast_ends_ms, T0 + 2000);
        assert_eq!(fight.cast_spells(), [133]);
    }

    #[test]
    fn a_late_pass_counts_as_run_when_it_was_due_until_it_is_an_interval_behind() {
        assert_eq!(pass_time(T0, T0), T0);
        assert_eq!(pass_time(T0, T0 + 300), T0);
        assert_eq!(pass_time(T0, T0 + 1_199), T0);
        assert_eq!(pass_time(T0, T0 + 1_200), T0 + 1_200);
        assert_eq!(pass_time(T0, T0 + 5_000), T0 + 5_000);
    }

    #[test]
    fn list_wakes_between_movement_ticks_consume_each_deadline_once() {
        let mut fight = Fight::of(vec![ListSlot {
            repeat_ms: (0, 0),
            ..slot(133)
        }]);
        fight.passes([T0, T0 + 500, T0 + 1000, T0 + 1200]);
        assert_eq!(fight.cast_spells(), [133, 133]);
        fight.passes([T0 + 1200, T0 + 1500, T0 + 2000]);
        assert_eq!(fight.cast_spells(), [133, 133]);
        fight.pass(T0 + 2400);
        assert_eq!(fight.cast_spells(), [133, 133, 133]);
        assert_eq!(fight.timers().next_pass_ms, T0 + 3600);
    }

    #[test]
    fn a_creature_ticked_every_half_second_casts_on_the_rhythm_of_its_due_passes() {
        // Passes due at 3,600 and 4,800 ms run at 4,000 and 5,000 ms; the slot is ready at 3,800.
        let mut fight = Fight::of(vec![ListSlot {
            initial_ms: (5_000, 5_000),
            ..slot(133)
        }]);

        fight.passes((0..=8).map(|tick| T0 + tick * 500));
        assert!(fight.casts.is_empty());

        fight.pass(T0 + 4_500);
        assert!(fight.casts.is_empty(), "no pass is due at 4,500 ms");
        fight.pass(T0 + 5_000);
        assert_eq!(fight.cast_spells(), [133]);
        assert_eq!(fight.timers().next_pass_ms, T0 + 6_000);
    }

    #[test]
    fn finishing_distancing_checks_ready_slots_without_resetting_the_pass_clock() {
        let mut fight = Fight::of(vec![slot(1), slot(2)]);
        fight.pass(T0);
        fight.finished_distancing = true;
        fight.pass(T0 + 500);
        assert_eq!(fight.cast_spells(), [1, 2]);
        assert_eq!(fight.timers().next_pass_ms, T0 + PASS_INTERVAL_MS);
    }

    #[test]
    fn a_creature_whose_pass_is_not_due_is_left_alone() {
        let mut fight = Fight::of(vec![ListSlot {
            repeat_ms: (0, 0),
            ..slot(133)
        }]);

        fight.passes([T0, T0 + 500, T0 + 1_000, T0 + 1_500]);

        assert_eq!(fight.cast_spells(), [133, 133], "passes at 0 and 1,500 ms");
        assert_eq!(fight.timers().next_pass_ms, T0 + 2_400);
    }

    #[test]
    fn one_pass_starts_one_cast_and_the_next_ready_slot_waits_for_the_next_pass() {
        let mut fight = Fight::of(vec![slot(1), slot(2)]);

        fight.pass(T0);
        assert_eq!(fight.cast_spells(), [1]);

        fight.pass(T0 + 1_200);
        assert_eq!(fight.cast_spells(), [1, 2]);
    }

    #[test]
    fn a_triggered_slot_casts_beside_another_cast_and_does_not_end_the_pass() {
        let triggered = ListSlot {
            cast_flags: cast_flag::TRIGGERED,
            ..slot(1)
        };
        let mut fight = Fight::of(vec![triggered, slot(2), triggered]);

        fight.pass(T0);

        assert_eq!(fight.cast_spells(), [1, 2, 1]);
    }

    #[test]
    fn a_slot_stays_ready_while_the_creature_casts_unless_it_interrupts() {
        let interrupting = ListSlot {
            cast_flags: cast_flag::INTERRUPT_PREVIOUS,
            ..slot(3)
        };
        let mut fight = Fight::of(vec![slot(1), slot(2), interrupting]);
        fight.cast_ms.insert(1, 3_000);

        fight.pass(T0);
        assert_eq!(fight.cast_spells(), [1, 3]);

        fight.pass(T0 + 1_200);
        assert_eq!(fight.cast_spells(), [1, 3, 2], "slot 2 kept its place");
    }

    #[test]
    fn a_second_slot_waits_out_a_global_cooldown_of_1_5_s_until_the_pass_due_at_2_4_s() {
        let mut fight = Fight::of(vec![slot(1), slot(2)]);
        fight.gcd_ms = 1_500;

        fight.passes((0..=3).map(|tick| T0 + tick * 500));
        assert_eq!(
            fight.cast_spells(),
            [1],
            "the pass due at 1,200 ms runs at 1,500 ms and reads the cooldown at 1,200 ms"
        );

        fight.passes([T0 + 2_000, T0 + 2_500]);
        assert_eq!(fight.cast_spells(), [1, 2]);
        assert_eq!(fight.timers().ready_ms[1], T0 + 2_400 + 10_000);
    }

    #[test]
    fn a_cast_that_ended_after_the_passs_due_time_holds_the_next_slot_back_one_pass() {
        let mut fight = Fight::of(vec![slot(1), slot(2)]);
        fight.cast_ms.insert(1, 1_500);

        fight.pass(T0);
        fight.casting.borrow_mut().clear();
        fight.pass(T0 + 1_500);
        assert_eq!(
            fight.cast_spells(),
            [1],
            "the cast was in progress at 1,200 ms"
        );

        fight.pass(T0 + 2_500);
        assert_eq!(fight.cast_spells(), [1, 2]);
    }

    #[test]
    fn a_cast_cut_short_before_the_passs_due_time_leaves_the_next_slot_free() {
        let mut fight = Fight::of(vec![slot(1), slot(2)]);
        fight.cast_ms.insert(1, 3_000);

        fight.pass(T0);
        fight.casting.borrow_mut().clear();
        fight.pass(T0 + 1_200);

        assert_eq!(fight.cast_spells(), [1, 2]);
    }

    fn bolt_then_interrupt(probability: u8) -> Fight {
        let interrupting = ListSlot {
            cast_flags: cast_flag::INTERRUPT_PREVIOUS,
            initial_ms: (2_400, 2_400),
            probability,
            ..slot(2)
        };
        let mut fight = Fight::of(vec![slot(1), interrupting]);
        fight.cast_ms.insert(1, 3_000);
        fight.gcd_ms = 1_500;
        fight
    }

    #[test]
    fn an_interrupting_slot_ends_the_cast_in_progress_before_its_gates_and_its_cooldown() {
        let mut fight = bolt_then_interrupt(100);

        fight.passes([T0, T0 + 1_200]);

        assert_eq!(
            *fight.steps.borrow(),
            [
                Step::Gates(1),
                Step::Start(1),
                Step::Interrupt,
                Step::Gates(2),
                Step::Start(2)
            ],
            "the interrupt ended the global cooldown that ran until 1,500 ms"
        );
    }

    #[test]
    fn an_interrupting_slot_that_fails_its_chance_roll_has_ended_the_cast_in_progress() {
        let mut fight = bolt_then_interrupt(40).rolling([40]);

        fight.passes([T0, T0 + 1_200]);

        assert_eq!(fight.cast_spells(), [1]);
        assert!(!fight.list_caster_is_casting(CREATURE));
        assert_eq!(fight.steps.borrow()[2..], [Step::Interrupt, Step::Gates(2)]);
        assert_eq!(fight.timers().cast_ends_ms, 0);
    }

    #[test]
    fn a_failed_chance_roll_starts_the_repeat_delay_and_a_passed_roll_casts() {
        let mut fight = Fight::of(vec![ListSlot {
            probability: 40,
            ..slot(133)
        }])
        .rolling([40, 39]);

        fight.pass(T0);
        assert!(fight.casts.is_empty(), "a roll of 40 fails a chance of 40");
        assert_eq!(fight.timers().ready_ms, [T0 + 10_000]);

        fight.pass(T0 + 10_800);
        assert_eq!(fight.cast_spells(), [133], "a roll of 39 passes");
    }

    #[test]
    fn a_probability_of_zero_casts_without_a_roll() {
        let mut fight = Fight::of(vec![ListSlot {
            probability: 0,
            ..slot(133)
        }])
        .rolling([99]);

        fight.pass(T0);

        assert_eq!(fight.cast_spells(), [133]);
        assert_eq!(
            fight.rolls.borrow().front(),
            Some(&99),
            "neither the chance nor a fixed delay draws"
        );
    }

    #[test]
    fn a_refused_cast_stays_ready_for_the_next_pass() {
        let mut fight = Fight::of(vec![slot(1)]);
        fight.refused.borrow_mut().insert(1);

        fight.pass(T0);

        assert!(fight.casts.is_empty());
        assert_eq!(fight.timers().ready_ms, [T0]);

        fight.refused.borrow_mut().clear();
        fight.pass(T0 + 1_200);
        assert_eq!(fight.cast_spells(), [1]);
    }

    #[test]
    fn a_fleeing_creature_keeps_its_timers_and_its_schedule() {
        let mut fight = Fight::of(vec![slot(133)]);
        fight.casters[0].fleeing = true;

        fight.pass(T0);

        assert!(fight.casts.is_empty());
        assert_eq!(fight.timers().ready_ms, [T0]);
        assert_eq!(fight.timers().next_pass_ms, T0 + 1_200);
    }

    #[test]
    fn a_failed_first_main_spell_releases_script_and_sessile_defaults_only_on_attempt() {
        let mut fight = Fight::of(vec![ListSlot {
            cast_flags: cast_flag::MAIN_RANGED_SPELL,
            probability: 50,
            repeat_ms: (3600, 3600),
            ..slot(133)
        }])
        .rolling([50]);
        fight.pass(T0);
        assert!(fight.timers().main_attempted);
        assert!(!fight.timers().holds_position);
        fight.pass(T0 + 1200);
        assert!(!fight.timers().main_attempted);
    }

    #[test]
    fn the_main_ranged_spell_holds_the_creature_while_it_casts_and_frees_it_when_it_cannot() {
        let main_ranged = ListSlot {
            cast_flags: cast_flag::MAIN_RANGED_SPELL,
            repeat_ms: (0, 0),
            ..slot(133)
        };
        let mut fight = Fight::of(vec![main_ranged]);

        fight.pass(T0);
        assert!(fight.timers().holds_position);

        fight.refused.borrow_mut().insert(133);
        fight.pass(T0 + 1_200);
        assert!(
            !fight.timers().holds_position,
            "out of mana, range or sight"
        );

        fight.refused.borrow_mut().clear();
        fight.pass(T0 + 2_400);
        assert!(fight.timers().holds_position);
    }

    #[test]
    fn the_main_ranged_spell_frees_the_creature_on_a_failed_roll_but_not_while_it_casts() {
        let main_ranged = ListSlot {
            cast_flags: cast_flag::MAIN_RANGED_SPELL,
            probability: 50,
            repeat_ms: (0, 0),
            ..slot(133)
        };
        let mut fight = Fight::of(vec![main_ranged]).rolling([0, 50]);
        fight.cast_ms.insert(133, 3_000);

        fight.pass(T0);
        assert!(fight.timers().holds_position);

        fight.pass(T0 + 1_200);
        assert!(fight.timers().holds_position, "its cast is in progress");

        fight.casting.borrow_mut().clear();
        fight.pass(T0 + 3_600);
        assert!(!fight.timers().holds_position, "the roll of 50 failed");
    }

    #[test]
    fn a_slot_aimed_at_the_caster_casts_on_the_caster_and_one_at_a_gameobject_never_casts() {
        let mut fight = Fight::of(vec![
            ListSlot {
                target: SlotTarget::Caster,
                ..slot(1)
            },
            ListSlot {
                target: SlotTarget::NotAUnit,
                ..slot(2)
            },
        ]);

        fight.passes([T0, T0 + 1_200]);

        assert_eq!(fight.casts, [(CREATURE, 1, CREATURE)]);
    }

    fn target_of(fight: &Fight, target: SlotTarget) -> Option<u64> {
        slot_target(
            fight,
            &fight.casters[0],
            &ListSlot {
                target,
                ..slot(133)
            },
        )
    }

    #[test]
    fn creature_entry_searches_share_a_radius_but_only_random_excludes_self() {
        let mut fight = Fight::of(Vec::new()).rolling([1]);
        let creature = |guid, distance_yd| ListUnit {
            entry: 101,
            distance_yd,
            ..friend(guid)
        };
        fight.near = vec![
            creature(CREATURE, 0.0),
            ListUnit {
                dead: true,
                ..creature(12, 1.0)
            },
            ListUnit {
                is_pet: true,
                ..creature(13, 1.0)
            },
            friend(14),
            creature(15, 6.0),
            creature(FRIEND, 3.0),
            creature(16, 11.0),
        ];
        assert_eq!(
            target_of(&fight, SlotTarget::of(10, 101, 10)),
            Some(CREATURE)
        );
        assert_eq!(target_of(&fight, SlotTarget::of(28, 101, 10)), Some(15));
        assert_eq!(target_of(&fight, SlotTarget::of(28, 101, 2)), None);
        fight.near.remove(0);
        assert_eq!(target_of(&fight, SlotTarget::of(10, 101, 10)), Some(FRIEND));
    }

    #[test]
    fn spawn_instance_and_event_slots_require_the_requested_unit() {
        let fight = Fight::of(Vec::new());
        for (kind, first, second, expected) in [
            (11, 77, 101, Some(FRIEND)),
            (11, 78, 101, None),
            (12, 6, 101, Some(FRIEND)),
            (12, 77, 101, None),
            (22, 42, 0, Some(CREATURE)),
            (23, 42, 0, Some(VICTIM)),
            (24, 42, 101, Some(FRIEND)),
            (24, 42, 102, None),
            (22, 43, 0, None),
        ] {
            assert_eq!(
                target_of(&fight, SlotTarget::of(kind, first, second)),
                expected
            );
        }
    }

    #[test]
    fn nearest_player_slots_filter_before_ranking_and_use_the_spell_range() {
        let mut fight = Fight::of(Vec::new());
        fight.ranges.insert(133, 12);
        fight.near = vec![
            friend(FRIEND),
            ListUnit {
                is_game_master: true,
                attackable: false,
                ..unit(31)
            },
            ListUnit {
                dead: true,
                attackable: false,
                ..unit(32)
            },
            ListUnit {
                stance: Stance::Neutral,
                distance_yd: 6.0,
                ..unit(33)
            },
            ListUnit {
                attackable: false,
                distance_yd: 7.0,
                ..unit(34)
            },
            ListUnit {
                stance: Stance::Friendly,
                distance_yd: 8.0,
                ..unit(35)
            },
            ListUnit {
                distance_yd: 10.0,
                ..unit(36)
            },
            ListUnit {
                distance_yd: 9.0,
                ..unit(37)
            },
        ];
        assert_eq!(target_of(&fight, SlotTarget::of(25, 0, 0)), Some(33));
        assert_eq!(fight.searched_radius.get(), 12);
        assert_eq!(target_of(&fight, SlotTarget::of(26, 0, 0)), Some(37));
        assert_eq!(target_of(&fight, SlotTarget::of(27, 0, 0)), Some(35));
        assert_eq!(target_of(&fight, SlotTarget::of(26, 8, 0)), None);
        fight.ranges.clear();
        assert_eq!(target_of(&fight, SlotTarget::of(25, 0, 0)), None);
    }

    #[test]
    fn farthest_threat_uses_combat_distance_and_keeps_the_first_tie() {
        let mut fight = Fight::of(Vec::new());
        fight.threat = vec![
            ListUnit {
                distance_yd: 15.0,
                combat_distance_yd: 4.0,
                ..unit(30)
            },
            ListUnit {
                distance_yd: 12.0,
                combat_distance_yd: 8.0,
                ..unit(31)
            },
            ListUnit {
                distance_yd: 11.0,
                combat_distance_yd: 8.0,
                ..unit(32)
            },
        ];
        assert_eq!(target_of(&fight, SlotTarget::of(6, 0, 0)), Some(32));
        assert_eq!(target_of(&fight, SlotTarget::of(7, 0, 0)), Some(31));
    }

    #[test]
    fn threat_targets_pick_by_rank_and_skip_units_the_select_flags_exclude() {
        let mut fight = Fight::of(Vec::new());
        let totem = ListUnit {
            is_totem: true,
            is_character: false,
            ..unit(31)
        };
        fight.threat = vec![unit(VICTIM), totem, unit(HEALER), unit(33)];
        let flags = select_flag::NO_TOTEM;

        assert_eq!(
            target_of(
                &fight,
                SlotTarget::SecondThreat {
                    select_flags: flags
                }
            ),
            Some(HEALER),
            "the totem in second place is passed over"
        );
        assert_eq!(
            target_of(
                &fight,
                SlotTarget::LastThreat {
                    select_flags: flags
                }
            ),
            Some(33)
        );
        fight.rolls.borrow_mut().extend([4, 4]);
        assert_eq!(
            target_of(
                &fight,
                SlotTarget::RandomThreat {
                    select_flags: flags
                }
            ),
            Some(HEALER),
            "roll 4 of three units is the second"
        );
        assert_eq!(
            target_of(
                &fight,
                SlotTarget::RandomThreatNotTop {
                    select_flags: flags
                }
            ),
            Some(HEALER),
            "roll 4 of the two units below the top is the first"
        );
    }

    #[test]
    fn a_threat_target_must_be_attackable_in_spell_range_and_match_its_power_and_kind() {
        let mut fight = Fight::of(Vec::new());
        let rager = ListUnit {
            power_type: power_type::RAGE,
            ..unit(30)
        };
        let far = ListUnit {
            in_spell_range: false,
            ..unit(31)
        };
        let friendly = ListUnit {
            attackable: false,
            ..unit(32)
        };
        let pet = ListUnit {
            is_character: false,
            is_pet: true,
            ..unit(33)
        };
        fight.threat = vec![rager, far, friendly, pet, unit(HEALER)];
        let random = |fight: &Fight, select_flags| {
            let all = fight.threat.len() as u32;
            (0..all)
                .filter_map(|roll| {
                    fight.rolls.borrow_mut().push_back(roll);
                    target_of(fight, SlotTarget::RandomThreat { select_flags })
                })
                .collect::<HashSet<u64>>()
        };

        assert_eq!(
            random(&fight, select_flag::POWER_MANA),
            HashSet::from([33, HEALER])
        );
        assert_eq!(
            random(&fight, select_flag::PLAYER),
            HashSet::from([30, HEALER])
        );
        assert_eq!(random(&fight, select_flag::PET), HashSet::from([33]));
        assert_eq!(random(&fight, select_flag::NOT_PLAYER), HashSet::from([33]));
        assert_eq!(random(&fight, select_flag::POWER_RAGE), HashSet::from([30]));

        fight.blind.insert(HEALER);
        assert_eq!(
            random(&fight, select_flag::IN_LOS | select_flag::POWER_MANA),
            HashSet::from([33])
        );
    }

    #[test]
    fn the_nearest_and_farthest_threat_targets_go_by_distance() {
        let mut fight = Fight::of(Vec::new());
        let at = |guid, distance_yd, in_melee_reach| ListUnit {
            distance_yd,
            combat_distance_yd: distance_yd,
            in_melee_reach,
            ..unit(guid)
        };
        fight.threat = vec![at(30, 12.0, false), at(31, 2.0, true), at(32, 28.0, false)];
        let flags = select_flag::NO_TOTEM;

        assert_eq!(
            target_of(
                &fight,
                SlotTarget::NearestThreat {
                    select_flags: flags
                }
            ),
            Some(31)
        );
        assert_eq!(
            target_of(
                &fight,
                SlotTarget::FarthestThreat {
                    select_flags: flags
                }
            ),
            Some(32)
        );
        assert_eq!(
            target_of(
                &fight,
                SlotTarget::NearestThreat {
                    select_flags: select_flag::NOT_IN_MELEE_RANGE
                }
            ),
            Some(30)
        );
    }

    #[test]
    fn an_injured_friend_is_the_one_fighting_the_victim_that_lacks_the_most_health() {
        let mut fight = Fight::of(Vec::new());
        let hurt = |guid, missing_health_pct| ListUnit {
            missing_health_pct,
            ..friend(guid)
        };
        let elsewhere = ListUnit {
            fights_victim: false,
            ..hurt(12, 90)
        };
        fight.near = vec![
            hurt(CREATURE, 30),
            hurt(FRIEND, 60),
            elsewhere,
            unit(VICTIM),
        ];
        let injured = |missing_health_pct, except_caster| SlotTarget::InjuredFriend {
            radius_yd: 0,
            missing_health_pct,
            except_caster,
        };

        assert_eq!(target_of(&fight, injured(0, false)), Some(FRIEND));
        assert_eq!(
            fight.searched_radius.get(),
            30,
            "a spell without a range searches 30 yards"
        );
        assert_eq!(
            target_of(&fight, injured(20, false)),
            Some(FRIEND),
            "the caster lacks 30% and its friend 60%"
        );
        assert_eq!(target_of(&fight, injured(60, false)), None);
        fight.near[1].missing_health_pct = 25;
        assert_eq!(target_of(&fight, injured(20, false)), Some(CREATURE));
        assert_eq!(target_of(&fight, injured(20, true)), Some(FRIEND));
    }

    #[test]
    fn a_friend_target_searches_the_slot_radius_or_else_the_range_of_its_spell() {
        let mut fight = Fight::of(Vec::new());
        fight.ranges.insert(133, 40);
        let far = ListUnit {
            distance_yd: 35.0,
            missing_health_pct: 80,
            ..friend(FRIEND)
        };
        fight.near = vec![far];
        let injured = |radius_yd| SlotTarget::InjuredFriend {
            radius_yd,
            missing_health_pct: 0,
            except_caster: false,
        };

        assert_eq!(target_of(&fight, injured(0)), Some(FRIEND));
        assert_eq!(fight.searched_radius.get(), 40);
        assert_eq!(target_of(&fight, injured(20)), None);
    }

    #[test]
    fn a_friend_missing_an_aura_or_under_control_is_a_fighting_unit_that_is_not_hostile() {
        let mut fight = Fight::of(Vec::new());
        let idle = ListUnit {
            in_combat: false,
            controlled: true,
            ..friend(12)
        };
        let neutral = ListUnit {
            stance: Stance::Neutral,
            controlled: true,
            ..friend(13)
        };
        let hidden = ListUnit {
            selectable: false,
            controlled: true,
            ..friend(9)
        };
        fight.near = vec![friend(CREATURE), friend(FRIEND), idle, neutral, hidden];
        fight.auras.insert((CREATURE, 600));
        fight.auras.insert((FRIEND, 600));
        let missing = |except_caster| SlotTarget::FriendMissingAura {
            radius_yd: 30,
            spell_id: 600,
            except_caster,
        };

        assert_eq!(target_of(&fight, missing(false)), Some(13));
        fight.auras.remove(&(CREATURE, 600));
        assert_eq!(target_of(&fight, missing(false)), Some(CREATURE));
        assert_eq!(target_of(&fight, missing(true)), Some(13));
        assert_eq!(
            target_of(&fight, SlotTarget::ControlledFriend { radius_yd: 30 }),
            Some(13)
        );
    }

    #[test]
    fn creature_grid_searches_exclude_characters_and_all_pets_but_allow_charmed_creatures() {
        let mut fight = Fight::of(Vec::new());
        let character = ListUnit {
            is_character: true,
            controlled: true,
            ..friend(5)
        };
        let pet = ListUnit {
            is_pet: true,
            controlled: true,
            ..friend(6)
        };
        let guardian = ListUnit { guid: 7, ..pet };
        let charmed = ListUnit {
            controlled: true,
            ..friend(FRIEND)
        };
        fight.near = vec![character, pet, guardian, charmed];

        assert_eq!(
            target_of(
                &fight,
                SlotTarget::FriendMissingAura {
                    radius_yd: 30,
                    spell_id: 600,
                    except_caster: false,
                }
            ),
            Some(FRIEND)
        );
        assert_eq!(
            target_of(&fight, SlotTarget::ControlledFriend { radius_yd: 30 }),
            Some(FRIEND)
        );
    }

    #[test]
    fn a_random_friend_is_a_friendly_unit_in_sight_that_fights() {
        let mut fight = Fight::of(Vec::new());
        let idle = ListUnit {
            in_combat: false,
            ..friend(12)
        };
        fight.near = vec![friend(FRIEND), idle, friend(13), unit(VICTIM)];
        fight.blind.insert(13);
        let random = SlotTarget::RandomFriend {
            radius_yd: 30,
            except_caster: true,
        };

        for roll in 0..4 {
            fight.rolls.borrow_mut().push_back(roll);
            assert_eq!(target_of(&fight, random), Some(FRIEND));
        }
    }

    #[test]
    fn a_roll_picks_the_same_random_friend_in_any_row_order() {
        let random = SlotTarget::RandomFriend {
            radius_yd: 30,
            except_caster: true,
        };
        for near in [[friend(FRIEND), friend(13)], [friend(13), friend(FRIEND)]] {
            let mut fight = Fight::of(Vec::new()).rolling([0, 1]);
            fight.near = near.to_vec();
            assert_eq!(target_of(&fight, random), Some(FRIEND));
            assert_eq!(target_of(&fight, random), Some(13));
        }
    }

    #[test]
    fn an_owner_target_is_the_owner_and_the_caster_stands_in_only_where_vmangos_lets_it() {
        let mut fight = Fight::of(Vec::new());

        assert_eq!(target_of(&fight, SlotTarget::Owner), None);
        assert_eq!(target_of(&fight, SlotTarget::OwnerOrCaster), Some(CREATURE));

        fight.owner = Some(77);
        assert_eq!(target_of(&fight, SlotTarget::Owner), Some(77));
        assert_eq!(target_of(&fight, SlotTarget::OwnerOrCaster), Some(77));
    }
}
