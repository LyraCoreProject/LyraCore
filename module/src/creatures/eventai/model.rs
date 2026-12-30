use super::mobility::SummonDespawn;
use super::presentation::CreaturePresentationInstruction;
use crate::creatures::TickScope;
use crate::quest::EventAiQuestCredit;
use crate::CreatureAiState;

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventAiSubject {
    Entry(u32),
    Guid(u64),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DefinitionRevision {
    pub value: u64,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhaseSet {
    pub bits: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimeWindow {
    pub min_ms: u32,
    pub max_ms: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct CreatureHealthCondition {
    pub min_pct: u8,
    pub max_pct: u8,
    pub allow_out_of_combat: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct TargetRangeCondition {
    pub min_yd: u32,
    pub max_yd: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct FriendlyHealthDeficitCondition {
    pub missing_health: u32,
    pub radius_yd: u32,
    pub percent: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct PercentageCondition {
    pub min_pct: u8,
    pub max_pct: u8,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct KillCondition {
    pub character_only: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeathCondition {
    pub predicate: EventPredicate,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpellEventCondition {
    pub spell_id: u32,
    pub school_mask: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct OutOfCombatSightCondition {
    pub require_non_hostile: bool,
    pub max_range_yd: u32,
    pub character_only: bool,
    pub predicate: EventPredicate,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpawnMapCondition {
    pub map_id: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpawnZoneOrAreaCondition {
    pub zone_or_area_id: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpawnCondition {
    Always,
    Map(SpawnMapCondition),
    ZoneOrArea(SpawnZoneOrAreaCondition),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct FriendlyCrowdControlCondition {
    pub radius_yd: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct FriendlyMissingAuraCondition {
    pub spell_id: u32,
    pub radius_yd: u32,
    pub selection: FriendlyAuraSelection,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum FriendlyAuraSelection {
    NearbyWhileEngaged,
    MatchActorCombatState,
    AnyWhileDisengaged,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct CreatureEntryCondition {
    pub creature_entry: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiveEmoteCondition {
    pub emote_id: u32,
    pub predicate: EventPredicate,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct QuestTakenPredicate {
    pub quest_entry: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventPredicate {
    Always,
    Alliance,
    Horde,
    QuestTaken(QuestTakenPredicate),
    Map(u32),
    QuestIncomplete(u32),
    // vmangos `CONDITION_ACTIVE_GAME_EVENT` on the event, then its reversed form.
    GameEventRunning(u32),
    GameEventNotRunning(u32),
    // Any other translated `conditions` entry, held by the invoker or victim with the creature as
    // source; docs/schema.md#conditions.
    Condition(u32),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct AuraStackCondition {
    pub spell_id: u32,
    pub stacks: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum AiEventKind {
    JustDied,
    CriticalHealth,
    LostHealth,
    LostSomeHealth,
    GotFullHealth,
    CustomA,
    CustomB,
    CrowdControlled,
    CustomC,
    CustomD,
    CustomE,
    CustomF,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiveAiEventCondition {
    pub kind: AiEventKind,
    pub sender_entry: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct GroupDeathCondition {
    pub creature_entry: u32,
    pub is_leader: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct FacingCondition {
    pub behind: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum MovementInform {
    Point(u32),
    Waypoint(u32),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventCondition {
    TimedInCombat(TimeWindow),
    TimedOutOfCombat(TimeWindow),
    CreatureHealth(CreatureHealthCondition),
    CreaturePower(PercentageCondition),
    OnAggro,
    OnKill(KillCondition),
    OnDeath(DeathCondition),
    OnEvade,
    OnSpellHit(SpellEventCondition),
    TargetRange(TargetRangeCondition),
    OutOfCombatSight(OutOfCombatSightCondition),
    OnSpawn(SpawnCondition),
    TargetHealth(PercentageCondition),
    TargetCasting,
    FriendlyHealthDeficit(FriendlyHealthDeficitCondition),
    FriendlyCrowdControlled(FriendlyCrowdControlCondition),
    FriendlyMissingAura(FriendlyMissingAuraCondition),
    OnSummoned(CreatureEntryCondition),
    TargetPower(PercentageCondition),
    OnReachedHome,
    OnReceiveEmote(ReceiveEmoteCondition),
    CreatureAura(AuraStackCondition),
    TargetAura(AuraStackCondition),
    OnSummonedDeath(CreatureEntryCondition),
    CreatureMissingAura(AuraStackCondition),
    TargetMissingAura(AuraStackCondition),
    TimedGeneric(TimeWindow),
    OnReceiveAiEvent(ReceiveAiEventCondition),
    SelectAttackingTarget(TargetRangeCondition),
    FacingTarget(FacingCondition),
    OnSpellHitTarget(SpellEventCondition),
    TargetNotReachable,
    TargetRooted,
    OnHitByAura(u32),
    // Append to preserve stored sight rules and their hostile/non-hostile boolean.
    OutOfCombatSightAny(u32),
    OnStealthAlert,
    OnGroupMemberDied(GroupDeathCondition),
    OnMovementInform(MovementInform),
    OnLeaveCombat,
    OnScriptEvent(ScriptEventCondition),
    OnSummonedDespawn(CreatureEntryCondition),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptEventSend {
    pub event: ScriptEventCondition,
    pub target: InstructionTarget,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct NearbyEvent {
    pub search: super::relay::RelayNearby,
    pub event: ScriptEventCondition,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptEventCondition {
    pub id: u32,
    pub data: u32,
}

impl EventCondition {
    pub(crate) fn kind(self) -> EventKind {
        match self {
            Self::TimedInCombat(_) => EventKind::TimedInCombat,
            Self::TimedOutOfCombat(_) => EventKind::TimedOutOfCombat,
            Self::CreatureHealth(_) => EventKind::CreatureHp,
            Self::CreaturePower(_) => EventKind::CreaturePower,
            Self::OnAggro => EventKind::OnAggro,
            Self::OnMovementInform(arrival) => EventKind::OnMovementInform(arrival),
            Self::OnKill(_) => EventKind::OnKill,
            Self::OnDeath(_) => EventKind::OnDeath,
            Self::OnEvade => EventKind::OnEvade,
            Self::OnLeaveCombat => EventKind::OnLeaveCombat,
            Self::OnSpellHit(_) => EventKind::OnSpellHit,
            Self::TargetRange(_) => EventKind::TargetRange,
            Self::OutOfCombatSight(_) | Self::OutOfCombatSightAny(_) => EventKind::OutOfCombatSight,
            Self::OnSpawn(_) => EventKind::OnSpawn,
            Self::TargetHealth(_) => EventKind::TargetHp,
            Self::TargetCasting => EventKind::TargetCasting,
            Self::TargetRooted => EventKind::TargetRooted,
            Self::OnHitByAura(_) => EventKind::OnSpellHit,
            Self::OnStealthAlert => EventKind::OnStealthAlert,
            Self::FriendlyHealthDeficit(_) => EventKind::FriendlyHpDeficit,
            Self::FriendlyCrowdControlled(_) => EventKind::FriendlyCrowdControlled,
            Self::FriendlyMissingAura(_) => EventKind::FriendlyMissingAura,
            Self::OnGroupMemberDied(death) => EventKind::OnGroupMemberDied(death.is_leader),
            Self::OnSummoned(_) => EventKind::OnSummoned,
            Self::TargetPower(_) => EventKind::TargetPower,
            Self::OnReachedHome => EventKind::OnReachedHome,
            Self::OnScriptEvent(event) => EventKind::OnScriptEvent(event),
            Self::OnReceiveEmote(_) => EventKind::OnReceiveEmote,
            Self::CreatureAura(_) => EventKind::CreatureAura,
            Self::TargetAura(_) => EventKind::TargetAura,
            Self::OnSummonedDeath(_) => EventKind::OnSummonedDeath,
            Self::OnSummonedDespawn(_) => EventKind::OnSummonedDespawn,
            Self::CreatureMissingAura(_) => EventKind::CreatureMissingAura,
            Self::TargetMissingAura(_) => EventKind::TargetMissingAura,
            Self::TimedGeneric(_) => EventKind::TimedGeneric,
            Self::OnReceiveAiEvent(_) => EventKind::OnReceiveAiEvent,
            Self::SelectAttackingTarget(_) => EventKind::SelectAttackingTarget,
            Self::FacingTarget(_) => EventKind::FacingTarget,
            Self::OnSpellHitTarget(_) => EventKind::OnSpellHitTarget,
            Self::TargetNotReachable => EventKind::TargetNotReachable,
        }
    }

    pub(crate) fn runs_while_engaged(self) -> bool {
        match self {
            Self::TimedOutOfCombat(_)
            | Self::OutOfCombatSight(_)
            | Self::OutOfCombatSightAny(_) => false,
            Self::FriendlyMissingAura(condition) => {
                condition.selection != FriendlyAuraSelection::AnyWhileDisengaged
            }
            _ => self.kind().runs_in_cycle(),
        }
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecurrencePolicy {
    Once,
    Repeat(TimeWindow),
    RepeatOnEvent,
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, Eq, PartialEq)]
pub enum InstructionSelection {
    All,
    RandomOne,
    CommandLists(CommandLists),
    GuardedLists(GuardedLists),
    ResolvedLists(ResolvedLists),
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, Eq, PartialEq)]
pub struct GuardedLists {
    pub lists: CommandLists,
    pub conditions: Vec<u32>,
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, Eq, PartialEq)]
pub struct ResolvedLists {
    pub guarded: GuardedLists,
    pub selectors: Vec<Option<DirectSelector>>,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct DirectSelector {
    pub flags: u8,
    pub lookup: DirectLookup,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum DirectLookup {
    Provided,
    Subject(super::relay::RelaySubject),
    Unit(InstructionTarget),
}

impl InstructionSelection {
    pub(super) fn selectors(&self) -> Option<&[Option<DirectSelector>]> {
        match self {
            Self::ResolvedLists(resolved) => Some(&resolved.selectors),
            _ => None,
        }
    }

    pub(super) fn lists(&self) -> Option<(&CommandLists, &[u32])> {
        match self {
            Self::ResolvedLists(resolved) => {
                Some((&resolved.guarded.lists, &resolved.guarded.conditions))
            }
            Self::CommandLists(lists) => Some((lists, &[])),
            Self::GuardedLists(guarded) => Some((&guarded.lists, &guarded.conditions)),
            _ => None,
        }
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, Eq, PartialEq)]
pub struct CommandLists {
    pub ends: Vec<u32>,
    pub abort_on_failure: Vec<u32>,
    pub random: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptEventPolicy {
    pub not_casting: bool,
    pub check_result: bool,
    pub predicate: EventPredicate,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExecutionPolicy {
    Ordinary,
    CombatAction,
    ScriptEvent(ScriptEventPolicy),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum PostureAdmission {
    Any,
    RangedOnly,
    MeleeOnly,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstructionTarget {
    CurrentOpponent,
    SelfActor,
    HighestThreat,
    SecondThreat,
    RandomThreat,
    RandomThreatExceptHighest,
    Invoker,
    Beneficiary,
    AiSender,
    Spawner,
    EventSubject,
    HighestThreatCharacter,
    RandomThreatCharacter,
    RandomThreatCharacterExceptHighest,
    NoExplicitSpellTarget,
    RandomHostileManaUser,
    EligibleCasterArea,
    FarthestHostile,
    ProvidedTarget,
    MapEventTarget(u32),
    NearbyRelaySource(super::relay::RelayNearby),
    MapEventSource(u32),
    CreatureTarget(super::relay::RelaySubject),
    CreatureSource(super::relay::RelaySubject),
    CreatureSelf(super::relay::RelaySubject),
    GameObjectTarget(u64),
    Friendly(super::friendly::FriendlyTarget),
    Threat(ThreatSelection),
    OwnerOrSelf,
    Owner,
    NearestHostilePlayer(u32),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ThreatSelection {
    pub order: ThreatOrder,
    pub flags: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThreatOrder {
    Second,
    Last,
    Random,
    RandomExceptHighest,
    Nearest,
    Farthest,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpellStartMode {
    Direct,
    Triggered,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SpellCasterAdmission {
    Living,
    DeadCreatureCallback,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpellCasterRole {
    Actor,
    Selected,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpellTargetRole {
    Selected,
    Actor,
    Caster,
    None,
    CasterArea,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SpellCastTarget {
    Unit(u64),
    None,
    CasterArea,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpeechMode {
    Say,
    Yell,
    Emote,
    BossEmote,
    ZoneYell,
    ZoneEmote,
    Whisper,
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, Eq, PartialEq)]
pub struct SpeakInstruction {
    pub mode: SpeechMode,
    pub broadcast_ids: Vec<u32>,
    pub legacy_text: String,
    pub target: InstructionTarget,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct CastInstruction {
    pub spell_id: u32,
    pub target: InstructionTarget,
    pub interrupt_previous: bool,
    pub start_mode: SpellStartMode,
    pub caster_role: SpellCasterRole,
    pub target_role: SpellTargetRole,
    pub aura_absent: bool,
    pub character_only: bool,
    pub target_must_be_casting: bool,
    pub main_spell: bool,
    pub distance_after_start: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct EmoteInstruction {
    pub emote_id: u32,
    pub target: InstructionTarget,
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, Eq, PartialEq)]
pub struct RandomEmoteInstruction {
    pub emote_ids: Vec<i32>,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct CallForHelpInstruction {
    pub radius_yd: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct SetPhaseInstruction {
    pub phase: u8,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct IncrementPhaseInstruction {
    pub amount: i32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, Eq, PartialEq)]
pub struct RandomPhaseInstruction {
    pub phases: Vec<u8>,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RandomPhaseRangeInstruction {
    pub min_phase: u8,
    pub max_phase: u8,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct SummonInstruction {
    pub creature_entry: u32,
    pub summon_location_id: u32,
    pub target: InstructionTarget,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpawnAtActorInstruction {
    pub creature_entry: u32,
    pub target: InstructionTarget,
    pub lifetime_ms: u32,
}

/// A [`SummonInstruction`] that names what ends the summon.
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RuledSummonInstruction {
    pub creature_entry: u32,
    pub summon_location_id: u32,
    pub target: InstructionTarget,
    pub despawn: SummonDespawn,
}

/// A [`SpawnAtActorInstruction`] that names what ends the summon.
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RuledSpawnAtActorInstruction {
    pub creature_entry: u32,
    pub lifetime_ms: u32,
    pub target: InstructionTarget,
    pub despawn: SummonDespawn,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RemoveAuraInstruction {
    /// Zero removes all auras, as in Map::ScriptCommand_RemoveAura.
    pub spell_id: u32,
    pub target: InstructionTarget,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ForceDespawnInstruction {
    pub delay_ms: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ThrowAiEventInstruction {
    pub kind: AiEventKind,
    pub radius_yd: u32,
    pub target: InstructionTarget,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct SetStandStateInstruction {
    pub stand_state: u8,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreatureReactState {
    Passive,
    Defensive,
    Aggressive,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct SetReactStateInstruction {
    pub state: CreatureReactState,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RemoveGuardiansInstruction {
    pub creature_entry: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct MissingTextTemplateNoEffect {
    pub template_id: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RangedPostureInstruction {
    pub distance_yd: u32,
    pub angle_degrees: i32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct SetLethalDamageFloorInstruction {
    pub enabled: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum IdleMovementIntent {
    Stationary,
    RandomAroundHomePosition(RandomMovementIntent),
    RandomAroundCurrentPosition(RandomMovementIntent),
    Patrol(PatrolIntent),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RandomMovementIntent {
    pub radius_yd: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct PatrolIntent {
    pub path_id: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum WalkingMode {
    RunByDefault,
    WalkByDefault,
    RunWhileChasing,
    WalkWhileChasing,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum RangedMode {
    None,
    FullCaster,
    Proximity,
    NoMelee,
    Distancer,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum MovementOperation {
    ReplaceIdle(IdleMovementIntent),
    SetPatrolPaused(PatrolPause),
    SetCombatMovement(MovementSwitch),
    SetRangedMode(RangedModeInstruction),
    Face(u64),
    ResetFacing,
    SetWalking(WalkingMode),
    SetImmobilized(ImmobilizationInstruction),
    SetFollowMovement(MovementSwitch),
    Evade(EvadeInstruction),
    StartWaypoints(StartWaypoints),
    SetHome(HomePosition),
    SetDefault(DefaultMovement),
    PushIdle(IdleMovementIntent),
    PushWaypoints(StartWaypoints),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum HomePosition {
    Provided(HomePose),
    Current,
    Reset,
}

/// IEEE 754 bits preserve the authored coordinates in an Eq instruction.
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct HomePose {
    pub x: u32,
    pub y: u32,
    pub z: u32,
    pub facing: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct DefaultMovement {
    pub idle: IdleMovementIntent,
    pub always_replace: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct StartWaypoints {
    pub origin: u8,
    pub point: u32,
    pub delay_ms: u32,
    pub repeat: bool,
    pub guid: u32,
    pub entry: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct PatrolPause {
    pub paused: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct MovementSwitch {
    pub enabled: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScaleSelectedThreatInstruction {
    pub percent: i32,
    pub target: InstructionTarget,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScaleAllThreatInstruction {
    pub percent: i32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RangedModeInstruction {
    pub mode: RangedMode,
    pub distance_yd: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImmobilizationInstruction {
    pub enabled: bool,
    pub combat_only: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct EvadeInstruction {
    pub combat_only: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct FacingInstruction {
    pub target: InstructionTarget,
    pub reset: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct NotifyEncounterInstruction {
    pub binding: crate::encounter::EncounterBinding,
    pub signal: crate::encounter::EncounterSignal,
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, Eq, PartialEq)]
pub struct StartRelayInstruction {
    pub relay_ids: Vec<u32>,
    pub target: InstructionTarget,
    pub catalogue_version: u64,
}

/// The unsigned datalong and signed dataint slots shared by direct and delayed scripts.
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct MapEventCommand {
    pub command: u32,
    pub event_id: u32,
    pub datalong2: u32,
    pub datalong3: u32,
    pub datalong4: u32,
    pub success_condition: i32,
    pub success_script: i32,
    pub failure_condition: i32,
    pub failure_script: i32,
}

impl MapEventCommand {
    fn data(self) -> [u32; 4] {
        [
            self.event_id,
            self.datalong2,
            self.datalong3,
            self.datalong4,
        ]
    }

    fn params(self) -> [i32; 4] {
        [
            self.success_condition,
            self.success_script,
            self.failure_condition,
            self.failure_script,
        ]
    }

    pub(super) fn callbacks(self) -> Result<Vec<u32>, String> {
        lyracore_shared::eventai::map_event_callbacks(self.command, self.data(), self.params())
    }

    pub(super) fn execute(
        self,
        ctx: &spacetimedb::ReducerContext,
        source: u64,
        target: u64,
    ) -> bool {
        let Some((map, instance, _)) =
            crate::map_event::locate(ctx, source).or_else(|| crate::map_event::locate(ctx, target))
        else {
            return false;
        };
        self.execute_on_map(ctx, (map, instance), source, target)
    }

    pub(super) fn execute_on_map(
        self,
        ctx: &spacetimedb::ReducerContext,
        scope: (u32, u64),
        source: u64,
        target: u64,
    ) -> bool {
        crate::map_event::execute(
            ctx,
            scope,
            source,
            target,
            self.command,
            self.data(),
            self.params(),
        )
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct MapEventInstruction {
    pub command: MapEventCommand,
    pub target: InstructionTarget,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptSound {
    pub sound_id: u32,
    pub flags: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlaySoundInstruction {
    pub sound: ScriptSound,
    pub target: InstructionTarget,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SoundPlayback {
    Direct(Option<u64>),
    Distance(Option<u64>),
    Zone,
}

impl ScriptSound {
    // Map::ScriptCommand_PlaySound checks the target even when a zone broadcast wins.
    pub(crate) fn playback(self, player: impl FnOnce() -> Option<u64>) -> Option<SoundPlayback> {
        let target = if self.flags & 1 != 0 {
            Some(player()?)
        } else {
            None
        };
        Some(if self.flags & 2 != 0 {
            SoundPlayback::Distance(target)
        } else if self.flags & 4 != 0 {
            SoundPlayback::Zone
        } else {
            SoundPlayback::Direct(target)
        })
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, Eq, PartialEq)]
pub enum CreatureInstruction {
    Speak(SpeakInstruction),
    Cast(CastInstruction),
    Emote(EmoteInstruction),
    RandomEmote(RandomEmoteInstruction),
    FleeForAssist,
    CallForHelp(CallForHelpInstruction),
    SetPhase(SetPhaseInstruction),
    IncrementPhase(IncrementPhaseInstruction),
    RandomPhase(RandomPhaseInstruction),
    RandomPhaseRange(RandomPhaseRangeInstruction),
    Summon(SummonInstruction),
    SpawnAtActor(SpawnAtActorInstruction),
    RemoveAura(RemoveAuraInstruction),
    ForceDespawn(ForceDespawnInstruction),
    ThrowAiEvent(ThrowAiEventInstruction),
    SetStandState(SetStandStateInstruction),
    SetReactState(SetReactStateInstruction),
    RemoveGuardians(RemoveGuardiansInstruction),
    MissingTextTemplateNoEffect(MissingTextTemplateNoEffect),
    SetRangedPosture(RangedPostureInstruction),
    SetLethalDamageFloor(SetLethalDamageFloorInstruction),
    ForceDeath,
    ScaleSelectedThreat(ScaleSelectedThreatInstruction),
    ScaleAllThreat(ScaleAllThreatInstruction),
    Presentation(CreaturePresentationInstruction),
    QuestCredit(EventAiQuestCredit),
    Movement(MovementOperation),
    SetFacing(FacingInstruction),
    NotifyEncounter(NotifyEncounterInstruction),
    StartRelay(StartRelayInstruction),
    AttackStart(InstructionTarget),
    SetAutoAttack(bool),
    ZoneCombat,
    SetSheath(u8),
    EmptyTextNoEffect,
    FleeWithText(u32),
    CheckedIncrementPhase(IncrementPhaseInstruction),
    RuledSummon(RuledSummonInstruction),
    RuledSpawnAtActor(RuledSpawnAtActorInstruction),
    /// A cast that skips the checks vmangos `Creature::TryToCast` makes without `CF_FORCE_CAST`.
    ForcedCast(CastInstruction),
    /// Command 55, indexed by the percentile roll. Zero clears the list.
    SetSpellList(Vec<u32>),
    ZoneCombatRefresh,
    UpdateCreatureTemplate(u32),
    TargetedEmote(EmoteInstruction),
    /// Command 5 interrupts the source's non-melee slots. Zero matches every spell.
    InterruptCasts(u32),
    PlaySound(PlaySoundInstruction),
    DistanceFromTarget(DistancingInstruction),
    TurnTo(TurnTo),
    SetCommandState(crate::creatures::pet::ScriptPetCommand),
    MapEvent(MapEventInstruction),
    CombatStop(InstructionTarget),
    Object(ObjectCommand),
    SummonObject(crate::gameobject::script::ObjectSummon),
    CustomAnimation(crate::gameobject::script::SpawnAnimation),
    AssistUnit(InstructionTarget),
    AddThreat(InstructionTarget),
    SetVariable(crate::saved_variable::SavedVariable),
    /// Zero names the actor. A nonzero GUID names the authored spawn in its instance.
    RespawnCreature(RespawnInstruction),
    AddAura(ScriptAura),
    TerminateCondition(TerminateCondition),
    CreateItem(CreateItemInstruction),
    SendNearbyEvent(NearbyEvent),
    MeetingStone(MeetingStoneInstruction),
    AsExtraCreature(ExtraCreatureInstruction),
    AsSelectedCreature(SelectedCreatureInstruction),
    MoveTo(PointMove),
    LethalSelfDamage,
    StartForAll(DirectStartForAll),
    LimitedSummon(LimitedSummon),
    RunningSummon(RunningSummon),
    /// Command 5 with `withDelayed`: also cancels a travelling spell that still holds the
    /// generic slot. Zero matches every spell.
    InterruptDelayedCasts(u32),
    /// Command 20 motion type 15: follow the provided target.
    Follow(FollowInstruction),
    Teleport(super::relay::ScriptTeleport),
    SetPvp(ScriptPvp),
    SelectedQuestCredit(SelectedQuestCredit),
    FollowEscort(bool),
    InstanceWrite(DirectInstanceWrite),
    Change(ScriptChangeInstruction),
    DespawnAndReturn(ScriptDespawn),
    CreatureGroup(super::relay::DirectGroup),
    TaxiPath(ScriptTaxi),
    SendScriptEvent(ScriptEventSend),
    SetLethalFloorPercent(u8),
    RandomObjectSummon(RandomObjectSummon),
    ScriptedSummon(RunningSummon),
    Chase(ChaseInstruction),
    MoveHome,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptTaxi {
    pub path: u32,
    pub target: InstructionTarget,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptDespawn {
    pub delay_ms: u32,
    pub respawn_secs: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct DirectInstanceWrite {
    pub target: InstructionTarget,
    pub flags: u8,
    pub write: crate::encounter::script::InstanceWrite,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct SelectedQuestCredit {
    pub request: crate::quest::EventAiQuestCredit,
    pub target: InstructionTarget,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptPvp {
    pub enabled: bool,
    pub target: InstructionTarget,
}

/// vmangos `MotionMaster::MoveFollow`: the offset from both model edges, and the angle from the
/// target's facing. A random angle is drawn once when the command runs.
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChaseInstruction {
    pub victim: bool,
    pub motion: FollowInstruction,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct FollowInstruction {
    pub offset_bits: u32,
    pub angle_bits: u32,
    pub random_angle: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct LimitedSummon {
    pub summon: RuledSummonInstruction,
    pub count: u32,
    pub radius: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RandomObjectSummon {
    pub object: super::relay::RelayNearby,
    pub entry: u32,
    pub lifetime_ms: u32,
    pub count: u32,
    pub radius: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunningSummon {
    pub summon: RuledSummonInstruction,
    pub relay_id: u32,
    pub catalogue_version: u64,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct DirectStartForAll {
    pub command: super::relay::StartForAll,
    pub target: InstructionTarget,
    pub catalogue_version: u64,
}

/// Store coordinates as IEEE bits like HomePose so authored rules retain exact equality.
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct PointMove {
    pub coordinates: super::relay::MoveCoordinates,
    pub target: super::relay::RelaySubject,
    pub movement: super::relay::RelayForcedMovement,
    pub x: u32,
    pub y: u32,
    pub z: u32,
    pub facing: Option<u32>,
    pub travel_ms: u32,
    pub pathfinding: bool,
    pub route_options: u32,
    pub inform_point: Option<u32>,
    pub forced: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, Eq, PartialEq)]
pub struct SelectedCreatureInstruction {
    pub source: InstructionTarget,
    pub action: ExtraCreatureAction,
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, Eq, PartialEq)]
pub struct ExtraCreatureInstruction {
    pub source: super::relay::MapEventExtraCreature,
    pub action: ExtraCreatureAction,
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, Eq, PartialEq)]
pub enum ExtraCreatureAction {
    Phase(SetPhaseInstruction),
    Idle,
    AutoAttack(bool),
    SpellList(Vec<u32>),
    Interrupt(u32),
    CombatStop,
    Movement(MovementOperation),
    LethalFloor(SetLethalDamageFloorInstruction),
    Speak(SpeakInstruction),
    Emote(u32),
    NpcFlags(super::RelayFlagChange),
    UnitFlags(super::RelayFlagChange),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct MeetingStoneInstruction {
    pub area: u32,
    pub target: InstructionTarget,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptChangeInstruction {
    pub change: super::relay::ScriptChange,
    pub target: InstructionTarget,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct CreateItemInstruction {
    pub item: super::relay::ScriptItem,
    pub target: InstructionTarget,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct TerminateCondition {
    pub condition_id: u32,
    pub fail_quest: u32,
    pub when_false: bool,
}

impl TerminateCondition {
    pub(super) fn matches(self, holds: bool) -> bool {
        holds != self.when_false
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptAura {
    pub spell_id: u32,
    pub flags: u8,
    pub target: InstructionTarget,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RespawnInstruction {
    pub spawn_guid: u64,
    pub even_alive: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObjectCommand {
    CloseDoor(super::relay::RelayObjectTimer),
    Activate(super::relay::RelaySubject),
    Reset(super::relay::RelaySubject),
    CloseSelectedDoor(SelectedDoor),
    Resolved(super::relay::GameObjectCommand),
    Selected(super::relay::GameObjectCommand),
    Remove(super::relay::RelaySubject),
    Summon(SelectedObjectSummon),
    OpenDoor(SelectedDoor),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct SelectedObjectSummon {
    pub selector: super::relay::RelaySubject,
    pub summon: crate::gameobject::script::ObjectSummon,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct SelectedDoor {
    pub timer: super::relay::RelayObjectTimer,
    pub selector: super::relay::RelaySubject,
}

/// One turn (command 35), independent of the persistent facing intent.
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum TurnTo {
    ProvidedTarget,
    NearestPlayer(u32),
    /// Preserve the authored f32 exactly in the equatable rule definition.
    OrientationBits(u32),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct DistancingInstruction {
    pub distance_yd: u32,
    pub min_mana_pct: u8,
}

impl CreatureInstruction {
    pub fn cast(&self) -> Option<&CastInstruction> {
        match self {
            Self::Cast(cast) | Self::ForcedCast(cast) => Some(cast),
            _ => None,
        }
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, Eq, PartialEq)]
pub struct EventAiRule {
    pub source_rule_id: u64,
    pub event: EventCondition,
    pub chance_pct: u8,
    pub allowed_phases: PhaseSet,
    pub recurrence: RecurrencePolicy,
    pub selection: InstructionSelection,
    pub execution: ExecutionPolicy,
    pub posture: PostureAdmission,
    pub instructions: Vec<CreatureInstruction>,
}

impl EventAiRule {
    pub(crate) fn reset_at_combat_exit(&self) -> bool {
        if matches!(self.execution, ExecutionPolicy::ScriptEvent(_)) {
            return matches!(self.event, EventCondition::TimedOutOfCombat(_));
        }
        !matches!(
            self.event,
            EventCondition::OnDeath(_)
                | EventCondition::OnSpawn(_)
                | EventCondition::TimedGeneric(_)
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EventAiDefinition {
    pub subject: EventAiSubject,
    pub revision: DefinitionRevision,
    pub rules: Vec<EventAiRule>,
}

impl EventAiDefinition {
    pub(crate) fn empty(creature_guid: u64) -> Self {
        Self {
            subject: EventAiSubject::Guid(creature_guid),
            revision: DefinitionRevision::default(),
            rules: Vec::new(),
        }
    }

    pub(crate) fn has_rule(&self, id: u64) -> bool {
        self.rules.iter().any(|rule| rule.source_rule_id == id)
    }

    pub(crate) fn compose(creature_guid: u64, mut definitions: Vec<Self>) -> Self {
        definitions.sort_unstable_by_key(|definition| match definition.subject {
            EventAiSubject::Entry(entry) => (0, u64::from(entry)),
            EventAiSubject::Guid(guid) => (1, guid),
        });
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"lyracore-eventai-composition-v1");
        let mut rules = Vec::new();
        for definition in definitions {
            match definition.subject {
                EventAiSubject::Entry(entry) => {
                    hasher.update(&[0]);
                    hasher.update(&entry.to_le_bytes());
                }
                EventAiSubject::Guid(guid) => {
                    hasher.update(&[1]);
                    hasher.update(&guid.to_le_bytes());
                }
            }
            hasher.update(&definition.revision.value.to_le_bytes());
            rules.extend(definition.rules);
        }
        if rules.is_empty() {
            return Self::empty(creature_guid);
        }
        rules.sort_by_key(|rule| rule.source_rule_id);
        let revision = u64::from_le_bytes(
            hasher.finalize().as_bytes()[..8]
                .try_into()
                .expect("a BLAKE3 digest has at least eight bytes"),
        );
        Self {
            subject: EventAiSubject::Guid(creature_guid),
            revision: DefinitionRevision { value: revision },
            rules,
        }
    }
}

pub(crate) fn normalized_revision(
    subject: EventAiSubject,
    rules: &[EventAiRule],
) -> DefinitionRevision {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"lyracore-eventai-native-definition-v1");
    hasher.update(format!("{subject:?}:{rules:?}").as_bytes());
    DefinitionRevision {
        value: u64::from_le_bytes(
            hasher.finalize().as_bytes()[..8]
                .try_into()
                .expect("a BLAKE3 digest has at least eight bytes"),
        ),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EventKind {
    TimedInCombat,
    TimedOutOfCombat,
    CreatureHp,
    CreaturePower,
    OnAggro,
    OnKill,
    OnDeath,
    OnEvade,
    OnLeaveCombat,
    OnSpellHit,
    TargetRange,
    OutOfCombatSight,
    OnSpawn,
    TargetHp,
    TargetCasting,
    FriendlyHpDeficit,
    FriendlyCrowdControlled,
    FriendlyMissingAura,
    OnSummoned,
    TargetPower,
    OnReachedHome,
    OnScriptEvent(ScriptEventCondition),
    OnReceiveEmote,
    CreatureAura,
    TargetAura,
    OnSummonedDeath,
    OnSummonedDespawn,
    OnGroupMemberDied(bool),
    CreatureMissingAura,
    TargetMissingAura,
    TimedGeneric,
    OnReceiveAiEvent,
    SelectAttackingTarget,
    FacingTarget,
    OnSpellHitTarget,
    TargetNotReachable,
    TargetRooted,
    OnStealthAlert,
    OnMovementInform(MovementInform),
}

impl EventKind {
    pub(crate) fn supports_repeat_cooldown(self) -> bool {
        !matches!(
            self,
            Self::OnAggro
                | Self::OnGroupMemberDied(_)
                | Self::OnScriptEvent(_)
                | Self::OnDeath
                | Self::OnEvade
                | Self::OnLeaveCombat
                | Self::OnSpawn
                | Self::OnReachedHome
                | Self::TargetNotReachable
        )
    }

    // CreatureEventAI::UpdateEventsOn_UpdateAI omits target mana even though
    // ProcessEvent has a handler for it.
    pub(crate) fn runs_in_cycle(self) -> bool {
        matches!(
            self,
            Self::TimedInCombat
                | Self::TimedOutOfCombat
                | Self::CreatureHp
                | Self::CreaturePower
                | Self::TargetRange
                | Self::OutOfCombatSight
                | Self::TargetHp
                | Self::TargetCasting
                | Self::TargetRooted
                | Self::FriendlyHpDeficit
                | Self::FriendlyCrowdControlled
                | Self::FriendlyMissingAura
                | Self::CreatureAura
                | Self::TargetAura
                | Self::CreatureMissingAura
                | Self::TargetMissingAura
                | Self::TimedGeneric
                | Self::SelectAttackingTarget
                | Self::FacingTarget
        )
    }
}
pub(crate) enum EventAiRequest<'a> {
    Cycle {
        scope: &'a TickScope,
        active: &'a crate::creatures::herd::Awake,
    },
    Edge(EventContext),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EngagedFight {
    pub creature_guid: u64,
    pub victim_guid: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CycleActor {
    pub creature_guid: u64,
    pub current_target_guid: Option<u64>,
    pub engaged: bool,
}

impl CycleActor {
    pub(crate) fn idle(creature_guid: u64) -> Self {
        Self {
            creature_guid,
            current_target_guid: None,
            engaged: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct EventAiUnit {
    pub guid: u64,
    pub entry: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub map_id: u32,
    pub instance_id: u64,
    pub zone_id: u32,
    pub health: u32,
    pub max_health: u32,
    pub power: u32,
    pub max_power: u32,
    pub power_type: u8,
    pub level: u32,
    pub faction_template: u32,
    pub dead: bool,
    pub is_player: bool,
    pub orientation: f32,
    pub owner_guid: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct BroadcastLine {
    pub text: String,
    pub chat_type: u8,
    pub language: u8,
    pub emote: u32,
    pub sound: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SummonLocation {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    pub lifetime_ms: u32,
    pub despawn: SummonDespawn,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EventContext {
    pub kind: EventKind,
    pub creature_guid: u64,
    pub invoker_guid: Option<u64>,
    pub invoker_is_player: Option<bool>,
    pub beneficiary_guid: Option<u64>,
    pub ai_sender_guid: Option<u64>,
    pub spawner_guid: Option<u64>,
    pub event_target_guid: Option<u64>,
    pub current_target_guid: Option<u64>,
    pub spell_id: Option<u32>,
    pub spell_school_mask: u32,
    pub emote_id: Option<u32>,
    pub creature_entry: Option<u32>,
    pub ai_event: Option<AiEventKind>,
    pub engaged: bool,
    pub assisted: bool,
    pub now_ms: u64,
}

impl EventContext {
    pub(crate) fn empty(kind: EventKind, creature_guid: u64, now_ms: u64) -> Self {
        Self {
            kind,
            creature_guid,
            invoker_guid: None,
            invoker_is_player: None,
            beneficiary_guid: None,
            ai_sender_guid: None,
            spawner_guid: None,
            event_target_guid: None,
            current_target_guid: None,
            spell_id: None,
            spell_school_mask: 0,
            emote_id: None,
            creature_entry: None,
            ai_event: None,
            engaged: false,
            assisted: false,
            now_ms,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RuleState {
    pub next_eligible_ms: u64,
    pub consumed: bool,
    pub lifecycle_id: u64,
    pub engagement_id: u64,
    pub invocation_seed: u64,
    pub invocation_started: bool,
    pub executing: bool,
    pub invocation_branch: u32,
    pub paused_at_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CreatureState {
    pub phase: u8,
    pub lifecycle_id: u64,
    pub engagement_id: u64,
    pub ranged_distance: f32,
    pub ranged_angle: f32,
    pub ranged_posture_active: bool,
    pub definition_revision: DefinitionRevision,
}

impl Default for CreatureState {
    fn default() -> Self {
        Self {
            phase: 0,
            lifecycle_id: 1,
            engagement_id: 1,
            ranged_distance: 0.0,
            ranged_angle: 0.0,
            ranged_posture_active: false,
            definition_revision: DefinitionRevision::default(),
        }
    }
}

impl From<CreatureAiState> for CreatureState {
    fn from(row: CreatureAiState) -> Self {
        Self {
            phase: row.phase,
            lifecycle_id: row.lifecycle_id,
            engagement_id: row.engagement_id,
            ranged_distance: row.ranged_distance,
            ranged_angle: row.ranged_angle,
            ranged_posture_active: row.ranged_posture_active,
            definition_revision: DefinitionRevision {
                value: row.definition_revision,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ActionResult {
    Applied,
    Terminate,
    Refused,
    Unsupported,
}
