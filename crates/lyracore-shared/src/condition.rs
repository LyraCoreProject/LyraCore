//! vmangos `ConditionEntry` (Conditions.cpp at d9173eca): one Condition graph for every caller.
//! docs/schema.md#conditions holds the stored codes, the translated kinds and each caller's subjects.

use crate::constants::gossip_condition as encoded;

/// A vmangos `ConditionType`; the stored code is the vmangos number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConditionKind {
    Not,
    Any,
    All,
    Always,
    Aura,
    Item,
    ItemEquipped,
    AreaId,
    ReputationRankMin,
    Team,
    Skill,
    QuestRewarded,
    QuestTaken,
    ArgentDawnCommission,
    SavedVariable,
    ActiveGameEvent,
    Escort,
    ActiveHoliday,
    RaceClass,
    Level,
    SourceEntry,
    Spell,
    QuestAvailable,
    NearbyCreature,
    NearbyGameObject,
    QuestAbsent,
    ItemWithBank,
    Gender,
    IsPlayer,
    SkillBelow,
    CantPathToVictim,
    LastWaypoint,
    HasFlag,
    Reaction,
    ReputationRankMax,
    MapId,
    LineOfSight,
    DistanceToTarget,
    IsMoving,
    HasPet,
    HealthPercent,
    ManaPercent,
    InCombat,
    InGroup,
    Alive,
    ObjectSpawned,
    ObjectLootState,
    InstanceScript,
    InstanceData,
    MapEventData,
    MapEventActive,
    MapEventTargets,
    ObjectFits,
    ObjectState,
    PvpRank,
    SpawnGuid,
    LocalTime,
    DistanceToPosition,
    NearbyPlayer,
    CreatureGroupMember,
    CreatureGroupDead,
    AreaExplored,
    /// A vmangos type the Module has no state for, or a code vmangos does not define.
    Unsupported(i32),
}

const CODES: &[(i32, ConditionKind)] = &[
    (-3, ConditionKind::Not),
    (-2, ConditionKind::Any),
    (-1, ConditionKind::All),
    (0, ConditionKind::Always),
    (1, ConditionKind::Aura),
    (2, ConditionKind::Item),
    (3, ConditionKind::ItemEquipped),
    (4, ConditionKind::AreaId),
    (5, ConditionKind::ReputationRankMin),
    (6, ConditionKind::Team),
    (7, ConditionKind::Skill),
    (8, ConditionKind::QuestRewarded),
    (9, ConditionKind::QuestTaken),
    (10, ConditionKind::ArgentDawnCommission),
    (11, ConditionKind::SavedVariable),
    (12, ConditionKind::ActiveGameEvent),
    (13, ConditionKind::CantPathToVictim),
    (14, ConditionKind::RaceClass),
    (15, ConditionKind::Level),
    (16, ConditionKind::SourceEntry),
    (17, ConditionKind::Spell),
    (18, ConditionKind::InstanceScript),
    (19, ConditionKind::QuestAvailable),
    (20, ConditionKind::NearbyCreature),
    (21, ConditionKind::NearbyGameObject),
    (22, ConditionKind::QuestAbsent),
    (23, ConditionKind::ItemWithBank),
    (25, ConditionKind::Escort),
    (26, ConditionKind::ActiveHoliday),
    (27, ConditionKind::Gender),
    (28, ConditionKind::IsPlayer),
    (29, ConditionKind::SkillBelow),
    (30, ConditionKind::ReputationRankMax),
    (31, ConditionKind::HasFlag),
    (32, ConditionKind::LastWaypoint),
    (33, ConditionKind::MapId),
    (34, ConditionKind::InstanceData),
    (35, ConditionKind::MapEventData),
    (36, ConditionKind::MapEventActive),
    (37, ConditionKind::LineOfSight),
    (38, ConditionKind::DistanceToTarget),
    (39, ConditionKind::IsMoving),
    (40, ConditionKind::HasPet),
    (41, ConditionKind::HealthPercent),
    (42, ConditionKind::ManaPercent),
    (43, ConditionKind::InCombat),
    (44, ConditionKind::Reaction),
    (45, ConditionKind::InGroup),
    (46, ConditionKind::Alive),
    (47, ConditionKind::MapEventTargets),
    (48, ConditionKind::ObjectSpawned),
    (49, ConditionKind::ObjectLootState),
    (50, ConditionKind::ObjectFits),
    (51, ConditionKind::PvpRank),
    (52, ConditionKind::SpawnGuid),
    (53, ConditionKind::LocalTime),
    (54, ConditionKind::DistanceToPosition),
    (55, ConditionKind::ObjectState),
    (56, ConditionKind::NearbyPlayer),
    (57, ConditionKind::CreatureGroupMember),
    (58, ConditionKind::CreatureGroupDead),
    (59, ConditionKind::AreaExplored),
];

/// vmangos `CONDITION_WOW_PATCH`; the importer settles it against the pinned patch.
pub const WOW_PATCH: i32 = 24;

/// vmangos `GENDER_NONE`, which a GameObject reports.
pub const GENDER_NONE: u8 = 2;

