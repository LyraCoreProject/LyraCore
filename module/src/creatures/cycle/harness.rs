use super::*;
use crate::combat::reach::{leg_movement_flags, moving_without_walking, MELEE_REACH_FLOOR_YD};
use crate::creatures::ai::SCRIPT_FLEE_MS;
use crate::creatures::eventai::tables::CreatureAiEvent;
use crate::creatures::eventai::{
    self, BroadcastLine, CallForHelpInstruction, CastInstruction, CreatureHealthCondition,
    CreatureInstruction, CreaturePresentationInstruction, CreatureReactState, CreatureState,
    CycleActor, DeathCondition, DefinitionRevision, EmoteInstruction, EngagedFight,
    EventAiDefinition, EventAiRequest, EventAiRule, EventAiSubject, EventAiUnit, EventAiWorld,
    EventCondition, EventContext, EventKind, EventPredicate, ExecutionPolicy,
    FriendlyHealthDeficitCondition, IdleMovementIntent, InstructionSelection, InstructionTarget,
    MovementOperation, NotifyEncounterInstruction, PhaseSet, PostureAdmission, RangedMode,
    RangedPostureInstruction, RecurrencePolicy, RuleState, SetPhaseInstruction, SpawnCondition,
    SpeakInstruction, SpeechMode, SpellCastTarget, SpellCasterAdmission, SpellCasterRole,
    SpellStartMode, SpellTargetRole, SummonInstruction, SummonLocation, TargetRangeCondition,
    TimeWindow, WalkingMode,
};
use crate::creatures::pet_spell::{AutocastState, Autocasts, NEVER_DUE};
use crate::creatures::rout_window_open;
use crate::quest::{EventAiQuestCredit, EventAiQuestCreditContext, QuestCreditOutcome};
use crate::threat::SourceStanding;
use lyracore_shared::movement_flags::FORWARD;
use lyracore_shared::movement_path::chase_step;
use lyracore_shared::spatial;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, VecDeque};

#[path = "harness/eventai_combat.rs"]
mod eventai_combat;
#[path = "harness/eventai_death.rs"]
mod eventai_death;
#[path = "harness/eventai_edges.rs"]
mod eventai_edges;
#[path = "harness/eventai_instance_relay.rs"]
mod eventai_instance_relay;
#[path = "harness/eventai_legacy.rs"]
mod eventai_legacy;
#[path = "harness/eventai_mobility.rs"]
mod eventai_mobility;
#[path = "harness/eventai_movement.rs"]
mod eventai_movement;
#[path = "harness/eventai_profile.rs"]
mod eventai_profile;
#[path = "harness/eventai_quest_credit.rs"]
mod eventai_quest_credit;
#[path = "harness/eventai_tracer.rs"]
mod eventai_tracer;

pub(crate) use eventai_legacy::{
    effective_rule_id, ActionKind, Diagnostic, DiagnosticKind, RepeatPolicy, Rule, RuleAction,
    TargetPolicy, ACTION_CALL_FOR_HELP, ACTION_CAST, ACTION_EMOTE, ACTION_FLEE_FOR_ASSIST,
    ACTION_SAY, ACTION_SET_PHASE, ACTION_SET_RANGED_POSTURE, ACTION_SUMMON, ACTION_YELL,
    CAST_AURA_ABSENT, CAST_INTERRUPT_PREVIOUS, CAST_PLAYER_ONLY, CAST_TARGET_CASTING,
    CAST_TRIGGERED, EVENT_CREATURE_HP, EVENT_FRIENDLY_HP_DEFICIT, EVENT_ON_AGGRO, EVENT_ON_DEATH,
    EVENT_ON_SPAWN, EVENT_TARGET_RANGE, EVENT_TIMED_IN_COMBAT, REPEAT, REPEAT_ONCE,
    SOURCE_FLAG_COMBAT_ACTION, SOURCE_FLAG_RANDOM_ACTION, TARGET_AI_SENDER, TARGET_BENEFICIARY,
    TARGET_CURRENT, TARGET_EVENT, TARGET_FARTHEST_HOSTILE, TARGET_INVOKER, TARGET_NEAREST_AREA,
    TARGET_NO_EXPLICIT, TARGET_RANDOM_THREAT, TARGET_RANDOM_THREAT_PLAYER, TARGET_SECOND_THREAT,
    TARGET_SELF, TARGET_SPAWNER, TARGET_TOP_THREAT, TARGET_TOP_THREAT_PLAYER,
};

#[derive(Clone, Copy, PartialEq, Debug)]
struct XCreature {
    entry: u32,
    at: Point,
    grid: (i32, i32),
    cell: i64,
    last_move_ms: u32,
    orientation: f32,
    leg_ends_ms: u32,
    wp_target: u64,
    health: u32,
    max_health: u32,
    power: u32,
    max_power: u32,
    level: u32,
    faction_template: u32,
    map_id: u32,
    instance_id: u64,
    guard: bool,
    npc_flags: u32,
    pvp_only: bool,
    aggro_range: Option<f32>,
    detect_range_mod: f32,
    cannot_act: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct MoveEffect {
    guid: u64,
    start: Point,
    dest: Point,
    dur_ms: u32,
    spline_id: u32,
    run: bool,
    map_id: u32,
    instance_id: u64,
    grid: (i32, i32),
    cell: i64,
    facing: bool,
    facing_angle: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum PetEffect {
    Took(u64, u64),
    StoodDown(u64),
    Dismissed(u64),
    Restaged(u64, Point, u32, u64),
    OrderCleared(u64),
}

/// A spell a scenario pet has switched on: an attack at its victim, else a buff on itself.
#[derive(Clone, Copy)]
struct PetSpell {
    spell_id: u32,
    cast_ms: u32,
    cooldown_ms: u32,
    attack: bool,
}

#[derive(Clone, Default)]
struct ScenarioAutocast {
    spells: Vec<PetSpell>,
    due_micros: u64,
    casts_until_micros: u64,
    cooldown_ends_micros: HashMap<u32, u64>,
}

#[derive(Clone, Copy)]
struct ScenarioSummon {
    at: Point,
    orientation: f32,
    lifetime_ms: u32,
}

#[derive(Clone, Copy)]
struct ScenarioSummonExpiry {
    lifetime_ms: u32,
    remaining_ms: u32,
    last_checked_ms: u64,
    summoner_guid: u64,
}

#[derive(Clone, Copy)]
struct ScenarioIdle {
    idle: Option<IdleMovementIntent>,
    anchor: Option<Point>,
    repeat: Option<bool>,
    cursor: u64,
}

#[derive(Clone, Copy, Default)]
struct ScenarioMovement {
    creature_entry: u32,
    map_id: u32,
    instance_id: u64,
    idle: Option<IdleMovementIntent>,
    anchor: Option<Point>,
    home: Option<Point>,
    home_facing: Option<f32>,
    default_wander_yd: Option<u32>,
    default_idle: Option<IdleMovementIntent>,
    bottom: Option<ScenarioIdle>,
    patrol_paused: bool,
    script_repeat: Option<bool>,
    combat_movement: Option<bool>,
    follow_movement: Option<bool>,
    walking: Option<WalkingMode>,
    immobilized: bool,
    immobilized_combat_only: bool,
    facing: Option<ScenarioFacing>,
}

#[derive(Clone, Copy)]
enum ScenarioFacing {
    Reset,
    Target(u64),
}

#[derive(Default)]
struct Scenario {
    radii: std::collections::HashMap<u64, f32>,
    last_reachability_failure: Option<bool>,
    samples: std::collections::HashMap<(u64, u64), crate::combat::engage::ChaseSample>,
    npc_targets: Vec<AggroTarget>,
    can_assist: HashSet<u64>,
    escort_assists: Vec<(u64, Vec<u64>)>,
    creatures: RefCell<HashMap<u64, XCreature>>,
    legs: RefCell<Vec<LegInFlight>>,
    walls: RefCell<Vec<(Point, Point)>>,
    frozen: RefCell<HashSet<u64>>,
    fears: RefCell<Vec<(u64, u64, u64)>>,
    flyers: HashSet<u64>,
    no_backing: HashSet<u64>,
    spreads: HashMap<u64, u8>,
    run_toggles: Vec<u64>,
    confusion_origins: HashMap<u64, Point>,
    escape_retries: HashMap<u64, u64>,
    fear_released_at: HashMap<u64, u64>,
    engaged: RefCell<HashSet<u64>>,
    formations: HashMap<u64, (u64, f32, f32)>,
    formation_resets: HashMap<u64, Point>,
    routes: RefCell<HashMap<u64, Vec<Waypoint>>>,
    patrols: RefCell<HashMap<u64, PatrolProgress>>,
    movement_scripts: RefCell<Vec<(u64, u32)>>,
    homes: RefCell<HashMap<u64, Home>>,
    respawn_points: HashMap<u64, Point>,
    now_micros: Cell<u64>,
    rolls: RefCell<VecDeque<u32>>,
    ground: Cell<Option<f32>>,
    detours: RefCell<HashMap<u64, (f32, f32)>>,
    searches: RefCell<Vec<u64>>,
    effects: RefCell<Vec<MoveEffect>>,
    last_carrier: RefCell<HashMap<u64, (u64, MoveEffect)>>,
    players: RefCell<Vec<AggroTarget>>,
    dungeon: bool,
    no_leash: HashSet<u64>,
    hostile_to_players: HashSet<u64>,
    reactions: HashMap<(u64, u64), crate::combat::Relation>,
    alerts: Vec<(u64, Point)>,
    eventai_player_health: RefCell<HashMap<u64, (u32, u32)>>,
    fights: RefCell<Vec<Engagement>>,
    rout_clock: RefCell<HashMap<u64, u32>>,
    rout_resume: HashMap<u64, u64>,
    hold_ranges: RefCell<HashMap<u64, f32>>,
    standing_still: RefCell<HashSet<u64>>,
    stationary_casts: HashSet<u64>,
    run_speeds: HashMap<u64, f32>,
    player_moved_ms: RefCell<HashMap<u64, u32>>,
    player_move_flags: RefCell<HashMap<u64, u32>>,
    combat_reaches: RefCell<HashMap<u64, f32>>,
    at_war: RefCell<HashSet<(u32, u32)>>,
    forced_friendly: HashSet<(u64, u64)>,
    blind: RefCell<HashSet<(u64, u64)>>,
    eventai_rays: RefCell<Vec<(u64, u64)>>,
    pulls: RefCell<Vec<(u64, u64, Pull)>>,
    ouro_spawns: Vec<u64>,
    mound_sight: Vec<(u64, u64)>,
    guard_ranges: HashMap<u64, f32>,
    guard_calls: Vec<(u64, u64)>,
    game_masters: HashSet<u64>,
    flagged: RefCell<Vec<u64>>,
    combat_flags: RefCell<HashMap<u64, u64>>,
    unflagged: RefCell<Vec<u64>>,
    combat_regen: RefCell<HashSet<u64>>,
    rotations: RefCell<HashMap<u64, Vec<SpellOption>>>,
    lone_spells: RefCell<HashMap<u64, u32>>,
    auras: RefCell<HashSet<(u64, u32)>>,
    casting: RefCell<HashMap<u64, u32>>,
    channeling: RefCell<HashMap<u64, u32>>,
    chases: RefCell<HashMap<u64, (u64, eventai::FollowInstruction)>>,
    followed: RefCell<HashMap<u64, (u64, eventai::FollowInstruction)>>,
    slowed: RefCell<HashSet<u64>>,
    sessile: RefCell<HashSet<u64>>,
    chase_distances: RefCell<HashMap<u64, f32>>,
    not_ready: RefCell<HashSet<u32>>,
    unforced_refused: RefCell<HashSet<u32>>,
    eventai_spell_ranges: RefCell<HashMap<u32, u32>>,
    eventai_spell_auras: HashMap<u32, [u32; 3]>,
    casts: RefCell<Vec<CastEffect>>,
    eventai_spell_starts:
        RefCell<Vec<(SpellStartMode, SpellCastTarget, bool, SpellCasterAdmission)>>,
    threat: RefCell<HashMap<(u64, u64), i64>>,
    standings: RefCell<HashMap<u64, SourceStanding>>,
    taunts: RefCell<HashMap<u64, u64>>,
    pet_owners: RefCell<HashMap<u64, u64>>,
    eventai_charmers: HashMap<u64, u64>,
    eventai_totems: HashSet<u64>,
    pet_bars: RefCell<HashMap<u64, (PetOrder, PetReact, u64)>>,
    pet_autocasts: RefCell<HashMap<u64, ScenarioAutocast>>,
    pet_autocast_rolls: RefCell<VecDeque<u32>>,
    pet_bar_reads: RefCell<Vec<u64>>,
    late_cast_completions: RefCell<HashSet<u64>>,
    autocasts_started: RefCell<Vec<(u64, CastEffect)>>,
    corpses: RefCell<HashSet<u64>>,
    pet_effects: RefCell<Vec<PetEffect>>,
    awake: RefCell<TickSweep>,
    seen_by_sweep: RefCell<Vec<(u64, Point)>>,
    maintenance_runs: Cell<u32>,
    package_runs: Cell<u32>,
    eventai_rows: RefCell<Vec<CreatureAiEvent>>,
    eventai_definitions: RefCell<Vec<EventAiDefinition>>,
    eventai_text: RefCell<HashMap<u32, (String, u8, u32, u32)>>,
    eventai_text_sounds: RefCell<HashMap<u32, u32>>,
    eventai_creature_state: RefCell<HashMap<u64, CreatureState>>,
    eventai_rule_state: RefCell<HashMap<u64, HashMap<u64, RuleState>>>,
    eventai_presentation: RefCell<
        Vec<(
            u64,
            u64,
            DefinitionRevision,
            CreaturePresentationInstruction,
        )>,
    >,
    eventai_summons: RefCell<HashMap<u32, ScenarioSummon>>,
    eventai_templates: RefCell<HashSet<u32>>,
    original_ai_entries: RefCell<HashMap<u64, u32>>,
    eventai_exclude_caster_spells: RefCell<HashSet<u32>>,
    eventai_quests_taken: RefCell<HashSet<(u64, u32)>>,
    eventai_running_events: RefCell<HashSet<u32>>,
    eventai_held_conditions: RefCell<HashSet<(u32, Option<u64>)>>,
    eventai_areas: RefCell<HashMap<u64, u32>>,
    eventai_returning_home: RefCell<HashSet<u64>>,
    eventai_movement: RefCell<HashMap<u64, ScenarioMovement>>,
    eventai_paths: RefCell<HashMap<(u32, u32, u32), Vec<Waypoint>>>,
    eventai_summon_expiry: RefCell<HashMap<u64, ScenarioSummonExpiry>>,
    eventai_lethal_floors: RefCell<HashMap<u64, (DefinitionRevision, u32)>>,
    eventai_forced_deaths: RefCell<Vec<u64>>,
    eventai_forced_despawns: RefCell<Vec<(u64, u32)>>,
    eventai_ai_events: RefCell<Vec<(u64, u64, eventai::AiEventKind, u32)>>,
    eventai_stand_states: RefCell<HashMap<u64, u8>>,
    eventai_spell_lists: HashMap<u64, u32>,
    eventai_moves: Vec<(u64, eventai::PointMove)>,
    eventai_auto_attacks: RefCell<HashMap<u64, bool>>,
    eventai_sheaths: RefCell<HashMap<u64, u8>>,
    eventai_react_states: RefCell<HashMap<u64, CreatureReactState>>,
    eventai_pet_orders: RefCell<HashMap<u64, PetOrder>>,
    eventai_encounter_notifications: RefCell<Vec<(u64, NotifyEncounterInstruction)>>,
    eventai_variables: Vec<crate::saved_variable::SavedVariable>,
    eventai_objects: Vec<(u64, CreatureInstruction)>,
    eventai_object_copies: HashMap<(u64, u64), u64>,
    eventai_instance_writes: Vec<(u64, u64, crate::encounter::script::InstanceWrite)>,
    eventai_group_commands: Vec<(u64, u64, eventai::relay::DirectGroup, u32)>,
    eventai_door_commands: Vec<(u64, u64, eventai::ObjectCommand)>,
    eventai_map_events: Vec<(u64, u64, eventai::MapEventCommand)>,
    eventai_area_starts: RefCell<Vec<(u64, u64, eventai::relay::StartForAll, u64)>>,
    eventai_relay_starts: RefCell<Vec<(u32, u64, u64, u64)>>,
    eventai_next_summon: Cell<u64>,
    eventai_speech: RefCell<Vec<(u64, u8, String)>>,
    script_stones: Vec<(u64, u32)>,
    script_taxis: Vec<(u64, u32)>,
    script_changes: Vec<(u64, eventai::relay::ScriptChange)>,
    script_events: Vec<(u64, Option<u64>, eventai::ScriptEventCondition)>,
    script_auras: Vec<(u64, u64, u8)>,
    script_items: Vec<(u64, eventai::relay::ScriptItem)>,
    script_sounds: RefCell<Vec<(u64, u32, eventai::SoundPlayback)>>,
    eventai_sounds: RefCell<Vec<(u64, u32, u8)>>,
    eventai_speech_targets: RefCell<Vec<(u64, u64)>>,
    eventai_emotes: RefCell<Vec<(u64, u32, u32, u64)>>,
    targeted_emotes: Vec<(u64, u32, u64)>,
    eventai_quest_credit_outcomes: RefCell<VecDeque<QuestCreditOutcome>>,
    eventai_quest_credit_results: RefCell<Vec<QuestCreditOutcome>>,
    eventai_diagnostics: RefCell<Vec<Diagnostic>>,
}

impl Scenario {
    fn new(now_micros: u64) -> Self {
        let s = Self::default();
        s.now_micros.set(now_micros);
        s
    }

    fn creature(self, guid: u64, at: Point) -> Self {
        let (gx, gy) = spatial::grid_cell(at.x, at.y);
        self.creatures.borrow_mut().insert(
            guid,
            XCreature {
                entry: guid as u32,
                at,
                grid: (gx, gy),
                cell: spatial::grid_cell_id(gx, gy),
                last_move_ms: 0,
                orientation: 0.0,
                leg_ends_ms: 0,
                wp_target: 0,
                health: 100,
                max_health: 100,
                power: 0,
                max_power: 0,
                level: 10,
                faction_template: BEASTS,
                map_id: MAP,
                instance_id: INSTANCE,
                guard: false,
                npc_flags: 0,
                pvp_only: false,
                aggro_range: Some(0.),
                detect_range_mod: 0.0,
                cannot_act: false,
            },
        );
        self
    }

    fn tweak(self, guid: u64, edit: impl FnOnce(&mut XCreature)) -> Self {
        edit(self.creatures.borrow_mut().get_mut(&guid).unwrap());
        self
    }

    fn level(self, guid: u64, level: u32) -> Self {
        self.tweak(guid, |c| c.level = level)
    }

    fn entry(self, guid: u64, entry: u32) -> Self {
        self.tweak(guid, |c| c.entry = entry)
    }

    fn eventai_row(self, row: CreatureAiEvent) -> Self {
        self.eventai_rows.borrow_mut().push(row);
        self
    }

    fn eventai_native_definition(self, definition: EventAiDefinition) -> Self {
        self.eventai_definitions.borrow_mut().push(definition);
        self
    }

    fn replace_eventai_definition(&self, definition: EventAiDefinition) {
        self.eventai_definitions
            .borrow_mut()
            .retain(|current| current.subject != definition.subject);
        self.eventai_definitions.borrow_mut().push(definition);
    }

    fn eventai_broadcast(self, id: u32, text: &str, chat_type: u8) -> Self {
        self.eventai_text
            .borrow_mut()
            .insert(id, (text.to_string(), chat_type, 0, 0));
        self
    }

    fn eventai_broadcast_emote(self, id: u32, text: &str, chat_type: u8, emote: u32) -> Self {
        self.eventai_text
            .borrow_mut()
            .insert(id, (text.to_string(), chat_type, 0, emote));
        self
    }

    fn eventai_summon(self, id: u32, at: Point, orientation: f32, lifetime_ms: u32) -> Self {
        self.eventai_summons.borrow_mut().insert(
            id,
            ScenarioSummon {
                at,
                orientation,
                lifetime_ms,
            },
        );
        self
    }

    fn eventai_template(self, entry: u32) -> Self {
        self.eventai_templates.borrow_mut().insert(entry);
        self
    }

    fn eventai_exclude_caster_spell(self, spell_id: u32) -> Self {
        self.eventai_exclude_caster_spells
            .borrow_mut()
            .insert(spell_id);
        self
    }

    fn eventai_quest_taken(self, guid: u64, quest_entry: u32) -> Self {
        self.eventai_quests_taken
            .borrow_mut()
            .insert((guid, quest_entry));
        self
    }

    fn eventai_game_event_running(self, event_entry: u32) -> Self {
        self.eventai_running_events.borrow_mut().insert(event_entry);
        self
    }

    fn eventai_condition_held(self, id: u32, target: Option<u64>) -> Self {
        self.eventai_held_conditions
            .borrow_mut()
            .insert((id, target));
        self
    }

    fn eventai_summoned_guids(&self) -> Vec<u64> {
        let mut guids: Vec<u64> = self
            .eventai_summon_expiry
            .borrow()
            .keys()
            .copied()
            .collect();
        guids.sort_unstable();
        guids
    }

    fn reap_eventai_summons(&self) -> u64 {
        let now_ms = self.now_micros.get() / 1_000;
        let expiries: Vec<(u64, ScenarioSummonExpiry)> = self
            .eventai_summon_expiry
            .borrow()
            .iter()
            .map(|(guid, expiry)| (*guid, *expiry))
            .collect();
        for (guid, expiry) in &expiries {
            if !self.creatures.borrow().contains_key(guid) {
                self.clear_eventai_summon(*guid);
                continue;
            }
            let engaged = self
                .fights
                .borrow()
                .iter()
                .any(|fight| fight.attacker == *guid || fight.victim == *guid);
            let elapsed = now_ms
                .saturating_sub(expiry.last_checked_ms)
                .min(u64::from(u32::MAX)) as u32;
            match eventai::summon_lifetime_after(
                engaged,
                expiry.lifetime_ms,
                expiry.remaining_ms,
                elapsed,
            ) {
                None => self.clear_eventai_summon(*guid),
                Some(remaining) => {
                    if let Some(state) = self.eventai_summon_expiry.borrow_mut().get_mut(guid) {
                        state.remaining_ms = remaining;
                        state.last_checked_ms = now_ms;
                    }
                }
            }
        }
        expiries.len() as u64
    }

    fn clear_eventai_summon(&self, guid: u64) {
        self.fights
            .borrow_mut()
            .retain(|fight| fight.attacker != guid && fight.victim != guid);
        self.threat
            .borrow_mut()
            .retain(|pair, _| pair.0 != guid && pair.1 != guid);
        self.legs.borrow_mut().retain(|leg| leg.guid != guid);
        self.creatures.borrow_mut().remove(&guid);
        self.eventai_rule_state.borrow_mut().remove(&guid);
        self.eventai_creature_state.borrow_mut().remove(&guid);
        self.original_ai_entries.borrow_mut().remove(&guid);
        self.eventai_movement.borrow_mut().remove(&guid);
        self.eventai_summon_expiry.borrow_mut().remove(&guid);
    }

    fn eventai_speech(&self) -> Vec<(u64, u8, String)> {
        self.eventai_speech.borrow().clone()
    }

    fn eventai_speech_targets(&self) -> Vec<(u64, u64)> {
        self.eventai_speech_targets.borrow().clone()
    }

    fn eventai_rays(&self) -> Vec<(u64, u64)> {
        self.eventai_rays.borrow().clone()
    }

    fn eventai_emotes(&self) -> Vec<(u64, u32, u32, u64)> {
        self.eventai_emotes.borrow().clone()
    }

    fn eventai_lethal_floor(&self, guid: u64) -> Option<DefinitionRevision> {
        self.eventai_lethal_floors
            .borrow()
            .get(&guid)
            .map(|(revision, _)| *revision)
    }

    fn eventai_forced_deaths(&self) -> Vec<u64> {
        self.eventai_forced_deaths.borrow().clone()
    }

    fn eventai_quest_credit_results(&self) -> Vec<QuestCreditOutcome> {
        self.eventai_quest_credit_results.borrow().clone()
    }

    fn eventai_quest_credit_outcome(self, outcome: QuestCreditOutcome) -> Self {
        self.eventai_quest_credit_outcomes
            .borrow_mut()
            .push_back(outcome);
        self
    }

    fn eventai_diagnostics(&self) -> Vec<Diagnostic> {
        self.eventai_diagnostics.borrow().clone()
    }

    fn movement_intent(&self, guid: u64) -> Option<ScenarioMovement> {
        let creature = self.creatures.borrow().get(&guid).copied()?;
        self.eventai_movement
            .borrow()
            .get(&guid)
            .copied()
            .filter(|intent| {
                intent.creature_entry == creature.entry
                    && intent.map_id == creature.map_id
                    && intent.instance_id == creature.instance_id
            })
    }

    fn eventai_state(&self, guid: u64, rule_id: u64) -> Option<RuleState> {
        self.eventai_rule_state
            .borrow()
            .get(&guid)
            .and_then(|rules| rules.get(&rule_id))
            .copied()
    }

    fn remove_eventai_rule(&self, rule_id: u64) {
        self.eventai_rows
            .borrow_mut()
            .retain(|row| effective_rule_id(row) != rule_id);
    }

    fn legacy_eventai_definitions(
        &self,
        creature_entry: u32,
        creature_guid: u64,
    ) -> Vec<EventAiDefinition> {
        let mut by_subject: BTreeMap<(u8, u64), BTreeMap<u64, Vec<CreatureAiEvent>>> =
            BTreeMap::new();
        for row in self.eventai_rows.borrow().iter().filter(|row| {
            (row.creature_guid == 0 && row.creature_entry == creature_entry)
                || (row.creature_entry == 0 && row.creature_guid == creature_guid)
        }) {
            let subject = if row.creature_entry != 0 {
                (0, u64::from(row.creature_entry))
            } else {
                (1, row.creature_guid)
            };
            by_subject
                .entry(subject)
                .or_default()
                .entry(effective_rule_id(row))
                .or_default()
                .push(row.clone());
        }

        by_subject
            .into_iter()
            .filter_map(|((kind, value), groups)| {
                let subject = if kind == 0 {
                    EventAiSubject::Entry(value as u32)
                } else {
                    EventAiSubject::Guid(value)
                };
                let mut rules = Vec::new();
                for rows in groups.into_values() {
                    match Rule::decode(rows) {
                        Ok(rule) => rules.push(native_test_rule(rule)),
                        Err(diagnostic) => self.eventai_diagnostics.borrow_mut().push(diagnostic),
                    }
                }
                if rules.is_empty() {
                    return None;
                }
                rules.sort_by_key(|rule| rule.source_rule_id);
                Some(EventAiDefinition {
                    subject,
                    revision: eventai::normalized_revision(subject, &rules),
                    rules,
                })
            })
            .collect()
    }

    fn authored_combat(&self, creature_guid: u64) -> eventai::AuthoredCombat {
        if self.pet_owners.borrow().contains_key(&creature_guid) {
            return eventai::AuthoredCombat::default();
        }
        eventai::AuthoredCombat::of(&self.eventai_definition(creature_guid))
    }

    fn tuned_aggro_range(self, guid: u64, yards: u32) -> Self {
        self.tweak(guid, |c| c.aggro_range = Some(yards as f32))
    }

    fn soothed(self, guid: u64, yards: f32) -> Self {
        self.tweak(guid, |c| c.detect_range_mod = yards)
    }

    fn crowd_controlled(self, guid: u64) -> Self {
        self.tweak(guid, |c| c.cannot_act = true)
    }

    fn faction(self, guid: u64, faction_template: u32) -> Self {
        self.tweak(guid, |c| c.faction_template = faction_template)
    }

    fn in_instance(self, guid: u64, instance_id: u64) -> Self {
        self.tweak(guid, |c| c.instance_id = instance_id)
    }

    fn player(self, guid: u64, at: Point) -> Self {
        self.players.borrow_mut().push(AggroTarget {
            is_player: true,
            guid,
            at,
            level: 10,
            faction_template: ALLIANCE,
            map_id: MAP,
            instance_id: INSTANCE,
            dead: false,
            godmode: false,
            contested: false,
            taxi_flying: false,
            unit_flags: 0,
            stealth: None,
            moving: false,
            detected_range_mod: 0.0,
            bounding_radius: 0.5,
        });
        self
    }

    fn tweak_player(self, guid: u64, edit: impl FnOnce(&mut AggroTarget)) -> Self {
        edit(
            self.players
                .borrow_mut()
                .iter_mut()
                .find(|p| p.guid == guid)
                .unwrap(),
        );
        self
    }

    fn player_level(self, guid: u64, level: u32) -> Self {
        self.tweak_player(guid, |p| p.level = level)
    }

    fn player_health(self, guid: u64, health: u32, max_health: u32) -> Self {
        self.eventai_player_health
            .borrow_mut()
            .insert(guid, (health, max_health));
        self
    }

    fn godmoded(self, guid: u64) -> Self {
        self.tweak_player(guid, |p| p.godmode = true)
    }

    fn corpse(self, guid: u64) -> Self {
        self.tweak_player(guid, |p| p.dead = true)
    }

    fn stealthed(self, guid: u64) -> Self {
        self.tweak_player(guid, |p| p.stealth = Some(p.level as i32 * 5))
    }

    fn at_war(self, a: u32, b: u32) -> Self {
        self.at_war.borrow_mut().extend([(a, b), (b, a)]);
        self
    }

    fn wall_between(self, looker: u64, unseen: u64) -> Self {
        self.blind.borrow_mut().insert((looker, unseen));
        self
    }

    fn attacking(self, attacker: u64, victim: u64) -> Self {
        self.fights.borrow_mut().push(Engagement {
            attacker,
            victim,
            instance_id: INSTANCE,
            player_never_swung: false,
        });
        self
    }

    fn routing(self, guid: u64) -> Self {
        let ends_ms = (self.now_micros.get() / 1000) as u32 + SCRIPT_FLEE_MS;
        self.rout_clock.borrow_mut().insert(guid, ends_ms);
        self.hurt(guid, 10)
    }

    fn feared_by(self, guid: u64, caster: u64) -> Self {
        self.fears
            .borrow_mut()
            .push((guid, caster, self.now_micros.get()));
        self
    }

    fn caster(self, guid: u64, yards: f32) -> Self {
        self.hold_ranges.borrow_mut().insert(guid, yards);
        self
    }

    fn standing_still(self, guid: u64) -> Self {
        self.standing_still.borrow_mut().insert(guid);
        self
    }

    fn rotation_line(self, guid: u64, spell_id: u32, when: CastWhen, priority: u8) -> Self {
        let mut rotations = self.rotations.borrow_mut();
        let lines = rotations.entry(guid).or_default();
        lines.push(SpellOption {
            spell_id,
            when,
            priority,
            authored: lines.len() as u64,
        });
        drop(rotations);
        self
    }

    fn lone_spell(self, guid: u64, spell_id: u32) -> Self {
        self.lone_spells.borrow_mut().insert(guid, spell_id);
        self
    }

    fn carrying(self, guid: u64, spell_id: u32) -> Self {
        self.auras.borrow_mut().insert((guid, spell_id));
        self
    }

    fn mid_cast(self, guid: u64) -> Self {
        self.casting.borrow_mut().insert(guid, 1);
        self
    }

    fn channeling(self, guid: u64) -> Self {
        self.channeling.borrow_mut().insert(guid, 1);
        self
    }

    fn not_ready(self, spell_id: u32) -> Self {
        self.not_ready.borrow_mut().insert(spell_id);
        self
    }

    fn unforced_refused(self, spell_id: u32) -> Self {
        self.unforced_refused.borrow_mut().insert(spell_id);
        self
    }

    fn spell_range(self, spell_id: u32, range_yd: u32) -> Self {
        self.eventai_spell_ranges
            .borrow_mut()
            .insert(spell_id, range_yd);
        self
    }

    fn hurt(self, guid: u64, health: u32) -> Self {
        self.tweak(guid, |c| c.health = health)
    }

    fn threat(self, creature: u64, source: u64, threat: i64) -> Self {
        self.threat.borrow_mut().insert((creature, source), threat);
        self
    }

    fn standing(self, source: u64, standing: SourceStanding) -> Self {
        self.standings.borrow_mut().insert(source, standing);
        self
    }

    fn threat_value(&self, creature: u64, source: u64) -> Option<i64> {
        self.threat.borrow().get(&(creature, source)).copied()
    }

    fn taunted(self, creature: u64, taunter: u64) -> Self {
        self.taunts.borrow_mut().insert(creature, taunter);
        self
    }

    fn casts(&self) -> Vec<CastEffect> {
        self.casts.borrow().clone()
    }

    fn victims(&self) -> Vec<(u64, u64)> {
        let mut pairs: Vec<(u64, u64)> = self
            .fights
            .borrow()
            .iter()
            .map(|f| (f.attacker, f.victim))
            .collect();
        pairs.sort_unstable();
        pairs
    }

    fn combat_reach(self, guid: u64, yd: f32) -> Self {
        self.combat_reaches.borrow_mut().insert(guid, yd);
        self
    }

    fn reach_of(&self, guid: u64) -> f32 {
        self.combat_reaches
            .borrow()
            .get(&guid)
            .copied()
            .unwrap_or(crate::combat::reach::DEFAULT_COMBAT_REACH_YD)
    }

    fn leg_flags(&self, guid: u64) -> u32 {
        self.legs
            .borrow()
            .iter()
            .find(|l| l.guid == guid)
            .map_or(0, |l| leg_movement_flags(l.dur_ms, l.run))
    }

    fn melee_body(&self, guid: u64) -> Option<MeleeBody> {
        let (at, is_character, moving) = match self.creatures.borrow().get(&guid) {
            Some(c) => (c.at, false, moving_without_walking(self.leg_flags(guid))),
            None => {
                let players = self.players.borrow();
                let player = players.iter().find(|p| p.guid == guid)?;
                let flags = self.player_move_flags.borrow().get(&guid).copied();
                (player.at, true, moving_without_walking(flags.unwrap_or(0)))
            }
        };
        Some(MeleeBody {
            x: at.x,
            y: at.y,
            z: at.z,
            combat_reach: self.reach_of(guid),
            is_character,
            moving,
        })
    }

    fn kiting(self, guid: u64, at: Point) -> Self {
        let now_ms = (self.now_micros.get() / 1000) as u32;
        self.player_moved_ms.borrow_mut().insert(guid, now_ms);
        self.player_move_flags.borrow_mut().insert(guid, FORWARD);
        self.tweak_player(guid, |p| p.at = at)
    }

    fn stopped(self, guid: u64) -> Self {
        self.player_move_flags.borrow_mut().insert(guid, 0);
        self
    }

    fn turning(self, guid: u64) -> Self {
        let now_ms = (self.now_micros.get() / 1000) as u32;
        self.player_moved_ms.borrow_mut().insert(guid, now_ms);
        self.player_move_flags
            .borrow_mut()
            .insert(guid, MOVE_FLAG_TURN_LEFT);
        self
    }

    fn since_last_move_ms(&self, guid: u64) -> u32 {
        let now_ms = (self.now_micros.get() / 1000) as u32;
        now_ms.wrapping_sub(
            self.player_moved_ms
                .borrow()
                .get(&guid)
                .copied()
                .unwrap_or(0),
        )
    }

    fn facing(self, guid: u64, orientation: f32) -> Self {
        self.tweak(guid, |c| c.orientation = orientation)
    }

    fn aiming_at(self, player: u64, victim: u64) -> Self {
        self.fights.borrow_mut().push(Engagement {
            attacker: player,
            victim,
            instance_id: INSTANCE,
            player_never_swung: true,
        });
        self
    }

    fn pulls(&self) -> Vec<(u64, u64, Pull)> {
        self.pulls.borrow().clone()
    }

    fn flagged(&self) -> Vec<u64> {
        self.flagged.borrow().clone()
    }

    fn in_combat_until(self, guid: u64, until_ms: u64) -> Self {
        self.combat_flags.borrow_mut().insert(guid, until_ms);
        self.awake.borrow_mut().in_combat.push(guid);
        self
    }

    fn in_combat(&self, guid: u64) -> bool {
        self.combat_flags.borrow().contains_key(&guid)
    }

    fn unflagged(&self) -> Vec<u64> {
        self.unflagged.borrow().clone()
    }

    fn power(self, guid: u64, power: u32, max_power: u32) -> Self {
        self.tweak(guid, |c| {
            c.power = power;
            c.max_power = max_power;
        })
    }

    fn combat_regen(self, guid: u64) -> Self {
        self.combat_regen.borrow_mut().insert(guid);
        self
    }

    fn pet(self, guid: u64, owner: u64, at: Point) -> Self {
        let s = self.creature(guid, at);
        s.awake.borrow_mut().pets.push(guid);
        s.pet_owners.borrow_mut().insert(guid, owner);
        s
    }

    fn pet_bar(self, owner: u64, command: PetOrder, react: PetReact) -> Self {
        self.pet_bars
            .borrow_mut()
            .insert(owner, (command, react, 0));
        self
    }

    fn pet_attack(self, owner: u64, target: u64) -> Self {
        self.pet_bars
            .borrow_mut()
            .entry(owner)
            .or_insert((PetOrder::Follow, PetReact::Defensive, 0))
            .2 = target;
        self
    }

    /// Switches the spells on, in the order the pet knows them; its autocast is due at once.
    fn autocasting(self, pet: u64, spells: &[PetSpell]) -> Self {
        self.pet_autocasts.borrow_mut().insert(
            pet,
            ScenarioAutocast {
                spells: spells.to_vec(),
                ..ScenarioAutocast::default()
            },
        );
        self
    }

    fn autocast_rolls(self, rolls: impl IntoIterator<Item = u32>) -> Self {
        *self.pet_autocast_rolls.borrow_mut() = rolls.into_iter().collect();
        self
    }

    /// Each autocast a pet started, with the firing's time in microseconds.
    fn autocasts_started(&self) -> Vec<(u64, CastEffect)> {
        self.autocasts_started.borrow().clone()
    }

    /// The time in microseconds of each firing that read a pet's bar.
    fn pet_bar_reads(&self) -> Vec<u64> {
        self.pet_bar_reads.borrow().clone()
    }

    fn autocast_due(&self, pet: u64) -> u64 {
        self.pet_autocasts.borrow()[&pet].due_micros
    }

    fn casting_until(self, pet: u64, ends_micros: u64) -> Self {
        if let Some(autocast) = self.pet_autocasts.borrow_mut().get_mut(&pet) {
            autocast.casts_until_micros = ends_micros;
        }
        self
    }

    fn cooling_until(self, pet: u64, spell: PetSpell, ends_micros: u64) -> Self {
        if let Some(autocast) = self.pet_autocasts.borrow_mut().get_mut(&pet) {
            autocast
                .cooldown_ends_micros
                .insert(spell.spell_id, ends_micros);
        }
        self
    }

    fn slain(self, guid: u64) -> Self {
        self.corpses.borrow_mut().insert(guid);
        self
    }

    fn pet_effects(&self) -> Vec<PetEffect> {
        self.pet_effects.borrow().clone()
    }

    fn awake(self, guids: impl IntoIterator<Item = u64>) -> Self {
        self.awake.borrow_mut().active = guids.into_iter().collect();
        self
    }

    fn route(self, guid: u64, waypoints: &[(u64, Point)]) -> Self {
        let route: Vec<_> = waypoints
            .iter()
            .map(|(id, at)| Waypoint::passing(*id, *at))
            .collect();
        self.detailed_route(guid, &route)
    }

    fn detailed_route(self, guid: u64, waypoints: &[Waypoint]) -> Self {
        self.routes.borrow_mut().insert(guid, waypoints.to_vec());
        self
    }

    fn walking_to(self, guid: u64, waypoint_id: u64) -> Self {
        self.creatures
            .borrow_mut()
            .get_mut(&guid)
            .unwrap()
            .wp_target = waypoint_id;
        self
    }

    fn home(self, guid: u64, at: Point, wanders: bool) -> Self {
        self.homes.borrow_mut().insert(
            guid,
            Home {
                at,
                wanders,
                wander_yd: 0.0,
            },
        );
        self
    }

    fn wander_distance(self, guid: u64, wander_yd: f32) -> Self {
        self.homes.borrow_mut().get_mut(&guid).unwrap().wander_yd = wander_yd;
        self
    }

    fn fighting(self, guid: u64) -> Self {
        self.engaged.borrow_mut().insert(guid);
        self
    }

    fn mid_leg(self, guid: u64, leg_ends_ms: u32) -> Self {
        self.creatures
            .borrow_mut()
            .get_mut(&guid)
            .unwrap()
            .leg_ends_ms = leg_ends_ms;
        self
    }

    fn rolls(self, rolls: impl IntoIterator<Item = u32>) -> Self {
        *self.rolls.borrow_mut() = rolls.into_iter().collect();
        self
    }

    fn ground(self, z: f32) -> Self {
        self.ground.set(Some(z));
        self
    }

    fn detour(self, guid: u64, corner: (f32, f32)) -> Self {
        self.detours.borrow_mut().insert(guid, corner);
        self
    }

    fn advance_clock(&self, micros: u64) {
        self.now_micros.set(self.now_micros.get() + micros);
    }

    fn flying(
        self,
        guid: u64,
        start: Point,
        dest: Point,
        started_micros: u64,
        dur_ms: u32,
    ) -> Self {
        let partition = self
            .creatures
            .borrow()
            .get(&guid)
            .map(|creature| (creature.map_id, creature.instance_id))
            .unwrap_or((MAP, INSTANCE));
        self.legs.borrow_mut().push(LegInFlight {
            guid,
            start,
            dest,
            started_micros,
            dur_ms,
            run: true,
            map_id: partition.0,
            instance_id: partition.1,
            back_off_from: 0,
            charge_victim: 0,
            walk_speed: lyracore_shared::constants::speeds::WALK,
            inform_point: None,
            final_facing: None,
            mover_gone: !self.creatures.borrow().contains_key(&guid),
            packet_end: None,
            ground_navigation: None,
            waypoints: Vec::new(),
        });
        self
    }

    fn rooted(self, guid: u64) -> Self {
        self.frozen.borrow_mut().insert(guid);
        self
    }

    fn sessile(self, guid: u64) -> Self {
        self.sessile.borrow_mut().insert(guid);
        self
    }

    fn holds_at(self, guid: u64, yards: f32) -> Self {
        self.chase_distances.borrow_mut().insert(guid, yards);
        self
    }

    fn slowed(self, guid: u64) -> Self {
        self.slowed.borrow_mut().insert(guid);
        self
    }

    fn rout_ends_ms(&self, guid: u64) -> u32 {
        self.rout_clock.borrow().get(&guid).copied().unwrap_or(0)
    }

    fn at(&self, guid: u64) -> XCreature {
        self.creatures.borrow()[&guid]
    }

    fn has_leg(&self, guid: u64) -> bool {
        self.legs.borrow().iter().any(|l| l.guid == guid)
    }

    fn effects(&self) -> Vec<MoveEffect> {
        self.effects.borrow().clone()
    }

    fn tick(&self, sense: bool, scope: TickScope) -> TickContext {
        let cadence = if sense {
            TickCadence::Sense
        } else {
            TickCadence::Move
        };
        self.tick_at(cadence, scope)
    }

    fn tick_at(&self, cadence: TickCadence, scope: TickScope) -> TickContext {
        TickContext {
            now_micros: self.now_micros.get(),
            now_ms: (self.now_micros.get() / 1000) as u32,
            tick_secs: crate::creatures::MOVE_TICK_SECS,
            cadence,
            sense_secs: crate::creatures::MOVE_TICK_SECS
                * crate::creatures::SENSE_EVERY_N_TICKS as f32,
            beat: None,
            dozing: false,
            scope,
        }
    }

    fn firing(&self, now_micros: u64, interval_micros: i64, scope: TickScope) -> TickContext {
        self.now_micros.set(now_micros);
        TickContext {
            now_micros,
            now_ms: (now_micros / 1000) as u32,
            tick_secs: crate::creatures::tick_secs_for_interval(interval_micros),
            cadence: TickCadence::for_interval(now_micros as i64, interval_micros),
            sense_secs: crate::creatures::sense_period_secs_for_interval(interval_micros),
            beat: None,
            dozing: false,
            scope,
        }
    }
}

impl MotionSink for Scenario {
    fn path_obstruction(
        &self,
        leg: &LegInFlight,
        now_micros: u64,
        sample: super::LegSample,
    ) -> Option<Point> {
        if leg.waypoints.is_empty() {
            return None;
        }
        let walls = self.walls.borrow();
        leg.first_blocked(now_micros, sample, |from, to| {
            !walls
                .iter()
                .any(|&(a, b)| crosses((from.0, from.1), (to.0, to.1), (a.x, a.y), (b.x, b.y)))
        })
    }
    fn legs_in_flight(&self, scope: &TickScope) -> Vec<LegInFlight> {
        self.legs
            .borrow()
            .iter()
            .filter(|leg| scope.covers(leg.instance_id))
            .cloned()
            .collect()
    }
    fn movement_blocked(&self, guid: u64) -> bool {
        self.cc(guid).1
            || self
                .movement_intent(guid)
                .is_some_and(|intent| intent.immobilized)
    }
    fn movement_suppressed(&self, guid: u64, chasing: bool) -> bool {
        self.cc(guid).2
            || self.movement_intent(guid).is_some_and(|intent| {
                intent.immobilized || (chasing && intent.combat_movement == Some(false))
            })
    }
    // As production `tick::leg_write_due`: a leg writes its creature as it lands or enters a cell.
    fn follow_leg(&mut self, leg: &LegInFlight, sample: super::LegSample, moved_ms: u32) -> bool {
        let (at, landed) = (sample.at, sample.landed);
        let enters_cell = self
            .creatures
            .borrow()
            .get(&leg.guid)
            .is_some_and(|c| spatial::grid_cell(at.x, at.y) != c.grid);
        if landed || enters_cell {
            self.place(
                leg.guid,
                at,
                Some(moved_ms),
                leg.final_facing.and_then(|_| leg.sample_heading(sample)),
            );
        }
        true
    }
    fn halt(&mut self, leg: &LegInFlight, at: Point) {
        let Some(c) = self.place(leg.guid, at, None, None) else {
            return;
        };
        self.record(MoveEffect {
            guid: leg.guid,
            start: at,
            dest: at,
            dur_ms: 0,
            spline_id: self.next_spline_id(leg.guid),
            run: false,
            map_id: leg.map_id,
            instance_id: leg.instance_id,
            grid: c.grid,
            cell: c.cell,
            facing: false,
            facing_angle: 0.0,
        });
        self.park_leg(leg.guid, at, leg.map_id, leg.instance_id);
        if c.wp_target != 0 {
            self.hold_idle(leg.guid, 0);
        }
    }
    fn movement_inform(&mut self, guid: u64, arrival: eventai::MovementInform) -> bool {
        let kind = EventKind::OnMovementInform(arrival);
        if !self
            .eventai_definition(guid)
            .rules
            .iter()
            .any(|rule| rule.event.kind() == kind)
        {
            return false;
        }
        eventai::evaluate(
            self,
            EventAiRequest::Edge(EventContext::empty(
                kind,
                guid,
                self.now_micros.get() / 1000,
            )),
        );
        true
    }
    fn drop_leg(&mut self, guid: u64) {
        self.legs.borrow_mut().retain(|l| l.guid != guid);
    }
}

impl Scenario {
    fn cc(&self, guid: u64) -> (bool, bool, bool) {
        let frozen = self.frozen.borrow().contains(&guid);
        let feared = self.fears.borrow().iter().any(|(unit, _, _)| *unit == guid);
        crate::spell::cc_blocks(frozen, false, feared, false)
    }

    fn is_routing(&self, guid: u64) -> bool {
        let now_ms = (self.now_micros.get() / 1000) as u32;
        rout_window_open(now_ms, self.rout_ends_ms(guid)) && !self.cc(guid).2
    }

    // As production `eventai_on_evade`: select the reset point at the start of the return.
    fn begin_return(&mut self, guid: u64) {
        let reset = self.formation(&guid).and_then(|slot| {
            let leader = self.formations[&guid].0;
            let unit = self.creatures.borrow().get(&leader).copied()?;
            let member = self.at(guid);
            if unit.health == 0
                || (unit.map_id, unit.instance_id) != (member.map_id, member.instance_id)
            {
                return None;
            }
            let at = self.drawn(leader);
            let heading = slot
                .leader
                .and_then(|leg| leg.drawn_heading(self.now_micros.get()))
                .unwrap_or(unit.orientation);
            Some(formation_slot(at, heading, slot.distance, slot.angle))
        });
        let home = reset.map(Home::fixed).or_else(|| self.return_home_of(guid));
        let at = self
            .creatures
            .borrow()
            .get(&guid)
            .map(|c| self.drawn_of(guid, c));
        let (Some(home), Some(at)) = (home, at) else {
            return;
        };
        if !home.accepts(at, 0.389) {
            if let Some(at) = reset {
                self.formation_resets.insert(guid, at);
            }
            self.eventai_returning_home.borrow_mut().insert(guid);
            return;
        }
        eventai::evaluate(
            self,
            EventAiRequest::Edge(EventContext::empty(
                EventKind::OnReachedHome,
                guid,
                self.now_micros.get() / 1_000,
            )),
        );
    }

    /// Where the client draws `guid`: along its moving leg, else at its stored pose `c.at`.
    fn drawn_of(&self, guid: u64, c: &XCreature) -> Point {
        let now = self.now_micros.get();
        self.legs
            .borrow()
            .iter()
            .find(|leg| {
                leg.guid == guid
                    && leg.dur_ms > 0
                    && (leg.map_id, leg.instance_id) == (c.map_id, c.instance_id)
            })
            .map_or(c.at, |leg| leg.rendered_at(now).0)
    }

    fn drawn(&self, guid: u64) -> Point {
        let c = self.at(guid);
        self.drawn_of(guid, &c)
    }

    fn place(
        &self,
        guid: u64,
        at: Point,
        moved_ms: Option<u32>,
        orientation: Option<f32>,
    ) -> Option<XCreature> {
        let mut creatures = self.creatures.borrow_mut();
        let c = creatures.get_mut(&guid)?;
        let (gx, gy) = spatial::grid_cell(at.x, at.y);
        c.at = at;
        c.grid = (gx, gy);
        c.cell = spatial::grid_cell_id(gx, gy);
        if let Some(ms) = moved_ms {
            c.last_move_ms = ms;
        }
        if let Some(rad) = orientation {
            c.orientation = rad;
        }
        Some(*c)
    }

    fn next_spline_id(&self, guid: u64) -> u32 {
        let now_ms = (self.now_micros.get() / 1000) as u32;
        self.last_carrier
            .borrow()
            .get(&guid)
            .map_or(now_ms, |(_, previous)| {
                crate::creatures::leg::next_spline_id(now_ms, previous.spline_id)
            })
    }

    fn record(&self, effect: MoveEffect) {
        let now = self.now_micros.get();
        if let Some((wrote_at, first)) = self.last_carrier.borrow().get(&effect.guid) {
            assert!(
                *wrote_at != now,
                "guid {} wrote two carrier rows in one firing: {first:?} then {effect:?}",
                effect.guid
            );
        }
        self.last_carrier
            .borrow_mut()
            .insert(effect.guid, (now, effect));
        self.effects.borrow_mut().push(effect);
    }

    fn park_leg(&self, guid: u64, at: Point, map_id: u32, instance_id: u64) {
        let mut legs = self.legs.borrow_mut();
        legs.retain(|l| l.guid != guid);
        legs.push(LegInFlight {
            guid,
            start: at,
            dest: at,
            started_micros: self.now_micros.get(),
            dur_ms: 0,
            run: false,
            map_id,
            instance_id,
            back_off_from: 0,
            charge_victim: 0,
            walk_speed: lyracore_shared::constants::speeds::WALK,
            inform_point: None,
            final_facing: None,
            mover_gone: false,
            packet_end: None,
            ground_navigation: None,
            waypoints: Vec::new(),
        });
    }

    fn unit(&self, guid: u64) -> Option<(Point, u32)> {
        if let Some(c) = self.creatures.borrow().get(&guid) {
            return Some((self.drawn_of(guid, c), self.leg_flags(guid)));
        }
        let flags = self.player_move_flags.borrow().get(&guid).copied();
        self.players
            .borrow()
            .iter()
            .find(|p| p.guid == guid)
            .map(|p| (p.at, flags.unwrap_or(0)))
    }

    fn pet_owner(&self, guid: u64) -> Option<PetOwner> {
        let (at, map_id, instance_id) = self
            .players
            .borrow()
            .iter()
            .find(|p| p.guid == guid && !p.dead)
            .map(|p| (p.at, p.map_id, p.instance_id))
            .or_else(|| {
                self.creatures
                    .borrow()
                    .get(&guid)
                    .filter(|_| !self.corpses.borrow().contains(&guid))
                    .map(|c| (self.drawn_of(guid, c), c.map_id, c.instance_id))
            })?;
        let combat_target = self
            .fights
            .borrow()
            .iter()
            .find(|f| f.attacker == guid)
            .map(|f| f.victim)
            .unwrap_or(0);
        Some(PetOwner {
            follow_at: at,
            deck_radius: None,
            orientation: 0.0,
            combined_radii: 1.0,
            either_moving: false,
            guid,
            at,
            map_id,
            instance_id,
            combat_target,
        })
    }

    fn snapshot(&self) -> Vec<(u64, Point)> {
        let mut seen: Vec<(u64, Point)> = self
            .creatures
            .borrow()
            .iter()
            .map(|(guid, c)| (*guid, c.at))
            .collect();
        seen.sort_by_key(|(guid, _)| *guid);
        seen
    }
}

fn native_test_rule(rule: Rule) -> EventAiRule {
    let event = match rule.event {
        EventKind::OnAggro => EventCondition::OnAggro,
        EventKind::TimedInCombat => EventCondition::TimedInCombat(TimeWindow {
            min_ms: rule.event_params[0],
            max_ms: rule.event_params[1],
        }),
        EventKind::CreatureHp => EventCondition::CreatureHealth(CreatureHealthCondition {
            min_pct: rule.event_params[0] as u8,
            max_pct: rule.event_params[1] as u8,
            allow_out_of_combat: false,
        }),
        EventKind::OnDeath => EventCondition::OnDeath(DeathCondition {
            predicate: EventPredicate::Always,
        }),
        EventKind::TargetRange => EventCondition::TargetRange(TargetRangeCondition {
            min_yd: rule.event_params[0],
            max_yd: rule.event_params[1],
        }),
        EventKind::OnSpawn => EventCondition::OnSpawn(SpawnCondition::Always),
        EventKind::FriendlyHpDeficit => {
            EventCondition::FriendlyHealthDeficit(FriendlyHealthDeficitCondition {
                missing_health: rule.event_params[0],
                radius_yd: rule.event_params[1],
                percent: false,
            })
        }
        _ => unreachable!("the retired flat fixture cannot produce this event kind"),
    };
    EventAiRule {
        source_rule_id: rule.id,
        event,
        chance_pct: rule.chance_pct,
        allowed_phases: PhaseSet {
            bits: rule.allowed_phase_mask,
        },
        recurrence: match rule.repeat {
            RepeatPolicy::Once => RecurrencePolicy::Once,
            RepeatPolicy::Repeat => RecurrencePolicy::Repeat(TimeWindow {
                min_ms: rule.event_params[2],
                max_ms: rule.event_params[3],
            }),
        },
        selection: if rule.source_policy.contains(SOURCE_FLAG_RANDOM_ACTION) {
            InstructionSelection::RandomOne
        } else {
            InstructionSelection::All
        },
        execution: if rule.source_policy.contains(SOURCE_FLAG_COMBAT_ACTION) {
            ExecutionPolicy::CombatAction
        } else {
            ExecutionPolicy::Ordinary
        },
        posture: PostureAdmission::Any,
        instructions: rule.actions.iter().map(native_test_instruction).collect(),
    }
}

fn native_test_instruction(action: &RuleAction) -> CreatureInstruction {
    let target = match action.target {
        TargetPolicy::Current => InstructionTarget::CurrentOpponent,
        TargetPolicy::SelfActor => InstructionTarget::SelfActor,
        TargetPolicy::TopThreat => InstructionTarget::HighestThreat,
        TargetPolicy::SecondThreat => InstructionTarget::SecondThreat,
        TargetPolicy::RandomThreat => InstructionTarget::RandomThreat,
        TargetPolicy::Invoker => InstructionTarget::Invoker,
        TargetPolicy::EventTarget => InstructionTarget::EventSubject,
        TargetPolicy::TopThreatPlayer => InstructionTarget::HighestThreatCharacter,
        TargetPolicy::RandomThreatPlayer => InstructionTarget::RandomThreatCharacter,
        TargetPolicy::NearestArea => InstructionTarget::EligibleCasterArea,
        TargetPolicy::FarthestHostile => InstructionTarget::FarthestHostile,
        TargetPolicy::Beneficiary => InstructionTarget::Beneficiary,
        TargetPolicy::AiSender => InstructionTarget::AiSender,
        TargetPolicy::Spawner => InstructionTarget::Spawner,
        TargetPolicy::NoExplicit => InstructionTarget::NoExplicitSpellTarget,
    };
    match action.kind {
        ActionKind::Say | ActionKind::Yell => CreatureInstruction::Speak(SpeakInstruction {
            mode: if action.kind == ActionKind::Yell {
                SpeechMode::Yell
            } else {
                SpeechMode::Say
            },
            broadcast_ids: action.params.into_iter().filter(|id| *id != 0).collect(),
            legacy_text: action.legacy_text.clone(),
            target,
        }),
        ActionKind::Cast => CreatureInstruction::Cast(CastInstruction {
            spell_id: action.params[0],
            target,
            interrupt_previous: action.cast_options.contains(CAST_INTERRUPT_PREVIOUS),
            start_mode: if action.cast_options.contains(CAST_TRIGGERED) {
                SpellStartMode::Triggered
            } else {
                SpellStartMode::Direct
            },
            caster_role: SpellCasterRole::Actor,
            target_role: SpellTargetRole::Selected,
            aura_absent: action.cast_options.contains(CAST_AURA_ABSENT),
            character_only: action.cast_options.contains(CAST_PLAYER_ONLY),
            target_must_be_casting: action.cast_options.contains(CAST_TARGET_CASTING),
            main_spell: false,
            distance_after_start: false,
        }),
        ActionKind::Emote => CreatureInstruction::Emote(EmoteInstruction {
            emote_id: action.params[0],
            target,
        }),
        ActionKind::FleeForAssist => CreatureInstruction::FleeForAssist,
        ActionKind::CallForHelp => CreatureInstruction::CallForHelp(CallForHelpInstruction {
            radius_yd: action.params[0],
        }),
        ActionKind::SetPhase => CreatureInstruction::SetPhase(SetPhaseInstruction {
            phase: action.params[0] as u8,
        }),
        ActionKind::Summon => CreatureInstruction::Summon(SummonInstruction {
            creature_entry: action.params[0],
            summon_location_id: action.params[2],
            target,
        }),
        ActionKind::SetRangedPosture => {
            CreatureInstruction::SetRangedPosture(RangedPostureInstruction {
                distance_yd: action.params[0],
                angle_degrees: action.params[1] as i32,
            })
        }
    }
}

impl CreatureWorld for Scenario {
    fn awake_creatures(&self, _scope: &TickScope, _sense: bool) -> TickSweep {
        *self.seen_by_sweep.borrow_mut() = self.snapshot();
        let awake = self.awake.borrow();
        TickSweep {
            active: awake.active.guids().into_iter().collect(),
            pets: awake.pets.clone(),
            in_combat: awake.in_combat.clone(),
        }
    }
    fn run_due_world_maintenance(&mut self) -> Vec<(&'static str, u64)> {
        self.maintenance_runs.set(self.maintenance_runs.get() + 1);
        let summons = self.reap_eventai_summons();
        if summons == 0 {
            Vec::new()
        } else {
            vec![("eventai_summon_expiry*", summons)]
        }
    }
    fn evaluate_eventai(&mut self, request: EventAiRequest<'_>) -> u64 {
        eventai::evaluate(self, request)
    }
    fn run_package_passes(&mut self) {
        self.package_runs.set(self.package_runs.get() + 1);
    }
}

impl EventAiWorld for Scenario {
    fn eventai_now_ms(&self) -> u64 {
        self.now_micros.get() / 1000
    }

    fn eventai_fights(&self, scope: &TickScope) -> Vec<EngagedFight> {
        self.fights
            .borrow()
            .iter()
            .filter(|fight| {
                self.creatures
                    .borrow()
                    .get(&fight.attacker)
                    .is_some_and(|creature| scope.covers(creature.instance_id))
            })
            .map(|fight| EngagedFight {
                creature_guid: fight.attacker,
                victim_guid: fight.victim,
            })
            .collect()
    }

    fn eventai_cycle_actors(&self, scope: &TickScope, active: &Awake) -> Vec<CycleActor> {
        let mut actors = BTreeMap::new();
        for guid in active.guids() {
            let Some(creature) = self.creatures.borrow().get(&guid).copied() else {
                continue;
            };
            if !scope.covers(creature.instance_id) || self.corpses.borrow().contains(&guid) {
                continue;
            }
            let target = self
                .fights
                .borrow()
                .iter()
                .find(|fight| fight.attacker == guid)
                .map(|fight| fight.victim);
            actors.insert(
                guid,
                CycleActor {
                    creature_guid: guid,
                    current_target_guid: target,
                    engaged: target.is_some(),
                },
            );
        }
        for fight in self.eventai_fights(scope) {
            actors.entry(fight.creature_guid).or_insert(CycleActor {
                creature_guid: fight.creature_guid,
                current_target_guid: Some(fight.victim_guid),
                engaged: true,
            });
        }
        actors.into_values().collect()
    }

    fn eventai_bounding_radius(&self, guid: u64) -> Option<f32> {
        self.eventai_unit(guid).map(|_| 0.5)
    }

    fn eventai_unit(&self, guid: u64) -> Option<EventAiUnit> {
        if let Some(c) = self.creatures.borrow().get(&guid) {
            let at = self.drawn_of(guid, c);
            return Some(EventAiUnit {
                guid,
                entry: c.entry,
                x: at.x,
                y: at.y,
                z: at.z,
                map_id: c.map_id,
                instance_id: c.instance_id,
                zone_id: 0,
                health: c.health,
                max_health: c.max_health,
                power: c.power,
                max_power: c.max_power,
                power_type: lyracore_shared::packing::power_type::MANA,
                level: c.level,
                faction_template: c.faction_template,
                dead: self.corpses.borrow().contains(&guid),
                is_player: false,
                orientation: c.orientation,
                owner_guid: self.pet_owners.borrow().get(&guid).copied().unwrap_or(0),
            });
        }
        self.players
            .borrow()
            .iter()
            .find(|p| p.guid == guid)
            .map(|p| EventAiUnit {
                guid,
                entry: 0,
                x: p.at.x,
                y: p.at.y,
                z: p.at.z,
                map_id: p.map_id,
                instance_id: p.instance_id,
                zone_id: 0,
                health: self
                    .eventai_player_health
                    .borrow()
                    .get(&guid)
                    .map_or(1, |vitals| vitals.0),
                max_health: self
                    .eventai_player_health
                    .borrow()
                    .get(&guid)
                    .map_or(1, |vitals| vitals.1),
                power: 100,
                max_power: 100,
                power_type: lyracore_shared::packing::power_type::MANA,
                level: p.level,
                faction_template: p.faction_template,
                dead: p.dead,
                is_player: true,
                orientation: 0.0,
                owner_guid: 0,
            })
    }

    fn eventai_spawner_guid(&self, creature_guid: u64) -> Option<u64> {
        self.eventai_summon_expiry
            .borrow()
            .get(&creature_guid)
            .map(|expiry| expiry.summoner_guid)
    }

    fn eventai_units_near(&self, center: &EventAiUnit, _radius_yd: f32) -> Vec<EventAiUnit> {
        let mut guids: Vec<u64> = self.creatures.borrow().keys().copied().collect();
        guids.extend(self.players.borrow().iter().map(|p| p.guid));
        guids.sort_unstable();
        guids
            .into_iter()
            .filter_map(|guid| self.eventai_unit(guid))
            .filter(|unit| {
                !unit.dead && unit.map_id == center.map_id && unit.instance_id == center.instance_id
            })
            .collect()
    }

    fn eventai_players_near(&self, center: &EventAiUnit, _radius_yd: f32) -> Vec<EventAiUnit> {
        self.players
            .borrow()
            .iter()
            .filter(|player| {
                player.map_id == center.map_id && player.instance_id == center.instance_id
            })
            .filter_map(|player| self.eventai_unit(player.guid))
            .collect()
    }

    fn eventai_hostile_references(&self, victim: u64) -> Vec<u64> {
        self.fights
            .borrow()
            .iter()
            .rev()
            .filter(|fight| fight.victim == victim)
            .map(|fight| fight.attacker)
            .collect()
    }

    fn eventai_charmer_and_owner(&self, actor: &EventAiUnit) -> (u64, u64) {
        (
            self.eventai_charmers.get(&actor.guid).copied().unwrap_or(0),
            actor.owner_guid,
        )
    }

    fn eventai_hostile_player(&self, actor: &EventAiUnit, player: &EventAiUnit) -> bool {
        self.eventai_factions_hostile(actor.faction_template, player.faction_template)
    }

    fn eventai_attack_distance(
        &self,
        actor: &EventAiUnit,
        target: &EventAiUnit,
        flags: u32,
    ) -> Option<f32> {
        if self.eventai_factions_friendly(actor.faction_template, target.faction_template) {
            return None;
        }
        let a = self.melee_body(actor.guid)?;
        let b = self.melee_body(target.guid)?;
        let candidate = spell_list::AttackCandidate {
            is_character: target.is_player,
            is_game_master: self
                .players
                .borrow()
                .iter()
                .any(|player| player.guid == target.guid && player.godmode),
            is_totem: self.eventai_totems.contains(&target.guid),
            is_pet: target.owner_guid != 0,
            power_type: target.power_type,
            in_melee_reach: in_melee_reach(&a, &b),
        };
        let distance = ((actor.x - target.x).powi(2)
            + (actor.y - target.y).powi(2)
            + (actor.z - target.z).powi(2))
        .sqrt();
        candidate
            .matches(flags)
            .then_some((distance - a.combat_reach - b.combat_reach).max(0.0))
    }

    fn eventai_selectable(&self, _guid: u64) -> bool {
        true
    }

    fn eventai_threat(&self, creature_guid: u64) -> Vec<(u64, i64)> {
        crate::threat::rank(
            self.threat
                .borrow()
                .iter()
                .filter(|((owner, _), _)| *owner == creature_guid)
                .map(|((_, source), threat)| (*source, *threat))
                .collect(),
        )
    }

    fn eventai_scale_selected_threat(&mut self, operation: crate::threat::ScaleSelectedThreat) {
        let mut threats = self.threat.borrow_mut();
        let key = (operation.creature_guid, operation.source_guid);
        if operation.percent < -100 {
            threats.remove(&key);
        } else if let Some(threat) = threats.get_mut(&key) {
            *threat = crate::threat::threat_after_percent_scale(*threat, operation.percent);
        }
    }

    fn eventai_scale_all_threat(&mut self, operation: crate::threat::ScaleAllThreat) {
        let mut threats = self.threat.borrow_mut();
        if operation.percent < -100 {
            threats.retain(|(owner, _), _| *owner != operation.creature_guid);
            return;
        }
        for ((creature_guid, _), threat) in threats.iter_mut() {
            if *creature_guid == operation.creature_guid {
                *threat = crate::threat::threat_after_percent_scale(*threat, operation.percent);
            }
        }
    }

    fn eventai_has_aura(&self, guid: u64, spell_id: u32) -> bool {
        self.auras.borrow().contains(&(guid, spell_id))
    }

    fn eventai_aura_stacks(&self, guid: u64, spell_id: u32) -> u32 {
        u32::from(self.eventai_has_aura(guid, spell_id))
    }

    fn eventai_is_crowd_controlled(&self, guid: u64, _dispel_type: u32) -> bool {
        self.frozen.borrow().contains(&guid)
            || self.slowed.borrow().contains(&guid)
            || self
                .creatures
                .borrow()
                .get(&guid)
                .is_some_and(|creature| creature.cannot_act)
    }

    fn eventai_is_rooted(&self, guid: u64) -> bool {
        self.frozen.borrow().contains(&guid)
    }

    fn eventai_spell_has_aura(&self, spell_id: u32, aura: u32) -> bool {
        self.eventai_spell_auras
            .get(&spell_id)
            .is_some_and(|auras| auras.contains(&aura))
    }

    fn eventai_is_casting(&self, guid: u64) -> bool {
        self.casting.borrow().contains_key(&guid) || self.channeling.borrow().contains_key(&guid)
    }

    fn eventai_unforced_cast_refused(&self, _caster: u64, _target: u64, spell_id: u32) -> bool {
        self.unforced_refused.borrow().contains(&spell_id)
    }

    fn eventai_factions_friendly(&self, first: u32, second: u32) -> bool {
        first == second
    }

    fn eventai_factions_hostile(&self, first: u32, second: u32) -> bool {
        self.at_war.borrow().contains(&(first, second))
    }

    fn eventai_line_of_sight(&self, first: &EventAiUnit, second: &EventAiUnit) -> bool {
        self.eventai_rays
            .borrow_mut()
            .push((first.guid, second.guid));
        !self.blind.borrow().contains(&(first.guid, second.guid))
    }

    fn eventai_spell_range(&self, spell_id: u32) -> Option<u32> {
        Some(
            self.eventai_spell_ranges
                .borrow()
                .get(&spell_id)
                .copied()
                .unwrap_or(u32::MAX),
        )
    }

    fn eventai_spell_excludes_caster(&self, spell_id: u32) -> bool {
        self.eventai_exclude_caster_spells
            .borrow()
            .contains(&spell_id)
    }

    fn eventai_is_engaged(&self, guid: u64) -> bool {
        self.fights
            .borrow()
            .iter()
            .any(|fight| fight.attacker == guid || fight.victim == guid)
    }

    fn eventai_is_evading(&self, guid: u64) -> bool {
        self.eventai_returning_home.borrow().contains(&guid)
    }

    fn eventai_matches_predicate(&self, guid: u64, predicate: EventPredicate) -> bool {
        match predicate {
            EventPredicate::Always => true,
            EventPredicate::Alliance => self
                .players
                .borrow()
                .iter()
                .any(|player| player.guid == guid),
            EventPredicate::Horde => false,
            EventPredicate::QuestTaken(quest) => self
                .eventai_quests_taken
                .borrow()
                .contains(&(guid, quest.quest_entry)),
            EventPredicate::QuestIncomplete(quest_entry) => self
                .eventai_quests_taken
                .borrow()
                .contains(&(guid, quest_entry)),
            EventPredicate::Map(map_id) => self
                .eventai_unit(guid)
                .is_some_and(|unit| unit.map_id == map_id),
            EventPredicate::GameEventRunning(event_entry) => {
                self.eventai_running_events.borrow().contains(&event_entry)
            }
            EventPredicate::GameEventNotRunning(event_entry) => {
                !self.eventai_running_events.borrow().contains(&event_entry)
            }
            EventPredicate::Condition(_) => false,
        }
    }

    fn eventai_condition_holds(&self, _creature_guid: u64, target: Option<u64>, id: u32) -> bool {
        self.eventai_held_conditions
            .borrow()
            .contains(&(id, target))
    }

    fn eventai_in_zone_or_area(&self, unit: &EventAiUnit, zone_or_area_id: u32) -> bool {
        unit.zone_id == zone_or_area_id
            || self.eventai_areas.borrow().get(&unit.guid) == Some(&zone_or_area_id)
    }

    fn eventai_combat_action_ready(&self, guid: u64) -> bool {
        self.creatures
            .borrow()
            .get(&guid)
            .is_some_and(|creature| !creature.cannot_act)
            && !self.eventai_is_casting(guid)
            && !self.is_routing(guid)
    }

    fn eventai_rout_ends_ms(&self, creature_guid: u64) -> Option<u32> {
        self.fights
            .borrow()
            .iter()
            .any(|fight| fight.attacker == creature_guid)
            .then(|| self.rout_ends_ms(creature_guid))
    }

    fn eventai_broadcast(&self, id: u32, _speaker_guid: u64) -> Option<BroadcastLine> {
        self.eventai_text
            .borrow()
            .get(&id)
            .map(|(text, chat_type, language, emote)| BroadcastLine {
                text: text.clone(),
                chat_type: *chat_type,
                language: *language as u8,
                emote: *emote,
                sound: self
                    .eventai_text_sounds
                    .borrow()
                    .get(&id)
                    .copied()
                    .unwrap_or(0),
            })
    }

    fn eventai_summon_location(&self, id: u32) -> Option<SummonLocation> {
        self.eventai_summons
            .borrow()
            .get(&id)
            .map(|summon| SummonLocation {
                x: summon.at.x,
                y: summon.at.y,
                z: summon.at.z,
                orientation: summon.orientation,
                lifetime_ms: summon.lifetime_ms,
                despawn: crate::creatures::eventai::mobility::SummonDespawn::TimedOrCorpse,
            })
    }

    fn eventai_summon_template_exists(&self, entry: u32) -> bool {
        self.eventai_templates.borrow().contains(&entry)
    }

    fn eventai_definition(&self, creature_guid: u64) -> std::rc::Rc<EventAiDefinition> {
        let Some(creature) = self.creatures.borrow().get(&creature_guid).copied() else {
            return std::rc::Rc::new(EventAiDefinition::empty(creature_guid));
        };
        let ai_entry = self
            .original_ai_entries
            .borrow()
            .get(&creature_guid)
            .copied()
            .unwrap_or(creature.entry);
        let mut definitions: Vec<EventAiDefinition> = self
            .eventai_definitions
            .borrow()
            .iter()
            .filter(|definition| {
                definition.subject == EventAiSubject::Entry(ai_entry)
                    || definition.subject == EventAiSubject::Guid(creature_guid)
            })
            .cloned()
            .collect();
        definitions.extend(self.legacy_eventai_definitions(ai_entry, creature_guid));
        std::rc::Rc::new(EventAiDefinition::compose(creature_guid, definitions))
    }

    fn eventai_creature_state(&self, creature_guid: u64) -> CreatureState {
        self.eventai_creature_state
            .borrow()
            .get(&creature_guid)
            .copied()
            .unwrap_or_default()
    }

    fn adopt_eventai_revision(
        &mut self,
        creature_guid: u64,
        revision: DefinitionRevision,
    ) -> CreatureState {
        self.eventai_presentation
            .borrow_mut()
            .retain(|(guid, _, _, _)| *guid != creature_guid);
        self.eventai_rule_state.borrow_mut().remove(&creature_guid);
        self.eventai_lethal_floors
            .borrow_mut()
            .retain(|guid, (owner, _)| *guid != creature_guid || *owner == revision);
        self.eventai_movement.borrow_mut().remove(&creature_guid);
        let mut states = self.eventai_creature_state.borrow_mut();
        let state = states.entry(creature_guid).or_default();
        state.phase = 0;
        state.ranged_distance = 0.0;
        state.ranged_angle = 0.0;
        state.ranged_posture_active = false;
        state.definition_revision = revision;
        *state
    }

    fn set_eventai_phase(&mut self, creature_guid: u64, phase: u8) {
        self.eventai_creature_state
            .borrow_mut()
            .entry(creature_guid)
            .or_default()
            .phase = phase;
    }

    fn eventai_appearance(
        &mut self,
        source: u64,
        selected: u64,
        condition: u32,
        step: eventai::relay::DirectAppearance,
    ) -> bool {
        use eventai::relay::{AppearanceAction, RelaySubject};
        let resolve = |subject| match subject {
            RelaySubject::Source => Some(source),
            RelaySubject::Selected | RelaySubject::OptionalSelected => Some(selected),
            _ => None,
        };
        let (Some(actor), Some(target)) = (
            resolve(step.participants.source),
            resolve(step.participants.target),
        ) else {
            return false;
        };
        if condition != 0
            && !self.eventai_condition_holds(actor, (target != 0).then_some(target), condition)
        {
            return false;
        }
        let Some(unit) = step
            .action
            .unit(actor, target, |guid| self.eventai_unit(guid))
        else {
            return false;
        };
        let guid = unit.guid;
        let instruction = match step.action {
            AppearanceAction::Equipment(change) => {
                CreaturePresentationInstruction::SetEquipment(change)
            }
            AppearanceAction::Display(change) => {
                CreaturePresentationInstruction::ScriptDisplay(change)
            }
        };
        let state = self.eventai_creature_state(guid);
        self.apply_eventai_presentation(
            guid,
            state.lifecycle_id,
            state.definition_revision,
            instruction,
        )
    }

    fn apply_eventai_presentation(
        &mut self,
        creature_guid: u64,
        lifecycle_id: u64,
        revision: DefinitionRevision,
        instruction: CreaturePresentationInstruction,
    ) -> bool {
        let Some(unit) = self.eventai_unit(creature_guid) else {
            return false;
        };
        let allowed = match instruction {
            CreaturePresentationInstruction::SetEquipment(_) => !unit.is_player,
            CreaturePresentationInstruction::ScriptDisplay(change) => {
                !unit.dead || change.action != eventai::ScriptDisplayAction::Morph
            }
            _ => !unit.dead && !unit.is_player && unit.owner_guid == 0,
        };
        if !allowed {
            return false;
        }
        self.eventai_presentation.borrow_mut().push((
            creature_guid,
            lifecycle_id,
            revision,
            instruction,
        ));
        true
    }

    fn eventai_rule_state(&self, creature_guid: u64, rule_id: u64) -> Option<RuleState> {
        self.eventai_rule_state
            .borrow()
            .get(&creature_guid)
            .and_then(|rules| rules.get(&rule_id))
            .copied()
    }

    fn put_eventai_rule_state(&mut self, creature_guid: u64, rule_id: u64, state: RuleState) {
        if !self.creatures.borrow().contains_key(&creature_guid) {
            return;
        }
        self.eventai_rule_state
            .borrow_mut()
            .entry(creature_guid)
            .or_default()
            .insert(rule_id, state);
    }

    fn delete_eventai_rule_state(&mut self, creature_guid: u64, rule_id: u64) {
        let mut state = self.eventai_rule_state.borrow_mut();
        if let Some(rules) = state.get_mut(&creature_guid) {
            rules.remove(&rule_id);
            if rules.is_empty() {
                state.remove(&creature_guid);
            }
        }
    }

    fn reap_eventai_rule_state(
        &mut self,
        creature_guid: u64,
        definition: &eventai::EventAiDefinition,
    ) {
        let mut state = self.eventai_rule_state.borrow_mut();
        if let Some(rules) = state.get_mut(&creature_guid) {
            rules.retain(|&rule_id, _| definition.has_rule(rule_id));
            if rules.is_empty() {
                state.remove(&creature_guid);
            }
        }
    }

    fn eventai_roll(&self) -> u32 {
        self.rolls
            .borrow_mut()
            .pop_front()
            .expect("the scenario ran out of EventAI random rolls")
    }

    fn eventai_deliver_line(
        &mut self,
        speaker_guid: u64,
        target_guid: u64,
        chat_type: u8,
        _language: u8,
        message: String,
        _broadcast_id: Option<u32>,
    ) -> bool {
        if self.corpses.borrow().contains(&speaker_guid) {
            return false;
        }
        let Some(message) = crate::chat::normalized_message(&message) else {
            return false;
        };
        self.eventai_speech
            .borrow_mut()
            .push((speaker_guid, chat_type, message));
        self.eventai_speech_targets
            .borrow_mut()
            .push((speaker_guid, target_guid));
        true
    }

    fn eventai_script_taxi(&mut self, player: u64, path: u32) -> bool {
        self.script_taxis.push((player, path));
        true
    }
    fn eventai_meeting_stone(&mut self, player: u64, area: u32) -> bool {
        self.script_stones.push((player, area));
        true
    }

    fn eventai_change(&mut self, guid: u64, change: eventai::relay::ScriptChange) -> bool {
        if let eventai::relay::ScriptChange::GameEvent(event) = change {
            if event.start {
                self.eventai_running_events.get_mut().insert(event.entry);
            } else {
                self.eventai_running_events.get_mut().remove(&event.entry);
            }
        }
        self.script_changes.push((guid, change));
        true
    }

    fn eventai_create_item(&mut self, player: u64, item: eventai::relay::ScriptItem) {
        self.script_items.push((player, item));
    }

    fn eventai_play_sound(
        &mut self,
        source: u64,
        id: u32,
        playback: eventai::SoundPlayback,
    ) -> bool {
        self.script_sounds.borrow_mut().push((source, id, playback));
        true
    }

    fn eventai_deliver_sound(&mut self, source_guid: u64, sound_id: u32, chat_type: u8) {
        self.eventai_sounds
            .borrow_mut()
            .push((source_guid, sound_id, chat_type));
    }

    fn eventai_targeted_emote(
        &mut self,
        source_guid: u64,
        emote_id: u32,
        target_guid: u64,
    ) -> bool {
        self.targeted_emotes
            .push((source_guid, emote_id, target_guid));
        true
    }

    fn eventai_deliver_emote(&mut self, source_guid: u64, emote_id: u32, target_guid: u64) -> bool {
        self.eventai_emotes
            .borrow_mut()
            .push((source_guid, 0, emote_id, target_guid));
        true
    }

    fn eventai_start_spell(
        &mut self,
        caster: &EventAiUnit,
        spell_id: u32,
        mode: SpellStartMode,
        target: SpellCastTarget,
        interrupt_previous: bool,
        admission: SpellCasterAdmission,
    ) -> bool {
        if self.not_ready.borrow().contains(&spell_id) {
            return false;
        }
        if interrupt_previous {
            self.casting.borrow_mut().remove(&caster.guid);
            self.channeling.borrow_mut().remove(&caster.guid);
        }
        self.eventai_spell_starts
            .borrow_mut()
            .push((mode, target, interrupt_previous, admission));
        let target_guid = match target {
            SpellCastTarget::Unit(guid) => guid,
            SpellCastTarget::None | SpellCastTarget::CasterArea => 0,
        };
        self.casts
            .borrow_mut()
            .push((caster.guid, spell_id, target_guid));
        true
    }

    fn eventai_credit_quest(
        &mut self,
        _request: EventAiQuestCredit,
        _credit_context: EventAiQuestCreditContext,
    ) -> QuestCreditOutcome {
        let outcome = self
            .eventai_quest_credit_outcomes
            .borrow_mut()
            .pop_front()
            .unwrap_or(QuestCreditOutcome::Applied);
        self.eventai_quest_credit_results.borrow_mut().push(outcome);
        outcome
    }

    fn stamp_eventai_rout(&mut self, creature_guid: u64, ends_ms: u32) {
        if self.has_leg(creature_guid) && !self.cc(creature_guid).2 {
            self.teleport(creature_guid, self.drawn(creature_guid));
        }
        self.rout_resume.remove(&creature_guid);
        self.rout_clock.borrow_mut().insert(creature_guid, ends_ms);
    }

    fn set_eventai_ranged_posture(&mut self, creature_guid: u64, distance_yd: f32, angle_rad: f32) {
        let mut states = self.eventai_creature_state.borrow_mut();
        let state = states.entry(creature_guid).or_default();
        state.ranged_distance = distance_yd;
        state.ranged_angle = angle_rad;
        state.ranged_posture_active = true;
    }

    fn eventai_change_npc_flags(&mut self, guid: u64, change: eventai::RelayFlagChange) -> bool {
        let state = self.eventai_creature_state(guid);
        self.apply_eventai_presentation(
            guid,
            state.lifecycle_id,
            state.definition_revision,
            CreaturePresentationInstruction::ModifyNpcFlags(change),
        )
    }

    fn eventai_move_to(&mut self, guid: u64, selected: u64, step: eventai::PointMove) -> bool {
        if step.coordinates.needs_target()
            && step.target == eventai::relay::RelaySubject::Selected
            && selected == 0
        {
            return false;
        }
        if !step.forced && self.movement_blocked(guid) {
            return false;
        }
        self.eventai_moves.push((guid, step));
        true
    }

    fn apply_eventai_movement(&mut self, creature_guid: u64, operation: MovementOperation) -> bool {
        let Some(creature) = self.creatures.borrow().get(&creature_guid).copied() else {
            return false;
        };
        if matches!(operation, MovementOperation::SetCombatMovement(_))
            && self.eventai_is_casting(creature_guid)
        {
            return false;
        }
        match operation {
            MovementOperation::SetRangedMode(ranged) => {
                if !self.authored_combat(creature_guid).main_spell_posture {
                    return false;
                }
                let distance = if ranged.mode == RangedMode::None {
                    0.0
                } else {
                    ranged.distance_yd as f32
                };
                self.set_eventai_ranged_posture(creature_guid, distance, 0.0);
                return true;
            }
            MovementOperation::Evade(evade) => {
                self.fights
                    .borrow_mut()
                    .retain(|fight| fight.attacker != creature_guid);
                self.engaged.borrow_mut().remove(&creature_guid);
                if !evade.combat_only {
                    self.begin_return(creature_guid);
                }
                return true;
            }
            _ => {}
        }

        let current = self.movement_intent(creature_guid).unwrap_or_default();
        let mut intent = current;
        intent.creature_entry = creature.entry;
        intent.map_id = creature.map_id;
        intent.instance_id = creature.instance_id;
        match operation {
            MovementOperation::PushIdle(_) | MovementOperation::PushWaypoints(_) => {
                intent.bottom.get_or_insert(ScenarioIdle {
                    idle: current.idle,
                    anchor: current.anchor,
                    repeat: current.script_repeat,
                    cursor: creature.wp_target,
                });
            }
            MovementOperation::ReplaceIdle(_) | MovementOperation::StartWaypoints(_) => {
                intent.bottom = None
            }
            _ => {}
        }
        match operation {
            MovementOperation::SetHome(home) => {
                let at = self.drawn(creature_guid);
                let pose = home.resolve([at.x, at.y, at.z, creature.orientation]);
                intent.home = pose.map(|h| h.point());
                intent.home_facing = pose.map(|h| f32::from_bits(h.facing));
            }
            MovementOperation::ReplaceIdle(idle)
            | MovementOperation::PushIdle(idle)
            | MovementOperation::SetDefault(eventai::DefaultMovement { idle, .. }) => {
                if let IdleMovementIntent::Patrol(patrol) = idle {
                    let exists = if patrol.path_id == 0 {
                        self.routes.borrow().contains_key(&creature_guid)
                    } else {
                        self.eventai_paths.borrow().contains_key(&(
                            creature.entry,
                            creature.map_id,
                            patrol.path_id,
                        ))
                    };
                    if !exists && matches!(operation, MovementOperation::ReplaceIdle(_)) {
                        return false;
                    }
                }
                if let MovementOperation::SetDefault(default) = operation {
                    intent.default_idle = Some(idle);
                    if let IdleMovementIntent::RandomAroundHomePosition(random) = idle {
                        intent.default_wander_yd = Some(random.radius_yd);
                    }
                    let same = current.idle.is_some_and(|active| {
                        std::mem::discriminant(&active) == std::mem::discriminant(&idle)
                    });
                    if !self.returning_home(creature_guid)
                        && current.idle.is_some()
                        && (!same || !default.always_replace)
                    {
                        intent.bottom = (!same).then_some(ScenarioIdle {
                            idle: Some(idle),
                            anchor: None,
                            repeat: None,
                            cursor: 0,
                        });
                        self.eventai_movement
                            .borrow_mut()
                            .insert(creature_guid, intent);
                        return true;
                    }
                    intent.bottom = None;
                }
                intent.script_repeat = None;
                intent.idle = Some(idle);
                intent.anchor = matches!(idle, IdleMovementIntent::RandomAroundCurrentPosition(_))
                    .then(|| self.drawn(creature_guid));
                intent.patrol_paused = false;
            }
            MovementOperation::StartWaypoints(start) | MovementOperation::PushWaypoints(start) => {
                let routes = self.routes.borrow();
                let route = routes
                    .get(&creature_guid)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let Some((_, _, cursor)) = eventai::movement::script_start(
                    start.origin,
                    start.guid,
                    start.entry,
                    start.point,
                    |_, _| route.iter().map(|wp| (wp.source_point, wp.id)),
                ) else {
                    intent.idle = Some(IdleMovementIntent::Stationary);
                    intent.script_repeat = None;
                    self.eventai_movement
                        .borrow_mut()
                        .insert(creature_guid, intent);
                    return true;
                };
                let mut creatures = self.creatures.borrow_mut();
                let actor = creatures.get_mut(&creature_guid).unwrap();
                actor.wp_target = cursor;
                actor.leg_ends_ms =
                    ((self.now_micros.get() / 1000) as u32).wrapping_add(start.delay_ms);
                self.patrols.borrow_mut().remove(&creature_guid);
                intent.idle = Some(IdleMovementIntent::Patrol(eventai::PatrolIntent {
                    path_id: 0,
                }));
                intent.script_repeat = Some(start.repeat);
                intent.patrol_paused = false;
            }
            MovementOperation::SetPatrolPaused(pause) => {
                if !matches!(intent.idle, Some(IdleMovementIntent::Patrol(_))) {
                    return false;
                }
                intent.patrol_paused = pause.paused;
            }
            MovementOperation::SetCombatMovement(switch) => {
                if intent.combat_movement.unwrap_or(true) == switch.enabled {
                    return false;
                }
                intent.combat_movement = Some(switch.enabled);
            }
            MovementOperation::SetWalking(mode) => intent.walking = Some(mode),
            MovementOperation::SetImmobilized(immobilized) => {
                intent.immobilized = immobilized.enabled;
                intent.immobilized_combat_only = immobilized.enabled && immobilized.combat_only;
            }
            MovementOperation::SetFollowMovement(switch) => {
                intent.follow_movement = Some(switch.enabled);
            }
            MovementOperation::Face(target_guid) => {
                let Some(target) = self.creatures.borrow().get(&target_guid).copied() else {
                    return false;
                };
                if target.map_id != creature.map_id || target.instance_id != creature.instance_id {
                    return false;
                }
                intent.facing = Some(ScenarioFacing::Target(target_guid));
            }
            MovementOperation::ResetFacing => intent.facing = Some(ScenarioFacing::Reset),
            MovementOperation::SetRangedMode(_) | MovementOperation::Evade(_) => unreachable!(),
        }
        self.eventai_movement
            .borrow_mut()
            .insert(creature_guid, intent);
        true
    }

    fn eventai_nearest_player(&self, guid: u64, radius: u32) -> Option<u64> {
        let actor = self.eventai_unit(guid)?;
        let at = self.drawn(guid);
        let players = self.players.borrow();
        let candidates = players
            .iter()
            .filter(|player| {
                !player.dead
                    && !player.godmode
                    && player.map_id == actor.map_id
                    && player.instance_id == actor.instance_id
            })
            .map(|player| {
                (
                    dist_sq(at, player.at).sqrt() - player.bounding_radius,
                    player.guid,
                )
            });
        eventai::movement::closest_player(radius as f32 + 0.389, candidates)
    }

    fn eventai_turn(&mut self, guid: u64, angle: f32, only_stopped: bool) -> bool {
        if only_stopped
            && self
                .legs
                .borrow()
                .iter()
                .any(|leg| leg.guid == guid && !leg.rendered_at(self.now_micros.get()).1)
        {
            return true;
        }
        let at = self.drawn(guid);
        PursuitSink::face(self, guid, at, angle);
        true
    }

    fn eventai_chase(
        &mut self,
        guid: u64,
        target: u64,
        motion: eventai::FollowInstruction,
    ) -> bool {
        if self.eventai_unit(target).is_none() {
            return false;
        }
        self.chases.borrow_mut().insert(guid, (target, motion));
        true
    }

    fn eventai_move_home(&mut self, guid: u64) -> bool {
        if let Some(intent) = self.eventai_movement.borrow_mut().get_mut(&guid) {
            if let Some(ScenarioIdle {
                idle,
                anchor,
                repeat,
                cursor,
            }) = intent.bottom.take()
            {
                intent.idle = idle;
                intent.anchor = anchor;
                intent.script_repeat = repeat;
                self.creatures
                    .borrow_mut()
                    .get_mut(&guid)
                    .unwrap()
                    .wp_target = cursor;
            }
        }
        self.begin_return(guid);
        true
    }

    fn eventai_distance_from(&mut self, guid: u64, target: u64, yards: f32) -> bool {
        if self.movement_suppressed(guid, false) || self.sessile.borrow().contains(&guid) {
            return false;
        }
        let Some(victim) = self.eventai_unit(target) else {
            return false;
        };
        let from = self.drawn(guid);
        let to = crate::creatures::leg::distancing_point(
            (from.x, from.y),
            (victim.x, victim.y),
            yards + 0.389,
        );
        let Some((x, y, dur_ms)) = leg_toward((from.x, from.y), to, self.speed_of(guid, Gait::Run))
        else {
            return false;
        };
        self.commit_leg(
            guid,
            Leg {
                to: (x, y),
                z_fallback: from.z,
                dur_ms,
                gait: Gait::Run,
                hold_until_landed: true,
            },
        );
        self.legs
            .borrow_mut()
            .iter_mut()
            .find(|leg| leg.guid == guid)
            .unwrap()
            .back_off_from = target;
        true
    }

    fn eventai_victim(&self, creature_guid: u64) -> Option<u64> {
        self.fights
            .borrow()
            .iter()
            .find(|fight| fight.attacker == creature_guid)
            .map(|fight| fight.victim)
    }

    fn eventai_call_for_help(&mut self, creature_guid: u64, victim_guid: u64, radius: f32) {
        let caller = self.eventai_unit(creature_guid).unwrap();
        for helper in self.eventai_units_near(&caller, radius) {
            let dx = helper.x - caller.x;
            let dy = helper.y - caller.y;
            let dz = helper.z - caller.z;
            if helper.guid != caller.guid
                && !helper.is_player
                && !helper.dead
                && helper.owner_guid == 0
                && !self.eventai_is_engaged(helper.guid)
                && self.eventai_factions_friendly(caller.faction_template, helper.faction_template)
                && dx * dx + dy * dy + dz * dz <= radius * radius
                && self.eventai_line_of_sight(&caller, &helper)
            {
                EngageSink::engage(self, helper.guid, victim_guid, Pull::Assisted);
            }
        }
    }

    fn eventai_claim_summon_sequence(&mut self, _lifetime_ms: u32) -> u64 {
        let sequence = self.eventai_next_summon.get() + 1;
        self.eventai_next_summon.set(sequence);
        sequence
    }

    fn eventai_release_summon_sequence(&mut self, _sequence: u64) {}

    fn eventai_place_summon(
        &mut self,
        _sequence: u64,
        guid: u64,
        entry: u32,
        location: &SummonLocation,
        summoner: &EventAiUnit,
        _at_contact: bool,
    ) -> bool {
        let at = Point {
            x: location.x,
            y: location.y,
            z: location.z,
        };
        let (grid_x, grid_y) = spatial::grid_cell(at.x, at.y);
        self.creatures.borrow_mut().insert(
            guid,
            XCreature {
                entry,
                at,
                grid: (grid_x, grid_y),
                cell: spatial::grid_cell_id(grid_x, grid_y),
                last_move_ms: 0,
                orientation: location.orientation,
                leg_ends_ms: 0,
                wp_target: 0,
                health: 100,
                max_health: 100,
                power: 0,
                max_power: 0,
                level: 10,
                faction_template: summoner.faction_template,
                map_id: summoner.map_id,
                instance_id: summoner.instance_id,
                guard: false,
                npc_flags: 0,
                pvp_only: false,
                aggro_range: Some(0.),
                detect_range_mod: 0.0,
                cannot_act: false,
            },
        );
        self.eventai_summon_expiry.borrow_mut().insert(
            guid,
            ScenarioSummonExpiry {
                lifetime_ms: location.lifetime_ms,
                remaining_ms: location.lifetime_ms,
                last_checked_ms: self.now_micros.get() / 1_000,
                summoner_guid: summoner.guid,
            },
        );
        eventai::evaluate(
            self,
            EventAiRequest::Edge(EventContext {
                spawner_guid: Some(summoner.guid),
                ..EventContext::empty(EventKind::OnSpawn, guid, self.now_micros.get() / 1_000)
            }),
        );
        if !self.creatures.borrow().contains_key(&guid) {
            return false;
        }
        eventai::evaluate(
            self,
            EventAiRequest::Edge(EventContext {
                invoker_guid: Some(guid),
                creature_entry: Some(entry),
                ..EventContext::empty(
                    EventKind::OnSummoned,
                    summoner.guid,
                    self.now_micros.get() / 1_000,
                )
            }),
        );
        self.creatures.borrow().contains_key(&guid)
    }

    fn eventai_engage_summon(&mut self, summon_guid: u64, target_guid: u64) {
        EngageSink::engage(self, summon_guid, target_guid, Pull::Assisted);
    }

    fn eventai_map_unit(
        &self,
        actor: &EventAiUnit,
        event: u32,
        role: crate::map_event::Participant,
    ) -> Option<u64> {
        use crate::map_event::Participant;
        let same_map = |guid| {
            self.eventai_unit(guid)
                .filter(|unit| unit.map_id == actor.map_id && unit.instance_id == actor.instance_id)
        };
        self.eventai_map_events
            .iter()
            .find_map(|&(source, target, command)| {
                if command.event_id != event {
                    return None;
                }
                let valid = |guid| {
                    same_map(guid).is_some()
                        || self
                            .eventai_object_copies
                            .iter()
                            .any(|(&(instance, _), &local)| {
                                instance == actor.instance_id && local == guid
                            })
                };
                if !valid(source) {
                    return None;
                }
                match role {
                    Participant::Source if command.command == 61 => Some(source),
                    Participant::Target if command.command == 61 => valid(target).then_some(target),
                    Participant::ExtraCreature(entry)
                        if command.command == 63 && same_map(source)?.entry == entry =>
                    {
                        Some(source)
                    }
                    _ => None,
                }
            })
    }

    fn eventai_first_attacker(&self, guid: u64) -> Option<u64> {
        self.fights
            .borrow()
            .iter()
            .filter(|fight| fight.victim == guid)
            .map(|fight| fight.attacker)
            .min()
    }

    fn eventai_valid_attack(
        &self,
        actor: &EventAiUnit,
        target: &EventAiUnit,
        range: Option<f32>,
    ) -> bool {
        self.eventai_factions_hostile(actor.faction_template, target.faction_template)
            && range.is_none_or(|yards| {
                let (x, y, z) = (actor.x - target.x, actor.y - target.y, actor.z - target.z);
                x * x + y * y + z * z < yards * yards
            })
    }

    fn eventai_add_zero_threat(&mut self, creature: u64, target: u64) {
        self.threat
            .borrow_mut()
            .entry((creature, target))
            .or_insert(0);
    }

    fn eventai_start_attack(&mut self, creature_guid: u64, target_guid: u64) -> bool {
        self.formation_resets.remove(&creature_guid);
        self.eventai_returning_home
            .borrow_mut()
            .remove(&creature_guid);
        if let Some(fight) = self
            .fights
            .borrow_mut()
            .iter_mut()
            .find(|fight| fight.attacker == creature_guid)
        {
            fight.victim = target_guid;
            return true;
        }
        EngageSink::engage(self, creature_guid, target_guid, Pull::Noticed);
        true
    }

    fn eventai_combat_stop(&mut self, guid: u64) {
        if !self.in_combat(guid) && !self.eventai_is_engaged(guid) {
            return;
        }
        self.eventai_interrupt_casts(guid, 0, false);
        self.fights
            .borrow_mut()
            .retain(|fight| fight.attacker != guid && fight.victim != guid);
        let edge = EventContext::empty(EventKind::OnLeaveCombat, guid, self.eventai_now_ms());
        eventai::evaluate(self, EventAiRequest::Edge(edge));
        self.threat
            .borrow_mut()
            .retain(|(owner, _), _| *owner != guid);
        self.taunts.borrow_mut().remove(&guid);
        self.engaged.borrow_mut().remove(&guid);
        let phase = self.eventai_creature_state(guid).phase;
        self.leave_combat(guid);
        self.set_eventai_phase(guid, phase);
    }

    fn eventai_follow(
        &mut self,
        guid: u64,
        target: u64,
        follow: eventai::FollowInstruction,
    ) -> bool {
        if self.eventai_unit(target).is_none() {
            return false;
        }
        self.followed.borrow_mut().insert(guid, (target, follow));
        true
    }

    fn eventai_interrupt_casts(&mut self, guid: u64, spell_id: u32, _with_delayed: bool) {
        for slot in [&self.casting, &self.channeling] {
            let mut spells = slot.borrow_mut();
            if spell_id == 0 || spells.get(&guid) == Some(&spell_id) {
                spells.remove(&guid);
            }
        }
    }

    fn eventai_send_script_event(
        &mut self,
        receiver: u64,
        invoker: Option<u64>,
        event: eventai::ScriptEventCondition,
    ) -> bool {
        self.script_events.push((receiver, invoker, event));
        true
    }

    fn eventai_add_aura(&mut self, guid: u64, caster: u64, aura: eventai::ScriptAura) -> bool {
        self.script_auras.push((guid, caster, aura.flags));
        if self.eventai_unit(guid).is_none() {
            return false;
        }
        self.auras.borrow_mut().insert((guid, aura.spell_id));
        true
    }

    fn eventai_remove_aura(&mut self, target_guid: u64, spell_id: u32) -> bool {
        if self.eventai_unit(target_guid).is_none() {
            return false;
        }
        self.auras
            .borrow_mut()
            .retain(|&(guid, spell)| guid != target_guid || (spell_id != 0 && spell_id != spell));
        true
    }

    fn eventai_send_nearby(&mut self, source: u64, send: eventai::NearbyEvent) -> bool {
        self.eventai_objects
            .push((source, CreatureInstruction::SendNearbyEvent(send)));
        true
    }
    fn eventai_respawn(&mut self, source: u64, spawn: u64, even_alive: bool) -> bool {
        let guid = if spawn == 0 { source } else { spawn };
        let Some(actor) = self.eventai_unit(source) else {
            return false;
        };
        let Some(unit) = self.eventai_unit(guid) else {
            return false;
        };
        if unit.is_player
            || unit.map_id != actor.map_id
            || unit.instance_id != actor.instance_id
            || (!unit.dead && !even_alive)
        {
            return false;
        }
        self.corpses.borrow_mut().remove(&guid);
        let mut creatures = self.creatures.borrow_mut();
        let creature = creatures.get_mut(&guid).unwrap();
        creature.health = creature.max_health;
        true
    }

    fn eventai_force_despawn(
        &mut self,
        creature_guid: u64,
        delay_ms: u32,
        _respawn_secs: u32,
    ) -> bool {
        if !self.creatures.borrow().contains_key(&creature_guid) {
            return false;
        }
        self.eventai_forced_despawns
            .borrow_mut()
            .push((creature_guid, delay_ms));
        if delay_ms == 0 {
            self.clear_eventai_summon(creature_guid);
            self.creatures.borrow_mut().remove(&creature_guid);
        }
        true
    }

    fn eventai_throw_ai_event(
        &mut self,
        source_guid: u64,
        invoker_guid: u64,
        kind: eventai::AiEventKind,
        radius_yd: u32,
    ) -> bool {
        if self.eventai_unit(source_guid).is_none() || self.eventai_unit(invoker_guid).is_none() {
            return false;
        }
        self.eventai_ai_events
            .borrow_mut()
            .push((source_guid, invoker_guid, kind, radius_yd));
        true
    }

    fn eventai_set_spell_list(&mut self, creature_guid: u64, list: u32) -> bool {
        if self.eventai_unit(creature_guid).is_none() {
            return false;
        }
        self.eventai_spell_lists.insert(creature_guid, list);
        true
    }
    fn eventai_set_auto_attack(&mut self, creature_guid: u64, enabled: bool) -> bool {
        if self.eventai_unit(creature_guid).is_none() {
            return false;
        }
        self.eventai_auto_attacks
            .borrow_mut()
            .insert(creature_guid, enabled);
        true
    }
    fn eventai_set_sheath(&mut self, creature_guid: u64, state: u8) -> bool {
        if self.eventai_unit(creature_guid).is_none() {
            return false;
        }
        self.eventai_sheaths
            .borrow_mut()
            .insert(creature_guid, state);
        true
    }
    fn eventai_zone_players(&self, creature_guid: u64) -> Vec<(EventAiUnit, Option<u64>)> {
        let Some(creature) = self.eventai_unit(creature_guid) else {
            return Vec::new();
        };
        self.eventai_units_near(&creature, f32::MAX)
            .into_iter()
            .filter(|target| {
                target.is_player
                    && !target.dead
                    && target.map_id == creature.map_id
                    && target.instance_id == creature.instance_id
                    && self.eventai_factions_hostile(
                        creature.faction_template,
                        target.faction_template,
                    )
            })
            .map(|target| {
                let pet = self
                    .pet_owners
                    .borrow()
                    .iter()
                    .find_map(|(&pet, &owner)| (owner == target.guid).then_some(pet))
                    .and_then(|guid| self.eventai_unit(guid))
                    .filter(|pet| {
                        !pet.dead
                            && pet.map_id == creature.map_id
                            && pet.instance_id == creature.instance_id
                    })
                    .map(|pet| pet.guid);
                (target, pet)
            })
            .collect()
    }
    fn eventai_engage_without_threat(&mut self, creature_guid: u64, target_guid: u64) {
        self.threat
            .borrow_mut()
            .entry((creature_guid, target_guid))
            .or_insert(0);
    }
    fn eventai_update_entry(&mut self, creature_guid: u64, entry: u32) -> bool {
        let mut creatures = self.creatures.borrow_mut();
        let Some(actor) = creatures.get_mut(&creature_guid) else {
            return false;
        };
        if actor.entry == entry {
            return true;
        }
        if !self.eventai_templates.borrow().contains(&entry) {
            return false;
        }
        self.original_ai_entries
            .borrow_mut()
            .entry(creature_guid)
            .or_insert(actor.entry);
        actor.entry = entry;
        true
    }

    fn eventai_set_stand_state(&mut self, creature_guid: u64, stand_state: u8) -> bool {
        if self.eventai_unit(creature_guid).is_none() {
            return false;
        }
        self.eventai_stand_states
            .borrow_mut()
            .insert(creature_guid, stand_state);
        true
    }

    fn eventai_set_react_state(&mut self, creature_guid: u64, state: CreatureReactState) -> bool {
        if self.eventai_unit(creature_guid).is_none() {
            return false;
        }
        self.eventai_react_states
            .borrow_mut()
            .insert(creature_guid, state);
        true
    }

    fn eventai_set_command_state(
        &mut self,
        guid: u64,
        state: pet::ScriptPetCommand,
        target: u64,
    ) -> bool {
        if !self.creatures.borrow().contains_key(&guid) {
            return false;
        }
        if self.pet_owners.borrow().contains_key(&guid) {
            self.eventai_pet_orders.borrow_mut().insert(
                guid,
                match state {
                    pet::ScriptPetCommand::Stay => {
                        PetOrder::Stay(self.drawn_of(guid, &self.creatures.borrow()[&guid]))
                    }
                    pet::ScriptPetCommand::Follow => PetOrder::Follow,
                    pet::ScriptPetCommand::Attack => {
                        let owner = self.pet_owners.borrow()[&guid];
                        if target != 0 {
                            self.pet_bars
                                .borrow_mut()
                                .entry(owner)
                                .or_insert((PetOrder::Follow, PetReact::Defensive, 0))
                                .2 = target;
                        }
                        return true;
                    }
                    pet::ScriptPetCommand::Dismiss => {
                        self.creatures.borrow_mut().remove(&guid);
                        self.pet_owners.borrow_mut().remove(&guid);
                        return true;
                    }
                },
            );
        }
        true
    }

    fn eventai_remove_guardians(&mut self, summoner_guid: u64, creature_entry: u32) -> bool {
        if self.eventai_unit(summoner_guid).is_none() {
            return false;
        }
        let mut guardians = self
            .pet_owners
            .borrow()
            .iter()
            .filter(|(_, owner)| **owner == summoner_guid)
            .filter_map(|(guid, _)| {
                self.creatures
                    .borrow()
                    .get(guid)
                    .filter(|creature| creature_entry == 0 || creature.entry == creature_entry)
                    .map(|_| *guid)
            })
            .collect::<Vec<_>>();
        guardians.sort_unstable();
        if creature_entry != 0 {
            guardians.truncate(1);
        }
        for guardian in guardians {
            self.pet_owners.borrow_mut().remove(&guardian);
            self.creatures.borrow_mut().remove(&guardian);
        }
        true
    }

    fn eventai_set_lethal_damage_floor(
        &mut self,
        creature_guid: u64,
        revision: DefinitionRevision,
        threshold: u32,
    ) -> bool {
        if !self.creatures.borrow().contains_key(&creature_guid)
            || self.corpses.borrow().contains(&creature_guid)
        {
            return false;
        }
        if threshold != 0 {
            self.eventai_lethal_floors
                .borrow_mut()
                .insert(creature_guid, (revision, threshold));
        } else {
            self.eventai_lethal_floors
                .borrow_mut()
                .remove(&creature_guid);
        }
        true
    }

    fn eventai_lethal_self_damage(&mut self, guid: u64) -> bool {
        if let Some(&(_, threshold)) = self.eventai_lethal_floors.borrow().get(&guid) {
            let mut creatures = self.creatures.borrow_mut();
            let unit = creatures.get_mut(&guid).unwrap();
            unit.health = unit.health.min(threshold);
            return true;
        }
        self.eventai_force_death(guid)
    }

    fn eventai_force_death(&mut self, creature_guid: u64) -> bool {
        if !self.creatures.borrow().contains_key(&creature_guid)
            || self.corpses.borrow().contains(&creature_guid)
        {
            return false;
        }
        self.eventai_lethal_floors
            .borrow_mut()
            .remove(&creature_guid);
        self.corpses.borrow_mut().insert(creature_guid);
        self.eventai_forced_deaths.borrow_mut().push(creature_guid);
        true
    }

    fn eventai_notify_encounter(
        &mut self,
        source_guid: u64,
        notification: NotifyEncounterInstruction,
    ) -> bool {
        let Some(source) = self.eventai_unit(source_guid) else {
            return false;
        };
        if source.instance_id == 0 || source.map_id != notification.binding.map_id() {
            return false;
        }
        self.eventai_encounter_notifications
            .borrow_mut()
            .push((source_guid, notification));
        true
    }

    fn eventai_set_variable(&mut self, variable: crate::saved_variable::SavedVariable) {
        self.eventai_variables.push(variable);
    }
    fn eventai_summon_object(
        &mut self,
        source: u64,
        summon: crate::gameobject::script::ObjectSummon,
    ) -> bool {
        self.eventai_objects
            .push((source, CreatureInstruction::SummonObject(summon)));
        true
    }

    fn eventai_custom_animation(
        &mut self,
        source: u64,
        anim: crate::gameobject::script::SpawnAnimation,
    ) -> bool {
        self.eventai_objects
            .push((source, CreatureInstruction::CustomAnimation(anim)));
        true
    }
    fn eventai_subject(
        &self,
        actor: u64,
        selected: u64,
        subject: eventai::relay::RelaySubject,
        _choice: u64,
    ) -> Option<u64> {
        use eventai::relay::RelaySubject;
        let unit = self.eventai_unit(actor)?;
        let guid = match subject {
            RelaySubject::CreatureGuid(guid) => guid,
            RelaySubject::GameObjectGuid(spawn) => return self.eventai_object_target(actor, spawn),
            RelaySubject::NearbyCreature(search) => {
                let radius = search.radius_yd as f32;
                let source_radius = self.eventai_bounding_radius(actor)?;
                return self
                    .eventai_units_near(&unit, radius + source_radius)
                    .into_iter()
                    .filter(|candidate| {
                        !candidate.is_player
                            && !candidate.dead
                            && candidate.entry == search.entry
                            && candidate.map_id == unit.map_id
                            && candidate.instance_id == unit.instance_id
                    })
                    .filter_map(|candidate| {
                        let distance = ((candidate.x - unit.x).powi(2)
                            + (candidate.y - unit.y).powi(2)
                            + (candidate.z - unit.z).powi(2))
                        .sqrt();
                        let distance = (distance
                            - source_radius
                            - self.eventai_bounding_radius(candidate.guid)?)
                        .max(0.0);
                        (distance < radius).then_some((distance, candidate.guid))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
                    .map(|(_, guid)| guid);
            }
            RelaySubject::Selected => selected,
            RelaySubject::Source => actor,
            RelaySubject::MapEventSource(id) => {
                return self.eventai_map_unit(&unit, id, crate::map_event::Participant::Source)
            }
            RelaySubject::MapEventTarget(id) => {
                return self.eventai_map_unit(&unit, id, crate::map_event::Participant::Target)
            }
            RelaySubject::MapEventExtraCreature(extra) => {
                return self.eventai_map_unit(
                    &unit,
                    extra.event,
                    crate::map_event::Participant::ExtraCreature(extra.entry),
                )
            }
            _ => return None,
        };
        self.eventai_unit(guid)
            .filter(|other| (other.map_id, other.instance_id) == (unit.map_id, unit.instance_id))
            .map(|other| other.guid)
    }

    fn eventai_group(
        &mut self,
        source: u64,
        selected: u64,
        action: eventai::relay::DirectGroup,
        condition: u32,
    ) -> bool {
        self.eventai_group_commands
            .push((source, selected, action, condition));
        true
    }

    fn eventai_object(
        &mut self,
        source: u64,
        selected: u64,
        command: eventai::ObjectCommand,
    ) -> bool {
        self.eventai_door_commands.push((source, selected, command));
        true
    }

    fn eventai_map_event(
        &mut self,
        source: u64,
        target: u64,
        command: eventai::MapEventCommand,
    ) -> bool {
        let exists = self.eventai_unit(source).is_some_and(|actor| {
            self.eventai_map_unit(
                &actor,
                command.event_id,
                crate::map_event::Participant::Source,
            )
            .is_some()
        });
        if (command.command == 61 && exists) || (command.command == 63 && !exists) {
            return false;
        }
        self.eventai_map_events.push((source, target, command));
        exists || command.command == 61
    }

    fn eventai_start_for_all(
        &mut self,
        source: u64,
        target: u64,
        command: eventai::relay::StartForAll,
        catalogue_version: u64,
    ) -> bool {
        self.eventai_area_starts
            .borrow_mut()
            .push((source, target, command, catalogue_version));
        true
    }

    fn eventai_object_target(&self, actor: u64, spawn: u64) -> Option<u64> {
        let instance = self.eventai_unit(actor)?.instance_id;
        self.eventai_object_copies.get(&(instance, spawn)).copied()
    }

    fn eventai_instance_write(
        &mut self,
        actor: u64,
        source: u64,
        write: crate::encounter::script::InstanceWrite,
    ) -> bool {
        self.eventai_instance_writes.push((actor, source, write));
        true
    }

    fn eventai_start_relay(
        &mut self,
        relay_id: u32,
        source_guid: u64,
        selected_guid: u64,
        random_state: u64,
        _catalogue_version: u64,
    ) -> bool {
        self.eventai_relay_starts.borrow_mut().push((
            relay_id,
            source_guid,
            selected_guid,
            random_state,
        ));
        true
    }
}

impl IdleSink for Scenario {
    type Spawn = u64;
    fn idle_spawn(&self, guid: u64) -> u64 {
        guid
    }
    fn formation(&self, &guid: &u64) -> Option<Formation> {
        let &(leader, distance, angle) = self.formations.get(&guid)?;
        if self
            .movement_intent(guid)
            .is_some_and(|intent| intent.idle.is_some())
        {
            return None;
        }
        let member = self.at(guid);
        let leg = self
            .legs
            .borrow()
            .iter()
            .find(|leg| leg.guid == leader)
            .cloned();
        Some(Formation::new(
            distance,
            angle,
            leg,
            member.map_id,
            member.instance_id,
        ))
    }
    fn sleeping_returns(&self, active: &Awake, scope: &TickScope) -> Vec<u64> {
        let creatures = self.creatures.borrow();
        self.eventai_returning_home
            .borrow()
            .iter()
            .copied()
            .filter(|guid| !active.contains(*guid))
            .filter(|guid| {
                creatures
                    .get(guid)
                    .is_some_and(|c| scope.owns(*guid, c.instance_id))
            })
            .collect()
    }
    fn idle_creatures(&self, _tick: &TickContext, active: &Awake, pass: Pass) -> Vec<IdleCreature> {
        let creatures = self.creatures.borrow();
        let routes = self.routes.borrow();
        (active.guids().into_iter())
            .filter_map(|guid| creatures.get(&guid).map(|c| (guid, c)))
            .map(|(guid, c)| IdleCreature {
                guid,
                at: self.drawn_of(guid, c),
                leg_ends_ms: c.leg_ends_ms,
                wp_target: c.wp_target,
                patrols: match self.movement_intent(guid).and_then(|intent| intent.idle) {
                    Some(IdleMovementIntent::Patrol(_)) => true,
                    Some(
                        IdleMovementIntent::Stationary
                        | IdleMovementIntent::RandomAroundHomePosition(_)
                        | IdleMovementIntent::RandomAroundCurrentPosition(_),
                    ) => false,
                    None => routes.contains_key(&guid),
                },
            })
            .filter(|c| c.patrols || pass == Pass::Idle)
            .collect()
    }
    fn route_of(&self, guid: u64) -> Vec<Waypoint> {
        if let Some(IdleMovementIntent::Patrol(patrol)) =
            self.movement_intent(guid).and_then(|intent| intent.idle)
        {
            if patrol.path_id != 0 {
                let creature = self.creatures.borrow()[&guid];
                return self
                    .eventai_paths
                    .borrow()
                    .get(&(creature.entry, creature.map_id, patrol.path_id))
                    .cloned()
                    .unwrap_or_default();
            }
        }
        self.routes.borrow().get(&guid).cloned().unwrap_or_default()
    }
    fn home_of(&self, guid: u64) -> Option<Home> {
        let home = self.return_home_of(guid);
        if let Some(intent) = self.movement_intent(guid) {
            match intent.idle {
                Some(IdleMovementIntent::RandomAroundCurrentPosition(random)) => {
                    return Some(Home {
                        at: intent.anchor?,
                        wanders: true,
                        wander_yd: random.radius_yd as f32,
                    });
                }
                Some(IdleMovementIntent::RandomAroundHomePosition(random)) => {
                    return Some(home?.scripted_wander(random.radius_yd as f32));
                }
                _ => {}
            }
        }
        home.map(Home::spawn_idle)
    }
    fn home_facing(&self, guid: u64) -> Option<f32> {
        if self.formation_reset(guid).is_some() || self.patrol_progress(guid).reached != 0 {
            return None;
        }
        self.movement_intent(guid)?.home_facing
    }
    fn respawn_point(&self, guid: u64) -> Option<Point> {
        self.respawn_points
            .get(&guid)
            .copied()
            .or_else(|| self.return_home_of(guid).map(|home| home.at))
    }
    fn return_home_of(&self, guid: u64) -> Option<Home> {
        let mut home = self.homes.borrow().get(&guid).copied();
        if let Some(intent) = self.movement_intent(guid) {
            if let Some(at) = intent.home {
                home.get_or_insert(Home {
                    at,
                    wanders: false,
                    wander_yd: 5.0,
                })
                .at = at;
            }
            if let Some(radius) = intent.default_wander_yd {
                return Some(home?.scripted_wander(radius as f32));
            }
        }
        home
    }
    fn script_repeat(&self, guid: u64) -> Option<bool> {
        self.movement_intent(guid)?.script_repeat
    }
    fn script_leg_active(&self, guid: u64) -> bool {
        self.legs
            .borrow()
            .iter()
            .any(|s| s.guid == guid && (s.inform_point.is_some() || s.back_off_from != 0))
    }
    fn finish_script_path(&mut self, guid: u64) {
        let reached = self.patrol_progress(guid).reached;
        let mut movement = self.eventai_movement.borrow_mut();
        let intent = movement.get_mut(&guid).unwrap();
        if let Some(wp) = self
            .routes
            .borrow()
            .get(&guid)
            .and_then(|route| route.iter().find(|wp| wp.id == reached))
        {
            intent.home = (wp.at.x.abs() > 0.1).then_some(wp.at);
            intent.home_facing = wp.facing;
        }
        intent.script_repeat = None;
        intent.bottom = None;
        intent.idle = intent.default_idle;
        self.patrols.borrow_mut().remove(&guid);
    }
    fn patrol_paused(&self, guid: u64) -> bool {
        self.movement_intent(guid)
            .is_some_and(|intent| intent.patrol_paused)
    }
    fn idle_stationary(&self, guid: u64) -> bool {
        self.movement_intent(guid)
            .is_some_and(|intent| intent.idle == Some(IdleMovementIntent::Stationary))
    }
    fn returning_home(&self, guid: u64) -> bool {
        self.eventai_returning_home.borrow().contains(&guid)
    }
    fn follow_target_at(&self, guid: u64) -> Option<FollowTarget> {
        if self
            .movement_intent(guid)
            .and_then(|intent| intent.follow_movement)
            != Some(true)
        {
            return None;
        }
        let creature = self.creatures.borrow().get(&guid).copied()?;
        let target_guid = self.eventai_spawner_guid(guid)?;
        self.creatures
            .borrow()
            .get(&target_guid)
            .filter(|target| {
                target.map_id == creature.map_id && target.instance_id == creature.instance_id
            })
            .map(|target| FollowTarget::Summoner(self.drawn_of(target_guid, target)))
    }
    fn pending_facing(&self, guid: u64) -> Option<f32> {
        let creature = self.creatures.borrow().get(&guid).copied()?;
        match self.movement_intent(guid).and_then(|intent| intent.facing) {
            Some(ScenarioFacing::Reset) => Some(0.0),
            Some(ScenarioFacing::Target(target_guid)) => self
                .creatures
                .borrow()
                .get(&target_guid)
                .filter(|target| {
                    target.map_id == creature.map_id && target.instance_id == creature.instance_id
                })
                .map(|target| {
                    let (to, from) = (self.drawn_of(target_guid, target), self.drawn(guid));
                    (to.y - from.y).atan2(to.x - from.x)
                }),
            None => None,
        }
    }
    fn clear_pending_facing(&mut self, guid: u64) {
        if self.movement_intent(guid).is_some() {
            let mut movement = self.eventai_movement.borrow_mut();
            let intent = movement.get_mut(&guid).unwrap();
            intent.facing = None;
        }
    }
    fn can_fly(&self, guid: u64) -> bool {
        self.flyers.contains(&guid)
    }
    fn idle_gait(&self, guid: u64, default: Gait) -> Gait {
        match self.movement_intent(guid).and_then(|intent| intent.walking) {
            Some(WalkingMode::RunByDefault) if default == Gait::Walk => Gait::Run,
            Some(WalkingMode::WalkByDefault) if default == Gait::Run => Gait::Walk,
            _ => default,
        }
    }
    fn engaged(&self, guid: u64) -> bool {
        self.engaged.borrow().contains(&guid)
            || self
                .fights
                .borrow()
                .iter()
                .any(|f| f.attacker == guid || f.victim == guid)
    }
    fn speed_of(&self, guid: u64, gait: Gait) -> f32 {
        match gait {
            Gait::Walk => lyracore_shared::constants::speeds::WALK,
            Gait::Run => {
                self.run_speeds
                    .get(&guid)
                    .copied()
                    .unwrap_or(lyracore_shared::constants::speeds::RUN)
                    * self
                        .creatures
                        .borrow()
                        .get(&guid)
                        .filter(|_| !self.pet_owners.borrow().contains_key(&guid))
                        .map_or(1.0, |c| {
                            crate::creatures::wounded_slow_factor(c.health, c.max_health)
                        })
            }
        }
    }
    fn navigate(&self, guid: u64, to: (f32, f32), max_step: f32, stop_dist: f32) -> (f32, f32) {
        self.searches.borrow_mut().push(guid);
        let from = self.drawn(guid);
        match self.detours.borrow().get(&guid) {
            Some(corner) => chase_step(from.x, from.y, corner.0, corner.1, max_step, 0.0),
            None => chase_step(from.x, from.y, to.0, to.1, max_step, stop_dist),
        }
    }
    // A detour to where the creature stands is no way, and the walk goes straight.
    fn patrol_walk(&self, guid: u64, to: Point) -> Option<Vec<(f32, f32, f32)>> {
        let from = self.drawn(guid);
        let corner = self.navigate(guid, (to.x, to.y), f32::MAX, 0.0);
        let mut points = vec![(corner.0, corner.1, to.z), (to.x, to.y, to.z)];
        points.dedup();
        points.retain(|p| (p.0, p.1) != (from.x, from.y));
        Some(points)
    }
    fn commit_patrol_walk(&mut self, guid: u64, points: &[(f32, f32, f32)], ms: u32, gait: Gait) {
        self.commit_path(guid, points, ms, gait, true);
    }
    fn flee_pause_ms(&self) -> u64 {
        800
    }
    fn roll(&self) -> u32 {
        self.rolls
            .borrow_mut()
            .pop_front()
            .expect("the scenario ran out of random rolls")
    }
    fn aim_at_waypoint(&mut self, guid: u64, waypoint_id: u64) {
        if let Some(c) = self.creatures.borrow_mut().get_mut(&guid) {
            c.wp_target = waypoint_id;
        }
    }
    fn hold_idle(&mut self, guid: u64, hold_ms: u32) {
        let now_ms = (self.now_micros.get() / 1000) as u32;
        if let Some(c) = self.creatures.borrow_mut().get_mut(&guid) {
            c.leg_ends_ms = now_ms.wrapping_add(hold_ms);
        }
    }
    fn patrol_progress(&self, guid: u64) -> PatrolProgress {
        self.patrols
            .borrow()
            .get(&guid)
            .copied()
            .unwrap_or_default()
    }
    fn patrol_step(&mut self, guid: u64, step: PatrolStep) {
        let now_ms = (self.now_micros.get() / 1000) as u32;
        if let Some(c) = self.creatures.borrow_mut().get_mut(&guid) {
            c.wp_target = step.cursor;
            if step.hold_ms != 0 {
                c.leg_ends_ms = crate::creatures::ai::wait_ends_ms(now_ms, step.hold_ms);
            }
        }
        if let Some(facing) = step.facing {
            let at = self.at(guid).at;
            PursuitSink::face(self, guid, at, facing);
        }
        self.patrols.borrow_mut().insert(guid, step.progress);
        if step.script_id != 0 {
            self.movement_scripts
                .borrow_mut()
                .push((guid, step.script_id));
        }
    }
    fn teleport_facing(&mut self, guid: u64, at: Point, facing: Option<f32>) {
        let Some(c) = self.place(guid, at, None, facing) else {
            return;
        };
        self.record(MoveEffect {
            guid,
            start: at,
            dest: at,
            dur_ms: 0,
            spline_id: self.next_spline_id(guid),
            run: false,
            map_id: c.map_id,
            instance_id: c.instance_id,
            grid: c.grid,
            cell: c.cell,
            facing: facing.is_some(),
            facing_angle: facing.unwrap_or_default(),
        });
        self.park_leg(guid, at, c.map_id, c.instance_id);
    }
    fn leg_parked(&self, guid: u64) -> bool {
        self.legs
            .borrow()
            .iter()
            .any(|leg| leg.guid == guid && leg.dur_ms == 0)
    }
    fn formation_reset(&self, guid: u64) -> Option<Point> {
        self.formation_resets.get(&guid).copied()
    }
    fn reached_home(&mut self, guid: u64) {
        self.formation_resets.remove(&guid);
        if !self.eventai_returning_home.borrow_mut().remove(&guid) {
            return;
        }
        eventai::evaluate(
            self,
            EventAiRequest::Edge(EventContext::empty(
                EventKind::OnReachedHome,
                guid,
                self.now_micros.get() / 1_000,
            )),
        );
    }
    // As production `leg::begin`: the leg starts where the client draws the creature.
    fn commit_path(
        &mut self,
        guid: u64,
        points: &[(f32, f32, f32)],
        dur_ms: u32,
        gait: Gait,
        held: bool,
    ) {
        let &(x, y, z) = points.last().unwrap();
        let ground = self.ground.take();
        self.commit_leg(
            guid,
            Leg {
                to: (x, y),
                z_fallback: z,
                dur_ms,
                gait,
                hold_until_landed: held,
            },
        );
        self.ground.set(ground);
        self.legs
            .borrow_mut()
            .iter_mut()
            .find(|leg| leg.guid == guid)
            .unwrap()
            .waypoints = points.to_vec();
    }
    fn commit_flight(&mut self, guid: u64, leg: Leg, facing: Option<f32>) {
        let ground = self.ground.take();
        self.commit_oriented_leg(guid, leg, facing);
        self.ground.set(ground);
    }
    fn commit_oriented_leg(&mut self, guid: u64, leg: Leg, final_facing: Option<f32>) {
        if !self.creatures.borrow().contains_key(&guid) {
            return;
        }
        let Some(from) = self.place(guid, self.drawn(guid), None, None) else {
            return;
        };
        let now_ms = (self.now_micros.get() / 1000) as u32;
        let dest = Point {
            x: leg.to.0,
            y: leg.to.1,
            z: self.ground.get().unwrap_or(leg.z_fallback),
        };
        if !finite_point(dest.x, dest.y, dest.z) {
            return;
        }
        let dur_ms = leg.dur_ms.max(1);
        self.record(MoveEffect {
            guid,
            start: from.at,
            dest,
            dur_ms,
            spline_id: self.next_spline_id(guid),
            run: leg.gait == Gait::Run,
            map_id: MAP,
            instance_id: INSTANCE,
            grid: from.grid,
            cell: from.cell,
            facing: final_facing.is_some(),
            facing_angle: final_facing.unwrap_or_default(),
        });
        let mut legs = self.legs.borrow_mut();
        legs.retain(|l| l.guid != guid);
        legs.push(LegInFlight {
            guid,
            start: from.at,
            dest,
            started_micros: self.now_micros.get(),
            dur_ms,
            run: leg.gait == Gait::Run,
            map_id: MAP,
            instance_id: INSTANCE,
            back_off_from: 0,
            charge_victim: 0,
            walk_speed: lyracore_shared::constants::speeds::WALK,
            inform_point: None,
            final_facing,
            mover_gone: false,
            packet_end: None,
            ground_navigation: None,
            waypoints: Vec::new(),
        });
        let mut creatures = self.creatures.borrow_mut();
        let c = creatures.get_mut(&guid).unwrap();
        c.last_move_ms = now_ms;
        if (dest.x, dest.y) != (from.at.x, from.at.y) {
            c.orientation = (dest.y - from.at.y).atan2(dest.x - from.at.x);
        }
        if leg.hold_until_landed {
            c.leg_ends_ms = now_ms.wrapping_add(leg.dur_ms);
        }
    }
}

impl EngageSink for Scenario {
    fn npc_targets(&self, _: &Sensor) -> Vec<AggroTarget> {
        self.npc_targets.clone()
    }
    fn escort_assists(&self, _: &Awake) -> Vec<(u64, Vec<u64>)> {
        self.escort_assists.clone()
    }
    fn proximity_targets(&self, scope: &TickScope) -> Vec<AggroTarget> {
        let players = self.players.borrow();
        let creatures = self.creatures.borrow();
        let mut targets: Vec<_> = players
            .iter()
            .filter(|p| scope.covers(p.instance_id))
            .copied()
            .collect();
        for (&guid, &owner) in self.pet_owners.borrow().iter() {
            let Some(c) = creatures.get(&guid) else {
                continue;
            };
            let Some(player) = players.iter().find(|p| {
                p.guid == owner
                    && p.map_id == c.map_id
                    && p.instance_id == c.instance_id
                    && scope.covers(c.instance_id)
            }) else {
                continue;
            };
            targets.push(AggroTarget {
                is_player: false,
                guid,
                at: self.drawn_of(guid, c),
                dead: c.health == 0,
                stealth: None,
                contested: false,
                moving: false,
                detected_range_mod: 0.0,
                ..*player
            });
        }
        targets
    }
    fn sight_guard(&mut self, caller: u64, target: u64) {
        self.guard_calls.push((caller, target));
    }
    fn engage_additional(&mut self, creature: u64, targets: &[u64]) {
        let Some(current) = self
            .fights
            .borrow()
            .iter()
            .find(|f| f.attacker == creature)
            .map(|f| f.victim)
        else {
            return;
        };
        for target in std::iter::once(current).chain(targets.iter().copied()) {
            self.threat
                .borrow_mut()
                .entry((creature, target))
                .or_insert(0);
        }
    }
    fn sensing_creatures(&self, active: &Awake) -> Vec<Sensor> {
        let creatures = self.creatures.borrow();
        let fights = self.fights.borrow();
        (active.guids().into_iter())
            .filter_map(|guid| creatures.get(&guid).map(|c| (guid, c)))
            .filter_map(|(guid, c)| {
                let victim = fights.iter().find(|f| f.attacker == guid).map(|f| f.victim);
                let notices_additional =
                    notices_additional(self.dungeon, c.guard, self.no_leash.contains(&guid));
                if victim.is_some() && !notices_additional
                    || self.pet_owners.borrow().contains_key(&guid)
                {
                    return None;
                }
                Some(Sensor {
                    can_assist: self.can_assist.contains(&guid),
                    entry: c.entry,
                    victim,
                    notices_additional,
                    guid,
                    at: self.drawn_of(guid, c),
                    level: c.level,
                    faction_template: c.faction_template,
                    map_id: c.map_id,
                    instance_id: c.instance_id,
                    pvp_only: c.pvp_only,
                    guard_range: self.guard_ranges.get(&guid).copied(),
                    aggro_range: c.aggro_range,
                    detect_range_mod: c.detect_range_mod,
                    orientation: c.orientation,
                    unit_flags: 0,
                    detect_bonus: 0,
                    flying: false,
                    inhabit_type: 3,
                    guard: c.guard,
                    can_alert: true,
                    cannot_act: c.cannot_act || self.cc(guid).0,
                    react_state: self
                        .eventai_react_states
                        .borrow()
                        .get(&guid)
                        .copied()
                        .unwrap_or(CreatureReactState::Aggressive),
                })
            })
            .collect()
    }
    fn valid_guard_target(&self, sensor: &Sensor, target: &AggroTarget) -> bool {
        self.sight_reaction(sensor, target.guid, target.faction_template)
            != crate::combat::Relation::Friendly
    }
    fn hostile_to_players(&self, target: &AggroTarget) -> bool {
        self.hostile_to_players.contains(&target.guid)
    }
    fn sight_reaction(&self, sensor: &Sensor, guid: u64, faction: u32) -> crate::combat::Relation {
        use crate::combat::Relation;
        if self.forced_friendly(sensor.guid, guid) {
            Relation::Friendly
        } else if let Some(reaction) = self.reactions.get(&(sensor.guid, guid)) {
            *reaction
        } else if self
            .at_war
            .borrow()
            .contains(&(sensor.faction_template, faction))
        {
            Relation::Hostile
        } else if sensor.faction_template == faction {
            Relation::Friendly
        } else {
            Relation::Neutral
        }
    }
    fn attack_victim(&self, attacker: u64) -> Option<(u64, u32, u32)> {
        let victim = self
            .fights
            .borrow()
            .iter()
            .find(|f| f.attacker == attacker)?
            .victim;
        if let Some(c) = self.creatures.borrow().get(&victim) {
            return Some((victim, c.faction_template, c.npc_flags));
        }
        self.players
            .borrow()
            .iter()
            .find(|p| p.guid == victim)
            .map(|p| (victim, p.faction_template, 0))
    }
    fn forced_friendly(&self, creature: u64, target: u64) -> bool {
        self.forced_friendly.contains(&(creature, target))
    }
    fn line_of_sight(&self, looker: u64, _eye: Option<Point>, target: u64, _at: Point) -> bool {
        !self.blind.borrow().contains(&(looker, target))
    }
    fn in_stoneform(&self, creature: u64) -> bool {
        self.auras.borrow().contains(&(creature, 29153))
    }
    fn can_wake_gargoyle(&self, _player: u64) -> bool {
        true
    }
    fn can_spawn_ouro(&self, player: u64) -> bool {
        !self.game_masters.contains(&player)
    }
    fn queue_mound_player(&mut self, mound: u64, player: u64) {
        self.mound_sight.push((mound, player));
    }
    fn spawn_ouro(&mut self, spawner: u64) {
        self.ouro_spawns.push(spawner);
        self.creatures.borrow_mut().remove(&spawner);
    }
    fn sensor_radius(&self, creature: u64) -> f32 {
        self.radii.get(&creature).copied().unwrap_or(0.5)
    }
    fn alert(&mut self, creature: u64, invoker: u64, target: Point) {
        self.alerts.push((creature, target));
        let request = EventAiRequest::Edge(EventContext {
            invoker_guid: Some(invoker),
            beneficiary_guid: Some(invoker),
            invoker_is_player: Some(true),
            ..EventContext::empty(EventKind::OnStealthAlert, creature, self.eventai_now_ms())
        });
        eventai::evaluate(self, request);
    }
    fn engage(&mut self, creature: u64, victim: u64, pull: Pull) {
        self.pulls.borrow_mut().push((creature, victim, pull));
        let instance_id = self.creatures.borrow()[&creature].instance_id;
        self.fights.borrow_mut().push(Engagement {
            attacker: creature,
            victim,
            instance_id,
            player_never_swung: false,
        });
        let request = EventAiRequest::Edge(EventContext {
            invoker_guid: Some(victim),
            beneficiary_guid: Some(victim),
            current_target_guid: Some(victim),
            assisted: pull == Pull::Assisted,
            engaged: true,
            ..EventContext::empty(EventKind::OnAggro, creature, self.now_micros.get() / 1000)
        });
        eventai::evaluate(self, request);
    }
    fn engagements(&self) -> Vec<Engagement> {
        let creatures = self.creatures.borrow();
        let mut engagements: Vec<Engagement> = self
            .fights
            .borrow()
            .iter()
            .map(|f| Engagement {
                instance_id: creatures
                    .get(&f.attacker)
                    .map_or(f.instance_id, |c| c.instance_id),
                ..*f
            })
            .collect();
        let threats = self.threat.borrow();
        let members = engagements
            .iter()
            .flat_map(|engagement| {
                threats
                    .keys()
                    .filter(|(creature, _)| *creature == engagement.attacker)
                    .map(|(_, target)| Engagement {
                        victim: *target,
                        player_never_swung: false,
                        ..*engagement
                    })
            })
            .collect::<Vec<_>>();
        engagements.extend(members);
        engagements
    }
    fn enter_combat(&mut self, guid: u64) {
        self.flagged.borrow_mut().push(guid);
        let now_ms = self.now_micros.get() / 1000;
        self.combat_flags
            .borrow_mut()
            .insert(guid, now_ms + crate::combat::COMBAT_DROP_MS);
    }
    fn flagged_in_combat(&self, candidates: &[u64]) -> Vec<Combatant> {
        let flags = self.combat_flags.borrow();
        candidates
            .iter()
            .filter_map(|guid| {
                flags.get(guid).map(|until_ms| Combatant {
                    guid: *guid,
                    combat_until_ms: *until_ms,
                })
            })
            .collect()
    }
    fn leave_combat(&mut self, guid: u64) {
        let definition = self.eventai_definition(guid);
        let rule_ids: HashSet<u64> = definition
            .rules
            .iter()
            .filter(|rule| rule.reset_at_combat_exit())
            .map(|rule| rule.source_rule_id)
            .collect();
        let lifecycle_rule_ids: HashSet<u64> = definition
            .rules
            .iter()
            .filter(|rule| !rule.reset_at_combat_exit())
            .map(|rule| rule.source_rule_id)
            .collect();
        let keeps_phase = definition
            .rules
            .iter()
            .any(|rule| matches!(rule.execution, ExecutionPolicy::ScriptEvent(_)));
        let engagement_id = self
            .eventai_creature_state
            .borrow_mut()
            .get_mut(&guid)
            .map(|state| {
                state.engagement_id = state.engagement_id.saturating_add(1);
                if !keeps_phase {
                    state.phase = 0;
                }
                state.ranged_distance = 0.0;
                state.ranged_angle = 0.0;
                state.ranged_posture_active = false;
                state.engagement_id
            });
        if let Some(state) = self.eventai_rule_state.borrow_mut().get_mut(&guid) {
            state.retain(|rule_id, _| !rule_ids.contains(rule_id));
            if let Some(engagement_id) = engagement_id {
                for (rule_id, state) in state {
                    if lifecycle_rule_ids.contains(rule_id) {
                        state.engagement_id = engagement_id;
                    }
                }
            }
        }
        self.unflagged.borrow_mut().push(guid);
        self.combat_flags.borrow_mut().remove(&guid);
        if let Some(intent) = self.eventai_movement.borrow_mut().get_mut(&guid) {
            if intent.immobilized_combat_only {
                intent.immobilized = false;
                intent.immobilized_combat_only = false;
            }
        }
    }
}

const REGEN_TICK: u32 = 5;
const COMBAT_REGEN_TICK: u32 = 1;

impl RegenSink for Scenario {
    fn recovering(&self, flagged: &[u64]) -> Vec<Recovering> {
        let fights = self.fights.borrow();
        let corpses = self.corpses.borrow();
        let mut units: Vec<Recovering> = self
            .creatures
            .borrow()
            .iter()
            .filter(|(guid, c)| {
                !corpses.contains(*guid) && (c.health < c.max_health || c.max_power > 0)
            })
            .map(|(guid, c)| Recovering {
                guid: *guid,
                health: c.health,
                max_health: c.max_health,
                power: c.power,
                max_power: c.max_power,
                in_combat: flagged.contains(guid)
                    || fights
                        .iter()
                        .any(|f| f.attacker == *guid || f.victim == *guid),
            })
            .collect();
        units.sort_unstable_by_key(|u| u.guid);
        units
    }
    fn healed_to(&self, u: &Recovering) -> u32 {
        (u.health + REGEN_TICK).min(u.max_health)
    }
    fn combat_healed_to(&self, u: &Recovering) -> Option<u32> {
        self.combat_regen
            .borrow()
            .contains(&u.guid)
            .then(|| (u.health + COMBAT_REGEN_TICK).min(u.max_health))
    }
    fn powered_to(&self, u: &Recovering) -> u32 {
        (u.power + REGEN_TICK).min(u.max_power)
    }
    fn restore(&mut self, guid: u64, health: Option<u32>, power: Option<u32>) {
        let mut creatures = self.creatures.borrow_mut();
        let Some(c) = creatures.get_mut(&guid) else {
            return;
        };
        c.health = health.unwrap_or(c.health);
        c.power = power.unwrap_or(c.power);
    }
}

impl CastSink for Scenario {
    fn casters(&self, scope: &TickScope) -> Vec<Caster> {
        let creatures = self.creatures.borrow();
        self.fights
            .borrow()
            .iter()
            .filter_map(|f| {
                let c = creatures.get(&f.attacker)?;
                scope.covers(c.instance_id).then_some(Caster {
                    guid: f.attacker,
                    victim: f.victim,
                    victim_at: self.unit(f.victim).map(|(at, _)| at),
                    level: c.level as u8,
                    health: c.health,
                    max_health: c.max_health,
                    cannot_act: c.cannot_act || self.cc(f.attacker).0,
                    casting: self.eventai_is_casting(f.attacker),
                })
            })
            .collect()
    }
    fn rotation_of(&self, guid: u64) -> Vec<SpellOption> {
        if self.authored_combat(guid).casting {
            return Vec::new();
        }
        self.rotations
            .borrow()
            .get(&guid)
            .cloned()
            .unwrap_or_default()
    }
    fn lone_spell(&self, guid: u64) -> Option<u32> {
        if self.authored_combat(guid).casting {
            return None;
        }
        self.lone_spells.borrow().get(&guid).copied()
    }
    fn carries(&self, guid: u64, spell_id: u32) -> bool {
        self.auras.borrow().contains(&(guid, spell_id))
    }
    fn begin_cast(&mut self, caster: &Caster, spell_id: u32, target: u64) -> bool {
        if self.not_ready.borrow().contains(&spell_id) {
            return false;
        }
        self.casts
            .borrow_mut()
            .push((caster.guid, spell_id, target));
        self.auras.borrow_mut().insert((target, spell_id));
        true
    }
}

// No scenario creature has a Spell List; `cycle/spell_list.rs` tests the pass with its own fake.
impl SpellListSink for Scenario {
    fn due_list_casters(&self, _scope: &TickScope, _now_ms: u64) -> Vec<ListCaster> {
        Vec::new()
    }
    fn list_caster_is_casting(&self, _guid: u64) -> bool {
        false
    }
    fn list_threat(&self, _caster: u64, _slot: &ListSlot) -> Vec<ListUnit> {
        Vec::new()
    }
    fn list_units_near(&self, _caster: &ListCaster, _radius_yd: u32) -> Vec<ListUnit> {
        Vec::new()
    }
    fn list_line_of_sight(&self, _caster: u64, _target: u64) -> bool {
        false
    }
    fn list_unit_has_aura(&self, _guid: u64, _spell_id: u32) -> bool {
        false
    }
    fn list_owner(&self, _guid: u64) -> Option<u64> {
        None
    }
    fn list_spell_range_yd(&self, _spell_id: u32) -> u32 {
        0
    }
    fn list_roll(&self) -> u32 {
        0
    }
    fn check_list_slot(
        &self,
        _caster: &ListCaster,
        _slot: &ListSlot,
        _target: u64,
    ) -> Result<(), super::spell_list::SlotRefusal> {
        Err(super::spell_list::SlotRefusal::Refused)
    }
    fn interrupt_list_caster(&mut self, _guid: u64) {}
    fn list_gates_pass(
        &self,
        _caster: &ListCaster,
        _slot: &ListSlot,
        _target: u64,
        _pass_ms: u64,
    ) -> bool {
        false
    }
    fn start_list_cast(
        &mut self,
        _caster: &ListCaster,
        _slot: &ListSlot,
        _target: u64,
        _pass_ms: u64,
    ) -> Option<u32> {
        None
    }
    fn store_list_timers(&mut self, _caster: &ListCaster, _timers: ListTimers) {}
}

impl ThreatSink for Scenario {
    fn fighters(&self, scope: &TickScope) -> Vec<Fighter> {
        let creatures = self.creatures.borrow();
        self.fights
            .borrow()
            .iter()
            .filter_map(|f| {
                let c = creatures.get(&f.attacker)?;
                scope.covers(c.instance_id).then(|| Fighter {
                    guid: f.attacker,
                    entry: c.entry,
                    body: self
                        .melee_body(f.attacker)
                        .expect("a fighter is a creature"),
                    victim: f.victim,
                    check_threat_area: false,
                    serves_character: self.pet_owners.borrow().contains_key(&f.attacker),
                })
            })
            .collect()
    }
    fn taunted_onto(&self, guid: u64) -> Option<u64> {
        self.taunts.borrow().get(&guid).copied()
    }
    fn threat_sources(&self, guid: u64) -> Vec<ThreatSource> {
        crate::threat::rank(
            self.threat
                .borrow()
                .iter()
                .filter(|((creature, _), _)| *creature == guid)
                .map(|((_, source), threat)| (*source, *threat))
                .collect(),
        )
        .into_iter()
        .filter_map(|(source, threat)| {
            Some(ThreatSource {
                guid: source,
                body: self.melee_body(source)?,
                threat,
                standing: self
                    .standings
                    .borrow()
                    .get(&source)
                    .copied()
                    .unwrap_or(SourceStanding::Free),
            })
        })
        .collect()
    }
    fn held_in_place(&self, guid: u64) -> bool {
        self.frozen.borrow().contains(&guid)
            || self
                .creatures
                .borrow()
                .get(&guid)
                .is_some_and(|c| c.cannot_act)
    }
    fn retarget(&mut self, creature: u64, victim: u64) {
        for f in self.fights.borrow_mut().iter_mut() {
            if f.attacker == creature {
                f.victim = victim;
            }
        }
    }
    fn can_attack(&self, _creature: u64, target: u64) -> bool {
        self.standings.borrow().get(&target) != Some(&SourceStanding::Unattackable)
    }
    fn evade(&mut self, creature: u64) {
        self.begin_return(creature);
        self.fights.borrow_mut().retain(|f| f.attacker != creature);
        self.threat
            .borrow_mut()
            .retain(|(owner, _), _| *owner != creature);
    }
}

impl PursuitSink for Scenario {
    fn chase_reachability(&mut self, _c: &Pursuit, failed: bool) {
        self.last_reachability_failure = Some(failed);
    }
    fn remember_chase(&mut self, c: &Pursuit, sample: Option<crate::combat::engage::ChaseSample>) {
        if let Some(sample) = sample {
            self.samples.insert((c.guid, c.victim), sample);
        } else {
            self.samples.remove(&(c.guid, c.victim));
        }
    }
    fn start_running(&mut self, guid: u64) {
        self.run_toggles.push(guid);
    }
    fn spread_peers(&self, c: &Pursuit) -> (Vec<(u64, Point)>, usize) {
        let mut count = 0;
        let mut peers = Vec::new();
        for f in self.fights.borrow().iter().filter(|f| f.victim == c.victim) {
            count += 1;
            if f.attacker != c.guid
                && self.creatures.borrow().contains_key(&f.attacker)
                && self.leg_flags(f.attacker) == 0
            {
                peers.push((f.attacker, self.drawn(f.attacker)));
            }
        }
        (peers, count)
    }
    fn note_spread(&mut self, c: &Pursuit) {
        *self.spreads.entry(c.guid).or_default() += 1;
    }
    fn pursuits(&self, scope: &TickScope) -> Vec<Pursuit> {
        let creatures = self.creatures.borrow();
        let legs = self.legs.borrow();
        self.fights
            .borrow()
            .iter()
            .filter_map(|f| {
                let c = creatures.get(&f.attacker)?;
                let (victim_at, victim_movement_flags) = self.unit(f.victim)?;
                scope.covers(c.instance_id).then_some(Pursuit {
                    different_transports: self.different_transports(f.attacker, f.victim),
                    chase_failed: false,
                    chase_sample: self.samples.get(&(f.attacker, f.victim)).copied(),
                    victim_spline_until_ms: 0,
                    predicted: legs
                        .iter()
                        .find(|l| l.guid == f.victim)
                        .map(|l| l.rendered_at(self.now_micros.get() + 200_000).0)
                        .or_else(|| {
                            crate::combat::is_translating(victim_movement_flags).then(|| {
                                chase_math::projection(
                                    victim_at,
                                    0.0,
                                    victim_movement_flags,
                                    self.speed_of(f.victim, Gait::Run),
                                    0.0,
                                    None,
                                    0.2,
                                )
                                .0
                            })
                        }),
                    walking: !self.run_toggles.contains(&f.attacker),
                    guid: f.attacker,
                    victim: f.victim,
                    at: self.drawn_of(f.attacker, c),
                    orientation: c.orientation,
                    victim_at,
                    victim_orientation: self
                        .creatures
                        .borrow()
                        .get(&f.victim)
                        .map_or(0.0, |victim| victim.orientation),
                    victim_movement_flags,
                    victim_is_character: self.players.borrow().iter().any(|p| p.guid == f.victim),
                    no_backing: self.no_backing.contains(&f.attacker)
                        || self.pet_owners.borrow().contains_key(&f.attacker),
                    combat_reach: self.reach_of(f.attacker),
                    victim_combat_reach: self.reach_of(f.victim),
                    motion: super::ChaseMotion {
                        routing: self.is_routing(f.attacker),
                        leg: legs.iter().find(|l| l.guid == f.attacker).map(Into::into),
                        sessile: self.sessile.borrow().contains(&f.attacker),
                        stay: self
                            .pet_owners
                            .borrow()
                            .get(&f.attacker)
                            .is_some_and(|owner| {
                                matches!(
                                    self.pet_bars.borrow().get(owner),
                                    Some((PetOrder::Stay(_), _, 0))
                                )
                            }),
                    },
                    chase_distance: self
                        .chase_distances
                        .borrow()
                        .get(&f.attacker)
                        .copied()
                        .unwrap_or(0.0),
                })
            })
            .collect()
    }
    fn scripted_chase(&self, guid: u64) -> Option<(u64, f32, f32, f32)> {
        let (target, motion) = *self.chases.borrow().get(&guid)?;
        Some((
            target,
            f32::from_bits(motion.offset_bits),
            f32::from_bits(motion.angle_bits),
            self.eventai_bounding_radius(guid)? + self.eventai_bounding_radius(target)?,
        ))
    }
    fn authored_ranged_posture(&self, guid: u64) -> Option<(f32, f32)> {
        self.eventai_creature_state
            .borrow()
            .get(&guid)
            .filter(|state| state.ranged_posture_active)
            .map(|state| (state.ranged_distance, state.ranged_angle))
    }
    fn chase_gait(&self, guid: u64) -> Gait {
        match self.movement_intent(guid).and_then(|intent| intent.walking) {
            Some(WalkingMode::WalkWhileChasing) => Gait::Walk,
            _ => Gait::Run,
        }
    }
    fn holds_position(&self, guid: u64) -> bool {
        self.standing_still.borrow().contains(&guid)
    }
    fn movement_ends_cast(&self, guid: u64) -> bool {
        self.stationary_casts.contains(&guid)
    }
    fn target_not_reachable(&mut self, guid: u64) {
        let current_target_guid = self
            .fights
            .borrow()
            .iter()
            .find(|fight| fight.attacker == guid)
            .map(|fight| fight.victim);
        eventai::evaluate(
            self,
            EventAiRequest::Edge(EventContext {
                current_target_guid,
                engaged: current_target_guid.is_some(),
                ..EventContext::empty(
                    EventKind::TargetNotReachable,
                    guid,
                    self.now_micros.get() / 1_000,
                )
            }),
        );
    }
    fn caster_hold_range(&self, guid: u64) -> f32 {
        if self.authored_combat(guid).casting {
            return 0.0;
        }
        self.hold_ranges.borrow().get(&guid).copied().unwrap_or(0.0)
    }
    fn casting(&self, guid: u64) -> bool {
        self.eventai_is_casting(guid)
    }
    fn commit_back_off(&mut self, guid: u64, victim: u64, to: (f32, f32), dur_ms: u32) {
        let z_fallback = self.drawn(guid).z;
        self.commit_leg(
            guid,
            Leg {
                to,
                z_fallback,
                dur_ms,
                gait: Gait::Walk,
                hold_until_landed: false,
            },
        );
        for committed in self.legs.borrow_mut().iter_mut() {
            if committed.guid == guid {
                committed.back_off_from = victim;
            }
        }
    }
    fn turn(&mut self, guid: u64, at: Point, orientation: f32) {
        self.place(guid, at, None, Some(orientation));
    }
    fn face(&mut self, guid: u64, at: Point, orientation: f32) {
        let Some(c) = self.place(guid, at, None, Some(orientation)) else {
            return;
        };
        self.record(MoveEffect {
            guid,
            start: at,
            dest: at,
            dur_ms: 0,
            spline_id: self.next_spline_id(guid),
            run: false,
            map_id: c.map_id,
            instance_id: c.instance_id,
            grid: c.grid,
            cell: c.cell,
            facing: true,
            facing_angle: orientation,
        });
        self.park_leg(guid, at, c.map_id, c.instance_id);
    }
}

impl RoutSink for Scenario {
    fn resume_rout_at(&mut self, router: &Router, millis: u64) {
        self.rout_resume.insert(router.guid, millis);
    }
    fn routers(&self, scope: &TickScope) -> Vec<Router> {
        let creatures = self.creatures.borrow();
        let legs = self.legs.borrow();
        self.fights
            .borrow()
            .iter()
            .filter_map(|f| {
                let c = creatures.get(&f.attacker)?;
                scope.covers(c.instance_id).then_some(Router {
                    guid: f.attacker,
                    at: self.drawn_of(f.attacker, c),
                    victim: Some(f.victim),
                    victim_at: self.unit(f.victim).map(|(at, _)| at),
                    rout_ends_ms: self.rout_ends_ms(f.attacker),
                    routing: self.is_routing(f.attacker),
                    committed: self
                        .rout_resume
                        .get(&f.attacker)
                        .is_some_and(|ms| self.now_micros.get() / 1000 < *ms)
                        || legs.iter().any(|l| l.guid == f.attacker),
                })
            })
            .collect()
    }
}

impl FearSink for Scenario {
    fn panicked(&self, scope: &TickScope) -> Vec<Panicked> {
        let creatures = self.creatures.borrow();
        let fears = self.fears.borrow();
        fears
            .iter()
            .filter_map(|&(guid, caster, applied_micros)| {
                let c = creatures.get(&guid)?;
                scope.covers(c.instance_id).then_some(Panicked {
                    aura_id: guid,
                    deck: None,
                    confusion_origin: self.confusion_origins.get(&guid).copied(),
                    guid,
                    at: self.drawn_of(guid, c),
                    source_at: self.unit(caster).map(|(at, _)| at),
                    applied_micros,
                    fear_started_micros: self
                        .fear_released_at
                        .get(&guid)
                        .copied()
                        .unwrap_or(applied_micros),
                    leg_started_micros: self
                        .legs
                        .borrow()
                        .iter()
                        .find(|leg| leg.guid == guid)
                        .map(|leg| leg.started_micros),
                    frozen: self.movement_blocked(guid)
                        || self
                            .escape_retries
                            .get(&guid)
                            .is_some_and(|&until| self.now_micros.get() < until),
                })
            })
            .collect()
    }

    fn escape_path(&self, c: &Panicked, target: (f32, f32)) -> Vec<(f32, f32, f32)> {
        let (x, y) = self.navigate(c.guid, target, 45.0, 0.0);
        vec![(x, y, c.at.z)]
    }

    fn retry_escape_at(&mut self, aura_id: u64, micros: u64) {
        self.escape_retries.insert(aura_id, micros);
    }
}

impl PetSink for Scenario {
    fn pets(&self, scope: &TickScope, candidates: &[u64]) -> Vec<Pet> {
        let creatures = self.creatures.borrow();
        let owners = self.pet_owners.borrow();
        let bars = self.pet_bars.borrow();
        candidates
            .iter()
            .filter_map(|guid| {
                let c = creatures.get(guid)?;
                let owner_guid = *owners.get(guid)?;
                let (command, react, attack_target) = bars.get(&owner_guid).copied().unwrap_or((
                    PetOrder::Follow,
                    PetReact::Defensive,
                    0,
                ));
                scope.covers(c.instance_id).then_some(Pet {
                    guid: *guid,
                    at: self.drawn_of(*guid, c),
                    map_id: c.map_id,
                    instance_id: c.instance_id,
                    owner: self.pet_owner(owner_guid),
                    dead: self.corpses.borrow().contains(guid),
                    suppressed: self.cc(*guid).2,
                    casting: self.pet_is_casting(*guid),
                    command: self
                        .eventai_pet_orders
                        .borrow()
                        .get(guid)
                        .copied()
                        .unwrap_or(command),
                    attack_target,
                    player_pet: self.players.borrow().iter().any(|p| p.guid == owner_guid),
                    in_combat: self.in_combat(*guid),
                    command_follow: false,
                    resume_follow: false,
                    react,
                    victim: self
                        .fights
                        .borrow()
                        .iter()
                        .find(|f| f.attacker == *guid)
                        .map(|f| f.victim),
                })
            })
            .collect()
    }
    fn pet_may_attack(&self, pet: &Pet, target: u64) -> bool {
        let Some(owner) = pet.owner else {
            return false;
        };
        if target == 0 || target == pet.guid || target == owner.guid {
            return false;
        }
        self.creatures.borrow().get(&target).is_some_and(|unit| {
            target == pet.attack_target
                || (pet.player_pet && pet.victim == Some(target))
                || !matches!(pet.command, PetOrder::Stay(_))
                || matches!(pet.command, PetOrder::Stay(at) if pet.victim.is_none()
                    && pet::away_from_stay(pet.at.x, pet.at.y, at.x, at.y))
                || dist_sq(pet.at, self.drawn_of(target, unit)) <= MELEE_REACH_FLOOR_YD.powi(2)
        }) && !self.corpses.borrow().contains(&target)
            && !self.pet_owners.borrow().contains_key(&target)
    }
    fn attacker_of(&self, pet: &Pet, defended: u64) -> Option<u64> {
        self.fights
            .borrow()
            .iter()
            .find(|fight| {
                fight.victim == defended
                    && incoming_attack(pet, !fight.player_never_swung)
                    && self.pet_may_attack(pet, fight.attacker)
            })
            .map(|fight| fight.attacker)
    }
    fn nearest_hostile_to(&self, pet: &Pet) -> Option<u64> {
        let creatures = self.creatures.borrow();
        creatures
            .iter()
            .filter(|(guid, c)| {
                self.pet_may_attack(pet, **guid)
                    && (c.map_id, c.instance_id) == (pet.map_id, pet.instance_id)
            })
            .min_by(|a, b| {
                dist_sq(self.drawn_of(*a.0, a.1), pet.at)
                    .partial_cmp(&dist_sq(self.drawn_of(*b.0, b.1), pet.at))
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(a.0.cmp(b.0))
            })
            .map(|(guid, _)| *guid)
    }
    fn reached_owner(&mut self, _owner: u64) {}
    fn cancel_attack_order(&mut self, owner: u64) {
        self.pet_effects
            .borrow_mut()
            .push(PetEffect::OrderCleared(owner));
        let mut bars = self.pet_bars.borrow_mut();
        if let Some((_, _, target)) = bars.get_mut(&owner) {
            *target = 0;
        }
    }
    fn take_victim(&mut self, pet: u64, victim: u64) {
        self.pet_effects
            .borrow_mut()
            .push(PetEffect::Took(pet, victim));
        let instance_id = self.creatures.borrow()[&pet].instance_id;
        let mut fights = self.fights.borrow_mut();
        let previous = match fights.iter_mut().find(|f| f.attacker == pet) {
            Some(f) => Some(std::mem::replace(&mut f.victim, victim)),
            None => {
                fights.push(Engagement {
                    attacker: pet,
                    victim,
                    instance_id,
                    player_never_swung: false,
                });
                None
            }
        };
        if previous != Some(victim) {
            if let Some(autocast) = self.pet_autocasts.borrow_mut().get_mut(&pet) {
                if autocast.due_micros > self.now_micros.get() {
                    autocast.due_micros = self.now_micros.get();
                }
            }
        }
    }
    fn stand_down(&mut self, pet: u64) {
        self.pet_effects
            .borrow_mut()
            .push(PetEffect::StoodDown(pet));
        self.fights.borrow_mut().retain(|f| f.attacker != pet);
        self.cut_cast_short(pet);
    }
    fn dismiss(&mut self, pet: u64) {
        self.pet_effects
            .borrow_mut()
            .push(PetEffect::Dismissed(pet));
        self.creatures.borrow_mut().remove(&pet);
        self.pet_owners.borrow_mut().remove(&pet);
        self.legs.borrow_mut().retain(|l| l.guid != pet);
        self.fights
            .borrow_mut()
            .retain(|f| f.attacker != pet && f.victim != pet);
    }
    fn restage(&mut self, pet: u64, at: Point, map_id: u32, instance_id: u64, now_ms: u32) {
        self.pet_effects
            .borrow_mut()
            .push(PetEffect::Restaged(pet, at, map_id, instance_id));
        self.cut_cast_short(pet);
        self.place(pet, at, Some(now_ms), None);
        if let Some(c) = self.creatures.borrow_mut().get_mut(&pet) {
            c.map_id = map_id;
            c.instance_id = instance_id;
        }
        // As production `leg::halt_at`: a leg the pet had becomes a halt at the restage point.
        if self.legs.borrow().iter().any(|leg| leg.guid == pet) {
            self.park_leg(pet, at, map_id, instance_id);
        }
    }
}

impl Scenario {
    fn pet_is_casting(&self, pet: u64) -> bool {
        self.late_cast_completions.borrow().contains(&pet)
            || self
                .pet_autocasts
                .borrow()
                .get(&pet)
                .is_some_and(|autocast| autocast.casts_until_micros > self.now_micros.get())
    }

    fn cut_cast_short(&self, pet: u64) {
        if let Some(autocast) = self.pet_autocasts.borrow_mut().get_mut(&pet) {
            autocast.casts_until_micros = 0;
        }
    }
}

impl PetAutocastSink for Scenario {
    fn due_autocasters(&self, scope: &TickScope, now_micros: u64) -> Vec<u64> {
        let creatures = self.creatures.borrow();
        self.pet_autocasts
            .borrow()
            .iter()
            .filter(|(_, autocast)| autocast.due_micros <= now_micros)
            .filter(|(guid, _)| {
                creatures
                    .get(guid)
                    .is_none_or(|pet| scope.covers(pet.instance_id))
            })
            .map(|(guid, _)| *guid)
            .collect()
    }
    fn autocast_state(&self, pet: u64) -> AutocastState {
        let Some(creature) = self.creatures.borrow().get(&pet).copied() else {
            return AutocastState::Gone;
        };
        let owner_present = self
            .pet_owners
            .borrow()
            .get(&pet)
            .is_some_and(|owner| self.pet_owner(*owner).is_some());
        if self.corpses.borrow().contains(&pet)
            || !owner_present
            || creature.cannot_act
            || self.cc(pet).0
        {
            AutocastState::Held
        } else if self.pet_is_casting(pet) {
            AutocastState::Casting(self.pet_autocasts.borrow()[&pet].casts_until_micros)
        } else {
            AutocastState::Free
        }
    }
    fn autocasts(&self, pet: u64) -> Autocasts {
        let now_micros = self.now_micros.get();
        self.pet_bar_reads.borrow_mut().push(now_micros);
        let victim = self
            .fights
            .borrow()
            .iter()
            .find(|fight| fight.attacker == pet)
            .map(|fight| fight.victim);
        let autocasts = self.pet_autocasts.borrow();
        let autocast = &autocasts[&pet];
        let mut ready = Vec::new();
        let mut first_cooldown_end: Option<u64> = None;
        let mut spell_waits = false;
        for spell in &autocast.spells {
            let cooldown_end = autocast
                .cooldown_ends_micros
                .get(&spell.spell_id)
                .copied()
                .filter(|end| *end > now_micros);
            if let Some(end) = cooldown_end {
                first_cooldown_end = Some(first_cooldown_end.map_or(end, |first| first.min(end)));
            } else if spell.attack {
                ready.extend(victim.map(|victim| (spell.spell_id, victim)));
            } else if self.auras.borrow().contains(&(pet, spell.spell_id)) {
                spell_waits = true;
            } else {
                ready.push((spell.spell_id, pet));
            }
        }
        Autocasts::of(ready, first_cooldown_end, spell_waits)
    }
    fn autocast_roll(&self, _pet: u64) -> u32 {
        self.pet_autocast_rolls
            .borrow_mut()
            .pop_front()
            .unwrap_or(0)
    }
    fn start_autocast(&mut self, pet: u64, spell_id: u32, target: u64) -> Option<u64> {
        let now_micros = self.now_micros.get();
        let mut autocasts = self.pet_autocasts.borrow_mut();
        let autocast = autocasts.get_mut(&pet)?;
        let spell = *autocast
            .spells
            .iter()
            .find(|spell| spell.spell_id == spell_id)?;
        let ends_micros = now_micros + u64::from(spell.cast_ms) * 1_000;
        if spell.cast_ms > 0 {
            autocast.casts_until_micros = ends_micros;
        }
        if spell.cooldown_ms > 0 {
            autocast
                .cooldown_ends_micros
                .insert(spell_id, now_micros + u64::from(spell.cooldown_ms) * 1_000);
        }
        if !spell.attack {
            self.auras.borrow_mut().insert((target, spell_id));
        }
        self.autocasts_started
            .borrow_mut()
            .push((now_micros, (pet, spell_id, target)));
        Some(ends_micros)
    }
    fn set_autocast_due(&mut self, pet: u64, due_micros: u64) {
        if let Some(autocast) = self.pet_autocasts.borrow_mut().get_mut(&pet) {
            autocast.due_micros = due_micros;
        }
    }
    fn drop_autocaster(&mut self, pet: u64) {
        self.pet_autocasts.borrow_mut().remove(&pet);
    }
}

const WOLF: u64 = 0x0000_0000_0000_0BEE;
const PACK_MATE: u64 = WOLF + 1;
const FAR_MATE: u64 = WOLF + 2;
const HUNTER: u64 = 0x0000_0000_0000_0A11;
const RANGER: u64 = HUNTER + 1;
const MAGE: u64 = HUNTER + 2;
const IMP: u64 = 0x0000_0000_0000_1117;
const ESCORT: u64 = IMP + 1;
const NUKE: u32 = 100;
const HEAL: u32 = 101;
const DEBUFF: u32 = 102;
const BUFF: u32 = 103;
const BEASTS: u32 = 14;
const ALLIANCE: u32 = 1;
const MAP: u32 = 0;
const INSTANCE: u64 = 0;
const LEG_MS: u32 = 1000;
const HALF_WAY: u64 = 500_000;
const MOVE_FLAG_TURN_LEFT: u32 = 0x10;

/// Whether the segments `a`-`b` and `c`-`d` on the map plane touch.
fn crosses(a: (f32, f32), b: (f32, f32), c: (f32, f32), d: (f32, f32)) -> bool {
    let side = |p: (f32, f32), q: (f32, f32), r: (f32, f32)| {
        (q.0 - p.0) * (r.1 - p.1) - (q.1 - p.1) * (r.0 - p.0)
    };
    let (d1, d2) = (side(c, d, a), side(c, d, b));
    let (d3, d4) = (side(a, b, c), side(a, b, d));
    d1 * d2 <= 0.0 && d3 * d4 <= 0.0
}

fn p(x: f32, y: f32, z: f32) -> Point {
    Point { x, y, z }
}

fn catch_all() -> TickScope {
    TickScope::from_rows(crate::creatures::GLOBAL_TICK_INSTANCE, [])
}

fn wolf_mid_flight(now_micros: u64) -> Scenario {
    Scenario::new(now_micros)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .flying(WOLF, p(0.0, 0.0, 10.0), p(10.0, 0.0, 10.0), 0, LEG_MS)
}

fn idle_wolf(at: Point, wanders: bool) -> Scenario {
    Scenario::new(HALF_WAY)
        .creature(WOLF, at)
        .awake([WOLF])
        .home(WOLF, p(0.0, 0.0, 10.0), wanders)
}

#[test]
fn a_creature_mid_flight_is_drawn_on_its_leg_and_keeps_its_stored_start() {
    let mut w = wolf_mid_flight(HALF_WAY);
    let stored = w.at(WOLF);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(w.drawn(WOLF), p(5.0, 0.0, 10.0));
    let wolf = w.at(WOLF);
    assert_eq!(
        (wolf.at, wolf.grid, wolf.cell, wolf.last_move_ms),
        (stored.at, stored.grid, stored.cell, stored.last_move_ms),
        "a leg inside one cell leaves the stored pose at its start"
    );
    assert!(
        w.has_leg(WOLF),
        "a leg still in flight must keep playing; forgetting it strands the creature mid-route"
    );
}

#[test]
fn a_leg_writes_its_creature_where_it_enters_another_cell() {
    // x = 16.67 is a cell edge; at 1 s the 10 yd/s leg is drawn at x = 20.
    let mut w = Scenario::new(1_000_000)
        .creature(WOLF, p(10.0, 0.0, 10.0))
        .flying(WOLF, p(10.0, 0.0, 10.0), p(25.0, 0.0, 10.0), 0, 1_500);
    let tick = w.tick(false, catch_all());
    advance_legs(&mut w, &tick);
    let wolf = w.at(WOLF);
    assert_eq!(wolf.at, p(20.0, 0.0, 10.0));
    assert_eq!(wolf.grid, spatial::grid_cell(20.0, 0.0));
    assert!(w.has_leg(WOLF));
}

#[test]
fn a_pet_restaged_mid_leg_does_not_follow_its_old_leg() {
    let staged = p(100.0, 100.0, 10.0);
    let mut w = Scenario::new(1_000_000)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .flying(WOLF, p(0.0, 0.0, 10.0), p(10.0, 0.0, 10.0), 0, 1_500);
    w.restage(WOLF, staged, MAP + 1, INSTANCE, 1_000);
    w.advance_clock(1_000_000);
    let tick = w.tick(false, catch_all());
    advance_legs(&mut w, &tick);
    assert_eq!(w.at(WOLF).at, staged);
    assert_eq!(w.drawn(WOLF), staged);
}

#[test]
fn a_dedicated_firing_advances_only_its_instance_splines() {
    let start = p(0.0, 0.0, 10.0);
    let dest = p(10.0, 0.0, 10.0);
    let landed_by = (HALF_WAY / 1000) as u32;
    let mut w = Scenario::new(HALF_WAY)
        .creature(WOLF, start)
        .in_instance(WOLF, DEDICATED)
        .flying(WOLF, start, dest, 0, landed_by)
        .creature(PACK_MATE, start)
        .flying(PACK_MATE, start, dest, 0, landed_by);
    let tick = w.tick(false, TickScope::Only(DEDICATED));
    run_cycle(&mut w, tick);
    assert_eq!(w.at(WOLF).at, dest);
    assert_eq!(w.at(PACK_MATE).at, start);
    assert!(w.has_leg(PACK_MATE));

    let tick = w.tick(
        false,
        TickScope::from_rows(crate::creatures::GLOBAL_TICK_INSTANCE, [DEDICATED]),
    );
    run_cycle(&mut w, tick);
    assert_eq!(w.at(WOLF).at, dest);
    assert_eq!(w.at(PACK_MATE).at, dest);
}

#[test]
fn a_later_pass_reads_the_advanced_position_not_the_leg_start() {
    let mut w = wolf_mid_flight(HALF_WAY)
        .awake([WOLF])
        .route(WOLF, &[(1, p(-4.0, 0.0, 10.0)), (2, p(11.0, 0.0, 10.0))])
        .walking_to(WOLF, 99);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.seen_by_sweep.borrow().as_slice(),
        [(WOLF, p(0.0, 0.0, 10.0))],
        "the sweep runs before advance, so it still reads the leg start"
    );
    assert_eq!(
        w.effects().first().map(|e| e.dest),
        Some(p(11.0, 0.0, 10.0)),
        "later passes decide from the rendered position"
    );
}

fn formation_patrol() -> Scenario {
    let start = p(0.0, 0.0, 10.0);
    let mut w = Scenario::new(HALF_WAY)
        .creature(WOLF, start)
        .creature(PACK_MATE, p(-3.0, 0.0, 10.0))
        .awake([WOLF, PACK_MATE])
        .route(WOLF, &[(1, start), (2, p(0.0, 10.0, 10.0))])
        .walking_to(WOLF, 1)
        .route(PACK_MATE, &[(3, start), (4, p(20.0, 0.0, 10.0))]);
    w.formations
        .insert(PACK_MATE, (WOLF, 3.0, std::f32::consts::FRAC_PI_2));
    w
}

#[test]
fn a_formation_rotates_with_the_leader_and_arrives_on_its_clock() {
    let mut w = formation_patrol();
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    let effects = w.effects();
    assert_eq!(effects.len(), 2);
    assert_eq!(effects[1].guid, PACK_MATE);
    assert_eq!(effects[1].dest, p(-3.0, 10.0, 10.0));
    assert_eq!(effects[1].dur_ms, effects[0].dur_ms);
    assert_eq!(w.at(PACK_MATE).wp_target, 0);
}

/// A leader on a leg of `leader_yd`, with a member that finds no route from where it stands.
fn stuck_formation_member(leader_yd: f32) -> Scenario {
    formation_patrol()
        .route(
            WOLF,
            &[(1, p(0.0, 0.0, 10.0)), (2, p(0.0, leader_yd, 10.0))],
        )
        .detour(PACK_MATE, (-3.0, 0.0))
}

fn member_searches_after(w: &mut Scenario, micros: u64) -> usize {
    w.advance_clock(micros);
    w.searches.borrow_mut().clear();
    let tick = w.tick(true, catch_all());
    run_cycle(w, tick);
    let searches = w.searches.borrow();
    searches.iter().filter(|&&guid| guid == PACK_MATE).count()
}

#[test]
fn a_formation_member_without_a_route_searches_every_three_seconds_and_then_rejoins() {
    let mut w = stuck_formation_member(40.0);
    let firings: Vec<usize> = (0..13)
        .map(|n| member_searches_after(&mut w, if n == 0 { 0 } else { 500_000 }))
        .collect();
    assert_eq!(firings, [1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1]);
    assert!(!w.has_leg(PACK_MATE));

    w.detours.borrow_mut().remove(&PACK_MATE);
    assert_eq!(member_searches_after(&mut w, 2_999_000), 0);
    assert_eq!(member_searches_after(&mut w, 1_000), 1);
    assert!(w.has_leg(PACK_MATE));
}

#[test]
fn a_formation_member_without_a_route_searches_again_when_its_leader_starts_a_new_leg() {
    let mut w = stuck_formation_member(5.0);
    assert_eq!(member_searches_after(&mut w, 0), 1);
    assert_eq!(member_searches_after(&mut w, 1_999_000), 0);
    w.detours.borrow_mut().remove(&PACK_MATE);
    assert_eq!(member_searches_after(&mut w, 1_000), 1);
    assert!(w.has_leg(PACK_MATE));
}

#[test]
fn formation_catch_up_measures_three_dimensions_to_the_drawn_leader() {
    for (height, teleport) in [(110.0, true), (109.99, false)] {
        let mut w = wolf_mid_flight(HALF_WAY)
            .creature(PACK_MATE, p(5.0, 0.0, height))
            .facing(PACK_MATE, 1.0)
            .awake([WOLF, PACK_MATE]);
        w.formations.insert(PACK_MATE, (WOLF, 3.0, 0.0));
        let tick = w.tick(false, catch_all());
        run_cycle(&mut w, tick);
        let effects = w.effects();
        assert_eq!(effects.len(), 1);
        let leg = effects[0];
        assert_eq!(leg.dur_ms == 0, teleport);
        if teleport {
            assert_eq!(leg.dest, p(5.0, 0.0, 10.0));
            assert_eq!(w.at(PACK_MATE).at, leg.dest);
            assert_eq!(w.at(PACK_MATE).orientation, 0.0);
        } else {
            assert_eq!(leg.dest, p(13.0, 0.0, 10.0));
        }
    }
}

#[test]
fn formation_member_turns_on_landing_even_after_the_leader_stops() {
    let mut w = wolf_mid_flight(HALF_WAY)
        .creature(PACK_MATE, p(0.0, -10.0, 10.0))
        .awake([WOLF, PACK_MATE]);
    w.formations.insert(PACK_MATE, (WOLF, 0.0, 0.0));
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    let leg = w.effects()[0];
    assert!(leg.facing && leg.facing_angle == 0.0);
    assert!(w.at(PACK_MATE).orientation > 0.7);
    w.advance_clock(u64::from(leg.dur_ms) * 1000);
    let tick = w.tick(false, catch_all());
    advance_legs(&mut w, &tick);
    assert_eq!(w.at(PACK_MATE).orientation, 0.0);
    assert!(!w.has_leg(WOLF));
}

#[test]
fn formation_evade_samples_the_slot_once_even_when_already_at_spawn() {
    let spawn = p(5.0, 0.0, 10.0);
    let mut w = wolf_mid_flight(HALF_WAY)
        .creature(PACK_MATE, spawn)
        .home(PACK_MATE, spawn, true)
        .awake([PACK_MATE]);
    w.formations
        .insert(PACK_MATE, (WOLF, 2.0, std::f32::consts::FRAC_PI_2));
    w.evade(PACK_MATE);
    w.advance_clock(HALF_WAY);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    assert!(near(w.effects()[0].dest, p(5.0, 2.0, 10.0), 1e-5));
    w.advance_clock(HALF_WAY);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    assert!(!IdleSink::returning_home(&w, PACK_MATE));
    assert_eq!(w.return_home_of(PACK_MATE).unwrap().at, spawn);
}

#[test]
fn formation_evade_uses_a_stationary_leaders_facing_only_in_its_instance() {
    for instance in [INSTANCE, INSTANCE + 1] {
        let mut w = formation_patrol()
            .facing(WOLF, std::f32::consts::FRAC_PI_2)
            .in_instance(WOLF, instance)
            .home(PACK_MATE, p(-3.0, 0.0, 10.0), false);
        w.formations.insert(PACK_MATE, (WOLF, 2.0, 0.0));
        w.evade(PACK_MATE);
        if instance == INSTANCE {
            assert!(near(
                w.formation_reset(PACK_MATE).unwrap(),
                p(0.0, 2.0, 10.0),
                1e-5
            ));
        } else {
            assert!(!IdleSink::returning_home(&w, PACK_MATE));
        }
    }
}

#[test]
fn formation_members_wait_while_rooted_engaged_or_separated_by_instance() {
    for mut w in [
        formation_patrol().rooted(PACK_MATE),
        formation_patrol().fighting(PACK_MATE),
        formation_patrol().in_instance(PACK_MATE, INSTANCE + 1),
        formation_patrol().fighting(WOLF),
    ] {
        let tick = w.tick(false, catch_all());
        run_cycle(&mut w, tick);
        assert!(!w.has_leg(PACK_MATE));
    }
}

#[test]
fn a_late_follower_caps_its_speed_and_ignores_a_combat_leg() {
    for fighting in [false, true] {
        let mut w = wolf_mid_flight(HALF_WAY)
            .creature(PACK_MATE, p(0.0, 0.0, 10.0))
            .awake([WOLF, PACK_MATE]);
        w.formations.insert(PACK_MATE, (WOLF, 0.0, 0.0));
        if fighting {
            w = w.fighting(WOLF);
        }
        let tick = w.tick(false, catch_all());
        run_cycle(&mut w, tick);
        if fighting {
            assert!(!w.has_leg(PACK_MATE));
        } else {
            let effects = w.effects();
            let leg = effects.iter().find(|leg| leg.guid == PACK_MATE).unwrap();
            assert_eq!(leg.dest, p(10.0, 0.0, 10.0));
            assert_eq!(
                leg.dur_ms,
                (10_000.0 / (1.3 * w.speed_of(PACK_MATE, Gait::Run))) as u32
            );
        }
    }
}

#[test]
fn the_patrol_pass_skips_a_wanderer_until_it_gets_a_route() {
    let at = p(0.0, 0.0, 10.0);
    let w = idle_wolf(at, true);
    let active = Awake::from_iter([WOLF]);
    let tick = w.tick(false, catch_all());
    assert!(idle_order(&w, &tick, &active, None).is_empty());
    assert_eq!(idle_order(&w, &tick, &active, Some(&catch_all())).len(), 1);
    let w = w.route(WOLF, &[(1, at), (2, p(10.0, 0.0, 10.0))]);
    assert_eq!(idle_order(&w, &tick, &active, None).len(), 1);
}

#[test]
fn a_patrolling_creature_walks_the_next_segment_of_its_route() {
    let route = [(1, p(0.0, 0.0, 10.0)), (2, p(10.0, 0.0, 10.0))];
    let mut w = Scenario::new(HALF_WAY)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .awake([WOLF])
        .route(WOLF, &route)
        .walking_to(WOLF, 1);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    let now_ms = (HALF_WAY / 1000) as u32;
    let grid = spatial::grid_cell(0.0, 0.0);
    assert_eq!(
        w.effects(),
        [MoveEffect {
            guid: WOLF,
            start: p(0.0, 0.0, 10.0),
            dest: p(10.0, 0.0, 10.0),
            dur_ms: 4000,
            spline_id: now_ms,
            run: false,
            map_id: MAP,
            instance_id: INSTANCE,
            grid,
            cell: spatial::grid_cell_id(grid.0, grid.1),
            facing: false,
            facing_angle: 0.0,
        }],
        "a patroller walks one route segment at walk pace"
    );
    assert_eq!(
        (w.at(WOLF).wp_target, w.at(WOLF).leg_ends_ms),
        (2, now_ms + 4000),
        "the cursor advances to the target waypoint and the leg is held to completion"
    );
}

fn patroller_out_of_reach() -> Scenario {
    let route = [(1, p(0.0, 0.0, 10.0)), (2, p(10.0, 0.0, 10.0))];
    Scenario::new(HALF_WAY)
        .creature(WOLF, p(0.0, 100.0, 10.0))
        .awake([WOLF])
        .route(WOLF, &route)
        .walking_to(WOLF, 1)
}

#[test]
fn a_patroller_out_of_reach_walks_round_a_corner_in_one_held_leg() {
    let mut w = patroller_out_of_reach().detour(WOLF, (75.0, 0.0));
    fire(&mut w, 0);
    let walk = w.effects()[0];
    assert_eq!(
        (walk.dest, walk.run, walk.dur_ms),
        (p(0.0, 0.0, 10.0), false, 80_001),
        "125 yd to the corner and 75 yd on, at walk pace"
    );
    let ends_ms = (HALF_WAY / 1000) as u32 + walk.dur_ms;
    assert_eq!(w.at(WOLF).leg_ends_ms, ends_ms);

    for _ in 0..4 {
        fire(&mut w, 500_000);
    }
    assert_eq!((w.effects().len(), w.searches.borrow().len()), (1, 1));
}

// The navigation grid has one floor and gaps. A guard on a city wall stood still for good.
#[test]
fn a_patroller_with_no_way_to_its_point_walks_straight_there_and_on() {
    let mut w = patroller_out_of_reach().detour(WOLF, (0.0, 100.0));
    fire(&mut w, 0);
    let walk = w.effects()[0];
    assert_eq!((walk.dest, walk.dur_ms), (p(0.0, 0.0, 10.0), 40_001));

    fire(&mut w, 40_001_000);
    fire(&mut w, 500_000);
    assert_eq!(w.at(WOLF).at, p(0.0, 0.0, 10.0));
    assert_eq!(
        (w.effects().len(), w.effects()[1].dest),
        (2, p(10.0, 0.0, 10.0)),
        "it reached the point and took the next one"
    );
}

#[test]
fn a_patroller_reaches_a_point_above_the_ground_and_goes_on() {
    let route = [(1, p(20.0, 0.0, 36.0)), (2, p(0.0, 0.0, 10.0))];
    let mut w = Scenario::new(HALF_WAY)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .awake([WOLF])
        .route(WOLF, &route)
        .walking_to(WOLF, 1)
        .ground(10.0);
    fire(&mut w, 0);
    let ms = w.effects()[0].dur_ms;
    fire(&mut w, u64::from(ms) * 1000);
    fire(&mut w, 500_000);
    let dests: Vec<_> = w.effects().iter().map(|leg| leg.dest).collect();
    assert_eq!(dests, [p(20.0, 0.0, 10.0), p(0.0, 0.0, 10.0)]);
}

#[test]
fn a_patroller_that_flies_reaches_a_point_forty_yards_above_ground_and_goes_on() {
    let high = p(20.0, 0.0, 50.0);
    let next = p(20.0, 0.0, 30.0);
    let mut w = Scenario::new(HALF_WAY)
        .creature(WOLF, p(0.0, 0.0, 20.0))
        .awake([WOLF])
        .route(WOLF, &[(1, high), (2, next)])
        .walking_to(WOLF, 1)
        .ground(10.0);
    w.flyers.insert(WOLF);
    fire(&mut w, 0);
    let first = w.effects()[0];
    assert_eq!(first.dest, high);
    fire(&mut w, u64::from(first.dur_ms) * 1000);
    fire(&mut w, 500_000);
    assert_eq!((w.effects()[1].start, w.effects()[1].dest), (high, next));
}

#[test]
fn a_patroller_that_flies_splits_a_long_climb_on_the_line() {
    let high = p(120.0, 0.0, 170.0);
    let start = p(0.0, 0.0, 10.0);
    let mut w = Scenario::new(HALF_WAY)
        .creature(WOLF, start)
        .awake([WOLF])
        .route(WOLF, &[(1, high), (2, start)])
        .walking_to(WOLF, 1)
        .ground(10.0);
    w.flyers.insert(WOLF);
    fire(&mut w, 0);
    let first = w.effects()[0];
    assert!(dist_sq(first.dest, p(67.2, 0.0, 99.6)) < 0.0001);
    fire(&mut w, u64::from(first.dur_ms) * 1000);
    fire(&mut w, 500_000);
    assert_eq!(
        (w.effects()[1].start, w.effects()[1].dest),
        (first.dest, high)
    );
    assert!(w.searches.borrow().is_empty());
}

#[test]
fn a_patroller_that_flies_stays_aloft_while_it_waits_at_a_point() {
    let mut w = patroller_at_its_first_point(Waypoint {
        wait_ms: 5_000,
        wander_yd: 3.0,
        ..Waypoint::passing(1, p(0.0, 0.0, 10.0))
    })
    .ground(0.0)
    .rolls([0, u32::MAX, 6, 8]);
    w.flyers.insert(WOLF);
    fire(&mut w, 0);
    fire(&mut w, 1_000_000);
    assert_eq!(w.effects()[0].dest, p(3.0, 0.0, 10.0));
    fire(&mut w, 4_000_000);
    assert_eq!(w.effects()[1].dest, p(0.0, 0.0, 10.0));
    assert!(w.searches.borrow().is_empty());
}

#[test]
fn a_stop_on_a_long_walk_stands_where_the_client_draws_it() {
    let mut w = patroller_out_of_reach().detour(WOLF, (75.0, 0.0));
    fire(&mut w, 0);
    w.advance_clock(10_000_000);
    let leg = w.legs.borrow()[0].clone();
    let stop = stop_on_leg(&w, &leg, w.now_micros.get()).expect("a finite stop");
    assert!(near(stop.at, p(15.0, 80.0, 10.0), 0.1), "25 of 125 yd");
}

#[test]
fn a_root_a_fear_and_a_fight_end_a_long_walk_at_once() {
    let at = p(0.0, 75.0, 10.0);
    let mid_walk = || {
        let mut w = patroller_out_of_reach();
        fire(&mut w, 0);
        w.advance_clock(10_000_000);
        w
    };

    let mut rooted = mid_walk().rooted(WOLF);
    run_once(&mut rooted);
    let halt = rooted.effects()[1];
    assert!(near(halt.dest, at, 0.1) && halt.dur_ms == 0);
    rooted.frozen.borrow_mut().clear();
    fire(&mut rooted, 500_000);
    let on = rooted.effects()[2];
    assert!(near(on.start, at, 0.1) && on.dest == p(0.0, 0.0, 10.0));

    let by_a_hunter = || mid_walk().player(HUNTER, p(20.0, 75.0, 10.0));
    let mut feared = (by_a_hunter().feared_by(WOLF, HUNTER)).rolls([u32::MAX / 2, 0]);
    run_once(&mut feared);
    let flight = feared.effects()[1];
    assert!(near(flight.start, at, 0.1) && flight.run && flight.dest.x < at.x);

    let mut fighting = by_a_hunter().attacking(WOLF, HUNTER);
    run_once(&mut fighting);
    let chase = fighting.effects()[1];
    assert!(near(chase.start, at, 0.1) && chase.run && chase.dest.x > at.x);
}

fn patroller_at_its_first_point(first: Waypoint) -> Scenario {
    Scenario::new(HALF_WAY)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .awake([WOLF])
        .detailed_route(WOLF, &[first, Waypoint::passing(2, p(10.0, 0.0, 10.0))])
        .walking_to(WOLF, 1)
}

fn fire(w: &mut Scenario, after_micros: u64) {
    w.advance_clock(after_micros);
    let tick = w.tick(true, catch_all());
    run_cycle(w, tick);
}

#[test]
fn command_60_delays_the_named_point_and_only_wraps_a_repeating_route() {
    for repeat in [false, true] {
        let mut w = Scenario::new(HALF_WAY)
            .creature(WOLF, p(0.0, 0.0, 10.0))
            .awake([WOLF])
            .detailed_route(
                WOLF,
                &[
                    Waypoint::passing(1, p(10.0, 0.0, 10.0)),
                    Waypoint {
                        script_id: 7,
                        ..Waypoint::passing(2, p(0.0, 0.0, 10.0))
                    },
                ],
            );
        assert!(EventAiWorld::apply_eventai_movement(
            &mut w,
            WOLF,
            MovementOperation::StartWaypoints(eventai::StartWaypoints {
                origin: 0,
                point: 2,
                delay_ms: 500,
                repeat,
                guid: 0,
                entry: 0,
            })
        ));
        fire(&mut w, 0);
        assert!(w.movement_scripts.borrow().is_empty());
        fire(&mut w, 500_000);
        assert_eq!(w.at(WOLF).wp_target, u64::from(repeat));
        assert_eq!(w.effects().is_empty(), !repeat);
        fire(&mut w, 100_000);
        assert_eq!(*w.movement_scripts.borrow(), [(WOLF, 7)]);
    }
}

#[test]
fn a_patroller_arriving_at_a_waypoint_faces_waits_and_starts_its_script() {
    let mut w = patroller_at_its_first_point(Waypoint {
        wait_ms: 3000,
        facing: Some(1.5),
        script_id: 7,
        ..Waypoint::passing(1, p(0.0, 0.0, 10.0))
    });
    fire(&mut w, 0);

    let now_ms = (HALF_WAY / 1000) as u32;
    let turns: Vec<_> = w
        .effects()
        .iter()
        .map(|e| (e.facing, e.facing_angle))
        .collect();
    assert_eq!(
        (
            turns,
            w.at(WOLF).wp_target,
            w.at(WOLF).leg_ends_ms,
            w.movement_scripts.borrow().clone(),
            w.patrol_progress(WOLF).reached,
        ),
        (vec![(true, 1.5)], 2, now_ms + 3000, vec![(WOLF, 7)], 1),
        "arrival turns to the point's facing, holds for its wait and starts its script once"
    );

    fire(&mut w, 1_000_000);
    assert_eq!(w.effects().len(), 1, "a waiting patrol throws nothing");

    fire(&mut w, 2_000_000);
    assert_eq!(
        w.effects().last().map(|e| e.dest),
        Some(p(10.0, 0.0, 10.0)),
        "the wait over, it walks to the next point"
    );
}

#[test]
fn a_patroller_wanders_around_a_waypoint_for_its_wait_then_returns_and_goes_on() {
    let mut w = patroller_at_its_first_point(Waypoint {
        wait_ms: 5000,
        wander_yd: 3.0,
        ..Waypoint::passing(1, p(0.0, 0.0, 10.0))
    })
    .rolls([0, u32::MAX, 6, 8]);
    fire(&mut w, 0);
    assert_eq!(
        (w.effects().len(), w.at(WOLF).wp_target),
        (0, 1),
        "arrival starts the wander and keeps the cursor on the point"
    );

    fire(&mut w, 500_000);
    assert!(w.effects().is_empty(), "the first step waits a second");
    fire(&mut w, 500_000);
    assert_eq!(
        w.effects().last().map(|e| e.dest),
        Some(p(3.0, 0.0, 10.0)),
        "it wanders within the point's distance"
    );

    fire(&mut w, 4_000_000);
    assert_eq!(w.effects().last().unwrap().dur_ms, 1000);
    assert_eq!(
        w.effects().last().map(|e| e.dest),
        Some(p(0.0, 0.0, 10.0)),
        "the wait over, it walks back to the point"
    );

    fire(&mut w, 1_000_000);
    let now_ms = (w.now_micros.get() / 1000) as u32;
    assert_eq!(
        (w.at(WOLF).wp_target, w.at(WOLF).leg_ends_ms),
        (2, now_ms + 1000),
        "back at the point, it stands a second before the next leg"
    );
}

#[test]
fn a_waypoint_wander_rests_after_landing_then_counts_steps_by_radius() {
    for (radius, steps) in [(1.0, 2), (3.0, 8)] {
        let mut w = patroller_at_its_first_point(Waypoint {
            wait_ms: 30_000,
            wander_yd: radius,
            ..Waypoint::passing(1, p(0.0, 0.0, 10.0))
        })
        .rolls([0, u32::MAX, 0, 8, 0, 0]);
        fire(&mut w, 0);
        fire(&mut w, 1_000_000);
        assert_eq!(w.patrol_progress(WOLF).wander_steps, steps);
        let travel_ms = w.effects()[0].dur_ms;
        fire(&mut w, u64::from(travel_ms + 3999) * 1000);
        assert_eq!(w.effects().len(), 1);
        fire(&mut w, 1000);
        assert_eq!(w.effects().len(), 2);
        assert_eq!(w.patrol_progress(WOLF).wander_steps, steps - 1);
        let now_ms = (w.now_micros.get() / 1000) as u32;
        assert_eq!(w.at(WOLF).leg_ends_ms, now_ms + travel_ms + 50);
    }
}

#[test]
fn a_patroller_outside_every_active_cell_stays_frozen_on_its_route() {
    let route = [(1, p(0.0, 0.0, 10.0)), (2, p(10.0, 0.0, 10.0))];
    let mut w = Scenario::new(HALF_WAY)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .route(WOLF, &route)
        .walking_to(WOLF, 1);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert!(
        w.effects().is_empty() && w.at(WOLF).wp_target == 1,
        "an unseen creature costs nothing and keeps its route state"
    );
}

#[test]
fn a_displaced_creature_runs_home_one_firing_at_a_time() {
    let mut w = idle_wolf(p(0.0, 20.0, 10.0), false);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    let effect = w.effects()[0];
    assert_eq!(
        (effect.dest, effect.run, effect.dur_ms),
        (p(0.0, 16.5, 10.0), true, 500),
        "the walk home is one firing's run toward the post"
    );
}

#[test]
fn a_creature_that_runs_home_does_not_also_wander_in_the_same_firing() {
    let mut w = idle_wolf(p(0.0, 20.0, 10.0), true).rolls([0, 0, 0]);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.effects().len(),
        1,
        "one leg per firing: two would share a spline id"
    );
    assert!(w.effects()[0].run, "walking home wins over loitering");
}

#[test]
fn a_creature_that_reaches_home_loiters_again() {
    let mut w = idle_wolf(p(0.0, 16.0, 10.0), true).rolls([0, 0, 0, 0]);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);
    w.advance_clock(500_000);

    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.at(WOLF).at,
        p(0.0, 12.5, 10.0),
        "the second cycle must advance the creature onto the leg it was given, not re-issue it"
    );
    assert!(
        !w.effects()[1].run,
        "a creature back home loiters at walk pace"
    );
}

#[test]
fn a_ground_wanderer_rests_after_landing_then_takes_short_steps() {
    let mut w = idle_wolf(p(0.0, 0.0, 10.0), true)
        .wander_distance(WOLF, WANDER_RADIUS)
        .rolls([0, u32::MAX, 0, 2, 0, 0]);
    fire(&mut w, 0);
    let effect = w.effects()[0];
    assert_eq!(
        (effect.dest, effect.run, effect.dur_ms),
        (p(WANDER_RADIUS, 0.0, 10.0), false, 2401)
    );
    fire(&mut w, 6_400_000);
    assert_eq!(w.effects().len(), 1);
    fire(&mut w, 1000);
    assert_eq!(w.effects().len(), 2);
    assert_eq!(
        w.at(WOLF).leg_ends_ms,
        (HALF_WAY / 1000) as u32 + 6401 + 2401 + 50
    );
}

#[test]
fn a_dozing_pass_ends_a_leg_and_sets_no_creature_off() {
    let mut w = idle_wolf(p(0.0, 0.0, 10.0), true)
        .wander_distance(WOLF, WANDER_RADIUS)
        .rolls([0, u32::MAX, 0, 2, 0, 0]);
    fire(&mut w, 0);
    assert!(w.has_leg(WOLF));
    for _ in 0..3 {
        w.now_micros.set(w.now_micros.get() + 4_000_000);
        let tick = TickContext {
            dozing: true,
            ..w.tick(true, catch_all())
        };
        run_cycle(&mut w, tick);
    }
    assert!(!w.has_leg(WOLF));
    assert_eq!(w.effects().len(), 1);
    fire(&mut w, 0);
    assert_eq!(w.effects().len(), 2, "the first pass after the doze");
}

#[test]
fn a_random_spawn_walks_at_one_second_without_waiting_for_sense() {
    let mut w = idle_wolf(p(0.0, 0.0, 10.0), true)
        .mid_leg(WOLF, (HALF_WAY / 1000) as u32 + 1000)
        .rolls([0, u32::MAX, 0, 0]);
    for ms in [500, 1000] {
        w.advance_clock(500_000);
        let tick = w.tick(false, catch_all());
        run_cycle(&mut w, tick);
        assert_eq!(w.effects().len(), usize::from(ms == 1000));
    }
}

#[test]
fn loitering_waits_for_a_sense_firing_but_walking_home_does_not() {
    let mut loiterer = idle_wolf(p(0.0, 0.0, 10.0), true).rolls([0, u32::MAX, 0, 0]);
    let tick = loiterer.tick(false, catch_all());
    run_cycle(&mut loiterer, tick);

    let mut displaced = idle_wolf(p(0.0, 20.0, 10.0), false);
    let tick = displaced.tick(false, catch_all());
    run_cycle(&mut displaced, tick);

    assert_eq!(
        (loiterer.effects().len(), displaced.effects().len()),
        (0, 1),
        "the hop chance rolls per sense firing; the walk home steps every firing"
    );
}

#[test]
fn the_wanderers_of_a_slice_set_off_one_beat_at_a_time() {
    let wolves: Vec<u64> = (0..8).map(|n| WOLF + n * 4).collect();
    let mut w = Scenario::new(HALF_WAY)
        .awake(wolves.clone())
        .rolls((1..1000u32).map(|n| n.wrapping_mul(2_654_435_761)));
    for (n, &wolf) in wolves.iter().enumerate() {
        let home = p(n as f32 * 50.0, 0.0, 10.0);
        w = w.creature(wolf, home).home(wolf, home, true);
    }
    // The clock stands still, so a wolf that set off stays on its leg.
    let departed: Vec<usize> = (0..8)
        .map(|cycle| {
            let tick = TickContext {
                beat: Some(IdleBeat { cycle }),
                ..w.tick(cycle == 0, catch_all())
            };
            run_cycle(&mut w, tick);
            w.effects().len()
        })
        .collect();
    assert_eq!(departed, [1, 2, 3, 4, 5, 6, 7, 8]);
}

#[test]
fn an_idle_creature_that_holds_its_post_never_loiters() {
    let mut w = idle_wolf(p(0.0, 0.0, 10.0), false).rolls([0, 0, 0]);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert!(
        w.effects().is_empty(),
        "an IDLE-movement creature stays on its post"
    );
}

#[test]
fn a_flying_wanderer_circles_at_spawn_height_and_resumes_after_landing() {
    let mut w = idle_wolf(p(0.0, 0.0, 10.0), true)
        .wander_distance(WOLF, 4.0)
        .ground(-2.0);
    w.flyers.insert(WOLF);
    run_once(&mut w);
    let first = w.legs.borrow()[0].clone();
    assert!(first.run);
    assert_eq!(first.waypoints.len(), 8);
    for &(x, y, z) in &first.waypoints {
        assert_eq!(z, 10.0);
        assert!((x.hypot(y) - 4.0).abs() < 0.2);
    }
    w.advance_clock(500_000);
    run_once(&mut w);
    assert_eq!(w.effects().len(), 1);
    w.advance_clock(u64::from(first.dur_ms) * 1000);
    run_once(&mut w);
    let next = w.legs.borrow()[0].clone();
    assert!((next.start.x - first.dest.x).hypot(next.start.y - first.dest.y) < 0.00001);
    assert_eq!(next.start.z, first.dest.z);
    assert!((next.waypoints[0].0 - 4.0).abs() < 0.2);
    assert!(next.waypoints[0].1.abs() < 0.2);
}

#[test]
fn a_spawns_wander_distance_is_the_radius_it_loiters_in() {
    let mut w = idle_wolf(p(0.0, 0.0, 10.0), true)
        .wander_distance(WOLF, 3.0)
        .rolls([0, u32::MAX, 0, 0]);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    let effect = w.effects()[0];
    assert_eq!((effect.dest, effect.run), (p(3.0, 0.0, 10.0), false));
}

#[test]
fn a_creature_inside_a_wander_distance_longer_than_the_leash_is_home() {
    let mut w = idle_wolf(p(0.0, 20.0, 10.0), true)
        .wander_distance(WOLF, 25.0)
        .rolls([0, u32::MAX, 0, 0]);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert!(
        !w.effects()[0].run,
        "20 yd out is past the default leash and inside a 25 yd wander"
    );
}

#[test]
fn a_creature_with_a_leg_still_in_flight_starts_no_new_leg() {
    let now_ms = (HALF_WAY / 1000) as u32;
    let route = [(1, p(0.0, 0.0, 10.0)), (2, p(10.0, 0.0, 10.0))];
    let mut patroller = Scenario::new(HALF_WAY)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .awake([WOLF])
        .route(WOLF, &route)
        .walking_to(WOLF, 1)
        .mid_leg(WOLF, now_ms + 1);
    let tick = patroller.tick(true, catch_all());
    run_cycle(&mut patroller, tick);

    let mut loiterer = idle_wolf(p(0.0, 0.0, 10.0), true)
        .mid_leg(WOLF, now_ms + 1)
        .rolls([0, 0, 0]);
    let tick = loiterer.tick(true, catch_all());
    run_cycle(&mut loiterer, tick);

    assert!(
        patroller.effects().is_empty() && loiterer.effects().is_empty(),
        "a leg still animating is not re-thrown"
    );
}

/// The Realm time, in microseconds, at which the 32-bit millisecond clock starts from zero again.
const CLOCK_WRAP: u64 = 419 * (1 << 32) * 1000;
const DAY: u64 = 86_400_000_000;

#[test]
fn a_creature_with_a_finished_leg_moves_again_after_the_clock_wraps() {
    let route = [(1, p(0.0, 0.0, 10.0)), (2, p(10.0, 0.0, 10.0))];
    let ended = CLOCK_WRAP - 5_000_000;
    // Zero is no leg, also when the clock is a moment before zero.
    let cases = [
        ((ended / 1000) as u32, CLOCK_WRAP),
        ((ended / 1000) as u32, CLOCK_WRAP + 1_000_000),
        ((ended / 1000) as u32, ended + 25 * DAY),
        ((ended / 1000) as u32, ended + 49 * DAY),
        (0, ended),
        (0, CLOCK_WRAP + 1_000_000),
        (0, CLOCK_WRAP + 25 * DAY),
    ];
    for (leg_ends_ms, now) in cases {
        let mut patroller = Scenario::new(now)
            .creature(WOLF, p(0.0, 0.0, 10.0))
            .awake([WOLF])
            .route(WOLF, &route)
            .walking_to(WOLF, 1)
            .mid_leg(WOLF, leg_ends_ms);
        let tick = patroller.tick(true, catch_all());
        run_cycle(&mut patroller, tick);
        assert_eq!(
            patroller.effects().len(),
            1,
            "an end of {leg_ends_ms} holds a patroller at {now}"
        );
    }
}

#[test]
fn a_patrol_leg_runs_across_the_clock_wrap() {
    let route = [(1, p(0.0, 0.0, 10.0)), (2, p(10.0, 0.0, 10.0))];
    let mut w = Scenario::new(CLOCK_WRAP - 1_000_000)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .awake([WOLF])
        .route(WOLF, &route)
        .walking_to(WOLF, 1);
    fire(&mut w, 0);
    let travel = u64::from(w.effects()[0].dur_ms) * 1000;
    assert!(travel > 2_000_000, "the leg lands after the wrap");

    fire(&mut w, 500_000);
    fire(&mut w, 500_000);
    fire(&mut w, travel - 1_001_000);
    assert_eq!(w.effects().len(), 1, "it finishes the leg first");
    fire(&mut w, 1_000);
    assert_eq!(w.effects().len(), 2, "then it takes the next one");
}

#[test]
fn an_engaged_or_suppressed_creature_is_moved_by_no_idle_behavior() {
    let route = [(1, p(0.0, 0.0, 10.0)), (2, p(10.0, 0.0, 10.0))];
    let holds: [fn(Scenario, u64) -> Scenario; 2] = [Scenario::fighting, Scenario::rooted];
    for held in holds {
        for patrols in [true, false] {
            let mut w = Scenario::new(HALF_WAY)
                .creature(WOLF, p(0.0, 20.0, 10.0))
                .awake([WOLF])
                .home(WOLF, p(0.0, 0.0, 10.0), true);
            if patrols {
                w = w.route(WOLF, &route).walking_to(WOLF, 1);
            }
            let mut w = held(w, WOLF);
            let tick = w.tick(true, catch_all());
            run_cycle(&mut w, tick);

            assert!(
                w.effects().is_empty(),
                "an idle mover throws no leg while chasing or feared (patrols={patrols})"
            );
            if patrols {
                assert_eq!(
                    w.at(WOLF).wp_target,
                    1,
                    "a held creature keeps its route state"
                );
            }
        }
    }
}

#[test]
fn a_leg_lands_on_the_ground_under_its_destination() {
    let mut snapped = idle_wolf(p(0.0, 20.0, 10.0), false).ground(42.0);
    let tick = snapped.tick(true, catch_all());
    run_cycle(&mut snapped, tick);

    assert_eq!(
        (snapped.effects()[0].dest.z, {
            let mut off_slice = idle_wolf(p(0.0, 20.0, 10.0), false);
            let tick = off_slice.tick(true, catch_all());
            run_cycle(&mut off_slice, tick);
            off_slice.effects()[0].dest.z
        }),
        (42.0, 10.0),
        "a leg lands on imported ground, else at the post's height"
    );
}

#[test]
fn a_blocked_walk_home_goes_around_instead_of_through() {
    let mut w = idle_wolf(p(0.0, 20.0, 10.0), false).detour(WOLF, (20.0, 20.0));
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.effects()[0].dest,
        p(3.5, 20.0, 10.0),
        "the walk home follows the navigation detour"
    );
}

#[test]
fn an_arrived_creature_stops_on_its_destination_and_the_leg_is_forgotten() {
    let mut w = wolf_mid_flight(LEG_MS as u64 * 1000);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.at(WOLF).at,
        p(10.0, 0.0, 10.0),
        "an arrived creature must land exactly on its destination"
    );
    assert!(
        !w.has_leg(WOLF),
        "a landed leg that is not forgotten replays forever and the creature never goes idle"
    );
}

#[test]
fn retained_waypoints_cross_a_short_segment_and_turn_in_one_firing() {
    let mut w = Scenario::new(1_000_000)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .flying(WOLF, p(0.0, 0.0, 10.0), p(0.5, 7.0, 10.0), 0, 7_500);
    w.legs.borrow_mut()[0].waypoints = vec![(0.5, 0.0, 10.0), (0.5, 7.0, 10.0)];
    let tick = w.tick(false, catch_all());
    advance_legs(&mut w, &tick);
    assert_eq!(w.drawn(WOLF), p(0.5, 0.5, 10.0));
    assert!(w.has_leg(WOLF));
    assert!(
        w.effects().is_empty(),
        "crossing a waypoint must not replace the client path"
    );
    w.advance_clock(6_500_000);
    let tick = w.tick(false, catch_all());
    advance_legs(&mut w, &tick);
    assert_eq!(w.at(WOLF).at, p(0.5, 7.0, 10.0));
    assert!(!w.has_leg(WOLF));
}

// 7.5 yd at 1 yd/s: at 1 s the wolf is drawn at (0.5, 0.5), and one firing ago at (0.5, 0).
fn wolf_turning_up_a_path() -> Scenario {
    let w = Scenario::new(1_000_000)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .flying(WOLF, p(0.0, 0.0, 10.0), p(0.5, 7.0, 10.0), 0, 7_500);
    w.legs.borrow_mut()[0].waypoints = vec![(0.5, 0.0, 10.0), (0.5, 7.0, 10.0)];
    w
}

#[test]
fn a_new_obstruction_halts_a_path_where_it_was_drawn_one_firing_ago() {
    let mut w = wolf_turning_up_a_path();
    w.walls
        .borrow_mut()
        .push((p(0.0, 0.25, 10.0), p(1.0, 0.25, 10.0)));
    let tick = w.tick(false, catch_all());
    advance_legs(&mut w, &tick);
    assert_eq!(w.at(WOLF).at, p(0.5, 0.0, 10.0));
    assert_eq!(w.effects()[0].dest, p(0.5, 0.0, 10.0));
    assert_eq!(w.effects()[0].dur_ms, 0);
}

#[test]
fn a_door_that_shut_behind_a_walker_does_not_halt_it() {
    let mut w = wolf_turning_up_a_path();
    w.walls
        .borrow_mut()
        .push((p(0.25, -1.0, 10.0), p(0.25, 1.0, 10.0)));
    let tick = w.tick(false, catch_all());
    advance_legs(&mut w, &tick);
    assert!(w.effects().is_empty(), "{:?}", w.effects());
    assert!(w.has_leg(WOLF));
    assert_eq!(w.drawn(WOLF), p(0.5, 0.5, 10.0));
}

fn wolf_on_a_route_path(stored: Point) -> Scenario {
    let w = Scenario::new(1_500_000).creature(WOLF, stored).flying(
        WOLF,
        p(0.0, 0.0, 10.0),
        p(10.0, 10.0, 10.0),
        0,
        4_000,
    );
    w.legs.borrow_mut()[0].waypoints = vec![(10.0, 0.0, 10.0), (10.0, 10.0, 10.0)];
    w
}

fn assert_near(at: Point, want: Point) {
    assert!(
        (at.x - want.x).abs() < 1e-4 && (at.y - want.y).abs() < 1e-4 && at.z == want.z,
        "expected {want:?}, stopped at {at:?}"
    );
}

#[test]
fn a_stop_after_a_segment_end_holds_the_rendered_point_facing_the_next_segment() {
    let w = wolf_on_a_route_path(p(7.5, 0.0, 10.0));
    let leg = w.legs.borrow()[0].clone();
    let stop = stop_on_leg(&w, &leg, 2_300_000).expect("a finite stop");
    assert_near(stop.at, p(10.0, 1.5, 10.0));
    assert_eq!(
        stop.heading,
        Some(std::f32::consts::FRAC_PI_2),
        "facing along +y"
    );
}

#[test]
fn a_stop_after_the_route_path_ends_holds_its_destination_facing_along_its_last_segment() {
    let w = wolf_on_a_route_path(p(10.0, 7.5, 10.0));
    let leg = w.legs.borrow()[0].clone();
    let stop = stop_on_leg(&w, &leg, 4_200_000).expect("a finite stop");
    assert_near(stop.at, p(10.0, 10.0, 10.0));
    assert_eq!(
        stop.heading,
        Some(std::f32::consts::FRAC_PI_2),
        "the client ends facing along the last segment, +y"
    );
}

#[test]
fn a_stop_on_an_obstructed_route_path_halts_at_its_last_clear_point() {
    let w = wolf_on_a_route_path(p(7.5, 0.0, 10.0));
    w.walls
        .borrow_mut()
        .push((p(9.5, 1.0, 10.0), p(10.5, 1.0, 10.0)));
    let leg = w.legs.borrow()[0].clone();
    assert_eq!(
        stop_on_leg(&w, &leg, 2_300_000),
        Some(Stop {
            at: p(10.0, 0.0, 10.0),
            heading: None,
        }),
        "a stop must halt where the advance would, never past the obstruction"
    );
}

#[test]
fn a_stop_on_a_non_finite_leg_keeps_the_stored_point() {
    let w = Scenario::new(1_500_000)
        .creature(WOLF, p(7.5, 0.0, 10.0))
        .flying(WOLF, p(0.0, 0.0, 10.0), p(f32::NAN, 0.0, 10.0), 0, 4_000);
    let leg = w.legs.borrow()[0].clone();
    assert_eq!(stop_on_leg(&w, &leg, 2_300_000), None);
}

#[test]
fn crowd_control_interrupts_a_retained_path_at_its_current_turn() {
    let mut w = Scenario::new(1_000_000)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .flying(WOLF, p(0.0, 0.0, 10.0), p(0.5, 7.0, 10.0), 0, 7_500)
        .rooted(WOLF);
    w.legs.borrow_mut()[0].waypoints = vec![(0.5, 0.0, 10.0), (0.5, 7.0, 10.0)];
    let tick = w.tick(false, catch_all());
    advance_legs(&mut w, &tick);
    assert_eq!(w.at(WOLF).at, p(0.5, 0.5, 10.0));
    assert_eq!(w.effects().len(), 1);
    assert_eq!(w.effects()[0].dur_ms, 0);
    assert_eq!(w.effects()[0].dest, p(0.5, 0.5, 10.0));
}

#[test]
fn a_movement_suppressed_creature_freezes_where_it_renders() {
    let mut w = wolf_mid_flight(HALF_WAY).rooted(WOLF);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    let wolf = w.at(WOLF);
    assert_eq!(
        wolf.at,
        p(5.0, 0.0, 10.0),
        "a rooted creature must stop where it renders, not slide on to the leg destination"
    );
    assert_eq!(
        wolf.last_move_ms, 0,
        "a frozen creature did not travel, so its move clock must not advance"
    );

    let grid = spatial::grid_cell(5.0, 0.0);
    assert_eq!(
        w.effects(),
        [MoveEffect {
            guid: WOLF,
            start: p(5.0, 0.0, 10.0),
            dest: p(5.0, 0.0, 10.0),
            dur_ms: 0,
            spline_id: (HALF_WAY / 1000) as u32,
            run: false,
            map_id: MAP,
            instance_id: INSTANCE,
            grid,
            cell: spatial::grid_cell_id(grid.0, grid.1),
            facing: false,
            facing_angle: 0.0,
        }],
        "a rooted creature's client stops where the server froze it"
    );
}

#[test]
fn a_non_finite_leg_is_refused_and_the_creature_stays_put() {
    let mut w = Scenario::new(HALF_WAY)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .flying(WOLF, p(0.0, 0.0, 10.0), p(f32::NAN, 0.0, 10.0), 0, LEG_MS);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.at(WOLF).at,
        p(0.0, 0.0, 10.0),
        "a leg to a non-finite position is refused"
    );
    assert!(
        !w.has_leg(WOLF),
        "the corrupt leg must not survive the cycle"
    );
    assert!(
        w.effects().is_empty(),
        "a refused leg must relay nothing to the client"
    );
}

#[test]
fn a_leg_whose_mover_despawned_is_reaped() {
    let mut w =
        Scenario::new(HALF_WAY).flying(WOLF, p(0.0, 0.0, 10.0), p(10.0, 0.0, 10.0), 0, LEG_MS);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert!(
        !w.has_leg(WOLF),
        "a leg belonging to a despawned creature must be reaped, or it accumulates forever"
    );
    assert!(
        w.effects().is_empty(),
        "a despawned creature must not be relayed as moving"
    );
}

#[test]
fn world_maintenance_and_package_passes_run_on_every_catch_all_firing() {
    for (sense, scope, maintenance, packages) in [
        (true, catch_all(), 1, 1),
        (false, catch_all(), 1, 1),
        (true, TickScope::Only(7), 0, 0),
    ] {
        let mut w = wolf_mid_flight(HALF_WAY);
        let tick = w.tick(sense, scope);
        run_cycle(&mut w, tick);
        assert_eq!(
            (w.maintenance_runs.get(), w.package_runs.get()),
            (maintenance, packages),
            "a dedicated instance row runs no world passes (sense={sense})"
        );
    }
}

fn wolf_and_player(player_at: Point) -> Scenario {
    Scenario::new(HALF_WAY)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .awake([WOLF])
        .at_war(BEASTS, ALLIANCE)
        .player(HUNTER, player_at)
}

type Twist = fn(Scenario) -> Scenario;

type CastEffect = (u64, u32, u64);

#[test]
fn guards_notice_hostile_creatures_without_a_player_owner() {
    let mut world = wolf_and_player(p(75., 0., 10.)).tweak(WOLF, |c| c.guard = true);
    let player = world.players.borrow()[0];
    world.npc_targets.push(AggroTarget {
        guid: 11713,
        is_player: false,
        at: p(8., 0., 10.),
        ..player
    });
    aggro(&mut world, &catch_all(), &Awake::from_iter([WOLF]));
    assert_eq!(world.pulls(), [(WOLF, 11713, Pull::Noticed)]);
}

#[test]
fn a_guard_protects_players_from_a_valid_enemy_outside_its_own_hostile_mask() {
    let mut w = wolf_and_player(p(75., 0., 10.)).tweak(WOLF, |c| c.guard = true);
    let player = w.players.borrow()[0];
    w.npc_targets.push(AggroTarget {
        guid: 11713,
        is_player: false,
        at: p(8., 0., 10.),
        ..player
    });
    w.reactions
        .insert((WOLF, 11713), crate::combat::Relation::Neutral);
    let active = Awake::from_iter([WOLF]);
    aggro(&mut w, &catch_all(), &active);
    assert!(w.pulls().is_empty());
    w.hostile_to_players.insert(11713);
    aggro(&mut w, &catch_all(), &active);
    assert_eq!(w.pulls(), [(WOLF, 11713, Pull::Noticed)]);
}

#[test]
fn relocation_limits_normal_aggro_even_with_the_full_level_bonus() {
    for (distance, pulls) in [(39.9, 1), (40.1, 0)] {
        let mut w = wolf_and_player(p(distance, 0., 10.))
            .level(WOLF, 60)
            .player_level(HUNTER, 1);
        aggro(&mut w, &catch_all(), &Awake::from_iter([WOLF]));
        assert_eq!(w.pulls().len(), pulls);
    }
}

#[test]
fn stealth_relocation_warns_before_the_next_scheduled_scan() {
    let at = p(4., 0., 10.);
    let mut w = wolf_and_player(at).stealthed(HUNTER);
    let stopped = w.players.borrow()[0];
    assert!(!stopped.moving);
    aggro_with_targets(
        &mut w,
        &Awake::from_iter([WOLF]),
        &[stopped.relocated(FORWARD)],
    );
    assert_eq!(w.alerts, [(WOLF, at)]);
    assert!(w.pulls().is_empty());
}

#[test]
fn aynasha_notices_the_hostile_wave_before_it_has_a_victim() {
    let mut world = wolf_and_player(p(75., 0., 10.)).tweak(WOLF, |c| {
        c.entry = 11711;
        c.level = 20;
        c.aggro_range = Some(18.);
    });
    let active = Awake::from_iter([WOLF]);
    let player = world.players.borrow()[0];
    world.npc_targets.push(AggroTarget {
        guid: 11713,
        level: 14,
        is_player: false,
        at: p(22., 0., 10.),
        ..player
    });
    aggro(&mut world, &catch_all(), &active);
    assert!(world.pulls().is_empty());
    world.can_assist.insert(WOLF);
    aggro(&mut world, &catch_all(), &active);
    assert_eq!(world.pulls(), [(WOLF, 11713, Pull::Noticed)]);
}

#[test]
fn a_resident_notices_the_first_visible_hostile_summon_before_its_attack_order() {
    let mut world = wolf_and_player(p(75., 0., 10.))
        .creature(RANGER, p(8., -12., 10.5))
        .faction(RANGER, ALLIANCE)
        .tweak(WOLF, |c| {
            c.level = 15;
            c.aggro_range = Some(18.);
        });
    let first = AggroTarget {
        guid: RANGER,
        is_player: false,
        level: 14,
        at: p(8., -12., 10.5),
        ..world.players.borrow()[0]
    };
    assert!(!notice_summon(&mut world, WOLF, first));
    world.can_assist.insert(WOLF);
    world.blind.borrow_mut().insert((WOLF, RANGER));
    assert!(!notice_summon(&mut world, WOLF, first));
    assert!(world.pulls().is_empty());
    world.blind.borrow_mut().clear();
    assert!(notice_summon(&mut world, WOLF, first));
    assert!(!notice_summon(
        &mut world,
        WOLF,
        AggroTarget {
            guid: HUNTER,
            ..first
        },
    ));
    assert_eq!(world.flagged.borrow().as_slice(), &[WOLF, RANGER]);
    assert_eq!(world.pulls(), [(WOLF, RANGER, Pull::Noticed)]);
}

#[test]
fn escort_assistance_opens_once_then_adds_attackers_without_switching_victim() {
    let mut world = wolf_and_player(p(1., 0., 10.)).player(RANGER, p(35., 0., 10.));
    let active = Awake::from_iter([WOLF]);
    world.escort_assists = vec![(WOLF, vec![RANGER])];
    aggro(&mut world, &catch_all(), &active);
    assert_eq!(world.victims(), [(WOLF, RANGER)]);
    world.escort_assists = vec![(WOLF, vec![HUNTER, RANGER])];
    aggro(&mut world, &catch_all(), &active);
    assert_eq!(world.pulls(), [(WOLF, RANGER, Pull::Noticed)]);
    assert_eq!(world.threat_value(WOLF, HUNTER), Some(0));
    assert_eq!(world.victims(), [(WOLF, RANGER)]);
}

#[test]
fn a_creature_engages_the_nearest_hostile_player_it_can_see() {
    let mut w = wolf_and_player(p(15.0, 0.0, 10.0)).player(RANGER, p(3.0, 0.0, 10.0));
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.pulls(),
        [(WOLF, RANGER, Pull::Noticed)],
        "a creature pulls only the closest player it notices"
    );
}

/// The hunter and the ranger in both row orders, equally far from the wolf.
fn wolf_between_two_players() -> [Scenario; 2] {
    let (hunter, ranger) = ((HUNTER, p(6.0, 0.0, 10.0)), (RANGER, p(-6.0, 0.0, 10.0)));
    [[hunter, ranger], [ranger, hunter]].map(|rows| {
        rows.into_iter().fold(
            Scenario::new(HALF_WAY)
                .creature(WOLF, p(0.0, 0.0, 10.0))
                .awake([WOLF])
                .at_war(BEASTS, ALLIANCE),
            |world, (guid, at)| world.player(guid, at),
        )
    })
}

#[test]
fn a_creature_attacks_the_lower_guid_of_two_equally_near_players_in_any_row_order() {
    for mut w in wolf_between_two_players() {
        aggro(&mut w, &catch_all(), &Awake::from_iter([WOLF]));
        assert_eq!(w.pulls(), [(WOLF, HUNTER.min(RANGER), Pull::Noticed)]);
    }
}

#[test]
fn a_civilian_calls_its_guards_to_the_lowest_enemy_guid_in_any_row_order() {
    for w in wolf_between_two_players() {
        let mut w = w.tweak(WOLF, |c| c.aggro_range = None);
        w.guard_ranges.insert(WOLF, 30.0);
        aggro(&mut w, &catch_all(), &Awake::from_iter([WOLF]));
        assert_eq!(w.guard_calls, [(WOLF, HUNTER.min(RANGER))]);
    }
}

#[test]
fn a_forced_friend_does_not_mask_the_next_hostile_target() {
    let mut w = wolf_and_player(p(15.0, 0.0, 10.0)).player(RANGER, p(3.0, 0.0, 10.0));
    w.forced_friendly.insert((WOLF, RANGER));
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);
    assert_eq!(w.pulls(), [(WOLF, HUNTER, Pull::Noticed)]);
}

#[test]
fn a_guard_defends_friends_and_flight_masters_against_neutral_attackers() {
    let scene = || {
        Scenario::new(HALF_WAY)
            .creature(WOLF, p(0.0, 0.0, 10.0))
            .tweak(WOLF, |c| c.guard = true)
            .creature(PACK_MATE, p(26.0, 0.0, 10.0))
            .player(HUNTER, p(29.0, 0.0, 15.0))
    };
    let pulls = |mut w: Scenario| {
        aggro(&mut w, &catch_all(), &Awake::from_iter([WOLF]));
        w.pulls()
    };
    let attack = || scene().attacking(HUNTER, PACK_MATE);
    let expected = [(WOLF, HUNTER, Pull::Noticed)];
    assert_eq!(pulls(attack()), expected);
    assert_eq!(
        pulls(scene().tweak_player(HUNTER, |p| p.contested = true)),
        expected
    );
    assert_eq!(
        pulls(
            attack()
                .faction(PACK_MATE, ALLIANCE)
                .tweak(PACK_MATE, |c| c.npc_flags =
                    lyracore_shared::constants::npc_flags::TAXI)
        ),
        expected
    );
    assert!(pulls(
        scene()
            .player(RANGER, p(28.0, 0.0, 10.0))
            .tweak_player(RANGER, |p| p.taxi_flying = true)
            .attacking(HUNTER, RANGER)
    )
    .is_empty());
    assert!(pulls(scene()).is_empty());
    assert!(pulls(attack().wall_between(WOLF, HUNTER)).is_empty());
    assert!(pulls(attack().tweak(WOLF, |c| c.guard = false)).is_empty());
    assert!(pulls(attack().tweak_player(HUNTER, |p| p.faction_template = BEASTS)).is_empty());
    assert!(pulls(attack().faction(PACK_MATE, ALLIANCE)).is_empty());
    assert!(
        pulls(attack().tweak_player(HUNTER, |target| target.at = p(30.0, 0.0, 10.0))).is_empty()
    );
    assert_eq!(
        pulls(
            attack()
                .tuned_aggro_range(WOLF, 40)
                .tweak_player(HUNTER, |target| target.at = p(35.0, 0.0, 10.0))
        ),
        expected
    );
}

#[test]
fn a_pet_sent_ahead_draws_aggro_at_its_owners_level() {
    for (owner_level, pet_level, expected) in [(10, 40, true), (40, 10, false)] {
        let mut w = wolf_and_player(p(50.0, 0.0, 10.0))
            .pet(IMP, HUNTER, p(15.0, 0.0, 10.0))
            .level(IMP, pet_level)
            .player_level(HUNTER, owner_level);
        aggro(&mut w, &catch_all(), &Awake::from_iter([WOLF]));
        assert_eq!(w.pulls() == [(WOLF, IMP, Pull::Noticed)], expected);
    }
}

#[test]
fn alzzin_minions_and_vekniss_guardians_see_players_up_to_their_scripted_radius() {
    for (map, entry, range) in [(429, 11460, 30.0), (531, 15233, 50.0)] {
        for (distance, wall, pulls) in [
            (range + 0.99, false, true),
            (range + 1.0, false, false),
            (range, true, false),
        ] {
            let mut w = wolf_and_player(p(distance, 0., 10.))
                .entry(WOLF, entry)
                .tweak(WOLF, |c| c.map_id = map)
                .tweak_player(HUNTER, |p| p.map_id = map);
            if wall {
                w = w.wall_between(WOLF, HUNTER);
            }
            aggro(&mut w, &catch_all(), &Awake::from_iter([WOLF]));
            assert_eq!(
                !w.pulls().is_empty(),
                pulls,
                "{entry} at {distance}, wall {wall}"
            );
        }
    }
}

#[test]
fn heigan_ignores_players_beyond_the_room_entrance() {
    let mut w = Scenario::new(HALF_WAY)
        .creature(WOLF, p(2824.0, 0.0, 10.0))
        .entry(WOLF, 15936)
        .awake([WOLF])
        .at_war(BEASTS, ALLIANCE)
        .player(HUNTER, p(2826.0, 0.0, 10.0));
    aggro(&mut w, &catch_all(), &Awake::from_iter([WOLF]));
    assert!(w.pulls().is_empty());
    let mut w = w.player(RANGER, p(2825.0, 0.0, 10.0));
    aggro(&mut w, &catch_all(), &Awake::from_iter([WOLF]));
    assert_eq!(w.pulls(), [(WOLF, RANGER, Pull::Noticed)]);
}

#[test]
fn ouro_spawner_ignores_gms_and_other_runs_and_fires_once_without_attacking() {
    let mut w = wolf_and_player(p(12., 0., 10.))
        .entry(WOLF, 15957)
        .tweak(WOLF, |c| {
            c.map_id = 531;
            c.instance_id = 7;
        })
        .tweak_player(HUNTER, |p| {
            p.map_id = 531;
            p.instance_id = 7;
        })
        .player(RANGER, p(24., 0., 10.))
        .tweak_player(RANGER, |p| {
            p.map_id = 531;
            p.instance_id = 8;
        });
    let active = Awake::from_iter([WOLF]);
    w.game_masters.insert(HUNTER);
    aggro(&mut w, &catch_all(), &active);
    assert!(w.ouro_spawns.is_empty());
    let mut w = w.tweak_player(RANGER, |p| p.instance_id = 7);
    for _ in 0..2 {
        aggro(&mut w, &catch_all(), &active);
    }
    assert_eq!(w.ouro_spawns, [WOLF]);
    assert!(w.pulls().is_empty());
}

#[test]
fn kernobee_runs_to_the_follow_offset_and_walks_short_adjustments() {
    for (distance, run) in [(1.5, false), (2., true), (5., true)] {
        let at = p(distance, 0., 10.);
        let mut w = wolf_and_player(at);
        let mut tick = w.tick(false, catch_all());
        tick.tick_secs = 1.;
        let escort = w
            .idle_creatures(&tick, &Awake::from_iter([WOLF]), Pass::Idle)
            .pop()
            .unwrap();
        follow_authored(&mut w, &tick, &escort, FollowTarget::Escort(escort.at));
        assert!(w.effects().is_empty());
        follow_authored(&mut w, &tick, &escort, FollowTarget::Escort(at));
        let legs = w.effects();
        assert_eq!(legs.len(), 1);
        assert_eq!(legs[0].run, run);
        assert_eq!(legs[0].dest, at);
    }
}

#[test]
fn ouro_mound_queues_only_visible_players_in_its_run_and_follows_to_zero_gap() {
    let at = p(1., 0., 10.);
    let mut w = wolf_and_player(at)
        .entry(WOLF, 15712)
        .tweak(WOLF, |c| {
            c.map_id = 531;
            c.instance_id = 7;
        })
        .tweak_player(HUNTER, |p| {
            p.map_id = 531;
            p.instance_id = 7;
        })
        .player(RANGER, p(2., 0., 10.))
        .tweak_player(RANGER, |p| {
            p.map_id = 531;
            p.instance_id = 8;
        })
        .wall_between(WOLF, HUNTER);
    let active = Awake::from_iter([WOLF]);
    aggro(&mut w, &catch_all(), &active);
    assert!(w.mound_sight.is_empty());
    w.blind.borrow_mut().clear();
    aggro(&mut w, &catch_all(), &active);
    assert_eq!(w.mound_sight, [(WOLF, HUNTER)]);
    assert!(w.pulls().is_empty());

    let mut tick = w.tick(false, catch_all());
    tick.tick_secs = 1.0;
    let mound = w.idle_creatures(&tick, &active, Pass::Idle).pop().unwrap();
    follow_authored(&mut w, &tick, &mound, FollowTarget::MoundPlayer(at));
    let legs = w.effects();
    assert_eq!(legs.len(), 1);
    assert!(legs[0].run);
    assert_eq!(legs[0].dest, at);
}

#[test]
fn ouro_scarab_rolls_only_for_visible_players_until_it_has_a_victim() {
    let mut w = wolf_and_player(p(8., 0., 10.))
        .entry(WOLF, 15718)
        .tweak(WOLF, |c| {
            c.map_id = 531;
            c.instance_id = 7;
        })
        .tweak_player(HUNTER, |p| {
            p.map_id = 531;
            p.instance_id = 7;
        })
        .wall_between(WOLF, HUNTER)
        .rolls([5, 0]);
    w.dungeon = true;
    let active = Awake::from_iter([WOLF]);
    aggro(&mut w, &catch_all(), &active);
    w.blind.borrow_mut().clear();
    aggro(&mut w, &catch_all(), &active);
    assert!(w.pulls().is_empty());
    for _ in 0..2 {
        aggro(&mut w, &catch_all(), &active);
    }
    assert_eq!(w.pulls(), [(WOLF, HUNTER, Pull::Noticed)]);
}

#[test]
fn dungeon_proximity_lists_additional_enemies_without_restarting_the_attack() {
    let mut w = wolf_and_player(p(8.0, 0.0, 10.0))
        .player(RANGER, p(10.0, 0.0, 10.0))
        .player(99, p(12.0, 0.0, 10.0))
        .player(100, p(14.0, 0.0, 10.0))
        .wall_between(WOLF, 99)
        .tweak_player(100, |player| player.instance_id = 9);
    w.dungeon = true;
    let active = Awake::from_iter([WOLF]);
    aggro(&mut w, &catch_all(), &active);
    assert_eq!(w.threat_value(WOLF, HUNTER), Some(0));
    assert_eq!(w.threat_value(WOLF, RANGER), Some(0));
    assert_eq!(w.threat_value(WOLF, 99), None);
    assert_eq!(w.threat_value(WOLF, 100), None);
    w.blind.borrow_mut().clear();
    let mut w = w.threat(WOLF, RANGER, 25);
    aggro(&mut w, &catch_all(), &active);
    assert_eq!(w.threat_value(WOLF, 99), Some(0));
    assert_eq!(w.threat_value(WOLF, RANGER), Some(25));
    assert_eq!(w.pulls(), [(WOLF, HUNTER, Pull::Noticed)]);
    assert_eq!(w.fights.borrow()[0].victim, HUNTER);
}

#[test]
fn an_outdoor_creature_without_a_leash_adds_enemies_without_switching_victims() {
    let mut w = wolf_and_player(p(8., 0., 10.))
        .attacking(WOLF, HUNTER)
        .player(RANGER, p(5., 0., 10.));
    w.no_leash.insert(WOLF);
    aggro(&mut w, &catch_all(), &Awake::from_iter([WOLF]));
    assert_eq!(w.threat_value(WOLF, RANGER), Some(0));
    assert_eq!(w.victims(), [(WOLF, HUNTER)]);
    assert!(w.pulls().is_empty());
}

#[test]
fn proximity_uses_each_characters_current_reputation_before_selecting_a_victim() {
    use crate::combat::Relation;
    let mut w = wolf_and_player(p(8., 0., 10.)).player(RANGER, p(5., 0., 10.));
    let active = Awake::from_iter([WOLF]);
    w.reactions.insert((WOLF, HUNTER), Relation::Friendly);
    w.reactions.insert((WOLF, RANGER), Relation::Neutral);
    aggro(&mut w, &catch_all(), &active);
    assert!(w.pulls().is_empty());
    w.reactions.insert((WOLF, HUNTER), Relation::Hostile);
    aggro(&mut w, &catch_all(), &active);
    assert_eq!(w.pulls(), [(WOLF, HUNTER, Pull::Noticed)]);
}

#[test]
fn help_starts_only_when_the_callers_body_is_over_ten_yards_from_spawn() {
    for (z, calls) in [(10.5, 0), (10.51, 1)] {
        let mut w = wolf_fighting(p(4., 0., 10.))
            .home(WOLF, p(0., 0., 10.), false)
            .attacking(WOLF, HUNTER);
        // The last patrol point is here. Respawn remains at the foot of the climb.
        w.respawn_points.insert(WOLF, p(0., 0., 10. - z));
        let tick = w.tick(true, catch_all());
        assert_eq!(call_for_help(&mut w, &tick), calls);
    }
}

#[test]
fn outdoor_creatures_and_guards_remain_on_their_first_victim() {
    for (dungeon, guard) in [(false, false), (true, true)] {
        let mut w = wolf_and_player(p(8.0, 0.0, 10.0))
            .tweak(WOLF, |c| c.guard = guard)
            .attacking(WOLF, HUNTER)
            .player(RANGER, p(5.0, 0.0, 10.0));
        w.dungeon = dungeon;
        aggro(&mut w, &catch_all(), &Awake::from_iter([WOLF]));
        assert_eq!(w.threat_value(WOLF, RANGER), None);
        assert!(w.pulls().is_empty());
    }
}

#[test]
fn fractional_proximity_and_pvp_flags_gate_the_same_pull() {
    for (distance, flagged, pulls) in [(17.24, true, 1), (17.25, true, 0), (17.24, false, 0)] {
        let mut w = wolf_and_player(p(distance, 0., 10.))
            .tweak(WOLF, |c| {
                c.pvp_only = true;
                c.aggro_range = Some(17.25);
            })
            .tweak_player(HUNTER, |p| {
                p.unit_flags = if flagged {
                    lyracore_shared::constants::unit_flags::PVP
                } else {
                    0
                }
            });
        aggro(&mut w, &catch_all(), &Awake::from_iter([WOLF]));
        assert_eq!(w.pulls().len(), pulls);
    }
}

#[test]
fn a_creature_notices_a_player_in_its_aggro_range_within_one_second() {
    let interval = crate::creatures::MOVE_TICK_MICROS;
    for arrival in 0..8u64 {
        let mut w = wolf_and_player(p(15.0, 0.0, 10.0));
        let first = SETTLED + arrival * interval as u64;
        for now in [first, first + interval as u64] {
            let tick = w.firing(now, interval, catch_all());
            run_cycle(&mut w, tick);
        }

        assert_eq!(
            w.pulls(),
            [(WOLF, HUNTER, Pull::Noticed)],
            "the wolf pulls by the second firing after the player arrives ({arrival} firings past a sense firing)"
        );
    }
}

#[test]
fn a_player_just_outside_the_aggro_range_is_never_noticed() {
    let interval = crate::creatures::MOVE_TICK_MICROS;
    let mut w = wolf_and_player(p(21.0, 0.0, 10.0));
    for k in 0..8u64 {
        let tick = w.firing(SETTLED + k * interval as u64, interval, catch_all());
        run_cycle(&mut w, tick);
    }

    assert!(
        w.pulls().is_empty(),
        "a player one yard past the 20 yard radius is ignored through a whole sense period"
    );
}

#[test]
fn a_proximity_firing_leaves_wandering_and_pets_to_the_sense_firing() {
    let mut loiterer = idle_wolf(p(0.0, 0.0, 10.0), true).rolls([0, u32::MAX, 0, 0]);
    let tick = loiterer.tick_at(TickCadence::Proximity, catch_all());
    run_cycle(&mut loiterer, tick);

    let mut seeker = warlock_and_imp(p(0.0, 0.0, 10.0))
        .creature(WOLF, p(6.0, 0.0, 10.0))
        .pet_bar(HUNTER, PetOrder::Follow, PetReact::Aggressive);
    let tick = seeker.tick_at(TickCadence::Proximity, catch_all());
    run_cycle(&mut seeker, tick);

    assert_eq!(
        (loiterer.effects().len(), seeker.pet_effects().len()),
        (0, 0),
        "the wander hop and the pet step keep the four-second sense cadence"
    );
}

#[test]
fn a_godmoded_or_dead_player_draws_no_aggro() {
    let untouchable: [fn(Scenario, u64) -> Scenario; 2] = [Scenario::godmoded, Scenario::corpse];
    for hold in untouchable {
        let mut w = hold(wolf_and_player(p(5.0, 0.0, 10.0)), HUNTER);
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert!(
            w.pulls().is_empty(),
            "a player who cannot die is never pulled"
        );
    }
}

#[test]
fn a_creature_returning_home_notices_nobody() {
    let mut w = wolf_and_player(p(5.0, 0.0, 10.0)).home(WOLF, p(-30.0, 0.0, 10.0), false);
    w.eventai_returning_home.borrow_mut().insert(WOLF);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert!(
        w.pulls().is_empty(),
        "an evading creature ignores players until it reaches its home point"
    );
}

fn returning_wolf(at: Point, home: Point) -> Scenario {
    let w = Scenario::new(SETTLED)
        .creature(WOLF, at)
        .awake([WOLF])
        .home(WOLF, home, false);
    w.eventai_returning_home.borrow_mut().insert(WOLF);
    w
}

fn run_once(w: &mut Scenario) {
    let tick = w.tick(true, catch_all());
    run_cycle(w, tick);
}

#[test]
fn a_creature_that_evades_ignores_the_player_it_fled_from_until_it_is_home() {
    let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
        .awake([WOLF])
        .home(WOLF, p(-40.0, 0.0, 10.0), false)
        .attacking(WOLF, HUNTER)
        .threat(WOLF, HUNTER, 1000)
        .standing(HUNTER, SourceStanding::Unattackable);
    run_once(&mut w);
    w.advance_clock(1_000_000);
    run_once(&mut w);

    assert!(
        w.eventai_returning_home.borrow().contains(&WOLF) && w.pulls().is_empty(),
        "the wolf returns home and does not pull the player beside it"
    );
}

#[test]
fn a_creature_that_evades_at_its_home_is_not_left_returning() {
    let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
        .awake([WOLF])
        .home(WOLF, p(0.0, 0.0, 10.0), false)
        .attacking(WOLF, HUNTER)
        .threat(WOLF, HUNTER, 1000)
        .standing(HUNTER, SourceStanding::Unattackable);
    run_once(&mut w);

    assert!(
        w.victims().is_empty() && w.eventai_returning_home.borrow().is_empty(),
        "a creature that is already home has nothing to return to"
    );
}

#[test]
fn a_return_finishes_after_the_last_player_leaves_the_cell() {
    let home = p(0.0, 0.0, 10.0);
    let mut w = Scenario::new(SETTLED)
        .creature(WOLF, p(3.5, 0.0, 10.0))
        .home(WOLF, home, false);
    w.begin_return(WOLF);
    let other = w.tick(true, TickScope::Only(INSTANCE + 1));
    run_cycle(&mut w, other);
    assert!(w.effects().is_empty());
    run_once(&mut w);
    fire(&mut w, 500_000);
    assert_eq!(w.at(WOLF).at, home);
    assert!(!w.returning_home(WOLF));
}

#[test]
fn a_fixed_spawn_waits_for_the_last_home_leg_to_land() {
    let home = p(0.0, 0.0, 10.0);
    let mut w = Scenario::new(SETTLED)
        .creature(WOLF, p(3.5, 0.0, 10.0))
        .awake([WOLF])
        .home(WOLF, home, false)
        .wander_distance(WOLF, 30.0);
    w.begin_return(WOLF);
    run_once(&mut w);
    assert!(w.returning_home(WOLF));
    assert_eq!(w.effects()[0].dest, home);
    fire(&mut w, 500_000);
    assert!(!w.returning_home(WOLF));
    assert_eq!(w.at(WOLF).at, home);
}

#[test]
fn a_return_at_the_right_xy_but_wrong_height_still_goes_home() {
    let home = p(0.0, 0.0, 10.0);
    let mut w = returning_wolf(p(0.0, 0.0, 20.0), home);
    run_once(&mut w);
    assert_eq!(w.at(WOLF).at, home);
    fire(&mut w, 500_000);
    assert!(!w.returning_home(WOLF));
}

#[test]
fn a_wanderer_chooses_its_reset_point_once_using_horizontal_distance_and_size() {
    let home = p(0.0, 0.0, 10.0);
    let wanderer = |x, radius| {
        Scenario::new(SETTLED)
            .creature(WOLF, p(x, 0.0, 12.0))
            .awake([WOLF])
            .home(WOLF, home, true)
            .wander_distance(WOLF, radius)
    };
    for (x, radius) in [(20.0, 30.0), (5.25, 5.0)] {
        let mut w = wanderer(x, radius);
        w.begin_return(WOLF);
        assert!(!w.returning_home(WOLF));
        assert!(w.effects().is_empty());
    }
    let mut w = wanderer(7.0, 5.0);
    w.begin_return(WOLF);
    run_once(&mut w);
    fire(&mut w, 500_000);
    assert!(
        w.returning_home(WOLF),
        "crossing the radius does not end the trip"
    );
    assert_eq!(w.effects()[1].dest, home);
    fire(&mut w, 500_000);
    assert!(!w.returning_home(WOLF));
    assert_eq!(w.at(WOLF).at, home);
}

#[test]
fn a_creature_returning_home_keeps_walking_while_a_unit_attacks_it() {
    let mut w = returning_wolf(p(0.0, 20.0, 10.0), p(0.0, 0.0, 10.0))
        .player(HUNTER, p(0.0, 22.0, 10.0))
        .attacking(HUNTER, WOLF);
    run_once(&mut w);

    let legs = w.effects();
    assert!(
        legs.len() == 1 && legs[0].run && legs[0].dest.y < 20.0,
        "the wolf runs home despite the melee row aimed at it: {legs:?}"
    );
}

#[test]
fn a_returning_creature_with_no_home_point_ends_its_return() {
    let mut w = Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .awake([WOLF]);
    w.eventai_returning_home.borrow_mut().insert(WOLF);
    run_once(&mut w);

    assert!(w.eventai_returning_home.borrow().is_empty());
}

#[test]
fn a_creature_that_cannot_move_ends_its_return_where_it_stands() {
    let mut w = returning_wolf(p(0.0, 20.0, 10.0), p(0.0, 0.0, 10.0)).rooted(WOLF);
    run_once(&mut w);

    assert!(
        w.eventai_returning_home.borrow().is_empty() && w.effects().is_empty(),
        "a rooted wolf neither walks nor stays in evade"
    );
}

#[test]
fn a_creature_with_no_path_home_teleports_there_and_ends_its_return() {
    let home = p(0.0, 0.0, 10.0);
    let mut w = returning_wolf(p(0.0, 20.0, 10.0), home).detour(WOLF, (0.0, 20.0));
    run_once(&mut w);
    assert_eq!(w.at(WOLF).at, home, "no step toward home means a teleport");
    assert!(
        w.effects().len() == 1 && w.effects()[0].dest == home && w.effects()[0].dur_ms == 0,
        "the teleport tells observers with one zero-length leg at home: {:?}",
        w.effects()
    );

    w.advance_clock(1_000_000);
    run_once(&mut w);
    assert!(w.eventai_returning_home.borrow().is_empty());
}

#[test]
fn a_stop_written_this_firing_defers_the_teleport_home_to_the_next_firing() {
    let (start, home) = (p(0.0, 20.0, 10.0), p(0.0, 0.0, 10.0));
    let mut w = returning_wolf(start, home)
        .flying(WOLF, start, p(0.0, 10.0, 10.0), 0, 7_500)
        .detour(WOLF, (0.0, 20.0));
    w.legs.borrow_mut()[0].waypoints = vec![(0.0, 15.0, 10.0), (0.0, 10.0, 10.0)];
    w.walls
        .borrow_mut()
        .push((p(-1.0, 15.1, 10.0), p(1.0, 15.1, 10.0)));
    run_once(&mut w);
    assert!(
        w.effects().len() == 1
            && w.effects()[0].dur_ms == 0
            && w.at(WOLF).at == w.effects()[0].dest,
        "the obstruction stop is the one row of the firing: {:?}",
        w.effects()
    );
    let halted = w.at(WOLF).at;
    w.detours.borrow_mut().insert(WOLF, (halted.x, halted.y));

    w.advance_clock(1_000_000);
    run_once(&mut w);
    assert_eq!(w.at(WOLF).at, home, "the next firing teleports");
}

#[test]
fn a_creature_outside_every_active_cell_notices_nobody() {
    let mut w = Scenario::new(HALF_WAY)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .at_war(BEASTS, ALLIANCE)
        .player(HUNTER, p(2.0, 0.0, 10.0));
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert!(
        w.pulls().is_empty(),
        "only creatures in active cells scan for aggro"
    );
}

#[test]
fn a_stealthed_player_is_noticed_only_from_inside_the_detection_range() {
    for (dist, noticed) in [(1.49f32, true), (1.5, false), (9.0, false)] {
        let mut w = wolf_and_player(p(dist, 0.0, 10.0)).stealthed(HUNTER);
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(
            !w.pulls().is_empty(),
            noticed,
            "stealth shrinks the aggro radius with distance ({dist} yards)"
        );
    }
}

#[test]
fn a_moving_stealthed_character_can_warn_without_pulling() {
    let at = p(4.0, 0.0, 10.0);
    let approach = || {
        wolf_and_player(at)
            .stealthed(HUNTER)
            .tweak_player(HUNTER, |p| p.moving = true)
    };
    let mut w = approach().tuned_aggro_range(WOLF, 2);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);
    assert_eq!(w.alerts, [(WOLF, at)]);
    assert!(w.pulls().is_empty());

    for mut w in [
        approach().wall_between(WOLF, HUNTER),
        approach().facing(WOLF, std::f32::consts::PI),
        approach().crowd_controlled(WOLF),
        approach().faction(WOLF, ALLIANCE),
        approach().tweak_player(HUNTER, |p| p.moving = false),
        approach().tweak_player(HUNTER, |p| {
            p.unit_flags = lyracore_shared::constants::unit_flags::NOT_SELECTABLE
        }),
    ] {
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);
        assert!(w.alerts.is_empty() && w.pulls().is_empty());
    }

    let mut w = approach().player(RANGER, p(12.0, 0.0, 10.0));
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);
    assert_eq!(w.pulls(), [(WOLF, RANGER, Pull::Noticed)]);
    assert!(w.alerts.is_empty());
}

#[test]
fn proximity_allows_three_vertical_yards_beyond_both_bounding_radii() {
    for (z, noticed) in [(14.0, true), (14.01, false), (5.99, false)] {
        let mut w = wolf_and_player(p(2.0, 0.0, z));
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);
        assert_eq!(!w.pulls().is_empty(), noticed);
    }
}

#[test]
fn both_detection_modifiers_apply_before_the_five_yard_floor() {
    for (distance, modifier, noticed) in [(4.99, 0.0, true), (5.0, 0.0, false), (6.0, 7.0, true)] {
        let mut w = wolf_and_player(p(distance, 0.0, 10.0))
            .soothed(WOLF, -20.0)
            .tweak_player(HUNTER, |p| p.detected_range_mod = modifier);
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);
        assert_eq!(!w.pulls().is_empty(), noticed);
    }
}

#[test]
fn the_aggro_radius_scales_with_level_and_template_range() {
    let cases = [
        (
            "equal levels, inside the base radius",
            10,
            10,
            None,
            19.0,
            true,
        ),
        ("equal levels, outside it", 10, 10, None, 21.0, false),
        (
            "the creature out-levels the player",
            15,
            10,
            None,
            24.0,
            true,
        ),
        (
            "a hand-tuned template range wins",
            10,
            10,
            Some(8),
            12.0,
            false,
        ),
        (
            "a high-level player still pulls within five yards",
            5,
            20,
            None,
            3.0,
            true,
        ),
    ];
    for (case, creature_level, player_level, tuned, dist, noticed) in cases {
        let mut w = wolf_and_player(p(dist, 0.0, 10.0))
            .level(WOLF, creature_level)
            .player_level(HUNTER, player_level);
        if let Some(yards) = tuned {
            w = w.tuned_aggro_range(WOLF, yards);
        }
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(
            !w.pulls().is_empty(),
            noticed,
            "aggro range follows level difference and template overrides ({case})"
        );
    }
}

#[test]
fn a_wall_between_them_stops_the_pull() {
    let mut w = wolf_and_player(p(5.0, 0.0, 10.0)).wall_between(WOLF, HUNTER);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert!(w.pulls().is_empty(), "no pull without line of sight");
}

#[test]
fn a_soothed_or_crowd_controlled_creature_starts_no_fight() {
    let quiet: [(&str, Twist); 2] = [
        ("soothed", |w| w.soothed(WOLF, -20.0)),
        ("crowd controlled", |w| w.crowd_controlled(WOLF)),
    ];
    for (case, hold) in quiet {
        let mut w = hold(wolf_and_player(p(5.0, 0.0, 10.0)));
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert!(
            w.pulls().is_empty(),
            "Mind Soothe and stuns stop the pull ({case})"
        );
    }
}

#[test]
fn every_unit_in_a_covered_fight_is_flagged_in_combat_and_an_aiming_player_is_not() {
    for (scope, flagged) in [
        (catch_all(), vec![WOLF, HUNTER]),
        (TickScope::Only(7), Vec::new()),
    ] {
        let mut w = Scenario::new(HALF_WAY)
            .creature(WOLF, p(0.0, 0.0, 10.0))
            .player(HUNTER, p(2.0, 0.0, 10.0))
            .player(RANGER, p(30.0, 0.0, 10.0))
            .attacking(WOLF, HUNTER)
            .aiming_at(RANGER, WOLF);
        let tick = w.tick(false, scope);
        run_cycle(&mut w, tick);

        assert_eq!(
            w.flagged(),
            flagged,
            "both sides of a fight stay flagged every firing; an auto-attack toggle at range is not combat"
        );
    }
}

#[test]
fn a_creature_that_pulls_is_in_combat_before_the_same_cycle_ends() {
    let mut w = wolf_and_player(p(5.0, 0.0, 10.0));
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.flagged(),
        [WOLF, HUNTER],
        "a pulling creature is flagged in combat in the same firing, before its victim"
    );
}

const SETTLED: u64 = 4_000_000;

const STANDING_YD: f32 = 4.5;
const MOVING_YD: f32 = 1.5;
// Backpedalling and closing without line of sight still use contact distance.
const CONTACT_YD: f32 = 1.278;

fn wolf_fighting(player_at: Point) -> Scenario {
    Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .at_war(BEASTS, ALLIANCE)
        .player(HUNTER, player_at)
}

fn near(at: Point, want: Point, tolerance: f32) -> bool {
    (at.x - want.x).abs() < tolerance && (at.y - want.y).abs() < tolerance && at.z == want.z
}

fn assert_running_legs_to(w: &Scenario, want: &[Point], why: &str) {
    let legs = w.effects();
    assert_eq!(legs.len(), want.len(), "{why}: {legs:?}");
    for (leg, want) in legs.iter().zip(want) {
        assert!(
            leg.run && !leg.facing && leg.dur_ms > 0 && near(leg.dest, *want, 1e-4),
            "{why}: expected a running leg to {want:?}, got {leg:?}"
        );
    }
}

#[test]
fn a_sessile_creature_neither_turns_to_its_victim_nor_runs_to_it() {
    let mut w = wolf_fighting(p(0.0, 15.0, 10.0))
        .sessile(WOLF)
        .awake([WOLF]);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(w.pulls(), [(WOLF, HUNTER, Pull::Noticed)]);
    assert!(w.run_toggles.is_empty());
    assert!(w.effects().is_empty(), "{:?}", w.effects());
}

#[test]
fn a_creature_that_notices_a_player_closes_on_it_in_the_same_cycle() {
    let mut w = wolf_fighting(p(15.0, 0.0, 10.0)).awake([WOLF]);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(w.pulls(), [(WOLF, HUNTER, Pull::Noticed)]);
    assert_running_legs_to(
        &w,
        &[p(15.0 - STANDING_YD, 0.0, 10.0)],
        "a pulling creature runs to its contact point in the same firing",
    );
}

#[test]
fn an_engaged_creature_outside_every_active_cell_still_chases() {
    for (scope, legs) in [(catch_all(), 1), (TickScope::Only(7), 0)] {
        let mut w = wolf_fighting(p(15.0, 0.0, 10.0)).attacking(WOLF, HUNTER);
        let tick = w.tick(false, scope);
        run_cycle(&mut w, tick);

        assert_eq!(
            w.effects().len(),
            legs,
            "the engagement drives the fight, once per covering firing"
        );
    }
}

#[test]
fn a_victim_past_the_pursuit_cutoff_is_left_alone() {
    let cutoff = CHASE_LEASH_SQ.sqrt();
    for (dist, legs) in [(cutoff - 5.0, 1), (cutoff + 5.0, 0)] {
        let mut w = wolf_fighting(p(dist, 0.0, 10.0)).attacking(WOLF, HUNTER);
        let tick = w.tick(false, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(
            w.effects().len(),
            legs,
            "a chaser stops at the pursuit cutoff ({dist} yards)"
        );
    }
}

#[test]
fn a_victim_beyond_the_pursuit_cutoff_stays_unreachable_until_it_returns() {
    let mut w = wolf_fighting(p(260.0, 0.0, 10.0)).attacking(WOLF, HUNTER);
    for (now, distance, failed) in [(0, 260.0, true), (500, 260.0, true), (1_000, 15.0, false)] {
        w = w.tweak_player(HUNTER, |hunter| hunter.at = p(distance, 0.0, 10.0));
        let mut chase = w.pursuits(&catch_all()).pop().unwrap();
        chase.chase_failed = w.last_reachability_failure.take().unwrap_or(false);
        chase_one(&mut w, now, chase);
        assert_eq!(w.last_reachability_failure, Some(failed));
        assert_eq!(w.effects().is_empty(), failed);
    }
}

#[test]
fn a_chase_switches_to_run_mode_once_even_when_its_destination_changes() {
    let mut w = wolf_fighting(p(20.0, 0.0, 10.0)).attacking(WOLF, HUNTER);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    assert_eq!(w.run_toggles, [WOLF]);
    w.advance_clock(500_000);
    w = w.kiting(HUNTER, p(15.0, 20.0, 10.0));
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    assert_eq!(w.run_toggles, [WOLF]);
}

#[test]
fn a_chaser_replans_for_both_straight_running_and_a_sharp_turn() {
    let mut w = wolf_fighting(p(20.0, 0.0, 10.0))
        .kiting(HUNTER, p(20.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    w.advance_clock(500_000);
    w = w.kiting(HUNTER, p(23.0, 0.0, 10.0));
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    assert_eq!(
        w.effects().len(),
        2,
        "the target moved along the same heading"
    );

    w.advance_clock(500_000);
    w = w.kiting(HUNTER, p(23.0, 20.0, 10.0));
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    let legs = w.effects();
    assert_eq!(legs.len(), 3, "a chaser re-aims once the victim veers");
    assert!(legs[2].spline_id > legs[1].spline_id && legs[2].dest.y > 15.0);
    assert!(
        legs[1].spline_id > legs[0].spline_id,
        "the replacement leg carries a newer spline id"
    );

    let mut chase = w.pursuits(&catch_all()).pop().unwrap();
    assert!(chase.chase_sample.is_some());
    chase.different_transports = true;
    chase_one(&mut w, 1_001, chase);
    assert_eq!(w.last_reachability_failure, Some(true));
    assert!(!w.samples.contains_key(&(WOLF, HUNTER)));
    assert_eq!(w.effects().len(), 3, "no route between transports");
}

#[test]
fn a_large_hitbox_interrupts_at_the_sum_of_both_radii_not_the_swing_range() {
    for (radius, expected) in [(0.5, 0), (1.5, 0), (2.0, 1)] {
        let mut w = wolf_fighting(p(7.0, 0.0, 10.0))
            .attacking(WOLF, HUNTER)
            .flying(
                WOLF,
                p(0.0, 0.0, 10.0),
                p(10.0, 0.0, 10.0),
                SETTLED - 500_000,
                LEG_MS,
            );
        w.radii.insert(WOLF, radius);
        let tick = w.tick(false, catch_all());
        chase(&mut w, &tick);
        assert_eq!(w.effects().len(), expected, "owner radius {radius}");
    }
}

#[test]
fn an_active_chaser_interrupts_only_when_the_models_overlap() {
    let launched = SETTLED - 500_000;
    let mut w = wolf_fighting(p(5.75, 0.0, 10.0))
        .facing(WOLF, std::f32::consts::PI)
        .attacking(WOLF, HUNTER)
        .flying(
            WOLF,
            p(0.0, 0.0, 10.0),
            p(10.0, 0.0, 10.0),
            launched,
            LEG_MS,
        );
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    let rendered = p(5.0, 0.0, 10.0);
    let stop = w.effects();
    assert_eq!(
        stop.iter()
            .map(|e| (e.start, e.dest, e.dur_ms, e.facing, e.facing_angle))
            .collect::<Vec<_>>(),
        [(rendered, rendered, 0, true, 0.0)],
        "stop and turn are one facing spline at the rendered point"
    );
    assert!(
        stop[0].spline_id > (launched / 1000) as u32,
        "the stop carries a newer spline id"
    );
    assert_eq!(
        (w.at(WOLF).at, w.at(WOLF).orientation),
        (rendered, 0.0),
        "server and client must agree on where the creature stopped and which way it now looks"
    );

    w.advance_clock(500_000);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    assert_eq!(w.effects().len(), 1, "a settled fight sends nothing");
}

#[test]
fn a_creature_whose_victim_kites_out_of_reach_keeps_chasing() {
    let mut w = wolf_fighting(p(4.0, 0.0, 10.0))
        .kiting(HUNTER, p(4.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    assert_running_legs_to(
        &w,
        &[p(5.4 - MOVING_YD, 0.0, 10.0)],
        "a chaser keeps running to the contact point instead of planting",
    );
}

const STALE_MOVE_WINDOW_MS: u32 = 700;

const APPROACHES: [f32; 8] = [
    0.0,
    std::f32::consts::FRAC_PI_4,
    std::f32::consts::FRAC_PI_2,
    2.356_194_5,
    std::f32::consts::PI,
    -2.356_194_5,
    -std::f32::consts::FRAC_PI_2,
    -std::f32::consts::FRAC_PI_4,
];

#[test]
fn a_standing_victim_inside_reach_is_turned_to_from_every_approach() {
    for bearing in APPROACHES {
        let at = p(3.0 * bearing.cos(), 3.0 * bearing.sin(), 10.0);
        let mut w = wolf_fighting(at).facing(WOLF, 0.0).attacking(WOLF, HUNTER);
        let tick = w.tick(false, catch_all());
        run_cycle(&mut w, tick);

        let sample = w.samples[&(WOLF, HUNTER)];
        w.advance_clock(500_000);
        let tick = w.tick(false, catch_all());
        run_cycle(&mut w, tick);
        assert_eq!(w.samples[&(WOLF, HUNTER)], sample);
        assert!(w.effects().is_empty());
        assert!(angle_diff(w.at(WOLF).orientation, bearing).abs() < 0.005);
    }
}

#[test]
fn a_player_who_just_released_the_movement_key_is_standing_at_once() {
    let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
        .kiting(HUNTER, p(3.0, 0.0, 10.0))
        .stopped(HUNTER)
        .facing(WOLF, std::f32::consts::PI)
        .attacking(WOLF, HUNTER);
    assert!(
        w.since_last_move_ms(HUNTER) < STALE_MOVE_WINDOW_MS,
        "the point of this scenario is a move clock that still reads FRESH"
    );
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    assert!(
        w.effects().is_empty(),
        "SetInFront turns without a facing spline"
    );
    assert_eq!(w.at(WOLF).orientation, 0.0);
}

#[test]
fn a_player_turning_in_place_is_not_translating() {
    let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
        .turning(HUNTER)
        .facing(WOLF, std::f32::consts::PI)
        .attacking(WOLF, HUNTER);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    assert!(
        w.effects().is_empty(),
        "SetInFront turns without a facing spline"
    );
    assert_eq!(w.at(WOLF).orientation, 0.0);
}

#[test]
fn a_chaser_does_not_replan_until_500ms_after_a_launch() {
    let mut w = wolf_fighting(p(20.0, 0.0, 10.0)).attacking(WOLF, HUNTER);
    let tick = w.tick(false, catch_all());
    chase(&mut w, &tick);
    for step in 1..=5 {
        w.advance_clock(100_000);
        w = w.kiting(HUNTER, p(20.0 + step as f32, 0.0, 10.0));
        let tick = w.tick(false, catch_all());
        chase(&mut w, &tick);
        assert_eq!(w.effects().len(), if step == 5 { 2 } else { 1 });
    }
}

#[test]
fn a_chaser_cannot_borrow_the_running_characters_nine_yard_reach() {
    let start = p(14.0, 0.0, 10.0);
    let mut w = wolf_fighting(start)
        .kiting(HUNTER, start)
        .attacking(WOLF, HUNTER);
    let tick = w.tick(false, catch_all());
    chase(&mut w, &tick);
    assert_eq!(w.effects().len(), 1);
    w.advance_clock(500_000);

    // In reach now, but 200 ms at 7 yd/s puts the runner 8 yd away.
    let runner = p(w.drawn(WOLF).x + 6.6, 0.0, 10.0);
    w = w.kiting(HUNTER, runner);
    let tick = w.tick(false, catch_all());
    chase(&mut w, &tick);
    assert_eq!(w.effects().len(), 2, "the wolf must re-aim its running leg");
}

#[test]
fn a_victim_moving_inside_reach_is_never_run_into_or_past_from_any_approach() {
    for bearing in APPROACHES {
        let victim = p(3.0 * bearing.cos(), 3.0 * bearing.sin(), 10.0);
        let mut w = wolf_fighting(victim)
            .kiting(HUNTER, victim)
            .attacking(WOLF, HUNTER);
        let tick = w.tick(false, catch_all());
        run_cycle(&mut w, tick);

        assert!(
            w.effects().is_empty(),
            "current and predicted target both in reach at {bearing}"
        );
    }
}

#[test]
fn a_victim_moving_inside_contact_distance_is_turned_to_not_chased() {
    let mut w = wolf_fighting(p(1.0, 0.0, 10.0))
        .kiting(HUNTER, p(1.0, 0.0, 10.0))
        .facing(WOLF, std::f32::consts::PI)
        .attacking(WOLF, HUNTER);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    assert!(
        w.effects().is_empty(),
        "SetInFront turns without a facing spline"
    );
    assert_eq!(w.at(WOLF).orientation, 0.0);
}

// 0.3 yd is inside two 0.389 yd bounding radii; at SETTLED the wolf has stood still for 4 s.
fn wolf_with_a_character_inside_it() -> Scenario {
    wolf_fighting(p(0.3, 0.0, 10.0)).attacking(WOLF, HUNTER)
}

#[test]
fn two_pursuers_pick_distinct_attack_points_once() {
    let mut w = wolf_fighting(p(20.0, 0.0, 10.0))
        .creature(PACK_MATE, p(0.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .attacking(PACK_MATE, HUNTER)
        .rolls([0, u32::MAX]);
    for _ in 0..2 {
        let tick = w.tick(false, catch_all());
        run_cycle(&mut w, tick);
        w.advance_clock(500_000);
    }
    let legs = w.effects();
    assert_eq!(legs.len(), 2);
    assert!(legs[0].dest.y * legs[1].dest.y < 0.0);
    for leg in legs.iter() {
        assert!(((leg.dest.x - 20.0).hypot(leg.dest.y) - STANDING_YD).abs() < 0.001);
    }
}

#[test]
fn overlapping_attackers_separate_by_walking_within_melee_reach() {
    let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
        .creature(PACK_MATE, p(0.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .attacking(PACK_MATE, HUNTER)
        .rolls([0, 0]);
    let tick = w.tick(false, catch_all());
    chase(&mut w, &tick);
    let legs = w.effects();
    assert_eq!(legs.len(), 1);
    assert_eq!(legs[0].guid, WOLF);
    assert!(!legs[0].run);
    assert!(legs[0].dest.y.abs() > 0.5);
    assert!(in_reach_from(&w.pursuits(&tick.scope)[0], legs[0].dest));
    assert_eq!(w.spreads[&WOLF], 1);
}

#[test]
fn no_backing_and_moving_victims_prevent_overlap_correction() {
    let mut fixed = wolf_with_a_character_inside_it();
    fixed.no_backing.insert(WOLF);
    let moving = wolf_with_a_character_inside_it().kiting(HUNTER, p(0.3, 0.0, 10.0));
    for mut w in [fixed, moving] {
        let tick = w.tick(false, catch_all());
        chase(&mut w, &tick);
        assert!(w.effects().is_empty());
    }
}

#[test]
fn a_creature_walks_back_out_of_a_character_standing_inside_it() {
    let mut w = wolf_with_a_character_inside_it();
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    let legs = w.effects();
    assert!(
        legs.len() == 1
            && !legs[0].run
            && !legs[0].facing
            && legs[0].dur_ms > 0
            && near(legs[0].dest, p(2.8, 0.0, 10.0), 1e-4),
        "a creature inside a Character walks to the point beyond both models: {legs:?}"
    );
}

#[test]
fn the_first_backing_check_does_not_wait_for_two_seconds_of_idle_time() {
    let mut w = wolf_with_a_character_inside_it()
        .tweak(WOLF, |c| c.last_move_ms = (SETTLED / 1000) as u32 - 1);
    let tick = w.tick(false, catch_all());
    chase(&mut w, &tick);
    assert_eq!(w.effects().len(), 1);
    assert!(!w.effects()[0].run);
}

#[test]
fn a_creature_that_walked_back_out_of_a_character_turns_to_face_them_again() {
    let mut w = wolf_with_a_character_inside_it();
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    w.advance_clock(1_500_000);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    assert_eq!(w.effects().len(), 1);
    assert!(near(w.at(WOLF).at, p(2.8, 0.0, 10.0), 0.001));
    assert!((w.at(WOLF).orientation.abs() - std::f32::consts::PI).abs() < 0.001);
}

#[test]
fn a_creature_that_only_turned_still_walks_back_out_of_a_character() {
    let mut w = wolf_with_a_character_inside_it()
        .facing(WOLF, std::f32::consts::PI)
        .tweak(WOLF, |c| c.last_move_ms = (SETTLED / 1000) as u32 - 1_000);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    w.advance_clock(1_500_000);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    assert_eq!(w.effects().len(), 1);
    assert!(!w.effects()[0].facing);
}

#[test]
fn a_creature_pulled_mid_patrol_does_not_walk_on_through_the_character() {
    let mut w = wolf_with_a_character_inside_it()
        .flying(WOLF, p(0.0, 0.0, 10.0), p(10.0, 0.0, 10.0), SETTLED, 4_000)
        .mid_leg(WOLF, (SETTLED / 1000) as u32 + 4_000);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    let effects = w.effects();
    assert!(
        effects.len() == 1 && effects[0].facing && effects[0].dur_ms == 0,
        "the held patrol leg it was walking when pulled must stop at the Character: {effects:?}"
    );
}

#[test]
fn a_casting_creature_does_not_walk_back_out_of_a_character() {
    let mut w = wolf_with_a_character_inside_it().mid_cast(WOLF);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    assert!(
        w.effects().iter().all(|e| e.start == e.dest),
        "a cast roots its caster; cmangos does not step a casting chaser"
    );
}

#[test]
fn a_creature_can_back_away_from_another_creature() {
    let mut w = Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .creature(PACK_MATE, p(0.3, 0.0, 10.0))
        .attacking(WOLF, PACK_MATE);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(w.effects().len(), 1);
    assert!(!w.effects()[0].run);
}

#[test]
fn a_walk_back_rides_out_a_firing_that_comes_early() {
    let mut w = wolf_with_a_character_inside_it();
    let tick = w.firing(SETTLED, crate::creatures::MOVE_TICK_MICROS, catch_all());
    run_cycle(&mut w, tick);

    let tick = w.firing(
        SETTLED + 100_000,
        crate::creatures::MOVE_TICK_MICROS,
        catch_all(),
    );
    run_cycle(&mut w, tick);
    assert_eq!(
        w.effects().len(),
        1,
        "a lagged firing still finishes the walk back"
    );

    let tick = w.firing(
        SETTLED + 1_500_000,
        crate::creatures::MOVE_TICK_MICROS,
        catch_all(),
    );
    run_cycle(&mut w, tick);
    assert!(
        near(w.at(WOLF).at, p(2.8, 0.0, 10.0), 1e-4),
        "the walk back must reach the contact point: {:?}",
        w.at(WOLF).at
    );
}

#[test]
fn a_creature_that_starts_casting_stops_walking_back() {
    let mut w = wolf_with_a_character_inside_it();
    let tick = w.firing(SETTLED, crate::creatures::MOVE_TICK_MICROS, catch_all());
    run_cycle(&mut w, tick);

    w = w.mid_cast(WOLF);
    let tick = w.firing(
        SETTLED + 100_000,
        crate::creatures::MOVE_TICK_MICROS,
        catch_all(),
    );
    run_cycle(&mut w, tick);
    let effects = w.effects();
    assert!(
        effects.len() == 2 && effects[1].facing && effects[1].dur_ms == 0,
        "a cast that begins mid-walk roots the caster where it stands: {effects:?}"
    );
}

#[test]
fn a_creature_that_starts_casting_stops_walking_back_while_its_victim_moves_off() {
    let mut w = wolf_with_a_character_inside_it().caster(WOLF, 30.0);
    let tick = w.firing(SETTLED, crate::creatures::MOVE_TICK_MICROS, catch_all());
    run_cycle(&mut w, tick);

    w = w.mid_cast(WOLF).kiting(HUNTER, p(1.0, 0.0, 10.0));
    let tick = w.firing(
        SETTLED + 200_000,
        crate::creatures::MOVE_TICK_MICROS,
        catch_all(),
    );
    run_cycle(&mut w, tick);
    let effects = w.effects();
    assert!(
        effects.len() == 2 && effects[1].facing && effects[1].dur_ms == 0,
        "a cast roots the caster wherever its victim has gone: {effects:?}"
    );
}

#[test]
fn a_creature_that_switches_victim_stops_walking_back() {
    let mut w = wolf_with_a_character_inside_it().player(RANGER, p(0.3, 2.0, 10.0));
    let tick = w.firing(SETTLED, crate::creatures::MOVE_TICK_MICROS, catch_all());
    run_cycle(&mut w, tick);

    w.retarget(WOLF, RANGER);
    let tick = w.firing(
        SETTLED + 100_000,
        crate::creatures::MOVE_TICK_MICROS,
        catch_all(),
    );
    run_cycle(&mut w, tick);
    let effects = w.effects();
    assert!(
        effects.len() == 2 && effects[1].facing && effects[1].dur_ms == 0,
        "a new victim gets a fresh decision: {effects:?}"
    );
}

#[test]
fn a_target_stopping_in_reach_does_not_cut_the_active_spline() {
    let mut w = wolf_fighting(p(6.0, 0.0, 10.0))
        .kiting(HUNTER, p(6.0, 0.0, 10.0))
        .facing(WOLF, std::f32::consts::PI)
        .attacking(WOLF, HUNTER);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    w.advance_clock(500_000);
    w = w.stopped(HUNTER);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(w.effects().len(), 1);
    assert!(near(w.effects()[0].dest, p(5.9, 0.0, 10.0), 0.001));
    assert!(w.has_leg(WOLF));
}

#[test]
fn a_movement_sensitive_cast_without_a_spell_list_stops_and_releases_a_chase() {
    let mut w = wolf_fighting(p(20.0, 0.0, 10.0)).attacking(WOLF, HUNTER);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    w.advance_clock(500_000);
    w.stationary_casts.insert(WOLF);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    let stop = w.effects()[1];
    assert_eq!(stop.dur_ms, 0);
    assert!(near(stop.dest, p(3.5, 0.0, 10.0), 0.01));

    w.advance_clock(500_000);
    w.stationary_casts.remove(&WOLF);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    let resumed = w.effects()[2];
    assert_eq!(resumed.start, stop.dest);
    assert!(resumed.dest.x > resumed.start.x);
}

#[test]
fn watcher_jan_chases_at_the_template_run_rate() {
    // Golden Trace step_into_sight covers 30.5 yards in 3813 ms.
    let mut w = wolf_fighting(p(30.5 + STANDING_YD, 0.0, 10.0)).attacking(WOLF, HUNTER);
    w.run_speeds
        .insert(WOLF, lyracore_shared::constants::speeds::RUN * 1.14286);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    let leg = w.effects()[0];
    assert!(near(leg.dest, p(30.5, 0.0, 10.0), 0.01));
    assert!(leg.dur_ms.abs_diff(3813) <= 1);
}

#[test]
fn a_wounded_chaser_slows_only_its_run() {
    let mut w = wolf_fighting(p(14.0 + STANDING_YD, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .hurt(WOLF, 5);
    let tick = w.tick(false, catch_all());
    chase(&mut w, &tick);
    assert!(w.effects()[0].dur_ms.abs_diff(4000) <= 1);
    assert_eq!(
        w.speed_of(WOLF, Gait::Walk),
        lyracore_shared::constants::speeds::WALK
    );
}

#[test]
fn every_chase_leg_travels_at_the_configured_run_speed() {
    let run = lyracore_shared::constants::speeds::RUN;
    for (case, twist) in [
        ("a standing victim", (|w| w) as Twist),
        ("a kiting victim", |w: Scenario| {
            w.kiting(HUNTER, p(15.0, 0.0, 10.0))
        }),
    ] {
        let mut w = twist(wolf_fighting(p(15.0, 0.0, 10.0)).attacking(WOLF, HUNTER));
        let tick = w.firing(SETTLED, 500_000, catch_all());
        run_cycle(&mut w, tick);

        let leg = w.effects();
        assert_eq!(leg.len(), 1, "one run leg on the covered firing ({case})");
        let travelled = ((leg[0].dest.x - leg[0].start.x).powi(2)
            + (leg[0].dest.y - leg[0].start.y).powi(2))
        .sqrt();
        let implied = travelled / (leg[0].dur_ms as f32 / 1000.0);
        assert!(
            leg[0].run && (implied - run).abs() < 0.05,
            "a leg travels at run speed: {travelled} yd in {} ms implies {implied} yd/s, not {run} ({case})",
            leg[0].dur_ms
        );
    }
}

#[test]
fn a_chase_leg_is_replaced_when_the_victim_comes_back_toward_the_creature() {
    let run = lyracore_shared::constants::speeds::RUN;
    let mut w = wolf_fighting(p(20.0, 0.0, 10.0))
        .kiting(HUNTER, p(20.0, 0.0, 10.0))
        .facing(WOLF, std::f32::consts::PI)
        .attacking(WOLF, HUNTER);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    w.advance_clock(500_000);
    w = w.kiting(HUNTER, p(12.0, 0.0, 10.0)).stopped(HUNTER);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    let legs = w.effects();
    assert_eq!(
        legs.len(),
        2,
        "exactly one replacement leg this firing, appended to the first"
    );
    let replacement = legs[1];
    assert!(
        near(replacement.start, p(3.5, 0.0, 10.0), 0.01)
            && near(replacement.dest, p(12.0 - STANDING_YD, 0.0, 10.0), 1e-4),
        "the replacement runs from the rendered position to the contact point: {replacement:?}"
    );
    let travelled = ((replacement.dest.x - replacement.start.x).powi(2)
        + (replacement.dest.y - replacement.start.y).powi(2))
    .sqrt();
    let implied = travelled / (replacement.dur_ms as f32 / 1000.0);
    assert!(
        (implied - run).abs() < 0.05,
        "the replacement travels at run speed: {travelled} yd in {} ms implies {implied} yd/s, not {run}",
        replacement.dur_ms
    );
    assert!(
        replacement.spline_id > legs[0].spline_id,
        "the replacement carries a newer spline id"
    );

    for _ in 0..8 {
        w.advance_clock(500_000);
        let tick = w.tick(false, catch_all());
        run_cycle(&mut w, tick);
        assert!(
            w.at(WOLF).at.x <= 12.0 - STANDING_YD + 1e-4,
            "the creature never passes the contact point, got x = {}",
            w.at(WOLF).at.x
        );
    }
    assert!(
        near(w.at(WOLF).at, p(12.0 - STANDING_YD, 0.0, 10.0), 1e-4),
        "the replacement reaches its attack point without stopping at the edge of reach"
    );
    assert_eq!(w.effects().iter().filter(|leg| !leg.facing).count(), 2);
}

#[test]
fn a_creature_victim_with_a_leg_in_flight_is_chased_like_a_kiting_player() {
    let mut w = Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .creature(PACK_MATE, p(4.0, 0.0, 10.0))
        .flying(
            PACK_MATE,
            p(4.0, 0.0, 10.0),
            p(4.0, 20.0, 10.0),
            SETTLED,
            LEG_MS,
        )
        .attacking(WOLF, PACK_MATE);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    assert_running_legs_to(
        &w,
        &[p(4.0 - MOVING_YD, 4.0, 10.0)],
        "a moving creature victim in melee reach is chased like a kiting player",
    );
}

#[test]
fn a_stopped_victim_outside_reach_with_no_leg_in_flight_still_gets_a_closing_leg() {
    let mut w = wolf_fighting(p(15.0, 0.0, 10.0))
        .stopped(HUNTER)
        .attacking(WOLF, HUNTER);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    assert_running_legs_to(
        &w,
        &[p(15.0 - STANDING_YD, 0.0, 10.0)],
        "a standing victim out of reach without a leg in flight gets a closing leg",
    );
}

#[test]
fn an_offensive_caster_holds_at_its_spell_range() {
    let cases: [(&str, Twist, usize); 3] = [
        ("inside its range", |w| w, 0),
        (
            "its victim stepped out of range",
            |w| w.tweak_player(HUNTER, |hunter| hunter.at = p(30.0, 0.0, 10.0)),
            1,
        ),
        ("a wall between them", |w| w.wall_between(WOLF, HUNTER), 1),
    ];
    for (case, twist, legs) in cases {
        let mut w = twist(
            wolf_fighting(p(20.0, 0.0, 10.0))
                .caster(WOLF, 30.0)
                .attacking(WOLF, HUNTER),
        );
        let tick = w.tick(false, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(
            w.effects().len(),
            legs,
            "a caster holds at its range only with line of sight ({case})"
        );
    }
}

#[test]
fn a_pet_without_melee_holds_25_yards_from_a_victim_it_sees() {
    let cases: [(&str, f32, Twist, Option<Point>); 4] = [
        ("inside 25 yd", 20.0, |w| w, None),
        (
            "past 25 yd but inside both combat reaches",
            27.0,
            |w| w,
            None,
        ),
        ("far off", 40.0, |w| w, Some(p(15.0, 0.0, 10.0))),
        (
            "a wall between them",
            20.0,
            |w| w.wall_between(WOLF, HUNTER),
            Some(p(20.0 - CONTACT_YD, 0.0, 10.0)),
        ),
    ];
    for (case, dist, twist, leg) in cases {
        let mut w = twist(
            wolf_fighting(p(dist, 0.0, 10.0))
                .holds_at(WOLF, 25.0)
                .attacking(WOLF, HUNTER),
        );
        let tick = w.tick(false, catch_all());
        run_cycle(&mut w, tick);

        match leg {
            Some(to) => assert_running_legs_to(&w, &[to], case),
            None => assert!(w.effects().is_empty(), "{case}: {:?}", w.effects()),
        }
    }
}

#[test]
fn a_running_pet_without_melee_stops_once_its_victim_is_inside_25_yards() {
    let launched = SETTLED - 500_000;
    let mut w = wolf_fighting(p(29.0, 0.0, 10.0))
        .holds_at(WOLF, 25.0)
        .attacking(WOLF, HUNTER)
        .flying(
            WOLF,
            p(0.0, 0.0, 10.0),
            p(10.0, 0.0, 10.0),
            launched,
            LEG_MS,
        );
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    let rendered = p(5.0, 0.0, 10.0);
    assert_eq!(
        w.effects()
            .iter()
            .map(|e| (e.start, e.dest, e.dur_ms, e.facing))
            .collect::<Vec<_>>(),
        [(rendered, rendered, 0, true)],
        "a pet 24 yd from its victim halts where it is"
    );
}

#[test]
fn a_caster_whose_victim_stops_inside_reach_turns_and_halts_its_leg() {
    let launched = SETTLED - 500_000;
    let mut w = wolf_fighting(p(7.0, 0.0, 10.0))
        .caster(WOLF, 30.0)
        .facing(WOLF, std::f32::consts::PI)
        .attacking(WOLF, HUNTER)
        .flying(
            WOLF,
            p(0.0, 0.0, 10.0),
            p(10.0, 0.0, 10.0),
            launched,
            LEG_MS,
        );
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    let rendered = p(5.0, 0.0, 10.0);
    assert_eq!(
        w.effects()
            .iter()
            .map(|e| (e.start, e.dest, e.dur_ms, e.facing, e.facing_angle))
            .collect::<Vec<_>>(),
        [(rendered, rendered, 0, true, 0.0)],
        "a caster stops and faces a victim inside melee reach"
    );
    assert_eq!((w.at(WOLF).at, w.at(WOLF).orientation), (rendered, 0.0));
}

#[test]
fn a_creature_that_stands_still_turns_to_its_victim_and_throws_no_chase_leg() {
    let far_victim = || {
        wolf_fighting(p(20.0, 0.0, 10.0))
            .attacking(WOLF, HUNTER)
            .facing(WOLF, std::f32::consts::PI)
    };
    let mut chasing = far_victim();
    let tick = chasing.tick(false, catch_all());
    run_cycle(&mut chasing, tick);
    assert!(
        chasing.effects().iter().any(|e| e.dur_ms > 0),
        "without the hold the creature runs at its victim"
    );

    let mut w = far_victim().standing_still(WOLF);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    assert!(
        w.effects().is_empty(),
        "SetInFront turns without a facing spline"
    );
    assert_eq!(w.at(WOLF).orientation, 0.0);
}

#[test]
fn a_crowd_controlled_creature_is_not_moved_by_chase() {
    let mut w = wolf_fighting(p(15.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .rooted(WOLF);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    assert!(
        w.effects().is_empty(),
        "a rooted creature does not slide toward its victim"
    );
}

#[test]
fn a_blocked_chase_goes_around_instead_of_through() {
    let mut w = wolf_fighting(p(20.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .detour(WOLF, (0.0, 20.0));
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.effects().first().map(|e| e.dest),
        Some(p(0.0, 20.0, 10.0)),
        "a chase leg follows the navigation detour"
    );
}

fn wolf_casting(player_at: Point) -> Scenario {
    wolf_fighting(player_at)
        .attacking(WOLF, HUNTER)
        .caster(WOLF, 30.0)
        .lone_spell(WOLF, NUKE)
}

#[test]
fn a_caster_at_spell_range_casts_and_stays_where_it_is() {
    let mut w = wolf_casting(p(20.0, 0.0, 10.0));
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.casts(),
        [(WOLF, NUKE, HUNTER)],
        "a caster begins its cast in the firing it engages"
    );
    assert!(
        w.effects().is_empty() && w.victims() == [(WOLF, HUNTER)],
        "a casting firing throws no closing leg and keeps the engagement"
    );
}

#[test]
fn a_caster_pulled_between_sense_firings_casts_at_once_and_an_engaged_caster_waits() {
    let mut w = wolf_and_player(p(15.0, 0.0, 10.0))
        .caster(WOLF, 30.0)
        .lone_spell(WOLF, NUKE)
        .creature(PACK_MATE, p(0.0, 5.0, 10.0))
        .attacking(PACK_MATE, HUNTER)
        .caster(PACK_MATE, 30.0)
        .lone_spell(PACK_MATE, NUKE);
    let tick = w.tick_at(TickCadence::Proximity, catch_all());
    run_cycle(&mut w, tick);
    assert_eq!(
        w.casts(),
        [(WOLF, NUKE, HUNTER)],
        "only the caster pulled this firing begins a cast before the sense firing"
    );

    w.advance_clock(500_000);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);
    assert!(
        w.casts().contains(&(PACK_MATE, NUKE, HUNTER)),
        "the engaged caster casts on the sense firing: {:?}",
        w.casts()
    );
}

#[test]
fn a_wall_blocked_caster_drops_the_spell_and_closes_instead() {
    let mut w = wolf_casting(p(20.0, 0.0, 10.0)).wall_between(WOLF, HUNTER);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert!(
        w.casts().is_empty() && w.effects().len() == 1,
        "a caster without line of sight closes instead of holding"
    );
}

#[test]
fn a_caster_that_cannot_act_or_is_already_casting_begins_nothing() {
    let held: [(&str, Twist); 2] = [
        ("stunned", |w| w.crowd_controlled(WOLF)),
        ("already casting", |w| w.mid_cast(WOLF)),
    ];
    for (case, hold) in held {
        let mut w = hold(wolf_casting(p(20.0, 0.0, 10.0)));
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert!(
            w.casts().is_empty(),
            "a stun stops the cast and a running cast bar is not restarted ({case})"
        );
    }
}

#[test]
fn the_rotation_fires_its_highest_priority_ready_action() {
    let rotation = |w: Scenario| {
        w.rotation_line(WOLF, HEAL, CastWhen::Hurt(50), 10)
            .rotation_line(WOLF, NUKE, CastWhen::Always, 1)
    };
    let cases: [(&str, Twist, u32, u64); 3] = [
        ("unhurt, so the heal is not eligible", |w| w, NUKE, HUNTER),
        (
            "hurt, so the heal outranks the nuke",
            |w| w.hurt(WOLF, 10),
            HEAL,
            WOLF,
        ),
        (
            "hurt but the heal is on cooldown",
            |w| w.hurt(WOLF, 10).not_ready(HEAL),
            NUKE,
            HUNTER,
        ),
    ];
    for (case, twist, spell_id, target) in cases {
        let mut w = twist(rotation(wolf_casting(p(20.0, 0.0, 10.0))));
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(
            w.casts(),
            [(WOLF, spell_id, target)],
            "the rotation fires its highest-priority ready line ({case})"
        );
    }
}

#[test]
fn a_missing_aura_line_waits_until_the_aura_is_actually_missing() {
    let cases: [(&str, Twist, Vec<CastEffect>); 4] = [
        (
            "the victim lacks the debuff",
            |w| w,
            vec![(WOLF, DEBUFF, HUNTER)],
        ),
        (
            "the victim already has it",
            |w| w.carrying(HUNTER, DEBUFF),
            vec![],
        ),
        (
            "the buff has lapsed",
            |w| {
                w.carrying(HUNTER, DEBUFF)
                    .rotation_line(WOLF, BUFF, CastWhen::SelfLacksIt, 1)
            },
            vec![(WOLF, BUFF, WOLF)],
        ),
        (
            "it is already buffed",
            |w| {
                w.carrying(HUNTER, DEBUFF)
                    .rotation_line(WOLF, BUFF, CastWhen::SelfLacksIt, 1)
                    .carrying(WOLF, BUFF)
            },
            vec![],
        ),
    ];
    for (case, twist, casts) in cases {
        let mut w = twist(wolf_casting(p(20.0, 0.0, 10.0)).rotation_line(
            WOLF,
            DEBUFF,
            CastWhen::VictimLacksIt,
            5,
        ));
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(
            w.casts(),
            casts.as_slice(),
            "a running debuff is not reapplied and a lapsed buff is ({case})"
        );
    }
}

#[test]
fn only_a_creature_with_no_rotation_at_all_falls_back_to_its_one_spell() {
    let cases: [(&str, Twist, Vec<CastEffect>); 3] = [
        ("no rotation", |w| w, vec![(WOLF, NUKE, HUNTER)]),
        (
            "a rotation wins over the lone spell",
            |w| w.rotation_line(WOLF, DEBUFF, CastWhen::Always, 1),
            vec![(WOLF, DEBUFF, HUNTER)],
        ),
        (
            "a rotation this server cannot read is still a rotation",
            |w| w.rotation_line(WOLF, DEBUFF, CastWhen::Never, 1),
            vec![],
        ),
    ];
    for (case, twist, casts) in cases {
        let mut w = twist(wolf_casting(p(20.0, 0.0, 10.0)));
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(
            w.casts(),
            casts.as_slice(),
            "single-spell casters keep casting; an unknown rotation does not fall back ({case})"
        );
    }
}

#[test]
fn a_creature_re_points_at_a_stronger_threat_and_chases_it_in_the_same_cycle() {
    let mut w = wolf_fighting(p(5.0, 0.0, 10.0))
        .player(RANGER, p(20.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .threat(WOLF, HUNTER, 50)
        .threat(WOLF, RANGER, 100);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.victims(),
        [(WOLF, RANGER)],
        "a creature switches to whoever out-threats its target"
    );
    assert_running_legs_to(
        &w,
        &[p(20.0 - STANDING_YD, 0.0, 10.0)],
        "the retarget lands before the movement decision",
    );
}

#[test]
fn equal_threat_leaves_the_target_where_it_is() {
    let mut w = wolf_fighting(p(20.0, 0.0, 10.0))
        .player(RANGER, p(5.0, 0.0, 10.0))
        .attacking(WOLF, RANGER)
        .threat(WOLF, HUNTER, 50)
        .threat(WOLF, RANGER, 50);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.victims(),
        [(WOLF, RANGER)],
        "equal threat is under the margin"
    );
}

#[test]
fn a_creature_switches_past_the_margin_for_the_challengers_distance() {
    let in_melee = p(4.0, 0.0, 10.0);
    let at_range = p(20.0, 0.0, 10.0);
    let cases: [(&str, Point, i64, u64); 3] = [
        ("111% in melee", in_melee, 111, RANGER),
        ("111% at range", at_range, 111, HUNTER),
        ("131% at range", at_range, 131, RANGER),
    ];
    for (case, challenger_at, challenger_threat, victim) in cases {
        let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
            .player(RANGER, challenger_at)
            .attacking(WOLF, HUNTER)
            .threat(WOLF, HUNTER, 100)
            .threat(WOLF, RANGER, challenger_threat);
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(w.victims(), [(WOLF, victim)], "{case}");
    }
}

#[test]
fn a_large_creatures_threat_margin_counts_its_own_melee_reach() {
    for (case, wolf_reach, victim) in [
        ("6 yd is at range for a normal wolf", 1.5, HUNTER),
        ("6 yd is inside a 4 yd combat reach", 4.0, RANGER),
    ] {
        let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
            .combat_reach(WOLF, wolf_reach)
            .player(RANGER, p(6.0, 0.0, 10.0))
            .attacking(WOLF, HUNTER)
            .threat(WOLF, HUNTER, 100)
            .threat(WOLF, RANGER, 111);
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(w.victims(), [(WOLF, victim)], "{case}");
    }
}

#[test]
fn a_large_creature_stops_its_chase_at_its_own_melee_reach() {
    let mut large = wolf_fighting(p(28.0, 0.0, 10.0))
        .combat_reach(WOLF, 2.625)
        .attacking(WOLF, HUNTER);
    let tick = large.tick(false, catch_all());
    run_cycle(&mut large, tick);
    assert_running_legs_to(
        &large,
        &[p(28.0 - 4.9583335, 0.0, 10.0)],
        "both reaches set the attack point",
    );

    let mut w = wolf_fighting(p(7.0, 0.0, 10.0))
        .combat_reach(WOLF, 5.0)
        .attacking(WOLF, HUNTER);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    assert!(
        w.effects().is_empty(),
        "5 + 1.5 + 4/3 yd reaches a victim 7 yd away"
    );

    let mut w = wolf_fighting(p(7.0, 0.0, 10.0)).attacking(WOLF, HUNTER);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    assert_running_legs_to(
        &w,
        &[p(7.0 - STANDING_YD, 0.0, 10.0)],
        "a normal wolf closes from 7 yd",
    );
}

#[test]
fn corrupted_whelps_chase_the_hostile_target_without_casting() {
    for entry in 14022..=14025 {
        let mut w = wolf_fighting(p(7.0, 0.0, 10.0))
            .entry(WOLF, entry)
            .attacking(WOLF, HUNTER)
            .threat(WOLF, HUNTER, 100);
        let tick = w.tick(false, catch_all());
        run_cycle(&mut w, tick);
        assert_eq!(w.victims(), [(WOLF, HUNTER)]);
        assert!(w.casts().is_empty());
        assert_running_legs_to(
            &w,
            &[p(7.0 - STANDING_YD, 0.0, 10.0)],
            "whelp closes to melee",
        );
    }
}

#[test]
fn kelthuzad_adds_switch_only_when_the_selected_victim_is_out_of_reach() {
    for (entry, range, expected) in [
        (16427, 20.0, MAGE),
        (16429, 20.0, MAGE),
        (16427, 4.0, HUNTER),
        (16428, 20.0, HUNTER),
    ] {
        let mut w = wolf_fighting(p(range, 0.0, 10.0))
            .entry(WOLF, entry)
            .player(RANGER, p(3.0, 0.0, 10.0))
            .player(MAGE, p(2.0, 0.0, 10.0))
            .attacking(WOLF, HUNTER)
            .threat(WOLF, HUNTER, 100)
            .threat(WOLF, RANGER, 50)
            .threat(WOLF, MAGE, 1);
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);
        assert_eq!(w.victims(), [(WOLF, expected)]);
    }
}

#[test]
fn a_challenger_in_melee_takes_over_from_a_stronger_one_still_at_range() {
    let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
        .player(RANGER, p(20.0, 0.0, 10.0))
        .player(MAGE, p(4.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .threat(WOLF, HUNTER, 100)
        .threat(WOLF, RANGER, 125)
        .threat(WOLF, MAGE, 115);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(w.victims(), [(WOLF, MAGE)]);
}

#[test]
fn a_taunt_pins_the_target_whatever_the_threat_table_says() {
    let cases: [(&str, Twist, u64); 2] = [
        (
            "pinned on the weaker source",
            |w| w.taunted(WOLF, HUNTER),
            HUNTER,
        ),
        (
            "yanked onto the taunter",
            |w| w.taunted(WOLF, RANGER),
            RANGER,
        ),
    ];
    for (case, taunt, victim) in cases {
        let mut w = taunt(
            wolf_fighting(p(5.0, 0.0, 10.0))
                .player(RANGER, p(20.0, 0.0, 10.0))
                .attacking(WOLF, HUNTER)
                .threat(WOLF, HUNTER, 50)
                .threat(WOLF, RANGER, 100),
        );
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(
            w.victims(),
            [(WOLF, victim)],
            "taunt forces the target until it ends ({case})"
        );
    }
}

#[test]
fn a_creature_turns_from_a_low_priority_victim_to_a_free_source() {
    let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
        .player(RANGER, p(4.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .threat(WOLF, HUNTER, 1000)
        .threat(WOLF, RANGER, 10)
        .standing(HUNTER, SourceStanding::LowPriority);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.victims(),
        [(WOLF, RANGER)],
        "a feared or gouged victim yields to any free source"
    );
}

#[test]
fn a_low_priority_victim_stays_when_a_higher_ranked_challenger_misses_the_margin() {
    let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
        .player(RANGER, p(4.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .threat(WOLF, HUNTER, 100)
        .threat(WOLF, RANGER, 105)
        .standing(HUNTER, SourceStanding::LowPriority);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.victims(),
        [(WOLF, HUNTER)],
        "the free challenger at 105 is checked before the feared victim at 100"
    );
}

#[test]
fn an_unattackable_source_is_never_the_victim() {
    let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
        .player(RANGER, p(4.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .threat(WOLF, HUNTER, 1000)
        .threat(WOLF, RANGER, 10)
        .standing(HUNTER, SourceStanding::Unattackable)
        .standing(RANGER, SourceStanding::LowPriority);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.victims(),
        [(WOLF, RANGER)],
        "even a low-priority source beats one the creature cannot attack"
    );
}

#[test]
fn a_creature_whose_every_source_is_unattackable_evades() {
    let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
        .player(RANGER, p(4.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .threat(WOLF, HUNTER, 1000)
        .threat(WOLF, RANGER, 10)
        .standing(HUNTER, SourceStanding::Unattackable)
        .standing(RANGER, SourceStanding::Unattackable);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert!(w.victims().is_empty(), "the wolf left combat");
    assert_eq!(
        (w.threat_value(WOLF, HUNTER), w.threat_value(WOLF, RANGER)),
        (None, None),
        "the wolf cleared its threat"
    );
}

#[test]
fn a_creature_keeps_fighting_while_one_source_is_attackable() {
    let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
        .player(RANGER, p(15.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .threat(WOLF, HUNTER, 1000)
        .threat(WOLF, RANGER, 10)
        .standing(HUNTER, SourceStanding::Unattackable);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        (w.victims(), w.threat_value(WOLF, RANGER)),
        (vec![(WOLF, RANGER)], Some(10)),
        "a source out of reach is still a valid source"
    );
}

#[test]
fn a_player_owned_pet_never_evades() {
    let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
        .pet(IMP, HUNTER, p(1.0, 0.0, 10.0))
        .attacking(IMP, WOLF)
        .threat(IMP, WOLF, 100)
        .standing(WOLF, SourceStanding::Unattackable);
    let tick = w.tick(true, catch_all());
    threat_retarget(&mut w, &tick.scope);

    assert_eq!(w.victims(), [(IMP, WOLF)]);
}

#[test]
fn a_creature_keeps_an_attackable_victim_that_holds_no_threat_row() {
    let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
        .creature(ESCORT, p(1.0, 0.0, 10.0))
        .attacking(WOLF, ESCORT)
        .threat(WOLF, HUNTER, 1000)
        .standing(HUNTER, SourceStanding::Unattackable);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(w.victims(), [(WOLF, ESCORT)]);
}

#[test]
fn a_creature_evades_when_its_victim_without_a_threat_row_is_unattackable_too() {
    let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
        .creature(ESCORT, p(1.0, 0.0, 10.0))
        .attacking(WOLF, ESCORT)
        .threat(WOLF, HUNTER, 1000)
        .standing(HUNTER, SourceStanding::Unattackable)
        .standing(ESCORT, SourceStanding::Unattackable);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert!(w.victims().is_empty());
}

#[test]
fn a_taunted_creature_does_not_evade_from_unattackable_sources() {
    let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .threat(WOLF, HUNTER, 1000)
        .standing(HUNTER, SourceStanding::Unattackable)
        .taunted(WOLF, HUNTER);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(w.victims(), [(WOLF, HUNTER)]);
}

#[test]
fn a_creature_held_in_place_ranks_a_source_out_of_its_melee_reach_low() {
    let cases: [(&str, Twist, u64); 3] = [
        ("a free wolf keeps its victim at range", |w| w, HUNTER),
        (
            "a rooted wolf turns to the source it reaches",
            |w| w.rooted(WOLF),
            RANGER,
        ),
        (
            "a stunned wolf turns to the source it reaches",
            |w| w.crowd_controlled(WOLF),
            RANGER,
        ),
    ];
    for (case, twist, victim) in cases {
        let mut w = twist(
            wolf_fighting(p(20.0, 0.0, 10.0))
                .player(RANGER, p(3.0, 0.0, 10.0))
                .attacking(WOLF, HUNTER)
                .threat(WOLF, HUNTER, 1000)
                .threat(WOLF, RANGER, 10),
        );
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(w.victims(), [(WOLF, victim)], "{case}");
    }
}

#[test]
fn when_every_source_is_low_priority_the_top_one_wins_without_a_margin() {
    let mut w = wolf_fighting(p(3.0, 0.0, 10.0))
        .player(RANGER, p(4.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .threat(WOLF, HUNTER, 100)
        .threat(WOLF, RANGER, 105)
        .standing(HUNTER, SourceStanding::LowPriority)
        .standing(RANGER, SourceStanding::LowPriority);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.victims(),
        [(WOLF, RANGER)],
        "105% would not pass the 110% margin, but the second pass has no current victim"
    );
}

fn wolf_cornered() -> Scenario {
    wolf_fighting(p(3.0, 0.0, 10.0)).attacking(WOLF, HUNTER)
}

fn healthy_rout_ms() -> u32 {
    (FLEE_LEG_YD / lyracore_shared::constants::speeds::RUN * 1000.0) as u32
}

#[test]
fn a_wounded_runner_breaks_off_and_sprints_away_from_its_victim() {
    let mut w = wolf_cornered().routing(WOLF);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    let now_ms = (SETTLED / 1000) as u32;
    let leg = w.effects();
    assert_eq!(leg.len(), 1, "the rout is the router's SOLE mover");
    assert_eq!(
        (leg[0].dest, leg[0].run),
        (p(-FLEE_LEG_YD, 0.0, 10.0), true),
        "a rout runs the full committed dash away from the foe"
    );
    assert!(
        leg[0].dur_ms > healthy_rout_ms(),
        "a wounded runner is slower than a healthy one"
    );
    assert_eq!(
        w.rout_ends_ms(WOLF),
        now_ms + SCRIPT_FLEE_MS,
        "the rout must be BOUNDED — an unstamped window is a creature that runs until it dies"
    );
    assert!(
        w.flagged().contains(&WOLF) && w.flagged().contains(&HUNTER),
        "a rout re-stamps combat on both sides"
    );
}

#[test]
fn a_wounded_creature_without_a_flee_action_still_pulls_and_fights() {
    let mut w = wolf_and_player(p(3.0, 0.0, 10.0)).hurt(WOLF, 10);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(w.victims(), [(WOLF, HUNTER)]);
    assert!(w.effects().is_empty());
    assert_eq!(w.rout_ends_ms(WOLF), 0);
}

#[test]
fn a_script_flee_without_an_eventai_rule_cuts_the_last_leg_short_then_chases() {
    let mut w = wolf_mid_flight(HALF_WAY)
        .player(HUNTER, p(15.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER);
    let start_ms = (HALF_WAY / 1000) as u32;
    w.stamp_eventai_rout(WOLF, start_ms + 7_000);
    let stop = *w.effects().last().unwrap();
    assert_eq!(stop.dest, p(5.0, 0.0, 10.0));
    assert_eq!(stop.dur_ms, 0);
    // The script stopped the previous leg. The next movement tick starts the escape.
    w.advance_clock(100_000);
    run_once(&mut w);
    let first = *w.effects().last().unwrap();
    assert_eq!(first.start, p(5.0, 0.0, 10.0));
    assert!(first.dest.x < first.start.x);
    assert!(first.dur_ms < 5_900);
    w.advance_clock(5_900_000);
    run_once(&mut w);
    let last = *w.effects().last().unwrap();
    assert_eq!(last.dur_ms, 1_000);
    assert!((last.start.x - last.dest.x - lyracore_shared::constants::speeds::RUN).abs() < 0.01);
    w.advance_clock(1_000_000);
    run_once(&mut w);
    let chase = *w.effects().last().unwrap();
    assert_eq!(chase.start, last.dest);
    assert!(chase.dest.x > chase.start.x);
}

#[test]
fn a_router_rides_its_committed_leg_and_re_rolls_only_once_it_ends() {
    let mut w = wolf_cornered();
    w.stamp_eventai_rout(WOLF, (SETTLED / 1000) as u32 + SCRIPT_FLEE_MS);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    let dur_ms = w.effects()[0].dur_ms;
    assert!(dur_ms + 800 < SCRIPT_FLEE_MS);

    w.advance_clock(500_000);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    assert_eq!(w.effects().len(), 1, "the committed rout leg plays out");
    assert_eq!(
        w.victims(),
        [(WOLF, HUNTER)],
        "a router must stay ENGAGED while it runs, or it can be neither chased down nor killed"
    );

    w.advance_clock(u64::from(dur_ms - 500) * 1000 + 799_000);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    assert_eq!(w.effects().len(), 1, "wait after arrival");
    w.advance_clock(1_000);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    assert_eq!(w.effects().len(), 2, "resume at the pause deadline");
}

#[test]
fn a_creature_resumes_chasing_when_its_scripted_flee_expires() {
    let mut w = wolf_cornered().routing(WOLF);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    let deadline = w.rout_ends_ms(WOLF);

    let travel = w.effects()[0].dur_ms;
    assert!(travel < SCRIPT_FLEE_MS && travel + 800 > SCRIPT_FLEE_MS);
    w.advance_clock(u64::from(SCRIPT_FLEE_MS) * 1000);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    let chase = w.effects()[1];
    assert!(
        chase.dest.x > chase.start.x,
        "after the window the creature closes on its victim"
    );
    assert_eq!(
        w.rout_ends_ms(WOLF),
        deadline,
        "the spent rout clock is not re-stamped"
    );
}

#[test]
fn a_feared_creature_is_moved_by_fear_and_by_nothing_else() {
    let mut w = wolf_fighting(p(15.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .feared_by(WOLF, HUNTER)
        .rolls([u32::MAX / 2, 0]);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    let leg = w.effects();
    assert_eq!(leg.len(), 1, "other movers skip a feared creature");
    assert!(
        leg[0].dest.x < -14.0 && leg[0].run,
        "a feared creature is force-walked AWAY from whoever feared it, at a run; got {:?}",
        leg[0].dest
    );
    assert_eq!(w.victims(), [(WOLF, HUNTER)], "fear does not disengage");
}

#[test]
fn releasing_a_held_fear_replaces_voluntary_motion_with_the_initial_flight() {
    let mut w = wolf_fighting(p(15.0, 0.0, 10.0))
        .feared_by(WOLF, HUNTER)
        .flying(
            WOLF,
            p(0.0, 0.0, 10.0),
            p(10.0, 0.0, 10.0),
            SETTLED + 4_500_000,
            LEG_MS,
        )
        .rolls([u32::MAX / 2, 0]);
    w.advance_clock(5_000_000);
    w.fear_released_at.insert(WOLF, w.now_micros.get());
    run_once(&mut w);

    let flight = w.effects()[0];
    assert_eq!(flight.start, p(5.0, 0.0, 10.0));
    assert!(near(flight.dest, p(-17.4, 0.0, 10.0), 0.001));
}

#[test]
fn fear_replaces_a_voluntary_leg_once_then_can_turn_back_after_landing() {
    let mut w = wolf_mid_flight(HALF_WAY)
        .player(HUNTER, p(15.0, 0.0, 10.0))
        .feared_by(WOLF, HUNTER)
        .rolls([u32::MAX / 2, 0, 0, 0]);
    run_once(&mut w);
    let first = w.effects()[0];
    assert_eq!(first.start, p(5.0, 0.0, 10.0));
    assert!(first.dest.x < -17.0);
    w.advance_clock(2_000_000);
    run_once(&mut w);
    assert_eq!(w.effects().len(), 1, "the initial run is still in flight");

    w.advance_clock(u64::from(first.dur_ms - 2000) * 1000 + 799_000);
    run_once(&mut w);
    assert_eq!(w.effects().len(), 1, "fear pauses after arrival");
    w.advance_clock(1_000);
    run_once(&mut w);
    let legs = w.effects();
    assert_eq!(legs.len(), 2);
    assert_eq!(legs[1].start, first.dest);
    assert!((legs[1].dest.x - first.dest.x - 12.0).abs() < 0.001);
}

#[test]
fn a_door_closing_across_a_fear_path_stops_the_runner() {
    let mut w = wolf_fighting(p(15.0, 0.0, 10.0))
        .feared_by(WOLF, HUNTER)
        .rolls([u32::MAX / 2, 0]);
    run_once(&mut w);
    w.walls
        .borrow_mut()
        .push((p(-1.0, -2.0, 10.0), p(-1.0, 2.0, 10.0)));
    w.advance_clock(500_000);
    let tick = w.tick(false, catch_all());
    advance_legs(&mut w, &tick);
    assert_eq!(w.effects()[1].dest, p(0.0, 0.0, 10.0));
    assert_eq!(w.effects()[1].dur_ms, 0);
}

#[test]
fn a_blocked_escape_stops_the_previous_leg_where_the_creature_is_drawn() {
    let mut w = wolf_mid_flight(HALF_WAY)
        .feared_by(WOLF, HUNTER)
        .detour(WOLF, (5.0, 0.0))
        .rolls([0, 0, 500, 0, 0]);
    run_once(&mut w);
    assert_eq!(w.effects().len(), 1);
    assert_eq!(w.effects()[0].dest, p(5.0, 0.0, 10.0));
    assert_eq!(w.effects()[0].dur_ms, 0);

    w.detours.borrow_mut().remove(&WOLF);
    w.advance_clock(1_499_000);
    run_once(&mut w);
    assert_eq!(w.effects().len(), 1);
    w.advance_clock(1_000);
    run_once(&mut w);
    assert!(w.effects()[1].run);
}

#[test]
fn confusion_walks_again_from_the_original_center_after_landing() {
    let mut w = wolf_fighting(p(15.0, 0.0, 10.0))
        .feared_by(WOLF, HUNTER)
        .rolls([0, u32::MAX, 0, u32::MAX / 2]);
    w.confusion_origins.insert(WOLF, p(0.0, 0.0, 10.0));
    run_once(&mut w);
    assert_eq!(w.effects()[0].dest, p(4.0, 0.0, 10.0));
    assert!(!w.effects()[0].run);
    w.advance_clock(500_000);
    run_once(&mut w);
    assert_eq!(w.effects().len(), 1);
    w.advance_clock(2_000_000);
    run_once(&mut w);
    assert_eq!(w.effects()[1].dest, p(2.0, 0.0, 10.0));
    assert!(!w.effects()[1].run);
}

#[test]
fn a_later_fear_does_not_restart_the_first_casters_initial_flight() {
    let w = wolf_fighting(p(15.0, 0.0, 10.0)).feared_by(WOLF, HUNTER);
    w.advance_clock(2_000_000);
    let mut w = w.feared_by(WOLF, RANGER).rolls([0, 0]);
    run_once(&mut w);
    assert_eq!(w.effects().len(), 1);
    assert_eq!(w.effects()[0].dest, p(12.0, 0.0, 10.0));
}

#[test]
fn two_fear_sources_panic_the_creature_once() {
    let mut w = wolf_fighting(p(15.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .feared_by(WOLF, HUNTER)
        .feared_by(WOLF, RANGER)
        .rolls([u32::MAX / 2, 0]);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(w.effects().len(), 1, "several fear auras make one leg");
}

#[test]
fn fear_owns_a_wounded_runner_and_leaves_its_rout_window_intact() {
    let cases: [(&str, Twist, bool); 2] = [
        ("no flee action", |w| w.hurt(WOLF, 10), false),
        ("already routing", |w| w.routing(WOLF), true),
    ];
    for (case, twist, was_open) in cases {
        let mut w = twist(
            wolf_fighting(p(15.0, 0.0, 10.0))
                .attacking(WOLF, HUNTER)
                .rolls([u32::MAX / 2, 0]),
        )
        .feared_by(WOLF, HUNTER);
        let before = w.rout_ends_ms(WOLF);
        let tick = w.tick(false, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(w.effects().len(), 1, "no rout leg while feared ({case})");
        assert_eq!(
            (w.rout_ends_ms(WOLF), before != 0),
            (before, was_open),
            "fear leaves the rout window unchanged ({case})"
        );
    }
}

#[test]
fn a_crowd_controlled_router_keeps_its_state_and_resumes_when_the_control_ends() {
    let mut w = wolf_cornered().routing(WOLF).rooted(WOLF);
    let open_until = w.rout_ends_ms(WOLF);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    assert!(
        w.effects().is_empty(),
        "a frozen creature must not move at all — not by chase, not by its own rout"
    );
    assert_eq!(
        (w.victims(), w.rout_ends_ms(WOLF)),
        (vec![(WOLF, HUNTER)], open_until),
        "crowd control keeps the engagement and the rout window"
    );

    w.frozen.borrow_mut().remove(&WOLF);
    w.advance_clock(500_000);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.effects().len(),
        1,
        "the creature must resume its rout on the very next firing, inside the window it kept"
    );
}

fn warlock_and_imp(imp_at: Point) -> Scenario {
    Scenario::new(SETTLED)
        .player(HUNTER, p(0.0, 0.0, 10.0))
        .pet(IMP, HUNTER, imp_at)
        // GetRandomAttackPoint rolls an angle when the owner is also attacking.
        // The midpoint keeps the imp on the line to its victim.
        .rolls([u32::MAX / 2])
}

#[test]
fn automatic_returns_block_sight_but_allow_retaliation_until_arrival() {
    for command in [PetOrder::Follow, PetOrder::Stay(p(0.0, 0.0, 10.0))] {
        let mut w = warlock_and_imp(p(20.0, 0.0, 10.0))
            .pet_bar(HUNTER, command, PetReact::Aggressive)
            .creature(WOLF, p(1.0, 0.0, 10.0));
        let mut pet = w.pets(&catch_all(), &[IMP]).pop().unwrap();
        let owner = pet.owner.unwrap();
        pet.resume_follow = command == PetOrder::Follow;
        assert_eq!(pet_victim(&mut w, &pet, &owner), None);
        let away = pet.at;
        pet.at = owner.at;
        assert_eq!(pet_victim(&mut w, &pet, &owner), Some(WOLF));
        pet.at = away;
        w = w.attacking(WOLF, IMP);
        assert_eq!(pet_victim(&mut w, &pet, &owner), Some(WOLF));
    }
}

#[test]
fn retaliation_waits_for_a_swing_but_replacement_uses_the_attacker_set() {
    let mut w = warlock_and_imp(p(0.0, 0.0, 10.0))
        .creature(WOLF, p(1.0, 0.0, 10.0))
        .aiming_at(WOLF, HUNTER);
    let mut pet = w.pets(&catch_all(), &[IMP]).pop().unwrap();
    let owner = pet.owner.unwrap();
    assert_eq!(pet_victim(&mut w, &pet, &owner), None);
    assert!(incoming_attack(&pet, true));
    assert!(!incoming_attack(&pet, false));
    pet.victim = Some(PACK_MATE);
    assert_eq!(pet_victim(&mut w, &pet, &owner), Some(WOLF));
    pet.victim = None;
    w = w
        .creature(FAR_MATE, p(2.0, 0.0, 10.0))
        .creature(PACK_MATE, p(3.0, 0.0, 10.0))
        .attacking(FAR_MATE, HUNTER)
        .attacking(PACK_MATE, HUNTER);
    assert_eq!(pet_victim(&mut w, &pet, &owner), Some(FAR_MATE));
}

#[test]
fn stay_holds_a_retreating_victim_unless_ordered_to_chase() {
    let at = p(0.0, 0.0, 10.0);
    for ordered in [false, true] {
        let mut w = warlock_and_imp(at)
            .pet_bar(HUNTER, PetOrder::Stay(at), PetReact::Defensive)
            .creature(WOLF, p(20.0, 0.0, 10.0))
            .attacking(IMP, WOLF);
        if ordered {
            w = w.pet_attack(HUNTER, WOLF);
        }
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);
        assert_eq!(w.victims(), [(IMP, WOLF)]);
        assert_eq!(w.has_leg(IMP), ordered);
    }
}

#[test]
fn an_explicit_follow_holds_off_attackers_until_the_pet_reaches_its_owner() {
    let mut w = warlock_and_imp(p(20.0, 0.0, 10.0))
        .creature(WOLF, p(19.0, 0.0, 10.0))
        .attacking(WOLF, IMP);
    let mut pet = w.pets(&catch_all(), &[IMP]).pop().unwrap();
    let owner = pet.owner.unwrap();
    assert_eq!(pet_victim(&mut w, &pet, &owner), Some(WOLF));
    pet.command_follow = true;
    assert_eq!(pet_victim(&mut w, &pet, &owner), None);
    pet.at = owner.at;
    assert_eq!(pet_victim(&mut w, &pet, &owner), Some(WOLF));
}

#[test]
fn an_idle_defensive_pet_waits_for_an_attacker_before_assisting() {
    let mut w = warlock_and_imp(p(0.0, 0.0, 10.0))
        .creature(WOLF, p(20.0, 0.0, 10.0))
        .attacking(HUNTER, WOLF);
    let pet = w.pets(&catch_all(), &[IMP]).pop().unwrap();
    assert_eq!(pet_victim(&mut w, &pet, &pet.owner.unwrap()), None);
    w = w.attacking(WOLF, HUNTER);
    assert_eq!(pet_victim(&mut w, &pet, &pet.owner.unwrap()), Some(WOLF));
}

#[test]
fn stay_limits_new_targets_but_keeps_a_living_victim_outside_melee_reach() {
    let at = p(0.0, 0.0, 10.0);
    let mut w = warlock_and_imp(at)
        .pet_bar(HUNTER, PetOrder::Stay(at), PetReact::Defensive)
        .creature(WOLF, p(20.0, 0.0, 10.0))
        .attacking(WOLF, IMP);
    let pet = w.pets(&catch_all(), &[IMP]).pop().unwrap();
    assert_eq!(pet_victim(&mut w, &pet, &pet.owner.unwrap()), None);
    w = w.attacking(IMP, WOLF);
    let pet = w.pets(&catch_all(), &[IMP]).pop().unwrap();
    assert_eq!(pet_victim(&mut w, &pet, &pet.owner.unwrap()), Some(WOLF));
}

#[test]
fn a_pet_takes_its_owners_foe_and_closes_on_it_in_the_same_cycle() {
    let mut w = warlock_and_imp(p(0.0, 0.0, 10.0))
        .creature(WOLF, p(20.0, 0.0, 10.0))
        .in_combat_until(IMP, u64::MAX)
        .attacking(HUNTER, WOLF);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.pet_effects(),
        [PetEffect::Took(IMP, WOLF)],
        "a pet engages what its owner fights"
    );
    assert_eq!(
        w.effects().iter().map(|e| e.guid).collect::<Vec<_>>(),
        [IMP]
    );
    assert_running_legs_to(
        &w,
        &[p(20.0 - STANDING_YD, 0.0, 10.0)],
        "a newly armed pet closes in the same firing",
    );
}

#[test]
fn a_defensive_pet_checks_its_attackers_then_the_owners_victim_then_the_owners_attackers() {
    for (defending_self, assisting, expected) in [
        (true, true, FAR_MATE),
        (false, true, PACK_MATE),
        (false, false, WOLF),
    ] {
        let mut w = warlock_and_imp(p(0.0, 0.0, 10.0))
            .creature(WOLF, p(4.0, 0.0, 10.0))
            .creature(PACK_MATE, p(5.0, 0.0, 10.0))
            .creature(FAR_MATE, p(6.0, 0.0, 10.0))
            .attacking(WOLF, HUNTER);
        if defending_self {
            w = w.attacking(FAR_MATE, IMP);
        }
        if assisting {
            w = w
                .in_combat_until(IMP, u64::MAX)
                .attacking(HUNTER, PACK_MATE);
        }
        let pet = w.pets(&catch_all(), &[IMP]).pop().unwrap();
        assert_eq!(
            pet_victim(&mut w, &pet, &pet.owner.unwrap()),
            Some(expected)
        );
    }
}

#[test]
fn only_a_pet_left_off_passive_assists_its_owner() {
    for (react, assists) in [
        (PetReact::Passive, false),
        (PetReact::Defensive, true),
        (PetReact::Aggressive, true),
    ] {
        let mut w = warlock_and_imp(p(0.0, 0.0, 10.0))
            .creature(WOLF, p(20.0, 0.0, 10.0))
            .in_combat_until(IMP, u64::MAX)
            .attacking(HUNTER, WOLF)
            .pet_bar(HUNTER, PetOrder::Follow, react);
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(
            w.pet_effects() == [PetEffect::Took(IMP, WOLF)],
            assists,
            "a PASSIVE pet does not join ({react:?})"
        );
    }
}

#[test]
fn only_an_aggressive_pet_seeks_a_foe_its_owner_is_not_fighting() {
    for (react, seeks) in [(PetReact::Defensive, false), (PetReact::Aggressive, true)] {
        let mut w = warlock_and_imp(p(0.0, 0.0, 10.0))
            .creature(WOLF, p(6.0, 0.0, 10.0))
            .pet_bar(HUNTER, PetOrder::Follow, react);
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(
            w.pet_effects() == [PetEffect::Took(IMP, WOLF)],
            seeks,
            "only an AGGRESSIVE pet starts a fight ({react:?})"
        );
    }
}

#[test]
fn an_attack_order_wins_over_the_owners_fight_and_a_stale_one_is_dropped() {
    let commanded = || {
        warlock_and_imp(p(0.0, 0.0, 10.0))
            .creature(WOLF, p(20.0, 0.0, 10.0))
            .creature(PACK_MATE, p(-20.0, 0.0, 10.0))
            .attacking(HUNTER, WOLF)
            .pet_attack(HUNTER, PACK_MATE)
    };

    let mut w = commanded();
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);
    assert_eq!(
        w.pet_effects(),
        [PetEffect::Took(IMP, PACK_MATE)],
        "the attack order overrides assist"
    );

    let mut w = commanded().slain(PACK_MATE);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);
    assert_eq!(
        w.pet_effects(),
        [PetEffect::OrderCleared(HUNTER), PetEffect::Took(IMP, WOLF)],
        "an order whose foe died is dropped"
    );
}

#[test]
fn pet_follow_keeps_pace_with_fewer_searches_on_a_straight_run() {
    for speed in [7.0, 14.0] {
        let mut w = warlock_and_imp(p(0.0, 3.0, 10.0));
        w.run_speeds.insert(HUNTER, speed);
        let mut elapsed = 100;
        while elapsed <= 4000 {
            let pet = w.pets(&catch_all(), &[IMP]).pop().unwrap();
            let mut owner = pet.owner.unwrap();
            owner.at.x = speed * elapsed as f32 / 1000.0;
            owner.follow_at.x = owner.at.x + speed * 0.5;
            owner.either_moving = true;
            let Some(PetAction::Follow(leg)) = follow(&w, 4.0, &pet, &owner, None) else {
                panic!("the pet stopped during the run");
            };
            let delay = crate::creatures::pet::follow_delay_ms(FORWARD, leg.dur_ms);
            assert!(delay < leg.dur_ms);
            w.commit_leg(IMP, leg);
            w.advance_clock(u64::from(delay) * 1000);
            elapsed += delay;
            assert!((w.drawn(IMP).x - speed * elapsed as f32 / 1000.0).abs() < 1.5);
        }
        assert!(w.searches.borrow().len() <= 12);
        assert!(w.effects().len() <= 12);
    }
}

#[test]
fn pet_follow_turns_and_stops_beside_the_owner_without_a_jump() {
    let mut w = warlock_and_imp(p(0.0, 3.0, 10.0));
    let mut owner = w.pet_owner(HUNTER).unwrap();
    owner.either_moving = true;
    owner.follow_at.x = 3.5;
    let replan = |w: &mut Scenario, owner: &PetOwner| {
        let pet = w.pets(&catch_all(), &[IMP]).pop().unwrap();
        let Some(PetAction::Follow(leg)) = follow(w, 4.0, &pet, owner, None) else {
            panic!("expected a follow leg");
        };
        w.commit_leg(IMP, leg);
        assert_eq!(w.effects().last().unwrap().start, pet.at);
        leg
    };
    replan(&mut w, &owner);
    w.advance_clock(100_000);
    owner.orientation = std::f32::consts::FRAC_PI_2;
    owner.at = p(0.7, 0.0, 10.0);
    owner.follow_at = p(0.7, 3.5, 10.0);
    let turn = replan(&mut w, &owner);
    assert!(turn.to.0 < 0.0 && turn.to.1 > 3.0);
    w.advance_clock(100_000);
    owner.at.y = 0.7;
    owner.follow_at = owner.at;
    let stop = replan(&mut w, &owner);
    w.advance_clock(u64::from(stop.dur_ms) * 1000);
    assert!(dist_sq(w.drawn(IMP), p(-2.3, 0.7, 10.0)) < 0.0001);
}

#[test]
fn pet_follow_leads_straight_movement_but_never_projects_a_deck_position() {
    use lyracore_shared::movement_flags as mv;

    let at = p(1.0, 2.0, 3.0);
    let project = |flags| chase_math::projection(at, 0.0, flags, 7.0, 0.0, None, 0.5).0;
    assert_eq!(project(mv::FORWARD), p(4.5, 2.0, 3.0));
    assert!(dist_sq(project(mv::STRAFE_RIGHT), p(1.0, -1.5, 3.0)) < 0.0001);
    let diagonal = project(mv::FORWARD | mv::STRAFE_LEFT);
    assert!(diagonal.y > at.y && diagonal.x > at.x);
    assert!((dist_sq(diagonal, at) - 3.5_f32.powi(2)).abs() < 0.0001);
    assert_eq!(project(mv::ON_TRANSPORT | mv::FORWARD), at);
    assert_eq!(project(mv::FALLING_FAR | mv::FORWARD), at);
    assert_eq!(project(0), at);
}

#[test]
fn pet_follow_turns_the_offset_and_leads_a_jump_from_its_velocity() {
    use lyracore_shared::movement_flags as mv;
    let at = p(1.0, 2.0, 3.0);
    let turn = |flag| chase_math::projection(at, 0.0, mv::FORWARD | flag, 7.0, 0.0, None, 0.5);
    let (left, a) = turn(mv::TURN_LEFT);
    let (right, b) = turn(mv::TURN_RIGHT);
    assert!(left.x > at.x && left.y > at.y && right.y < at.y);
    assert_eq!(left.x, right.x);
    assert!(a > 0.0 && a == -b);
    let (jump, _) = chase_math::projection(
        at,
        0.0,
        mv::JUMPING,
        0.0,
        0.0,
        Some([0.0, 1.0, 6.0, 8.0]),
        0.5,
    );
    assert_eq!((jump.x, jump.y), (1.0, 5.0));
    assert!((jump.z - 4.5886).abs() < 0.001);
}

#[test]
fn a_pet_follows_to_the_owners_left_and_holds_near_a_stationary_owner() {
    let mut w = warlock_and_imp(p(-7.0, 0.0, 10.0));
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);
    let leg = w.effects()[0];
    assert!(leg.run);
    assert!(dist_sq(leg.dest, p(0.0, 3.0, 10.0)) < 0.0001);

    let owner = p(10.0, 10.0, 0.0);
    let heading = std::f32::consts::FRAC_PI_2;
    let near = p(10.0, 13.79, 0.0);
    assert_eq!(follow_aim(near, owner, heading, 1.0, false), None);
    for (at, moving) in [(near, true), (p(10.0, 13.81, 0.0), false)] {
        let (x, y) = follow_aim(at, owner, heading, 1.0, moving).unwrap();
        assert!((x - 7.0).abs() < 0.001 && (y - 10.0).abs() < 0.001);
    }
}

#[test]
fn a_pet_returns_to_stay_or_follow_as_its_fight_ends() {
    let stay = p(-10.0, 4.0, 10.0);
    for (command, dest) in [
        (PetOrder::Stay(stay), stay),
        (PetOrder::Follow, p(0.0, 3.0, 10.0)),
    ] {
        let mut w = warlock_and_imp(p(-15.0, 0.0, 10.0))
            .pet_bar(HUNTER, command, PetReact::Passive)
            .pet_attack(HUNTER, PACK_MATE)
            .attacking(IMP, PACK_MATE)
            .creature(PACK_MATE, p(-16.0, 0.0, 10.0))
            .slain(PACK_MATE);
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);
        assert_eq!(
            w.pet_effects(),
            [PetEffect::OrderCleared(HUNTER), PetEffect::StoodDown(IMP)]
        );
        assert_eq!(w.effects().len(), 1);
        assert!(dist_sq(w.effects()[0].dest, dest) < 0.0001);
    }
}

#[test]
fn a_pet_whose_owner_is_gone_or_dead_despawns_and_so_does_its_own_corpse() {
    let cases: [(&str, Twist); 2] = [
        ("the owner died", |w| w.corpse(HUNTER)),
        ("the pet was killed", |w| w.slain(IMP)),
    ];
    for (case, twist) in cases {
        let mut w = twist(warlock_and_imp(p(0.0, 0.0, 10.0)));
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(
            w.pet_effects(),
            [PetEffect::Dismissed(IMP)],
            "a pet without a live owner is removed ({case})"
        );
    }

    let mut orphan = Scenario::new(SETTLED).pet(IMP, HUNTER, p(0.0, 0.0, 10.0));
    let tick = orphan.tick(true, catch_all());
    run_cycle(&mut orphan, tick);
    assert_eq!(
        orphan.pet_effects(),
        [PetEffect::Dismissed(IMP)],
        "an owner who logged out leaves no row at all, and their pet must go with them"
    );
}

#[test]
fn a_frozen_pet_holds_still_and_a_feared_one_is_moved_by_fear_alone() {
    let mut rooted = warlock_and_imp(p(-20.0, 0.0, 10.0)).rooted(IMP);
    let tick = rooted.tick(true, catch_all());
    run_cycle(&mut rooted, tick);
    assert!(
        rooted.effects().is_empty() && rooted.pet_effects().is_empty(),
        "a rooted pet does not follow its owner"
    );

    let mut feared = warlock_and_imp(p(-20.0, 0.0, 10.0))
        .feared_by(IMP, HUNTER)
        .rolls([u32::MAX / 2, 0]);
    let tick = feared.tick(true, catch_all());
    run_cycle(&mut feared, tick);
    assert!(
        feared.pet_effects().is_empty() && feared.effects().len() == 1,
        "fear is the feared pet's only mover"
    );
    assert!(
        feared.effects()[0].dest.x < -20.0,
        "the surviving leg is the fear dash away from the warlock; got {:?}",
        feared.effects()[0].dest
    );
}

#[test]
fn a_pet_told_to_stay_stops_trailing_its_owner_but_still_fights() {
    let stay = |w: Scenario| {
        w.pet_bar(
            HUNTER,
            PetOrder::Stay(p(-20.0, 0.0, 10.0)),
            PetReact::Defensive,
        )
    };

    let mut w = stay(warlock_and_imp(p(-20.0, 0.0, 10.0)));
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);
    assert!(w.effects().is_empty(), "a STAY pet does not follow");

    for (x, engages) in [(-16.0, true), (20.0, false)] {
        let mut w = stay(
            warlock_and_imp(p(-20.0, 0.0, 10.0))
                .creature(WOLF, p(x, 0.0, 10.0))
                .in_combat_until(IMP, u64::MAX)
                .attacking(HUNTER, WOLF),
        );
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);
        assert_eq!(
            w.pet_effects() == [PetEffect::Took(IMP, WOLF)],
            engages,
            "a STAY pet assists only within reach"
        );
    }
}

#[test]
fn a_defensive_pet_keeps_its_victim_when_the_owner_stops_or_changes_targets() {
    for assisting in [false, true] {
        let mut w = warlock_and_imp(p(0.0, 0.0, 10.0))
            .creature(WOLF, p(20.0, 0.0, 10.0))
            .creature(PACK_MATE, p(4.0, 0.0, 10.0))
            .attacking(IMP, WOLF);
        if assisting {
            w = w.attacking(HUNTER, PACK_MATE).attacking(PACK_MATE, IMP);
        }
        let pet = w.pets(&catch_all(), &[IMP]).pop().unwrap();
        assert_eq!(pet_victim(&mut w, &pet, &pet.owner.unwrap()), Some(WOLF));
    }
}

#[test]
fn a_pet_stands_down_without_chasing_its_dead_victim() {
    let mut w = warlock_and_imp(p(0.0, 0.0, 10.0))
        .creature(WOLF, p(20.0, 0.0, 10.0))
        .attacking(IMP, WOLF)
        .slain(WOLF);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.pet_effects(),
        [PetEffect::StoodDown(IMP)],
        "a dead victim ends the fight"
    );
    assert!(
        w.effects().is_empty() && w.victims().is_empty(),
        "a pet that stood down this firing must not also be chased into the fight it just left"
    );
}

#[test]
fn a_wounded_pet_armed_this_firing_closes_instead_of_routing() {
    let mut w = warlock_and_imp(p(0.0, 0.0, 10.0))
        .hurt(IMP, 10)
        .creature(WOLF, p(20.0, 0.0, 10.0))
        .in_combat_until(IMP, u64::MAX)
        .attacking(HUNTER, WOLF);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    let leg = w.effects();
    assert_eq!(leg.len(), 1, "one leg per firing, and it is the chase's");
    assert!(
        leg[0].dest.x > 0.0 && w.rout_ends_ms(IMP) == 0,
        "a pet does not rout"
    );
}

#[test]
fn a_pet_whose_owner_changed_instance_is_snapped_across_rather_than_walked() {
    let mut w = warlock_and_imp(p(-20.0, 0.0, 10.0)).in_instance(IMP, 7);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.pet_effects(),
        [PetEffect::Restaged(IMP, p(0.0, 0.0, 10.0), MAP, INSTANCE)],
        "a pet left on another map or instance is re-placed"
    );
    assert!(
        w.effects().is_empty(),
        "the snap must relay no leg; the AOI create/destroy carries the pet across"
    );
    let imp = w.at(IMP);
    let grid = spatial::grid_cell(0.0, 0.0);
    assert_eq!(
        (imp.at, imp.grid, imp.cell),
        (
            p(0.0, 0.0, 10.0),
            grid,
            spatial::grid_cell_id(grid.0, grid.1)
        ),
        "position, grid address and packed cell move together"
    );
}

#[test]
fn a_pet_told_to_stay_still_crosses_to_the_instance_its_owner_went_to() {
    let mut w = warlock_and_imp(p(-20.0, 0.0, 10.0))
        .in_instance(IMP, 7)
        .pet_bar(
            HUNTER,
            PetOrder::Stay(p(-20.0, 0.0, 10.0)),
            PetReact::Defensive,
        );
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.pet_effects(),
        [PetEffect::Restaged(IMP, p(0.0, 0.0, 10.0), MAP, INSTANCE)],
        "STAY holds a pet where it stands, not on a map or instance its owner left"
    );
}

const FIREBOLT: PetSpell = PetSpell {
    spell_id: 104,
    cast_ms: 2_000,
    cooldown_ms: 0,
    attack: true,
};
const TORMENT: PetSpell = PetSpell {
    spell_id: 105,
    cast_ms: 0,
    cooldown_ms: 5_000,
    attack: true,
};
const BLOOD_PACT: PetSpell = PetSpell {
    spell_id: 108,
    cast_ms: 0,
    cooldown_ms: 0,
    attack: false,
};
const SLICE_FIRING: u64 = crate::creatures::SLICED_TICK_MICROS as u64;

fn imp_fighting_the_wolf(spells: &[PetSpell]) -> Scenario {
    warlock_and_imp(p(0.0, 0.0, 10.0))
        .creature(WOLF, p(20.0, 0.0, 10.0))
        .attacking(HUNTER, WOLF)
        .attacking(IMP, WOLF)
        .autocasting(IMP, spells)
}

fn guid_slice(firing: u64) -> crate::creatures::TickSlice {
    crate::creatures::TickSlice::of_tick(firing)
}

/// Runs the firings, 125 ms apart from `SETTLED`, each for the next guid slice.
fn run_sliced_firings(w: &mut Scenario, firings: std::ops::Range<u64>) {
    for firing in firings {
        let scope = TickScope::sliced(
            crate::creatures::GLOBAL_TICK_INSTANCE,
            [],
            guid_slice(firing),
        );
        let tick = w.firing(SETTLED + firing * SLICE_FIRING, SLICE_FIRING as i64, scope);
        run_cycle(w, tick);
    }
}

#[test]
fn a_pet_off_the_firings_slice_starts_its_next_cast_in_the_firing_its_cast_ends() {
    let mut w = imp_fighting_the_wolf(&[FIREBOLT]);
    run_sliced_firings(&mut w, 0..17);

    let firebolt = (IMP, FIREBOLT.spell_id, WOLF);
    assert_eq!(
        w.autocasts_started(),
        [(SETTLED, firebolt), (SETTLED + 2_000_000, firebolt)],
        "vmangos PetAI::UpdateAI casts again as soon as the two second cast is over"
    );
    assert!(
        !guid_slice(0).owns(IMP) && !guid_slice(16).owns(IMP),
        "neither firing is of the pet's guid slice"
    );
    assert!(
        !TickCadence::for_interval((SETTLED + 2_000_000) as i64, SLICE_FIRING as i64).sense(),
        "the second cast starts on a firing that does not sense"
    );
}

#[test]
fn a_pet_whose_cast_completes_after_the_firing_at_its_end_casts_at_the_next_firing() {
    let mut w = imp_fighting_the_wolf(&[FIREBOLT]);
    run_sliced_firings(&mut w, 0..16);
    w.late_cast_completions.borrow_mut().insert(IMP);
    run_sliced_firings(&mut w, 16..17);

    assert_eq!(
        w.autocasts_started().len(),
        1,
        "the cast is still in progress"
    );
    assert_eq!(w.pet_bar_reads(), [SETTLED]);
    assert_eq!(
        w.autocast_due(IMP),
        SETTLED + 2_000_000,
        "the pet stays due, so the next firing considers it"
    );

    w.late_cast_completions.borrow_mut().remove(&IMP);
    run_sliced_firings(&mut w, 17..18);
    assert_eq!(
        w.autocasts_started()[1],
        (SETTLED + 2_125_000, (IMP, FIREBOLT.spell_id, WOLF))
    );
}

#[test]
fn a_pet_whose_spells_are_on_cooldown_is_not_read_again_until_the_first_one_ends() {
    let mut w = imp_fighting_the_wolf(&[TORMENT]);
    run_sliced_firings(&mut w, 0..41);

    let torment = (IMP, TORMENT.spell_id, WOLF);
    assert_eq!(
        w.autocasts_started(),
        [(SETTLED, torment), (SETTLED + 5_000_000, torment)],
        "the spell is cast again in the firing its five second cooldown ends"
    );
    assert_eq!(
        w.pet_bar_reads(),
        [SETTLED, SETTLED + SLICE_FIRING, SETTLED + 5_000_000],
        "one read for each cast and one that finds the cooldown; none while it runs"
    );
}

#[test]
fn a_pet_whose_spells_all_need_a_victim_is_parked_until_it_takes_one() {
    let mut w = warlock_and_imp(p(0.0, 0.0, 10.0))
        .creature(WOLF, p(20.0, 0.0, 10.0))
        .autocasting(IMP, &[FIREBOLT]);
    run_sliced_firings(&mut w, 0..9);
    assert_eq!(w.pet_bar_reads(), [SETTLED], "one read parks the pet");
    assert_eq!(w.autocast_due(IMP), NEVER_DUE);

    w = w.in_combat_until(IMP, u64::MAX).attacking(HUNTER, WOLF);
    run_sliced_firings(&mut w, 9..33);
    let sensed = SETTLED + 4_000_000;
    assert_eq!(
        w.autocasts_started(),
        [(sensed, (IMP, FIREBOLT.spell_id, WOLF))],
        "the pet casts in the firing that gives it its owner's foe"
    );
    assert_eq!(w.pet_bar_reads(), [SETTLED, sensed]);
}

#[test]
fn a_blocked_buff_retries_at_the_next_firing_even_with_another_spell_on_cooldown() {
    let mut w = warlock_and_imp(p(0.0, 0.0, 10.0))
        .autocasting(IMP, &[TORMENT, BLOOD_PACT])
        .carrying(IMP, BLOOD_PACT.spell_id)
        .cooling_until(IMP, TORMENT, SETTLED + 250_000);
    run_sliced_firings(&mut w, 0..1);
    assert!(w.autocasts_started().is_empty());
    w.auras.borrow_mut().remove(&(IMP, BLOOD_PACT.spell_id));
    run_sliced_firings(&mut w, 1..2);
    assert_eq!(
        w.autocasts_started(),
        [(SETTLED + SLICE_FIRING, (IMP, BLOOD_PACT.spell_id, IMP))]
    );
}

#[test]
fn taking_a_victim_wakes_a_ready_attack_even_while_another_spell_cools_down() {
    let mut w = warlock_and_imp(p(0.0, 0.0, 10.0))
        .creature(WOLF, p(20.0, 0.0, 10.0))
        .autocasting(IMP, &[FIREBOLT, BLOOD_PACT])
        .cooling_until(IMP, BLOOD_PACT, SETTLED + 5_000_000);
    run_sliced_firings(&mut w, 0..1);
    assert_eq!(w.autocast_due(IMP), SETTLED + 5_000_000);
    w.take_victim(IMP, WOLF);
    run_sliced_firings(&mut w, 1..2);
    assert_eq!(
        w.autocasts_started(),
        [(SETTLED + SLICE_FIRING, (IMP, FIREBOLT.spell_id, WOLF))]
    );
}

#[test]
fn a_dead_pet_a_helpless_pet_and_a_pet_whose_owner_is_between_maps_cast_nothing() {
    const NOW: u64 = SETTLED + SLICE_FIRING;
    let fighting = || {
        Scenario::new(NOW)
            .pet(IMP, HUNTER, p(0.0, 0.0, 10.0))
            .creature(WOLF, p(20.0, 0.0, 10.0))
            .attacking(IMP, WOLF)
            .autocasting(IMP, &[FIREBOLT])
    };
    let with_owner = |w: Scenario| w.player(HUNTER, p(0.0, 0.0, 10.0));
    let cases: [(&str, Twist, bool, u64); 5] = [
        ("free", |w| w, true, NOW + 2_000_000),
        ("dead", |w| w.slain(IMP), false, NOW),
        ("crowd controlled", |w| w.crowd_controlled(IMP), false, NOW),
        (
            "feared",
            |w| w.feared_by(IMP, WOLF).rolls([0, 0]),
            false,
            NOW,
        ),
        (
            "in a cast time",
            |w| w.casting_until(IMP, NOW + 1_000_000),
            false,
            NOW + 1_000_000,
        ),
    ];
    for (case, twist, casts, due) in cases {
        let mut w = twist(with_owner(fighting()));
        let tick = w.tick(false, catch_all());
        run_cycle(&mut w, tick);
        assert_eq!(w.autocasts_started().len(), usize::from(casts), "{case}");
        assert_eq!(w.pet_bar_reads().len(), usize::from(casts), "{case}");
        assert_eq!(w.autocast_due(IMP), due, "{case}");
    }

    let mut w = fighting();
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);
    assert!(
        w.autocasts_started().is_empty() && w.pet_bar_reads().is_empty(),
        "an owner between maps has no entity, and its pet waits"
    );
    assert_eq!(w.autocast_due(IMP), NOW);
}

#[test]
fn a_due_row_whose_pet_has_no_entity_is_dropped() {
    let mut w = warlock_and_imp(p(0.0, 0.0, 10.0)).autocasting(ESCORT, &[FIREBOLT]);
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    assert!(!w.pet_autocasts.borrow().contains_key(&ESCORT));
}

#[test]
fn a_pet_with_two_ready_spells_casts_one_and_the_roll_names_which() {
    let instant = |spell_id: u32| PetSpell {
        spell_id,
        cast_ms: 0,
        cooldown_ms: 5_000,
        attack: true,
    };
    for (roll, chosen) in [(0, 106), (1, 107), (2, 106), (7, 107)] {
        let mut w = imp_fighting_the_wolf(&[instant(106), instant(107)]).autocast_rolls([roll]);
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(
            w.autocasts_started(),
            [(SETTLED, (IMP, chosen, WOLF))],
            "vmangos picks urand(0, ready - 1) among the ready spells (roll {roll})"
        );
    }
}

fn casting_imp(imp_at: Point) -> Scenario {
    warlock_and_imp(imp_at)
        .autocasting(IMP, &[FIREBOLT])
        .casting_until(IMP, SETTLED + 1_000_000)
}

#[test]
fn a_casting_pet_takes_a_new_attack_order_at_the_next_sense_tick() {
    let mut w = casting_imp(p(0.0, 0.0, 10.0))
        .creature(WOLF, p(20.0, 0.0, 10.0))
        .creature(PACK_MATE, p(-20.0, 0.0, 10.0))
        .attacking(IMP, WOLF)
        .pet_attack(HUNTER, PACK_MATE);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.pet_effects(),
        [PetEffect::Took(IMP, PACK_MATE)],
        "a cast holds a pet's movement, not its orders"
    );
}

#[test]
fn a_pet_interrupts_its_old_cast_before_taking_a_dead_victims_replacement() {
    let mut w = casting_imp(p(0.0, 0.0, 10.0))
        .creature(WOLF, p(20.0, 0.0, 10.0))
        .creature(PACK_MATE, p(5.0, 0.0, 10.0))
        .attacking(IMP, WOLF)
        .attacking(PACK_MATE, IMP)
        .slain(WOLF);
    let tick = w.tick(true, catch_all());
    pet_behavior(&mut w, &tick, &[IMP]);
    assert_eq!(
        w.pet_effects(),
        [PetEffect::StoodDown(IMP), PetEffect::Took(IMP, PACK_MATE)]
    );
    assert!(!w.pet_is_casting(IMP));
}

#[test]
fn a_casting_pet_whose_fight_is_over_stands_down() {
    let mut w = casting_imp(p(0.0, 0.0, 10.0))
        .creature(WOLF, p(20.0, 0.0, 10.0))
        .attacking(IMP, WOLF)
        .slain(WOLF);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(w.pet_effects(), [PetEffect::StoodDown(IMP)]);
}

#[test]
fn a_casting_pet_whose_owner_is_in_another_instance_is_restaged() {
    let mut w = casting_imp(p(-20.0, 0.0, 10.0)).in_instance(IMP, 7);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.pet_effects(),
        [PetEffect::Restaged(IMP, p(0.0, 0.0, 10.0), MAP, INSTANCE)],
        "a pet does not keep casting where its owner no longer is"
    );
}

#[test]
fn a_casting_pet_starts_no_follow_leg_until_its_cast_ends() {
    for (casting, legs) in [(true, 0), (false, 1)] {
        let far = p(-20.0, 0.0, 10.0);
        let mut w = if casting {
            casting_imp(far)
        } else {
            warlock_and_imp(far)
        };
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(w.effects().len(), legs, "casting: {casting}");
        assert!(w.pet_effects().is_empty());
    }
}

const SETTLED_MS: u64 = SETTLED / 1000;

#[test]
fn a_creature_that_engaged_and_chased_this_cycle_is_not_healed_by_the_same_cycle() {
    let mut w = wolf_fighting(p(15.0, 0.0, 10.0))
        .awake([WOLF])
        .hurt(WOLF, 10);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert!(
        !w.pulls().is_empty() && !w.effects().is_empty(),
        "the wolf pulled and closed on the player this firing"
    );
    assert_eq!(
        w.at(WOLF).health,
        10,
        "regeneration runs after chase and skips the engaged chaser"
    );
}

#[test]
fn an_out_of_combat_unit_recovers_both_bars_and_is_not_moved_by_it() {
    let mut w = Scenario::new(HALF_WAY)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .awake([WOLF])
        .hurt(WOLF, 10)
        .power(WOLF, 20, 100);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    let wolf = w.at(WOLF);
    assert_eq!(
        (wolf.health, wolf.power),
        (15, 25),
        "an out-of-combat unit recovers both bars every sense firing"
    );
    assert!(
        w.effects().is_empty() && wolf.at == p(0.0, 0.0, 10.0),
        "regeneration writes health and power only"
    );
}

#[test]
fn a_unit_in_combat_heals_only_through_a_combat_regen_aura() {
    let cases: [(&str, Twist, u32); 2] = [
        ("no aura, the vanilla default", |w| w, 10),
        ("carrying Troll Regeneration", |w| w.combat_regen(WOLF), 11),
    ];
    for (case, twist, health) in cases {
        let mut w = twist(
            Scenario::new(SETTLED)
                .creature(WOLF, p(0.0, 0.0, 10.0))
                .hurt(WOLF, 10)
                .in_combat_until(WOLF, SETTLED_MS + 1000),
        );
        let tick = w.tick(true, catch_all());
        run_cycle(&mut w, tick);

        assert_eq!(
            w.at(WOLF).health,
            health,
            "combat stops regeneration except from auras ({case})"
        );
    }
}

#[test]
fn a_unit_past_its_combat_deadline_loses_the_flag_and_one_inside_it_keeps_it() {
    let mut w = Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .in_combat_until(WOLF, SETTLED_MS - 1000)
        .creature(PACK_MATE, p(5.0, 0.0, 10.0))
        .in_combat_until(PACK_MATE, SETTLED_MS + 1000);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.unflagged(),
        [WOLF],
        "the combat flag lifts about six seconds after the last hostile action"
    );
    assert!(
        !w.in_combat(WOLF) && w.in_combat(PACK_MATE),
        "only the expired deadline may clear"
    );
}

#[test]
fn combat_entry_outlasts_combat_exit_in_the_same_cycle() {
    let mut w = wolf_fighting(p(5.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .in_combat_until(WOLF, SETTLED_MS - 1000);
    let tick = w.tick(true, catch_all());
    run_cycle(&mut w, tick);

    assert!(
        w.unflagged().is_empty() && w.in_combat(WOLF),
        "exit clears only a deadline already past"
    );
}

#[test]
fn a_creature_the_leash_dropped_walks_home_and_leaves_combat_in_one_cycle() {
    let mut evaded = Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 20.0, 10.0))
        .awake([WOLF])
        .home(WOLF, p(0.0, 0.0, 10.0), false)
        .hurt(WOLF, 10)
        .in_combat_until(WOLF, SETTLED_MS - 1000);
    let tick = evaded.tick(true, catch_all());
    run_cycle(&mut evaded, tick);

    let legs = evaded.effects();
    assert_eq!(legs.len(), 1, "one leg per firing, and it is the walk home");
    assert!(
        legs[0].dest.y < 20.0 && legs[0].run,
        "a released creature runs back to its post; got {:?}",
        legs[0].dest
    );
    assert_eq!(
        (evaded.unflagged(), evaded.at(WOLF).health),
        (vec![WOLF], 10),
        "recovery starts the firing after the flag lifts"
    );

    let mut pursuing = Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 20.0, 10.0))
        .awake([WOLF])
        .home(WOLF, p(0.0, 0.0, 10.0), false)
        .at_war(BEASTS, ALLIANCE)
        .player(HUNTER, p(0.0, 40.0, 10.0))
        .attacking(WOLF, HUNTER)
        .in_combat_until(WOLF, SETTLED_MS - 1000);
    let tick = pursuing.tick(true, catch_all());
    run_cycle(&mut pursuing, tick);

    let legs = pursuing.effects();
    assert_eq!(legs.len(), 1, "one leg per firing, and it is the chase");
    assert!(
        legs[0].dest.y > 20.0 && pursuing.in_combat(WOLF),
        "a live pursuit keeps the creature engaged; got {:?}",
        legs[0].dest
    );
}

#[test]
fn regeneration_and_combat_exit_run_only_on_the_catch_all_sense_firing() {
    let cases: [(&str, bool, TickScope, u32, Vec<u64>); 3] = [
        (
            "the catch-all sense firing",
            true,
            catch_all(),
            15,
            vec![WOLF],
        ),
        ("a movement-only firing", false, catch_all(), 10, vec![]),
        (
            "a dedicated instance firing",
            true,
            TickScope::Only(7),
            10,
            vec![],
        ),
    ];
    for (case, sense, scope, health, unflagged) in cases {
        let mut w = Scenario::new(SETTLED)
            .creature(WOLF, p(5.0, 0.0, 10.0))
            .in_combat_until(WOLF, SETTLED_MS - 1000)
            .creature(PACK_MATE, p(0.0, 0.0, 10.0))
            .hurt(PACK_MATE, 10);
        let tick = w.tick(sense, scope);
        run_cycle(&mut w, tick);

        assert_eq!(
            (w.at(PACK_MATE).health, w.unflagged()),
            (health, unflagged),
            "only the catch-all row regenerates and sweeps deadlines ({case})"
        );
    }
}

#[test]
fn units_leave_combat_by_guid_in_any_row_order() {
    for rows in [[WOLF, PACK_MATE], [PACK_MATE, WOLF]] {
        let mut w = rows
            .into_iter()
            .fold(Scenario::new(SETTLED), |world, guid| {
                world
                    .creature(guid, p(5.0, 0.0, 10.0))
                    .in_combat_until(guid, SETTLED_MS - 1000)
            });
        let tick = w.tick(true, catch_all());
        combat_exit(&mut w, &tick, &rows);
        assert_eq!(w.unflagged(), [WOLF.min(PACK_MATE), WOLF.max(PACK_MATE)]);
    }
}

const DEDICATED: u64 = 7;
const WARDEN: u64 = RANGER + 1;

fn one_fight_per_instance() -> Scenario {
    Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .creature(PACK_MATE, p(0.0, 0.0, 10.0))
        .in_instance(PACK_MATE, DEDICATED)
        .creature(FAR_MATE, p(0.0, 0.0, 10.0))
        .in_instance(FAR_MATE, 9)
        .at_war(BEASTS, ALLIANCE)
        .player(HUNTER, p(15.0, 0.0, 10.0))
        .player(RANGER, p(15.0, 0.0, 10.0))
        .player(WARDEN, p(15.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .attacking(PACK_MATE, RANGER)
        .attacking(FAR_MATE, WARDEN)
}

#[test]
fn the_catch_all_firing_covers_every_instance_exactly_once() {
    let mut w = one_fight_per_instance();
    let tick = w.tick(false, catch_all());
    run_cycle(&mut w, tick);

    assert_eq!(
        w.effects().iter().map(|e| e.guid).collect::<Vec<_>>(),
        [WOLF, PACK_MATE, FAR_MATE],
        "without a dedicated row the seeded row ticks every creature once"
    );
}

#[test]
fn a_dedicated_row_and_the_catch_all_stay_a_strict_partition() {
    let mut w = one_fight_per_instance();
    let tick = w.tick(
        false,
        TickScope::from_rows(
            crate::creatures::GLOBAL_TICK_INSTANCE,
            [crate::creatures::GLOBAL_TICK_INSTANCE, DEDICATED],
        ),
    );
    run_cycle(&mut w, tick);
    let after_catch_all = w.effects().iter().map(|e| e.guid).collect::<Vec<_>>();

    let tick = w.tick(false, TickScope::Only(DEDICATED));
    run_cycle(&mut w, tick);

    assert_eq!(
        after_catch_all,
        [WOLF, FAR_MATE],
        "the catch-all skips a dedicated instance"
    );
    assert_eq!(
        w.effects().iter().map(|e| e.guid).collect::<Vec<_>>(),
        [WOLF, FAR_MATE, PACK_MATE],
        "the two firings move every creature exactly once"
    );
    let mut flagged = w.flagged();
    flagged.sort_unstable();
    let mut once = flagged.clone();
    once.dedup();
    assert_eq!(flagged, once, "each unit is flagged by one row");
}

#[test]
fn movement_runs_every_firing_proximity_aggro_every_second_and_sensing_every_four() {
    let mut settled_at = Vec::new();
    for (interval_micros, firings) in [(100_000i64, 41u64), (crate::creatures::MOVE_TICK_MICROS, 9)]
    {
        let mut w = Scenario::new(0).creature(WOLF, p(0.0, 0.0, 10.0)).flying(
            WOLF,
            p(0.0, 0.0, 10.0),
            p(60.0, 0.0, 10.0),
            0,
            60_000,
        );
        let mut moved = 0u64;
        let mut noticed = 0u64;
        let mut sensed = 0u64;
        let mut eventai = 0u64;
        for k in 0..firings {
            let tick = w.firing(k * interval_micros as u64, interval_micros, catch_all());
            let outcome = run_cycle(&mut w, tick);
            moved += outcome.rows_visited[0].1;
            let ran = |pass: &str| {
                outcome
                    .rows_visited
                    .iter()
                    .filter(|row| row.0 == pass)
                    .count()
            };
            noticed += ran("aggro") as u64;
            sensed += ran("pet") as u64;
            eventai += ran("eventai") as u64;
        }
        assert_eq!(
            (moved, u64::from(w.maintenance_runs.get()), noticed, sensed, eventai),
            (firings, firings, 5, 2, firings),
            "movement, maintenance and EventAI follow each firing, proximity aggro each second and the pet step four seconds"
        );
        settled_at.push(w.at(WOLF).at);
    }
    assert_eq!(
        settled_at[0], settled_at[1],
        "movement per world second is independent of cadence"
    );
}

#[test]
fn discovery_stays_on_the_narrow_candidate_universes() {
    let mut w = Scenario::new(SETTLED)
        .creature(WOLF, p(0.0, 0.0, 10.0))
        .creature(PACK_MATE, p(60.0, 0.0, 10.0))
        .at_war(BEASTS, ALLIANCE)
        .player(HUNTER, p(15.0, 0.0, 10.0))
        .attacking(WOLF, HUNTER)
        .awake([WOLF, PACK_MATE]);
    for i in 0..10 {
        w = w.creature(FAR_MATE + i, p(500.0 + i as f32, 0.0, 10.0));
    }
    w = w.hurt(FAR_MATE, 10);
    let population = w.creatures.borrow().len();

    let tick = w.tick(true, catch_all());
    let outcome = run_cycle(&mut w, tick);

    assert_eq!(
        population, 12,
        "the world is larger than any phase's candidate set"
    );
    assert_eq!(
        (outcome.awake, outcome.rows_visited),
        (
            2,
            vec![
                ("advance", 0),
                ("patrol", 0),
                ("aggro", 1),
                ("pet", 0),
                ("eventai", 0),
                ("cast", 1),
                ("threat_retarget", 1),
                ("pet_autocast", 0),
                ("spell_list", 0),
                ("call_for_help", 0),
                ("chase", 1),
                ("combat_enter", 1),
                ("idle", 2),
                ("regen*", 1),
                ("combat_drop*", 0),
                ("rout", 1),
                ("fear", 0),
            ]
        ),
        "work scales with fights and awake creatures, not the population of {population}"
    );
}

#[test]
fn stoneform_wakes_for_a_visible_player_inside_seventeen_yards_from_the_model_edges() {
    for (distance, player, blocked, pulls) in [
        (17.9, true, false, true),
        (18.0, true, false, false),
        (5.0, false, false, false),
        (5.0, true, true, false),
    ] {
        let mut w = wolf_and_player(p(distance, 0.0, 10.0))
            .entry(WOLF, 16168)
            .tweak_player(HUNTER, |p| p.is_player = player);
        if blocked {
            w = w.wall_between(WOLF, HUNTER);
        }
        w.auras.borrow_mut().insert((WOLF, 29153));
        aggro(&mut w, &catch_all(), &Awake::from_iter([WOLF]));
        assert_eq!(!w.pulls().is_empty(), pulls);
    }
}
