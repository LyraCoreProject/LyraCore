//! The Module's reader for vmangos Conditions: one `Check` per checked Character and source,
//! reused across every row it gates. docs/schema.md#conditions lists the callers and their subjects.

use std::collections::BTreeMap;

use lyracore_shared::condition::{
    self, Condition, ConditionFacts, ConditionKind, Nearby, ObjectKind, QuestState, Subject,
    SubjectFacts, Unavailable, GENDER_NONE,
};
use spacetimedb::ReducerContext;

use crate::creatures::patrol;
use crate::creatures::spawn::game_creature_spawn;
use crate::exploration::game_character_explored;
use crate::gameobject::{game_gameobject_query, game_gameobject_template, GameObject};
use crate::gossip::game_gossip_condition;
use crate::quest::{game_character_quest, game_quest_template};
use crate::spell::spellbook::game_player_spell;
use crate::world::WorldEntity;
use crate::{game_area, game_item_instance, game_player_skill, game_spell};
use crate::{game_creature_template, game_gameobject, game_world_entity};

/// vmangos `CONDITION_AD_COMMISSION_AURA`: `SPELL_ATTR_IS_ABILITY` or `SPELL_ATTR_CASTABLE_WHILE_MOUNTED`.
const COMMISSION_ATTRIBUTES: u32 = 0x10 | 0x0100_0000;
const COMMISSION_VISUAL: u32 = 3580;

pub(crate) fn stored(ctx: &ReducerContext, id: u32) -> Option<Condition> {
    ctx.db
        .game_gossip_condition()
        .condition_id()
        .find(id)
        .map(|row| Condition {
            kind: ConditionKind::from_code(row.kind),
            values: [row.value1, row.value2, row.value3, row.value4],
            flags: row.flags,
        })
}

/// vmangos `ConditionEntry::CanBeUsedWithoutPlayer`.
pub(crate) fn usable_without_character(ctx: &ReducerContext, id: u32) -> bool {
    condition::usable_without_character(id, |id| stored(ctx, id))
}

/// The team a root team condition names: vmangos `ConditionEntry::GetTeam`.
pub(crate) fn team(ctx: &ReducerContext, id: u32) -> Option<u32> {
    condition::team(id, |id| stored(ctx, id))
}

/// A unit or a placed object a condition reads, by guid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Party {
    Unit(u64),
    Object(u64),
}

/// A party's row, read on the first fact that needs it.
enum Body {
    Unit(Box<WorldEntity>),
    Object(Box<GameObject>),
    Ship {
        entry: u32,
        pose: crate::transport::timetable::Pose,
        moving: bool,
    },
    Gone,
}

/// The facts of one check. Each kind of fact is read at most once per subject, so one `Check`
/// gates any number of rows for the same Character and source; a check reads nothing until a
/// condition asks.
pub(crate) struct Check<'a> {
    ctx: &'a ReducerContext,
    parties: [Option<Party>; 2],
    bodies: [Option<Body>; 2],
    map_id: Option<u32>,
    subjects: [Option<Option<SubjectFacts>>; 2],
    group_leaders: [Option<u64>; 2],
    groups_dead: [Option<bool>; 2],
    items: [Option<Vec<(u8, u32, u32)>>; 2],
    auras: [Option<Vec<(u32, u8)>>; 2],
    skills: [Option<Vec<(u32, u16)>>; 2],
    pub(crate) quest_search: crate::quest::QuestSearch<'a>,
    availability: BTreeMap<(usize, u32), Result<bool, Unavailable>>,
    nearby: BTreeMap<(usize, Nearby, u32), Option<bool>>,
    quests: BTreeMap<(usize, u32), QuestState>,
    reputation: BTreeMap<(usize, u32), Option<u8>>,
}

fn slot(who: Subject) -> usize {
    match who {
        Subject::Target => 0,
        Subject::Source => 1,
    }
}

impl<'a> Check<'a> {
    pub(crate) fn new(ctx: &'a ReducerContext) -> Self {
        Self {
            ctx,
            parties: [None, None],
            bodies: [None, None],
            map_id: None,
            subjects: [None, None],
            group_leaders: [None, None],
            groups_dead: [None, None],
            items: [None, None],
            auras: [None, None],
            skills: [None, None],
            quest_search: Default::default(),
            availability: BTreeMap::new(),
            nearby: BTreeMap::new(),
            quests: BTreeMap::new(),
            reputation: BTreeMap::new(),
        }
    }

    /// A check on Character `character_guid` with no source, as vmangos checks quest conditions.
    pub(crate) fn for_character(ctx: &'a ReducerContext, character_guid: u64) -> Self {
        Self::new(ctx).target(Party::Unit(character_guid))
    }

    pub(crate) fn target(mut self, party: Party) -> Self {
        self.parties[0] = Some(party);
        self
    }

    pub(crate) fn source(mut self, party: Party) -> Self {
        self.parties[1] = Some(party);
        self
    }

