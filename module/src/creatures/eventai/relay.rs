mod point;
mod start_for_all;
pub use point::MoveCoordinates;
pub use start_for_all::StartForAll;

use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, Timestamp};

use super::loader::{nonzero_u32, parse_i32, parse_u32, parse_u64, parse_u8};
use crate::creatures::tick::game_creature_spline;
use crate::encounter::dungeons::uldaman::UldamanAltar;

use crate::{
    game_creature_ai_broadcast_text, game_creature_ai_definition, game_creature_template,
    game_faction_template, game_gameobject, game_gameobject_template, game_gameobject_trap,
    game_gossip_menu_profile, game_item_template, game_melee_attack, game_spell, game_world_entity,
    game_world_state_name,
};

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum RelayConcurrency {
    Parallel,
    IgnoreIfRunning,
    Replace,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum RelayLifetime {
    MapOrInstance,
    SourceCreature,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum RelaySubject {
    Source,
    Selected,
    CreatureGuid(u64),
    GameObjectGuid(u64),
    NearbyCreature(RelayNearby),
    NearbyGameObject(RelayNearby),
    AllNearbyCreatures(RelayNearby),
    OptionalSelected,
    NearestPlayer(u32),
    SourceOwner,
    MapEventTarget(u32),
    MapEventSource(u32),
    MapEventExtraCreature(MapEventExtraCreature),
    CreatureSearch(RelayEntrySearch),
    ObjectSearch(RelayEntrySearch),
    Victim(bool),
    OwnerOrSelf(bool),
    SelectedOwner,
    PlayerSearch(RelayPlayerSearch),
    InstanceCreature(u32),
    InstanceGameObject(u32),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RelayEntrySearch {
    nearby: RelayNearby,
    from_selected: bool,
    pub(super) random: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RelayPlayerSearch {
    radius: u32,
    from_selected: bool,
    filter: RelayPlayerFilter,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum RelayPlayerFilter {
    Alive,
    Hostile,
    Friendly,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct MapEventExtraCreature {
    pub(in crate::creatures) event: u32,
    pub(in crate::creatures) entry: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RelayParticipants {
    pub source: RelaySubject,
    pub target: RelaySubject,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RelayNearby {
    pub entry: u32,
    pub radius_yd: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq)]
pub struct RelayTalk {
    pub broadcast_ids: Vec<u32>,
}
impl RelayTalk {
    fn parse(ids: &str) -> Result<Self, String> {
        Ok(Self {
            broadcast_ids: ids.split('.').map(parse_u32).collect::<Result<_, _>>()?,
        })
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq)]
pub struct RelayTalkOverride {
    pub talk: RelayTalk,
    pub chat_type: u8,
}
impl RelayTalkOverride {
    fn parse(chat_type: &str, ids: &str) -> Result<Self, String> {
        let chat_type = parse_u8(chat_type)?;
        if !crate::chat::is_supported_chat_type(chat_type) {
            return Err("unsupported script chat type".into());
        }
        Ok(Self {
            talk: RelayTalk::parse(ids)?,
            chat_type,
        })
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq)]
pub struct RelayEmote {
    pub emote_ids: Vec<u32>,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayMovePoint {
    pub movement: RelayForcedMovement,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayFaceOrientation {
    pub orientation: f32,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub enum RelayMoveTo {
    Point(RelayMovePoint),
    FaceOrientation(RelayFaceOrientation),
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelaySpawnCreature {
    pub entry: u32,
    pub despawn_ms: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    pub active: bool,
    pub run_by_default: bool,
}
impl RelaySpawnCreature {
    fn parse(fields: &[&str]) -> Result<Self, String> {
        let [entry, ms, active, run, x, y, z, o] = fields else {
            return Err(format!(
                "relay summon needs an entry, a lifetime, two switches and a position: {}",
                fields.join(":")
            ));
        };
        Ok(Self {
            entry: parse_u32(entry)?,
            despawn_ms: parse_u32(ms)?,
            active: parse_bool(active)?,
            run_by_default: parse_bool(run)?,
            x: parse_f32(x)?,
            y: parse_f32(y)?,
            z: parse_f32(z)?,
            orientation: parse_f32(o)?,
        })
    }
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayActivateObject;
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum RelayForcedMovement {
    Inherit,
    Walk,
    Run,
}
#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq)]
pub struct RelayCastSpell {
    pub spell_ids: Vec<u32>,
    pub triggered: bool,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayDelay {
    pub delay_ms: u32,
}
/// A world spawn and duration. Door commands use zero for a participant door.
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RelayObjectTimer {
    pub gameobject_guid: u64,
    pub secs: u32,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayCondition {
    pub condition_id: u32,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayRandomMovement {
    pub radius_yd: u32,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayPatrolMovement {
    pub path_id: u32,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub enum RelayMovement {
    Stationary,
    RandomAroundHome(RelayRandomMovement),
    RandomAroundCurrent(RelayRandomMovement),
    Patrol(RelayPatrolMovement),
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelaySetMovement {
    pub idle: RelayMovement,
    pub forced: RelayForcedMovement,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayEnabled {
    pub enabled: bool,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayFaction {
    pub faction_template: u32,
    pub restoration: RelayFactionRestoration,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum RelayFactionRestoration {
    Permanent,
    OnCombatStopOrRespawn,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayStandState {
    pub stand_state: u8,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RelayFlagChange {
    pub flags: u32,
    pub operation: RelayFlagOperation,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum RelayFlagOperation {
    Add,
    Remove,
    Toggle,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayAiEvent {
    pub kind: super::AiEventKind,
    pub radius_yd: u32,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub enum RelayFacing {
    Target,
    Reset,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayDynamicMove {
    pub minimum_distance_yd: u32,
    pub maximum_distance_yd: u32,
    pub fixed_distance_yd: u32,
    pub movement: RelayForcedMovement,
    pub arrival_relay_id: u32,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RelayEquipment {
    pub reset_default: bool,
    pub main_hand: i32,
    pub off_hand: i32,
    pub ranged: i32,
}

impl RelayEquipment {
    pub(super) fn parse(reset: &str, main: &str, off: &str, ranged: &str) -> Result<Self, String> {
        Ok(Self {
            reset_default: parse_bool(reset)?,
            main_hand: parse_i32(main)?,
            off_hand: parse_i32(off)?,
            ranged: parse_i32(ranged)?,
        })
    }

    pub(super) fn missing_item(self, ctx: &ReducerContext) -> Option<u32> {
        [self.main_hand, self.off_hand, self.ranged]
            .into_iter()
            .filter_map(|slot| u32::try_from(slot).ok())
            .find(|&entry| entry != 0 && ctx.db.game_item_template().entry().find(entry).is_none())
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayTemplateUpdate {
    pub entry: u32,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayGossipMenu {
    pub menu_id: u32,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayWorldState {
    pub world_state_id: i32,
    pub value: i32,
}
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayStart {
    pub relay_id: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum RelayTerminateWhen {
    Present,
    Missing,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RelayTerminate {
    pub subject: RelaySubject,
    pub when: RelayTerminateWhen,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum RelayFailurePolicy {
    Continue,
    Abort,
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq)]
pub struct RelayChoices {
    pub relay_ids: Vec<u32>,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayMove {
    pub coordinates: MoveCoordinates,
    pub forced: bool,
    pub movement: RelayForcedMovement,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub facing: Option<f32>,
    // 0 moves at the mover's own speed.
    pub travel_ms: u32,
    pub pathfinding: bool,
    pub route_options: u32,
}

/// vmangos SF_SUMMONCREATURE_UNIQUE and UNIQUE_TEMP: the summon is refused at `count` creatures.
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RelaySummonLimit {
    pub count: u32,
    // 0 searches twice the summoner's distance to the summon point plus 50 yd.
    pub distance_yd: u32,
    pub temporary_only: bool,
    pub count_dead: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelaySummon {
    pub spawn: RelaySpawnCreature,
    pub despawn: super::mobility::SummonDespawn,
    pub limit: Option<RelaySummonLimit>,
    // The Relay Definition started with the summon as its source; 0 starts none.
    pub relay_id: u32,
    pub null_ai: bool,
    pub attack_target: SummonAttack,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub enum SummonAttack {
    None,
    Provided,
    OwnerOrSelf,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RelayMoveInform {
    pub point: u32,
    pub movement: RelayMove,
}

impl RelaySummon {
    fn parse(fields: &[&str]) -> Result<Self, String> {
        let (fields, null_ai) = match fields {
            [values @ .., "null-ai"] => (values, true),
            _ => (fields, false),
        };
        let Some((spawn, [despawn, count, distance, temporary, dead, relay, attack])) =
            fields.split_first_chunk::<8>()
        else {
            return Err(format!(
                "relay summon needs a spawn, a despawn rule, a limit, a relay and an attack \
                 switch: {}",
                fields.join(":")
            ));
        };
        let count = parse_u32(count)?;
        Ok(Self {
            spawn: RelaySpawnCreature::parse(spawn)?,
            despawn: super::mobility::SummonDespawn::from_name(despawn)?,
            limit: if count == 0 {
                None
            } else {
                Some(RelaySummonLimit {
                    count,
                    distance_yd: parse_u32(distance)?,
                    temporary_only: parse_bool(temporary)?,
                    count_dead: parse_bool(dead)?,
                })
            },
            relay_id: parse_u32(relay)?,
            attack_target: match *attack {
                "0" => SummonAttack::None,
                "1" => SummonAttack::Provided,
                "8" => SummonAttack::OwnerOrSelf,
                _ => return Err("invalid summon attack selector".into()),
            },
            null_ai,
        })
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq)]
pub enum RelayInstruction {
    Talk(RelayTalk),
    Emote(RelayEmote),
    MoveTo(RelayMoveTo),
    SpawnCreature(RelaySpawnCreature),
    ActivateObject(RelayActivateObject),
    CastSpell(RelayCastSpell),
    DespawnSource(RelayDelay),
    SetMovement(RelaySetMovement),
    SetActive(RelayEnabled),
    SetFaction(RelayFaction),
    SetRun(RelayEnabled),
    AttackStart,
    SetStandState(RelayStandState),
    ModifyNpcFlags(RelayFlagChange),
    TerminateInvocation(RelayTerminate),
    PauseWaypoints(RelayEnabled),
    SendAiEvent(RelayAiEvent),
    SetFacing(RelayFacing),
    MoveDynamic(RelayDynamicMove),
    DespawnGameObject(RelayDelay),
    SetEquipment(RelayEquipment),
    UpdateCreatureTemplate(RelayTemplateUpdate),
    ModifyUnitFlags(RelayFlagChange),
    SetGossipMenu(RelayGossipMenu),
    SetWorldState(RelayWorldState),
    StartRelay(RelayStart),
    SetFailurePolicy(RelayFailurePolicy),
    StartChoices(RelayChoices),
    CastWithOptions(super::CastInstruction),
    CreatureControl(super::relay_control::RelayCreatureControl),
    TalkAs(RelayTalkOverride),
    Move(RelayMove),
    Summon(RelaySummon),
    /// vmangos `Unit::SetFacingToObject`: one turn toward the target, which is not followed.
    TurnToTarget,
    /// vmangos `Map::ScriptCommand_RespawnGameObject`: shows a summoned spawn for its seconds.
    RespawnGameObject(RelayObjectTimer),
    /// vmangos `Map::ScriptCommand_OpenDoor`: opens a closed door for its seconds.
    OpenDoor(RelayObjectTimer),
    /// Skips the next step unless the condition holds for the run's source and target.
    SkipUnless(RelayCondition),
    RequireInitial(RelayCondition),
    /// A cast that skips the checks vmangos `Creature::TryToCast` makes without `CF_FORCE_CAST`.
    ForcedCastWithOptions(super::CastInstruction),
    SetSpellList(Vec<u32>),
    TargetedEmote(u32),
    InterruptCasts(u32),
    PlaySound(super::ScriptSound),
    ScriptDisplay(super::ScriptDisplay),
    BeginTombOfSeven,
    MapEvent(super::MapEventCommand),
    MoveInform(RelayMoveInform),
    CombatStop,
    StartWaypoints(super::model::StartWaypoints),
    RespawnCreature(bool),
    SetVariable(crate::saved_variable::SavedVariable),
    AssistUnit,
    AddThreat,
    SummonObject(crate::gameobject::script::ObjectSummon),
    CustomAnimation(u32),
    CloseDoor(RelayObjectTimer),
    ResetDoorOrButton,
    GameObject(GameObjectCommand),
    ScriptMovement(super::MovementOperation),
    AddAura(super::ScriptAura),
    TerminateCondition(super::model::TerminateCondition),
    CreateItem(ScriptItem),
    SendScriptEvent(super::model::ScriptEventCondition),
    RemoveObject,
    MeetingStone(u32),
    ChoosePhase(Vec<u8>),
    StartForAll(StartForAll),
    CompleteGordokTribute,
    MograineRevived,
    ShadowfangCourtyard,
    ShadowfangIntro,
    Evade,
    MoveHome,
    InterruptDelayedCasts(u32),
    Follow(super::FollowInstruction),
    JoinPatrol(super::FollowInstruction),
    LeavePatrol,
    Teleport(ScriptTeleport),
    SetPvp(bool),
    FollowEscort(bool),
    RestoreFaction,
    FactionUntilHome(u32),
    SetNpcFlags(crate::creatures::presentation::NpcFlagsProjection),
    DespawnAndReturn(super::model::ScriptDespawn),
    SetFly(bool),
    TaxiPath(u32),
    Chase(super::model::ChaseInstruction),
    DistanceFromTarget(super::DistancingInstruction),
    Change(ScriptChange),
    InstanceWrite(crate::encounter::script::InstanceWrite),
    CreatureGroup(GroupCommand),
    HealthFloorPercent(u32),
    UldamanAltar(UldamanAltar),
    RecordThekalDeathTime,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum GroupCommand {
    Join(GroupJoin),
    Leave,
    Load(GroupLoad),
    FailQuest(u32),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct GroupJoin {
    pub options: u32,
    pub offset: super::FollowInstruction,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct GroupLoad {
    pub guid: u64,
    pub with_group: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct DirectGroup {
    pub participants: RelayParticipants,
    pub command: GroupCommand,
}

fn direct_run(
    ctx: &ReducerContext,
    source_guid: u64,
    selected_guid: u64,
) -> Result<RelayRun, String> {
    let actor = ctx
        .db
        .game_world_entity()
        .guid()
        .find(source_guid)
        .ok_or("missing script actor")?;
    // Resolve the same final pair and guard as a scheduled step, without opening a run.
    let now = crate::time::now(ctx);
    Ok(RelayRun {
        id: 0,
        relay_id: 0,
        definition_id: 0,
        definition_version: 0,
        catalogue_version: 0,
        next_step: 0,
        started_at: now,
        due_at: now,
        map_id: actor.map_id,
        instance_id: actor.instance_id,
        source_guid,
        selected_guid,
        saved_random_state: 0,
        concurrency: RelayConcurrency::Parallel,
        lifetime: RelayLifetime::MapOrInstance,
        parent_run_id: 0,
        source_life_seq: 0,
        failure_policy: None,
    })
}

pub(super) fn direct_subject(
    ctx: &ReducerContext,
    actor: u64,
    selected: u64,
    subject: RelaySubject,
    choice: u64,
) -> Option<u64> {
    let mut run = direct_run(ctx, actor, selected).ok()?;
    run.id = choice;
    let guids = resolve_subject(ctx, &run, subject).ok()?;
    match guids.as_slice() {
        [guid] => Some(*guid),
        _ => None,
    }
}

impl DirectGroup {
    pub(super) fn parse(encoded: &str) -> Result<Self, String> {
        let (pair, command) = encoded.split_once('/').ok_or("missing group command")?;
        Ok(Self {
            participants: parse_participants(pair)?,
            command: GroupCommand::parse(&command.split(':').collect::<Vec<_>>())?,
        })
    }

    pub(super) fn apply(
        self,
        ctx: &ReducerContext,
        source_guid: u64,
        selected_guid: u64,
        condition: u32,
    ) -> Result<(), String> {
        let run = direct_run(ctx, source_guid, selected_guid)?;
        if condition != 0 {
            let (source, target, holds) = check_condition(ctx, &run, self.participants, condition)?;
            if !holds {
                return Err("group condition failed".into());
            }
            return self.command.apply(ctx, &run, source, target);
        }
        for (source, target) in resolve_participants(ctx, &run, self.participants)? {
            self.command.apply(ctx, &run, source, target)?;
        }
        Ok(())
    }
}

impl GroupCommand {
    fn parse(fields: &[&str]) -> Result<Self, String> {
        match fields {
            ["join-group", options, distance, angle] if *angle != "random" => {
                Ok(Self::Join(GroupJoin {
                    options: u32::from(parse_u8(options)?),
                    offset: super::loader::parse_follow(distance, angle)?,
                }))
            }
            ["fail-quest", quest] => Ok(Self::FailQuest(nonzero_u32(quest, "quest")?)),
            ["leave-group"] => Ok(Self::Leave),
            ["load-creature", guid, group] => {
                let guid = parse_u64(guid)?;
                if guid == 0 {
                    return Err("missing creature spawn".into());
                }
                Ok(Self::Load(GroupLoad {
                    guid,
                    with_group: parse_bool(group)?,
                }))
            }
            _ => Err("invalid creature group command".into()),
        }
    }

    fn apply(
        self,
        ctx: &ReducerContext,
        run: &RelayRun,
        guid: u64,
        target: u64,
    ) -> Result<(), String> {
        match self {
            Self::FailQuest(quest) => {
                let player = [target, guid]
                    .into_iter()
                    .filter_map(|id| live_unit_in_run(ctx, run, id).ok())
                    .find(crate::WorldEntity::is_player)
                    .ok_or("quest failure needs a player")?;
                match crate::quest::fail_script_group(ctx, player.guid, quest) {
                    crate::quest::QuestCreditOutcome::Applied => Ok(()),
                    crate::quest::QuestCreditOutcome::Refused => {
                        Err("quest failure refused".into())
                    }
                }
            }
            Self::Join(join) => crate::creatures::u2_b::join(
                ctx,
                live_unit_in_run(ctx, run, guid)?,
                live_unit_in_run(ctx, run, target)?,
                join.offset,
                join.options,
            ),
            Self::Leave => crate::creatures::u2_b::leave(ctx, live_unit_in_run(ctx, run, guid)?),
            Self::Load(load) => crate::creatures::tick::load_creature(
                ctx,
                run.map_id,
                run.instance_id,
                load.guid,
                load.with_group,
            ),
        }
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptTeleport {
    map: u32,
    pose: super::HomePose,
}

impl ScriptTeleport {
    pub(super) fn parse(map: &str, pose: [&str; 4]) -> Result<Self, String> {
        let [x, y, z, o] = pose.map(parse_f32);
        let pose = [x?, y?, z?, o?];
        if !pose.into_iter().all(f32::is_finite) {
            return Err("invalid teleport coordinate".into());
        }
        let [x, y, z, facing] = pose.map(f32::to_bits);
        Ok(Self {
            map: parse_u32(map)?,
            pose: super::HomePose { x, y, z, facing },
        })
    }

    // Unit::NearTeleportTo leaves a creature on its own map, even when the command names map 0.
    fn place_creature(self, unit: &mut crate::WorldEntity, clock: crate::world::MoveClock) {
        let point = self.pose.point();
        unit.place(point.x, point.y, point.z, clock).unexplored();
        unit.turn(f32::from_bits(self.pose.facing));
        unit.leg_ends_ms = 0;
    }

    pub(super) fn apply(self, ctx: &ReducerContext, mut unit: crate::WorldEntity) -> bool {
        if !unit.is_player() {
            let clock = crate::world::MoveClock::realm(ctx, &unit, crate::time::now_ms_u32(ctx));
            self.place_creature(&mut unit, clock);
            crate::creatures::leg::park_facing(ctx, &unit, f32::from_bits(self.pose.facing));
            unit.update(ctx);
            return true;
        }
        let instance = if self.map == unit.map_id {
            unit.instance_id
        } else if crate::instance::is_dungeon_map(self.map) {
            if crate::instance::raid_entry_refused(ctx, unit.guid, self.map) {
                return false;
            }
            let Ok(run) = crate::instance::resolve_or_create_instance(ctx, unit.guid, self.map)
            else {
                return false;
            };
            run
        } else {
            0
        };
        let point = self.pose.point();
        crate::world::teleport(
            ctx,
            unit.guid,
            self.map,
            instance,
            [point.x, point.y, point.z, f32::from_bits(self.pose.facing)],
        )
        .is_ok()
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptItem {
    pub entry: u32,
    pub count: u32,
}

/// vMaNGOS d9173eca Maps/ScriptCommands.cpp, commands 40, 53, 57 and 58.
/// Both script engines use the same operands and mutation paths.
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScriptChange {
    RemoveItem(ScriptItem),
    GameEvent(ScriptGameEvent),
    AddCooldown(ScriptCooldown),
    RemoveCooldown(u32),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptGameEvent {
    pub entry: u32,
    pub start: bool,
    pub overwrite: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptCooldown {
    pub spell: u32,
    pub duration_ms: u32,
}

impl ScriptChange {
    pub(super) fn parse(fields: &[&str]) -> Result<Self, String> {
        match fields {
            ["remove-item", entry, count] => Ok(Self::RemoveItem(ScriptItem::parse(entry, count)?)),
            ["game-event", entry, start, overwrite] => Ok(Self::GameEvent(ScriptGameEvent {
                entry: nonzero_u32(entry, "game event")?,
                start: parse_bool(start)?,
                overwrite: parse_bool(overwrite)?,
            })),
            ["add-cooldown", spell, ms] => Ok(Self::AddCooldown(ScriptCooldown {
                spell: nonzero_u32(spell, "cooldown spell")?,
                duration_ms: nonzero_u32(ms, "cooldown duration")?,
            })),
            ["remove-cooldown", spell] => Ok(Self::RemoveCooldown(parse_u32(spell)?)),
            _ => Err("invalid script change".into()),
        }
    }

    pub(super) fn validate(self, ctx: &ReducerContext) -> Result<(), String> {
        match self {
            Self::RemoveItem(item)
                if ctx
                    .db
                    .game_item_template()
                    .entry()
                    .find(item.entry)
                    .is_none() =>
            {
                Err(format!("missing item template {}", item.entry))
            }
            Self::AddCooldown(ScriptCooldown { spell, .. }) | Self::RemoveCooldown(spell)
                if spell != 0 && ctx.db.game_spell().spell_id().find(spell).is_none() =>
            {
                Err(format!("missing cooldown spell {spell}"))
            }
            _ => Ok(()),
        }
    }

    pub(super) fn apply(self, ctx: &ReducerContext, guid: u64) -> Result<(), String> {
        match self {
            Self::RemoveItem(item) => {
                let mut plan = crate::items::ItemStoragePlan::read(ctx, guid);
                plan.destroy_up_to(ctx, item.entry, item.count);
                plan.commit(ctx).map_err(String::from)
            }
            Self::GameEvent(event) => {
                crate::game_events::script_event(ctx, event.entry, event.start, event.overwrite)
            }
            Self::AddCooldown(ScriptCooldown { spell, duration_ms }) => {
                crate::spell::cast::script_cooldown(ctx, guid, spell, Some(duration_ms))
            }
            Self::RemoveCooldown(spell) => {
                crate::spell::cast::script_cooldown(ctx, guid, spell, None)
            }
        }
    }
}

impl ScriptItem {
    pub(super) fn parse(entry: &str, count: &str) -> Result<Self, String> {
        Ok(Self {
            entry: super::loader::nonzero_u32(entry, "item entry")?,
            count: super::loader::nonzero_u32(count, "item amount")?,
        })
    }

    pub(super) fn store(self, ctx: &ReducerContext, player: u64) {
        // Map::ScriptCommand_CreateItem continues silently if the whole grant cannot fit.
        let _ = crate::items::exchange_items(
            ctx,
            player,
            &[],
            &[(self.entry, self.count)],
            crate::items::ItemPush::FROM_NPC,
            || {},
        );
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum GameObjectCommand {
    SetState(u8),
    Despawn(RelayObjectTimer),
    Load(u64),
    Animate(u32),
    Respawn(RelayObjectTimer),
    SetFlags(u32),
    ModifyFlags(RelayFlagChange),
}

impl GameObjectCommand {
    pub(super) fn parse(fields: &[&str]) -> Result<Self, String> {
        match fields {
            ["set-go-flags", flags] => Ok(Self::SetFlags(parse_u32(flags)?)),
            ["modify-go-flags", flags, operation] => Ok(Self::ModifyFlags(RelayFlagChange {
                flags: parse_u32(flags)?,
                operation: parse_flag_operation(operation)?,
            })),
            ["custom-anim", id] => crate::gameobject::script::animation_id(id).map(Self::Animate),
            // The Module stores closed/open as 0/1. The client uses READY/ACTIVE as 1/0.
            ["set-go-state", "0"] => Ok(Self::SetState(1)),
            ["set-go-state", "1"] => Ok(Self::SetState(0)),
            ["set-go-state", "2"] => Ok(Self::SetState(2)),
            ["respawn-gameobject", spawn, seconds] => Ok(Self::Respawn(RelayObjectTimer {
                gameobject_guid: parse_u64(spawn)?,
                secs: parse_u32(seconds)?.max(5),
            })),
            ["despawn-go", spawn, seconds] => Ok(Self::Despawn(RelayObjectTimer {
                gameobject_guid: parse_u64(spawn)?,
                secs: parse_u32(seconds)?,
            })),
            ["load-gameobject", spawn] => {
                let guid = parse_u64(spawn)?;
                if guid == 0 {
                    return Err("load-gameobject needs a spawn".into());
                }
                Ok(Self::Load(guid))
            }
            _ => Err("invalid gameobject command".into()),
        }
    }

    fn named_spawn(self) -> Option<u64> {
        match self {
            Self::Load(guid) => Some(guid),
            Self::Respawn(timer) | Self::Despawn(timer) if timer.gameobject_guid != 0 => {
                Some(timer.gameobject_guid)
            }
            _ => None,
        }
    }

    fn apply(
        self,
        ctx: &ReducerContext,
        scope: (u32, u64),
        source: u64,
        target: u64,
    ) -> Result<(), String> {
        let objects = ctx.db.game_gameobject();
        match self {
            Self::Load(spawn) => return crate::gameobject::load_placement(ctx, scope, spawn),
            Self::Respawn(timer) if timer.gameobject_guid != 0 => {
                return crate::gameobject::summon_from_relay(
                    ctx,
                    scope,
                    timer.gameobject_guid,
                    timer.secs,
                );
            }
            _ => {}
        }
        let object = match self.named_spawn() {
            Some(spawn) => crate::gameobject::placed_object(ctx, spawn, scope.0, scope.1),
            None => objects
                .guid()
                .find(target)
                .or_else(|| objects.guid().find(source)),
        };
        let mut object = object
            .filter(|go| (go.map_id, go.instance_id) == scope)
            .ok_or("script gameobject is missing on this map")?;
        match self {
            Self::Respawn(timer) => {
                return crate::gameobject::summon_from_relay(
                    ctx,
                    scope,
                    crate::gameobject::spawn_guid_of(ctx, &object),
                    timer.secs,
                )
            }
            Self::Load(_) => unreachable!("load resolves a possibly absent placement"),
            _ if object.despawned => return Err("script gameobject already despawned".into()),
            Self::Animate(id) => {
                return crate::gameobject::script::animate(ctx, source, object.guid, id)
            }
            Self::SetFlags(flags) => crate::gameobject::script::set_flags(ctx, &object, flags),
            Self::ModifyFlags(change) => {
                let template = ctx
                    .db
                    .game_gameobject_template()
                    .entry()
                    .find(object.template_entry)
                    .ok_or("missing object template")?;
                let current = crate::gameobject::runtime_flags(ctx, &object, &template);
                let flags = crate::creatures::presentation::apply_relay_flags(
                    current,
                    change.flags,
                    change.operation,
                );
                crate::gameobject::script::set_flags(ctx, &object, flags);
            }
            Self::SetState(state) => {
                object.state = state;
                object.update(ctx);
            }
            Self::Despawn(timer) => {
                crate::gameobject::script::queue_deactivation(ctx, object.guid, timer.secs)
            }
        }
        Ok(())
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct EventAiGameObject {
    pub subject: RelaySubject,
    pub command: GameObjectCommand,
}

impl EventAiGameObject {
    pub(super) fn parse(action: &str) -> Result<Self, String> {
        let (subject, command) = action.split_once('>').ok_or("missing gameobject command")?;
        let subject = parse_subject(subject)?;
        let command = GameObjectCommand::parse(&command.split(':').collect::<Vec<_>>())?;
        match subject {
            RelaySubject::GameObjectGuid(_)
            | RelaySubject::InstanceGameObject(_)
            | RelaySubject::NearbyGameObject(_) => {}
            RelaySubject::Source if command.named_spawn().is_some() => {}
            _ => return Err("expected a gameobject selector".into()),
        }
        Ok(Self { subject, command })
    }

    pub(crate) fn apply(
        self,
        ctx: &ReducerContext,
        creature: &crate::WorldEntity,
    ) -> Result<(), String> {
        let scope = (creature.map_id, creature.instance_id);
        let target = match self.subject {
            RelaySubject::Source => 0,
            RelaySubject::InstanceGameObject(key) => {
                crate::encounter::script::gameobject(ctx, scope, key)?
            }

            RelaySubject::GameObjectGuid(guid) => crate::gameobject::spawn_in(ctx, guid, scope.1),
            RelaySubject::NearbyGameObject(nearby) => {
                objects_in_range(ctx, scope, SearchCenter::unit(ctx, creature), nearby)
                    .into_iter()
                    .next()
                    .ok_or("no nearby gameobject")?
            }
            _ => return Err("invalid EventAI gameobject selector".into()),
        };
        self.command.apply(ctx, scope, creature.guid, target)
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq)]
pub struct RelayStep {
    pub offset_ms: u32,
    pub command_priority: u32,
    pub source_order: u32,
    pub participants: RelayParticipants,
    pub instruction: RelayInstruction,
}

// Frozen steps column from e5eeac35. Even appending a variant can grow a sum
// beyond SpacetimeDB's in-place migration limit. Keep the shared payloads
// stable and add new commands and selectors only to the runtime enums.
#[derive(spacetimedb::SpacetimeType, Clone)]
pub enum LegacyRelaySubject {
    Source,
    Selected,
    CreatureGuid(u64),
    GameObjectGuid(u64),
    NearbyCreature(RelayNearby),
    NearbyGameObject(RelayNearby),
    AllNearbyCreatures(RelayNearby),
}

#[derive(spacetimedb::SpacetimeType, Clone)]
pub struct LegacyRelayParticipants {
    pub source: LegacyRelaySubject,
    pub target: LegacyRelaySubject,
}

#[derive(spacetimedb::SpacetimeType, Clone)]
pub struct LegacyRelayTerminate {
    pub subject: LegacyRelaySubject,
    pub when: RelayTerminateWhen,
}

#[derive(spacetimedb::SpacetimeType, Clone)]
pub enum LegacyRelayInstruction {
    Talk(RelayTalk),
    Emote(RelayEmote),
    MoveTo(RelayMoveTo),
    SpawnCreature(RelaySpawnCreature),
    ActivateObject(RelayActivateObject),
    CastSpell(RelayCastSpell),
    DespawnSource(RelayDelay),
    SetMovement(RelaySetMovement),
    SetActive(RelayEnabled),
    SetFaction(RelayFaction),
    SetRun(RelayEnabled),
    AttackStart,
    SetStandState(RelayStandState),
    ModifyNpcFlags(RelayFlagChange),
    TerminateInvocation(LegacyRelayTerminate),
    PauseWaypoints(RelayEnabled),
    SendAiEvent(RelayAiEvent),
    SetFacing(RelayFacing),
    MoveDynamic(RelayDynamicMove),
    DespawnGameObject(RelayDelay),
    SetEquipment(RelayEquipment),
    UpdateCreatureTemplate(RelayTemplateUpdate),
    ModifyUnitFlags(RelayFlagChange),
    SetGossipMenu(RelayGossipMenu),
    SetWorldState(RelayWorldState),
    StartRelay(RelayStart),
}

#[derive(spacetimedb::SpacetimeType, Clone)]
pub struct LegacyRelayStep {
    pub offset_ms: u32,
    pub command_priority: u32,
    pub source_order: u32,
    pub participants: LegacyRelayParticipants,
    pub instruction: LegacyRelayInstruction,
}

#[table(
    accessor = game_creature_ai_relay_definition,
    index(accessor = by_relay, btree(columns = [relay_id]))
)]
pub struct RelayDefinition {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub relay_id: u32,
    pub version: u64,
    pub catalogue_version: u64,
    pub current: bool,
    pub concurrency: RelayConcurrency,
    pub lifetime: RelayLifetime,
    pub steps: Vec<LegacyRelayStep>,
    #[default(None::<Vec<u8>>)]
    pub steps_bsatn_v1: Option<Vec<u8>>,
}

impl RelayDefinition {
    // BSATN uses positional fields and variant tags. The legacy enums are exact
    // prefixes of v1, including the subject nested inside TerminateInvocation.
    // Keep v1 append-only, or introduce a new decoder before changing its layout.
    fn execution_steps(&self) -> Result<Vec<RelayStep>, String> {
        let legacy;
        let bytes = match &self.steps_bsatn_v1 {
            Some(bytes) => bytes,
            None => {
                legacy = spacetimedb::sats::bsatn::to_vec(&self.steps)
                    .map_err(|e| format!("cannot encode legacy relay {}: {e}", self.relay_id))?;
                &legacy
            }
        };
        crate::world_rows::decode_rows(bytes)
            .map_err(|e| format!("cannot decode relay {}: {e}", self.relay_id))
    }
}

/// Whether a script of the creature still runs.
pub(super) fn runs_script(ctx: &ReducerContext, guid: u64) -> bool {
    let runs = ctx.db.game_creature_ai_relay_run();
    let arrivals = ctx.db.game_creature_ai_relay_arrival();
    runs.by_source().filter(guid).next().is_some()
        || arrivals.by_source().filter(guid).next().is_some()
}

/// The steps a new run of the relay takes.
pub(in crate::creatures) fn current_steps(
    ctx: &ReducerContext,
    relay_id: u32,
) -> Option<Vec<RelayStep>> {
    ctx.db
        .game_creature_ai_relay_definition()
        .by_relay()
        .filter(&relay_id)
        .find(|definition| definition.current)?
        .execution_steps()
        .ok()
}

#[table(
    accessor = game_creature_ai_relay_run,
    name = "volatile_game_creature_ai_relay_run",
    index(accessor = by_instance, btree(columns = [instance_id])),
    index(accessor = by_source, btree(columns = [source_guid])),
    index(accessor = by_parent, btree(columns = [parent_run_id]))
)]
pub struct RelayRun {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub relay_id: u32,
    pub definition_id: u64,
    pub definition_version: u64,
    pub catalogue_version: u64,
    pub next_step: u32,
    pub started_at: Timestamp,
    pub due_at: Timestamp,
    pub map_id: u32,
    pub instance_id: u64,
    pub source_guid: u64,
    pub selected_guid: u64,
    pub saved_random_state: u64,
    pub concurrency: RelayConcurrency,
    pub lifetime: RelayLifetime,
    pub parent_run_id: u64,
    #[default(0u64)]
    pub source_life_seq: u64,
    #[default(None::<RelayFailurePolicy>)]
    pub failure_policy: Option<RelayFailurePolicy>,
}

#[table(
    accessor = game_creature_ai_relay_continuation,
    name = "volatile_game_creature_ai_relay_continuation",
    index(accessor = by_run, btree(columns = [run_id])),
    scheduled(resume_relay_run)
)]
pub struct RelayContinuation {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub run_id: u64,
}

#[table(
    accessor = game_creature_ai_relay_arrival,
    name = "volatile_game_creature_ai_relay_arrival",
    index(accessor = by_instance, btree(columns = [instance_id])),
    index(accessor = by_parent_run, btree(columns = [parent_run_id])),
    index(accessor = by_source, btree(columns = [source_guid])),
    scheduled(resume_relay_arrival)
)]
pub struct RelayArrival {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub map_id: u32,
    pub instance_id: u64,
    pub source_guid: u64,
    pub selected_guid: u64,
    pub parent_run_id: u64,
    pub relay_id: u32,
    pub catalogue_version: u64,
    pub lifetime: RelayLifetime,
    pub saved_random_state: u64,
    pub spline_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[reducer]
pub fn import_creature_ai_relay_definitions(
    ctx: &ReducerContext,
    packed: String,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    load_definition_catalogue(ctx, &packed)
}

fn load_definition_catalogue(ctx: &ReducerContext, packed: &str) -> Result<(), String> {
    let table = ctx.db.game_creature_ai_relay_definition();
    let mut definitions = Vec::new();
    let mut graph = std::collections::BTreeMap::new();
    for line in packed.lines().filter(|line| !line.is_empty()) {
        let (definition, steps) = parse_definition(line)?;
        if graph.insert(definition.relay_id, steps).is_some() {
            return Err(format!(
                "relay definition {} appears twice in the candidate graph",
                definition.relay_id
            ));
        }
        definitions.push(definition);
    }
    validate_definition_graph(&graph)?;
    validate_definition_dependencies(ctx, &definitions, &graph)?;
    let catalogue_version = encoded_catalogue_version(&definitions);
    for definition in &mut definitions {
        definition.catalogue_version = catalogue_version;
    }
    for mut definition in table.iter().filter(|row| row.current).collect::<Vec<_>>() {
        definition.current = false;
        table.id().update(definition);
    }
    for definition in definitions {
        if table
            .by_relay()
            .filter(&definition.relay_id)
            .any(|row| row.current)
        {
            return Err(format!(
                "relay definition {} already has a current version",
                definition.relay_id
            ));
        }
        table.insert(definition);
    }
    reap_unused_definitions(ctx);
    crate::creatures::patrol_sleep::forget_imported();
    Ok(())
}

#[cfg(feature = "debug_reducers")]
pub(crate) fn replace_relay_catalogue_for_debug(
    ctx: &ReducerContext,
    packed: &str,
) -> Result<(), String> {
    load_definition_catalogue(ctx, packed)
}

#[cfg(feature = "debug_reducers")]
pub(crate) fn replace_single_relay_for_debug(
    ctx: &ReducerContext,
    relay_id: u32,
    instruction: &str,
) -> Result<u64, String> {
    replace_relays_for_debug(ctx, &[(relay_id, "source>source", instruction)])
}

#[cfg(feature = "debug_reducers")]
pub(crate) fn replace_relays_for_debug(
    ctx: &ReducerContext,
    relays: &[(u32, &str, &str)],
) -> Result<u64, String> {
    let packed = relays
        .iter()
        .map(|(relay_id, participants, instruction)| {
            let relay = relay_id.to_string();
            let steps = format!("0,0,0,{participants},{instruction}");
            let version = encoded_definition_version(&relay, "parallel", "map-or-instance", &steps);
            format!("{relay}@{version}@parallel@map-or-instance@{steps}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    load_definition_catalogue(ctx, &packed)?;
    current_catalogue_version(ctx).ok_or_else(|| "relay catalogue has no current version".into())
}

#[cfg(feature = "debug_reducers")]
pub(crate) fn stage_script_failure_policies_for_debug(
    ctx: &ReducerContext,
    first: u64,
    second: u64,
) -> Result<(), String> {
    let specs = [
        (90_101, "0,0,0,source>source,failure-policy:continue~0,0,1,source>selected,attack-start~0,0,2,source>source,creature-control:phase:30~0,0,3,source>source,creature-control:phase-inc:3~500,0,4,source>source,set-stand-state:3"),
        (90_102, "0,0,0,source>source,failure-policy:continue~0,0,1,source>source,start-choices:90103.90103~500,0,2,source>source,failure-policy:abort~500,0,3,source>selected,attack-start~2000,0,4,source>source,set-stand-state:4"),
        (90_103, "3000,0,0,source>source,set-stand-state:8"),
    ];
    let packed = specs
        .into_iter()
        .map(|(id, steps)| {
            let version =
                encoded_definition_version(&id.to_string(), "parallel", "map-or-instance", steps);
            format!("{id}@{version}@parallel@map-or-instance@{steps}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    load_definition_catalogue(ctx, &packed)?;
    let version = current_catalogue_version(ctx).ok_or("script fixture catalogue is empty")?;
    start_imported_relay(ctx, 90_101, first, 0, 1, version)?;
    for seed in [1, 2] {
        start_imported_relay(ctx, 90_102, second, 0, seed, version)?;
    }
    Ok(())
}

/// Refuses unless a definition of an old catalogue outlives the runs of the current one and goes
/// with the last run of its own.
#[cfg(feature = "debug_reducers")]
pub(crate) fn verify_catalogue_reap_for_debug(
    ctx: &ReducerContext,
    source_guid: u64,
) -> Result<(), String> {
    const AT_ONCE: u32 = 90_106;
    const WAITING: u32 = 90_107;
    const TERMINATED: u32 = 90_108;
    const REPLACED: u32 = 90_109;
    let definitions = ctx.db.game_creature_ai_relay_definition();
    let load = |stand_state: u8| {
        let stand = format!("set-stand-state:{stand_state}");
        let packed = [
            (AT_ONCE, "parallel", 0, stand.as_str()),
            (WAITING, "parallel", 60_000, stand.as_str()),
            (
                TERMINATED,
                "parallel",
                60_000,
                "terminate-if-present:source",
            ),
            (REPLACED, "replace", 60_000, stand.as_str()),
        ]
        .map(|(id, concurrency, offset_ms, instruction)| {
            let steps = format!("{offset_ms},0,0,source>source,{instruction}");
            let version =
                encoded_definition_version(&id.to_string(), concurrency, "map-or-instance", &steps);
            format!("{id}@{version}@{concurrency}@map-or-instance@{steps}")
        })
        .join("\n");
        load_definition_catalogue(ctx, &packed)?;
        current_catalogue_version(ctx).ok_or("the fixture catalogue is empty".to_string())
    };
    let expect = |what: &str, version: u64, present: bool| {
        if catalogue_contains(ctx, version, AT_ONCE) == present {
            return Ok(());
        }
        Err(format!("{what}: expected present = {present}"))
    };
    let runs = ctx.db.game_creature_ai_relay_run();
    let run_when_due = |run_id: u64| {
        let mut run = runs.id().find(run_id).ok_or("the waiting run is gone")?;
        run.started_at = Timestamp::UNIX_EPOCH;
        runs.id().update(run);
        advance_run(ctx, run_id)
    };

    let old = load(1)?;
    let old_run = start_imported_relay(ctx, WAITING, source_guid, 0, 1, old)?;
    let new = load(3)?;
    expect("the catalogue of a waiting run", old, true)?;

    // Nothing uses this version, so any scan deletes it.
    const UNUSED: u64 = 1;
    let mut unused = definitions
        .by_relay()
        .filter(&AT_ONCE)
        .find(|row| row.current)
        .ok_or("the fixture relay is missing")?;
    unused.id = 0;
    unused.catalogue_version = UNUSED;
    unused.current = false;
    definitions.insert(unused);
    start_imported_relay(ctx, AT_ONCE, source_guid, 0, 1, new)?;
    expect(
        "an unused version after a run of the current one",
        UNUSED,
        true,
    )?;

    run_when_due(old_run)?;
    expect("the old catalogue after its last run", old, false)?;
    expect("an unused version after a scan", UNUSED, false)?;
    expect("the current catalogue", new, true)?;

    let old = new;
    let terminated = start_imported_relay(ctx, TERMINATED, source_guid, 0, 1, old)?;
    let new = load(4)?;
    expect("the catalogue of a run to terminate", old, true)?;
    run_when_due(terminated)?;
    expect("the old catalogue after a terminated run", old, false)?;

    let old = new;
    let source = ctx
        .db
        .game_world_entity()
        .guid()
        .find(source_guid)
        .ok_or("the fixture source is missing")?;
    let (x, y, z) = crate::world::position(ctx, &source).point();
    let arrival = ctx
        .db
        .game_creature_ai_relay_arrival()
        .insert(RelayArrival {
            scheduled_id: 0,
            scheduled_at: crate::time::schedule_time(
                ctx,
                crate::time::now(ctx) + std::time::Duration::from_secs(60),
            ),
            map_id: source.map_id,
            instance_id: source.instance_id,
            source_guid,
            selected_guid: 0,
            parent_run_id: 0,
            relay_id: AT_ONCE,
            catalogue_version: old,
            lifetime: RelayLifetime::MapOrInstance,
            saved_random_state: 1,
            spline_id: 0,
            x,
            y,
            z,
        });
    let new = load(5)?;
    expect("the catalogue of a waiting arrival", old, true)?;
    // As at the Host, the fired row is still in its table.
    run_relay_arrival(ctx, arrival);
    expect("the old catalogue after its last arrival", old, false)?;

    let old = new;
    start_imported_relay(ctx, REPLACED, source_guid, 0, 1, old)?;
    let new = load(6)?;
    start_imported_relay(ctx, REPLACED, source_guid, 0, 2, old)?;
    expect("the catalogue of a replacement run", old, true)?;
    start_imported_relay(ctx, REPLACED, source_guid, 0, 3, new)?;
    expect(
        "the old catalogue after its last run is replaced",
        old,
        false,
    )?;
    expect("the current catalogue at the end", new, true)
}

/// Replaces the catalogue. A line is `table,script_id;steps`; `table` indexes `ScriptTable::ALL`.
#[cfg(feature = "debug_reducers")]
pub(crate) fn replace_scripts_for_debug(ctx: &ReducerContext, scripts: &str) -> Result<(), String> {
    use lyracore_shared::eventai::ScriptTable;
    let packed = scripts
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (table, id, steps) = line
                .split_once(';')
                .and_then(|(key, steps)| {
                    let (table, id) = key.split_once(',')?;
                    Some((table, id, steps))
                })
                .ok_or_else(|| format!("script line needs `table,script_id;steps`: {line}"))?;
            let relay = ScriptTable::ALL
                .get(parse_u32(table)? as usize)
                .and_then(|table| table.relay_id(parse_u32(id).ok()?))
                .ok_or_else(|| format!("script {table},{id} has no Relay Definition id"))?
                .to_string();
            let version = encoded_definition_version(&relay, "parallel", "map-or-instance", steps);
            Ok(format!(
                "{relay}@{version}@parallel@map-or-instance@{steps}"
            ))
        })
        .collect::<Result<Vec<_>, String>>()?
        .join("\n");
    load_definition_catalogue(ctx, &packed)
}

fn validate_definition_dependencies(
    ctx: &ReducerContext,
    definitions: &[RelayDefinition],
    graph: &std::collections::BTreeMap<u32, Vec<RelayStep>>,
) -> Result<(), String> {
    for definition in definitions {
        for step in &graph[&definition.relay_id] {
            let require_broadcast = |id: u32| {
                if ctx
                    .db
                    .game_creature_ai_broadcast_text()
                    .id()
                    .find(id)
                    .is_none()
                {
                    return Err(missing_dependency(definition, step, "broadcast_text", id));
                }
                Ok(())
            };
            match &step.instruction {
                RelayInstruction::SummonObject(summon)
                    if ctx
                        .db
                        .game_gameobject_template()
                        .entry()
                        .find(summon.entry)
                        .is_none() =>
                {
                    return Err(missing_dependency(
                        definition,
                        step,
                        "gameobject_template",
                        summon.entry,
                    ));
                }
                RelayInstruction::SetSpellList(choices) => {
                    crate::creatures::spell_list::validate_choices(ctx, choices)?;
                }
                RelayInstruction::Talk(talk)
                | RelayInstruction::TalkAs(RelayTalkOverride { talk, .. }) => {
                    for &id in &talk.broadcast_ids {
                        require_broadcast(id)?;
                    }
                }
                RelayInstruction::CreatureControl(
                    super::relay_control::RelayCreatureControl::FleeWithText(id),
                ) => require_broadcast(*id)?,
                RelayInstruction::CreatureControl(
                    super::relay_control::RelayCreatureControl::SeekAssistance,
                ) => require_broadcast(1150)?,
                RelayInstruction::AddAura(aura) if !aura.available(ctx) => {
                    return Err(missing_dependency(
                        definition,
                        step,
                        "aura spell",
                        aura.spell_id,
                    ));
                }
                RelayInstruction::CastWithOptions(cast)
                | RelayInstruction::ForcedCastWithOptions(cast)
                    if ctx.db.game_spell().spell_id().find(cast.spell_id).is_none() =>
                {
                    return Err(missing_dependency(definition, step, "spell", cast.spell_id));
                }
                RelayInstruction::SpawnCreature(spawn)
                | RelayInstruction::Summon(RelaySummon { spawn, .. })
                    if ctx
                        .db
                        .game_creature_template()
                        .entry()
                        .find(spawn.entry)
                        .is_none() =>
                {
                    return Err(missing_dependency(
                        definition,
                        step,
                        "creature_template",
                        spawn.entry,
                    ));
                }
                RelayInstruction::CastSpell(cast) => {
                    for spell_id in &cast.spell_ids {
                        if ctx.db.game_spell().spell_id().find(spell_id).is_none() {
                            return Err(missing_dependency(definition, step, "spell", *spell_id));
                        }
                    }
                }
                RelayInstruction::SetFaction(RelayFaction {
                    faction_template, ..
                })
                | RelayInstruction::FactionUntilHome(faction_template)
                    if ctx
                        .db
                        .game_faction_template()
                        .id()
                        .find(*faction_template)
                        .is_none() =>
                {
                    return Err(missing_dependency(
                        definition,
                        step,
                        "faction_template",
                        *faction_template,
                    ));
                }
                RelayInstruction::Change(change) => change.validate(ctx)?,
                RelayInstruction::CreateItem(item)
                    if ctx
                        .db
                        .game_item_template()
                        .entry()
                        .find(item.entry)
                        .is_none() =>
                {
                    return Err(missing_dependency(
                        definition,
                        step,
                        "item_template",
                        item.entry,
                    ));
                }
                RelayInstruction::SetEquipment(equipment) => {
                    if let Some(entry) = equipment.missing_item(ctx) {
                        return Err(missing_dependency(definition, step, "item_template", entry));
                    }
                }
                RelayInstruction::UpdateCreatureTemplate(RelayTemplateUpdate { entry })
                | RelayInstruction::ScriptDisplay(super::ScriptDisplay {
                    id: entry,
                    from_template: true,
                    ..
                }) if ctx
                    .db
                    .game_creature_template()
                    .entry()
                    .find(*entry)
                    .is_none() =>
                {
                    return Err(missing_dependency(
                        definition,
                        step,
                        "creature_template",
                        *entry,
                    ));
                }
                RelayInstruction::SetGossipMenu(menu)
                    if menu.menu_id != 0
                        && ctx
                            .db
                            .game_gossip_menu_profile()
                            .menu_id()
                            .find(menu.menu_id)
                            .is_none() =>
                {
                    return Err(missing_dependency(
                        definition,
                        step,
                        "gossip_menu_profile",
                        menu.menu_id,
                    ));
                }
                RelayInstruction::SetWorldState(state)
                    if ctx
                        .db
                        .game_world_state_name()
                        .variable_id()
                        .find(state.world_state_id)
                        .is_none() =>
                {
                    return Err(format!(
                        "relay dependency path {} -> row:{} -> world_state:{} is missing",
                        definition.relay_id, step.source_order, state.world_state_id
                    ));
                }
                RelayInstruction::ActivateObject(_) => {
                    validate_activation_dependency(ctx, definition, step)?;
                }
                _ => {}
            }
            validate_subject_dependency(ctx, definition, step, step.participants.source)?;
            validate_subject_dependency(ctx, definition, step, step.participants.target)?;
            if let RelayInstruction::TerminateInvocation(terminate) = step.instruction {
                validate_subject_dependency(ctx, definition, step, terminate.subject)?;
            }
        }
    }
    Ok(())
}

impl RelayParticipants {
    fn dynamic_object(self) -> bool {
        [self.source, self.target].iter().any(|s| {
            matches!(
                s,
                RelaySubject::MapEventSource(_)
                    | RelaySubject::MapEventTarget(_)
                    | RelaySubject::MapEventExtraCreature(_)
                    | RelaySubject::InstanceGameObject(_)
            )
        })
    }

    // The caller supplies both GUIDs. Only execution knows which one is a GameObject.
    fn inherited_pair(self) -> bool {
        use RelaySubject::{OptionalSelected, Selected, Source};
        matches!(
            (self.source, self.target),
            (Source, Selected | OptionalSelected) | (Selected, Source)
        )
    }
}

fn validate_activation_dependency(
    ctx: &ReducerContext,
    definition: &RelayDefinition,
    step: &RelayStep,
) -> Result<(), String> {
    if step.participants.inherited_pair() || step.participants.dynamic_object() {
        return Ok(());
    }
    let object = if step.participants.target.is_gameobject() {
        step.participants.target
    } else {
        step.participants.source
    };
    let entry = match object {
        RelaySubject::NearbyGameObject(nearby)
        | RelaySubject::ObjectSearch(RelayEntrySearch { nearby, .. }) => nearby.entry,
        RelaySubject::GameObjectGuid(guid) => ctx
            .db
            .game_gameobject()
            .guid()
            .find(guid)
            .map(|object| object.template_entry)
            .ok_or_else(|| {
                format!(
                    "relay dependency path {} -> row:{} -> gameobject-guid:{guid} is missing",
                    definition.relay_id, step.source_order
                )
            })?,
        subject => {
            return Err(format!(
                "relay {} step {} activate-object needs a typed gameobject target, got {subject:?}",
                definition.relay_id, step.source_order
            ));
        }
    };
    let template = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(entry)
        .ok_or_else(|| missing_dependency(definition, step, "gameobject_template", entry))?;
    use lyracore_shared::constants::go_type;
    if template.type_id != go_type::TRAP {
        return Ok(());
    }
    let Some(trap) = ctx
        .db
        .game_gameobject_trap()
        .entry()
        .find(template.entry)
        .filter(|trap| trap.spell_id != 0)
    else {
        // A trap can play its custom animation and consume charges without a spell.
        return Ok(());
    };
    if ctx.db.game_spell().spell_id().find(trap.spell_id).is_none() {
        return Err(missing_dependency(definition, step, "spell", trap.spell_id));
    }
    Ok(())
}

fn missing_dependency(
    definition: &RelayDefinition,
    step: &RelayStep,
    kind: &str,
    id: u32,
) -> String {
    format!(
        "relay dependency path {} -> row:{} -> {kind}:{id} is missing",
        definition.relay_id, step.source_order
    )
}

fn validate_subject_dependency(
    ctx: &ReducerContext,
    definition: &RelayDefinition,
    step: &RelayStep,
    subject: RelaySubject,
) -> Result<(), String> {
    let (kind, entry, exists) = match subject {
        RelaySubject::NearbyCreature(RelayNearby { entry, .. })
        | RelaySubject::CreatureSearch(RelayEntrySearch {
            nearby: RelayNearby { entry, .. },
            ..
        })
        | RelaySubject::AllNearbyCreatures(RelayNearby { entry, .. }) => (
            "creature_template",
            entry,
            ctx.db
                .game_creature_template()
                .entry()
                .find(entry)
                .is_some(),
        ),
        RelaySubject::MapEventExtraCreature(extra) => (
            "map-event-entry",
            extra.entry,
            ctx.db
                .game_creature_template()
                .entry()
                .find(extra.entry)
                .is_some()
                || ctx
                    .db
                    .game_gameobject_template()
                    .entry()
                    .find(extra.entry)
                    .is_some(),
        ),
        RelaySubject::NearbyGameObject(nearby)
        | RelaySubject::ObjectSearch(RelayEntrySearch { nearby, .. }) => (
            "gameobject_template",
            nearby.entry,
            ctx.db
                .game_gameobject_template()
                .entry()
                .find(nearby.entry)
                .is_some(),
        ),
        _ => return Ok(()),
    };
    exists
        .then_some(())
        .ok_or_else(|| missing_dependency(definition, step, kind, entry))
}

fn validate_definition_graph(
    graph: &std::collections::BTreeMap<u32, Vec<RelayStep>>,
) -> Result<(), String> {
    fn visit(
        graph: &std::collections::BTreeMap<u32, Vec<RelayStep>>,
        relay_id: u32,
        path: &mut Vec<u32>,
        step_count: &mut usize,
        scheduled_count: &mut usize,
    ) -> Result<(), String> {
        if path.contains(&relay_id) {
            path.push(relay_id);
            return Err(format!(
                "relay cycle: {}",
                path.iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(" -> ")
            ));
        }
        if path.len() >= 16 {
            return Err(format!("relay depth exceeds 16 at {relay_id}"));
        }
        let steps = graph
            .get(&relay_id)
            .ok_or_else(|| format!("relay dependency {relay_id} is missing"))?;
        path.push(relay_id);
        let mut map_events = lyracore_shared::eventai::MapEventDependencies::default();
        for step in steps {
            validate_step_capability(relay_id, step)?;
            *step_count += 1;
            *scheduled_count += usize::from(step.offset_ms != 0);
            if matches!(step.instruction, RelayInstruction::TargetedEmote(_)) {
                *scheduled_count += 2;
            }
            *scheduled_count += usize::from(matches!(
                &step.instruction,
                RelayInstruction::StartForAll(_)
                    | RelayInstruction::MoveDynamic(RelayDynamicMove {
                        arrival_relay_id: 1..,
                        ..
                    })
            ));
            if *step_count > 4_096 {
                return Err("relay graph exceeds the 4096-step budget".to_string());
            }
            if *scheduled_count > 2_048 {
                return Err("relay graph exceeds the 2048 scheduled-work budget".to_string());
            }
            let dependencies = match &step.instruction {
                RelayInstruction::MapEvent(event) => {
                    map_events.charge(event.command, event.event_id, event.callbacks()?)
                }
                RelayInstruction::StartRelay(start) => vec![start.relay_id],
                RelayInstruction::StartForAll(start) => vec![start.relay_id],
                RelayInstruction::StartChoices(choices) => choices
                    .relay_ids
                    .iter()
                    .copied()
                    .filter(|id| *id != 0)
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect(),
                RelayInstruction::MoveDynamic(movement) => (movement.arrival_relay_id != 0)
                    .then_some(movement.arrival_relay_id)
                    .into_iter()
                    .collect(),
                RelayInstruction::Summon(summon) => (summon.relay_id != 0)
                    .then_some(summon.relay_id)
                    .into_iter()
                    .collect(),
                _ => Vec::new(),
            };
            for dependency in dependencies {
                visit(graph, dependency, path, step_count, scheduled_count)?;
            }
        }
        path.pop();
        Ok(())
    }

    for relay_id in graph.keys().copied() {
        let mut path = Vec::new();
        let mut step_count = 0;
        let mut scheduled_count = 0;
        visit(
            graph,
            relay_id,
            &mut path,
            &mut step_count,
            &mut scheduled_count,
        )?;
    }
    Ok(())
}

fn validate_step_capability(relay_id: u32, step: &RelayStep) -> Result<(), String> {
    if matches!(
        step.participants.target,
        RelaySubject::AllNearbyCreatures(_)
    ) {
        return Err(format!(
            "relay {relay_id} step {} cannot use a participant set as its target",
            step.source_order
        ));
    }
    match &step.instruction {
        RelayInstruction::StartChoices(choices)
            if choices.relay_ids.is_empty() || choices.relay_ids.len() > 100 =>
        {
            Err(format!(
                "relay {relay_id} step {} needs 1..=100 script choices",
                step.source_order
            ))
        }
        RelayInstruction::Talk(talk) | RelayInstruction::TalkAs(RelayTalkOverride { talk, .. })
            if talk.broadcast_ids.is_empty() || talk.broadcast_ids.contains(&0) =>
        {
            Err(format!(
                "relay {relay_id} step {} has no broadcast text",
                step.source_order
            ))
        }
        RelayInstruction::Emote(emote) if emote.emote_ids.is_empty() => Err(format!(
            "relay {relay_id} step {} has no emote",
            step.source_order
        )),
        RelayInstruction::ActivateObject(_) | RelayInstruction::ResetDoorOrButton
            if step.participants.inherited_pair() || step.participants.dynamic_object() =>
        {
            Ok(())
        }
        RelayInstruction::ActivateObject(_) | RelayInstruction::ResetDoorOrButton
            if !step.participants.dynamic_object()
                && !step.participants.target.is_gameobject()
                && !step.participants.source.is_gameobject() =>
        {
            Err(format!(
                "relay {relay_id} step {} needs a typed gameobject participant",
                step.source_order
            ))
        }
        RelayInstruction::CastSpell(cast)
            if cast.spell_ids.is_empty() || cast.spell_ids.contains(&0) =>
        {
            Err(format!(
                "relay {relay_id} step {} has no spell",
                step.source_order
            ))
        }
        RelayInstruction::DespawnGameObject(delay) if delay.delay_ms != 0 => Err(format!(
            "relay {relay_id} step {} needs an unavailable delayed-despawn authority",
            step.source_order
        )),
        RelayInstruction::ModifyNpcFlags(change)
            if change.flags == 0
                || change.flags & !lyracore_shared::constants::npc_flags::SCRIPT_NPC_FLAGS != 0 =>
        {
            Err(format!(
                "relay {relay_id} step {} has unsupported named NPC flags {:#x}",
                step.source_order, change.flags
            ))
        }
        RelayInstruction::ModifyUnitFlags(change)
            if change.flags == 0
                || change.flags & !crate::creatures::presentation::SCRIPT_UNIT_FLAGS != 0 =>
        {
            Err(format!(
                "relay {relay_id} step {} has unsupported named unit flags {:#x}",
                step.source_order, change.flags
            ))
        }
        RelayInstruction::Summon(RelaySummon {
            limit: Some(RelaySummonLimit { count: 0, .. }),
            ..
        }) => Err(format!(
            "relay {relay_id} step {} limits a summon to no creature",
            step.source_order
        )),
        _ => Ok(()),
    }
}

fn parse_definition(line: &str) -> Result<(RelayDefinition, Vec<RelayStep>), String> {
    let fields = line.splitn(5, '@').collect::<Vec<_>>();
    if fields.len() != 5 {
        return Err(format!("relay definition needs five fields: {line}"));
    }
    let relay_id = parse_u32(fields[0])?;
    let version = parse_u64(fields[1])?;
    let concurrency = match fields[2] {
        "parallel" => RelayConcurrency::Parallel,
        "ignore-if-running" => RelayConcurrency::IgnoreIfRunning,
        "replace" => RelayConcurrency::Replace,
        value => return Err(format!("unknown relay concurrency: {value}")),
    };
    let lifetime = match fields[3] {
        "map-or-instance" => RelayLifetime::MapOrInstance,
        "source-creature" => RelayLifetime::SourceCreature,
        value => return Err(format!("unknown relay lifetime: {value}")),
    };
    let steps = fields[4]
        .split('~')
        .map(parse_step)
        .collect::<Result<Vec<_>, _>>()?;
    if relay_id == 0 || steps.is_empty() {
        return Err("relay definition needs a nonzero id and at least one step".to_string());
    }
    if steps
        .windows(2)
        .any(|pair| step_key(&pair[0]) > step_key(&pair[1]))
    {
        return Err(format!("relay {relay_id} steps are not in execution order"));
    }
    let expected = encoded_definition_version(fields[0], fields[2], fields[3], fields[4]);
    if version != expected {
        return Err(format!(
            "relay {relay_id} version mismatch: supplied={version} expected={expected}"
        ));
    }
    let encoded = spacetimedb::sats::bsatn::to_vec(&steps)
        .map_err(|e| format!("cannot encode relay {relay_id}: {e}"))?;
    let definition = RelayDefinition {
        id: 0,
        relay_id,
        version,
        catalogue_version: 0,
        current: true,
        concurrency,
        lifetime,
        steps: Vec::new(),
        steps_bsatn_v1: Some(encoded),
    };
    Ok((definition, steps))
}

fn parse_step(encoded: &str) -> Result<RelayStep, String> {
    let fields = encoded.splitn(5, ',').collect::<Vec<_>>();
    if fields.len() != 5 {
        return Err(format!("relay step needs five fields: {encoded}"));
    }
    Ok(RelayStep {
        offset_ms: parse_u32(fields[0])?,
        command_priority: parse_u32(fields[1])?,
        source_order: parse_u32(fields[2])?,
        participants: parse_participants(fields[3])?,
        instruction: parse_instruction(fields[4])?,
    })
}

impl RelaySubject {
    pub(super) fn is_gameobject(self) -> bool {
        matches!(
            self,
            Self::GameObjectGuid(_)
                | Self::InstanceGameObject(_)
                | Self::NearbyGameObject(_)
                | Self::ObjectSearch(_)
        )
    }
}

pub(super) fn parse_subject(encoded: &str) -> Result<RelaySubject, String> {
    parse_selector(encoded, false)
}

pub(super) fn parse_selector(encoded: &str, delayed: bool) -> Result<RelaySubject, String> {
    let fields = encoded.split(':').collect::<Vec<_>>();
    match fields.as_slice() {
        ["source"] => Ok(RelaySubject::Source),
        ["map-event-target", id] => Ok(RelaySubject::MapEventTarget(nonzero_u32(id, "map event")?)),
        ["map-event-source", id] => Ok(RelaySubject::MapEventSource(nonzero_u32(id, "map event")?)),
        ["map-event-extra-creature", id, entry] => {
            Ok(RelaySubject::MapEventExtraCreature(MapEventExtraCreature {
                event: nonzero_u32(id, "map event")?,
                entry: nonzero_u32(entry, "extra creature")?,
            }))
        }
        ["source-owner"] => Ok(RelaySubject::SourceOwner),
        ["selected"] => Ok(RelaySubject::Selected),
        ["optional-selected"] => Ok(RelaySubject::OptionalSelected),
        ["instance-gameobject", key] => Ok(RelaySubject::InstanceGameObject(parse_u32(key)?)),
        ["instance-creature", key] => Ok(RelaySubject::InstanceCreature(parse_u32(key)?)),
        ["creature-guid", guid] => Ok(RelaySubject::CreatureGuid(parse_u64(guid)?)),
        ["gameobject-guid", guid] => Ok(RelaySubject::GameObjectGuid(parse_u64(guid)?)),
        ["nearest-player", radius] => Ok(RelaySubject::NearestPlayer(parse_u32(radius)?)),
        ["nearby-creature", entry, radius] => Ok(RelaySubject::NearbyCreature(RelayNearby {
            entry: parse_u32(entry)?,
            radius_yd: parse_u32(radius)?,
        })),
        ["nearby-gameobject", entry, radius] => Ok(RelaySubject::NearbyGameObject(RelayNearby {
            entry: parse_u32(entry)?,
            radius_yd: parse_u32(radius)?,
        })),
        ["all-nearby-creatures", entry, radius] => {
            Ok(RelaySubject::AllNearbyCreatures(RelayNearby {
                entry: parse_u32(entry)?,
                radius_yd: parse_u32(radius)?,
            }))
        }
        _ if !delayed => Err(format!("unknown relay subject: {encoded}")),
        ["selected-owner"] => Ok(RelaySubject::SelectedOwner),
        ["source-victim" | "selected-victim"] => {
            Ok(RelaySubject::Victim(encoded.starts_with("selected-")))
        }
        ["source-owner-or-self" | "selected-owner-or-self"] => {
            Ok(RelaySubject::OwnerOrSelf(encoded.starts_with("selected-")))
        }
        [name, radius] => {
            let filter = match name.strip_prefix("selected-").unwrap_or(name) {
                "nearest-player" => RelayPlayerFilter::Alive,
                "nearest-hostile-player" => RelayPlayerFilter::Hostile,
                "nearest-friendly-player" => RelayPlayerFilter::Friendly,
                _ => return Err(format!("unknown relay subject: {encoded}")),
            };
            Ok(RelaySubject::PlayerSearch(RelayPlayerSearch {
                radius: nonzero_u32(radius, "player radius")?,
                from_selected: name.starts_with("selected-"),
                filter,
            }))
        }
        [name, entry, radius] => {
            let search = RelayEntrySearch {
                nearby: RelayNearby {
                    entry: nonzero_u32(entry, "search entry")?,
                    radius_yd: parse_u32(radius)?,
                },
                from_selected: name.starts_with("selected-"),
                random: name
                    .strip_prefix("selected-")
                    .unwrap_or(name)
                    .starts_with("random-"),
            };
            match name.strip_prefix("selected-").unwrap_or(name) {
                "nearby-creature" | "random-creature" => Ok(RelaySubject::CreatureSearch(search)),
                "nearby-gameobject" | "random-gameobject" => Ok(RelaySubject::ObjectSearch(search)),
                _ => Err(format!("unknown relay subject: {encoded}")),
            }
        }
        _ => Err(format!("unknown relay subject: {encoded}")),
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum AppearanceAction {
    Display(super::ScriptDisplay),
    Equipment(RelayEquipment),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct DirectAppearance {
    pub participants: RelayParticipants,
    pub action: AppearanceAction,
    pub abort: bool,
}

impl DirectAppearance {
    pub(super) fn parse(encoded: &str) -> Result<Self, String> {
        let (abort, rest) = encoded.split_once(':').ok_or("missing appearance policy")?;
        let (pair, instruction) = rest.split_once('/').ok_or("missing appearance action")?;
        let action = match parse_instruction(instruction)? {
            RelayInstruction::ScriptDisplay(display) => AppearanceAction::Display(display),
            RelayInstruction::SetEquipment(change) => AppearanceAction::Equipment(change),
            _ => return Err("expected a display or equipment command".into()),
        };
        Ok(Self {
            participants: parse_participants(pair)?,
            action,
            abort: parse_bool(abort)?,
        })
    }

    pub(super) fn apply(
        self,
        ctx: &ReducerContext,
        source: u64,
        selected: u64,
        condition: u32,
    ) -> Result<(), String> {
        let actor = crate::helpers::live_entity(ctx, source)?;
        // Resolve the same final pair as a delayed step without scheduling a run.
        let run = RelayRun {
            id: 0,
            relay_id: 0,
            definition_id: 0,
            definition_version: 0,
            catalogue_version: 0,
            next_step: 0,
            started_at: crate::time::now(ctx),
            due_at: crate::time::now(ctx),
            map_id: actor.map_id,
            instance_id: actor.instance_id,
            source_guid: source,
            selected_guid: selected,
            saved_random_state: 0,
            concurrency: RelayConcurrency::Parallel,
            lifetime: RelayLifetime::MapOrInstance,
            parent_run_id: 0,
            source_life_seq: 0,
            failure_policy: Some(if self.abort {
                RelayFailurePolicy::Abort
            } else {
                RelayFailurePolicy::Continue
            }),
        };
        if condition != 0 {
            let (source, target, holds) = check_condition(ctx, &run, self.participants, condition)?;
            if !holds {
                return Err("appearance condition failed".into());
            }
            return self.action.apply(ctx, &run, source, target);
        }
        for (source, target) in resolve_participants(ctx, &run, self.participants)? {
            self.action.apply(ctx, &run, source, target)?;
        }
        Ok(())
    }
}

impl AppearanceAction {
    // A dead unit still occupies the source slot. Only a missing or non-unit
    // source lets command 23 try the other participant.
    pub(crate) fn unit<T>(
        self,
        source: u64,
        target: u64,
        lookup: impl Fn(u64) -> Option<T>,
    ) -> Option<T> {
        lookup(source).or_else(|| match self {
            Self::Display(change) if change.action == super::ScriptDisplayAction::Morph => {
                lookup(target)
            }
            _ => None,
        })
    }

    fn apply(
        self,
        ctx: &ReducerContext,
        run: &RelayRun,
        source: u64,
        target: u64,
    ) -> Result<(), String> {
        use crate::creatures::presentation;
        let unit = self
            .unit(source, target, |guid| live_unit_in_run(ctx, run, guid).ok())
            .ok_or("appearance command needs a unit")?;
        match self {
            Self::Equipment(change) => presentation::apply_equipment(ctx, &unit, change),
            Self::Display(display) => presentation::script_display(
                ctx,
                &unit,
                display,
                run.failure_policy == Some(RelayFailurePolicy::Abort),
            ),
        }
    }
}

fn parse_participants(encoded: &str) -> Result<RelayParticipants, String> {
    let Some((source, target)) = encoded.split_once('>') else {
        return Err(format!("relay participants need source>target: {encoded}"));
    };
    Ok(RelayParticipants {
        source: parse_selector(source, true)?,
        target: parse_selector(target, true)?,
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep the relay instruction grammar together in opcode order"
)]
fn parse_instruction(encoded: &str) -> Result<RelayInstruction, String> {
    if let Some(subject) = encoded.strip_prefix("terminate-if-present:") {
        return Ok(RelayInstruction::TerminateInvocation(RelayTerminate {
            subject: parse_subject(subject)?,
            when: RelayTerminateWhen::Present,
        }));
    }
    if let Some(subject) = encoded.strip_prefix("terminate-if-missing:") {
        return Ok(RelayInstruction::TerminateInvocation(RelayTerminate {
            subject: parse_subject(subject)?,
            when: RelayTerminateWhen::Missing,
        }));
    }
    let fields = encoded.split(':').collect::<Vec<_>>();
    match fields.as_slice() {
        ["health-floor-percent", percent] => {
            let percent = parse_u32(percent)?;
            if percent > 100 {
                return Err("health floor exceeds maximum health".into());
            }
            Ok(RelayInstruction::HealthFloorPercent(percent))
        }
        ["instance-guid" | "eternal-flames" | "instance-encounter" | "instance-start", ..] => {
            crate::encounter::script::InstanceWrite::parse(&fields)
                .map(RelayInstruction::InstanceWrite)
        }
        ["teleport", map, x, y, z, o] => Ok(RelayInstruction::Teleport(ScriptTeleport::parse(
            map,
            [x, y, z, o],
        )?)),
        ["set-home" | "default-movement", ..] => {
            super::loader::parse_home_or_default(&fields).map(RelayInstruction::ScriptMovement)
        }
        ["push-idle" | "push-waypoints", ..] => {
            super::loader::parse_push(&fields).map(RelayInstruction::ScriptMovement)
        }
        ["start-waypoints", rest @ ..] => Ok(RelayInstruction::StartWaypoints(
            super::loader::parse_waypoints(rest)?,
        )),
        ["phase-random", phases] => {
            super::loader::parse_phases(phases).map(RelayInstruction::ChoosePhase)
        }
        ["phase-range", min, max] => {
            let range = super::loader::parse_phase_range(min, max)?;
            Ok(RelayInstruction::ChoosePhase(
                (range.min_phase..=range.max_phase).collect(),
            ))
        }
        ["spell-list", ids] => Ok(RelayInstruction::SetSpellList(
            super::loader::parse_spell_lists(ids)?,
        )),
        ["add-aura", spell, permanent] => Ok(RelayInstruction::AddAura(
            super::loader::parse_script_aura(spell, permanent)?,
        )),
        ["interrupt-casts", spell] => Ok(RelayInstruction::InterruptCasts(parse_u32(spell)?)),
        ["interrupt-casts", spell, "delayed"] => {
            Ok(RelayInstruction::InterruptDelayedCasts(parse_u32(spell)?))
        }
        ["join-group" | "leave-group" | "load-creature", ..] => {
            GroupCommand::parse(&fields).map(RelayInstruction::CreatureGroup)
        }
        ["join-patrol", offset, angle] if *angle != "random" => Ok(RelayInstruction::JoinPatrol(
            super::loader::parse_follow(offset, angle)?,
        )),
        ["leave-patrol"] => Ok(RelayInstruction::LeavePatrol),
        ["follow", offset, angle] => Ok(RelayInstruction::Follow(super::loader::parse_follow(
            offset, angle,
        )?)),
        ["creature-control", rest @ ..] => Ok(RelayInstruction::CreatureControl(
            super::relay_control::RelayCreatureControl::parse(rest)?,
        )),
        ["talk-as", chat_type, ids] => Ok(RelayInstruction::TalkAs(RelayTalkOverride::parse(
            chat_type, ids,
        )?)),
        ["talk", ids] => Ok(RelayInstruction::Talk(RelayTalk::parse(ids)?)),
        ["set-variable", index, value] => Ok(RelayInstruction::SetVariable(
            crate::saved_variable::SavedVariable {
                variable_id: parse_u32(index)?,
                value: parse_u32(value)?,
            },
        )),
        ["map-event", fields @ ..] => Ok(RelayInstruction::MapEvent(
            super::loader::parse_map_event(fields)?,
        )),
        ["summon-object", fields @ ..] => Ok(RelayInstruction::SummonObject(
            crate::gameobject::script::ObjectSummon::parse(fields)?,
        )),
        ["custom-anim", id] => Ok(RelayInstruction::CustomAnimation(
            crate::gameobject::script::animation_id(id)?,
        )),
        ["follow-escort", enabled] => Ok(RelayInstruction::FollowEscort(parse_bool(enabled)?)),
        ["taxi-path", path] => Ok(RelayInstruction::TaxiPath(nonzero_u32(path, "taxi path")?)),
        ["set-fly", enabled] => Ok(RelayInstruction::SetFly(parse_bool(enabled)?)),
        ["set-pvp", enabled] => Ok(RelayInstruction::SetPvp(parse_bool(enabled)?)),
        ["meeting-stone", area] => Ok(RelayInstruction::MeetingStone(super::loader::nonzero_u32(
            area,
            "meeting stone area",
        )?)),
        ["remove-item" | "game-event" | "add-cooldown" | "remove-cooldown", ..] => {
            ScriptChange::parse(&fields).map(RelayInstruction::Change)
        }
        ["create-item", entry, count] => Ok(RelayInstruction::CreateItem(ScriptItem::parse(
            entry, count,
        )?)),
        ["play-sound", id, flags] => Ok(RelayInstruction::PlaySound(super::ScriptSound {
            sound_id: parse_u32(id)?,
            flags: parse_u32(flags)?,
        })),
        ["targeted-emote", id] => Ok(RelayInstruction::TargetedEmote(parse_u32(id)?)),
        ["emote", ids] => Ok(RelayInstruction::Emote(RelayEmote {
            emote_ids: ids.split('.').map(parse_u32).collect::<Result<_, _>>()?,
        })),
        ["evade", "0"] => Ok(RelayInstruction::Evade),
        ["move-home"] => Ok(RelayInstruction::MoveHome),
        ["chase", victim, offset, angle] => {
            super::loader::parse_chase(victim, offset, angle).map(RelayInstruction::Chase)
        }
        ["distance-from-target", yards, mana] => {
            super::loader::parse_distance(yards, mana).map(RelayInstruction::DistanceFromTarget)
        }
        ["move-point", movement, x, y, z, o] => Ok(RelayInstruction::MoveTo(RelayMoveTo::Point(
            RelayMovePoint {
                movement: parse_forced_movement(movement)?,
                x: parse_f32(x)?,
                y: parse_f32(y)?,
                z: parse_f32(z)?,
                orientation: parse_f32(o)?,
            },
        ))),
        ["face-orientation", orientation] => Ok(RelayInstruction::MoveTo(
            RelayMoveTo::FaceOrientation(RelayFaceOrientation {
                orientation: parse_f32(orientation)?,
            }),
        )),
        ["spawn-creature", fields @ ..] => Ok(RelayInstruction::SpawnCreature(
            RelaySpawnCreature::parse(fields)?,
        )),
        ["summon", fields @ ..] => Ok(RelayInstruction::Summon(RelaySummon::parse(fields)?)),
        ["move-inform", point, fields @ ..] => Ok(RelayInstruction::MoveInform(RelayMoveInform {
            point: parse_u32(point)?,
            movement: RelayMove::parse(fields)?,
        })),
        ["move", fields @ ..] => Ok(RelayInstruction::Move(RelayMove::parse(fields)?)),
        ["activate-object", "use"] => Ok(RelayInstruction::ActivateObject(RelayActivateObject)),
        ["cast-spell", spells, start] => Ok(RelayInstruction::CastSpell(RelayCastSpell {
            spell_ids: spells.split('.').map(parse_u32).collect::<Result<_, _>>()?,
            triggered: match *start {
                "direct" => false,
                "triggered" => true,
                value => return Err(format!("unknown relay spell start mode: {value}")),
            },
        })),
        ["despawn-source", delay, respawn] => Ok(RelayInstruction::DespawnAndReturn(
            super::model::ScriptDespawn {
                delay_ms: parse_u32(delay)?,
                respawn_secs: nonzero_u32(respawn, "respawn seconds")?,
            },
        )),
        ["despawn-source", delay] => Ok(RelayInstruction::DespawnSource(RelayDelay {
            delay_ms: parse_u32(delay)?,
        })),
        ["set-movement", "stationary", forced] => {
            Ok(RelayInstruction::SetMovement(RelaySetMovement {
                idle: RelayMovement::Stationary,
                forced: parse_forced_movement(forced)?,
            }))
        }
        ["set-movement", "random-current", radius, forced] => {
            Ok(RelayInstruction::SetMovement(RelaySetMovement {
                idle: RelayMovement::RandomAroundCurrent(RelayRandomMovement {
                    radius_yd: parse_u32(radius)?,
                }),
                forced: parse_forced_movement(forced)?,
            }))
        }
        ["set-movement", "random-home", radius, forced] => {
            Ok(RelayInstruction::SetMovement(RelaySetMovement {
                idle: RelayMovement::RandomAroundHome(RelayRandomMovement {
                    radius_yd: parse_u32(radius)?,
                }),
                forced: parse_forced_movement(forced)?,
            }))
        }
        ["set-movement", "patrol", path, forced] => {
            Ok(RelayInstruction::SetMovement(RelaySetMovement {
                idle: RelayMovement::Patrol(RelayPatrolMovement {
                    path_id: parse_u32(path)?,
                }),
                forced: parse_forced_movement(forced)?,
            }))
        }
        ["set-active", enabled] => Ok(RelayInstruction::SetActive(RelayEnabled {
            enabled: parse_bool(enabled)?,
        })),
        ["faction-until-home", faction] => Ok(RelayInstruction::FactionUntilHome(nonzero_u32(
            faction, "faction",
        )?)),
        ["restore-faction"] => Ok(RelayInstruction::RestoreFaction),
        ["set-faction", faction, restoration] => Ok(RelayInstruction::SetFaction(RelayFaction {
            faction_template: parse_u32(faction)?,
            restoration: match *restoration {
                "permanent" => RelayFactionRestoration::Permanent,
                "combat-stop-or-respawn" => RelayFactionRestoration::OnCombatStopOrRespawn,
                value => return Err(format!("unknown relay faction restoration: {value}")),
            },
        })),
        ["set-run", enabled] => Ok(RelayInstruction::SetRun(RelayEnabled {
            enabled: parse_bool(enabled)?,
        })),
        ["respawn-creature", even_alive] => {
            Ok(RelayInstruction::RespawnCreature(parse_bool(even_alive)?))
        }
        ["remove-object"] => Ok(RelayInstruction::RemoveObject),
        ["send-script-event", id, data] => Ok(RelayInstruction::SendScriptEvent(
            super::model::ScriptEventCondition {
                id: parse_u32(id)?,
                data: parse_u32(data)?,
            },
        )),
        ["combat-stop"] => Ok(RelayInstruction::CombatStop),
        ["assist-unit"] => Ok(RelayInstruction::AssistUnit),
        ["add-threat"] => Ok(RelayInstruction::AddThreat),
        ["attack-start"] => Ok(RelayInstruction::AttackStart),
        ["set-stand-state", state] => Ok(RelayInstruction::SetStandState(RelayStandState {
            stand_state: parse_u8(state)?,
        })),
        ["set-npc-flags", flags] => {
            use crate::creatures::presentation::NpcFlagsProjection::*;
            Ok(RelayInstruction::SetNpcFlags(match *flags {
                "0" => Clear,
                "1" => Gossip,
                "2" => QuestGiver,
                "3" => GossipAndQuest,
                _ => return Err(format!("invalid NPC flags {flags}")),
            }))
        }
        ["modify-npc-flags", flags, operation] => {
            Ok(RelayInstruction::ModifyNpcFlags(RelayFlagChange {
                flags: parse_u32(flags)?,
                operation: parse_flag_operation(operation)?,
            }))
        }
        ["pause-waypoints", paused] => Ok(RelayInstruction::PauseWaypoints(RelayEnabled {
            enabled: parse_bool(paused)?,
        })),
        ["send-ai-event", kind, radius] => Ok(RelayInstruction::SendAiEvent(RelayAiEvent {
            kind: parse_ai_event(kind)?,
            radius_yd: parse_u32(radius)?,
        })),
        ["turn-to-target"] => Ok(RelayInstruction::TurnToTarget),
        ["set-facing", "target"] => Ok(RelayInstruction::SetFacing(RelayFacing::Target)),
        ["set-facing", "reset"] => Ok(RelayInstruction::SetFacing(RelayFacing::Reset)),
        ["move-dynamic", minimum, maximum, fixed, movement, arrival_relay] => {
            Ok(RelayInstruction::MoveDynamic(RelayDynamicMove {
                minimum_distance_yd: parse_u32(minimum)?,
                maximum_distance_yd: parse_u32(maximum)?,
                fixed_distance_yd: parse_u32(fixed)?,
                movement: parse_forced_movement(movement)?,
                arrival_relay_id: parse_u32(arrival_relay)?,
            }))
        }
        ["despawn-gameobject", delay] => Ok(RelayInstruction::DespawnGameObject(RelayDelay {
            delay_ms: parse_u32(delay)?,
        })),
        ["set-equipment", reset, main, off, ranged] => Ok(RelayInstruction::SetEquipment(
            RelayEquipment::parse(reset, main, off, ranged)?,
        )),
        ["script-display", action, mode, id] => Ok(RelayInstruction::ScriptDisplay(
            super::loader::parse_script_display(action, mode, id)?,
        )),
        ["update-creature-template", entry] => Ok(RelayInstruction::UpdateCreatureTemplate(
            RelayTemplateUpdate {
                entry: entry
                    .parse::<u32>()
                    .ok()
                    .filter(|entry| *entry != 0)
                    .ok_or_else(|| format!("invalid relay creature template: {entry}"))?,
            },
        )),
        ["modify-unit-flags", flags, operation] => {
            Ok(RelayInstruction::ModifyUnitFlags(RelayFlagChange {
                flags: parse_u32(flags)?,
                operation: parse_flag_operation(operation)?,
            }))
        }
        ["set-gossip-menu", menu] => Ok(RelayInstruction::SetGossipMenu(RelayGossipMenu {
            menu_id: parse_u32(menu)?,
        })),
        ["set-world-state", id, value] => Ok(RelayInstruction::SetWorldState(RelayWorldState {
            world_state_id: parse_i32(id)?,
            value: parse_i32(value)?,
        })),
        ["cast-options", spell, triggered, interrupt, absent, casting, forced] => {
            let cast = if parse_bool(forced)? {
                RelayInstruction::ForcedCastWithOptions
            } else {
                RelayInstruction::CastWithOptions
            };
            Ok(cast(super::CastInstruction {
                spell_id: parse_u32(spell)?,
                target: super::InstructionTarget::ProvidedTarget,
                interrupt_previous: parse_bool(interrupt)?,
                start_mode: if parse_bool(triggered)? {
                    super::SpellStartMode::Triggered
                } else {
                    super::SpellStartMode::Direct
                },
                caster_role: super::SpellCasterRole::Actor,
                target_role: super::SpellTargetRole::Selected,
                aura_absent: parse_bool(absent)?,
                character_only: false,
                target_must_be_casting: parse_bool(casting)?,
                main_spell: false,
                distance_after_start: false,
            }))
        }
        ["failure-policy", "continue"] => Ok(RelayInstruction::SetFailurePolicy(
            RelayFailurePolicy::Continue,
        )),
        ["failure-policy", "abort"] => Ok(RelayInstruction::SetFailurePolicy(
            RelayFailurePolicy::Abort,
        )),
        ["start-for-all", id, kind, entry, radius] => Ok(RelayInstruction::StartForAll(
            StartForAll::parse(id, kind, entry, radius)?,
        )),
        ["start-choices", ids] => Ok(RelayInstruction::StartChoices(RelayChoices {
            relay_ids: ids.split('.').map(parse_u32).collect::<Result<_, _>>()?,
        })),
        ["start-relay", relay] => Ok(RelayInstruction::StartRelay(RelayStart {
            relay_id: parse_u32(relay)?,
        })),
        _ => parse_world_instruction(&fields)
            .unwrap_or_else(|| Err(format!("unknown relay instruction: {encoded}"))),
    }
}

/// World object commands and condition checks.
fn parse_world_instruction(fields: &[&str]) -> Option<Result<RelayInstruction, String>> {
    let timer = |guid: &str, secs: &str| -> Result<RelayObjectTimer, String> {
        Ok(RelayObjectTimer {
            gameobject_guid: parse_u64(guid)?,
            secs: parse_u32(secs)?,
        })
    };
    Some(match fields {
        ["set-go-flags" | "modify-go-flags" | "set-go-state" | "despawn-go" | "load-gameobject", ..] => {
            GameObjectCommand::parse(fields).map(RelayInstruction::GameObject)
        }
        ["respawn-gameobject", guid, secs] => {
            timer(guid, secs).map(RelayInstruction::RespawnGameObject)
        }
        ["notify-encounter", "zul-gurub-death-time", "record-time"] => {
            Ok(RelayInstruction::RecordThekalDeathTime)
        }
        ["notify-encounter", "shadowfang-keep-courtyard", "complete"] => {
            Ok(RelayInstruction::ShadowfangCourtyard)
        }
        ["notify-encounter", "shadowfang-keep-intro", "complete"] => {
            Ok(RelayInstruction::ShadowfangIntro)
        }
        ["notify-encounter", "dire-maul-gordok-tribute", "complete"] => {
            Ok(RelayInstruction::CompleteGordokTribute)
        }
        ["notify-encounter", "scarlet-monastery-mograine", "mograine-revived"] => {
            Ok(RelayInstruction::MograineRevived)
        }
        ["notify-encounter", "uldaman-stone-keepers", "begin"] => {
            Ok(RelayInstruction::UldamanAltar(UldamanAltar::StoneKeepers))
        }
        ["notify-encounter", "uldaman-archaedas", "begin"] => {
            Ok(RelayInstruction::UldamanAltar(UldamanAltar::Archaedas))
        }
        ["notify-encounter", "blackrock-depths-tomb-of-seven", "begin"] => {
            Ok(RelayInstruction::BeginTombOfSeven)
        }
        ["close-door", guid, secs] => timer(guid, secs).map(RelayInstruction::CloseDoor),
        ["reset-door-or-button"] => Ok(RelayInstruction::ResetDoorOrButton),
        ["open-door", guid, secs] => timer(guid, secs).map(RelayInstruction::OpenDoor),
        ["terminate-condition", condition, quest, flags] => {
            super::loader::parse_termination(condition, quest, flags)
                .map(RelayInstruction::TerminateCondition)
        }
        ["require-initial", condition] => parse_u32(condition)
            .map(|condition_id| RelayInstruction::RequireInitial(RelayCondition { condition_id })),
        ["skip-unless", condition] => parse_u32(condition)
            .map(|condition_id| RelayInstruction::SkipUnless(RelayCondition { condition_id })),
        _ => return None,
    })
}

fn step_key(step: &RelayStep) -> (u32, u32, u32) {
    (step.offset_ms, step.command_priority, step.source_order)
}

fn encoded_definition_version(relay: &str, concurrency: &str, lifetime: &str, steps: &str) -> u64 {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"lyracore-relay-definition-v1");
    hasher.update(format!("{relay}@{concurrency}@{lifetime}@{steps}").as_bytes());
    u64::from_le_bytes(hasher.finalize().as_bytes()[..8].try_into().unwrap())
}

fn encoded_catalogue_version(definitions: &[RelayDefinition]) -> u64 {
    let mut versions = definitions
        .iter()
        .map(|definition| (definition.relay_id, definition.version))
        .collect::<Vec<_>>();
    versions.sort_unstable();
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"lyracore-relay-catalogue-v1");
    for (relay_id, version) in versions {
        hasher.update(&relay_id.to_le_bytes());
        hasher.update(&version.to_le_bytes());
    }
    u64::from_le_bytes(hasher.finalize().as_bytes()[..8].try_into().unwrap())
}

fn definition_matches_catalogue(
    definition: &RelayDefinition,
    pinned_catalogue_version: Option<u64>,
) -> bool {
    pinned_catalogue_version
        .map(|version| definition.catalogue_version == version)
        .unwrap_or(definition.current)
}

fn definition_is_retained(
    definition: &RelayDefinition,
    active_catalogues: &std::collections::HashSet<u64>,
) -> bool {
    definition.current || active_catalogues.contains(&definition.catalogue_version)
}

#[derive(Debug, Eq, PartialEq)]
enum RelayStartDisposition {
    Start,
    Existing(u64),
    Replace(Vec<u64>),
}

fn start_disposition(
    concurrency: RelayConcurrency,
    mut matching_run_ids: Vec<u64>,
) -> RelayStartDisposition {
    matching_run_ids.sort_unstable();
    match (concurrency, matching_run_ids.as_slice()) {
        (RelayConcurrency::IgnoreIfRunning, [first, ..]) => RelayStartDisposition::Existing(*first),
        (RelayConcurrency::Replace, _) => RelayStartDisposition::Replace(matching_run_ids),
        _ => RelayStartDisposition::Start,
    }
}

fn termination_matches(when: RelayTerminateWhen, subject_present: bool) -> bool {
    match when {
        RelayTerminateWhen::Present => subject_present,
        RelayTerminateWhen::Missing => !subject_present,
    }
}

fn source_lifetime_ends(lifetime: RelayLifetime) -> bool {
    lifetime == RelayLifetime::SourceCreature
}

pub(crate) fn start_imported_relay(
    ctx: &ReducerContext,
    relay_id: u32,
    source_guid: u64,
    selected_guid: u64,
    random_state: u64,
    catalogue_version: u64,
) -> Result<u64, String> {
    start_relay(
        ctx,
        relay_id,
        source_guid,
        selected_guid,
        random_state,
        0,
        Some(catalogue_version),
    )
}

/// Queues a current script only when its table admits this source.
pub(crate) fn start_script(
    ctx: &ReducerContext,
    table: lyracore_shared::eventai::ScriptTable,
    script_id: u32,
    source_guid: u64,
    target_guid: u64,
) {
    let Some(relay_id) = table.relay_id(script_id) else {
        return;
    };
    crate::creatures::patrol_sleep::awake_unit(ctx, source_guid);
    let source_starts = ctx
        .db
        .game_world_entity()
        .guid()
        .find(source_guid)
        .is_some_and(|source| !source.is_player() || table.character_is_source())
        || (matches!(
            table,
            lyracore_shared::eventai::ScriptTable::Generic
                | lyracore_shared::eventai::ScriptTable::Gossip
                | lyracore_shared::eventai::ScriptTable::QuestStart
                | lyracore_shared::eventai::ScriptTable::QuestEnd
        ) && ctx
            .db
            .game_gameobject()
            .guid()
            .find(source_guid)
            .is_some_and(|object| !object.despawned));
    if !source_starts
        || !ctx
            .db
            .game_creature_ai_relay_definition()
            .by_relay()
            .filter(&relay_id)
            .any(|definition| definition.current)
    {
        return;
    }
    if let Err(error) = queue_script(ctx, relay_id, source_guid, target_guid, None, None) {
        spacetimedb::log::error!(
            "{} script {script_id} from {source_guid} for {target_guid} did not start: {error}",
            table.source_table()
        );
    }
}

pub(crate) fn queue_map_callback(
    ctx: &ReducerContext,
    scope: (u32, u64),
    script_id: u32,
    source: u64,
    target: u64,
) {
    let Some(relay_id) = lyracore_shared::eventai::ScriptTable::Generic.relay_id(script_id) else {
        return;
    };
    if let Err(error) = queue_script(ctx, relay_id, source, target, None, Some(scope)) {
        spacetimedb::log::error!("map event callback {script_id} did not start: {error}");
    }
}

// vmangos Map::ScriptsStart queues independent runs for the next map update.
fn queue_script(
    ctx: &ReducerContext,
    relay_id: u32,
    source_guid: u64,
    target_guid: u64,
    catalogue_version: Option<u64>,
    scope: Option<(u32, u64)>,
) -> Result<(), String> {
    if let OpenedRun::New(run_id) = open_run(
        ctx,
        relay_id,
        (source_guid, target_guid),
        scope,
        ctx.random(),
        0,
        catalogue_version,
    )? {
        schedule_run(ctx, run_id, crate::time::now_ms(ctx));
    }
    Ok(())
}

pub(crate) fn current_catalogue_version(ctx: &ReducerContext) -> Option<u64> {
    let definitions = ctx.db.game_creature_ai_relay_definition();
    let mut versions = definitions
        .iter()
        .filter(|definition| definition.current)
        .map(|definition| definition.catalogue_version);
    let version = versions.next()?;
    versions
        .all(|candidate| candidate == version)
        .then_some(version)
}

pub(crate) fn catalogue_contains(
    ctx: &ReducerContext,
    catalogue_version: u64,
    relay_id: u32,
) -> bool {
    ctx.db
        .game_creature_ai_relay_definition()
        .by_relay()
        .filter(&relay_id)
        .any(|definition| definition.catalogue_version == catalogue_version)
}

fn start_relay(
    ctx: &ReducerContext,
    relay_id: u32,
    source_guid: u64,
    selected_guid: u64,
    random_state: u64,
    parent_run_id: u64,
    pinned_catalogue_version: Option<u64>,
) -> Result<u64, String> {
    let run_id = match open_run(
        ctx,
        relay_id,
        (source_guid, selected_guid),
        None,
        random_state,
        parent_run_id,
        pinned_catalogue_version,
    )? {
        OpenedRun::New(run_id) => run_id,
        OpenedRun::Running(run_id) => return Ok(run_id),
    };
    if let Err(error) = advance_run(ctx, run_id) {
        cancel_run_tree(ctx, run_id);
        if let Some(version) = pinned_catalogue_version {
            reap_after_use(ctx, [(relay_id, version)]);
        }
        return Err(error);
    }
    Ok(run_id)
}

enum OpenedRun {
    New(u64),
    /// The run an ignore-if-running definition keeps in place of a new one.
    Running(u64),
}

/// Inserts a Relay Run at its first step; the caller advances or schedules it.
fn open_run(
    ctx: &ReducerContext,
    relay_id: u32,
    (source_guid, selected_guid): (u64, u64),
    scope: Option<(u32, u64)>,
    random_state: u64,
    parent_run_id: u64,
    pinned_catalogue_version: Option<u64>,
) -> Result<OpenedRun, String> {
    let definition = ctx
        .db
        .game_creature_ai_relay_definition()
        .by_relay()
        .filter(&relay_id)
        .find(|row| definition_matches_catalogue(row, pinned_catalogue_version))
        .ok_or_else(|| format!("relay definition {relay_id} is missing"))?;
    let (map_id, instance_id) = scope
        .or_else(|| script_unit(ctx, source_guid).map(|source| (source.map_id, source.instance_id)))
        .or_else(|| {
            ctx.db
                .game_gameobject()
                .guid()
                .find(source_guid)
                .filter(|object| !object.despawned)
                .map(|object| (object.map_id, object.instance_id))
        })
        .ok_or_else(|| format!("relay source {source_guid} is missing"))?;
    let matching = ctx
        .db
        .game_creature_ai_relay_run()
        .by_source()
        .filter(&source_guid)
        .filter(|run| {
            run.relay_id == relay_id && (run.map_id, run.instance_id) == (map_id, instance_id)
        })
        .collect::<Vec<_>>();
    let mut replaced = Vec::new();
    let matching_ids = matching.iter().map(|run| run.id).collect();
    match start_disposition(definition.concurrency, matching_ids) {
        RelayStartDisposition::Start => {}
        RelayStartDisposition::Existing(run_id) => return Ok(OpenedRun::Running(run_id)),
        RelayStartDisposition::Replace(run_ids) => {
            for run_id in run_ids {
                cancel_run_tree(ctx, run_id);
            }
            replaced = matching.iter().map(RelayRun::catalogue_use).collect();
        }
    }
    let run = ctx.db.game_creature_ai_relay_run().insert(RelayRun {
        id: 0,
        relay_id,
        definition_id: definition.id,
        definition_version: definition.version,
        catalogue_version: definition.catalogue_version,
        next_step: 0,
        started_at: crate::time::now(ctx),
        due_at: crate::time::now(ctx),
        map_id,
        instance_id,
        source_guid,
        selected_guid,
        saved_random_state: random_state,
        concurrency: definition.concurrency,
        lifetime: definition.lifetime,
        parent_run_id,
        source_life_seq: crate::creatures::current_life_seq(ctx, source_guid),
        failure_policy: None,
    });
    // Only now does the new run hold the catalogue that it may share with a replaced one.
    reap_after_use(ctx, replaced);
    Ok(OpenedRun::New(run.id))
}

fn advance_run(ctx: &ReducerContext, run_id: u64) -> Result<(), String> {
    crate::native::quest::during_script(ctx, || run_due_steps(ctx, run_id))
}

fn run_due_steps(ctx: &ReducerContext, run_id: u64) -> Result<(), String> {
    let runs = ctx.db.game_creature_ai_relay_run();
    let Some(mut run) = runs.id().find(run_id) else {
        return Ok(());
    };
    // Map::FindScriptInitialTargets resolves the original guid again on each step.
    // A recycled summon sequence, unlike a static respawn, denotes a different object.
    if run.source_life_seq != crate::creatures::current_life_seq(ctx, run.source_guid)
        && !static_source(ctx, run.source_guid)
    {
        cancel_run_tree(ctx, run_id);
        reap_after_use(ctx, [run.catalogue_use()]);
        return Ok(());
    }
    let definition = ctx
        .db
        .game_creature_ai_relay_definition()
        .id()
        .find(run.definition_id)
        .filter(|row| row.version == run.definition_version)
        .ok_or_else(|| {
            format!(
                "relay run {run_id} lost definition version {}",
                run.definition_version
            )
        })?;
    let now_ms = crate::time::now_ms(ctx);
    let start_ms = run.started_at.to_micros_since_unix_epoch().max(0) as u64 / 1000;
    let steps = definition.execution_steps()?;
    while let Some(step) = steps.get(run.next_step as usize) {
        // Map::ScriptsStart adds SQL delays to whole game seconds. Preserve
        // millisecond precision for custom steps with a fractional delay.
        let base = if step.offset_ms.is_multiple_of(1000) {
            start_ms / 1000 * 1000
        } else {
            start_ms
        };
        let due_ms = base.saturating_add(u64::from(step.offset_ms));
        if due_ms > now_ms {
            run.due_at = Timestamp::from_micros_since_unix_epoch(
                i64::try_from(due_ms.saturating_mul(1000)).unwrap_or(i64::MAX),
            );
            runs.id().update(run);
            schedule_run(ctx, run_id, due_ms);
            return Ok(());
        }
        run.next_step += 1;
        runs.id().update(run);
        let outcome = (|| -> Result<(), String> {
            match &step.instruction {
                RelayInstruction::SetFailurePolicy(policy) => {
                    let mut fresh = runs
                        .id()
                        .find(run_id)
                        .ok_or_else(|| format!("relay run {run_id} disappeared"))?;
                    fresh.failure_policy = Some(*policy);
                    runs.id().update(fresh);
                    Ok(())
                }
                RelayInstruction::TerminateCondition(stop) => {
                    let fresh = runs
                        .id()
                        .find(run_id)
                        .ok_or_else(|| format!("relay run {run_id} disappeared"))?;
                    let (source, target, holds) =
                        check_condition(ctx, &fresh, step.participants, stop.condition_id)?;
                    if !stop.matches(holds) {
                        return Ok(());
                    }
                    if stop.fail_quest != 0 {
                        // Command 32 prefers the source player, unlike ordinary quest credit.
                        if let Some(player) = [source, target]
                            .into_iter()
                            .filter_map(|guid| ctx.db.game_world_entity().guid().find(guid))
                            .find(crate::WorldEntity::is_player)
                        {
                            crate::quest::fail_script_group(ctx, player.guid, stop.fail_quest);
                        }
                    }
                    abort_script_runs(ctx, &fresh);
                    Ok(())
                }
                RelayInstruction::SkipUnless(guard) => {
                    skip_unless(ctx, run_id, step.participants, guard.condition_id, false)
                }
                RelayInstruction::RequireInitial(guard) => {
                    skip_unless(ctx, run_id, step.participants, guard.condition_id, true)
                }
                RelayInstruction::TerminateInvocation(terminate) => {
                    let fresh = runs
                        .id()
                        .find(run_id)
                        .ok_or_else(|| format!("relay run {run_id} disappeared"))?;
                    let present = subject_present(ctx, &fresh, terminate.subject);
                    let terminate_now = termination_matches(terminate.when, present);
                    if terminate_now {
                        cancel_run_tree(ctx, run_id);
                        reap_after_use(ctx, [fresh.catalogue_use()]);
                    }
                    Ok(())
                }
                RelayInstruction::StartRelay(_) | RelayInstruction::StartChoices(_) => {
                    let mut fresh = runs
                        .id()
                        .find(run_id)
                        .ok_or_else(|| format!("relay run {run_id} disappeared"))?;
                    let relay_id = match &step.instruction {
                        RelayInstruction::StartRelay(start) => start.relay_id,
                        RelayInstruction::StartChoices(choices) => {
                            choose(&choices.relay_ids, &mut fresh.saved_random_state)
                        }
                        _ => unreachable!(),
                    };
                    if relay_id == 0 {
                        runs.id().update(fresh);
                        return Err("script choice has no selected script".into());
                    }
                    let participants = resolve_participants(ctx, &fresh, step.participants)?;
                    let [(nested_source, nested_target)] = participants.as_slice() else {
                        return Err(format!(
                            "relay run {run_id} nested step {} needs one source and one target",
                            step.source_order
                        ));
                    };
                    let (child_state, parent_state) = next_random(fresh.saved_random_state);
                    fresh.saved_random_state = parent_state;
                    let catalogue_version = fresh.catalogue_version;
                    runs.id().update(fresh);
                    start_relay(
                        ctx,
                        relay_id,
                        *nested_source,
                        *nested_target,
                        child_state,
                        run_id,
                        Some(catalogue_version),
                    )
                    .map(|_| ())
                }
                instruction => {
                    let mut fresh = runs
                        .id()
                        .find(run_id)
                        .ok_or_else(|| format!("relay run {run_id} disappeared"))?;
                    let outcome = apply_leaf(ctx, &mut fresh, step.participants, instruction);
                    if runs.id().find(run_id).is_some() {
                        runs.id().update(fresh);
                    }
                    outcome
                }
            }
        })();
        if let Err(error) = outcome {
            match runs.id().find(run_id) {
                Some(failed) if failed.failure_policy == Some(RelayFailurePolicy::Continue) => {}
                Some(failed) if failed.failure_policy == Some(RelayFailurePolicy::Abort) => {
                    abort_script_runs(ctx, &failed);
                    return Ok(());
                }
                _ => {
                    cancel_run_tree(ctx, run_id);
                    return Err(format!(
                        "relay run {run_id} failed at source step {}: {error}",
                        step.source_order
                    ));
                }
            }
        }
        let Some(fresh) = runs.id().find(run_id) else {
            return Ok(());
        };
        run = fresh;
    }
    remove_run(ctx, run_id);
    reap_after_use(ctx, [run.catalogue_use()]);
    Ok(())
}

// vMaNGOS d9173eca Map::FindScriptInitialTargets checks both original GUIDs,
// even when FindScriptFinalTargets will replace one. Empty GUIDs are allowed.
fn initial_present(source: u64, selected: u64, mut present: impl FnMut(u64) -> bool) -> bool {
    [source, selected]
        .into_iter()
        .all(|guid| guid == 0 || present(guid))
}

/// Steps the run past its next step when `condition_id` fails for the step's resolved source and
/// target, and fails the step too when the run aborts on failure, as vmangos
/// `Map::ScriptsProcess` treats a failed condition like a failed command.
fn skip_unless(
    ctx: &ReducerContext,
    run_id: u64,
    participants: RelayParticipants,
    condition_id: u32,
    require_initial: bool,
) -> Result<(), String> {
    let runs = ctx.db.game_creature_ai_relay_run();
    let mut run = runs
        .id()
        .find(run_id)
        .ok_or_else(|| format!("relay run {run_id} disappeared"))?;
    // Use the guarded command's cursor for its random lookup. Only persist the skip on failure.
    run.next_step += 1;
    let result = if require_initial
        && !initial_present(run.source_guid, run.selected_guid, |guid| {
            live_participant_in_run(ctx, &run, guid).is_ok()
        }) {
        Err("initial script participant disappeared".to_owned())
    } else if require_initial && condition_id == 0 {
        return Ok(());
    } else {
        check_condition(ctx, &run, participants, condition_id).map(|(_, _, holds)| holds)
    };
    if matches!(result, Ok(true)) {
        return Ok(());
    }
    let aborts = run.failure_policy == Some(RelayFailurePolicy::Abort);
    runs.id().update(run);
    result?;
    if aborts {
        return Err(format!("condition {condition_id} failed"));
    }
    Ok(())
}

fn check_condition(
    ctx: &ReducerContext,
    run: &RelayRun,
    participants: RelayParticipants,
    condition_id: u32,
) -> Result<(u64, u64, bool), String> {
    let run_id = run.id;
    let pairs = resolve_participants(ctx, run, participants)?;
    let [(source, target)] = pairs.as_slice() else {
        return Err(format!(
            "relay run {run_id} guard needs one source and one target"
        ));
    };
    let (source, target) = (*source, *target);
    let party = |guid: u64| {
        if ctx.db.game_gameobject().guid().find(guid).is_some() {
            crate::condition::Party::Object(guid)
        } else {
            crate::condition::Party::Unit(guid)
        }
    };
    let mut check = crate::condition::Check::new(ctx).source(party(source));
    if target != 0 {
        check = check.target(party(target));
    }
    Ok((source, target, check.holds(condition_id)))
}

fn apply_leaf(
    ctx: &ReducerContext,
    run: &mut RelayRun,
    participants: RelayParticipants,
    instruction: &RelayInstruction,
) -> Result<(), String> {
    if let RelayInstruction::StartForAll(start) = instruction {
        if start.is_zone() {
            let pairs = resolve_zone_participants(participants, |subject| {
                resolve_subject(ctx, run, subject)
            })?;
            for (_, target) in pairs {
                start.queue_zone(
                    ctx,
                    (run.map_id, run.instance_id),
                    target,
                    run.catalogue_version,
                )?;
            }
            return Ok(());
        }
    }
    // Map-only commands can outlive both original participants. Explicit
    // searches and swaps still go through normal participant resolution.
    if participants.source == RelaySubject::Source
        && participants.target == RelaySubject::OptionalSelected
    {
        match instruction {
            RelayInstruction::InstanceWrite(write) if write.encounter_map().is_some() => {
                return write.apply(ctx, run.map_id, run.instance_id, 0);
            }
            RelayInstruction::CreatureGroup(command @ GroupCommand::Load(_)) => {
                return command.apply(ctx, run, 0, 0);
            }
            _ => {}
        }
    }
    // A named spawn need not have a WorldEntity between decay and respawn.
    // Command 71 ignores the final target. In 17951 that target has just respawned.
    if let (RelayInstruction::RespawnCreature(even_alive), RelaySubject::CreatureGuid(guid)) =
        (instruction, participants.source)
    {
        return super::mobility::respawn(ctx, run.map_id, run.instance_id, guid, *even_alive);
    }
    // Respawn alone may name a hidden placement via either participant.
    // Keep ordinary searches live-only, including nearby object searches.
    let pairs = match instruction {
        RelayInstruction::RespawnGameObject(timer)
        | RelayInstruction::GameObject(GameObjectCommand::Respawn(timer))
            if timer.gameobject_guid == 0 =>
        {
            resolve_pair(participants, |subject| {
                let guid = match subject {
                    RelaySubject::GameObjectGuid(spawn) => {
                        crate::gameobject::spawn_in(ctx, spawn, run.instance_id)
                    }
                    RelaySubject::Source => run.source_guid,
                    RelaySubject::Selected | RelaySubject::OptionalSelected => run.selected_guid,
                    _ => return resolve_subject(ctx, run, subject),
                };
                if crate::gameobject::is_gameobject_guid(guid)
                    && ctx
                        .db
                        .game_gameobject()
                        .guid()
                        .find(guid)
                        .is_some_and(|go| {
                            go.map_id == run.map_id && go.instance_id == run.instance_id
                        })
                {
                    Ok(vec![guid])
                } else {
                    resolve_subject(ctx, run, subject)
                }
            })
        }
        _ => resolve_leaf_participants(participants, instruction, |subject| {
            resolve_subject(ctx, run, subject)
        }),
    }?;
    for (guid, target_guid) in pairs {
        apply_leaf_for_pair(ctx, run, guid, target_guid, instruction)?;
    }
    Ok(())
}

fn resolve_leaf_participants(
    participants: RelayParticipants,
    instruction: &RelayInstruction,
    resolve: impl Fn(RelaySubject) -> Result<Vec<u64>, String>,
) -> Result<Vec<(u64, u64)>, String> {
    // FindScriptInitialTargets allows null originals unless the preceding RequireInitial failed.
    let allow_missing_actor = matches!(
        instruction,
        RelayInstruction::CustomAnimation(_)
            | RelayInstruction::GameObject(
                GameObjectCommand::SetState(_)
                    | GameObjectCommand::Despawn(_)
                    | GameObjectCommand::Load(_)
            )
            | RelayInstruction::MapEvent(_)
            | RelayInstruction::CreateItem(_)
            | RelayInstruction::MeetingStone(_)
            | RelayInstruction::TaxiPath(_)
            | RelayInstruction::SetPvp(_)
            | RelayInstruction::CreatureControl(
                super::relay_control::RelayCreatureControl::FailQuest(_)
            )
    );
    resolve_pair(participants, |subject| {
        // After a swap, the original source can be the nullable target, just
        // like OptionalSelected before a swap. Explicit lookups must succeed.
        let nullable = match subject {
            RelaySubject::Source => allow_missing_actor || subject != participants.source,
            RelaySubject::Selected => allow_missing_actor,
            _ => false,
        };
        match resolve(subject) {
            Err(_) if nullable => Ok(vec![0]),
            result => result,
        }
    })
}

fn talk_pair(source: u64, target: u64, player: impl Fn(u64) -> bool) -> Option<(u64, u64)> {
    match (player(source), player(target)) {
        (true, false) if target != 0 => Some((source, target)),
        (false, true) if source != 0 => Some((target, source)),
        _ => None,
    }
}

#[allow(clippy::too_many_lines)]
fn apply_leaf_for_pair(
    ctx: &ReducerContext,
    run: &mut RelayRun,
    guid: u64,
    target_guid: u64,
    instruction: &RelayInstruction,
) -> Result<(), String> {
    use super::relay_control::RelayCreatureControl;
    // vMaNGOS d9173eca ScriptCommand_MoveTo, Movement and AttackStart require a
    // creature even if the spell that started the event accepts any unit.
    if matches!(
        instruction,
        RelayInstruction::Move(_)
            | RelayInstruction::MoveInform(_)
            | RelayInstruction::StartWaypoints(_)
            | RelayInstruction::AttackStart
            | RelayInstruction::ModifyNpcFlags(_)
    ) && live_unit_in_run(ctx, run, guid)?.is_player()
    {
        return Err("script command requires a creature source".into());
    }
    let player = || {
        [target_guid, guid]
            .into_iter()
            .filter_map(|id| live_unit_in_run(ctx, run, id).ok())
            .find(crate::WorldEntity::is_player)
            .ok_or("relay requires a player target or source")
    };
    match instruction {
        RelayInstruction::HealthFloorPercent(percent) => {
            // d9173eca ScriptCommand_Invincibility snapshots maximum health when
            // the command executes (Calvin Montague, quest 590).
            let creature = live_unit_in_run(ctx, run, guid)?;
            let threshold = (u64::from(creature.max_health) * u64::from(*percent) / 100) as u32;
            let revision = crate::creatures::current_definition_revision(ctx, guid);
            crate::combat::damage::set_damage_threshold(ctx, guid, revision.value, threshold)
                .then_some(())
                .ok_or_else(|| "health floor requires a living creature".into())
        }
        RelayInstruction::InstanceWrite(write) => {
            write.apply(ctx, run.map_id, run.instance_id, guid)
        }
        RelayInstruction::Talk(talk) | RelayInstruction::TalkAs(RelayTalkOverride { talk, .. }) => {
            if talk.broadcast_ids.is_empty() {
                return Err("relay talk has no broadcast text".to_string());
            }
            let id = choose(&talk.broadcast_ids, &mut run.saved_random_state);
            let line = ctx
                .db
                .game_creature_ai_broadcast_text()
                .id()
                .find(id)
                .ok_or_else(|| format!("relay broadcast text {id} is missing"))?;
            let chat_type = match instruction {
                RelayInstruction::TalkAs(overridden) => overridden.chat_type,
                _ => line.chat_type,
            };
            // d9173eca ScriptCommand_Talk takes a WorldObject speaker and a nullable Unit target.
            let target_guid = if crate::gameobject::is_gameobject_guid(target_guid) {
                0
            } else {
                target_guid
            };
            if crate::gameobject::is_gameobject_guid(guid) {
                let object = live_gameobject_in_run(ctx, run, guid)?;
                return crate::chat::object_broadcast(ctx, &object, target_guid, chat_type, &line);
            }
            let speaker = || script_unit_in_run(ctx, run, guid);
            let mut source = speaker()?;
            let gender = crate::creatures::catalogue::display_gender(ctx, source.display_id);
            let message = line.text_for_gender(gender).to_owned();
            crate::native::chat::creature_sound(ctx, guid, line.sound_id, chat_type);
            if line.emote_id_1 != 0 && ctx.db.game_world_entity().guid().find(guid).is_some() {
                let _ = crate::creatures::rest::play_emote(ctx, source, line.emote_id_1, 0);
                // A state emote can update the same entity that zone chat writes.
                source = speaker()?;
            }
            // ScriptCommand_Talk passes ToUnit(target), including for a spell focus.
            let listener = if crate::gameobject::is_gameobject_guid(target_guid) {
                0
            } else {
                target_guid
            };
            crate::chat::apply_broadcast_to(
                ctx,
                source,
                listener,
                chat_type,
                line.language_id,
                message,
                Some(id),
            )
        }
        RelayInstruction::SetVariable(variable) => {
            variable.save(ctx);
            Ok(())
        }
        RelayInstruction::SummonObject(summon) => summon.place(ctx, guid),
        RelayInstruction::CustomAnimation(id) => {
            crate::gameobject::script::animate(ctx, guid, target_guid, *id)
        }
        RelayInstruction::MapEvent(event) => event
            .execute_on_map(ctx, (run.map_id, run.instance_id), guid, target_guid)
            .then_some(())
            .ok_or_else(|| {
                format!(
                    "map event {} refused command {}",
                    event.event_id, event.command
                )
            }),
        RelayInstruction::TaxiPath(path) => crate::taxi::script_flight(ctx, player()?.guid, *path)
            .then_some(())
            .ok_or_else(|| format!("script taxi path {path} unavailable")),
        RelayInstruction::SetFly(enabled) => {
            let mut unit = live_unit_in_run(ctx, run, guid)?;
            crate::creatures::presentation::set_fly(&mut unit, *enabled);
            unit.update(ctx);
            Ok(())
        }
        RelayInstruction::SetPvp(enabled) => {
            crate::pvp::script_flag(ctx, player()?, *enabled);
            Ok(())
        }
        RelayInstruction::Change(change) => {
            let recipient = if matches!(change, ScriptChange::RemoveItem(_)) {
                player()?.guid
            } else {
                guid
            };
            change.apply(ctx, recipient)
        }
        RelayInstruction::CreateItem(_) | RelayInstruction::MeetingStone(_) => {
            let player = player()?.guid;
            if let RelayInstruction::CreateItem(item) = instruction {
                item.store(ctx, player);
            } else if let RelayInstruction::MeetingStone(area) = instruction {
                crate::native::meeting_stone::script_join(ctx, player, *area);
            }
            Ok(())
        }
        RelayInstruction::PlaySound(sound) => {
            let playback = sound
                .playback(|| {
                    ctx.db
                        .game_world_entity()
                        .guid()
                        .find(target_guid)
                        .filter(|target| target.is_player())
                        .map(|target| target.guid)
                })
                .ok_or_else(|| {
                    format!("relay sound requires a player target, got {target_guid}")
                })?;
            crate::native::chat::script_sound(ctx, guid, sound.sound_id, playback)
                .then_some(())
                .ok_or_else(|| format!("relay could not play sound from source {guid}"))
        }
        RelayInstruction::TargetedEmote(id) => {
            super::targeted_emote::start(ctx, guid, *id, target_guid)
                .then_some(())
                .ok_or_else(|| format!("relay creature {guid} refused targeted emote {id}"))
        }
        RelayInstruction::Emote(emote) => {
            let emote_id = choose(&emote.emote_ids, &mut run.saved_random_state);
            let source = ctx
                .db
                .game_world_entity()
                .guid()
                .find(guid)
                .ok_or_else(|| format!("relay emote subject {guid} is missing"))?;
            Ok(crate::creatures::rest::play_emote(
                ctx,
                source,
                emote_id,
                target_guid,
            )?)
        }
        RelayInstruction::Chase(_) | RelayInstruction::DistanceFromTarget(_) => {
            let actor = live_unit_in_run(ctx, run, guid)?;
            let (actor, target) = if actor.is_player() {
                (target_guid, guid)
            } else {
                (guid, target_guid)
            };
            if live_unit_in_run(ctx, run, actor)?.is_player() {
                return Err("movement requires a creature".into());
            }
            let movement = match instruction {
                RelayInstruction::Chase(chase) => super::CreatureInstruction::Chase(*chase),
                RelayInstruction::DistanceFromTarget(distance) => {
                    super::CreatureInstruction::DistanceFromTarget(*distance)
                }
                _ => unreachable!(),
            };
            // Missing victims, insufficient mana and unreachable points are no-ops.
            super::mobility::targeted_motion(
                &mut super::engine::DatabaseWorld::new(ctx),
                actor,
                (target != 0).then_some(target),
                &movement,
            );
            Ok(())
        }
        RelayInstruction::Evade | RelayInstruction::MoveHome => {
            let actor = [guid, target_guid]
                .into_iter()
                .find_map(|id| {
                    ctx.db
                        .game_world_entity()
                        .guid()
                        .find(id)
                        .filter(|u| !u.is_player())
                })
                .filter(|u| !u.dead && u.map_id == run.map_id && u.instance_id == run.instance_id)
                .ok_or_else(|| "relay needs a living creature in this instance".to_string())?;
            if matches!(instruction, RelayInstruction::Evade) {
                super::edges::script_evade(ctx, actor.guid, false);
            } else if let Some(arrival) = super::edges::move_targeted_home(ctx, &actor) {
                super::eventai_arrived_home(ctx, actor.guid, arrival);
            }
            Ok(())
        }
        RelayInstruction::MoveTo(movement) => match *movement {
            RelayMoveTo::Point(RelayMovePoint {
                movement,
                x,
                y,
                z,
                orientation,
            }) => {
                crate::creatures::leg::move_to_point(
                    ctx,
                    guid,
                    x,
                    y,
                    z,
                    relay_runs(ctx, guid, movement),
                )?;
                super::movement::apply_relay_orientation(ctx, guid, orientation)
            }
            RelayMoveTo::FaceOrientation(RelayFaceOrientation { orientation }) => {
                super::movement::turn(ctx, guid, orientation, false)
            }
        },
        RelayInstruction::Move(movement) => {
            movement.start(ctx, guid, target_guid, None, &mut run.saved_random_state)
        }
        RelayInstruction::MoveInform(step) => step.movement.start(
            ctx,
            guid,
            target_guid,
            Some(step.point),
            &mut run.saved_random_state,
        ),
        RelayInstruction::SpawnCreature(spawn) => place_summon(
            ctx,
            guid,
            spawn,
            super::mobility::SummonDespawn::TimedOrCorpse,
        )
        .map(|_| ()),
        RelayInstruction::Summon(summon) => summon_creature(ctx, run, guid, target_guid, summon),
        RelayInstruction::SetSpellList(choices) => {
            live_unit_in_run(ctx, run, guid)?;
            let list = choose(choices, &mut run.saved_random_state);
            crate::creatures::spell_list::set_list(ctx, guid, list)
                .then_some(())
                .ok_or_else(|| format!("cannot set spell list {list} for creature {guid}"))
        }
        RelayInstruction::SendScriptEvent(event) => {
            let unit = live_unit_in_run(ctx, run, guid)?;
            if unit.is_player() {
                return Err("script events need a creature".into());
            }
            let invoker = ctx
                .db
                .game_world_entity()
                .guid()
                .find(target_guid)
                .filter(|u| u.map_id == run.map_id && u.instance_id == run.instance_id)
                .map(|u| u.guid);
            super::edges::send_script_event(ctx, guid, event.id, event.data, invoker);
            Ok(())
        }
        RelayInstruction::CombatStop => {
            let unit = live_unit_in_run(ctx, run, guid)?;
            crate::combat::engage::script_combat_stop(ctx, &unit);
            Ok(())
        }
        RelayInstruction::AddAura(aura) => {
            let recipient = live_unit_in_run(ctx, run, guid)?;
            // Unit::AddAura defaults a null or non-unit caster to the recipient.
            let caster = live_unit_in_run(ctx, run, target_guid).unwrap_or(recipient);
            crate::spell::cast::resolve::apply_script_aura_flags(
                ctx,
                aura.spell_id,
                guid,
                &caster,
                aura.flags,
            );
            Ok(())
        }
        RelayInstruction::InterruptCasts(spell_id) => {
            live_unit_in_run(ctx, run, guid)?;
            crate::spell::interrupt_non_melee_spells(ctx, guid, *spell_id);
            Ok(())
        }
        RelayInstruction::Teleport(step) => step
            .apply(ctx, live_unit_in_run(ctx, run, guid)?)
            .then_some(())
            .ok_or_else(|| "script teleport refused".into()),
        RelayInstruction::InterruptDelayedCasts(spell_id) => {
            live_unit_in_run(ctx, run, guid)?;
            crate::spell::interrupt_scripted(ctx, guid, *spell_id, true);
            Ok(())
        }
        RelayInstruction::CreatureGroup(command) => command.apply(ctx, run, guid, target_guid),
        RelayInstruction::JoinPatrol(offset) => GroupCommand::Join(GroupJoin {
            options: 1,
            offset: *offset,
        })
        .apply(ctx, run, guid, target_guid),
        RelayInstruction::LeavePatrol => GroupCommand::Leave.apply(ctx, run, guid, target_guid),
        RelayInstruction::FollowEscort(enabled) => {
            live_unit_in_run(ctx, run, guid)?;
            super::movement::escort(ctx, guid, enabled.then_some(target_guid))
                .then_some(())
                .ok_or_else(|| "escort cannot follow that unit".into())
        }
        RelayInstruction::Follow(follow) => {
            live_unit_in_run(ctx, run, guid)?;
            let target = live_unit_in_run(ctx, run, target_guid)?;
            super::movement::follow(ctx, guid, &target, *follow)
                .then_some(())
                .ok_or_else(|| format!("relay creature {guid} cannot follow {target_guid}"))
        }
        RelayInstruction::ChoosePhase(phases) => {
            let source = live_unit_in_run(ctx, run, guid)?;
            if !super::runs_eventai(ctx, &source) {
                return Err("phase choice requires an EventAI creature".into());
            }
            let phase = choose(phases, &mut run.saved_random_state);
            super::mobility::change_state(ctx, guid, |state| state.phase = phase);
            Ok(())
        }
        RelayInstruction::CreatureControl(RelayCreatureControl::ScriptQuestEvent(request)) => {
            let target = (target_guid != 0).then_some(target_guid);
            (crate::quest::apply_script_event(ctx, *request, guid, target)
                == crate::quest::QuestCreditOutcome::Applied)
                .then_some(())
                .ok_or_else(|| "quest exploration requires a player".into())
        }
        RelayInstruction::CreatureControl(
            control @ (RelayCreatureControl::KillCredit(entry)
            | RelayCreatureControl::GroupKillCredit(entry)),
        ) => {
            let group = matches!(control, RelayCreatureControl::GroupKillCredit(_));
            let target = (target_guid != 0).then_some(target_guid);
            (crate::quest::script_kill_credit(ctx, *entry, group, guid, target)
                == crate::quest::QuestCreditOutcome::Applied)
                .then_some(())
                .ok_or_else(|| "script kill credit refused".into())
        }
        RelayInstruction::CreatureControl(RelayCreatureControl::TalkCredit) => {
            let (player, other) = talk_pair(guid, target_guid, |id| {
                live_unit_in_run(ctx, run, id).is_ok_and(|unit| unit.is_player())
            })
            .ok_or("talk credit needs one player and one speaker")?;
            let entry = script_unit_in_run(ctx, run, other)
                .map(|unit| unit.entry)
                .or_else(|_| live_gameobject_in_run(ctx, run, other).map(|go| go.template_entry))?;
            crate::quest::script_talk(ctx, player, entry, other);
            Ok(())
        }
        RelayInstruction::CreatureControl(RelayCreatureControl::FailQuest(quest)) => {
            GroupCommand::FailQuest(*quest).apply(ctx, run, guid, target_guid)
        }
        RelayInstruction::CreatureControl(control) => {
            let source = script_unit_in_run(ctx, run, guid)?;
            if source.is_player() && !matches!(control, RelayCreatureControl::RemoveAura(_)) {
                return Err("script control source must be a creature".into());
            }
            let context = super::EventContext {
                current_target_guid: (target_guid != 0).then_some(target_guid),
                invoker_guid: (target_guid != 0).then_some(target_guid),
                ..super::EventContext::empty(
                    super::EventKind::OnSpawn,
                    guid,
                    crate::time::now_ms(ctx),
                )
            };
            let instruction = control.instruction();
            let choice = if super::engine::instruction_uses_linked_choice(&instruction) {
                let (value, next) = next_random(run.saved_random_state);
                run.saved_random_state = next;
                value
            } else {
                0
            };
            if super::engine::execute_instruction(
                &mut super::engine::DatabaseWorld::new(ctx),
                &context,
                &instruction,
                choice,
            ) == super::ActionResult::Applied
            {
                Ok(())
            } else {
                Err("script creature control was refused".into())
            }
        }
        RelayInstruction::CastWithOptions(cast) | RelayInstruction::ForcedCastWithOptions(cast) => {
            if crate::gameobject::is_gameobject_guid(guid) {
                let emitter = live_gameobject_in_run(ctx, run, guid)?;
                if guid == target_guid && cast.spell_id == 19473 {
                    // Naga Statue Spell is a visual-only dummy on the beam itself.
                    crate::native::object::self_cast(ctx, guid, cast.spell_id);
                    return Ok(());
                }
                if guid == target_guid && cast.spell_id == 4170 {
                    // Cannon Ball uses TARGET_LOCATION_DATABASE with an enemy area.
                    // The original user supplies the unit context for the object cast.
                    let user = live_unit_in_run(ctx, run, run.source_guid)?;
                    let mut request = crate::spell::CastRequest::new(
                        user.guid,
                        cast.spell_id,
                        user.level as u8,
                        user.guid,
                    );
                    request.dest = Some(
                        crate::spell::ground_area::target_position(
                            ctx,
                            cast.spell_id,
                            emitter.map_id,
                        )
                        .ok_or("Cannon Ball has no destination on this map")?,
                    );
                    return crate::spell::cast_from_trap(ctx, &request);
                }
                let target = live_unit_in_run(ctx, run, target_guid)?;
                // The unit supplies the spell context. Areas and sight start at the emitter,
                // which can be well outside the quest giver's own visibility range.
                let mut request = crate::spell::CastRequest::new(
                    target_guid,
                    cast.spell_id,
                    target.level as u8,
                    target_guid,
                );
                request.dest = Some((emitter.x, emitter.y, emitter.z));
                return crate::spell::cast_from_trap(ctx, &request);
            }
            let source = live_unit_in_run(ctx, run, guid)?;
            // Wrenix's triggered CREATE_ITEM spells require the apparatus to still
            // exist, but the player casting the spell receives the item.
            let target_guid = if source.is_player()
                && crate::gameobject::is_gameobject_guid(target_guid)
                && lyracore_shared::eventai::is_object_conjure(cast.spell_id)
                && cast.start_mode == super::SpellStartMode::Triggered
            {
                live_gameobject_in_run(ctx, run, target_guid)?;
                guid
            } else {
                live_unit_in_run(ctx, run, target_guid)?;
                target_guid
            };
            // ScriptCommands.cpp:632-645 uses CastSpell directly for a player.
            // Only creatures go through TryToCast's extra targeting checks.
            if source.is_player() {
                return crate::spell::start_creature_spell(
                    ctx,
                    crate::spell::CreatureSpellStart {
                        caster_guid: guid,
                        caster_level: source.level as u8,
                        spell_id: cast.spell_id,
                        mode: match cast.start_mode {
                            super::SpellStartMode::Direct => {
                                crate::spell::CreatureSpellStartMode::Direct
                            }
                            super::SpellStartMode::Triggered => {
                                crate::spell::CreatureSpellStartMode::Triggered
                            }
                        },
                        target: crate::spell::CreatureSpellTarget::Unit(target_guid),
                        interrupt_previous: cast.interrupt_previous,
                        admission: crate::spell::CreatureSpellCasterAdmission::Living,
                    },
                );
            }
            let context = super::EventContext {
                current_target_guid: Some(target_guid),
                invoker_guid: Some(target_guid),
                ..super::EventContext::empty(
                    if source.dead {
                        super::EventKind::OnDeath
                    } else {
                        super::EventKind::OnSpawn
                    },
                    guid,
                    crate::time::now_ms(ctx),
                )
            };
            let result = super::combat::cast(
                &mut super::engine::DatabaseWorld::new(ctx),
                &context,
                cast,
                super::SpellCastTarget::Unit(target_guid),
                matches!(instruction, RelayInstruction::ForcedCastWithOptions(_)),
            );
            if result == super::ActionResult::Applied {
                Ok(())
            } else {
                Err(format!("script cast {} was refused", cast.spell_id))
            }
        }
        RelayInstruction::CastSpell(cast) => {
            let spell_id = choose(&cast.spell_ids, &mut run.saved_random_state);
            let caster = ctx
                .db
                .game_world_entity()
                .guid()
                .find(guid)
                .ok_or_else(|| format!("relay spell caster {guid} is missing"))?;
            if caster.is_player() {
                return Err("relay spell caster must be a creature".to_string());
            }
            let target = if target_guid == 0 {
                crate::spell::CreatureSpellTarget::None
            } else {
                crate::spell::CreatureSpellTarget::Unit(target_guid)
            };
            crate::spell::start_creature_spell(
                ctx,
                crate::spell::CreatureSpellStart {
                    caster_guid: guid,
                    caster_level: caster.level as u8,
                    spell_id,
                    mode: if cast.triggered {
                        crate::spell::CreatureSpellStartMode::Triggered
                    } else {
                        crate::spell::CreatureSpellStartMode::Direct
                    },
                    target,
                    interrupt_previous: cast.triggered,
                    admission: if caster.dead {
                        crate::spell::CreatureSpellCasterAdmission::DeadCreatureCallback
                    } else {
                        crate::spell::CreatureSpellCasterAdmission::Living
                    },
                },
            )
            .map(|_| ())
        }
        RelayInstruction::StartForAll(start) => start.queue(
            ctx,
            (run.map_id, run.instance_id),
            guid,
            search_center(ctx, run, guid)?,
            target_guid,
            run.catalogue_version,
        ),
        RelayInstruction::RespawnCreature(even_alive) => {
            super::mobility::respawn(ctx, run.map_id, run.instance_id, guid, *even_alive)
        }
        RelayInstruction::DespawnAndReturn(plan) => {
            super::mobility::schedule_despawn(ctx, guid, plan.delay_ms, plan.respawn_secs)
        }
        RelayInstruction::DespawnSource(delay) => {
            super::mobility::force_despawn(ctx, guid, delay.delay_ms)
        }
        RelayInstruction::ScriptMovement(operation) => {
            let actor = if matches!(operation, super::MovementOperation::SetHome(_))
                && ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(guid)
                    .is_none_or(|u| u.is_player())
            {
                target_guid
            } else {
                guid
            };
            super::movement::apply(
                ctx,
                actor,
                super::current_definition_revision(ctx, actor),
                *operation,
            )
            .then_some(())
            .ok_or_else(|| format!("cannot change home or default movement for {actor}"))
        }
        RelayInstruction::StartWaypoints(start) => super::movement::apply(
            ctx,
            guid,
            super::current_definition_revision(ctx, guid),
            super::MovementOperation::StartWaypoints(*start),
        )
        .then_some(())
        .ok_or_else(|| format!("cannot start waypoints for {guid}")),
        RelayInstruction::SetMovement(movement) => {
            super::movement::apply_relay_idle(ctx, guid, movement.idle, movement.forced)
        }
        RelayInstruction::FactionUntilHome(faction) => {
            crate::creatures::presentation::faction_until_home(ctx, guid, *faction)
        }
        RelayInstruction::RestoreFaction => {
            use crate::creatures::presentation::game_creature_relay_temporary_faction;
            if live_unit_in_run(ctx, run, guid)?.is_player() {
                return Err("faction restoration requires a creature".into());
            }
            ctx.db
                .game_creature_relay_temporary_faction()
                .creature_guid()
                .delete(guid);
            crate::creatures::presentation::restore_faction(ctx, guid);
            Ok(())
        }
        RelayInstruction::SetFaction(faction) => {
            crate::creatures::presentation::apply_relay_faction(
                ctx,
                guid,
                faction.faction_template,
                faction.restoration == RelayFactionRestoration::OnCombatStopOrRespawn,
            )
        }
        RelayInstruction::SetRun(enabled) => super::movement::apply_relay_walking(
            ctx,
            guid,
            if enabled.enabled {
                RelayForcedMovement::Run
            } else {
                RelayForcedMovement::Walk
            },
        ),
        RelayInstruction::AssistUnit | RelayInstruction::AddThreat => {
            let result = super::combat::script_combat(
                &mut super::engine::DatabaseWorld::new(ctx),
                guid,
                Some(target_guid),
                matches!(instruction, RelayInstruction::AssistUnit),
            );
            if result == super::ActionResult::Refused {
                return Err("relay combat command needs a creature and a unit".into());
            }
            Ok(())
        }
        RelayInstruction::AttackStart => crate::combat::apply_start_attack(ctx, guid, target_guid),
        RelayInstruction::SetStandState(stand) => {
            crate::creatures::presentation::apply_relay_stand_state(ctx, guid, stand.stand_state)
        }
        RelayInstruction::SetNpcFlags(flags) => {
            crate::creatures::presentation::assign_npc_flags(ctx, guid, *flags)
        }
        RelayInstruction::ModifyNpcFlags(change) => {
            crate::creatures::presentation::apply_relay_npc_flags(
                ctx,
                guid,
                change.flags,
                change.operation,
            )
        }
        RelayInstruction::PauseWaypoints(paused) => {
            super::movement::apply_relay_patrol_pause(ctx, guid, paused.enabled)
        }
        RelayInstruction::SendAiEvent(event) => {
            super::edges::send_relay_ai_event(ctx, guid, target_guid, event.kind, event.radius_yd)
        }
        RelayInstruction::SetFacing(facing) => super::movement::apply_relay_facing(
            ctx,
            guid,
            match facing {
                RelayFacing::Target => Some(target_guid),
                RelayFacing::Reset => None,
            },
        ),
        RelayInstruction::TurnToTarget => {
            let (target_x, target_y, _) = participant_position(ctx, target_guid)?;
            let source = live_unit_in_run(ctx, run, guid)?;
            let at = crate::world::position(ctx, &source);
            let angle = super::movement::bearing(target_x - at.x, target_y - at.y);
            super::movement::turn(ctx, guid, angle, true)
        }
        RelayInstruction::MoveDynamic(dynamic) => {
            if crate::combat::is_engaged(ctx, guid) {
                return Ok(());
            }
            let (target_x, target_y, target_z) = participant_position(ctx, target_guid)?;
            let source = ctx
                .db
                .game_world_entity()
                .guid()
                .find(guid)
                .ok_or_else(|| format!("relay dynamic mover {guid} is missing"))?;
            let (x, y, z) = dynamic_destination(
                crate::world::position(ctx, &source).point(),
                (target_x, target_y, target_z),
                dynamic.minimum_distance_yd,
                dynamic.maximum_distance_yd,
                dynamic.fixed_distance_yd,
                &mut run.saved_random_state,
            );
            let previous_spline_id = ctx
                .db
                .game_creature_spline()
                .guid()
                .find(guid)
                .map(|spline| spline.spline_id);
            crate::creatures::leg::move_to_point(
                ctx,
                guid,
                x,
                y,
                z,
                relay_runs(ctx, guid, dynamic.movement),
            )?;
            if dynamic.arrival_relay_id != 0 {
                schedule_arrival(
                    ctx,
                    run,
                    guid,
                    target_guid,
                    dynamic.arrival_relay_id,
                    (x, y, z),
                    previous_spline_id,
                )?;
            }
            Ok(())
        }
        RelayInstruction::GameObject(command) => {
            // ScriptCommands.cpp FieldSet and ModifyFlags write the resolved
            // source. Other object commands prefer the selected target.
            let subject = match command {
                GameObjectCommand::SetFlags(_) | GameObjectCommand::ModifyFlags(_) => guid,
                _ => target_guid,
            };
            command.apply(ctx, (run.map_id, run.instance_id), guid, subject)
        }
        RelayInstruction::RemoveObject => remove_source(ctx, (run.map_id, run.instance_id), guid),
        RelayInstruction::DespawnGameObject(_) => {
            crate::gameobject::despawn_from_relay(ctx, target_guid)
        }
        RelayInstruction::RespawnGameObject(timer) => GameObjectCommand::Respawn(*timer).apply(
            ctx,
            (run.map_id, run.instance_id),
            guid,
            target_guid,
        ),
        RelayInstruction::RecordThekalDeathTime => crate::encounter::notify_from_eventai(
            ctx,
            guid,
            crate::encounter::EncounterBinding::ZulGurubDeathTime,
            crate::encounter::EncounterSignal::RecordTime,
        ),
        RelayInstruction::ShadowfangCourtyard => crate::encounter::notify_from_eventai(
            ctx,
            guid,
            crate::encounter::EncounterBinding::ShadowfangKeepCourtyard,
            crate::encounter::EncounterSignal::Complete,
        ),
        RelayInstruction::ShadowfangIntro => crate::encounter::notify_from_eventai(
            ctx,
            guid,
            crate::encounter::EncounterBinding::ShadowfangKeepIntro,
            crate::encounter::EncounterSignal::Complete,
        ),
        RelayInstruction::CompleteGordokTribute => {
            crate::encounter::dungeons::dire_maul::tribute::complete(ctx, guid)
        }
        RelayInstruction::MograineRevived => crate::encounter::notify_from_eventai(
            ctx,
            guid,
            crate::encounter::EncounterBinding::ScarletMonasteryMograine,
            crate::encounter::EncounterSignal::MograineRevived,
        ),
        RelayInstruction::UldamanAltar(altar) => {
            altar.activate(ctx, &script_unit_in_run(ctx, run, guid)?)
        }
        RelayInstruction::BeginTombOfSeven => {
            crate::encounter::blackrock_depths::challenge(ctx, guid)
        }
        RelayInstruction::OpenDoor(timer) | RelayInstruction::CloseDoor(timer) => switch_door(
            ctx,
            (run.map_id, run.instance_id),
            *timer,
            guid,
            target_guid,
            matches!(instruction, RelayInstruction::OpenDoor(_)),
        ),
        RelayInstruction::SetEquipment(equipment) => {
            AppearanceAction::Equipment(*equipment).apply(ctx, run, guid, target_guid)
        }
        RelayInstruction::ModifyUnitFlags(change) => {
            crate::creatures::presentation::apply_relay_unit_flags(
                ctx,
                guid,
                change.flags,
                change.operation,
            )
        }
        RelayInstruction::ActivateObject(_) | RelayInstruction::ResetDoorOrButton => {
            let (user, object) = if crate::gameobject::is_gameobject_guid(target_guid) {
                (guid, target_guid)
            } else {
                (target_guid, guid)
            };
            if matches!(instruction, RelayInstruction::ResetDoorOrButton) {
                crate::gameobject::reset_from_relay_in(ctx, (run.map_id, run.instance_id), object)
            } else {
                crate::gameobject::activate_from_relay(ctx, user, object)
            }
        }
        RelayInstruction::SetActive(active) => {
            super::mobility::set_active_object(ctx, guid, active.enabled)
        }
        RelayInstruction::ScriptDisplay(display) => {
            AppearanceAction::Display(*display).apply(ctx, run, guid, target_guid)
        }
        RelayInstruction::UpdateCreatureTemplate(update) => {
            super::mobility::script_update_entry(ctx, guid, update.entry)
        }
        RelayInstruction::SetGossipMenu(menu) => {
            crate::creatures::set_creature_gossip_menu(ctx, guid, menu.menu_id)
        }
        RelayInstruction::SetWorldState(world_state) => crate::world::set_relay_world_state(
            ctx,
            guid,
            world_state.world_state_id,
            world_state.value,
        ),
        RelayInstruction::TerminateInvocation(_)
        | RelayInstruction::StartRelay(_)
        | RelayInstruction::SetFailurePolicy(_)
        | RelayInstruction::TerminateCondition(_)
        | RelayInstruction::SkipUnless(_)
        | RelayInstruction::RequireInitial(_)
        | RelayInstruction::StartChoices(_) => {
            Err("relay control instruction reached leaf dispatch".to_string())
        }
    }
}

fn place_summon(
    ctx: &ReducerContext,
    summoner_guid: u64,
    spawn: &RelaySpawnCreature,
    despawn: super::mobility::SummonDespawn,
) -> Result<u64, String> {
    super::mobility::place_relay_summon(
        ctx,
        summoner_guid,
        spawn.entry,
        super::SummonLocation {
            x: spawn.x,
            y: spawn.y,
            z: spawn.z,
            orientation: spawn.orientation,
            lifetime_ms: spawn.despawn_ms,
            despawn,
        },
        spawn.active,
        spawn.run_by_default,
    )
}

/// vmangos `Map::ScriptCommand_SummonCreature`: the limit, then the summon, its attack and script.
fn summon_creature(
    ctx: &ReducerContext,
    run: &mut RelayRun,
    summoner_guid: u64,
    target_guid: u64,
    summon: &RelaySummon,
) -> Result<(), String> {
    if let Some(limit) = summon.limit {
        let center = search_center(ctx, run, summoner_guid)?.position;
        if summon_limit_reached(
            ctx,
            (run.map_id, run.instance_id),
            center,
            &summon.spawn,
            limit,
        ) {
            return Err(format!(
                "relay summon of {} is at its limit of {}",
                summon.spawn.entry, limit.count
            ));
        }
    }
    let guid = place_summon(ctx, summoner_guid, &summon.spawn, summon.despawn)?;
    if summon.null_ai {
        // vMaNGOS d9173eca NullCreatureAI has no AttackStart, AttackedBy or
        // MoveInLineOfSight. Keep scripted motion and dialogue, but disable
        // autonomous combat and Weavil's normal creature spell list for this life.
        super::mobility::change_state(ctx, guid, |state| {
            state.react_state = 0;
            state.set_encounter_melee(false);
        });
        super::movement::apply(
            ctx,
            guid,
            super::current_definition_revision(ctx, guid),
            super::MovementOperation::SetCombatMovement(super::MovementSwitch { enabled: false }),
        );
        crate::creatures::spell_list::set_list(ctx, guid, 0);
    } else {
        let attack = match summon.attack_target {
            SummonAttack::None => None,
            SummonAttack::Provided => live_unit_in_run(ctx, run, target_guid)
                .ok()
                .map(|unit| unit.guid),
            SummonAttack::OwnerOrSelf => owner_or_self(ctx, run, summoner_guid).ok(),
        };
        if let Some(victim) = attack {
            super::mobility::engage_summon(ctx, guid, victim);
        }
    }
    if summon.relay_id == 0 {
        return Ok(());
    }
    let (child_state, parent_state) = next_random(run.saved_random_state);
    run.saved_random_state = parent_state;
    start_relay(
        ctx,
        summon.relay_id,
        guid,
        target_guid,
        child_state,
        run.id,
        Some(run.catalogue_version),
    )
    .map(|_| ())
}

/// EventAI command 10 with SWAP_FINAL and TARGET_SELF. Pick the circle once,
/// then count and place relative to that same object, even when it is at capacity.
pub(super) fn summon_at_random_object(
    ctx: &ReducerContext,
    actor: u64,
    rule: super::model::RandomObjectSummon,
    choice: u64,
) -> bool {
    let Some(source) = script_unit(ctx, actor) else {
        return false;
    };
    let scope = (source.map_id, source.instance_id);
    let objects = objects_in_range(ctx, scope, SearchCenter::unit(ctx, &source), rule.object);
    if objects.is_empty() {
        return false;
    }
    let guid = objects[choice as usize % objects.len()];
    let Some(object) = ctx.db.game_gameobject().guid().find(guid) else {
        return false;
    };
    let center = crate::world::Position {
        x: object.x,
        y: object.y,
        z: object.z,
        orientation: object.orientation,
    };
    let spawn = RelaySpawnCreature {
        entry: rule.entry,
        despawn_ms: rule.lifetime_ms,
        x: 0.,
        y: 0.,
        z: 0.,
        orientation: 0.,
        active: false,
        run_by_default: false,
    };
    let limit = RelaySummonLimit {
        count: rule.count,
        distance_yd: rule.radius,
        temporary_only: true,
        count_dead: false,
    };
    !summon_limit_reached(ctx, scope, center, &spawn, limit)
        && place_summon(
            ctx,
            guid,
            &spawn,
            super::mobility::SummonDespawn::TimedOrDead,
        )
        .is_ok()
}

fn summon_limit_reached(
    ctx: &ReducerContext,
    (map_id, instance_id): (u32, u64),
    center: crate::world::Position,
    spawn: &RelaySpawnCreature,
    limit: RelaySummonLimit,
) -> bool {
    let radius = summon_limit_radius(
        limit.distance_yd,
        distance_sq(center.point(), (spawn.x, spawn.y, spawn.z)).sqrt(),
    );
    let found = crate::helpers::entities_near(ctx, map_id, instance_id, center.x, center.y, radius)
        .into_iter()
        .filter(|candidate| {
            !candidate.is_player()
                && candidate.entry == spawn.entry
                && (limit.count_dead || !candidate.dead)
                && crate::world::position(ctx, candidate).dist_sq(&center) <= radius * radius
                && (!limit.temporary_only
                    || super::mobility::is_temporary_summon(ctx, candidate.guid))
        })
        .count();
    if found >= limit.count as usize || !limit.count_dead {
        return found >= limit.count as usize;
    }
    use super::mobility::game_creature_ai_summon_expiry;
    use crate::game_creature_spawn;
    let in_range = |s: &crate::CreatureSpawn| {
        s.instance_id == instance_id
            && s.map_id == map_id
            && distance_sq(center.point(), (s.x, s.y, s.z)) <= radius * radius
    };
    let waiting = ctx
        .db
        .game_creature_ai_summon_expiry()
        .waiting_entry()
        .filter(spawn.entry)
        .filter_map(|timer| timer.waiting)
        .filter(in_range)
        .count();
    let missing = (limit.count as usize).saturating_sub(found + waiting);
    missing == 0
        || (!limit.temporary_only
            && ctx
                .db
                .game_creature_spawn()
                .by_entry_map()
                .filter((spawn.entry, map_id))
                .filter(in_range)
                .filter(|s| {
                    !crate::time::is_never(ctx, s.respawn_at)
                        && ctx.db.game_world_entity().guid().find(s.guid).is_none()
                })
                .take(missing)
                .count()
                == missing)
}

fn summon_limit_radius(distance_yd: u32, summoner_to_point_yd: f32) -> f32 {
    if distance_yd == 0 {
        (summoner_to_point_yd + 50.0) * 2.0
    } else {
        distance_yd as f32
    }
}

fn schedule_arrival(
    ctx: &ReducerContext,
    run: &mut RelayRun,
    source_guid: u64,
    selected_guid: u64,
    relay_id: u32,
    destination: (f32, f32, f32),
    previous_spline_id: Option<u32>,
) -> Result<(), String> {
    let source = ctx
        .db
        .game_world_entity()
        .guid()
        .find(source_guid)
        .ok_or_else(|| format!("relay arrival mover {source_guid} is unavailable"))?;
    let spline = ctx
        .db
        .game_creature_spline()
        .guid()
        .find(source_guid)
        .filter(|spline| Some(spline.spline_id) != previous_spline_id);
    let arrival_lifetime = ctx
        .db
        .game_creature_ai_relay_definition()
        .by_relay()
        .filter(&relay_id)
        .find(|row| row.catalogue_version == run.catalogue_version)
        .map_or(run.lifetime, |definition| definition.lifetime);
    let (child_state, parent_state) = next_random(run.saved_random_state);
    run.saved_random_state = parent_state;
    let (scheduled_at, spline_id) = spline.map_or((crate::time::now(ctx), 0), |spline| {
        let micros = i64::from(spline.dur_ms).saturating_mul(1_000);
        (
            spline
                .start_micros
                .checked_add(micros as u64)
                .and_then(|value| i64::try_from(value).ok())
                .map(Timestamp::from_micros_since_unix_epoch)
                .unwrap_or(crate::time::now(ctx)),
            spline.spline_id,
        )
    });
    ctx.db
        .game_creature_ai_relay_arrival()
        .insert(RelayArrival {
            scheduled_id: 0,
            scheduled_at: crate::time::schedule_time(ctx, scheduled_at),
            map_id: source.map_id,
            instance_id: source.instance_id,
            source_guid,
            selected_guid,
            parent_run_id: run.id,
            relay_id,
            catalogue_version: run.catalogue_version,
            // Record the arrival relay's own cleanup policy, which may differ from its parent.
            lifetime: arrival_lifetime,
            saved_random_state: child_state,
            spline_id,
            x: destination.0,
            y: destination.1,
            z: destination.2,
        });
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ArrivalCheck {
    Stale,
    LegLanded,
    OnDestination,
}

fn check_arrival(
    source: &crate::WorldEntity,
    spline: Option<&crate::CreatureSpline>,
    arrival: &RelayArrival,
    now_micros: u64,
) -> ArrivalCheck {
    if source.dead || (source.map_id, source.instance_id) != (arrival.map_id, arrival.instance_id) {
        return ArrivalCheck::Stale;
    }
    arrival_motion(
        crate::world::position_on_leg(source, spline, now_micros).point(),
        spline.map(|spline| spline.spline_id),
        arrival,
    )
}

fn arrival_motion(
    source_position: (f32, f32, f32),
    current_spline_id: Option<u32>,
    arrival: &RelayArrival,
) -> ArrivalCheck {
    match current_spline_id {
        Some(id) if arrival.spline_id != 0 => {
            if id == arrival.spline_id {
                ArrivalCheck::LegLanded
            } else {
                ArrivalCheck::Stale
            }
        }
        _ if distance_sq(source_position, (arrival.x, arrival.y, arrival.z)) <= f32::EPSILON => {
            ArrivalCheck::OnDestination
        }
        _ => ArrivalCheck::Stale,
    }
}

#[reducer]
pub fn resume_relay_arrival(ctx: &ReducerContext, arrival: RelayArrival) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    run_relay_arrival(ctx, arrival);
}

pub(crate) fn run_relay_arrival(ctx: &ReducerContext, arrival: RelayArrival) {
    // The Host deletes a fired row after the reducer, too late for the reap below.
    ctx.db
        .game_creature_ai_relay_arrival()
        .scheduled_id()
        .delete(arrival.scheduled_id);
    let Some(mut source) = ctx.db.game_world_entity().guid().find(arrival.source_guid) else {
        reap_after_use(ctx, [arrival.catalogue_use()]);
        return;
    };
    let spline = ctx
        .db
        .game_creature_spline()
        .guid()
        .find(arrival.source_guid);
    match check_arrival(
        &source,
        spline.as_ref(),
        &arrival,
        crate::time::now_micros(ctx),
    ) {
        ArrivalCheck::Stale => {
            reap_after_use(ctx, [arrival.catalogue_use()]);
            return;
        }
        ArrivalCheck::OnDestination => {}
        ArrivalCheck::LegLanded => {
            // Land the leg before the arrival relay reads the mover's position.
            crate::creatures::leg::place_stopped(
                &mut source,
                crate::creatures::cycle::Stop {
                    at: crate::creatures::cycle::Point {
                        x: arrival.x,
                        y: arrival.y,
                        z: arrival.z,
                    },
                    heading: None,
                },
                crate::world::MoveClock::At(crate::time::now_ms_u32(ctx)),
            );
            source.update(ctx);
            ctx.db
                .game_creature_spline()
                .guid()
                .delete(arrival.source_guid);
        }
    }
    if let Err(error) = start_relay(
        ctx,
        arrival.relay_id,
        arrival.source_guid,
        arrival.selected_guid,
        arrival.saved_random_state,
        0,
        Some(arrival.catalogue_version),
    ) {
        spacetimedb::log::error!("relay arrival failed: {error}");
    }
    reap_after_use(ctx, [arrival.catalogue_use()]);
}

fn choose<T: Copy>(choices: &[T], state: &mut u64) -> T {
    if choices.len() == 1 {
        return choices[0];
    }
    let (value, next) = next_random(*state);
    *state = next;
    choices[value as usize % choices.len()]
}

fn next_random(state: u64) -> (u64, u64) {
    let next = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut value = next;
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (value ^ (value >> 31), next)
}

fn relay_runs(ctx: &ReducerContext, guid: u64, movement: RelayForcedMovement) -> bool {
    match movement {
        RelayForcedMovement::Walk => false,
        RelayForcedMovement::Run => true,
        RelayForcedMovement::Inherit => super::movement::relay_runs_by_default(ctx, guid),
    }
}

impl RelayEntrySearch {
    fn pick(
        self,
        mut candidates: Vec<u64>,
        excluded: Option<u64>,
        run: u64,
        step: u32,
    ) -> Option<u64> {
        if !self.random {
            return candidates.first().copied();
        }
        // Creature searches exclude the searcher. GameObject searches can include it.
        candidates.retain(|guid| Some(*guid) != excluded);
        if !candidates.is_empty() {
            let mut state = next_random(run).0 ^ u64::from(step);
            return Some(choose(&candidates, &mut state));
        }
        None
    }
}

fn find_player(
    ctx: &ReducerContext,
    run: &RelayRun,
    search: RelayPlayerSearch,
) -> Result<Vec<u64>, String> {
    let guid = if search.from_selected {
        run.selected_guid
    } else {
        run.source_guid
    };
    let center = search_center(ctx, run, guid)?;
    let actor = live_unit_in_run(ctx, run, guid).ok();
    let radius = search.radius as f32;
    crate::helpers::area_candidates(
        ctx,
        run.map_id,
        run.instance_id,
        center.position.x,
        center.position.y,
        radius + center.radius + lyracore_shared::spatial::GRID_CELL_SIZE,
    )
    .into_iter()
    .filter(|unit| unit.is_player() && unit.guid != guid)
    .filter(|unit| match search.filter {
        RelayPlayerFilter::Alive => !unit.dead && !unit.godmode,
        RelayPlayerFilter::Hostile => {
            !unit.dead
                && actor.as_ref().is_some_and(|actor| {
                    crate::combat::is_hostile_target(ctx, actor, unit)
                        && crate::combat::valid_attack_target(ctx, actor, unit)
                })
        }
        RelayPlayerFilter::Friendly => actor.as_ref().is_some_and(|actor| {
            crate::combat::relation(ctx, actor, unit) == crate::combat::Relation::Friendly
        }),
    })
    .filter_map(|unit| {
        let point = crate::world::position(ctx, &unit).point();
        let size = crate::combat::reach::bounding_radius(ctx, &unit);
        Some((center.distance(point, size, radius)?, unit.guid))
    })
    .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
    .map(|(_, guid)| vec![guid])
    .ok_or_else(|| "relay nearest player is missing".into())
}

fn instance_creature(ctx: &ReducerContext, actor: &crate::WorldEntity, key: u32) -> Option<u64> {
    crate::creatures::cycle::instance_target(ctx, actor, key)
}

fn local_creature(ctx: &ReducerContext, scope: (u32, u64), guid: u64) -> u64 {
    use crate::game_creature_spawn;
    if scope.1 == 0 {
        return guid;
    }
    ctx.db
        .game_creature_spawn()
        .by_source_guid()
        .filter(guid)
        .find(|spawn| (spawn.map_id, spawn.instance_id) == scope)
        .map_or(guid, |spawn| spawn.guid)
}

fn resolve_subject(
    ctx: &ReducerContext,
    run: &RelayRun,
    subject: RelaySubject,
) -> Result<Vec<u64>, String> {
    use crate::map_event::Participant;
    let origin = |selected| {
        if selected {
            run.selected_guid
        } else {
            run.source_guid
        }
    };
    let participant = |event, role| {
        crate::map_event::participant(ctx, run.map_id, run.instance_id, event, role)
            .map(|guid| vec![guid])
            .ok_or_else(|| format!("relay map event {event} has no matching participant"))
    };
    match subject {
        RelaySubject::OptionalSelected => {
            Ok(vec![
                if live_participant_in_run(ctx, run, run.selected_guid).is_ok() {
                    run.selected_guid
                } else {
                    0
                },
            ])
        }
        RelaySubject::MapEventTarget(event) => participant(event, Participant::Target),
        RelaySubject::MapEventSource(event) => participant(event, Participant::Source),
        RelaySubject::MapEventExtraCreature(extra) => {
            participant(extra.event, Participant::ExtraCreature(extra.entry))
        }
        RelaySubject::Victim(selected) => {
            let actor = live_unit_in_run(ctx, run, origin(selected))?;
            let fight = ctx
                .db
                .game_melee_attack()
                .attacker_guid()
                .find(actor.guid)
                .ok_or("relay actor has no victim")?;
            live_unit_in_run(ctx, run, fight.target_guid).map(|unit| vec![unit.guid])
        }
        RelaySubject::OwnerOrSelf(selected) => Ok(vec![owner_or_self(ctx, run, origin(selected))?]),
        RelaySubject::SourceOwner | RelaySubject::SelectedOwner => {
            let actor = live_unit_in_run(ctx, run, origin(subject == RelaySubject::SelectedOwner))?;
            let (_, _, owner) = crate::spell::charm::create_fields(ctx, &actor);
            if owner == 0 {
                return Err("relay actor has no owner".into());
            }
            live_unit_in_run(ctx, run, owner).map(|owner| vec![owner.guid])
        }
        RelaySubject::PlayerSearch(search) => find_player(ctx, run, search),
        RelaySubject::CreatureSearch(search) | RelaySubject::ObjectSearch(search) => {
            let (guid, center) = entry_search_center(ctx, run, search.from_selected)?;
            let creature = matches!(subject, RelaySubject::CreatureSearch(_));
            let candidates = if creature {
                creatures_in_range(ctx, run.map_id, run.instance_id, center, search.nearby)
            } else {
                objects_in_range(ctx, (run.map_id, run.instance_id), center, search.nearby)
            };
            search
                .pick(candidates, creature.then_some(guid), run.id, run.next_step)
                .map(|guid| vec![guid])
                .ok_or_else(|| format!("relay nearby entry {} is missing", search.nearby.entry))
        }
        RelaySubject::Source => {
            live_participant_in_run(ctx, run, run.source_guid).map(|_| vec![run.source_guid])
        }
        RelaySubject::Selected => {
            live_participant_in_run(ctx, run, run.selected_guid).map(|_| vec![run.selected_guid])
        }
        RelaySubject::InstanceGameObject(key) => {
            crate::encounter::script::gameobject(ctx, (run.map_id, run.instance_id), key)
                .map(|guid| vec![guid])
        }
        RelaySubject::InstanceCreature(key) => {
            let actor = live_unit_in_run(ctx, run, run.source_guid)?;
            instance_creature(ctx, &actor, key)
                .map(|guid| vec![guid])
                .ok_or_else(|| format!("missing instance creature {key}"))
        }
        RelaySubject::CreatureGuid(guid) => {
            let local = local_creature(ctx, (run.map_id, run.instance_id), guid);
            crate::creatures::patrol_sleep::awake_unit(ctx, local);
            script_unit_in_run(ctx, run, local).map(|_| vec![local])
        }
        RelaySubject::GameObjectGuid(guid) => {
            let guid = crate::gameobject::spawn_in(ctx, guid, run.instance_id);
            live_gameobject_in_run(ctx, run, guid).map(|_| vec![guid])
        }
        RelaySubject::NearestPlayer(radius) => find_player(
            ctx,
            run,
            RelayPlayerSearch {
                radius,
                from_selected: false,
                filter: RelayPlayerFilter::Alive,
            },
        ),
        RelaySubject::NearbyCreature(nearby) => nearby_creatures(ctx, run, nearby)
            .into_iter()
            .next()
            .map(|guid| vec![guid])
            .ok_or_else(|| format!("relay nearby creature {} is missing", nearby.entry)),
        RelaySubject::NearbyGameObject(nearby) => objects_in_range(
            ctx,
            (run.map_id, run.instance_id),
            entry_search_center(ctx, run, false)?.1,
            nearby,
        )
        .into_iter()
        .next()
        .map(|guid| vec![guid])
        .ok_or_else(|| format!("relay nearby gameobject {} is missing", nearby.entry)),
        RelaySubject::AllNearbyCreatures(nearby) => {
            let guids = nearby_creatures(ctx, run, nearby);
            (!guids.is_empty())
                .then_some(guids)
                .ok_or_else(|| format!("relay nearby creatures {} are missing", nearby.entry))
        }
    }
}

fn resolve_zone_participants(
    participants: RelayParticipants,
    resolve: impl Fn(RelaySubject) -> Result<Vec<u64>, String>,
) -> Result<Vec<(u64, u64)>, String> {
    resolve_pair(participants, |subject| match resolve(subject) {
        Err(_) if matches!(subject, RelaySubject::Source | RelaySubject::Selected) => Ok(vec![0]),
        result => result,
    })
}

fn resolve_participants(
    ctx: &ReducerContext,
    run: &RelayRun,
    participants: RelayParticipants,
) -> Result<Vec<(u64, u64)>, String> {
    resolve_pair(participants, |subject| resolve_subject(ctx, run, subject))
}

fn resolve_pair(
    participants: RelayParticipants,
    resolve: impl Fn(RelaySubject) -> Result<Vec<u64>, String>,
) -> Result<Vec<(u64, u64)>, String> {
    let sources = resolve(participants.source)?;
    if participants.source == participants.target && sources.len() == 1 {
        return Ok(vec![(sources[0], sources[0])]);
    }
    let targets = resolve(participants.target)?;
    if targets.len() != 1 {
        return Err("relay target resolved to more than one participant".to_string());
    }
    Ok(sources
        .into_iter()
        .map(|source| (source, targets[0]))
        .collect())
}

fn subject_present(ctx: &ReducerContext, run: &RelayRun, subject: RelaySubject) -> bool {
    resolve_subject(ctx, run, subject).is_ok()
}

fn static_source(ctx: &ReducerContext, guid: u64) -> bool {
    use crate::game_creature_spawn;
    ctx.db.game_creature_spawn().guid().find(guid).is_some()
}

/// Creature::RemoveCorpse relocates the hidden creature home. Keep this projection
/// out of world visibility and movement, and prefer the real row on respawn.
pub(crate) fn script_unit(ctx: &ReducerContext, guid: u64) -> Option<crate::WorldEntity> {
    use crate::game_creature_spawn;
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        return Some(unit);
    }
    let spawn = ctx
        .db
        .game_creature_spawn()
        .guid()
        .find(guid)
        .filter(|s| !crate::time::is_never(ctx, s.respawn_at))
        .or_else(|| super::mobility::waiting_summon(ctx, guid))?;
    let template = ctx.db.game_creature_template().entry().find(spawn.entry)?;
    let mut unit = crate::creatures::spawn::build_creature_from_template(
        &spawn,
        &template,
        0,
        spawn.instance_id,
    );
    unit.dead = true;
    unit.health = 0;
    unit.npc_flags = 0;
    Some(unit)
}

fn owner_or_self(ctx: &ReducerContext, run: &RelayRun, guid: u64) -> Result<u64, String> {
    let actor = live_unit_in_run(ctx, run, guid)?;
    let controller = crate::spell::charm::held(ctx, actor.guid)
        .map_or(actor.owner_guid, |charm| charm.charmer_guid);
    Ok(live_unit_in_run(ctx, run, controller).map_or(actor.guid, |owner| owner.guid))
}

fn live_unit_in_run(
    ctx: &ReducerContext,
    run: &RelayRun,
    guid: u64,
) -> Result<crate::WorldEntity, String> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|entity| entity.map_id == run.map_id && entity.instance_id == run.instance_id)
        .ok_or_else(|| format!("relay live unit {guid} is missing"))
}

fn script_unit_in_run(
    ctx: &ReducerContext,
    run: &RelayRun,
    guid: u64,
) -> Result<crate::WorldEntity, String> {
    script_unit(ctx, guid)
        .filter(|entity| entity.map_id == run.map_id && entity.instance_id == run.instance_id)
        .ok_or_else(|| format!("relay unit participant {guid} is missing"))
}

fn live_gameobject_in_run(
    ctx: &ReducerContext,
    run: &RelayRun,
    guid: u64,
) -> Result<crate::gameobject::GameObject, String> {
    ctx.db
        .game_gameobject()
        .guid()
        .find(guid)
        .filter(|object| {
            !object.despawned
                && object.map_id == run.map_id
                && object.instance_id == run.instance_id
        })
        .ok_or_else(|| format!("relay gameobject participant {guid} is missing"))
}

fn live_participant_in_run(ctx: &ReducerContext, run: &RelayRun, guid: u64) -> Result<(), String> {
    if guid == 0 {
        return Err("relay selected participant is missing".to_string());
    }
    if script_unit_in_run(ctx, run, guid).is_ok() || live_gameobject_in_run(ctx, run, guid).is_ok()
    {
        Ok(())
    } else {
        Err(format!("relay participant {guid} is missing"))
    }
}

// GameObject::GetObjectBoundingRadius uses DEFAULT_WORLD_OBJECT_SIZE in 1.12.
const OBJECT_RADIUS: f32 = 0.389;

pub(super) struct SearchCenter {
    position: crate::world::Position,
    radius: f32,
}

impl SearchCenter {
    pub(super) fn unit(ctx: &ReducerContext, unit: &crate::WorldEntity) -> Self {
        Self {
            position: crate::world::position(ctx, unit),
            radius: crate::combat::reach::bounding_radius(ctx, unit),
        }
    }

    fn distance(&self, point: (f32, f32, f32), radius: f32, limit: f32) -> Option<f32> {
        let squared = distance_sq(self.position.point(), point);
        let radii = self.radius + radius;
        (squared < (limit + radii).powi(2)).then(|| (squared.sqrt() - radii).max(0.0))
    }
}

fn search_center(ctx: &ReducerContext, run: &RelayRun, guid: u64) -> Result<SearchCenter, String> {
    if let Ok(source) = script_unit_in_run(ctx, run, guid) {
        return Ok(SearchCenter::unit(ctx, &source));
    }
    live_gameobject_in_run(ctx, run, guid).map(|object| SearchCenter {
        position: crate::world::Position {
            x: object.x,
            y: object.y,
            z: object.z,
            orientation: object.orientation,
        },
        radius: OBJECT_RADIUS,
    })
}

// GetTargetByType falls back to the other initial party only for entry searches.
fn entry_search_center(
    ctx: &ReducerContext,
    run: &RelayRun,
    from_selected: bool,
) -> Result<(u64, SearchCenter), String> {
    let mut origins = [run.source_guid, run.selected_guid];
    if from_selected {
        origins.swap(0, 1);
    }
    origins
        .into_iter()
        .find_map(|guid| {
            search_center(ctx, run, guid)
                .ok()
                .map(|center| (guid, center))
        })
        .ok_or_else(|| "relay search has no origin".into())
}

fn nearby_creatures(ctx: &ReducerContext, run: &RelayRun, nearby: RelayNearby) -> Vec<u64> {
    let Ok((_, center)) = entry_search_center(ctx, run, false) else {
        return Vec::new();
    };
    creatures_in_range(ctx, run.map_id, run.instance_id, center, nearby)
}

pub(super) fn creatures_in_range(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    center: SearchCenter,
    nearby: RelayNearby,
) -> Vec<u64> {
    let radius = nearby.radius_yd as f32;
    // Search the entry index so a large creature whose center lies beyond
    // the usual grid padding can still intersect the requested radius.
    nearest_first(
        ctx.db
            .game_world_entity()
            .by_entry()
            .filter(nearby.entry)
            .filter(|candidate| {
                candidate.map_id == map
                    && candidate.instance_id == instance
                    && !candidate.is_player()
                    && !candidate.dead
            })
            .filter_map(|candidate| {
                let point = crate::world::position(ctx, &candidate).point();
                let size = crate::combat::reach::bounding_radius(ctx, &candidate);
                Some((center.distance(point, size, radius)?, candidate.guid))
            })
            .collect(),
    )
}

/// vmangos `FindNearestCreature` and `FindNearestGameObject` take the closest; guid breaks ties.
fn nearest_first(mut candidates: Vec<(f32, u64)>) -> Vec<u64> {
    candidates.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    candidates.dedup_by_key(|candidate| candidate.1);
    candidates.into_iter().map(|(_, guid)| guid).collect()
}

fn door_guid(timer: RelayObjectTimer, source: u64, target: u64) -> u64 {
    if timer.gameobject_guid != 0 {
        timer.gameobject_guid
    } else if crate::gameobject::is_gameobject_guid(target) {
        target
    } else if crate::gameobject::is_gameobject_guid(source) {
        source
    } else {
        0
    }
}

fn switch_door(
    ctx: &ReducerContext,
    scope: (u32, u64),
    timer: RelayObjectTimer,
    source: u64,
    target: u64,
    open: bool,
) -> Result<(), String> {
    let guid = door_guid(timer, source, target);
    if guid == 0 {
        return Err("missing door participant".into());
    }
    crate::gameobject::switch_door_from_relay(ctx, scope, guid, timer.secs, target, open)
}

fn remove_source(ctx: &ReducerContext, scope: (u32, u64), guid: u64) -> Result<(), String> {
    if crate::gameobject::is_gameobject_guid(guid) {
        let object = ctx
            .db
            .game_gameobject()
            .guid()
            .find(guid)
            .filter(|go| !go.despawned && (go.map_id, go.instance_id) == scope)
            .ok_or("missing removal source")?;
        crate::gameobject::script::queue_removal(ctx, &object);
        return Ok(());
    }
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|unit| !unit.is_player() && (unit.map_id, unit.instance_id) == scope)
        .ok_or("removal needs a creature or gameobject")?;
    // AddObjectToRemoveList leaves the source available until this script batch ends. It records no
    // death, so a living creature gets the time that `time::timer_never` stands for.
    super::mobility::schedule_despawn(ctx, guid, 1, u32::MAX)
}

pub(super) fn direct_object_command(
    ctx: &ReducerContext,
    source: u64,
    selected: u64,
    command: super::ObjectCommand,
) -> Result<(), String> {
    use super::ObjectCommand;
    let (map, instance, _) =
        crate::map_event::locate(ctx, source).ok_or("missing object command source")?;
    let scope = (map, instance);
    let resolve = |selector| -> Result<u64, String> {
        match selector {
            RelaySubject::Source => Ok(source),
            RelaySubject::Selected if crate::gameobject::is_gameobject_guid(selected) => {
                Ok(selected)
            }
            RelaySubject::GameObjectGuid(spawn) => {
                Ok(crate::gameobject::spawn_in(ctx, spawn, scope.1))
            }
            RelaySubject::NearbyGameObject(nearby) => objects_in_range(
                ctx,
                scope,
                SearchCenter::unit(ctx, &crate::helpers::live_entity(ctx, source)?),
                nearby,
            )
            .into_iter()
            .next()
            .ok_or_else(|| "missing nearby gameobject".into()),
            _ => Err("expected gameobject selector".into()),
        }
    };
    let final_source = |selector| -> Result<u64, String> {
        let guid = match selector {
            RelaySubject::Selected => selected,
            RelaySubject::CreatureGuid(spawn) => local_creature(ctx, scope, spawn),
            RelaySubject::NearbyCreature(nearby) => creatures_in_range(
                ctx,
                scope.0,
                scope.1,
                SearchCenter::unit(ctx, &crate::helpers::live_entity(ctx, source)?),
                nearby,
            )
            .into_iter()
            .next()
            .ok_or("missing nearby creature")?,
            _ => resolve(selector)?,
        };
        let present = if crate::gameobject::is_gameobject_guid(guid) {
            ctx.db
                .game_gameobject()
                .guid()
                .find(guid)
                .is_some_and(|go| !go.despawned && (go.map_id, go.instance_id) == scope)
        } else {
            ctx.db
                .game_world_entity()
                .guid()
                .find(guid)
                .is_some_and(|unit| (unit.map_id, unit.instance_id) == scope)
        };
        present
            .then_some(guid)
            .ok_or_else(|| "missing object command source".into())
    };
    match command {
        ObjectCommand::Remove(selector) => remove_source(ctx, scope, final_source(selector)?),
        ObjectCommand::Summon(action) => action.summon.place(ctx, final_source(action.selector)?),
        ObjectCommand::Selected(action) => {
            action.apply(ctx, scope, source, resolve(RelaySubject::Selected)?)
        }
        ObjectCommand::Resolved(command) => command.apply(ctx, scope, source, selected),
        ObjectCommand::Reset(RelaySubject::Selected) => {
            let object = if crate::gameobject::is_gameobject_guid(selected) {
                selected
            } else {
                source
            };
            crate::gameobject::reset_from_relay_in(ctx, scope, object)
        }
        ObjectCommand::Activate(RelaySubject::Selected)
            if crate::gameobject::is_gameobject_guid(source) =>
        {
            crate::gameobject::activate_from_relay(ctx, selected, source)
        }
        ObjectCommand::CloseDoor(timer) => switch_door(ctx, scope, timer, source, selected, false),
        ObjectCommand::OpenDoor(door) | ObjectCommand::CloseSelectedDoor(door) => {
            let target = if door.selector == RelaySubject::Selected {
                selected
            } else {
                resolve(door.selector)?
            };
            switch_door(
                ctx,
                scope,
                door.timer,
                source,
                target,
                matches!(command, ObjectCommand::OpenDoor(_)),
            )
        }
        ObjectCommand::Reset(selector) => {
            crate::gameobject::reset_from_relay_in(ctx, scope, resolve(selector)?)
        }
        ObjectCommand::Activate(selector) => {
            crate::gameobject::activate_from_relay(ctx, source, resolve(selector)?)
        }
    }
}

pub(super) fn objects_in_range(
    ctx: &ReducerContext,
    (map, instance): (u32, u64),
    center: SearchCenter,
    nearby: RelayNearby,
) -> Vec<u64> {
    let radius = nearby.radius_yd as f32;
    let mut candidates = Vec::new();
    visit_objects(ctx, (map, instance), &center, radius, |object| {
        if object.template_entry == nearby.entry {
            let point = (object.x, object.y, object.z);
            if let Some(distance) = center.distance(point, OBJECT_RADIUS, radius) {
                candidates.push((distance, object.guid));
            }
        }
    });
    nearest_first(candidates)
}

fn visit_objects(
    ctx: &ReducerContext,
    (map, instance): (u32, u64),
    center: &SearchCenter,
    radius: f32,
    mut visit: impl FnMut(crate::gameobject::GameObject),
) {
    let at = &center.position;
    let range = radius + center.radius + OBJECT_RADIUS;
    let objects = ctx.db.game_gameobject();
    if !crate::helpers::within_area_cell_limit(at.x, at.y, range) {
        for object in objects.by_cell().filter((map, instance)) {
            if !object.despawned {
                visit(object);
            }
        }
        return;
    }
    let (gx0, gx1, gy0, gy1) = lyracore_shared::spatial::covering_cell_box(at.x, at.y, range);
    for gx in gx0..=gx1 {
        for gy in gy0..=gy1 {
            let cell = lyracore_shared::spatial::grid_cell_id(gx, gy);
            for object in objects.by_cell().filter((map, instance, cell)) {
                if !object.despawned {
                    visit(object);
                }
            }
        }
    }
}

fn distance_sq(first: (f32, f32, f32), second: (f32, f32, f32)) -> f32 {
    let (dx, dy, dz) = (first.0 - second.0, first.1 - second.1, first.2 - second.2);
    dx * dx + dy * dy + dz * dz
}

fn participant_position(ctx: &ReducerContext, guid: u64) -> Result<(f32, f32, f32), String> {
    if let Some(entity) = script_unit(ctx, guid) {
        return Ok(crate::world::position(ctx, &entity).point());
    }
    ctx.db
        .game_gameobject()
        .guid()
        .find(guid)
        .map(|object| (object.x, object.y, object.z))
        .ok_or_else(|| format!("relay participant {guid} has no position"))
}

fn dynamic_destination(
    source: (f32, f32, f32),
    target: (f32, f32, f32),
    minimum_distance_yd: u32,
    maximum_distance_yd: u32,
    fixed_distance_yd: u32,
    state: &mut u64,
) -> (f32, f32, f32) {
    if maximum_distance_yd == 0 {
        if fixed_distance_yd == 0 {
            return target;
        }
        let angle = (target.1 - source.1).atan2(target.0 - source.0);
        return (
            target.0 - angle.cos() * fixed_distance_yd as f32,
            target.1 - angle.sin() * fixed_distance_yd as f32,
            target.2,
        );
    }
    let (roll, next) = next_random(*state);
    *state = next;
    let span = maximum_distance_yd.saturating_sub(minimum_distance_yd);
    let distance = minimum_distance_yd + (roll as u32 % span.saturating_add(1));
    let angle = (target.1 - source.1).atan2(target.0 - source.0);
    (
        target.0 - angle.cos() * distance as f32,
        target.1 - angle.sin() * distance as f32,
        target.2,
    )
}

fn schedule_run(ctx: &ReducerContext, run_id: u64, due_ms: u64) {
    let table = ctx.db.game_creature_ai_relay_continuation();
    for row in table.by_run().filter(&run_id).collect::<Vec<_>>() {
        table.scheduled_id().delete(row.scheduled_id);
    }
    let due = Timestamp::from_micros_since_unix_epoch(
        i64::try_from(due_ms.saturating_mul(1000)).unwrap_or(i64::MAX),
    );
    table.insert(RelayContinuation {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, due),
        run_id,
    });
}

#[reducer]
pub fn resume_relay_run(ctx: &ReducerContext, continuation: RelayContinuation) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    if let Err(error) = advance_run(ctx, continuation.run_id) {
        cancel_run_tree(ctx, continuation.run_id);
        reap_unused_definitions(ctx);
        spacetimedb::log::error!("{error}");
    }
}

fn remove_run(ctx: &ReducerContext, run_id: u64) {
    let continuations = ctx.db.game_creature_ai_relay_continuation();
    for row in continuations.by_run().filter(&run_id).collect::<Vec<_>>() {
        continuations.scheduled_id().delete(row.scheduled_id);
    }
    ctx.db.game_creature_ai_relay_run().id().delete(run_id);
}

fn abort_script_runs(ctx: &ReducerContext, failed: &RelayRun) {
    let ended = ctx
        .db
        .game_creature_ai_relay_run()
        .by_source()
        .filter(&failed.source_guid)
        .filter(|run| {
            run.relay_id == failed.relay_id
                && run.selected_guid == failed.selected_guid
                && (run.map_id, run.instance_id) == (failed.map_id, failed.instance_id)
        })
        .collect::<Vec<_>>();
    for run in &ended {
        remove_run(ctx, run.id);
    }
    reap_after_use(ctx, ended.iter().map(RelayRun::catalogue_use));
}

fn cancel_run_tree(ctx: &ReducerContext, run_id: u64) {
    let children = ctx
        .db
        .game_creature_ai_relay_run()
        .by_parent()
        .filter(&run_id)
        .map(|run| run.id)
        .collect::<Vec<_>>();
    for child in children {
        cancel_run_tree(ctx, child);
    }
    let arrivals = ctx.db.game_creature_ai_relay_arrival();
    for row in arrivals.by_parent_run().filter(&run_id).collect::<Vec<_>>() {
        arrivals.scheduled_id().delete(row.scheduled_id);
    }
    remove_run(ctx, run_id);
}

pub(crate) fn cancel_relay_runs_for_instance(ctx: &ReducerContext, instance_id: u64) {
    use super::mobility::{game_creature_ai_summon_expiry, game_creature_ai_summon_origin};
    let timers = ctx.db.game_creature_ai_summon_expiry();
    for timer in timers
        .waiting_entry()
        .filter(1u32..)
        .filter(|timer| {
            timer
                .waiting
                .as_ref()
                .is_some_and(|spawn| spawn.instance_id == instance_id)
        })
        .collect::<Vec<_>>()
    {
        timers.scheduled_id().delete(timer.scheduled_id);
        ctx.db
            .game_creature_ai_summon_origin()
            .creature_guid()
            .delete(timer.creature_guid);
    }
    let mut ended = Vec::new();
    for run in ctx
        .db
        .game_creature_ai_relay_run()
        .by_instance()
        .filter(&instance_id)
        .collect::<Vec<_>>()
    {
        ended.push(run.catalogue_use());
        cancel_run_tree(ctx, run.id);
    }
    let arrivals = ctx.db.game_creature_ai_relay_arrival();
    for row in arrivals
        .by_instance()
        .filter(&instance_id)
        .collect::<Vec<_>>()
    {
        ended.push(row.catalogue_use());
        arrivals.scheduled_id().delete(row.scheduled_id);
    }
    crate::gameobject::clear_relay_trap_cooldowns_for_instance(ctx, instance_id);
    crate::creatures::clear_gossip_menu_overrides_for_instance(ctx, instance_id);
    crate::world::clear_relay_world_states_for_instance(ctx, instance_id);
    reap_after_use(ctx, ended);
}

/// A replacement life cancels its previous movement, while scripts retain the map guid.
pub(crate) fn cancel_relay_arrivals(ctx: &ReducerContext, source_guid: u64) {
    let arrivals = ctx.db.game_creature_ai_relay_arrival();
    let mut ended = Vec::new();
    for row in arrivals
        .by_source()
        .filter(&source_guid)
        .collect::<Vec<_>>()
    {
        ended.push(row.catalogue_use());
        arrivals.scheduled_id().delete(row.scheduled_id);
    }
    reap_after_use(ctx, ended);
}

pub(crate) fn cancel_relay_runs_for_source(ctx: &ReducerContext, source_guid: u64) {
    if static_source(ctx, source_guid)
        || super::mobility::waiting_summon(ctx, source_guid).is_some()
    {
        cancel_relay_arrivals(ctx, source_guid);
        return;
    }
    let arrivals = ctx.db.game_creature_ai_relay_arrival();
    let mut ended = Vec::new();
    for row in arrivals
        .by_source()
        .filter(&source_guid)
        .filter(|row| source_lifetime_ends(row.lifetime))
        .collect::<Vec<_>>()
    {
        ended.push(row.catalogue_use());
        arrivals.scheduled_id().delete(row.scheduled_id);
    }
    for run in ctx
        .db
        .game_creature_ai_relay_run()
        .by_source()
        .filter(&source_guid)
        .filter(|run| source_lifetime_ends(run.lifetime))
        .collect::<Vec<_>>()
    {
        ended.push(run.catalogue_use());
        cancel_run_tree(ctx, run.id);
    }
    reap_after_use(ctx, ended);
}

/// The relay and the catalogue version that a run or an arrival kept in use.
type CatalogueUse = (u32, u64);

impl RelayRun {
    fn catalogue_use(&self) -> CatalogueUse {
        (self.relay_id, self.catalogue_version)
    }
}

impl RelayArrival {
    fn catalogue_use(&self) -> CatalogueUse {
        (self.relay_id, self.catalogue_version)
    }
}

/// Call after the runs or arrivals behind `ended` are deleted. The end of a use of the current
/// catalogue leaves no definition unused, so only an older one needs the reap.
fn reap_after_use(ctx: &ReducerContext, ended: impl IntoIterator<Item = CatalogueUse>) {
    let definitions = ctx.db.game_creature_ai_relay_definition();
    let outdated = |(relay_id, version): CatalogueUse| {
        !in_current_catalogue(definitions.by_relay().filter(&relay_id), version)
    };
    if ended.into_iter().any(outdated) {
        reap_unused_definitions(ctx);
    }
}

fn in_current_catalogue(
    mut relay_definitions: impl Iterator<Item = RelayDefinition>,
    version: u64,
) -> bool {
    relay_definitions.any(|row| row.current && row.catalogue_version == version)
}

/// Deletes each definition outside the current catalogue whose version nothing uses.
pub(crate) fn reap_unused_definitions(ctx: &ReducerContext) {
    let definitions = ctx.db.game_creature_ai_relay_definition();
    let mut active_catalogues = std::collections::HashSet::new();
    let mut unused = definitions
        .iter()
        .filter(|definition| !definition_is_retained(definition, &active_catalogues))
        .collect::<Vec<_>>();
    if unused.is_empty() {
        return;
    }
    active_catalogues.extend(
        ctx.db
            .game_creature_ai_relay_run()
            .iter()
            .map(|run| run.catalogue_version),
    );
    active_catalogues.extend(
        ctx.db
            .game_creature_ai_relay_arrival()
            .iter()
            .map(|arrival| arrival.catalogue_version),
    );
    unused.retain(|definition| !definition_is_retained(definition, &active_catalogues));
    if unused.is_empty() {
        return;
    }
    for version in ctx
        .db
        .game_creature_ai_definition()
        .iter()
        .flat_map(|definition| definition.rules)
        .flat_map(|rule| rule.instructions)
        .filter_map(|instruction| match instruction {
            super::CreatureInstruction::StartRelay(start) => Some(start.catalogue_version),
            super::CreatureInstruction::RunningSummon(start)
            | super::CreatureInstruction::ScriptedSummon(start) => Some(start.catalogue_version),
            super::CreatureInstruction::StartForAll(start) => Some(start.catalogue_version),
            _ => None,
        })
    {
        active_catalogues.insert(version);
    }
    for definition in unused {
        if !definition_is_retained(&definition, &active_catalogues) {
            definitions.id().delete(definition.id);
        }
    }
}

fn parse_ai_event(value: &str) -> Result<super::AiEventKind, String> {
    use super::AiEventKind::*;
    match value {
        "just-died" => Ok(JustDied),
        "critical-health" => Ok(CriticalHealth),
        "lost-health" => Ok(LostHealth),
        "lost-some-health" => Ok(LostSomeHealth),
        "got-full-health" => Ok(GotFullHealth),
        "custom-a" => Ok(CustomA),
        "custom-b" => Ok(CustomB),
        "crowd-controlled" => Ok(CrowdControlled),
        "custom-c" => Ok(CustomC),
        "custom-d" => Ok(CustomD),
        "custom-e" => Ok(CustomE),
        "custom-f" => Ok(CustomF),
        _ => Err(format!("unknown relay AI event: {value}")),
    }
}

fn parse_bool(value: &str) -> Result<bool, String> {
    match value {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err(format!("invalid relay boolean: {value}")),
    }
}
fn parse_forced_movement(value: &str) -> Result<RelayForcedMovement, String> {
    match value {
        "inherit" => Ok(RelayForcedMovement::Inherit),
        "walk" => Ok(RelayForcedMovement::Walk),
        "run" => Ok(RelayForcedMovement::Run),
        _ => Err(format!("unknown relay forced movement: {value}")),
    }
}
pub(super) fn parse_flag_operation(value: &str) -> Result<RelayFlagOperation, String> {
    match value {
        "add" => Ok(RelayFlagOperation::Add),
        "remove" => Ok(RelayFlagOperation::Remove),
        "toggle" => Ok(RelayFlagOperation::Toggle),
        _ => Err(format!("unknown relay flag operation: {value}")),
    }
}
fn parse_f32(value: &str) -> Result<f32, String> {
    value
        .parse()
        .map_err(|_| format!("invalid relay f32: {value}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_encounter_writes_translate_native_states_and_preserve_squad_signals() {
        use crate::encounter::{
            script::InstanceWrite, EncounterSignal::*, ENCOUNTER_DONE, ENCOUNTER_FAILED,
            ENCOUNTER_IN_PROGRESS,
        };
        for (state, native, signal) in [
            (1, ENCOUNTER_IN_PROGRESS, Begin),
            (2, ENCOUNTER_FAILED, Fail),
            (3, ENCOUNTER_DONE, Complete),
        ] {
            for (name, map, write) in [
                ("darkreaver", 289, InstanceWrite::Darkreaver(native)),
                ("avatar", 109, InstanceWrite::Avatar(signal)),
                ("andorov", 509, InstanceWrite::Andorov(signal)),
            ] {
                assert_eq!(write.encounter_map(), Some(map));
                assert_eq!(
                    parse_instruction(&format!("instance-encounter:{name}:{state}")),
                    Ok(RelayInstruction::InstanceWrite(write))
                );
            }
        }
        assert_eq!(InstanceWrite::Emberseer.encounter_map(), Some(229));
        assert_eq!(
            parse_instruction("instance-encounter:emberseer:3"),
            Ok(RelayInstruction::InstanceWrite(InstanceWrite::Emberseer))
        );
        for invalid in ["emberseer:2", "rajaxx:3", "andorov:4", "avatar:0"] {
            assert!(parse_instruction(&format!("instance-encounter:{invalid}")).is_err());
        }
    }

    #[test]
    fn only_a_version_whose_definition_is_current_is_in_the_current_catalogue() {
        let rows = || {
            let old = RelayDefinition {
                current: false,
                ..definition(1, 10, 100)
            };
            [old, definition(1, 11, 200)].into_iter()
        };
        assert!(in_current_catalogue(rows(), 200));
        assert!(!in_current_catalogue(rows(), 100));
        assert!(!in_current_catalogue(std::iter::empty(), 200));
    }

    #[test]
    fn missing_initial_participants_are_distinct_from_empty_guids() {
        let present = |guid| guid == 42;
        assert!(initial_present(42, 0, present));
        assert!(initial_present(42, 42, present));
        assert!(!initial_present(42, 9, present));
        assert!(!initial_present(9, 42, present));
        let step = parse_step("3000,0,2,source>source,require-initial:7").unwrap();
        assert_eq!(
            step.instruction,
            RelayInstruction::RequireInitial(RelayCondition { condition_id: 7 })
        );
    }

    #[test]
    fn delayed_quest_service_flags_and_percentage_floor_validate_before_execution() {
        for mask in [6, 7, 19] {
            let step = parse_step(&format!(
                "0,0,1,source>optional-selected,modify-npc-flags:{mask}:remove"
            ))
            .unwrap();
            validate_step_capability(1, &step).unwrap();
        }
        assert_eq!(
            parse_instruction("health-floor-percent:5").unwrap(),
            RelayInstruction::HealthFloorPercent(5)
        );
        assert!(parse_instruction("health-floor-percent:101").is_err());
    }

    #[test]
    fn delayed_instance_writes_and_runes_keep_the_resolved_participants() {
        for wire in [
            "instance-guid:148830:0",
            "instance-guid:0:source",
            "eternal-flames:1:1",
            "instance-start:larva",
            "instance-start:aquanis",
            "instance-start:tannin",
        ] {
            let step = parse_step(&format!("0,0,1,selected>source,{wire}")).unwrap();
            assert_eq!(step.participants.source, RelaySubject::Selected);
            assert!(matches!(
                step.instruction,
                RelayInstruction::InstanceWrite(_)
            ));
        }
        let step = parse_step("0,0,1,source>instance-gameobject:175706,set-go-state:0").unwrap();
        assert_eq!(
            step.participants.target,
            RelaySubject::InstanceGameObject(175706)
        );
        assert_eq!(
            step.instruction,
            RelayInstruction::GameObject(GameObjectCommand::SetState(1))
        );
        assert!(parse_step("0,0,1,source>instance-gameobject:bad,set-go-state:0").is_err());
    }
    #[test]
    fn escort_failure_preserves_swapped_participants_for_the_guard() {
        let step = DirectGroup::parse("selected>source/fail-quest:590").unwrap();
        assert_eq!(step.participants.source, RelaySubject::Selected);
        assert_eq!(step.participants.target, RelaySubject::Source);
        assert_eq!(step.command, GroupCommand::FailQuest(590));
        assert!(DirectGroup::parse("selected>source/fail-quest:0").is_err());
    }

    #[test]
    fn creature_groups_share_validation_between_direct_and_delayed_actions() {
        for wire in [
            "join-group:255:1.25:-2",
            "leave-group",
            "load-creature:4294967297:1",
        ] {
            let direct = DirectGroup::parse(&format!("source>optional-selected/{wire}")).unwrap();
            assert_eq!(
                parse_instruction(wire).unwrap(),
                RelayInstruction::CreatureGroup(direct.command)
            );
        }
        for invalid in [
            "join-group:256:0:0",
            "join-group:1:NaN:0",
            "join-group:1:2:random",
            "load-creature:0:0",
            "load-creature:1:2",
        ] {
            assert!(parse_instruction(invalid).is_err());
            assert!(DirectGroup::parse(&format!("source>source/{invalid}")).is_err());
        }
    }

    #[test]
    fn stormwind_patrol_commands_preserve_the_leader_and_fixed_offset() {
        let step = parse_step("0,0,3,creature-guid:79817>source,join-patrol:2.19769:1.9").unwrap();
        assert_eq!(step.participants.source, RelaySubject::CreatureGuid(79817));
        assert_eq!(step.participants.target, RelaySubject::Source);
        let RelayInstruction::JoinPatrol(offset) = step.instruction else {
            panic!("expected a formation slot");
        };
        assert_eq!(f32::from_bits(offset.offset_bits), 2.19769);
        assert_eq!(f32::from_bits(offset.angle_bits), 1.9);
        assert!(!offset.random_angle);
        assert!(parse_instruction("join-patrol:1:random").is_err());
        assert!(parse_instruction("join-patrol:-1:0").is_err());
        assert_eq!(
            parse_instruction("leave-patrol").unwrap(),
            RelayInstruction::LeavePatrol
        );
        assert_eq!(
            parse_instruction("set-pvp:1").unwrap(),
            RelayInstruction::SetPvp(true)
        );
    }

    #[test]
    fn talk_credit_needs_one_player_and_one_speaker_in_either_order() {
        let player = |id| id == 7 || id == 8;
        assert_eq!(talk_pair(7, 12, player), Some((7, 12)));
        assert_eq!(talk_pair(12, 7, player), Some((7, 12)));
        assert_eq!(talk_pair(7, 8, player), None);
        assert_eq!(talk_pair(7, 0, player), None);
        assert_eq!(talk_pair(11, 12, player), None);
    }

    #[test]
    fn barthilas_teleports_inside_his_own_instance_and_faces_the_exit() {
        let RelayInstruction::Teleport(step) =
            parse_instruction("teleport:0:4068.74:-3535.97:122.825:2.47837").unwrap()
        else {
            panic!("expected teleport");
        };
        let mut unit = crate::WorldEntity::blank(11, 329, 77, [0.; 4]);
        unit.leg_ends_ms = 9000;
        step.place_creature(&mut unit, crate::world::MoveClock::At(10));
        assert_eq!((unit.map_id, unit.instance_id), (329, 77));
        let mut expected =
            crate::WorldEntity::blank(11, 329, 77, [4068.74, -3535.97, 122.825, 2.47837]);
        expected.last_move_ms = 10;
        assert!(unit == expected);
        assert!(parse_instruction("teleport:0:NaN:0:1:2").is_err());
    }

    fn step(offset_ms: u32, instruction: RelayInstruction) -> RelayStep {
        RelayStep {
            offset_ms,
            command_priority: 0,
            source_order: 0,
            participants: RelayParticipants {
                source: RelaySubject::Source,
                target: RelaySubject::Selected,
            },
            instruction,
        }
    }

    fn emote(offset_ms: u32) -> RelayStep {
        step(
            offset_ms,
            RelayInstruction::Emote(RelayEmote { emote_ids: vec![1] }),
        )
    }

    fn terminate() -> RelayInstruction {
        RelayInstruction::TerminateInvocation(RelayTerminate {
            subject: RelaySubject::Selected,
            when: RelayTerminateWhen::Missing,
        })
    }

    fn nested(relay_id: u32) -> RelayStep {
        step(0, RelayInstruction::StartRelay(RelayStart { relay_id }))
    }

    fn definition(relay_id: u32, version: u64, catalogue_version: u64) -> RelayDefinition {
        RelayDefinition {
            id: u64::from(relay_id),
            relay_id,
            version,
            catalogue_version,
            current: true,
            concurrency: RelayConcurrency::Parallel,
            lifetime: RelayLifetime::MapOrInstance,
            steps: Vec::new(),
            steps_bsatn_v1: Some(spacetimedb::sats::bsatn::to_vec(&vec![emote(0)]).unwrap()),
        }
    }

    #[test]
    fn pinned_legacy_steps_keep_their_indices_and_nested_subjects_after_reload() {
        let mut old = definition(1, 10, 100);
        old.current = false;
        old.steps_bsatn_v1 = None;
        let nearby = RelayNearby {
            entry: 42,
            radius_yd: 30,
        };
        let first = LegacyRelayStep {
            offset_ms: 0,
            command_priority: 1,
            source_order: 2,
            participants: LegacyRelayParticipants {
                source: LegacyRelaySubject::CreatureGuid(99),
                target: LegacyRelaySubject::Selected,
            },
            instruction: LegacyRelayInstruction::TerminateInvocation(LegacyRelayTerminate {
                subject: LegacyRelaySubject::AllNearbyCreatures(nearby),
                when: RelayTerminateWhen::Missing,
            }),
        };
        let delayed = LegacyRelayStep {
            offset_ms: 500,
            source_order: 3,
            instruction: LegacyRelayInstruction::StartRelay(RelayStart { relay_id: 2 }),
            ..first.clone()
        };
        old.steps = vec![first, delayed];
        assert!(definition_is_retained(
            &old,
            &std::collections::HashSet::from([100])
        ));
        let steps = old.execution_steps().unwrap();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].participants.source, RelaySubject::CreatureGuid(99));
        assert_eq!(steps[0].participants.target, RelaySubject::Selected);
        assert_eq!(
            steps[0].instruction,
            RelayInstruction::TerminateInvocation(RelayTerminate {
                subject: RelaySubject::AllNearbyCreatures(nearby),
                when: RelayTerminateWhen::Missing,
            })
        );
        assert_eq!(step_key(&steps[1]), (500, 1, 3));
        assert_eq!(steps[1].instruction, nested(2).instruction);
    }

    #[test]
    fn imported_steps_round_trip_extended_selectors_and_commands() {
        let packed = "0,0,1,source>selected-random-creature:100:30,join-patrol:2:1~500,0,2,source>source,leave-patrol";
        let version = encoded_definition_version("1", "parallel", "map-or-instance", packed);
        let (mut row, steps) =
            parse_definition(&format!("1@{version}@parallel@map-or-instance@{packed}")).unwrap();
        assert!(row.steps.is_empty());
        assert_eq!(row.execution_steps().unwrap(), steps);
        row.steps_bsatn_v1.as_mut().unwrap().push(0);
        assert!(row.execution_steps().is_err());
    }

    #[test]
    fn interrupt_casts_accepts_zero_or_a_spell_id() {
        for spell in [0, 22313] {
            assert_eq!(
                parse_instruction(&format!("interrupt-casts:{spell}")).unwrap(),
                RelayInstruction::InterruptCasts(spell)
            );
        }
        assert!(parse_instruction("interrupt-casts:-1").is_err());
        for spell in [0, 13236] {
            assert_eq!(
                parse_instruction(&format!("interrupt-casts:{spell}:delayed")).unwrap(),
                RelayInstruction::InterruptDelayedCasts(spell)
            );
        }
        assert!(parse_instruction("interrupt-casts:0:1").is_err());
    }

    #[test]
    fn relay_decodes_object_summons_and_bounds_custom_animations() {
        let RelayInstruction::SummonObject(summon) =
            parse_instruction("summon-object:141980:300:0:-2:0:0").unwrap()
        else {
            panic!("expected object summon")
        };
        assert_eq!((summon.entry, summon.seconds), (141980, 300));
        assert_eq!(
            parse_instruction("custom-anim:0").unwrap(),
            RelayInstruction::CustomAnimation(0)
        );
        assert!(parse_instruction("custom-anim:4").is_err());
    }

    #[test]
    fn sound_checks_the_player_before_distance_and_zone_precedence() {
        use super::super::SoundPlayback::{Direct, Distance, Zone};
        for (flags, expected) in [
            Direct(None),
            Direct(Some(42)),
            Distance(None),
            Distance(Some(42)),
            Zone,
            Zone,
            Distance(None),
            Distance(Some(42)),
        ]
        .into_iter()
        .enumerate()
        {
            let RelayInstruction::PlaySound(sound) =
                parse_instruction(&format!("play-sound:5780:{flags}")).unwrap()
            else {
                panic!("expected play-sound");
            };
            assert_eq!(sound.sound_id, 5780);
            assert_eq!(sound.playback(|| Some(42)), Some(expected));
            assert_eq!(
                sound.playback(|| None),
                (flags & 1 == 0).then_some(expected)
            );
        }
    }

    #[test]
    fn scripted_default_mount_keeps_the_template_reference() {
        assert_eq!(
            parse_instruction("script-display:default-mount:template:101").unwrap(),
            RelayInstruction::ScriptDisplay(crate::creatures::eventai::ScriptDisplay {
                action: crate::creatures::eventai::ScriptDisplayAction::DefaultMount,
                id: 101,
                from_template: true,
            })
        );
        assert!(parse_instruction("script-display:mount:template:0").is_err());
    }

    #[test]
    fn targeted_emotes_reserve_both_the_turn_and_cleanup() {
        let instruction = parse_instruction("targeted-emote:11").unwrap();
        assert_eq!(instruction, RelayInstruction::TargetedEmote(11));
        let mut steps = vec![step(0, instruction); 1024];
        let graph = |steps| std::collections::BTreeMap::from([(1, steps)]);
        assert!(validate_definition_graph(&graph(steps.clone())).is_ok());
        steps.push(emote(1));
        assert!(validate_definition_graph(&graph(steps))
            .unwrap_err()
            .contains("scheduled-work budget"));
    }

    #[test]
    fn mizzle_gossip_can_only_complete_tribute() {
        assert_eq!(
            parse_instruction("notify-encounter:dire-maul-gordok-tribute:complete"),
            Ok(RelayInstruction::CompleteGordokTribute)
        );
        assert!(parse_instruction("notify-encounter:dire-maul-gordok-tribute:begin").is_err());
    }

    #[test]
    fn thekal_relay_records_only_the_death_time() {
        assert_eq!(
            parse_instruction("notify-encounter:zul-gurub-death-time:record-time"),
            Ok(RelayInstruction::RecordThekalDeathTime)
        );
        assert!(parse_instruction("notify-encounter:zul-gurub-death-time:complete").is_err());
    }

    #[test]
    fn the_resurrection_relay_only_accepts_revival() {
        assert_eq!(
            parse_instruction("notify-encounter:scarlet-monastery-mograine:mograine-revived"),
            Ok(RelayInstruction::MograineRevived)
        );
        assert!(parse_instruction("notify-encounter:scarlet-monastery-mograine:complete").is_err());
    }

    #[test]
    fn uldaman_relays_start_only_the_named_encounter() {
        for (name, altar) in [
            ("stone-keepers", UldamanAltar::StoneKeepers),
            ("archaedas", UldamanAltar::Archaedas),
        ] {
            let wire = format!("notify-encounter:uldaman-{name}");
            assert_eq!(
                parse_instruction(&format!("{wire}:begin")),
                Ok(RelayInstruction::UldamanAltar(altar))
            );
            assert!(parse_instruction(&format!("{wire}:complete")).is_err());
        }
    }

    #[test]
    fn tomb_gossip_can_begin_but_cannot_award_completion() {
        assert_eq!(
            parse_instruction("notify-encounter:blackrock-depths-tomb-of-seven:begin"),
            Ok(RelayInstruction::BeginTombOfSeven)
        );
        assert!(
            parse_instruction("notify-encounter:blackrock-depths-tomb-of-seven:complete").is_err()
        );
    }

    #[test]
    fn respawn_uses_the_step_source_and_requires_an_even_alive_flag() {
        assert_eq!(
            parse_instruction("respawn-creature:1").unwrap(),
            RelayInstruction::RespawnCreature(true)
        );
        assert!(parse_instruction("respawn-creature:2").is_err());
        assert!(parse_instruction("respawn-creature").is_err());
    }

    #[test]
    fn delayed_evade_and_return_home_are_distinct_commands() {
        assert_eq!(
            parse_instruction("evade:0").unwrap(),
            RelayInstruction::Evade
        );
        assert_eq!(
            parse_instruction("move-home").unwrap(),
            RelayInstruction::MoveHome
        );
        assert!(parse_instruction("evade:1").is_err());
    }

    #[test]
    fn delayed_home_and_movement_changes_use_the_same_operations_as_eventai() {
        use super::super::{
            DefaultMovement, HomePosition, IdleMovementIntent, MovementOperation,
            RandomMovementIntent,
        };
        assert_eq!(
            parse_instruction("set-home:reset").unwrap(),
            RelayInstruction::ScriptMovement(MovementOperation::SetHome(HomePosition::Reset))
        );
        assert_eq!(
            parse_instruction("default-movement:0:random:8").unwrap(),
            RelayInstruction::ScriptMovement(MovementOperation::SetDefault(DefaultMovement {
                idle: IdleMovementIntent::RandomAroundHomePosition(RandomMovementIntent {
                    radius_yd: 8
                }),
                always_replace: false,
            }))
        );
        assert!(parse_instruction("default-movement:0:patrol:8").is_err());
    }

    #[test]
    fn start_waypoints_uses_a_spawn_override_and_a_noninitial_point() {
        assert_eq!(
            parse_instruction("start-waypoints:1:2:0:0:11006:0").unwrap(),
            RelayInstruction::StartWaypoints(super::super::StartWaypoints {
                origin: 1,
                point: 2,
                delay_ms: 0,
                repeat: false,
                guid: 11006,
                entry: 0,
            })
        );
    }

    #[test]
    fn a_cast_options_step_reads_the_forced_flag_from_its_sixth_field() {
        assert!(matches!(
            parse_instruction("cast-options:42:0:0:0:0:1"),
            Ok(RelayInstruction::ForcedCastWithOptions(cast))
                if cast.spell_id == 42
                    && cast.start_mode == super::super::SpellStartMode::Direct
                    && !cast.interrupt_previous
                    && !cast.aura_absent
                    && !cast.target_must_be_casting
        ));
        assert!(matches!(
            parse_instruction("cast-options:42:1:1:1:1:0"),
            Ok(RelayInstruction::CastWithOptions(_))
        ));
        assert!(parse_instruction("cast-options:42:1:1:0:0").is_err());
    }

    #[test]
    fn a_spell_list_step_needs_one_choice_per_percentile_including_clears() {
        let ids = ["0"; 100].join(".");
        assert_eq!(
            parse_instruction(&format!("spell-list:{ids}")).unwrap(),
            RelayInstruction::SetSpellList(vec![0; 100])
        );
        assert!(parse_instruction("spell-list:23").is_err());
        assert!(parse_instruction(&format!("spell-list:{ids}.23")).is_err());
    }

    #[test]
    fn map_event_graph_requires_both_callbacks_and_skips_unchanged_fields() {
        let start = parse_instruction("map-event:61:0:200:0:0:0:2:0:3").unwrap();
        let edit = parse_instruction("map-event:69:0:0:0:0:-1:-1:-1:0").unwrap();
        let mut graph =
            std::collections::BTreeMap::from([(1, vec![step(0, start)]), (2, vec![step(0, edit)])]);
        assert!(validate_definition_graph(&graph)
            .unwrap_err()
            .contains("dependency 3 is missing"));
        graph.insert(3, vec![emote(0)]);
        validate_definition_graph(&graph).unwrap();
    }

    #[test]
    fn editing_a_wave_does_not_double_the_remaining_wave_graph() {
        let start = parse_instruction("map-event:61:15391:180:0:0:0:2:0:3").unwrap();
        let edit = parse_instruction("map-event:69:15391:0:0:0:0:2:15391:3").unwrap();
        let graph = std::collections::BTreeMap::from([
            (1, vec![step(0, start), step(0, edit)]),
            (2, vec![emote(0); 1500]),
            (3, vec![emote(0); 1500]),
        ]);
        validate_definition_graph(&graph).unwrap();
    }

    #[test]
    fn weighted_script_dependencies_are_checked_once_per_distinct_choice() {
        let choices = step(
            0,
            RelayInstruction::StartChoices(RelayChoices {
                relay_ids: vec![2, 2, 0],
            }),
        );
        let graph =
            std::collections::BTreeMap::from([(1, vec![choices.clone()]), (2, vec![emote(0)])]);
        validate_definition_graph(&graph).unwrap();
        assert!(
            validate_definition_graph(&std::collections::BTreeMap::from([(1, vec![choices])]))
                .unwrap_err()
                .contains("dependency 2 is missing")
        );
        let cycle = std::collections::BTreeMap::from([(
            1,
            vec![step(
                0,
                RelayInstruction::StartChoices(RelayChoices {
                    relay_ids: vec![0, 1],
                }),
            )],
        )]);
        assert!(validate_definition_graph(&cycle)
            .unwrap_err()
            .contains("cycle"));
    }

    #[test]
    fn weighted_scripts_keep_the_existing_depth_and_work_budgets() {
        let mut graph = std::collections::BTreeMap::new();
        for id in 1..=17 {
            graph.insert(
                id,
                if id == 17 {
                    vec![emote(0)]
                } else {
                    vec![step(
                        0,
                        RelayInstruction::StartChoices(RelayChoices {
                            relay_ids: vec![id + 1],
                        }),
                    )]
                },
            );
        }
        assert!(validate_definition_graph(&graph)
            .unwrap_err()
            .contains("depth exceeds 16"));
        graph = std::collections::BTreeMap::from([(1, vec![emote(0); 4097])]);
        assert!(validate_definition_graph(&graph)
            .unwrap_err()
            .contains("4096-step"));
        graph = std::collections::BTreeMap::from([(1, vec![emote(1); 2049])]);
        assert!(validate_definition_graph(&graph)
            .unwrap_err()
            .contains("2048 scheduled-work"));
        graph = std::collections::BTreeMap::from([(
            1,
            vec![step(
                0,
                RelayInstruction::StartChoices(RelayChoices {
                    relay_ids: vec![0; 101],
                }),
            )],
        )]);
        assert!(validate_definition_graph(&graph)
            .unwrap_err()
            .contains("1..=100"));
    }

    #[test]
    fn execution_order_uses_priority_then_source_order_at_equal_time() {
        let mut steps = [
            RelayStep {
                offset_ms: 20,
                command_priority: 2,
                source_order: 3,
                participants: RelayParticipants {
                    source: RelaySubject::Source,
                    target: RelaySubject::Selected,
                },
                instruction: terminate(),
            },
            RelayStep {
                offset_ms: 20,
                command_priority: 1,
                source_order: 9,
                participants: RelayParticipants {
                    source: RelaySubject::Source,
                    target: RelaySubject::Selected,
                },
                instruction: terminate(),
            },
            RelayStep {
                offset_ms: 20,
                command_priority: 1,
                source_order: 2,
                participants: RelayParticipants {
                    source: RelaySubject::Source,
                    target: RelaySubject::Selected,
                },
                instruction: terminate(),
            },
        ];
        steps.sort_by_key(step_key);
        assert_eq!(
            steps
                .iter()
                .map(|step| (step.command_priority, step.source_order))
                .collect::<Vec<_>>(),
            vec![(1, 2), (1, 9), (2, 3)]
        );
    }

    #[test]
    fn zone_starts_can_lose_the_speaker_but_still_require_explicit_searches() {
        let resolve = |pair| {
            resolve_zone_participants(parse_participants(pair).unwrap(), |_| Err("missing".into()))
        };
        assert_eq!(resolve("source>source").unwrap(), [(0, 0)]);
        assert!(resolve("source>nearby-creature:42:10").is_err());
    }

    #[test]
    fn area_starts_cannot_bypass_graph_checks() {
        let start = step(0, parse_instruction("start-for-all:2:2:8585:50").unwrap());
        let mut graph = std::collections::BTreeMap::from([(1, vec![start])]);
        assert!(validate_definition_graph(&graph)
            .unwrap_err()
            .contains("dependency 2 is missing"));
        graph.insert(2, vec![nested(1)]);
        assert!(validate_definition_graph(&graph)
            .unwrap_err()
            .contains("relay cycle"));
    }

    #[test]
    fn graph_validation_refuses_missing_dependencies_and_cycles() {
        let missing = std::collections::BTreeMap::from([(1, vec![nested(2)])]);
        assert!(validate_definition_graph(&missing)
            .unwrap_err()
            .contains("dependency 2 is missing"));

        let cycle = std::collections::BTreeMap::from([(1, vec![nested(2)]), (2, vec![nested(1)])]);
        assert!(validate_definition_graph(&cycle)
            .unwrap_err()
            .contains("relay cycle: 1 -> 2 -> 1"));
    }

    #[test]
    fn empty_catalogue_is_a_valid_replacement_graph() {
        let graph = std::collections::BTreeMap::new();
        assert!(validate_definition_graph(&graph).is_ok());
    }

    #[test]
    fn graph_budget_counts_every_nested_invocation() {
        let graph = std::collections::BTreeMap::from([
            (1, vec![nested(2), nested(2), nested(2)]),
            (2, vec![emote(0); 2_048]),
        ]);
        assert!(validate_definition_graph(&graph)
            .unwrap_err()
            .contains("4096-step budget"));

        let scheduled = std::collections::BTreeMap::from([
            (1, vec![nested(2), nested(2)]),
            (2, vec![emote(1); 1_025]),
        ]);
        assert!(validate_definition_graph(&scheduled)
            .unwrap_err()
            .contains("2048 scheduled-work budget"));
    }

    #[test]
    fn loader_accepts_bound_leaf_capabilities() {
        let graph = std::collections::BTreeMap::from([(
            1,
            vec![step(
                0,
                RelayInstruction::CastSpell(RelayCastSpell {
                    spell_ids: vec![1],
                    triggered: false,
                }),
            )],
        )]);
        assert!(validate_definition_graph(&graph).is_ok());
    }

    #[test]
    fn door_commands_prefer_the_named_spawn_then_the_target_then_the_source() {
        let source = crate::gameobject::gameobject_guid(17);
        let target = crate::gameobject::gameobject_guid(18);
        let mut timer = RelayObjectTimer {
            gameobject_guid: 0,
            secs: 3,
        };
        assert_eq!(door_guid(timer, 1, 2), 0);
        assert_eq!(door_guid(timer, source, 0), source);
        assert_eq!(door_guid(timer, source, target), target);
        timer.gameobject_guid = crate::gameobject::gameobject_guid(19);
        assert_eq!(door_guid(timer, source, target), timer.gameobject_guid);
    }

    #[test]
    fn object_steps_keep_the_timer_and_accept_a_final_swap() {
        assert_eq!(
            parse_instruction("close-door:55:7200"),
            Ok(RelayInstruction::CloseDoor(RelayObjectTimer {
                gameobject_guid: 55,
                secs: 7200,
            }))
        );
        for wire in ["activate-object:use", "reset-door-or-button"] {
            let mut object = step(0, parse_instruction(wire).unwrap());
            assert!(validate_step_capability(1, &object).is_ok());
            object.participants.target = RelaySubject::Source;
            assert!(validate_step_capability(1, &object).is_err());
            object.participants.source = RelaySubject::GameObjectGuid(55);
            assert!(validate_step_capability(1, &object).is_ok());
        }
    }

    #[test]
    fn area_child_activation_accepts_both_inherited_participant_orders() {
        let start =
            parse_step("4000,0,1,source>optional-selected,start-for-all:1589103:0:0:25").unwrap();
        for pair in ["source>optional-selected", "selected>source"] {
            let activate = parse_step(&format!("0,0,1,{pair},activate-object:use")).unwrap();
            let graph = std::collections::BTreeMap::from([
                (1589101, vec![start.clone()]),
                (1589103, vec![activate]),
            ]);
            assert!(validate_definition_graph(&graph).is_ok());
        }
    }

    #[test]
    fn loader_accepts_activate_object_owner() {
        let mut activate = step(0, RelayInstruction::ActivateObject(RelayActivateObject));
        activate.participants.target = RelaySubject::NearbyGameObject(RelayNearby {
            entry: 180_391,
            radius_yd: 5,
        });
        let graph = std::collections::BTreeMap::from([(1, vec![activate])]);
        assert!(validate_definition_graph(&graph).is_ok());
    }

    #[test]
    fn arrival_relays_are_graph_dependencies_and_scheduled_work() {
        let arrival = |relay_id| {
            step(
                0,
                RelayInstruction::MoveDynamic(RelayDynamicMove {
                    minimum_distance_yd: 0,
                    maximum_distance_yd: 0,
                    fixed_distance_yd: 1,
                    movement: RelayForcedMovement::Run,
                    arrival_relay_id: relay_id,
                }),
            )
        };
        let missing = std::collections::BTreeMap::from([(1, vec![arrival(20)])]);
        assert!(validate_definition_graph(&missing)
            .unwrap_err()
            .contains("dependency 20 is missing"));

        let cycle =
            std::collections::BTreeMap::from([(1, vec![arrival(20)]), (20, vec![arrival(1)])]);
        assert!(validate_definition_graph(&cycle)
            .unwrap_err()
            .contains("relay cycle: 1 -> 20 -> 1"));

        let mut scheduled_steps = vec![arrival(2)];
        scheduled_steps.extend(vec![emote(1); 2_048]);
        let scheduled =
            std::collections::BTreeMap::from([(1, scheduled_steps), (2, vec![emote(0)])]);
        assert!(validate_definition_graph(&scheduled)
            .unwrap_err()
            .contains("scheduled-work budget"));
    }

    #[test]
    fn closure_wire_shapes_are_source_specific() {
        assert_eq!(
            parse_instruction("activate-object:use").unwrap(),
            RelayInstruction::ActivateObject(RelayActivateObject)
        );
        assert!(parse_instruction("activate-object:0:0").is_err());
        assert_eq!(
            parse_instruction("update-creature-template:12299").unwrap(),
            RelayInstruction::UpdateCreatureTemplate(RelayTemplateUpdate { entry: 12299 })
        );
        assert!(parse_instruction("update-creature-template:12299:0").is_err());
        assert_eq!(
            parse_instruction("set-movement:random-home:20:walk").unwrap(),
            RelayInstruction::SetMovement(RelaySetMovement {
                idle: RelayMovement::RandomAroundHome(RelayRandomMovement { radius_yd: 20 }),
                forced: RelayForcedMovement::Walk,
            })
        );
        assert_eq!(
            parse_instruction("move-dynamic:0:0:1:run:20").unwrap(),
            RelayInstruction::MoveDynamic(RelayDynamicMove {
                minimum_distance_yd: 0,
                maximum_distance_yd: 0,
                fixed_distance_yd: 1,
                movement: RelayForcedMovement::Run,
                arrival_relay_id: 20,
            })
        );
        assert_eq!(
            parse_instruction("set-world-state:-1:-2").unwrap(),
            RelayInstruction::SetWorldState(RelayWorldState {
                world_state_id: -1,
                value: -2,
            })
        );
    }

    fn summon(limit: Option<RelaySummonLimit>, relay_id: u32) -> RelayInstruction {
        RelayInstruction::Summon(RelaySummon {
            spawn: RelaySpawnCreature {
                entry: 2044,
                despawn_ms: 300_000,
                x: -10953.3,
                y: 1568.47,
                z: 46.978,
                orientation: 3.392,
                active: false,
                run_by_default: true,
            },
            despawn: crate::creatures::eventai::mobility::SummonDespawn::TimedOrDead,
            limit,
            relay_id,
            attack_target: SummonAttack::Provided,
            null_ai: false,
        })
    }

    #[test]
    fn muglash_waves_attack_the_summoner_or_controller_without_retargeting_the_child() {
        let RelayInstruction::Summon(step) =
            parse_instruction("summon:3713:60000:0:1:1:2:3:0:timed-or-dead:0:0:1:0:0:8").unwrap()
        else {
            panic!()
        };
        assert_eq!(step.attack_target, SummonAttack::OwnerOrSelf);
    }

    #[test]
    fn script_summons_and_moves_parse_their_wire_shapes() {
        let null_ai =
            parse_instruction("summon:10936:6000:0:0:1:2:3:4:timed:1:30:1:1:10936:0:null-ai")
                .unwrap();
        assert!(matches!(
            null_ai,
            RelayInstruction::Summon(RelaySummon {
                null_ai: true,
                attack_target: SummonAttack::None,
                relay_id: 10936,
                ..
            })
        ));
        assert_eq!(
            parse_instruction(
                "summon:2044:300000:0:1:-10953.3:1568.47:46.978:3.392:timed-or-dead:0:0:0:0:0:1"
            )
            .unwrap(),
            summon(None, 0)
        );
        assert!(parse_instruction(
            "summon:2044:300000:0:1:-10953.3:1568.47:46.978:3.392:forever:0:0:0:0:0:1"
        )
        .unwrap_err()
        .contains("despawn rule"));
        assert_eq!(
            parse_instruction(
                "summon:2044:300000:0:1:-10953.3:1568.47:46.978:3.392:timed-or-dead:2:50:1:0:314:1"
            )
            .unwrap(),
            summon(
                Some(RelaySummonLimit {
                    count: 2,
                    distance_yd: 50,
                    temporary_only: true,
                    count_dead: false,
                }),
                314
            )
        );
        assert!(matches!(
            parse_instruction("move-inform:7:run:1:2:3:none:1800:path"),
            Ok(RelayInstruction::MoveInform(RelayMoveInform {
                point: 7,
                ..
            }))
        ));
        assert_eq!(
            parse_instruction("move:run:1:2:3:none:1800:path").unwrap(),
            RelayInstruction::Move(RelayMove {
                coordinates: MoveCoordinates::Fixed,
                forced: false,
                movement: RelayForcedMovement::Run,
                x: 1.0,
                y: 2.0,
                z: 3.0,
                facing: None,
                travel_ms: 1800,
                pathfinding: true,
                route_options: 0,
            })
        );
        assert_eq!(
            parse_instruction("move:inherit:1:2:3:4.5:0:straight").unwrap(),
            RelayInstruction::Move(RelayMove {
                coordinates: MoveCoordinates::Fixed,
                forced: false,
                movement: RelayForcedMovement::Inherit,
                x: 1.0,
                y: 2.0,
                z: 3.0,
                facing: Some(4.5),
                travel_ms: 0,
                pathfinding: false,
                route_options: 0,
            })
        );
        assert_eq!(
            parse_instruction("turn-to-target").unwrap(),
            RelayInstruction::TurnToTarget
        );
    }

    #[test]
    fn a_summons_script_is_a_graph_dependency() {
        let missing = std::collections::BTreeMap::from([(1, vec![step(0, summon(None, 20))])]);
        assert!(validate_definition_graph(&missing)
            .unwrap_err()
            .contains("dependency 20 is missing"));
        let present = std::collections::BTreeMap::from([
            (1, vec![step(0, summon(None, 20))]),
            (20, vec![emote(0)]),
        ]);
        assert!(validate_definition_graph(&present).is_ok());
        let cycle = std::collections::BTreeMap::from([(1, vec![step(0, summon(None, 1))])]);
        assert!(validate_definition_graph(&cycle)
            .unwrap_err()
            .contains("relay cycle: 1 -> 1"));
    }

    #[test]
    fn a_summon_limit_needs_a_count_and_a_delayed_despawn_needs_a_creature() {
        let none = RelaySummonLimit {
            count: 0,
            distance_yd: 0,
            temporary_only: false,
            count_dead: false,
        };
        let graph = std::collections::BTreeMap::from([(1, vec![step(0, summon(Some(none), 0))])]);
        assert!(validate_definition_graph(&graph)
            .unwrap_err()
            .contains("limits a summon to no creature"));
        let despawn =
            |instruction| std::collections::BTreeMap::from([(1, vec![step(0, instruction)])]);
        let delay = RelayDelay { delay_ms: 1000 };
        assert!(
            validate_definition_graph(&despawn(RelayInstruction::DespawnSource(delay))).is_ok()
        );
        assert!(
            validate_definition_graph(&despawn(RelayInstruction::DespawnGameObject(delay)))
                .unwrap_err()
                .contains("delayed-despawn authority")
        );
    }

    // vmangos ScriptCommand_SummonCreature searches `(GetDistance(x, y, z) + 50.0f) * 2`.
    #[test]
    fn a_summon_limit_without_a_distance_searches_from_the_summon_point() {
        assert_eq!(summon_limit_radius(0, 10.0), 120.0);
        assert_eq!(summon_limit_radius(0, 0.0), 100.0);
        assert_eq!(summon_limit_radius(300, 10.0), 300.0);
    }

    #[test]
    fn script_searches_rank_by_surface_distance_and_exclude_the_outer_boundary() {
        let center = SearchCenter {
            position: crate::world::Position {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                orientation: 0.0,
            },
            radius: 0.5,
        };
        assert_eq!(center.distance((0.0, 0.0, 6.0), 0.5, 5.0), None);
        assert_eq!(center.distance((0.0, 0.0, 5.5), 1.5, 5.0), Some(3.5));
        assert_eq!(center.distance((5.0, 0.0, 0.0), 0.5, 5.0), Some(4.0));
        assert_eq!(
            center.distance((0.5, 0.0, 0.0), OBJECT_RADIUS, 5.0),
            Some(0.0)
        );
    }

    #[test]
    fn the_nearest_candidate_comes_first_and_the_lower_guid_wins_a_tie() {
        assert_eq!(
            nearest_first(vec![(9.0, 3), (1.0, 8), (4.0, 5), (1.0, 7)]),
            vec![7, 8, 5, 3]
        );
        assert_eq!(nearest_first(Vec::new()), Vec::<u64>::new());
    }

    #[test]
    fn relay_random_states_follow_the_splitmix64_reference_sequence() {
        assert_eq!(
            next_random(0),
            (0xE220_A839_7B1D_CDAF, 0x9E37_79B9_7F4A_7C15)
        );
        assert_eq!(
            next_random(0x9E37_79B9_7F4A_7C15),
            (0x6E78_9E6A_A1B9_65F4, 0x3C6E_F372_FE94_F82A)
        );
        assert_eq!(next_random(0x3C6E_F372_FE94_F82A).0, 0x06C4_5D18_8009_454F);
    }

    #[test]
    fn a_choice_spends_one_draw_unless_there_is_only_one_option() {
        let mut state = 0;
        assert_eq!(choose(&[10, 20, 30], &mut state), 20);
        assert_eq!(state, 0x9E37_79B9_7F4A_7C15);
        assert_eq!(choose(&[10, 20, 30], &mut state), 10);
        let mut single = 5;
        assert_eq!(choose(&[42], &mut single), 42);
        assert_eq!(single, 5);
    }

    #[test]
    fn concurrency_dispositions_are_deterministic() {
        assert_eq!(
            start_disposition(RelayConcurrency::Parallel, vec![8, 3]),
            RelayStartDisposition::Start
        );
        assert_eq!(
            start_disposition(RelayConcurrency::IgnoreIfRunning, vec![]),
            RelayStartDisposition::Start
        );
        assert_eq!(
            start_disposition(RelayConcurrency::IgnoreIfRunning, vec![8, 3]),
            RelayStartDisposition::Existing(3)
        );
        assert_eq!(
            start_disposition(RelayConcurrency::Replace, vec![8, 3]),
            RelayStartDisposition::Replace(vec![3, 8])
        );
    }

    #[test]
    fn termination_and_source_lifetime_have_distinct_scopes() {
        assert!(termination_matches(RelayTerminateWhen::Present, true));
        assert!(termination_matches(RelayTerminateWhen::Missing, false));
        assert!(!termination_matches(RelayTerminateWhen::Present, false));
        assert!(!source_lifetime_ends(RelayLifetime::MapOrInstance));
        assert!(source_lifetime_ends(RelayLifetime::SourceCreature));
    }

    #[test]
    fn arrival_relay_requires_its_leg_or_its_destination_and_no_replacement_leg() {
        use ArrivalCheck::{LegLanded, OnDestination, Stale};
        let destination = (3.0, 4.0, 5.0);
        let away = (0.0, 0.0, 0.0);
        let arrival = |spline_id| RelayArrival {
            scheduled_id: 0,
            scheduled_at: ScheduleAt::Time(Timestamp::UNIX_EPOCH),
            map_id: 1,
            instance_id: 42,
            source_guid: 1,
            selected_guid: 2,
            parent_run_id: 0,
            relay_id: 90_003,
            catalogue_version: 1,
            lifetime: RelayLifetime::MapOrInstance,
            saved_random_state: 0,
            spline_id,
            x: destination.0,
            y: destination.1,
            z: destination.2,
        };
        let cases = [
            (destination, Some(7), 7, LegLanded),
            (away, Some(7), 7, LegLanded),
            (destination, None, 7, OnDestination),
            (away, None, 7, Stale),
            (destination, Some(8), 7, Stale),
            (away, Some(8), 7, Stale),
            (destination, Some(8), 0, OnDestination),
            (away, Some(8), 0, Stale),
        ];
        for (position, current_spline_id, arrival_spline_id, expected) in cases {
            assert_eq!(
                arrival_motion(position, current_spline_id, &arrival(arrival_spline_id)),
                expected,
                "mover at {position:?}, leg {current_spline_id:?}, arrival leg {arrival_spline_id}",
            );
        }
    }

    #[test]
    fn dynamic_move_keeps_fixed_distance_and_advances_only_random_ranges() {
        let mut fixed_state = 12;
        assert_eq!(
            dynamic_destination((0.0, 0.0, 0.0), (10.0, 0.0, 2.0), 0, 0, 3, &mut fixed_state),
            (7.0, 0.0, 2.0)
        );
        assert_eq!(fixed_state, 12);

        let mut random_state = 12;
        let destination = dynamic_destination(
            (0.0, 0.0, 0.0),
            (10.0, 0.0, 2.0),
            2,
            4,
            0,
            &mut random_state,
        );
        assert!((6.0..=8.0).contains(&destination.0));
        assert_eq!(destination.1, 0.0);
        assert_eq!(destination.2, 2.0);
        assert_ne!(random_state, 12);
    }

    #[test]
    fn delayed_flee_uses_the_same_instruction_as_eventai() {
        let step =
            parse_step("2000,0,1,source>optional-selected,creature-control:flee:1150").unwrap();
        let RelayInstruction::CreatureControl(control) = step.instruction else {
            panic!("expected creature control");
        };
        assert_eq!(
            control.instruction(),
            crate::creatures::eventai::CreatureInstruction::FleeWithText(1150)
        );
        assert!(parse_instruction("creature-control:flee:0").is_err());
    }

    #[test]
    fn phase_steps_keep_weighted_choices_and_include_the_upper_limit() {
        assert_eq!(
            parse_instruction("phase-random:0.2.0.4").unwrap(),
            RelayInstruction::ChoosePhase(vec![0, 2, 0, 4])
        );
        assert_eq!(
            parse_instruction("phase-range:29:31").unwrap(),
            RelayInstruction::ChoosePhase(vec![29, 30, 31])
        );
        assert!(parse_instruction("phase-range:1:32").is_err());
        assert!(parse_instruction("phase-random:").is_err());
    }

    #[test]
    fn relay_aura_flags_preserve_combined_holder_overrides() {
        let RelayInstruction::AddAura(aura) = parse_instruction("add-aura:42:flags.15").unwrap()
        else {
            panic!("expected script aura")
        };
        assert_eq!((aura.spell_id, aura.flags), (42, 15));
        assert!(parse_instruction("add-aura:42:flags.16").is_err());
    }

    #[test]
    fn threat_steps_keep_the_selector_and_validate_the_percentage() {
        use crate::creatures::eventai::{
            CreatureInstruction, InstructionTarget, ScaleAllThreatInstruction,
            ScaleSelectedThreatInstruction,
        };

        for (encoded, expected) in [
            (
                "threat-selected:-100:provided",
                CreatureInstruction::ScaleSelectedThreat(ScaleSelectedThreatInstruction {
                    percent: -100,
                    target: InstructionTarget::ProvidedTarget,
                }),
            ),
            (
                "threat-selected:50:opponent",
                CreatureInstruction::ScaleSelectedThreat(ScaleSelectedThreatInstruction {
                    percent: 50,
                    target: InstructionTarget::CurrentOpponent,
                }),
            ),
            (
                "threat-all:-100",
                CreatureInstruction::ScaleAllThreat(ScaleAllThreatInstruction { percent: -100 }),
            ),
        ] {
            let step = parse_step(&format!(
                "500,0,1,source>optional-selected,creature-control:{encoded}"
            ))
            .unwrap();
            let RelayInstruction::CreatureControl(control) = step.instruction else {
                panic!("expected creature control");
            };
            assert_eq!(control.instruction(), expected);
        }
        for selector in [
            "second-threat",
            "last-threat",
            "random-threat",
            "random-threat-except-highest",
            "nearest-threat",
            "farthest-hostile",
        ] {
            let wire = format!("threat-selected:125:{selector}");
            let RelayInstruction::CreatureControl(control) =
                parse_instruction(&format!("creature-control:{wire}")).unwrap()
            else {
                panic!("expected threat control")
            };
            assert_eq!(
                control.instruction(),
                super::super::loader::parse_instruction(&wire).unwrap()
            );
        }
        assert!(parse_instruction("creature-control:threat-all:-2147483649").is_err());
        assert!(parse_instruction("creature-control:threat-selected:50:self").is_err());
    }

    #[test]
    fn combat_steps_keep_the_assisted_unit_and_reversed_threat_source() {
        let attack = parse_step("0,0,1,source>map-event-source:648,attack-start").unwrap();
        assert_eq!(
            attack.participants.target,
            RelaySubject::MapEventSource(648)
        );
        let swapped =
            parse_step("0,0,1,map-event-extra-creature:5944:1840>source,set-stand-state:8")
                .unwrap();
        assert_eq!(
            swapped.participants.source,
            RelaySubject::MapEventExtraCreature(MapEventExtraCreature {
                event: 5944,
                entry: 1840
            })
        );
        assert!(parse_subject("map-event-extra-creature:5944:0").is_err());
        let assist = parse_step("0,0,1,source>map-event-target:5944,assist-unit").unwrap();
        assert_eq!(
            assist.participants.target,
            RelaySubject::MapEventTarget(5944)
        );
        assert_eq!(assist.instruction, RelayInstruction::AssistUnit);
        let threat = parse_step("7000,0,2,nearby-creature:16013:30>source,add-threat").unwrap();
        assert_eq!(threat.participants.target, RelaySubject::Source);
        assert_eq!(threat.instruction, RelayInstruction::AddThreat);
    }

    #[test]
    fn eventai_respawn_keeps_the_named_object_and_minimum_timer() {
        let command = EventAiGameObject::parse("source>respawn-gameobject:55:1").unwrap();
        assert_eq!(
            command.command,
            GameObjectCommand::Respawn(RelayObjectTimer {
                gameobject_guid: 55,
                secs: 5
            })
        );
        assert!(EventAiGameObject::parse("source>respawn-gameobject:0:60").is_err());
        let selected =
            EventAiGameObject::parse("gameobject-guid:55>respawn-gameobject:0:1").unwrap();
        assert_eq!(selected.command.named_spawn(), None);
        assert_eq!(
            selected.command,
            GameObjectCommand::Respawn(RelayObjectTimer {
                gameobject_guid: 0,
                secs: 5,
            })
        );
    }

    #[test]
    fn delayed_steps_keep_explicit_lookups_when_the_caller_leaves() {
        let resolve =
            |pair: &str, action: &str| {
                let step = parse_step(&format!("2000,0,1,{pair},{action}")).unwrap();
                resolve_leaf_participants(step.participants, &step.instruction, |subject| {
                    match subject {
                        RelaySubject::GameObjectGuid(55) => Ok(vec![55]),
                        RelaySubject::OptionalSelected => Ok(vec![0]),
                        RelaySubject::Selected => Ok(vec![11]),
                        _ => Err("absent".into()),
                    }
                })
            };
        assert_eq!(
            resolve("source>optional-selected", "despawn-go:55:30").unwrap(),
            [(0, 0)]
        );
        assert_eq!(
            resolve("source>gameobject-guid:55", "set-go-state:1").unwrap(),
            [(0, 55)]
        );
        assert_eq!(
            resolve("gameobject-guid:55>source", "custom-anim:1").unwrap(),
            [(55, 0)]
        );
        assert_eq!(
            resolve("gameobject-guid:55>source", "remove-object").unwrap(),
            [(55, 0)]
        );
        assert!(resolve("gameobject-guid:99>source", "remove-object").is_err());
        let edit = "map-event:69:590:0:0:0:0:-1:0:0";
        assert_eq!(resolve("source>optional-selected", edit).unwrap(), [(0, 0)]);
        assert_eq!(
            resolve("selected>source", "creature-control:fail-quest:590").unwrap(),
            [(11, 0)]
        );
        assert!(resolve("source>map-event-target:590", edit).is_err());
        assert!(resolve("source>optional-selected", "set-run:1").is_err());
    }

    #[test]
    fn gameobject_commands_translate_client_states_and_keep_spawn_timers() {
        for (client, stored) in [(0, 1), (1, 0), (2, 2)] {
            assert_eq!(
                parse_instruction(&format!("set-go-state:{client}")).unwrap(),
                RelayInstruction::GameObject(GameObjectCommand::SetState(stored))
            );
        }
        assert_eq!(
            parse_instruction("despawn-go:55:41").unwrap(),
            RelayInstruction::GameObject(GameObjectCommand::Despawn(RelayObjectTimer {
                gameobject_guid: 55,
                secs: 41
            }))
        );
        assert_eq!(
            parse_instruction("load-gameobject:55").unwrap(),
            RelayInstruction::GameObject(GameObjectCommand::Load(55))
        );
        assert!(parse_instruction("set-go-state:3").is_err());
        assert!(parse_instruction("load-gameobject:0").is_err());
    }

    fn parse_delayed(subject: &str) -> Result<RelaySubject, String> {
        parse_participants(&format!("source>{subject}")).map(|pair| pair.target)
    }

    #[test]
    fn delayed_entries_keep_the_search_origin_and_exclude_only_random_creature_self() {
        let RelaySubject::CreatureSearch(search) =
            parse_delayed("selected-random-creature:100:30").unwrap()
        else {
            panic!("expected creature search")
        };
        assert!(search.from_selected);
        assert_eq!(search.nearby.entry, 100);
        assert_eq!(search.nearby.radius_yd, 30);
        assert_eq!(search.pick(vec![11], Some(11), 1, 4), None);
        assert_eq!(search.pick(vec![11, 12], Some(11), 1, 4), Some(12));
        let pick = |step| search.pick(vec![11, 12, 13], Some(11), 1, step);
        let guarded = pick(4);
        assert!(matches!(guarded, Some(12 | 13)));
        assert!((5..32).any(|step| pick(step) != guarded));
        assert_eq!(pick(4), guarded);
        let RelaySubject::ObjectSearch(object) = parse_delayed("random-gameobject:180:20").unwrap()
        else {
            panic!("expected object search")
        };
        assert!(!object.from_selected);
        assert_eq!(object.pick(vec![11], None, 1, 4), Some(11));
        let nearest = RelayEntrySearch {
            random: false,
            ..search
        };
        assert_eq!(nearest.pick(vec![11, 12], Some(11), 1, 4), Some(11));
        assert!(parse_delayed("selected-random-creature:0:10").is_err());
        assert!(parse_subject("random-gameobject:180:20").is_err());
    }

    #[test]
    fn delayed_unit_lookups_distinguish_the_initial_actor_and_player_filter() {
        assert_eq!(
            parse_delayed("selected-victim"),
            Ok(RelaySubject::Victim(true))
        );
        assert_eq!(
            parse_delayed("source-owner-or-self"),
            Ok(RelaySubject::OwnerOrSelf(false))
        );
        assert_eq!(
            parse_delayed("selected-owner"),
            Ok(RelaySubject::SelectedOwner)
        );
        for (name, filter) in [
            ("nearest-player", RelayPlayerFilter::Alive),
            ("nearest-hostile-player", RelayPlayerFilter::Hostile),
            ("nearest-friendly-player", RelayPlayerFilter::Friendly),
        ] {
            assert_eq!(
                parse_delayed(&format!("selected-{name}:25")),
                Ok(RelaySubject::PlayerSearch(RelayPlayerSearch {
                    radius: 25,
                    from_selected: true,
                    filter
                }))
            );
        }
        assert!(parse_delayed("nearest-hostile-player:0").is_err());
    }

    #[test]
    fn parser_keeps_guid_and_all_nearby_subjects_typed() {
        assert_eq!(
            parse_subject("source-owner").unwrap(),
            RelaySubject::SourceOwner
        );
        assert_eq!(
            parse_subject("nearest-player:10").unwrap(),
            RelaySubject::NearestPlayer(10)
        );
        assert_eq!(
            parse_subject("creature-guid:44").unwrap(),
            RelaySubject::CreatureGuid(44)
        );
        assert_eq!(
            parse_subject("gameobject-guid:55").unwrap(),
            RelaySubject::GameObjectGuid(55)
        );
        assert_eq!(
            parse_subject("all-nearby-creatures:66:70").unwrap(),
            RelaySubject::AllNearbyCreatures(RelayNearby {
                entry: 66,
                radius_yd: 70,
            })
        );
    }

    #[test]
    fn delayed_nested_runs_pin_the_parent_catalogue_across_reload() {
        let old_catalogue = 101;
        let new_catalogue = 202;
        let mut old_child = definition(2, 20, old_catalogue);
        old_child.current = false;
        let new_child = definition(2, 21, new_catalogue);

        assert!(definition_matches_catalogue(
            &old_child,
            Some(old_catalogue)
        ));
        assert!(!definition_matches_catalogue(
            &new_child,
            Some(old_catalogue)
        ));
        assert!(definition_is_retained(
            &old_child,
            &std::collections::HashSet::from([old_catalogue])
        ));
        assert_ne!(
            encoded_catalogue_version(&[definition(1, 10, 0), definition(2, 20, 0)]),
            encoded_catalogue_version(&[definition(1, 10, 0), definition(2, 21, 0)])
        );
    }
}