pub mod flag {
    pub const REVERSE_RESULT: u8 = 0x1;
    pub const SWAP_TARGETS: u8 = 0x2;
}

impl ConditionKind {
    pub fn from_code(code: i32) -> Self {
        CODES
            .iter()
            .find(|(stored, _)| *stored == code)
            .map_or(Self::Unsupported(code), |&(_, kind)| kind)
    }

    pub fn code(self) -> i32 {
        match self {
            Self::Unsupported(code) => code,
            kind => CODES
                .iter()
                .find(|(_, stored)| *stored == kind)
                .map_or(i32::MIN, |&(code, _)| code),
        }
    }

    /// vmangos `ConditionTargets`: the subjects the check must supply, after a swap.
    fn needs(self) -> Needs {
        use ObjectClass::{Character, Object, Unit};
        match self {
            Self::Not
            | Self::Any
            | Self::All
            | Self::Always
            | Self::SavedVariable
            | Self::ActiveGameEvent
            | Self::Escort
            | Self::ActiveHoliday
            | Self::LocalTime
            | Self::Unsupported(_) => Needs::Nothing,
            Self::Aura
            | Self::Level
            | Self::HasPet
            | Self::HealthPercent
            | Self::ManaPercent
            | Self::InCombat
            | Self::Alive => Needs::Target(Unit),
            Self::Item
            | Self::ItemEquipped
            | Self::ReputationRankMin
            | Self::Team
            | Self::Skill
            | Self::QuestRewarded
            | Self::QuestTaken
            | Self::ArgentDawnCommission
            | Self::RaceClass
            | Self::Spell
            | Self::QuestAvailable
            | Self::QuestAbsent
            | Self::ItemWithBank
            | Self::SkillBelow
            | Self::ReputationRankMax
            | Self::InGroup
            | Self::PvpRank
            | Self::AreaExplored => Needs::Target(Character),
            Self::NearbyCreature
            | Self::NearbyGameObject
            | Self::NearbyPlayer
            | Self::Gender
            | Self::IsPlayer
            | Self::IsMoving
            | Self::DistanceToPosition => Needs::Target(Object),
            Self::SourceEntry | Self::SpawnGuid | Self::HasFlag => Needs::Source(Object),
            Self::CantPathToVictim => Needs::Source(Unit),
            Self::CreatureGroupMember | Self::CreatureGroupDead | Self::LastWaypoint => {
                Needs::Source(ObjectClass::Creature)
            }
            Self::LineOfSight | Self::DistanceToTarget | Self::Reaction => Needs::Both,
            Self::AreaId => Needs::Either,
            Self::MapId
            | Self::ObjectFits
            | Self::InstanceData
            | Self::InstanceScript
            | Self::MapEventData
            | Self::MapEventActive
            | Self::MapEventTargets => Needs::Map,
            Self::ObjectSpawned | Self::ObjectState | Self::ObjectLootState => {
                Needs::Target(ObjectClass::GameObject)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ObjectClass {
    Creature,
    GameObject,
    Object,
    Unit,
    Character,
}

impl ObjectClass {
    fn admits(self, kind: ObjectKind) -> bool {
        match self {
            Self::Creature => kind == ObjectKind::Creature,
            Self::Object => true,
            Self::GameObject => kind == ObjectKind::GameObject,
            Self::Unit => kind != ObjectKind::GameObject,
            Self::Character => kind == ObjectKind::Character,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Needs {
    Nothing,
    Target(ObjectClass),
    Source(ObjectClass),
    Either,
    Both,
    Map,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Condition {
    pub kind: ConditionKind,
    /// The vmangos int32 values as their bits; a kind reads them signed where vmangos compares
    /// signed values.
    pub values: [u32; 4],
    pub flags: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestState {
    /// The quest template does not exist.
    Missing,
    Absent,
    Incomplete,
    Complete,
    Failed,
    Rewarded,
}

/// Who a fact is about: the Character or unit acted on, or the object acting. Swapped targets
/// exchange them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subject {
    Target,
    Source,
}

impl Subject {
    fn other(self) -> Self {
        match self {
            Self::Target => Self::Source,
            Self::Source => Self::Target,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ObjectKind {
    #[default]
    Character,
    Creature,
    GameObject,
}

/// What a condition reads of one subject in one read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SubjectFacts {
    pub kind: ObjectKind,
    /// A creature or GameObject template entry; 0 for a Character.
    pub entry: u32,
    /// The World Source guid of a placed creature or GameObject; 0 otherwise.
    pub spawn_guid: u32,
    pub level: u32,
    pub race: u8,
    pub class: u8,
    /// 0 male, 1 female, or `GENDER_NONE`.
    pub gender: u8,
    pub alive: bool,
    pub in_combat: bool,
    pub health_percent: f32,
    pub mana_percent: f32,
    /// A Character, or a unit a Character owns or controls.
    pub player_owned: bool,
}

/// The candidate selected by a vmangos WorldObject nearest search.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Nearby {
    Creature {
        entry: u32,
        corpse: bool,
        exclude_self: bool,
    },
    GameObject(u32),
    AlivePlayer,
    HostilePlayer,
    FriendlyPlayer,
}

/// The facts one check reads. `None` means the check cannot answer, which makes the condition
/// unavailable; a subject the check lacks is `subject` returning `None`, which fails the condition.
/// An implementation reads each kind of fact once per check, whatever the number of rows it gates.
pub trait ConditionFacts {
    fn subject(&mut self, who: Subject) -> Option<SubjectFacts>;
    /// The map the check runs on, else the source's, else the target's.
    fn map_id(&mut self) -> Option<u32>;
    /// Missing keys read as zero. None means the store is unavailable.
    fn saved_variable(&mut self, _index: u32) -> Option<u32> {
        None
    }
    fn instance_data(&mut self, _source: Subject, _field: u32) -> Option<u32> {
        None
    }
    fn instance_criteria(&mut self, _target: Subject, _map: u32, _criterion: u32) -> Option<bool> {
        None
    }
    fn map_event_active(&mut self, _source: Subject, _event: u32) -> Option<bool> {
        None
    }
    fn map_event_data(&mut self, _source: Subject, _event: u32, _index: u32) -> Option<u32> {
        None
    }
    fn map_event_targets(&mut self, _source: Subject, _event: u32) -> Option<Vec<u64>> {
        None
    }
    fn with_event_target(&mut self, _source: Subject, _guid: u64) -> Option<Box<Self>>
    where
        Self: Sized,
    {
        None
    }
    fn object_spawned(&mut self, _who: Subject) -> Option<bool> {
        None
    }
    fn object_state(&mut self, _who: Subject) -> Option<u8> {
        None
    }
    fn object_loot_state(&mut self, _who: Subject) -> Option<u8> {
        None
    }
    /// A fresh subject cache for the placed object, retaining the effective source.
    fn with_object(
        &mut self,
        _source: Subject,
        _spawn: u32,
    ) -> Result<Option<Box<Self>>, Unavailable>
    where
        Self: Sized,
    {
        Err(Unavailable::Fact(50))
    }
    /// Original leader's spawn id, or zero for an ungrouped creature.
    fn creature_group_leader(&mut self, _who: Subject) -> Option<u32> {
        None
    }
    fn creature_group_dead(&mut self, _who: Subject) -> Option<bool> {
        None
    }
    fn bounding_radius(&mut self, _who: Subject) -> Option<f32> {
        None
    }
    fn line_of_sight(&mut self, _source: Subject, _target: Subject) -> Option<bool> {
        None
    }
    fn moving(&mut self, _who: Subject) -> Option<bool> {
        None
    }
    fn position(&mut self, _who: Subject) -> Option<[f32; 3]> {
        None
    }
    fn nearby(&mut self, _who: Subject, _candidate: Nearby, _radius: u32) -> Option<bool> {
        None
    }
    fn zone_and_area(&mut self, _who: Subject) -> Option<(u32, u32)> {
        None
    }
    fn quest(&mut self, _who: Subject, _quest: u32) -> Option<QuestState> {
        None
    }
    /// Player::CanTakeQuest, including the quest's own condition. Preserve unavailable
    /// requirements through negation and disjunction.
    fn quest_available(&mut self, _who: Subject, _quest: u32) -> Result<bool, Unavailable> {
        Err(Unavailable::Fact(ConditionKind::QuestAvailable.code()))
    }
    fn same_map_instance(&mut self) -> Option<bool> {
        None
    }
    fn cant_path_to_victim(&mut self, _source: Subject) -> Option<bool> {
        None
    }
    fn last_waypoint(&mut self, _source: Subject) -> Option<u32> {
        None
    }
    fn flag_field(&mut self, _source: Subject, _field: u32) -> Option<u32> {
        None
    }
    fn reaction_to(&mut self, _from: Subject, _to: Subject) -> Option<u8> {
        None
    }
    fn holiday_running(&mut self, _holiday: u32) -> Option<bool> {
        None
    }
    fn game_event_running(&mut self, _event: u32) -> Option<bool> {
        None
    }
    /// `effect` names one effect index; `None` asks for any effect of the spell.
    fn has_aura(&mut self, _who: Subject, _spell: u32, _effect: Option<u8>) -> Option<bool> {
        None
    }
    /// vmangos `CONDITION_AD_COMMISSION_AURA`: an Aura of spell visual 3580 on an ability or a
    /// spell castable while mounted.
    fn argent_dawn_commission(&mut self, _who: Subject) -> Option<bool> {
        None
    }
    fn item_count(&mut self, _who: Subject, _item: u32, _with_bank: bool) -> Option<u32> {
        None
    }
    fn item_equipped(&mut self, _who: Subject, _item: u32) -> Option<bool> {
        None
    }
    /// 0 Hated to 7 Exalted.
    fn reputation_rank(&mut self, _who: Subject, _faction: u32) -> Option<u8> {
        None
    }
    /// The base value, without bonuses; `Some(None)` when the Character does not know the skill.
    fn skill(&mut self, _who: Subject, _skill: u32) -> Option<Option<u16>> {
        None
    }
    fn knows_spell(&mut self, _who: Subject, _spell: u32) -> Option<bool> {
        None
    }
    fn has_pet(&mut self, _who: Subject) -> Option<bool> {
        None
    }
    fn in_group(&mut self, _who: Subject) -> Option<bool> {
        None
    }
    /// The rank number the client shows, 0 for none to 14.
    fn honor_rank(&mut self, _who: Subject) -> Option<u8> {
        None
    }
    fn area_explored(&mut self, _who: Subject, _area: u32) -> Option<bool> {
        None
    }
    /// The Realm Clock's hour and minute.
    fn clock(&mut self) -> Option<(u32, u32)> {
        None
    }
}

/// An unknown result cannot become eligible through NOT, reverse-result flags, or OR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    Missing(u32),
    MissingQuest(u32),
    Cycle(u32),
    QuestCycle(u32),
    Unsupported(i32),
    Operands(i32),
    Flags(u8),
    Limit,
    /// The check cannot read a fact this kind needs.
    Fact(i32),
}

/// Only `Ok(true)` permits; every caller treats an unavailable condition as not met.
pub fn evaluate(
    id: u32,
    facts: &mut impl ConditionFacts,
    condition: impl Fn(u32) -> Option<Condition>,
) -> Result<bool, Unavailable> {
    Evaluation::new(Some(facts), &condition).reference(id)
}

/// A gossip option's stored `(cond_type, value1, value2)`; only `Ok(true)` shows or runs it.
pub fn evaluate_option(
    kind: u32,
    value1: u32,
    value2: u32,
    facts: &mut impl ConditionFacts,
    condition: impl Fn(u32) -> Option<Condition>,
) -> Result<bool, Unavailable> {
    let condition_kind = match kind {
        encoded::NONE => return Ok(true),
        encoded::QUEST_TAKEN => ConditionKind::QuestTaken,
        encoded::QUEST_REWARDED => ConditionKind::QuestRewarded,
        encoded::NEVER => return Ok(false),
        encoded::LEVEL => ConditionKind::Level,
        encoded::TEAM => ConditionKind::Team,
        encoded::RACE_CLASS => ConditionKind::RaceClass,
        encoded::QUEST_NONE => ConditionKind::QuestAbsent,
        encoded::GAMEOBJECT => {
            if !facts
                .subject(Subject::Source)
                .is_some_and(|s| s.kind == ObjectKind::GameObject)
            {
                return Ok(false);
            }
            return if value1 == 0 {
                Ok(true)
            } else {
                evaluate(value1, facts, condition)
            };
        }
        encoded::REFERENCE => return evaluate(value1, facts, condition),
        _ => return Err(Unavailable::Unsupported(kind as i32)),
    };
    Evaluation::new(Some(facts), &condition).row(Condition {
        kind: condition_kind,
        values: [value1, value2, 0, 0],
        flags: 0,
    })
}

/// Whether the graph under `id` can ever be answered: every kind translated, every operand and
/// flag valid, every reference present and the graph acyclic and bounded.
pub fn validate(id: u32, condition: impl Fn(u32) -> Option<Condition>) -> Result<(), Unavailable> {
    Evaluation::<NoFacts, _>::new(None, &condition)
        .reference(id)
        .map(drop)
}

/// vmangos `ConditionEntry::CanBeUsedWithoutPlayer`: NOT follows value1, AND and OR value1 and
/// value2 only, and any other kind holds unless it reads a Character target.
pub fn usable_without_character(id: u32, condition: impl Fn(u32) -> Option<Condition>) -> bool {
    fn walk(id: u32, condition: &dyn Fn(u32) -> Option<Condition>, depth: usize) -> bool {
        let Some(row) = condition(id).filter(|_| depth < 32) else {
            return false;
        };
        let [a, b, ..] = row.values;
        match row.kind {
            ConditionKind::Not => walk(a, condition, depth + 1),
            ConditionKind::Any | ConditionKind::All => {
                walk(a, condition, depth + 1) && walk(b, condition, depth + 1)
            }
            kind => kind.needs() != Needs::Target(ObjectClass::Character),
        }
    }
    walk(id, &condition, 0)
}

/// vmangos `ConditionEntry::GetTeam`: the team a root team condition names. A reversed or swapped
/// root names none here, where vmangos reads its team as if it were plain.
pub fn team(id: u32, condition: impl Fn(u32) -> Option<Condition>) -> Option<u32> {
    condition(id)
        .filter(|row| row.kind == ConditionKind::Team && row.flags == 0)
        .map(|row| row.values[0])
}

struct NoFacts;

impl ConditionFacts for NoFacts {
    fn subject(&mut self, _who: Subject) -> Option<SubjectFacts> {
        None
    }

    fn map_id(&mut self) -> Option<u32> {
        None
    }
}

struct Evaluation<'a, F: ?Sized, C> {
    // `None` validates: every operand is checked and every reference followed, nothing is read.
    facts: Option<&'a mut F>,
    condition: &'a C,
    swapped: bool,
    path: Vec<u32>,
    remaining: usize,
}

fn compare(value: i64, operand: i64, operator: u32) -> bool {
    match operator {
        0 => value == operand,
        1 => value >= operand,
        _ => value <= operand,
    }
}

impl<'a, F, C> Evaluation<'a, F, C>
where
    F: ConditionFacts,
    C: Fn(u32) -> Option<Condition>,
{
    fn new(facts: Option<&'a mut F>, condition: &'a C) -> Self {
        Self {
            facts,
            condition,
            swapped: false,
            path: Vec::new(),
            remaining: 256,
        }
    }

    fn reference(&mut self, id: u32) -> Result<bool, Unavailable> {
        if self.path.contains(&id) {
            return Err(Unavailable::Cycle(id));
        }
        if self.path.len() >= 32 || self.remaining == 0 {
            return Err(Unavailable::Limit);
        }
        self.remaining -= 1;
        let row = (self.condition)(id).ok_or(Unavailable::Missing(id))?;
        self.path.push(id);
        let result = self.row(row);
        self.path.pop();
        result
    }

    /// vmangos `ConditionEntry::Meets`: a missing subject fails the row before its reverse flag.
    fn row(&mut self, row: Condition) -> Result<bool, Unavailable> {
        if row.flags & !(flag::REVERSE_RESULT | flag::SWAP_TARGETS) != 0 {
            return Err(Unavailable::Flags(row.flags));
        }
        operands(row)?;
        let swap = row.flags & flag::SWAP_TARGETS != 0;
        self.swapped ^= swap;
        let result = self.swapped_row(row);
        self.swapped ^= swap;
        let result = result?;
        Ok(result.is_some_and(|met| met ^ (row.flags & flag::REVERSE_RESULT != 0)))
    }

    // Preserve the reference stack and visit budget. The new facts already apply the parent's swap.
    fn nested(&mut self, id: u32, mut nested: Box<F>) -> Result<bool, Unavailable> {
        std::mem::swap(self.facts.as_deref_mut().unwrap(), nested.as_mut());
        let swapped = std::mem::take(&mut self.swapped);
        let result = self.reference(id);
        self.swapped = swapped;
        std::mem::swap(self.facts.as_deref_mut().unwrap(), nested.as_mut());
        result
    }

    /// `Ok(None)` when the check lacks a subject the kind needs.
    fn swapped_row(&mut self, row: Condition) -> Result<Option<bool>, Unavailable> {
        let [a, b, c, d] = row.values;
        match row.kind {
            ConditionKind::Not => return Ok(Some(!self.reference(a)?)),
            ConditionKind::Any | ConditionKind::All => {
                let mut result = row.kind == ConditionKind::All;
                for id in [a, b]
                    .into_iter()
                    .chain([c, d].into_iter().filter(|id| *id != 0))
                {
                    // Evaluate every operand: a true branch cannot conceal an unsupported sibling.
                    let child = self.reference(id)?;
                    result = if row.kind == ConditionKind::All {
                        result && child
                    } else {
                        result || child
                    };
                }
                return Ok(Some(result));
            }
            ConditionKind::ObjectFits | ConditionKind::MapEventTargets => {
                let Some(facts) = self.facts.as_deref_mut() else {
                    return self.reference(b).map(Some);
                };
                let source = if self.swapped {
                    Subject::Target
                } else {
                    Subject::Source
                };
                if facts.map_id().is_none() {
                    return Ok(None);
                }
                if row.kind == ConditionKind::ObjectFits {
                    let Some(nested) = facts.with_object(source, a)? else {
                        return Ok(Some(false));
                    };
                    return self.nested(b, nested).map(Some);
                }
                // vmangos skips despawned objects. With no live extra targets the check passes.
                let targets = fact(row.kind, facts.map_event_targets(source, a))?;
                for guid in targets {
                    if let Some(nested) = self
                        .facts
                        .as_deref_mut()
                        .unwrap()
                        .with_event_target(source, guid)
                    {
                        if !self.nested(b, nested)? {
                            return Ok(Some(false));
                        }
                    }
                }
                return Ok(Some(true));
            }
            ConditionKind::Unsupported(kind) => return Err(Unavailable::Unsupported(kind)),
            _ => {}
        }
        let swapped = self.swapped;
        let Some(facts) = self.facts.as_deref_mut() else {
            return Ok(Some(false));
        };
        let mut facts = Swapped { facts, swapped };
        if !facts.supplies(row.kind.needs()) {
            return Ok(None);
        }
        leaf(&mut facts, row).map(Some)
    }
}

struct Swapped<'f, F: ?Sized> {
    facts: &'f mut F,
    swapped: bool,
}

impl<F: ConditionFacts + ?Sized> Swapped<'_, F> {
    fn who(&self, who: Subject) -> Subject {
        if self.swapped {
            who.other()
        } else {
            who
        }
    }

    fn subject(&mut self, who: Subject) -> Option<SubjectFacts> {
        let who = self.who(who);
        self.facts.subject(who)
    }

    fn supplies(&mut self, needs: Needs) -> bool {
        match needs {
            Needs::Nothing => true,
            Needs::Target(class) => self
                .subject(Subject::Target)
                .is_some_and(|facts| class.admits(facts.kind)),
            Needs::Source(class) => self
                .subject(Subject::Source)
                .is_some_and(|facts| class.admits(facts.kind)),
            Needs::Both => {
                self.subject(Subject::Source).is_some() && self.subject(Subject::Target).is_some()
            }
            Needs::Either => {
                self.subject(Subject::Source).is_some() || self.subject(Subject::Target).is_some()
            }
            Needs::Map => self.facts.map_id().is_some(),
        }
    }
}

fn fact<T>(kind: ConditionKind, value: Option<T>) -> Result<T, Unavailable> {
    value.ok_or(Unavailable::Fact(kind.code()))
}

// Missing participants count only for requested checks.
fn escort_failed<F: ConditionFacts + ?Sized>(
    facts: &mut Swapped<'_, F>,
    checks: u32,
    distance: i64,
) -> Result<bool, Unavailable> {
    let kind = ConditionKind::Escort;
    let creature = facts
        .subject(Subject::Source)
        .filter(|u| u.kind == ObjectKind::Creature);
    let player = facts
        .subject(Subject::Target)
        .filter(|u| u.kind == ObjectKind::Character);
    if (checks & 1 != 0 && creature.is_none_or(|u| !u.alive))
        || (checks & 2 != 0 && player.is_none_or(|u| !u.alive))
    {
        return Ok(true);
    }
    if distance == 0 {
        return Ok(false);
    }
    if creature.is_none() || player.is_none() || !fact(kind, facts.facts.same_map_instance())? {
        return Ok(true);
    }
    let target = facts.who(Subject::Target);
    let source = facts.who(Subject::Source);
    let [x, y, z] = fact(kind, facts.facts.position(target))?;
    let [sx, sy, sz] = fact(kind, facts.facts.position(source))?;
    let radii = fact(kind, facts.facts.bounding_radius(source))?
        + fact(kind, facts.facts.bounding_radius(target))?;
    let limit = distance as f32 + radii;
    let (dx, dy, dz) = (x - sx, y - sy, z - sz);
    Ok(dx * dx + dy * dy + dz * dz >= limit * limit)
}

/// vmangos `ConditionEntry::Evaluate` for one translated leaf whose subjects are present.
fn leaf<F: ConditionFacts + ?Sized>(
    facts: &mut Swapped<'_, F>,
    row: Condition,
) -> Result<bool, Unavailable> {
    use ConditionKind as K;
    let [a, b, c, d] = row.values;
    let (signed_a, signed_b) = (i64::from(a as i32), i64::from(b as i32));
    let kind = row.kind;
    let target = facts.who(Subject::Target);
    let source = facts.who(Subject::Source);
    let target_facts = |facts: &mut Swapped<'_, F>| fact(kind, facts.subject(Subject::Target));
    Ok(match kind {
        K::Always => true,
        K::Aura => {
            let effect = u8::try_from(signed_b).ok();
            fact(kind, facts.facts.has_aura(target, a, effect))?
        }
        K::Item | K::ItemWithBank => {
            fact(
                kind,
                facts.facts.item_count(target, a, kind == K::ItemWithBank),
            )? >= b
        }
        K::ItemEquipped => fact(kind, facts.facts.item_equipped(target, a))?,
        K::AreaId => {
            let searcher = if facts.subject(Subject::Source).is_some() {
                source
            } else {
                target
            };
            let (zone, area) = fact(kind, facts.facts.zone_and_area(searcher))?;
            zone == a || area == a
        }
        K::ReputationRankMin => fact(kind, facts.facts.reputation_rank(target, a))? >= b as u8,
        K::ReputationRankMax => fact(kind, facts.facts.reputation_rank(target, a))? <= b as u8,
        K::Team => crate::faction::team_for_race(target_facts(facts)?.race) == a,
        K::Skill => {
            fact(kind, facts.facts.skill(target, a))?.is_some_and(|base| u32::from(base) >= b)
        }
        K::SkillBelow => {
            let known = fact(kind, facts.facts.skill(target, a))?;
            if b == 1 {
                known.is_none()
            } else {
                known.is_some_and(|base| u32::from(base) < b)
            }
        }
        K::QuestAvailable => facts.facts.quest_available(target, a)?,
        K::QuestRewarded | K::QuestTaken | K::QuestAbsent => {
            let state = match fact(kind, facts.facts.quest(target, a))? {
                QuestState::Missing => return Err(Unavailable::MissingQuest(a)),
                state => state,
            };
            match kind {
                K::QuestRewarded => state == QuestState::Rewarded,
                K::QuestTaken => matches!(
                    (state, b),
                    (QuestState::Incomplete, 0 | 1)
                        | (QuestState::Complete, 0 | 2)
                        | (QuestState::Incomplete | QuestState::Complete, 3..)
                ),
                _ => matches!(state, QuestState::Absent | QuestState::Failed),
            }
        }
        K::ArgentDawnCommission => fact(kind, facts.facts.argent_dawn_commission(target))?,
        K::SavedVariable => compare(
            i64::from(fact(kind, facts.facts.saved_variable(a))?),
            signed_b,
            c,
        ),
        K::CantPathToVictim => fact(kind, facts.facts.cant_path_to_victim(source))?,
        // Unlike the rank and level predicates, the authored value is the left operand.
        K::LastWaypoint => compare(
            i64::from(a),
            i64::from(fact(kind, facts.facts.last_waypoint(source))?),
            b,
        ),
        K::HasFlag => {
            let end = match fact(kind, facts.subject(Subject::Source))?.kind {
                ObjectKind::GameObject => 0x1a,
                ObjectKind::Creature => 0xbc,
                ObjectKind::Character => 0x502,
            };
            a < end && fact(kind, facts.facts.flag_field(source, a))? & b != 0
        }
        K::Reaction => compare(
            i64::from(fact(kind, facts.facts.reaction_to(target, source))?),
            i64::from(a),
            b,
        ),
        K::ActiveHoliday => fact(kind, facts.facts.holiday_running(a))?,
        K::Escort => escort_failed(facts, a, signed_b)?,
        K::ActiveGameEvent => fact(kind, facts.facts.game_event_running(a))?,
        K::RaceClass => {
            let character = target_facts(facts)?;
            let bit = |id: u8| id.checked_sub(1).and_then(|v| 1u32.checked_shl(v.into()));
            let (Some(race), Some(class)) = (bit(character.race), bit(character.class)) else {
                return Err(Unavailable::Operands(kind.code()));
            };
            (a == 0 || race & a != 0) && (b == 0 || class & b != 0)
        }
        K::Level => compare(i64::from(target_facts(facts)?.level), signed_a, b),
        K::SourceEntry => {
            let entry = fact(kind, facts.subject(Subject::Source))?.entry;
            entry == a || [b, c, d].into_iter().any(|id| id != 0 && id == entry)
        }
        K::SpawnGuid => {
            let guid = fact(kind, facts.subject(Subject::Source))?.spawn_guid;
            guid != 0 && [a, b, c, d].contains(&guid)
        }
        K::Spell => fact(kind, facts.facts.knows_spell(target, a))? == (b == 0),
        K::Gender => target_facts(facts)?.gender == a as u8,
        K::IsPlayer => {
            let subject = target_facts(facts)?;
            if a == 0 {
                subject.kind == ObjectKind::Character
            } else {
                subject.kind != ObjectKind::GameObject && subject.player_owned
            }
        }
        K::InstanceScript => fact(kind, facts.facts.instance_criteria(target, a, b))?,
        K::InstanceData => compare(
            i64::from(fact(kind, facts.facts.instance_data(source, a))?),
            signed_b,
            c,
        ),
        K::MapEventActive => fact(kind, facts.facts.map_event_active(source, a))?,
        K::MapEventData => {
            fact(kind, facts.facts.map_event_active(source, a))?
                && compare(
                    i64::from(fact(kind, facts.facts.map_event_data(source, a, b))?),
                    i64::from(c as i32),
                    d,
                )
        }
        K::MapId => fact(kind, facts.facts.map_id())? == a,
        K::HasPet => fact(kind, facts.facts.has_pet(target))?,
        K::HealthPercent => compare(target_facts(facts)?.health_percent as i64, signed_a, b),
        K::ManaPercent => compare(target_facts(facts)?.mana_percent as i64, signed_a, b),
        K::InCombat => target_facts(facts)?.in_combat,
        K::NearbyCreature => {
            let candidate = Nearby::Creature {
                entry: a,
                corpse: c != 0,
                exclude_self: d != 0,
            };
            fact(kind, facts.facts.nearby(target, candidate, b))?
        }
        K::NearbyGameObject => fact(kind, facts.facts.nearby(target, Nearby::GameObject(a), b))?,
        K::CreatureGroupMember => {
            let leader = fact(kind, facts.facts.creature_group_leader(source))?;
            leader != 0 && (a == 0 || a == leader)
        }
        K::CreatureGroupDead => fact(kind, facts.facts.creature_group_dead(source))?,
        K::NearbyPlayer => {
            let candidate = match a {
                0 => Nearby::AlivePlayer,
                1 => Nearby::HostilePlayer,
                2 => Nearby::FriendlyPlayer,
                _ => return Err(Unavailable::Operands(kind.code())),
            };
            fact(kind, facts.facts.nearby(target, candidate, b))?
        }
        K::Alive => target_facts(facts)?.alive,
        K::InGroup => fact(kind, facts.facts.in_group(target))?,
        K::PvpRank => compare(
            i64::from(fact(kind, facts.facts.honor_rank(target))?),
            signed_a,
            b,
        ),
        K::LocalTime => {
            let (hour, minute) = fact(kind, facts.facts.clock())?;
            hour >= a && (hour > a || minute >= b) && hour <= c && (hour < c || minute <= d)
        }
        K::ObjectSpawned => fact(kind, facts.facts.object_spawned(target))?,
        K::ObjectState => u32::from(fact(kind, facts.facts.object_state(target))?) == a,
        K::ObjectLootState => u32::from(fact(kind, facts.facts.object_loot_state(target))?) == a,
        K::LineOfSight => fact(kind, facts.facts.line_of_sight(source, target))?,
        K::IsMoving => fact(kind, facts.facts.moving(target))?,
        K::DistanceToTarget => {
            let [x, y, z] = fact(kind, facts.facts.position(target))?;
            let [sx, sy, sz] = fact(kind, facts.facts.position(source))?;
            let radii = fact(kind, facts.facts.bounding_radius(source))?
                + fact(kind, facts.facts.bounding_radius(target))?;
            // Conditions.cpp truncates WorldObject::GetDistance only after subtracting both radii.
            let (dx, dy, dz) = (x - sx, y - sy, z - sz);
            let yards = ((dx * dx + dy * dy + dz * dz).sqrt() - radii).max(0.0);
            compare(yards as i64, signed_a, b)
        }
        K::DistanceToPosition => {
            let [x, y, z] = fact(kind, facts.facts.position(target))?;
            let at = [a, b, c].map(|value| value as i32 as f32);
            let (dx, dy, dz) = (x - at[0], y - at[1], z - at[2]);
            (dx * dx + dy * dy + dz * dz).sqrt() <= d as i32 as f32
        }
        K::AreaExplored => fact(kind, facts.facts.area_explored(target, a))?,
        K::Not | K::Any | K::All | K::ObjectFits | K::MapEventTargets | K::Unsupported(_) => {
            return Err(Unavailable::Operands(kind.code()))
        }
    })
}

/// vmangos `ConditionEntry::IsValid`, for the operands a translated kind reads.
fn operands(row: Condition) -> Result<(), Unavailable> {
    use ConditionKind as K;
    let [a, b, c, d] = row.values;
    let signed_b = b as i32;
    let valid = match row.kind {
        K::Not => a != 0,
        K::Any | K::All | K::ObjectFits | K::MapEventTargets => a != 0 && b != 0,
        // VAR_WE_STAGE is bounded by WAR_EFFORT_STAGE_COMPLETE.
        K::SavedVariable => c <= 2 && (a != 30050 || b <= 12),
        K::InstanceScript => true,
        K::InstanceData => c <= 2,
        K::MapEventActive => a != 0,
        K::MapEventData => a != 0 && d <= 2,
        K::ObjectLootState => a <= 3,
        K::ObjectState => a <= 2,
        K::Always
        | K::ObjectSpawned
        | K::ArgentDawnCommission
        | K::IsPlayer
        | K::MapId
        | K::IsMoving
        | K::LineOfSight
        | K::HasPet
        | K::InCombat
        | K::InGroup
        | K::CantPathToVictim
        | K::CreatureGroupMember
        | K::CreatureGroupDead
        | K::Alive
        | K::Escort
        | K::ActiveHoliday
        | K::Unsupported(_) => true,
        K::Aura => a != 0 && signed_b <= 2,
        K::Item | K::ItemWithBank => a != 0 && signed_b >= 1,
        K::ItemEquipped
        | K::AreaId
        | K::QuestRewarded
        | K::QuestAvailable
        | K::QuestAbsent
        | K::ActiveGameEvent
        | K::SourceEntry
        | K::SpawnGuid
        | K::AreaExplored => a != 0,
        K::ReputationRankMin | K::ReputationRankMax => a != 0 && b <= 7,
        K::Team => matches!(
            a,
            crate::faction::TEAM_ALLIANCE | crate::faction::TEAM_HORDE
        ),
        K::Skill | K::SkillBelow => a != 0 && signed_b >= 1,
        K::QuestTaken => a != 0,
        // Each nonzero mask must contain a playable race or class.
        K::RaceClass => {
            (a != 0 || b != 0) && (a == 0 || a & 0xff != 0) && (b == 0 || b & 0x5df != 0)
        }
        K::Level => (1..=255).contains(&a) && b <= 2,
        K::Spell => a != 0 && b <= 1,
        // A zero creature or GameObject radius still tests for overlapping bounds.
        K::NearbyCreature | K::NearbyGameObject => (a as i32) > 0 && signed_b >= 0,
        K::NearbyPlayer => a <= 2 && signed_b > 0,
        K::Gender => a <= 1,
        K::HealthPercent | K::ManaPercent => (1..=100).contains(&a) && b <= 2,
        // Conditions.cpp excludes OBJECT_FIELD_ENTRY and earlier fields.
        // PLAYER_END is the largest source descriptor in build 5875.
        K::HasFlag => (4..0x502).contains(&a),
        K::Reaction => a <= 7 && b <= 2,
        K::PvpRank => a <= 14 && b <= 2,
        K::LocalTime => a <= 23 && b <= 59 && c <= 23 && d <= 59,
        K::DistanceToTarget | K::LastWaypoint => b <= 2,
        K::DistanceToPosition => (d as i32) > 0,
    };
    if valid {
        Ok(())
    } else {
        Err(Unavailable::Operands(row.kind.code()))
    }
}

#[cfg(test)]
mod tests;