    /// Only a condition the check answers true passes; 0 is no condition.
    pub(crate) fn holds(&mut self, id: u32) -> bool {
        id == 0 || self.evaluate(id) == Ok(true)
    }

    pub(crate) fn evaluate(&mut self, id: u32) -> Result<bool, Unavailable> {
        let ctx = self.ctx;
        condition::evaluate(id, self, |id| stored(ctx, id))
    }

    /// A gossip option's stored `(cond_type, value1, value2)`.
    pub(crate) fn evaluate_option(
        &mut self,
        (kind, value1, value2): (u32, u32, u32),
    ) -> Result<bool, Unavailable> {
        let ctx = self.ctx;
        condition::evaluate_option(kind, value1, value2, self, |id| stored(ctx, id))
    }

    fn body(&mut self, who: Subject) -> Option<&Body> {
        let index = slot(who);
        if self.bodies[index].is_none() {
            let db = &self.ctx.db;
            let body = match self.parties[index]? {
                Party::Unit(guid) => db
                    .game_world_entity()
                    .guid()
                    .find(guid)
                    .map_or(Body::Gone, |unit| Body::Unit(Box::new(unit))),
                Party::Object(guid) => db
                    .game_gameobject()
                    .guid()
                    .find(guid)
                    .map(|object| Body::Object(Box::new(object)))
                    .or_else(|| {
                        let ship = crate::transport::find(self.ctx, guid)?;
                        let timetable = crate::transport::timetable(self.ctx, &ship)?;
                        let at = crate::transport::path_progress_ms(
                            &ship,
                            crate::time::now_ms(self.ctx),
                        );
                        Some(Body::Ship {
                            entry: ship.entry,
                            pose: timetable.pose(at),
                            moving: timetable.moving(at),
                        })
                    })
                    .unwrap_or(Body::Gone),
            };
            self.bodies[index] = Some(body);
        }
        self.bodies[index].as_ref()
    }

    fn unit(&mut self, who: Subject) -> Option<&WorldEntity> {
        match self.body(who)? {
            Body::Unit(unit) => Some(unit.as_ref()),
            Body::Object(_) | Body::Ship { .. } | Body::Gone => None,
        }
    }

    fn group_leader(&mut self, who: Subject) -> Option<u64> {
        let index = slot(who);
        if let Some(leader) = self.group_leaders[index] {
            return Some(leader);
        }
        let guid = self.unit(who)?.guid;
        let leader = patrol::slot(self.ctx, guid).map_or(0, |row| row.leader_guid);
        self.group_leaders[index] = Some(leader);
        Some(leader)
    }

    fn object(&mut self, who: Subject) -> Option<&GameObject> {
        match self.body(who)? {
            Body::Object(object) => Some(object),
            _ => None,
        }
    }

    fn character(&mut self, who: Subject) -> Option<u64> {
        self.unit(who)
            .filter(|unit| unit.is_player())
            .map(|unit| unit.guid)
    }

    fn event_location(&mut self, source: Subject) -> Option<(u32, u64)> {
        let target = if source == Subject::Target {
            Subject::Source
        } else {
            Subject::Target
        };
        self.place(source)
            .or_else(|| self.place(target))
            .map(|(map, instance, _)| (map, instance))
    }

    /// The map and point of a subject.
    fn place(&mut self, who: Subject) -> Option<(u32, u64, [f32; 3])> {
        let ctx = self.ctx;
        Some(match self.body(who)? {
            Body::Unit(unit) => {
                let at = crate::world::position(ctx, unit);
                (unit.map_id, unit.instance_id, [at.x, at.y, at.z])
            }
            Body::Object(object) => (
                object.map_id,
                object.instance_id,
                [object.x, object.y, object.z],
            ),
            Body::Ship { pose, .. } => (pose.map_id, 0, pose.position),
            Body::Gone => return None,
        })
    }
}

// Read common words directly and include live links sent after the initial CREATE.
fn unit_field(ctx: &ReducerContext, unit: &WorldEntity, field: u16) -> Option<u32> {
    use lyracore_protocol::codec::update_mask::idx;
    let guid_word = |base: u16, guid: u64| (guid >> (32 * (field - base))) as u32;
    Some(match field {
        idx::OBJECT_SCALE_X => unit.scale_x.to_bits(),
        idx::UNIT_FLAGS => unit.unit_flags,
        idx::UNIT_NPC_FLAGS => unit.npc_flags,
        idx::UNIT_DYNAMIC_FLAGS => unit.dynamic_flags,
        idx::UNIT_HEALTH => unit.health,
        idx::UNIT_MAXHEALTH => unit.max_health,
        idx::UNIT_LEVEL => unit.level,
        idx::UNIT_DISPLAYID => unit.display_id,
        idx::UNIT_FACTIONTEMPLATE => unit.faction_template,
        idx::UNIT_BYTES_0 => unit.unit_bytes_0,
        idx::UNIT_BYTES_1 => unit.unit_bytes_1,
        idx::UNIT_BYTES_2 => unit.unit_bytes_2,
        idx::UNIT_AURASTATE => unit.aura_state,
        // BuildValuesUpdate converts these floats to integers only for the wire.
        i if (idx::PLAYER_FIELD_POSSTAT0..idx::PLAYER_FIELD_RESISTANCEBUFFMODSPOSITIVE)
            .contains(&i) =>
        {
            let offset = usize::from(i - idx::PLAYER_FIELD_POSSTAT0);
            let bonus = [
                unit.sheet_str_bonus,
                unit.sheet_agi_bonus,
                unit.sheet_sta_bonus,
                unit.sheet_int_bonus,
                unit.sheet_spi_bonus,
            ][offset % 5];
            let value = if offset < 5 {
                bonus.max(0)
            } else {
                bonus.min(0)
            };
            (value as f32).to_bits()
        }
        i if (idx::UNIT_RESISTANCES..idx::UNIT_RESISTANCES + 7).contains(&i)
            || (idx::PLAYER_FIELD_RESISTANCEBUFFMODSPOSITIVE
                ..idx::PLAYER_FIELD_MOD_DAMAGE_DONE_POS)
                .contains(&i) =>
        {
            use crate::game_aura;
            let auras = ctx
                .db
                .game_aura()
                .by_target()
                .filter(unit.guid)
                .collect::<Vec<_>>();
            let values = crate::modifiers::resistance_values(ctx, unit, &auras);
            if i >= idx::PLAYER_FIELD_RESISTANCEBUFFMODSNEGATIVE {
                values.malus[usize::from(i - idx::PLAYER_FIELD_RESISTANCEBUFFMODSNEGATIVE)]
                    .to_bits()
            } else if i >= idx::PLAYER_FIELD_RESISTANCEBUFFMODSPOSITIVE {
                values.buff[usize::from(i - idx::PLAYER_FIELD_RESISTANCEBUFFMODSPOSITIVE)].to_bits()
            } else {
                values.total[usize::from(i - idx::UNIT_RESISTANCES)]
            }
        }
        idx::PLAYER_DUEL_TEAM => crate::duel::active_duel_of(ctx, unit.guid).map_or(0, |duel| {
            if duel.initiator_guid == unit.guid {
                1
            } else {
                2
            }
        }),
        i if (idx::PLAYER_DUEL_ARBITER..idx::PLAYER_FLAGS).contains(&i) => guid_word(
            idx::PLAYER_DUEL_ARBITER,
            crate::duel::duel_involving(ctx, unit.guid).map_or(0, |duel| duel.flag_guid),
        ),
        i if (idx::PLAYER_FIELD_COMBO_TARGET..idx::PLAYER_XP).contains(&i) => guid_word(
            idx::PLAYER_FIELD_COMBO_TARGET,
            crate::combo::held(ctx, unit.guid).map_or(0, |combo| combo.target_guid),
        ),
        i if unit.is_player() && (idx::UNIT_SUMMON..idx::UNIT_CHARMEDBY).contains(&i) => guid_word(
            idx::UNIT_SUMMON,
            crate::creatures::pet::pet_of(ctx, unit.guid).map_or(0, |pet| pet.guid),
        ),
        _ => crate::native::unit_descriptor(ctx, unit)?.field_value(field),
    })
}

fn object_faction(ctx: &ReducerContext, object: &GameObject) -> u32 {
    ctx.db
        .game_gameobject_query()
        .entry()
        .find(object.template_entry)
        .map_or(0, |row| row.faction)
}

fn object_unit_reaction(
    ctx: &ReducerContext,
    faction: u32,
    unit: &WorldEntity,
    object_first: bool,
) -> u8 {
    let owner = crate::pvp::affecting_character(ctx, unit);
    if owner.is_some_and(|player| crate::auth::is_game_master(ctx, player.guid)) {
        return 3;
    }
    let object = (faction, None);
    let unit = (unit.faction_template, owner);
    if object_first {
        crate::combat::faction_reaction(ctx, object, unit, false)
    } else {
        crate::combat::faction_reaction(ctx, unit, object, false)
    }
}

impl Body {
    /// WorldObject::FindNearest* only needs to find one match for Conditions.cpp.
    fn nearby(&self, ctx: &ReducerContext, candidate: Nearby, radius: f32) -> Option<bool> {
        use crate::combat::reach::bounding_radius;
        // GameObject::GetObjectBoundingRadius always returns DEFAULT_WORLD_OBJECT_SIZE.
        const OBJECT_RADIUS: f32 = 0.389;
        let (map, instance, center, size, unit) = match self {
            Self::Unit(u) => (
                u.map_id,
                u.instance_id,
                crate::world::position(ctx, u).point(),
                bounding_radius(ctx, u),
                Some(u.as_ref()),
            ),
            Self::Object(o) => (
                o.map_id,
                o.instance_id,
                (o.x, o.y, o.z),
                OBJECT_RADIUS,
                None,
            ),
            Self::Ship { pose, .. } => (pose.map_id, 0, pose.position.into(), OBJECT_RADIUS, None),
            Self::Gone => return None,
        };
        let within = |(x, y, z): (f32, f32, f32), other_size: f32| {
            let (dx, dy, dz) = (center.0 - x, center.1 - y, center.2 - z);
            let limit = radius + (size + other_size);
            dx * dx + dy * dy + dz * dz < limit * limit
        };
        let near_unit = |other: &WorldEntity| {
            crate::helpers::in_same_partition(other, map, instance)
                && within(
                    crate::world::position(ctx, other).point(),
                    bounding_radius(ctx, other),
                )
        };
        let entities = ctx.db.game_world_entity();
        let players = || {
            entities.by_entry().filter(0u32).filter(|player| {
                player.is_player()
                    && unit.is_none_or(|u| u.guid != player.guid)
                    && near_unit(player)
            })
        };
        match candidate {
            Nearby::GameObject(entry) => {
                ctx.db.game_gameobject_template().entry().find(entry)?;
                // The grid check tests entry and distance even while a placed object awaits respawn.
                Some(
                    ctx.db
                        .game_gameobject()
                        .by_template_scope()
                        .filter((entry, map, instance))
                        .any(|o| within((o.x, o.y, o.z), OBJECT_RADIUS)),
                )
            }
            Nearby::Creature {
                entry,
                corpse,
                exclude_self,
            } => {
                ctx.db.game_creature_template().entry().find(entry)?;
                Some(entities.by_entry().filter(entry).any(|other| {
                    !other.is_player()
                        && !crate::creatures::pet_power::is_character_pet(&other)
                        && (!exclude_self || unit.is_none_or(|u| u.guid != other.guid))
                        && if corpse {
                            other.dead
                        } else {
                            !other.dead && other.health > 0
                        }
                        && near_unit(&other)
                }))
            }
            Nearby::AlivePlayer => Some(players().any(|player| {
                !player.dead && player.health > 0 && !crate::auth::is_game_master(ctx, player.guid)
            })),
            Nearby::FriendlyPlayer | Nearby::HostilePlayer if unit.is_none() => {
                let Self::Object(object) = self else {
                    return None;
                };
                let faction = object_faction(ctx, object);
                Some(players().any(|player| {
                    let rank = object_unit_reaction(ctx, faction, &player, true);
                    if candidate == Nearby::FriendlyPlayer {
                        return rank >= 4;
                    }
                    rank <= 1
                        && !player.dead
                        && player.health > 0
                        && !player.godmode
                        && crate::combat::targetable_by((0, false), (player.unit_flags, true))
                        && object_unit_reaction(ctx, faction, &player, false) <= 3
                }))
            }
            Nearby::FriendlyPlayer => {
                let source = unit?;
                Some(players().any(|player| crate::combat::area_may_help(ctx, source, &player)))
            }
            Nearby::HostilePlayer => {
                let source = unit?;
                Some(players().any(|player| {
                    if player.dead
                        || player.health == 0
                        || crate::auth::is_game_master(ctx, player.guid)
                        || !crate::combat::flags_allow_harm(ctx, source, &player)
                    {
                        return false;
                    }
                    if source.is_player() || source.has_character_owner() {
                        crate::combat::is_hostile_target(ctx, source, &player)
                    } else {
                        crate::reputation::npc_is_hostile(ctx, source, &player)
                            && !crate::combat::area_may_help(ctx, &player, source)
                    }
                }))
            }
        }
    }
}

fn unit_facts(ctx: &ReducerContext, unit: &WorldEntity) -> SubjectFacts {
    let percent = |value: u32, max: u32| {
        if max == 0 {
            0.0
        } else {
            value as f32 * 100.0 / max as f32
        }
    };
    let mana = if unit.power_type() == lyracore_shared::packing::power_type::MANA {
        percent(unit.power, unit.max_power)
    } else if unit.reserve_power_type == lyracore_shared::packing::power_type::MANA {
        percent(unit.reserve_power, unit.reserve_max_power)
    } else {
        0.0
    };
    let player = unit.is_player();
    SubjectFacts {
        kind: if player {
            ObjectKind::Character
        } else {
            ObjectKind::Creature
        },
        entry: if player { 0 } else { unit.entry },
        spawn_guid: if player {
            0
        } else {
            creature_spawn_guid(ctx, unit.guid)
        },
        level: unit.level,
        race: unit.race(),
        class: unit.class(),
        gender: ((unit.unit_bytes_0 >> 16) & 0xff) as u8,
        alive: !unit.dead && unit.health > 0,
        in_combat: unit.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0,
        health_percent: percent(unit.health, unit.max_health),
        mana_percent: mana,
        player_owned: player || unit.has_character_owner(),
    }
}

/// The World Source guid of a creature, or of the spawn an Instance copied it from; 0 for a
/// creature with no World Source spawn.
fn creature_spawn_guid(ctx: &ReducerContext, guid: u64) -> u32 {
    let Some(spawn) = ctx.db.game_creature_spawn().guid().find(guid) else {
        return 0;
    };
    lyracore_shared::guid::creature_spawn_id(crate::creatures::source_of(&spawn))
}

/// An Instance copy names its original placement. Pool points and local objects
/// with no World Source guid cannot satisfy CONDITION_SPAWN_GUID.
fn gameobject_spawn_guid(ctx: &ReducerContext, object: &GameObject) -> u32 {
    let source = crate::gameobject::spawn_guid_of(ctx, object);
    u32::try_from(lyracore_shared::guid::low(source)).unwrap_or_default()
}

impl ConditionFacts for Check<'_> {
    fn subject(&mut self, who: Subject) -> Option<SubjectFacts> {
        if let Some(facts) = self.subjects[slot(who)] {
            return facts;
        }
        let ctx = self.ctx;
        let facts = match self.body(who) {
            Some(Body::Unit(unit)) => Some(unit_facts(ctx, unit)),
            Some(Body::Object(object)) => Some(SubjectFacts {
                kind: ObjectKind::GameObject,
                entry: object.template_entry,
                spawn_guid: gameobject_spawn_guid(ctx, object),
                gender: GENDER_NONE,
                alive: true,
                ..SubjectFacts::default()
            }),
            Some(Body::Ship { entry, .. }) => Some(SubjectFacts {
                kind: ObjectKind::GameObject,
                entry: *entry,
                gender: GENDER_NONE,
                alive: true,
                ..SubjectFacts::default()
            }),
            Some(Body::Gone) | None => None,
        };
        self.subjects[slot(who)] = Some(facts);
        facts
    }

    fn map_id(&mut self) -> Option<u32> {
        if self.map_id.is_none() {
            let map_id = [Subject::Source, Subject::Target]
                .into_iter()
                .find_map(|who| self.place(who).map(|(map_id, _, _)| map_id));
            self.map_id = map_id;
        }
        self.map_id
    }

    fn bounding_radius(&mut self, who: Subject) -> Option<f32> {
        let ctx = self.ctx;
        match self.body(who)? {
            Body::Unit(unit) => Some(crate::combat::reach::bounding_radius(ctx, unit)),
            Body::Object(_) | Body::Ship { .. } => Some(0.389),
            Body::Gone => None,
        }
    }

    fn object_spawned(&mut self, who: Subject) -> Option<bool> {
        Some(!self.object(who)?.despawned)
    }

    fn object_state(&mut self, who: Subject) -> Option<u8> {
        use crate::gameobject::game_gameobject_template;
        let ctx = self.ctx;
        let object = self.object(who)?;
        let template = ctx
            .db
            .game_gameobject_template()
            .entry()
            .find(object.template_entry)?;
        Some(crate::native::object::visible_state(
            object.state,
            template.type_id,
            template.data1,
            object.respawn_at_micros != 0,
        ))
    }

    fn object_loot_state(&mut self, who: Subject) -> Option<u8> {
        let ctx = self.ctx;
        let object = self.object(who)?;
        if object.despawned {
            return None;
        }
        let template = ctx
            .db
            .game_gameobject_template()
            .entry()
            .find(object.template_entry)?;
        Some(crate::gameobject::loot_state(ctx, object, template.type_id))
    }

    fn saved_variable(&mut self, index: u32) -> Option<u32> {
        Some(crate::saved_variable::get(self.ctx, index))
    }

    fn instance_data(&mut self, source: Subject, field: u32) -> Option<u32> {
        let (map, instance) = self.event_location(source)?;
        crate::encounter::conditions::data(self.ctx, map, instance, field)
    }
    fn instance_criteria(
        &mut self,
        target: Subject,
        expected: u32,
        criterion: u32,
    ) -> Option<bool> {
        let (map, instance) = self.event_location(target)?;
        if map != expected {
            return Some(false);
        }
        let player = self
            .unit(target)
            .filter(|unit| unit.is_player())
            .map_or(0, |unit| unit.guid);
        crate::encounter::conditions::criteria(self.ctx, map, instance, criterion, player)
    }
    fn map_event_active(&mut self, source: Subject, event: u32) -> Option<bool> {
        let (map, instance) = self.event_location(source)?;
        Some(crate::map_event::active(self.ctx, map, instance, event))
    }

    fn map_event_data(&mut self, source: Subject, event: u32, index: u32) -> Option<u32> {
        let (map, instance) = self.event_location(source)?;
        Some(crate::map_event::data(
            self.ctx, map, instance, event, index,
        ))
    }

    fn map_event_targets(&mut self, source: Subject, event: u32) -> Option<Vec<u64>> {
        let (map, instance) = self.event_location(source)?;
        Some(crate::map_event::targets(self.ctx, map, instance, event))
    }

    fn with_event_target(&mut self, source: Subject, guid: u64) -> Option<Box<Self>> {
        let location = self.event_location(source)?;
        let party = if self.ctx.db.game_gameobject().guid().find(guid).is_some() {
            Party::Object(guid)
        } else {
            Party::Unit(guid)
        };
        let mut check = Box::new(Self::new(self.ctx).target(party));
        check.parties[1] = self.parties[slot(source)];
        let (map, instance, _) = check.place(Subject::Target)?;
        (location == (map, instance)).then_some(check)
    }

    fn with_object(
        &mut self,
        source: Subject,
        spawn: u32,
    ) -> Result<Option<Box<Self>>, Unavailable> {
        let (map, instance) = self.event_location(source).ok_or(Unavailable::Fact(50))?;
        let original = crate::gameobject::gameobject_guid(u64::from(spawn));
        let guid = crate::gameobject::spawn_in(self.ctx, original, instance);
        let Some(object) = self
            .ctx
            .db
            .game_gameobject()
            .guid()
            .find(guid)
            .filter(|o| (o.map_id, o.instance_id) == (map, instance))
        else {
            return Ok(None);
        };
        let mut check = Box::new(Self::new(self.ctx).target(Party::Object(guid)));
        check.parties[1] = self.parties[slot(source)];
        check.bodies[0] = Some(Body::Object(Box::new(object)));
        Ok(Some(check))
    }

    fn moving(&mut self, who: Subject) -> Option<bool> {
        use crate::creatures::tick::game_creature_spline;
        let ctx = self.ctx;
        match self.body(who)? {
            Body::Gone => None,
            Body::Ship { moving, .. } => Some(*moving),
            // Only ShipTransport overrides WorldObject::IsMoving, even for elevators.
            Body::Object(_) => Some(false),
            Body::Unit(unit) => Some(
                unit.movement_flags & lyracore_shared::movement_flags::MASK_MOVING != 0
                    || crate::world::leg_in_flight(
                        unit,
                        ctx.db
                            .game_creature_spline()
                            .guid()
                            .find(unit.guid)
                            .as_ref(),
                        crate::time::now_micros(ctx),
                    ),
            ),
        }
    }

    fn creature_group_leader(&mut self, who: Subject) -> Option<u32> {
        self.group_leader(who)
            .map(lyracore_shared::guid::creature_spawn_id)
    }

    fn creature_group_dead(&mut self, who: Subject) -> Option<bool> {
        let index = slot(who);
        if let Some(dead) = self.groups_dead[index] {
            return Some(dead);
        }
        let ctx = self.ctx;
        let leader = self.group_leader(who)?;
        let dead = leader == 0 || patrol::group_dead(ctx, self.unit(who)?, leader);
        self.groups_dead[index] = Some(dead);
        Some(dead)
    }

    fn line_of_sight(&mut self, source: Subject, target: Subject) -> Option<bool> {
        let (map, instance, [x, y, z]) = self.place(source)?;
        let (other_map, other_instance, [tx, ty, tz]) = self.place(target)?;
        if (map, instance) != (other_map, other_instance) {
            return Some(false);
        }
        let radii = self.bounding_radius(source)? + self.bounding_radius(target)?;
        let distance_sq = (x - tx).powi(2) + (y - ty).powi(2) + (z - tz).powi(2);
        if distance_sq < radii * radii {
            return Some(true);
        }
        // WorldObject::IsWithinLOSAtPosition adds the source collision height.
        // Only GameObject overrides the target's one-yard GetLosCheckPosition.
        let ctx = self.ctx;
        let height = self.unit(source).map_or(1.0, |unit| {
            crate::combat::reach::collision_height(ctx, unit)
        });
        let end = if let Some(object) = self.object(target) {
            crate::gameobject::sight_target(ctx, object)?
        } else {
            [tx, ty, tz + 1.0]
        };
        Some(crate::nav::has_los(
            ctx,
            map,
            instance,
            (x, y, z + height),
            end.into(),
        ))
    }

    fn position(&mut self, who: Subject) -> Option<[f32; 3]> {
        self.place(who).map(|(_, _, at)| at)
    }

    fn nearby(&mut self, who: Subject, candidate: Nearby, radius: u32) -> Option<bool> {
        let key = (slot(who), candidate, radius);
        if let Some(result) = self.nearby.get(&key) {
            return *result;
        }
        let ctx = self.ctx;
        let result = self.body(who)?.nearby(ctx, candidate, radius as f32);
        self.nearby.insert(key, result);
        result
    }

    fn zone_and_area(&mut self, who: Subject) -> Option<(u32, u32)> {
        let (map_id, _, [x, y, _]) = self.place(who)?;
        let area = crate::terrain::area_at(self.ctx, map_id, x, y)?;
        Some((crate::terrain::zone_of(&area), area.id))
    }

    fn quest(&mut self, who: Subject, quest: u32) -> Option<QuestState> {
        let character = self.character(who)?;
        let key = (slot(who), quest);
        if let Some(state) = self.quests.get(&key) {
            return Some(*state);
        }
        let state = quest_state(self.ctx, character, quest);
        self.quests.insert(key, state);
        Some(state)
    }

    fn quest_available(&mut self, who: Subject, quest: u32) -> Result<bool, Unavailable> {
        let key = (slot(who), quest);
        if let Some(result) = self.availability.get(&key) {
            return *result;
        }
        let ctx = self.ctx;
        let search = self.quest_search;
        let player = self
            .unit(who)
            .ok_or(Unavailable::Fact(ConditionKind::QuestAvailable.code()))?;
        let result = search.available(ctx, player, quest);
        self.availability.insert(key, result);
        result
    }

    fn same_map_instance(&mut self) -> Option<bool> {
        let (map, instance, _) = self.place(Subject::Source)?;
        let (other_map, other_instance, _) = self.place(Subject::Target)?;
        Some((map, instance) == (other_map, other_instance))
    }

    fn cant_path_to_victim(&mut self, source: Subject) -> Option<bool> {
        let guid = self.unit(source)?.guid;
        use crate::game_melee_attack;
        Some(
            self.ctx
                .db
                .game_melee_attack()
                .attacker_guid()
                .find(guid)
                .is_some_and(|attack| {
                    attack.cant_path_to_victim()
                        && !crate::creatures::spell_list::holds_position(self.ctx, guid)
                }),
        )
    }
    fn last_waypoint(&mut self, source: Subject) -> Option<u32> {
        let guid = self.unit(source)?.guid;
        Some(patrol::last_waypoint(self.ctx, guid).map_or(0, |(point, _)| point))
    }
    fn flag_field(&mut self, source: Subject, field: u32) -> Option<u32> {
        use lyracore_protocol::codec::update_mask::idx;
        let ctx = self.ctx;
        let field = u16::try_from(field).ok()?;
        match self.body(source)? {
            Body::Unit(unit) => unit_field(ctx, unit, field),
            Body::Object(object) => {
                let view = crate::native::object::view(ctx, object).ok()?;
                Some(match field {
                    idx::GAMEOBJECT_FLAGS => view.flags,
                    idx::GAMEOBJECT_FACTION => object_faction(ctx, object),
                    index if (idx::GAMEOBJECT_ROTATION..idx::GAMEOBJECT_STATE).contains(&index) => {
                        [
                            view.rotation_0,
                            view.rotation_1,
                            view.rotation_2,
                            view.rotation_3,
                        ][usize::from(index - idx::GAMEOBJECT_ROTATION)]
                        .to_bits()
                    }
                    _ => lyracore_protocol::codec::build_gameobject_create_object(&view)
                        .field_value(field),
                })
            }
            Body::Ship { entry, .. } => Some(
                crate::native::ship_descriptor(ctx, crate::transport::guid(*entry))
                    .ok()?
                    .field_value(field),
            ),
            Body::Gone => None,
        }
    }

    fn reaction_to(&mut self, from: Subject, to: Subject) -> Option<u8> {
        self.body(from)?;
        self.body(to)?;
        match (
            self.bodies[slot(from)].as_ref()?,
            self.bodies[slot(to)].as_ref()?,
        ) {
            (Body::Unit(viewer), Body::Unit(other)) => {
                Some(crate::combat::reaction_to(self.ctx, viewer, other))
            }
            (Body::Object(object), Body::Unit(unit)) => Some(object_unit_reaction(
                self.ctx,
                object_faction(self.ctx, object),
                unit,
                true,
            )),
            (Body::Unit(unit), Body::Object(object)) => Some(object_unit_reaction(
                self.ctx,
                object_faction(self.ctx, object),
                unit,
                false,
            )),
            (Body::Object(a), Body::Object(b)) if a.guid == b.guid => Some(4),
            (Body::Object(a), Body::Object(b)) => Some(crate::combat::faction_reaction(
                self.ctx,
                (object_faction(self.ctx, a), None),
                (object_faction(self.ctx, b), None),
                false,
            )),
            _ => None,
        }
    }

    fn holiday_running(&mut self, holiday: u32) -> Option<bool> {
        Some(crate::game_events::holiday_running(self.ctx, holiday))
    }

    fn game_event_running(&mut self, event: u32) -> Option<bool> {
        Some(crate::game_events::running(self.ctx, event))
    }

    fn has_aura(&mut self, who: Subject, spell: u32, effect: Option<u8>) -> Option<bool> {
        let auras = self.auras(who)?;
        Some(
            auras
                .iter()
                .any(|&(id, index)| id == spell && effect.is_none_or(|effect| effect == index)),
        )
    }

    fn argent_dawn_commission(&mut self, who: Subject) -> Option<bool> {
        let ctx = self.ctx;
        let auras = self.auras(who)?;
        Some(auras.iter().any(|&(spell, _)| {
            ctx.db
                .game_spell()
                .spell_id()
                .find(spell)
                .is_some_and(|spell| {
                    spell.attributes & COMMISSION_ATTRIBUTES != 0
                        && spell.visual_id == COMMISSION_VISUAL
                })
        }))
    }

    fn item_count(&mut self, who: Subject, item: u32, with_bank: bool) -> Option<u32> {
        let items = self.items(who)?;
        Some(
            items
                .iter()
                .filter(|&&(slot, entry, _)| {
                    entry == item
                        && (crate::items::is_carried_slot(slot)
                            || with_bank && crate::items::is_bank_slot(slot))
                })
                .map(|&(_, _, count)| count)
                .sum(),
        )
    }

    fn item_equipped(&mut self, who: Subject, item: u32) -> Option<bool> {
        let items = self.items(who)?;
        Some(
            items
                .iter()
                .any(|&(slot, entry, _)| entry == item && slot <= crate::items::equip_slot::END),
        )
    }

    fn reputation_rank(&mut self, who: Subject, faction: u32) -> Option<u8> {
        let character = self.character(who)?;
        let key = (slot(who), faction);
        if let Some(rank) = self.reputation.get(&key) {
            return *rank;
        }
        let rank =
            crate::reputation::rank_and_war(self.ctx, character, faction).map(|(rank, _)| rank);
        self.reputation.insert(key, rank);
        rank
    }

    fn skill(&mut self, who: Subject, skill: u32) -> Option<Option<u16>> {
        let character = self.character(who)?;
        let ctx = self.ctx;
        let skills = self.skills[slot(who)].get_or_insert_with(|| {
            ctx.db
                .game_player_skill()
                .by_character()
                .filter(&character)
                .map(|row| (row.skill_line, row.current))
                .collect()
        });
        Some(
            skills
                .iter()
                .find(|&&(line, _)| line == skill)
                .map(|&(_, value)| value),
        )
    }

    fn knows_spell(&mut self, who: Subject, spell: u32) -> Option<bool> {
        let character = self.character(who)?;
        Some(
            self.ctx
                .db
                .game_player_spell()
                .by_character_spell()
                .filter((character, spell))
                .next()
                .is_some(),
        )
    }

    fn has_pet(&mut self, who: Subject) -> Option<bool> {
        let unit = self.unit(who)?.guid;
        Some(crate::creatures::pet::pet_of(self.ctx, unit).is_some())
    }

    fn in_group(&mut self, who: Subject) -> Option<bool> {
        let character = self.character(who)?;
        Some(crate::group::group_of(self.ctx, character).is_some())
    }

    fn honor_rank(&mut self, who: Subject) -> Option<u8> {
        let character = self.character(who)?;
        Some(crate::honor::current_visual_rank(self.ctx, character))
    }

    fn area_explored(&mut self, who: Subject, area: u32) -> Option<bool> {
        let character = self.character(who)?;
        let Some(area) = self.ctx.db.game_area().id().find(area) else {
            return Some(false);
        };
        Some(
            area.area_bit >= 0
                && self
                    .ctx
                    .db
                    .game_character_explored()
                    .by_character()
                    .filter(&character)
                    .any(|row| row.area_bit == area.area_bit),
        )
    }

    /// The Realm Clock runs on UTC.
    fn clock(&mut self) -> Option<(u32, u32)> {
        let minutes = crate::time::now_secs(self.ctx) / 60;
        Some((((minutes / 60) % 24) as u32, (minutes % 60) as u32))
    }
}

impl Check<'_> {
    fn auras(&mut self, who: Subject) -> Option<&Vec<(u32, u8)>> {
        let guid = self.unit(who)?.guid;
        let ctx = self.ctx;
        Some(self.auras[slot(who)].get_or_insert_with(|| {
            crate::spell::tables::auras_on(ctx, guid)
                .map(|aura| (aura.spell_id, (aura.effect_id & 0b11) as u8))
                .collect()
        }))
    }

    /// vmangos `Player::HasItemCount` leaves out an item in the trade window.
    fn items(&mut self, who: Subject) -> Option<&Vec<(u8, u32, u32)>> {
        let character = self.character(who)?;
        let ctx = self.ctx;
        Some(self.items[slot(who)].get_or_insert_with(|| {
            let offered = crate::trade::offered_items(ctx, character);
            ctx.db
                .game_item_instance()
                .by_owner_guid()
                .filter(&character)
                .filter(|item| !offered.contains(&item.guid))
                .map(|item| (item.slot, item.entry, item.stack_count))
                .collect()
        }))
    }
}

/// vmangos `Player` quest status: a rewarded repeatable quest reads as never taken.
pub(crate) fn quest_state(
    ctx: &ReducerContext,
    character_guid: u64,
    quest_entry: u32,
) -> QuestState {
    let Some(template) = ctx.db.game_quest_template().entry().find(quest_entry) else {
        return QuestState::Missing;
    };
    let Some(quest) = ctx
        .db
        .game_character_quest()
        .by_character_quest()
        .filter((character_guid, quest_entry))
        .next()
    else {
        return QuestState::Absent;
    };
    if quest.rewarded {
        if template.repeatable {
            QuestState::Absent
        } else {
            QuestState::Rewarded
        }
    } else if quest.failed {
        QuestState::Failed
    } else if crate::quest::quest_is_complete(ctx, &quest) {
        QuestState::Complete
    } else {
        QuestState::Incomplete
    }
}
