use super::{encode_definition, pack_definition_batches, EventAiPlan};
use crate::dump::TableRows;
use crate::world_source::Row;
use anyhow::{ensure, Context, Result};
use lyracore_shared::constants::{npc_flags::SCRIPT_NPC_FLAGS, unit_flags::SCRIPT_UNIT_FLAGS};
use lyracore_shared::eventai::ScriptTable;
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// vmangos `CastFlags` a compiled cast carries: interrupt previous, triggered, force cast, aura not
/// present and target casting.
const CARRIED_CAST_FLAGS: u32 = 1 | 2 | 4 | 32 | 256;

#[path = "eventai_vmangos_scripts.rs"]
mod delayed;

#[derive(Clone)]
struct Event {
    id: u64,
    entry: u32,
    condition: u32,
    kind: u32,
    inverse_phases: u32,
    chance: u8,
    flags: u32,
    params: [u32; 4],
    actions: [u32; 3],
}

#[derive(Clone)]
pub(super) struct Command {
    id: u32,
    delay: u32,
    priority: u32,
    order: u32,
    kind: u32,
    longs: [u32; 4],
    ints: [i32; 4],
    target: u32,
    target_params: [u32; 2],
    flags: u32,
    position: [f32; 4],
    condition: u32,
}

#[derive(Clone, Default)]
struct Compiled {
    instructions: Vec<String>,
    ends: Vec<u32>,
    aborts: Vec<u32>,
    guards: Vec<u32>,
    texts: BTreeSet<u32>,
    summons: BTreeMap<u32, crate::load::Row>,
    templates: BTreeSet<u64>,
    quests: BTreeSet<u32>,
    relays: BTreeSet<u32>,
    starts: BTreeSet<Start>,
}

pub(crate) struct Source {
    events: Vec<Event>,
    event_ai_entries: BTreeSet<u32>,
    source_maps: BTreeMap<u32, BTreeSet<u32>>,
    // Target 11 names a source spawn, even when this partition has no local copy.
    named_creatures: BTreeMap<u32, u32>,
    scripts: BTreeMap<u32, Vec<Command>>,
    delayed: BTreeMap<&'static str, BTreeMap<u32, Vec<Command>>>,
    broadcasts: BTreeMap<u32, Broadcast>,
    predicates: BTreeMap<u32, Option<String>>,
    /// The conditions the Module's shared evaluator can answer.
    evaluable: BTreeSet<u32>,
    quests: BTreeSet<u32>,
    spells: BTreeSet<u32>,
    game_events: BTreeSet<u32>,
    items: BTreeSet<u32>,
    spell_lists: BTreeSet<u32>,
    factions: BTreeSet<u32>,
    gossip_menus: BTreeSet<u32>,
    guardian_entries: BTreeMap<u32, u32>,
    world: ScriptWorld,
}

/// What the scoped import holds for a script to start from or name. The default holds nothing.
#[derive(Default)]
pub(crate) struct ScriptWorld {
    pub(crate) gossip: GossipScripts,
    pub(crate) quests: QuestScripts,
    pub(crate) roots: BTreeSet<(ScriptTable, u32)>,
    pub(crate) object_events: ObjectEvents,
    /// Each imported creature spawn's source guid and the entry its Shard guid packs.
    pub(crate) creature_spawns: BTreeMap<u32, u32>,
    /// The source guids of the imported GameObject spawns that keep their own Shard guid.
    pub(crate) gameobject_spawns: BTreeMap<u32, u32>,
    /// The imported spawns of `gameobject_spawns` that show only while a script summons them.
    pub(crate) summoned_gameobjects: BTreeSet<u32>,
    /// Source guid to pool point for named despawn and respawn commands.
    pub(crate) pooled_gameobjects: BTreeMap<u32, u64>,
    /// Named fishing holes are valid despawn targets but never command 9 targets.
    pub(crate) fishing_holes: BTreeSet<u32>,
    pub(crate) doors: BTreeSet<u32>,
    pub(crate) gameobject_templates: BTreeSet<u32>,
    /// Template entry to object type and trap spell, for scripted uses.
    pub(crate) object_types: BTreeMap<u32, (u8, u32)>,
}

/// Template availability alone does not start an event in a bounded import.
#[derive(Default)]
pub(crate) struct ObjectEvents {
    pub(crate) placed: BTreeSet<u32>,
    pub(crate) actors: BTreeSet<u32>,
    pub(crate) events: BTreeMap<u32, BTreeSet<u32>>,
    pub(crate) casts: BTreeMap<u32, BTreeSet<u32>>,
    summons: BTreeMap<u32, BTreeSet<u32>>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Start {
    Creature(u32),
    Object(u32),
    Script(ScriptTable, u32),
}

impl ObjectEvents {
    fn summoned_by(&self, spell: u32) -> impl Iterator<Item = Start> + '_ {
        self.summons
            .get(&spell)
            .into_iter()
            .flatten()
            .copied()
            .map(Start::Object)
    }
}

impl Source {
    fn collect_starts(&self, command: &Command, starts: &mut BTreeSet<Start>) {
        let events = &self.world.object_events;
        if events.events.is_empty() {
            return;
        }
        let id = command.longs[0];
        match command.kind {
            76 => {
                starts.insert(Start::Object(id));
            }
            15 => {
                starts.extend(events.summoned_by(id));
                if let Some(&entry) = self.guardian_entries.get(&id) {
                    starts.insert(Start::Creature(entry));
                }
            }
            // NULL_AI suppresses EventAI. Appearance and UpdateEntry commands
            // (23/24/27) also never start the replacement template's AI.
            10 if command.ints[0] & 0x10 == 0 => {
                starts.insert(Start::Creature(id));
            }
            _ => {}
        }
    }
}

impl ScriptWorld {
    fn include_scripts(
        &self,
        scripts: &delayed::Scripts,
        plan: &mut EventAiPlan,
        used_relays: &mut BTreeSet<u32>,
        mut ai: BTreeMap<u32, BTreeSet<Start>>,
    ) {
        let events = &self.object_events;
        let mut pending: BTreeSet<_> = self
            .roots
            .iter()
            .map(|&(table, id)| Start::Script(table, id))
            .collect();
        pending.extend(events.placed.iter().copied().map(Start::Object));
        pending.extend(events.actors.iter().copied().map(Start::Creature));
        let mut visited = BTreeSet::new();
        while let Some(start) = pending.pop_first() {
            if !visited.insert(start) {
                continue;
            }
            let (table, id) = match start {
                Start::Creature(entry) => {
                    if let Some(children) = ai.remove(&entry) {
                        pending.extend(children);
                    }
                    continue;
                }
                Start::Object(entry) => {
                    if let Some(ids) = events.events.get(&entry) {
                        pending.extend(ids.iter().map(|&id| Start::Script(ScriptTable::Event, id)));
                    }
                    for &spell in events.casts.get(&entry).into_iter().flatten() {
                        pending.extend(events.summoned_by(spell));
                    }
                    continue;
                }
                Start::Script(table, id) => (table, id),
            };
            let Some(relay_id) = table.relay_id(id) else {
                continue;
            };
            let Ok(closure) = scripts.closure([relay_id]) else {
                continue;
            };
            if table == ScriptTable::Spell {
                pending.extend(events.summoned_by(id));
            }
            for relay in closure {
                let script = &scripts.definitions[&relay];
                for &quest in &script.quests {
                    plan.script_credit.insert((table, id, quest));
                }
                used_relays.insert(relay);
                pending.extend(&script.starts);
            }
            plan.scripts.insert((table, id));
        }
    }
}

#[derive(Default)]
pub(crate) struct QuestScripts {
    pub(crate) creature: BTreeSet<(ScriptTable, u32)>,
    pub(crate) gameobject: BTreeSet<(ScriptTable, u32)>,
}

#[derive(Default)]
pub(crate) struct GossipScripts {
    pub(crate) creature: BTreeSet<u32>,
    pub(crate) object_greetings: BTreeSet<u32>,
    pub(crate) object_options: BTreeSet<u32>,
}

impl GossipScripts {
    pub(crate) fn roots(&self) -> BTreeSet<(ScriptTable, u32)> {
        self.creature
            .iter()
            .chain(&self.object_greetings)
            .chain(&self.object_options)
            .map(|&id| (ScriptTable::Gossip, id))
            .collect()
    }
}

fn summon_row(
    id: u32,
    [x, y, z, o]: [f32; 4],
    lifetime_ms: impl Into<crate::load::Value>,
) -> crate::load::Row {
    crate::load::Row::new()
        .with("id", id)
        .with("x", x)
        .with("y", y)
        .with("z", z)
        .with("orientation", o)
        .with("lifetime_ms", lifetime_ms)
}

/// A summon and a broadcast built from small source rows, for tests outside this module.
#[cfg(test)]
pub(crate) fn sample_rows() -> (crate::load::Row, crate::load::Row) {
    let source = crate::world_source::fixture_sql(
        "CREATE TABLE broadcast_text (entry INTEGER PRIMARY KEY, male_text TEXT, female_text TEXT,
            chat_type INTEGER, language_id INTEGER, sound_id INTEGER, emote_delay1 INTEGER,
            emote_id1 INTEGER, emote_delay2 INTEGER, emote_id2 INTEGER, emote_delay3 INTEGER,
            emote_id3 INTEGER);
         INSERT INTO broadcast_text VALUES (1150,'You''ll pay!','',3,7,4321,0,5,500,6,0,0);",
    );
    let rows = source.rows("broadcast_text").unwrap();
    let (_, broadcast) = broadcast(&rows[0]).unwrap();
    (
        summon_row(1, [2.0, 3.0, 4.0, 1.0], 30_000u32),
        broadcast.row,
    )
}

/// Source ChatType values differ from the module's boss emote and whisper codes.
fn speech_mode(kind: u32) -> Option<(&'static str, u8)> {
    use lyracore_shared::chat::broadcast_chat as chat;
    Some(match kind {
        0 => ("say", chat::SAY),
        1 => ("yell", chat::YELL),
        2 => ("emote", chat::CREATURE_TEXT_EMOTE),
        3 => ("boss-emote", chat::CREATURE_BOSS_EMOTE),
        4 => ("whisper", chat::CREATURE_WHISPER),
        6 => ("zone-yell", chat::CREATURE_ZONE_YELL),
        7 => ("zone-emote", chat::CREATURE_ZONE_EMOTE),
        _ => return None,
    })
}

/// A source `broadcast_text` row as the creature-ai family loads and speaks it.
fn broadcast(row: &crate::world_source::Row) -> Result<(u32, Broadcast)> {
    let id = row.number("entry")?;
    let kind: u8 = row.number("chat_type")?;
    let language: u8 = row.number("language_id")?;
    let sound: u32 = row.number("sound_id")?;
    let emotes: [(u32, u32); 3] = array(|i| {
        Ok((
            row.number(&format!("emote_delay{}", i + 1))?,
            row.number(&format!("emote_id{}", i + 1))?,
        ))
    })?;
    let speech = speech_mode(kind.into());
    let chat = speech.map_or(kind, |(_, chat)| chat);
    let broadcast = Broadcast {
        row: crate::load::Row::new()
            .with("id", id)
            .with("male_text", row.text("male_text")?)
            .with("female_text", row.text("female_text")?)
            .with("chat_type", chat)
            .with("language_id", language)
            .with("emote_delay_1_ms", emotes[0].0)
            .with("emote_id_1", emotes[0].1)
            .with("emote_delay_2_ms", emotes[1].0)
            .with("emote_id_2", emotes[1].1)
            .with("emote_delay_3_ms", emotes[2].0)
            .with("emote_id_3", emotes[2].1)
            .with("sound_id", sound),
        supported: !super::fixture_id(id) && speech.is_some(),
    };
    Ok((id, broadcast))
}

// DoScriptText uses signed IDs. Preserve their bits in the existing u32 speech
// key so a negative script entry never aliases its positive broadcast counterpart.
fn script_text(row: &Row) -> Result<Option<(u32, Broadcast)>> {
    let entry: i32 = row.number("entry")?;
    if entry == -1000000 {
        return Ok(None);
    }
    ensure!(entry < 0, "expected negative script_texts entry {entry}");
    let id = entry as u32;
    let kind = row.number("type")?;
    let chat = match kind {
        5 => lyracore_shared::chat::broadcast_chat::CREATURE_BOSS_WHISPER,
        _ => {
            speech_mode(kind)
                .with_context(|| format!("script_texts {entry}: unsupported chat type {kind}"))?
                .1
        }
    };
    let line = crate::load::Row::new()
        .with("id", id)
        .with("male_text", row.text("content_default")?)
        .with("female_text", "")
        .with("chat_type", chat)
        .with("language_id", row.number::<u8>("language")?)
        .with("emote_delay_1_ms", 0u32)
        .with("emote_id_1", row.number::<u32>("emote")?)
        .with("emote_delay_2_ms", 0u32)
        .with("emote_id_2", 0u32)
        .with("emote_delay_3_ms", 0u32)
        .with("emote_id_3", 0u32)
        .with("sound_id", row.number::<u32>("sound")?);
    Ok(Some((
        id,
        Broadcast {
            row: line,
            supported: false,
        },
    )))
}

struct Broadcast {
    row: crate::load::Row,
    supported: bool,
}

type Findings = BTreeMap<String, BTreeSet<String>>;

fn array<T, const N: usize>(mut read: impl FnMut(usize) -> Result<T>) -> Result<[T; N]> {
    let values = (0..N).map(&mut read).collect::<Result<Vec<_>>>()?;
    Ok(values
        .try_into()
        .unwrap_or_else(|_| unreachable!("array length is fixed")))
}

fn command(row: &Row, order: u32) -> Result<Command> {
    Ok(Command {
        id: row.number("id")?,
        delay: row.number("delay")?,
        priority: row.number("priority")?,
        order,
        kind: row.number("command")?,
        longs: array(|i| {
            row.number(&if i == 0 {
                "datalong".into()
            } else {
                format!("datalong{}", i + 1)
            })
        })?,
        ints: array(|i| {
            row.number(&if i == 0 {
                "dataint".into()
            } else {
                format!("dataint{}", i + 1)
            })
        })?,
        target: row.number("target_type")?,
        target_params: [row.number("target_param1")?, row.number("target_param2")?],
        flags: row.number("data_flags")?,
        position: array(|i| row.number(["x", "y", "z", "o"][i]))?,
        condition: row.number("condition_id")?,
    })
}

fn commands(
    source: &(impl TableRows + ?Sized),
    table: &str,
) -> Result<BTreeMap<u32, Vec<Command>>> {
    let mut commands: BTreeMap<u32, Vec<Command>> = BTreeMap::new();
    for (order, row) in source.rows(table)?.iter().enumerate() {
        let command = command(row, u32::try_from(order)?)?;
        ensure!(
            command.position.iter().all(|v| v.is_finite()),
            "{table} {}: nonfinite position",
            command.id
        );
        commands.entry(command.id).or_default().push(command);
    }
    // Keep rejected relays in the dependency graph and the unsupported script manifest.
    if table != "creature_ai_scripts" {
        for id in source.skipped_ids(table)? {
            commands.entry(id).or_default();
        }
    }
    for steps in commands.values_mut() {
        // ScriptMgr.cpp:86 orders by id, delay and priority only. Preserve
        // source order within ties, regardless of command kind.
        steps.sort_by_key(|step| (step.delay, step.priority, step.order));
    }
    if table == "gossip_scripts" {
        if let Some(steps) = commands.get_mut(&202) {
            // The native escort owns the instance state, faction, gossip flag and movement.
            if let [state, faction, flags, event, path] = steps.as_mut_slice() {
                if (state.kind, state.longs) == (37, [4, 1, 0, 0])
                    && (faction.kind, flags.kind, event.kind, path.kind) == (22, 4, 61, 60)
                    && event.longs[0] == 3678
                    && path.ints[1] == 367801
                {
                    state.kind = 85;
                    state.longs = [0; 4];
                    steps.truncate(1);
                }
            }
        }
    } else if table == "creature_ai_scripts" {
        if let Some(steps) = commands.get_mut(&365403) {
            // Mutanus's death signal already starts the native awakening.
            if let [death, wake] = steps.as_slice() {
                if (death.kind, death.longs) == (37, [5, 3, 0, 0])
                    && (wake.kind, wake.longs[0]) == (39, 367890)
                {
                    steps.truncate(1);
                }
            }
        }
    }
    Ok(commands)
}

// The Module has no altar trigger state. Keep the death summon and its new dialogue.
fn keep_altar_summon(scripts: &mut BTreeMap<u32, Vec<Command>>, altar: &[Command]) {
    let Some([death]) = scripts.get_mut(&482901).map(Vec::as_mut_slice) else {
        return;
    };
    if let [summon, done] = altar {
        if (death.kind, death.longs) == (37, [13, 3, 0, 0])
            && (summon.kind, summon.longs[0]) == (10, 6729)
            && (done.kind, done.longs) == (37, [14, 3, 0, 0])
        {
            *death = Command {
                id: death.id,
                order: death.order,
                ..summon.clone()
            };
        }
    }
}

pub(crate) fn include_native_summons(entries: &mut HashSet<u64>) {
    for (actor, summons) in [
        (4490u64, &[4100u64][..]),
        (4968, &[10955]),
        (10936, &[10926]),
        (11831, &[15009, 15010]),
        (16052, &[16095]),
    ] {
        if entries.contains(&actor) {
            entries.extend(summons.iter().copied());
        }
    }
    // Shadowfang's Worg comes from spell 7107 and the Voidwalkers from generic script 9536.
    if entries.contains(&3854) {
        entries.insert(5058);
    }
    if entries.contains(&4274) {
        entries.insert(4627);
    }
}

pub(crate) fn include_required_templates(
    source: &impl TableRows,
    entries: &mut HashSet<u64>,
) -> Result<()> {
    include_native_summons(entries);
    // Delayed scripts can run for any scoped actor. Include their display and replacement templates
    // before walking EventAI dependencies, just as for an explicitly requested entry.
    let mut requested = HashSet::new();
    for table in ScriptTable::ALL {
        for row in source
            .columns(table.source_table(), &["command", "datalong", "datalong2"])?
            .iter()
        {
            let command = row.number::<u32>("command")?;
            if command == 27 || (matches!(command, 23 | 24) && row.number::<u32>("datalong2")? == 0)
            {
                let entry = row.number::<u32>("datalong")?;
                if entry != 0 && !super::fixture_id(entry) {
                    requested.insert(u64::from(entry));
                }
            }
        }
    }
    // The delayed compiler checks membership in entries, so never invent a missing template.
    if !requested.is_empty() {
        for row in source.columns("creature_template", &["entry"])?.iter() {
            let entry = row.number::<u64>("entry")?;
            if requested.contains(&entry) {
                entries.insert(entry);
            }
        }
    }
    let events = source.columns(
        "creature_ai_events",
        &[
            "creature_id",
            "action1_script",
            "action2_script",
            "action3_script",
        ],
    )?;
    let commands = source.columns(
        "creature_ai_scripts",
        &["id", "command", "datalong", "datalong2"],
    )?;
    let needs_guardians = commands
        .iter()
        .map(
            |row| Ok(row.number::<u32>("command")? == 15 && row.number::<u32>("datalong")? == 5200),
        )
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .any(|needed| needed);
    let guardian = if needs_guardians {
        source
            .columns("spell_template", crate::vmangos_spell::GUARDIAN_COLUMNS)?
            .iter()
            .map(crate::vmangos_spell::npc_guardian_entry)
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .flatten()
            .next()
    } else {
        None
    };
    let mut dependencies: BTreeMap<u32, BTreeSet<u64>> = BTreeMap::new();
    for row in commands.iter() {
        let kind = row.number::<u32>("command")?;
        let value = row.number::<u32>("datalong")?;
        let entry = match kind {
            10 | 27 => Some(value),
            23 | 24 if row.number::<u32>("datalong2")? == 0 => Some(value),
            15 if value == 5200 => guardian,
            _ => None,
        };
        if let Some(entry) = entry.filter(|entry| *entry != 0 && !super::fixture_id(*entry)) {
            dependencies
                .entry(row.number("id")?)
                .or_default()
                .insert(u64::from(entry));
        }
    }
    loop {
        let mut added = false;
        for row in events.iter() {
            if !entries.contains(&row.number::<u64>("creature_id")?) {
                continue;
            }
            for column in ["action1_script", "action2_script", "action3_script"] {
                if let Some(required) = dependencies.get(&row.number::<u32>(column)?) {
                    for entry in required {
                        added |= entries.insert(*entry);
                    }
                }
            }
        }
        if !added {
            return Ok(());
        }
    }
}

type Predicates = (BTreeMap<u32, Option<String>>, BTreeSet<u32>);

/// Each condition's EventAI predicate, and the conditions the shared evaluator answers.
fn predicates(source: &(impl TableRows + ?Sized)) -> Result<Predicates> {
    let condition_rows = source.rows("conditions")?;
    let static_conditions = crate::source_selection::static_conditions(&condition_rows)?;
    let conditions = crate::conditions::read(source)?;
    let evaluable = conditions
        .keys()
        .copied()
        .filter(|id| crate::conditions::unavailable(*id, &conditions).is_none())
        .collect();
    let mut predicates = BTreeMap::from([(0, Some("always".into()))]);
    for row in condition_rows.iter() {
        let id: u32 = row.number("condition_entry")?;
        let kind: i32 = row.number("type")?;
        let values: [i64; 4] = array(|i| row.number(&format!("value{}", i + 1)))?;
        let flags: u32 = row.number("flags")?;
        let predicate = if static_conditions.get(&id) == Some(&Some(true)) {
            Some("always".into())
        } else if flags == 0
            && kind == 9
            && values[1] == 1
            && values[2..] == [0, 0]
            && (1..=i64::from(u32::MAX)).contains(&values[0])
        {
            Some(format!("quest-incomplete.{}", values[0]))
        } else if kind == 12
            && flags <= 1
            && values[1..].iter().all(|v| *v == 0)
            && (1..=i64::from(u32::MAX)).contains(&values[0])
        {
            let prefix = if flags == 1 { "not-" } else { "" };
            Some(format!("{prefix}event.{}", values[0]))
        } else if flags == 0 && values[1..].iter().all(|v| *v == 0) {
            match (kind, values[0]) {
                (6, 469) => Some("alliance".into()),
                (6, 67) => Some("horde".into()),
                (33, map) if (0..=i64::from(u32::MAX)).contains(&map) => Some(format!("map.{map}")),
                (9, quest) if quest > 0 && quest <= i64::from(u32::MAX) => {
                    Some(format!("quest-taken.{quest}"))
                }
                _ => whole(id, &conditions),
            }
        } else {
            whole(id, &conditions)
        };
        predicates.insert(id, predicate);
    }
    Ok((predicates, evaluable))
}

/// A condition the shared evaluator runs at the event; `None` when it cannot.
fn whole(id: u32, conditions: &crate::conditions::Conditions) -> Option<String> {
    crate::conditions::unavailable(id, conditions)
        .is_none()
        .then(|| format!("condition.{id}"))
}

impl Source {
    pub(crate) fn read(source: &(impl TableRows + ?Sized)) -> Result<Self> {
        let mut events = Vec::new();
        let mut ids = BTreeSet::new();
        for row in source.rows("creature_ai_events")?.iter() {
            let event = Event::read(row)?;
            ensure!(
                event.id != 0 && ids.insert(event.id),
                "duplicate or zero EventAI id {}",
                event.id
            );
            // The native callbacks already handle these actors' combat and escort events.
            if !matches!(
                (event.entry, event.id),
                (3678, 367801..=367805) | (7998, 799801..=799803) | (3640, 364001 | 364002)
            ) {
                events.push(event);
            }
        }
        events.sort_by_key(|event| event.id);
        let mut broadcasts = BTreeMap::new();
        for row in source.rows("broadcast_text")?.iter() {
            let (id, broadcast) = broadcast(row)?;
            broadcasts.insert(id, broadcast);
        }
        for row in source.rows("locales_broadcast_text")?.iter() {
            let id = row.number("entry")?;
            for locale in 1..=8 {
                let Some(key) = lyracore_shared::chat::localized_broadcast_id(id, locale) else {
                    continue;
                };
                let Some(base) = broadcasts.get(&id) else {
                    continue;
                };
                let male = row
                    .optional_text(&format!("male_text_loc{locale}"))?
                    .unwrap_or_default();
                let female = row
                    .optional_text(&format!("female_text_loc{locale}"))?
                    .unwrap_or_default();
                if let Some(row) = localized_line(&base.row, key, male, female) {
                    broadcasts.insert(
                        key,
                        Broadcast {
                            row,
                            supported: false,
                        },
                    );
                }
            }
        }
        for row in source.rows("script_texts")?.iter() {
            if let Some((id, line)) = script_text(row)? {
                ensure!(
                    broadcasts.insert(id, line).is_none(),
                    "duplicate speech key {id}"
                );
            }
        }
        let (predicates, evaluable) = predicates(source)?;
        let ranges = source
            .columns("spell_template", &["entry", "rangeIndex"])?
            .iter()
            .map(|row| {
                Ok((
                    row.number::<u32>("entry")?,
                    row.number::<u32>("rangeIndex")?,
                ))
            })
            .collect::<Result<std::collections::HashMap<_, _>>>()?;
        let spells: BTreeSet<_> = ranges.keys().copied().collect();
        let mut guardian_entries = BTreeMap::new();
        if spells.contains(&5200) {
            for row in source
                .columns("spell_template", crate::vmangos_spell::GUARDIAN_COLUMNS)?
                .iter()
            {
                if let Some(entry) = crate::vmangos_spell::npc_guardian_entry(row)? {
                    guardian_entries.insert(row.number("entry")?, entry);
                }
            }
        }
        let mut scripts = commands(source, "creature_ai_scripts")?;
        let delayed = ScriptTable::ALL
            .into_iter()
            .map(|table| table.source_table())
            .map(|table| Ok((table, commands(source, table)?)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        if let Some(altar) = delayed["areatrigger_scripts"].get(&762) {
            keep_altar_summon(&mut scripts, altar);
        }
        // The native fight owns Thermaplugg's encounter state, spell lists and shouts.
        if scripts.get(&780001).is_some_and(|steps| {
            steps
                .iter()
                .any(|c| c.kind == 37 && c.longs == [1, 1, 0, 0])
        }) {
            events.retain(|e| e.entry != 7800);
        }
        let game_events = if std::iter::once(&scripts)
            .chain(delayed.values())
            .flat_map(|table| table.values().flatten())
            .any(|command| command.kind == 53)
        {
            source
                .columns("game_event", &["entry", "length"])?
                .iter()
                .filter_map(|row| match row.number::<u32>("length") {
                    Ok(0) => None,
                    Ok(_) => Some(row.number("entry")),
                    Err(error) => Some(Err(error)),
                })
                .collect::<Result<_>>()?
        } else {
            BTreeSet::new()
        };
        let wanted = std::iter::once(&scripts)
            .chain(delayed.values())
            .flat_map(|table| table.values().flatten())
            .filter(|command| command.kind == 55)
            .flat_map(|command| command.longs)
            .collect();
        let named: BTreeSet<_> = std::iter::once(&scripts)
            .chain(delayed.values())
            .flat_map(|table| table.values().flatten())
            .filter(|c| c.target == 11)
            .map(|c| c.target_params[0])
            .collect();
        let mut named_creatures = BTreeMap::new();
        let creature_rows = source.columns(
            "creature",
            &["guid", "id", "id2", "id3", "id4", "id5", "map"],
        )?;
        for row in creature_rows.iter() {
            let spawn = row.number::<u32>("guid")?;
            if named.contains(&spawn) {
                let entry = row.number::<u32>("id")?;
                if entry != 0 {
                    named_creatures.insert(spawn, entry);
                }
            }
        }
        Ok(Self {
            named_creatures,
            source_maps: spawn_maps(&creature_rows)?,
            events,
            event_ai_entries: source
                .columns("creature_template", &["entry", "ai_name"])?
                .iter()
                .filter_map(|row| match row.text("ai_name") {
                    Ok("EventAI") => Some(row.number("entry")),
                    Ok(_) => None,
                    Err(error) => Some(Err(error)),
                })
                .collect::<Result<_>>()?,
            scripts,
            game_events,
            delayed,
            broadcasts,
            predicates,
            evaluable,
            quests: source
                .columns("quest_template", &["entry"])?
                .iter()
                .map(|r| r.number("entry"))
                .collect::<Result<_>>()?,
            spell_lists: crate::world_import::scripted_spell_lists(
                source,
                &source.rows("creature_spells")?,
                &wanted,
                &ranges,
                &mut BTreeMap::new(),
            )?
            .into_keys()
            .collect(),
            spells,
            items: source
                .columns("item_template", &["entry"])?
                .iter()
                .map(|row| row.number("entry"))
                .collect::<Result<_>>()?,
            gossip_menus: source
                .columns("gossip_menu", &["entry"])?
                .iter()
                .map(|row| row.number("entry"))
                .collect::<Result<_>>()?,
            factions: source
                .columns("faction_template", &["id"])?
                .iter()
                .map(|row| row.number("id"))
                .collect::<Result<_>>()?,
            guardian_entries,
            world: ScriptWorld::default(),
        })
    }

    // ScriptMgr rejects an unknown raw display before either script compiler sees the row.
    pub(crate) fn validate_displays(&mut self, displays: &std::collections::HashMap<u32, f32>) {
        for table in std::iter::once(&mut self.scripts).chain(self.delayed.values_mut()) {
            for commands in table.values_mut() {
                commands.retain(|command| {
                    let [id, raw, ..] = command.longs;
                    !matches!(command.kind, 23 | 24)
                        || id == 0
                        || raw == 0
                        || displays.contains_key(&id)
                });
            }
        }
    }

    pub(crate) fn set_script_world(
        &mut self,
        dump: &impl TableRows,
        mut world: ScriptWorld,
    ) -> Result<()> {
        let columns = [
            "entry",
            "effect1",
            "effect2",
            "effect3",
            "effectMiscValue1",
            "effectMiscValue2",
            "effectMiscValue3",
        ];
        // SpellModMgr creates missing spell_mod templates before applying zero-based
        // spell_effect_mod slots. The same rows must be legal EventAI casts and starters.
        for row in dump.columns("spell_template", &columns)?.iter() {
            let spell = row.number("entry")?;
            self.spells.insert(spell);
            for slot in 1..=3 {
                let effect = row.number::<u32>(&format!("effect{slot}"))?;
                // ScriptMgr::LoadSpellScripts (vMaNGOS d9173eca) keys effect 77 by spell ID.
                if effect == 77 {
                    world.roots.insert((ScriptTable::Spell, spell));
                } else if !world.object_events.events.is_empty()
                    && matches!(effect, 50 | 76 | 104 | 105)
                {
                    // EffectTransmitted, EffectSummonObjectWild and the two slot
                    // effects supported by spell_kind. Index only, never root a cast here.
                    let entry = row.number::<i64>(&format!("effectMiscValue{slot}"))?;
                    if let Ok(entry @ 1..) = u32::try_from(entry) {
                        world
                            .object_events
                            .summons
                            .entry(spell)
                            .or_default()
                            .insert(entry);
                    }
                } else if effect == 61 {
                    let event = row.number::<i64>(&format!("effectMiscValue{slot}"))?;
                    if let Ok(event @ 1..) = u32::try_from(event) {
                        world.roots.insert((ScriptTable::Event, event));
                    }
                }
            }
        }
        self.world = world;
        Ok(())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep EventAI dependency resolution and the ordered output passes together"
    )]
    pub(crate) fn assemble(
        &self,
        entries: &HashSet<u64>,
        templates: &HashSet<u64>,
    ) -> (EventAiPlan, serde_json::Value) {
        let mut plan = EventAiPlan::default();
        let mut definitions: BTreeMap<u32, Vec<String>> = BTreeMap::new();
        let mut findings = Findings::new();
        let mut used_texts = BTreeSet::new();
        used_texts.extend(
            [4403, 4564, 4561, 4558, 4560, 4559, 4583, 4484, 8546]
                .into_iter()
                .filter(|id| self.broadcasts.contains_key(id)),
        );
        // Force Create Elemental Totem (13910) speaks from its aura caster.
        used_texts.extend(self.broadcasts.range(5428..=5428).map(|(&id, _)| id));
        // Native scripts reference negative IDs outside the EventAI command graph.
        used_texts.extend(self.broadcasts.range((1u32 << 31)..).map(|(&id, _)| id));
        // Eastern Plaguelands defense messages have no creature speaker.
        used_texts.extend(self.broadcasts.range(13629..=13638).map(|(&id, _)| id));
        // Native scripts can summon these speakers without a local DB spawn
        // or a talk command in the EventAI and relay graph.
        for (speaker, lines) in [
            (
                4508,
                &[
                    1482, 1483, 1484, 1485, 1486, 1487, 1488, 1490, 1493, 1546, 1544, 1545, 1547,
                ][..],
            ),
            (
                9682,
                &[
                    5216, 5217, 5222, 5223, 5224, 5225, 5227, 5228, 5229, 5230, 5221, 5231, 5232,
                    5249, 5265,
                ],
            ),
            (
                1978,
                &[481, 482, 484, 534, 535, 536, 537, 538, 539, 541, 543, 544],
            ),
            (10936, &[7397, 7398, 7399, 7400, 7401, 7402, 7403]),
            (1379, &[510, 1936, 511, 498]),
            (3439, &[1031, 1039, 1032, 1040, 1033, 1043, 1041, 1044]),
            (
                3465,
                &[
                    1065, 1066, 1067, 1068, 1069, 1070, 1071, 1072, 1073, 1074, 1075,
                ],
            ),
            (4781, &[1638, 1591, 1592]),
            (
                4880,
                &[1610, 1611, 1612, 1614, 1615, 1617, 1618, 1630, 1631],
            ),
            (2610, &[6372, 854, 863]),
            (2713, &[816, 817, 818, 819, 821, 822, 891, 892, 897]),
            (2733, &[896]),
            (2768, &[845, 846, 847, 848, 849, 850, 851, 859, 889, 890]),
            (7780, &[3787, 3790, 3817, 3818, 3861, 3862]),
            (2691, &[3827]),
            (
                9520,
                &[
                    4903, 4904, 4905, 4906, 4907, 4908, 4909, 4911, 4912, 4913, 4918, 4927, 4928,
                    4929, 4930, 4931, 4932, 4933,
                ],
            ),
            (7850, &[3881, 3948, 3929]),
            (7897, &[3927, 3949]),
            (8400, &[4391, 4392, 4393, 4394, 4395, 4396, 4397, 4398]),
            (6238, &[2421]),
            (6248, &[2301, 2318, 2355, 2320]),
            (7956, &[4079, 4080, 4081, 5285, 4122, 4123, 4124, 4125]),
            (8579, &[10456, 10457]),
            (
                9999,
                &[
                    5393, 5394, 5395, 5396, 5397, 5398, 5399, 5400, 5401, 5402, 5403, 5404,
                ],
            ),
            (9997, &[5405, 5406]),
            (14530, &[9785]),
            (14503, &[9726]),
            (9623, &[5062, 5063, 5156, 5157, 5158, 5159]),
            (10427, &[5648, 5654, 5683]),
            (10646, &[5926, 5927, 5928, 5929, 5930]),
            (8516, &[4493, 4501, 4504, 4505, 4506, 4507, 9007, 9008][..]),
            (
                11832,
                &[
                    10866, 10867, 10868, 10869, 10870, 10871, 10872, 10873, 10876, 10877, 10878,
                    10879, 11027, 11030, 11282, 11283, 11290, 11291, 11292, 11293, 11294, 11295,
                    11296, 11297, 11298, 11299, 11300, 11301, 11302, 11303, 11304, 11305, 11306,
                    11309, 11310, 11311, 11312, 11313, 11314, 11315, 11316, 11317, 11319, 11320,
                    11323, 11324, 11326, 11327, 11329,
                ],
            ),
            (
                14720,
                &[
                    7237, 11525, 11526, 11527, 11528, 11529, 11538, 11540, 11541, 11563, 11614,
                    11615, 11616, 11619, 11620, 11621, 11622, 11623, 11624, 11625, 11626, 11627,
                    11628, 11629, 11630, 11631, 11646, 11647, 11648, 11651,
                ],
            ),
            (
                15183,
                &[
                    10762, 10829, 10830, 10831, 10832, 10833, 10836, 10837, 10838, 10839, 10840,
                    10841, 10842, 10843, 10844, 10845, 10846, 10847, 10848, 10849, 10850, 10851,
                    10852, 10853, 10854,
                ],
            ),
            (
                15381,
                &[
                    10901, 10902, 10903, 10904, 10907, 10908, 10909, 10910, 10911, 10912, 10913,
                    10914, 10915, 10916, 10917, 10920, 10921, 10922, 10923, 10924, 10925, 10926,
                    10927, 10928, 10929, 10930, 10931, 10932, 10933, 10934, 10935,
                ],
            ),
            (14887, &[10880, 10881][..]),
            (14888, &[10883, 10882]),
            (14889, &[10885, 10884]),
            (14890, &[10886, 10887]),
            (15625, &[11269]),
            (13716, &[8948, 8949, 8950, 8951, 8952, 8953, 8954, 8955][..]),
            (14353, &[9348, 9411][..]),
            (12464, &[7797]),
            (16573, &[7798]),
            (11486, &[9407]),
            (11497, &[9504, 9505]),
            (11498, &[9507]),
            (16226, &[12118]),
            (14325, &[9416, 9418, 9424, 9477, 9478]),
            (14482, &[9768]),
            (14483, &[9768]),
            (14506, &[9727]),
            (14494, &[9648, 9649, 9655, 9728]),
            (
                14484,
                &[
                    9683, 9680, 9682, 9653, 9650, 9652, 9654, 9712, 9713, 9714, 9715,
                ],
            ),
            (
                14485,
                &[
                    9683, 9680, 9682, 9653, 9650, 9652, 9654, 9712, 9713, 9714, 9715,
                ],
            ),
            (
                11946,
                &[10245, 10377, 10376, 8844, 8845, 8846, 8847, 8848, 8849],
            ),
            (
                11948,
                &[10243, 10373, 10374, 8838, 8839, 8840, 8841, 8842, 8843],
            ),
            (11947, &[10055, 10378, 10057]),
            (11949, &[10054, 10375, 10056]),
            (12159, &[9038]),
            (13437, &[8793, 10349, 10358]),
            (13438, &[8796, 10351]),
            (13439, &[8799, 10353, 10357]),
            (13441, &[8903, 8887, 8890, 8891]),
            (13577, &[8903, 8905, 8906, 8908]),
            (12096, &[9128, 9050, 8907, 8908]),
            (12097, &[9128, 9050, 8913, 8891]),
            (13176, &[8718, 8719, 8723]),
            (13257, &[8718, 8719, 8723]),
            (13179, &[8667, 10339, 10341]),
            (13180, &[8669, 10342, 10343]),
            (13181, &[8671, 10346, 10347]),
            (13236, &[8632, 8626, 8641, 8643, 8645]),
            (13442, &[8735, 8757, 8759, 8761]),
            (13256, &[8616, 8617, 8618, 8740]),
            (13419, &[8736, 8737, 8739]),
            (13446, &[8906]),
            (13449, &[8890]),
            (15209, &[10686, 10694, 10695, 10696]),
            (15211, &[10686, 10694, 10695, 10696]),
            (15212, &[10686, 10694, 10695, 10696]),
            (15307, &[10686, 10694, 10695, 10696]),
            (15206, &[10801, 10802, 10803, 10804]),
            (15207, &[10801, 10802, 10803, 10804]),
            (15208, &[10801, 10802, 10803, 10804]),
            (15220, &[10801, 10802, 10803, 10804]),
            (15203, &[10805, 10806, 10807, 10810]),
            (15204, &[10805, 10806, 10807, 10810]),
            (15205, &[10805, 10806, 10807, 10810]),
            (15305, &[10805, 10806, 10807, 10810]),
            (11261, &[7797][..]),
            (3695, &[1241]),
            (4971, &[5828]),
            // ScriptedAI Aggro, KilledUnit, JustDied, health yells and QuestRewarded lines.
            (3974, &[2655]),
            (3983, &[6204, 6205, 6206, 6207]),
            (3981, &[1376]),
            (7168, &[3167, 3165]),
            (9028, &[7797]),
            (4967, &[1751]),
            (15362, &[11191, 11193, 11194, 11195, 11196]),
            (6575, &[2842]),
            (15117, &[10579]),
            (5709, &[4703][..]),
            (5710, &[4490, 6217]),
            (5721, &[4364, 6220]),
            (14324, &[9472]),
            (8127, &[4166]),
            (7604, &[3882, 3884]),
            (7607, &[3744, 3785, 3811]),
            (7267, &[6067]),
            (14321, &[9413]),
            (14323, &[9413]),
            (14326, &[9413]),
            (11501, &[9481]),
            (11489, &[11727]),
            (10162, &[9907, 9845]),
            (10399, &[6527, 6289]),
            (11136, &[6451, 6452, 6453, 6454, 6455]),
            (3976, &[12389, 12390, 12470, 12472, 12469, 12471, 12473]),
            (3977, &[2973]),
            (10439, &[6425]),
            (10394, &[6415]),
            (10440, &[6398, 11812, 11813, 11814, 11815]),
            (
                14494,
                &[
                    9648, 9649, 9655, 9728, 9682, 9680, 9683, 9654, 9652, 9650, 9653, 9712, 9713,
                    9714, 9715,
                ],
            ),
            (
                16394,
                &[
                    12329, 12327, 12326, 12342, 12343, 12330, 12328, 12325, 12318, 12331,
                ],
            ),
            (
                16382,
                &[
                    12329, 12327, 12326, 12342, 12343, 12330, 12328, 12325, 12318, 12331,
                ],
            ),
            (16031, &[11816, 11817, 11931]),
            (16143, &[12420, 12421, 12422, 12243]),
            (
                16995,
                &[
                    13121, 13122, 13123, 13124, 13125, 13126, 13163, 13164, 13165,
                ],
            ),
        ] {
            if templates.contains(&speaker) {
                used_texts.extend(
                    lines
                        .iter()
                        .copied()
                        .filter(|id| self.broadcasts.get(id).is_some_and(|line| line.supported)),
                );
            }
        }
        // Native encounter, GameObject and OutdoorPvP handlers speak without a database talk command.
        for (speaker, lines) in [
            (646, &[1148, 1149][..]),
            (1000, &[16]),
            (3673, &[2102]),
            (7361, &[4328]),
            (7800, &[6173, 6174, 6175]),
            (8580, &[4485]),
            (
                7998,
                &[
                    4050, 4051, 4052, 4129, 4130, 4131, 4132, 5161, 4133, 4134, 4135, 4136, 4137,
                    4206, 4207, 4208, 4209, 4325, 4326, 4327, 4329, 4446, 5164,
                ],
            ),
            (
                3678,
                &[
                    1255, 1256, 1257, 1258, 1259, 1263, 1264, 1265, 1267, 1273, 1276, 2101,
                ],
            ),
            (3679, &[1268, 1269, 1271, 1272, 2103]),
            (8929, &[5429]), // Moira also speaks after changing to the High Priestess.
            (620, &[4714, 5170]),
            (
                14500,
                &[9702, 9703, 9704, 9705, 9706, 9769, 9770, 9771, 9742],
            ),
            (12923, &[8355, 8359, 8361]),
            (12924, &[8355, 8359, 8361]),
            (12925, &[8355, 8359, 8361]),
            (12936, &[8355, 8359, 8361]),
            (12937, &[8355, 8359, 8361]),
            (12938, &[8355, 8359, 8361]),
            (9022, &[5210]),
            (9023, &[5205, 5207, 5213, 5214, 5215]),
            (9677, &[5199]),
            (9678, &[5203]),
            (9679, &[5218]),
            (9680, &[5258]),
            (9500, &[5000, 5001, 5002]),
            (9503, &[5003, 5166, 5167, 5168, 5169, 5172, 5281]),
            (9502, &[5300]),
            (10429, &[5722, 5672, 5678, 5673, 5674]),
            (10556, &[5774]),
            (
                10162,
                &[
                    5635, 5640, 5709, 5720, 5721, 5824, 5665, 5671, 5666, 5667, 5668, 5669, 5664,
                    5719,
                ],
            ),
            (8895, &[5389, 5390]),
            (9545, &[5263, 5264, 5265]),
            (10096, &[5441, 5442, 5443, 5444, 5445, 5446]),
            (12858, &[8284, 8278, 8282, 8280, 8281]),
            (6177, &[2281]),
            (6172, &[2283]),
            (15077, &[10608, 10609, 10610]),
            (14515, &[10450, 10461, 10472]),
            (5391, &[1854, 1628, 1629, 1855, 2076, 1856]),
            (3584, &[1189, 1188]),
            (
                2917,
                &[
                    925, 926, 927, 928, 929, 930, 931, 932, 933, 935, 936, 937, 941,
                ],
            ),
            (3692, &[1236, 1237, 1243, 1244, 1250, 1251, 1252, 1253]),
            (6182, &[2360, 5269, 2369, 2358, 3090]),
            (4962, &[5827, 1743, 1744]),
            (4963, &[4169]),
            (12818, &[8265]),
            (
                4484,
                &[1292, 1372, 1294, 1373, 1309, 1310, 1374, 1313, 1499, 1315],
            ),
            (6487, &[6199, 6200]),
            (11382, &[10446, 10505, 10601]),
            (4961, &[1961, 1712, 1713, 1716, 1715]),
            (12277, &[7540, 7544, 7550, 7551, 7552]),
            (
                11218,
                &[6540, 6811, 6542, 6541, 6813, 6543, 6544, 6545, 6612, 6643],
            ),
            (6669, &[3012, 2704]),
            (646, &[1344, 1345]),
            (9499, &[5266]),
            (9033, &[5286]),
            (10812, &[6441, 6442, 6447]),
            (
                11583,
                &[9848, 9849, 9850, 9851, 9852, 9853, 9854, 9855, 9856],
            ),
            (9598, &[5004, 5005, 5008, 5023, 5026, 5029, 5036, 5474]),
            (
                11016,
                &[
                    6433, 6456, 6457, 6458, 6460, 6461, 6463, 6466, 6468, 6801, 6802,
                ],
            ), // Includes armed Arko’narin and Trey.
            (10683, &[5538]),
            (14506, &[9727]),
            (12018, &[7566, 8545, 7561, 7567, 7568, 7655, 7657, 7661]),
            (10926, &[7399, 7400, 7401, 7402]),
            (10936, &[7397, 7398, 7403]),
            (10937, &[7355]),
            (10938, &[7357]),
            (10939, &[7471]),
            (10944, &[7227, 7343, 7346]),
            (10946, &[7344]),
            (10948, &[7358, 7366, 7368, 7369, 7407]),
            (10950, &[7347, 7348, 7349, 7350, 7351, 7352, 7353, 7354]),
            (11502, &[7636, 7662]),
            (12435, &[9592]), // Razorgore orders the reinforcements to flee.
            (15263, &[11445, 11446, 11447]),
            (15299, &[11343, 11345, 11346, 11347, 11695]),
            (15340, &[11441, 11473, 11474]),
            (15355, &[10677]),
            (15378, &[10903, 10908, 10911, 10912]),
            (15379, &[10902, 10907, 10914]),
            (15380, &[10901, 10904, 10913]),
            (
                15381,
                &[
                    10909, 10915, 10917, 10920, 10923, 10924, 10925, 10926, 10930, 10931, 10933,
                    10934, 10935,
                ],
            ),
            (
                15382,
                &[10910, 10916, 10921, 10922, 10927, 10928, 10929, 10932],
            ),
            (15956, &[13004, 13006, 13007, 13008, 13009][..]),
            (
                15990,
                &[12990, 12991, 12992, 12995, 12996, 12997, 12998, 12999],
            ),
            (16980, &[12988, 12989, 12994]),
            (16168, &[10755]),
            (16446, &[10755]),
            (17079, &[13476, 13477, 13478, 13469]),
            (17080, &[13479, 13480, 13481, 13470]),
            (8891, &[5271]),                                // at_shadowforge_bridge
            (10096, &[5441, 5442, 5443, 5444, 5445, 5446]), // Ring of Law
            (15963, &[11700]),                              // TwinsIntroDialogue
            (15276, &[11453, 11702, 11707, 11709]),
            (15275, &[11706, 11708, 11710]),
        ] {
            if entries.contains(&speaker) {
                used_texts.extend(
                    lines
                        .iter()
                        .copied()
                        .filter(|id| self.broadcasts.contains_key(id)),
                );
            }
        }
        let mut summons = BTreeMap::new();
        let mut emitted = 0;
        let mut excluded = 0;
        let scripts = delayed::Scripts::compile(self, entries);
        let mut used_relays = BTreeSet::new();
        let mut ai = BTreeMap::<u32, BTreeSet<Start>>::new();
        let mut used_commands = BTreeSet::new();
        for event in &self.events {
            if !entries.contains(&u64::from(event.entry))
                // CreatureAISelector gives the named AI precedence. In particular, the
                // peasants roll Death's Door on a shot and the horse summons one spirit.
                || matches!(event.entry, 771 | 8400 | 8983 | 4967 | 14484 | 14485 | 14502)
                || !self.event_ai_entries.contains(&event.entry)
                || event.flags & 16 != 0
            {
                excluded += 1;
                continue;
            }
            match self.compile_event(event, templates, &scripts) {
                Ok((rule, compiled)) => {
                    used_commands.extend(event.actions);
                    definitions.entry(event.entry).or_default().push(rule);
                    plan.emitted_instructions += compiled.instructions.len() as u64;
                    used_texts.extend(compiled.texts);
                    summons.extend(compiled.summons);
                    plan.forced_template_entries.extend(compiled.templates);
                    plan.quest_event_entries.extend(compiled.quests);
                    if !self.world.object_events.events.is_empty() {
                        let starts = ai.entry(event.entry).or_default();
                        starts.extend(compiled.starts);
                        for id in &compiled.relays {
                            starts.extend(&scripts.definitions[id].starts);
                        }
                    }
                    used_relays.extend(compiled.relays);
                    emitted += 1;
                }
                Err(reason) => {
                    findings
                        .entry(reason)
                        .or_default()
                        .insert(format!("event:{}:creature:{}", event.id, event.entry));
                }
            }
        }
        self.world
            .include_scripts(&scripts, &mut plan, &mut used_relays, ai);
        for id in &used_relays {
            let script = &scripts.definitions[id];
            used_texts.extend(&script.texts);
            plan.quest_event_entries.extend(&script.quests);
        }
        plan.relay_definition_rows = used_relays
            .iter()
            .map(|id| scripts.definitions[id].encode(*id))
            .collect();
        let catalogue = super::encoded_catalogue_version(&plan.relay_definition_rows).to_string();
        plan.definition_rows = definitions
            .into_iter()
            .map(|(entry, rules)| {
                encode_definition(
                    entry,
                    &rules
                        .into_iter()
                        .map(|rule| {
                            rule.replace(super::RELAY_CATALOGUE_VERSION_PLACEHOLDER, &catalogue)
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        plan.definition_batches = pack_definition_batches(&plan.definition_rows);
        plan.broadcast_rows = used_texts
            .into_iter()
            .flat_map(|id| {
                std::iter::once(self.broadcasts[&id].row.clone()).chain((1..=8).filter_map(
                    move |locale| {
                        let key = lyracore_shared::chat::localized_broadcast_id(id, locale)?;
                        Some(self.broadcasts.get(&key)?.row.clone())
                    },
                ))
            })
            .collect();
        plan.summon_rows = summons.into_values().collect();
        plan.relay_definition_batches = vec![plan.relay_definition_rows.join("\n")];
        let summon_commands = self.scripts.values().flat_map(|commands| commands.iter().enumerate())
            .filter(|(_, command)| command.kind == 10)
            .map(|(step, command)| {
                // Encounter hooks can translate a command in its event context (Fenrus).
                let result = if used_commands.contains(&command.id) {
                    Ok(())
                } else {
                    self.compile_command(command, &mut Compiled::default(), templates).map(drop)
                };
                serde_json::json!({"script_id": command.id, "step": step, "supported": result.is_ok(),
                    "emitted": result.is_ok() && used_commands.contains(&command.id), "reason": result.err()})
            }).collect::<Vec<_>>();
        let manifest = serde_json::json!({
            "format_version": 1, "source": "vmangos", "family": "creature-ai",
            "counts": { "source_rules": self.events.len(), "emitted_rules": emitted, "excluded_rules": excluded, "dropped_rules": self.events.len() - emitted - excluded, "definitions": plan.definition_rows.len(), "emitted_instructions": plan.instruction_count(), "relays": plan.relay_definition_rows.len() },
            "summon_commands": summon_commands,
            "scripts": scripts.manifest(&self.delayed, &used_relays),
            "source_census": { "events": census(self.events.iter().map(|e| e.kind)), "event_flags": census(self.events.iter().map(|e| e.flags)), "commands": census(self.scripts.values().flatten().map(|c| c.kind)), "targets": census(self.scripts.values().flatten().map(|c| c.target)), "command_flags": census(self.scripts.values().flatten().map(|c| c.flags)) },
            "limitations": [],
            "findings": findings.into_iter().map(|(code, source_ids)| serde_json::json!({"code":format!("eventai.{code}"),"classification":"unsupported","occurrences":source_ids.len(),"source_ids":source_ids})).collect::<Vec<_>>()
        });
        (plan, manifest)
    }

    fn compile_event(
        &self,
        event: &Event,
        templates: &HashSet<u64>,
        scripts: &delayed::Scripts,
    ) -> std::result::Result<(String, Compiled), String> {
        if event.flags & !31 != 0 || event.chance == 0 || event.inverse_phases == u32::MAX {
            return Err("event-policy".into());
        }
        if !templates.contains(&u64::from(event.entry)) || super::fixture_id(event.entry) {
            return Err("subject".into());
        }
        let predicate = self
            .predicates
            .get(&event.condition)
            .and_then(Option::as_ref)
            .ok_or_else(|| format!("condition:{}", event.condition))?;
        let (trigger, recurrence) = event.compile()?;
        let mut compiled = Compiled::default();
        for id in event.actions.into_iter().filter(|id| *id != 0) {
            let commands = self
                .scripts
                .get(&id)
                .ok_or_else(|| format!("missing-command-list:{id}"))?;
            let before = compiled.instructions.len();
            for command in commands {
                // ScriptMgr drops an unavailable spell before resolving targets or conditions.
                if command.kind == 74 && !self.spells.contains(&command.longs[0]) {
                    continue;
                }
                if command.delay != 0 {
                    return Err("event-command-delay".into());
                }
                if command.kind == 48 && command.flags & 4 == 0 {
                    return Err("command:48:requires-lethal-self-damage".into());
                }
                if command.condition != 0
                    && self
                        .predicates
                        .get(&command.condition)
                        .and_then(Option::as_deref)
                        != Some("always")
                {
                    if !self.evaluable.contains(&command.condition) {
                        return Err(format!("command-condition:{}", command.condition));
                    }
                    compiled.guards.push(command.condition);
                } else {
                    compiled.guards.push(0);
                }
                let original = command;
                let local;
                let (command, prefix) = if command.needs_pair() {
                    let prefix = delayed::direct_selector(self, templates, command)?;
                    local = Command {
                        target: 0,
                        target_params: [0; 2],
                        flags: if command.kind == 48 { 4 } else { 0 },
                        condition: 0,
                        ..command.clone()
                    };
                    (&local, prefix)
                } else {
                    (command, String::new())
                };
                let instruction = if event.entry == 3977
                    && self
                        .source_maps
                        .get(&3977)
                        .is_none_or(|maps| maps.contains(&189))
                    && command.kind == 3
                    && command.target == 12
                    && command.target_params == [2, 0]
                    && command.flags == 0
                    && command.longs == [2, 0, 69, 2]
                    && command.ints == [101, 0, 0, 0]
                    && command.position == [3.0, 0.0, 0.0, 0.0]
                {
                    // DATA_MOGRAINE is local to Scarlet Monastery.
                    "notify-encounter:scarlet-monastery-mograine:approach-mograine".into()
                } else if event.entry == 4274
                    && event.kind == 6
                    && id == 427403
                    && command.kind == 10
                    && command.longs == [4275, 14000, 0, 0]
                    && command.ints == [0, 427403, -1, 3]
                    && command.flags == 0
                    && command.target == 0
                    && command.target_params == [0, 0]
                    && templates.contains(&4275)
                {
                    // Shadowfang's summon hook starts the script on the apparition.
                    compiled.relays.insert(427403);
                    compile_summon(command, &mut compiled)?
                } else if !prefix.is_empty()
                    && (matches!(command.kind, 9 | 11..=13 | 80..=82 | 87 | 89)
                        || matches!(command.kind, 2 | 4) && command.longs[0] == 9)
                {
                    delayed::resolved_object(self, original)?
                } else if command.kind == 37
                    && (command.longs[2] == 0 || matches!(event.entry, 7349 | 7351))
                {
                    self.encounter_command(event.entry, command)?
                } else if matches!(command.kind, 39 | 68 | 90 | 92) {
                    let target = if command.kind == 39 && command.target == 14 {
                        if command.flags & !(8 | 16) != 0 {
                            return Err("start-script-source-target-swap".into());
                        }
                        self.script_gameobject_target(command)?
                    } else if matches!(command.target, 10 | 11 | 24) {
                        delayed::creature_selection(self, templates, command)?
                    } else {
                        command.relay_target()?
                    };
                    let start = if command.kind != 39 {
                        let instruction = self.start_for_all(command, templates)?;
                        compiled.relays.insert(command.longs[0]);
                        instruction
                    } else {
                        let choices = delayed::choices(command)?;
                        compiled.relays.extend(&choices);
                        format!("start-script:{}", joined(&choices))
                    };
                    format!(
                        "{start}:{target}:{}",
                        super::RELAY_CATALOGUE_VERSION_PLACEHOLDER
                    )
                } else {
                    self.compile_command(command, &mut compiled, templates)?
                };
                if original.flags & 8 != 0 {
                    compiled.aborts.push(compiled.instructions.len() as u32);
                }
                self.collect_starts(command, &mut compiled.starts);
                compiled.instructions.push(format!("{prefix}{instruction}"));
            }
            if compiled.instructions.len() != before {
                compiled.ends.push(compiled.instructions.len() as u32);
            }
        }
        if compiled.instructions.is_empty()
            || compiled.instructions.len() > super::RELAY_STEP_BUDGET
        {
            return Err("command-list-budget".into());
        }
        compiled.relays = scripts.closure(compiled.relays)?;
        let guards = if compiled.guards.iter().any(|&id| id != 0) {
            format!(":{}", joined(&compiled.guards))
        } else {
            String::new()
        };
        let rule = format!(
            "{},{},{},{},{},lists:{}:{}:{}{guards},script:{}:{}:{},{}",
            event.id,
            trigger,
            event.chance.min(100),
            !event.inverse_phases,
            recurrence,
            u8::from(event.flags & 2 != 0),
            joined(&compiled.ends),
            joined(&compiled.aborts),
            u8::from(event.flags & 4 != 0),
            u8::from(event.flags & 8 != 0),
            predicate,
            compiled.instructions.join("+")
        );
        Ok((rule, compiled))
    }

    fn start_for_all(&self, command: &Command, templates: &HashSet<u64>) -> Result<String, String> {
        let [id, kind, entry, radius] = command.longs;
        if command.kind == 90 || command.kind == 92 {
            if ScriptTable::Generic.relay_id(id).is_none() || super::fixture_id(id) {
                return Err(format!("command:{}:script", command.kind));
            }
            if command.kind == 90 {
                // All authored groups choose one guaranteed script. Never roll per member.
                if delayed::choices(command)?
                    .iter()
                    .any(|&choice| choice != id)
                {
                    return Err("command:90:weighted-choice".into());
                }
                return Ok(format!("start-for-all:{id}:group:0:0"));
            }
            if kind == 0 {
                return Err("command:92:zone".into());
            }
            return Ok(format!(
                "start-for-all:{id}:zone:{kind}:{}",
                u8::from(entry != 0)
            ));
        }
        if ScriptTable::Generic.relay_id(id).is_none()
            || super::fixture_id(id)
            || radius == 0
            || kind > 3
        {
            return Err("command:68:parameters".into());
        }
        if entry != 0
            && ((kind == 0 && !self.world.gameobject_templates.contains(&entry))
                || (kind == 2 && !templates.contains(&u64::from(entry))))
        {
            return Err("command:68:missing-template".into());
        }
        Ok(format!("start-for-all:{id}:{kind}:{entry}:{radius}"))
    }

    fn map_event(&self, command: &Command) -> Result<(String, Vec<u32>), String> {
        let [a, b, c, d] = command.longs;
        let [w, x, y, z] = command.ints;
        let kind = command.kind;
        let callbacks =
            lyracore_shared::eventai::map_event_callbacks(kind, command.longs, command.ints)?;
        let conditions = match kind {
            61 | 63 | 69 => [w.max(0) as u32, y.max(0) as u32],
            64 if matches!(c, 1 | 2) => [b, 0],
            _ => [0, 0],
        };
        for condition in conditions.into_iter().filter(|id| *id != 0) {
            if !self.evaluable.contains(&condition) {
                return Err(format!("condition:{condition}"));
            }
        }
        Ok((
            format!("map-event:{kind}:{a}:{b}:{c}:{d}:{w}:{x}:{y}:{z}"),
            callbacks,
        ))
    }

    fn encounter_command(
        &self,
        entry: u32,
        command: &Command,
    ) -> std::result::Result<String, String> {
        let [field, state, operation, unused] = command.longs;
        let gong = matches!(entry, 7349 | 7351) && command.longs == [1, 1, 1, 0];
        if command.target != 0
            || command.target_params != [0, 0]
            || command.flags & !(4 | 8 | 16) != 0
            || (operation != 0 && !gong)
            || unused != 0
        {
            return Err("encounter-parameters".into());
        }
        let (map, binding) = match (entry, field) {
            (4789, 4) => (48, "blackfathom-deeps-shrine-four"),
            (5710, 6) => (109, "sunken-temple-jammalan"),
            (5709, 9) => (109, "sunken-temple-eranikus"),
            (1853, 0) => (289, "scholomance-gandling"),
            (10506, 7) => (289, "scholomance-kirtonos"),
            (5712..=5717, 5) => (109, "sunken-temple-protectors"),
            (9156, 43) => (230, "blackrock-depths-flamelash"),
            (9545 | 9547 | 9554, 100) if state == 2 => (230, "blackrock-depths-bar-patrons"),
            (10363, 7) => (229, "blackrock-spire-drakkisath"),
            (10394 | 10416 | 10417 | 10439 | 11030, 4) => (329, "stratholme-ramstein"),
            (11982, 5) => (409, "molten-core-magmadar"),
            (12557, 0) => (469, "blackwing-lair-razorgore"),
            (13533, 0) => (349, "maraudon-larva-spewer"),
            (14322, 6) if state == 4 => (429, "dire-maul-kreeg"),
            (7349 | 7351, 1) if gong => (129, "razorfen-downs-gong"),
            (3976, 1) if state <= 3 => (189, "scarlet-monastery-mograine"),
            (3977, 1) if state == 0 => (189, "scarlet-monastery-mograine"),
            (4832, 10) => (48, "blackfathom-deeps-kelris"),
            // The six ReachedHome scripts write TYPE_LYCEUM, not TYPE_TOMB_OF_SEVEN.
            (9034..=9038 | 9040, 4) if state == 2 => (230, "blackrock-depths-lyceum"),
            (9034..=9040, 3) => (230, "blackrock-depths-tomb-of-seven"),
            (11492, 11) => (429, "dire-maul-alzzin"),
            (14353, 6) if state == 3 => (429, "dire-maul-gordok-tribute"),
            (4625, 1) if state == 3 => (47, "razorfen-kraul-ward-keepers"),
            (3849 | 3850, 1) if state == 3 => (33, "shadowfang-keep-courtyard"),
            (10000, 5) if state == 3 => (33, "shadowfang-keep-intro"),
            (4627, 6) if (1..=3).contains(&state) => (33, "shadowfang-keep-voidwalker"),
            (3914, 2) => (33, "shadowfang-keep-rethilgore"),
            (4274, 3) => (33, "shadowfang-keep-fenrus"),
            (3927, 4) => (33, "shadowfang-keep-nandos"),
            (8440, 8) => (109, "sunken-temple-avatar"),
            (3671, 0) => (43, "wailing-caverns-anacondra"),
            (3669, 1) => (43, "wailing-caverns-cobrahn"),
            (3670, 2) => (43, "wailing-caverns-pythas"),
            (3673, 3) => (43, "wailing-caverns-serpentis"),
            (3654, 5) => (43, "wailing-caverns-mutanus"),
            (14509, 6) => (309, "zul-gurub-thekal"),
            (14509 | 11347 | 11348, 7) => (309, "zul-gurub-death-time"),
            (14509 | 11347 | 11348, 8) => (309, "zul-gurub-rez-time"),
            (15471, 1) => (509, "ruins-of-ahnqiraj-andorov"),
            (10440, 5) => (329, "stratholme-baron"),
            (10917, 7) if state == 2 => (329, "stratholme-aurius"),
            (10440, 7) => (329, "stratholme-aurius"),
            (7271, 4) => (209, "zul-farrak-zumrah"),
            (8127, 5) => (209, "zul-farrak-antusul"),
            (11391, 5) => (309, "zul-gurub-ohgan"),
            (15341, 2) => (509, "ruins-of-ahnqiraj-rajaxx"),
            _ => return Err(format!("encounter-binding:{entry}:{field}")),
        };
        if entry != 4789
            && self
                .source_maps
                .get(&entry)
                .is_some_and(|maps| !maps.contains(&map))
        {
            return Err(format!("encounter-cross-map:{entry}:{field}"));
        }
        let signal = match state {
            2 if map == 189 => "mograine-fell",
            3 if map == 189 => "mograine-revived",
            0 => "reset",
            1 => "begin",
            2 => "fail",
            3 => "complete",
            4 if map == 309 && matches!(field, 7 | 8) => "record-time",
            4 if matches!(
                entry,
                3671 | 11391 | 14322 | 10394 | 10416 | 10417 | 10439 | 11030
            ) =>
            {
                "special"
            }
            4 if entry == 11492 => "break-alzzin-crumble-wall",
            _ => return Err(format!("encounter-state:{entry}:{field}:{state}")),
        };
        Ok(format!("notify-encounter:{binding}:{signal}"))
    }

    fn add_aura(&self, command: &Command) -> std::result::Result<String, String> {
        let [spell, flags, ..] = command.longs;
        if spell == 0 || !self.spells.contains(&spell) {
            return Err("command:74:missing-spell".into());
        }
        // Keep the existing permanence bit for stored definitions.
        match flags {
            0 => Ok(format!("add-aura:{spell}:0")),
            8 => Ok(format!("add-aura:{spell}:1")),
            1..=7 | 9..=15 => Ok(format!("add-aura:{spell}:flags.{flags}")),
            _ => Err("command:74:aura-flags".into()),
        }
    }

    fn interrupt_casts(&self, command: &Command) -> std::result::Result<String, String> {
        let [with_delayed, spell, ..] = command.longs;
        if spell != 0 && !self.spells.contains(&spell) {
            return Err("command:5:missing-spell".into());
        }
        // `withDelayed` also cancels the travelling spell still in the generic slot.
        Ok(if with_delayed == 0 {
            format!("interrupt-casts:{spell}")
        } else {
            format!("interrupt-casts:{spell}:delayed")
        })
    }

    // Map::ScriptCommand_CreatureSpells rolls once. Both an explicit zero and the
    // unallocated part of the roll clear the list, including holes before later choices.
    fn creature_spells(&self, command: &Command) -> std::result::Result<String, String> {
        let mut choices = Vec::new();
        for (id, chance) in command.longs.into_iter().zip(command.ints) {
            let chance = usize::try_from(chance).map_err(|_| "spell-list-weight")?;
            if chance > 100 - choices.len() || (id != 0 && chance == 0) {
                return Err("spell-list-weight".into());
            }
            if id != 0 && !self.spell_lists.contains(&id) {
                return Err("spell-list-dependency".into());
            }
            choices.extend(std::iter::repeat_n(id, chance));
        }
        choices.resize(100, 0);
        Ok(format!("spell-list:{}", joined(&choices)))
    }

    fn meeting_stone(&self, command: &Command) -> std::result::Result<String, String> {
        let area = command.longs[0];
        if area == 0 {
            return Err("command:36:area".into());
        }
        Ok(format!("meeting-stone:{area}"))
    }

    // vMaNGOS d9173eca ScriptMgr::LoadScripts and Maps/ScriptCommands.h, 53/57/58.
    fn event_or_cooldown(&self, command: &Command) -> std::result::Result<String, String> {
        let [id, value, overwrite, _] = command.longs;
        match command.kind {
            53 if id != 0 && self.game_events.contains(&id) => Ok(format!(
                "game-event:{id}:{}:{}",
                u8::from(value != 0),
                u8::from(overwrite != 0)
            )),
            53 => Err("command:53:missing-event".into()),
            58 if id == 0 || self.spells.contains(&id) => Ok(format!("remove-cooldown:{id}")),
            57 if id != 0 && self.spells.contains(&id) => {
                let ms = value
                    .checked_mul(1000)
                    .filter(|&ms| ms != 0)
                    .ok_or("command:57:duration")?;
                Ok(format!("add-cooldown:{id}:{ms}"))
            }
            _ => Err(format!("command:{}:missing-spell", command.kind)),
        }
    }

    fn item_command(&self, command: &Command) -> std::result::Result<String, String> {
        let [entry, count, ..] = command.longs;
        if entry == 0 || !self.items.contains(&entry) {
            return Err(format!("command:{}:missing-item", command.kind));
        }
        if count == 0 {
            return Err(format!("command:{}:amount", command.kind));
        }
        let action = if command.kind == 40 {
            "remove-item"
        } else {
            "create-item"
        };
        Ok(format!("{action}:{entry}:{count}"))
    }

    // ScriptMgr checks all three item references even when the command resets the template.
    fn equipment(&self, command: &Command) -> std::result::Result<String, String> {
        let [main, off, ranged, _] = command.ints;
        for slot in [main, off, ranged] {
            if slot > 0 && !self.items.contains(&(slot as u32)) {
                return Err("command:19:missing-item".into());
            }
        }
        let reset = u8::from(command.longs[0] != 0);
        Ok(format!("set-equipment:{reset}:{main}:{off}:{ranged}"))
    }

    fn script_gameobject_target(&self, command: &Command) -> Result<String, String> {
        let [spawn, unused] = command.target_params;
        if unused != 0 || !self.world.gameobject_spawns.contains_key(&spawn) {
            return Err(format!("target:14:spawn:{spawn}"));
        }
        Ok(format!(
            "gameobject-guid.{}",
            crate::world_import::go_guid(spawn)
        ))
    }

    fn script_creature_guid(&self, spawn: u32) -> std::result::Result<u64, String> {
        let entry = self
            .world
            .creature_spawns
            .get(&spawn)
            .or_else(|| self.named_creatures.get(&spawn))
            .ok_or_else(|| format!("target:11:spawn:{spawn}"))?;
        Ok(crate::world_import::world_guid(
            u64::from(*entry),
            u64::from(spawn),
        ))
    }

    fn terminate_condition(&self, command: &Command) -> std::result::Result<String, String> {
        let [condition, quest, flags, unused] = command.longs;
        if !self.evaluable.contains(&condition) {
            return Err(format!("condition:{condition}"));
        }
        if quest != 0 && !self.quests.contains(&quest) {
            return Err(format!("command:32:quest:{quest}"));
        }
        if flags > 1 || unused != 0 {
            return Err("command:32:parameters".into());
        }
        Ok(format!("terminate-condition:{condition}:{quest}:{flags}"))
    }

    // Map::ScriptCommand_Talk chooses from the contiguous prefix of text IDs.
    fn speech_ids(&self, c: &Command, texts: &mut BTreeSet<u32>) -> Result<String, String> {
        let ids = c
            .ints
            .into_iter()
            .take_while(|id| *id != 0)
            .map(u32::try_from)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| "broadcast-id")?;
        if ids.is_empty()
            || ids
                .iter()
                .any(|id| !self.broadcasts.get(id).is_some_and(|text| text.supported))
        {
            return Err("broadcast-dependency".into());
        }
        texts.extend(&ids);
        Ok(joined(&ids))
    }

    fn flee(&self, seek: bool, texts: &mut BTreeSet<u32>) -> Result<String, String> {
        if !self
            .broadcasts
            .get(&1150)
            .is_some_and(|text| text.supported)
        {
            return Err("broadcast-dependency".into());
        }
        texts.insert(1150);
        Ok(if seek {
            "seek-assistance:1150"
        } else {
            "flee:1150"
        }
        .into())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "One dispatch table maps EventAI command IDs to instructions"
    )]
    fn compile_command(
        &self,
        command: &Command,
        compiled: &mut Compiled,
        templates: &HashSet<u64>,
    ) -> std::result::Result<String, String> {
        let c = command;
        let [a, b, d, e] = c.longs;
        let unsupported = || format!("command:{}:parameters", c.kind);
        if c.flags & !31 != 0 {
            return Err("command-flags".into());
        }
        if c.kind == 10 && a != 0 && !super::fixture_id(a) && templates.contains(&u64::from(a)) {
            if c.target == 29
                && c.flags & 7 == 6
                && c.ints == [8, 0, -1, 1]
                && c.position == [0.0; 4]
                && e != 0
            {
                // FindScriptFinalTargets swaps the random object into the source slot
                // before TARGET_SELF. Both placement and UNIQUE_TEMP use that object.
                let [object, radius] = c.target_params;
                if object == 0 || radius == 0 || !self.world.gameobject_templates.contains(&object)
                {
                    return Err(unsupported());
                }
                compiled.templates.insert(u64::from(a));
                return Ok(format!(
                    "spawn-at-random-object:{object}:{radius}:{a}:{b}:{}:{e}",
                    d.max(1)
                ));
            }
            if c.target == 10
                && c.flags & 7 == 0
                && c.target_params != [0, 0]
                && c.ints[0..3] == [0, 0, 0]
                && d == 0
                && e == 0
                && c.position == [0.0; 4]
            {
                let target = delayed::creature_selection(self, templates, c)?;
                let despawn = delayed::despawn_rule(c.ints[3]).ok_or_else(unsupported)?;
                compiled
                    .templates
                    .extend([u64::from(a), u64::from(c.target_params[0])]);
                return Ok(format!("spawn-at-actor:{a}:{target}:{b}:{despawn}"));
            }
        }
        if matches!(c.kind, 57 | 58) {
            // The final source is the actor unless the script swaps in a selected unit.
            let source = match (c.flags & 3, c.target, c.target_params) {
                (0, _, _) | (3, 0, [0, 0]) => "self".to_owned(),
                (1, _, _) => "provided".to_owned(),
                (2, 10 | 11 | 24, _) => delayed::creature_selection(self, templates, c)?,
                (2, _, _) => {
                    let selector = Command {
                        flags: 0,
                        ..c.clone()
                    };
                    if matches!(c.target, 22 | 23) {
                        selector.map_event_unit()?
                    } else {
                        selector.target()?.to_owned()
                    }
                }
                _ => return Err(unsupported()),
            };
            return Ok(format!("{}:{source}", self.event_or_cooldown(c)?));
        }
        if c.kind == 53 {
            return self.event_or_cooldown(c);
        }
        if c.kind == 70
            && (c.condition != 0 || c.flags & 4 != 0 || (c.flags & 3 != 0 && c.target != 0))
        {
            if !self.quests.contains(&a) {
                return Err(unsupported());
            }
            return delayed::direct_group(self, templates, c);
        }
        // Item commands, talk credit and group failure accept the player on either side. With no
        // selector or guard, swapping the original creature and player is immaterial.
        if matches!(c.kind, 17 | 40 | 70 | 83)
            && c.target == 0
            && c.target_params == [0; 2]
            && c.flags & 3 != 0
            && c.flags & 4 == 0
            && c.condition == 0
        {
            let original = Command {
                flags: c.flags & !3,
                ..c.clone()
            };
            return self.compile_command(&original, compiled, templates);
        }
        if matches!(c.kind, 37 | 38) {
            // Resolve the selector before applying the final swap. A supplied
            // participant can be a player or an object as well as a creature.
            let selector = Command {
                flags: 0,
                ..c.clone()
            };
            let target = match c.target {
                0 => selector.target()?.to_owned(),
                14 if c.flags & 1 == 0 => self.script_gameobject_target(c)?,
                10 | 11 | 24 if c.flags & 1 == 0 => {
                    delayed::creature_selection(self, templates, &selector)?
                }
                22 | 23 if c.flags & 1 == 0 => selector.map_event_unit()?,
                _ => return Err(unsupported()),
            };
            return Ok(format!(
                "instance-write:{target}:{}:{}",
                c.flags & 7,
                c.instance_write()?
            ));
        }
        if matches!(c.kind, 19 | 23 | 24)
            && (c.flags & 3 != 0
                || c.condition != 0
                || (c.kind == 24 && c.flags & 8 != 0)
                || (c.target != 0 && c.kind != 19))
        {
            let action = if c.kind == 19 {
                self.equipment(c)?
            } else {
                let (action, entry) = c.display_change(templates)?;
                compiled.templates.extend(entry);
                action
            };
            return delayed::direct_appearance(self, templates, c, &action);
        }
        if c.kind == 3 && c.flags & 3 == 0 {
            return delayed::direct_move(self, templates, c);
        }
        if matches!(c.kind, 74 | 85)
            && c.target == 0
            && c.target_params == [0; 2]
            && c.flags & 3 != 0
        {
            // With no intervening selector the two swaps cancel. TARGET_SELF runs last.
            let target = match (c.flags & 3 == 3, c.flags & 4 != 0) {
                (false, false) => "source.provided",
                (false, true) => "self.provided",
                (true, false) => "provided",
                (true, true) => "self",
            };
            return if c.kind == 74 {
                Ok(format!("{}:{target}", self.add_aura(c)?))
            } else {
                Ok(format!("send-script-event:{a}:{b}:{target}"))
            };
        }
        if c.kind == 85 && c.target == 10 && c.flags & 7 == 2 && c.condition == 0 {
            let [entry, radius] = c.target_params;
            if radius == 0 || !templates.contains(&u64::from(entry)) {
                return Err(unsupported());
            }
            return Ok(format!("send-nearby-event:{entry}:{radius}:{a}:{b}"));
        }
        if matches!(c.kind, 78 | 79 | 91) {
            return delayed::direct_group(self, templates, c);
        }
        if c.kind == 71 {
            let guid = match (c.target, c.target_params, c.flags & 3) {
                (0, [0, 0], 0) => 0,
                // Private Hendel swaps each sentry into the source slot.
                (11, [spawn, 0], 2) => self.script_creature_guid(spawn)?,
                _ => return Err(unsupported()),
            };
            return Ok(format!("respawn-creature:{guid}:{}", u8::from(a != 0)));
        }
        if matches!(c.kind, 41 | 76) {
            return delayed::direct_object_source(self, templates, c);
        }
        if matches!(c.kind, 11..=13 | 87) {
            return delayed::direct_object_command(self, templates, c);
        }
        if (matches!(c.kind, 2 | 4) && a == 9)
            || matches!(c.kind, 9 | 80..=82)
            || (c.kind == 89 && (c.target != 14 || c.flags & 5 != 0))
        {
            return delayed::eventai_gameobject(self, templates, c);
        }
        // The practicing guard stops itself, then the victim captured for the same action.
        if c.kind == 73 && c.target == 0 && c.target_params == [0, 0] {
            match c.flags & !8 {
                0 | 4 => return Ok("combat-stop:self".into()),
                1 => return Ok("combat-stop:provided".into()),
                _ => {}
            }
        }
        // The creature cannot be the object. Swapping the final pair still animates
        // the same spawn because command 89 accepts either side.
        if c.kind == 89 && c.target == 14 && c.flags & 5 == 0 {
            let [spawn, unused] = c.target_params;
            if unused != 0 || !self.world.gameobject_spawns.contains_key(&spawn) {
                return Err(format!("target:14:spawn:{spawn}"));
            }
            return Ok(format!(
                "{}:{}",
                c.custom_animation()?,
                crate::world_import::go_guid(spawn)
            ));
        }
        // Resolve each step independently. The initial swap without a selector
        // makes the supplied unit (e.g. Whitemane on resurrection) the actor.
        if c.extra_creature_action() {
            let source = if c.target == 0 {
                "provided".to_owned()
            } else {
                delayed::creature_selection(self, templates, c)?
            };
            let local = Command {
                target: 0,
                target_params: [0; 2],
                flags: c.flags & 8,
                ..c.clone()
            };
            let action = if c.kind == 4 && a == 46 && b & !SCRIPT_UNIT_FLAGS == 0 && d <= 2 {
                format!(
                    "modify-unit-flags:{b}:{}",
                    ["toggle", "add", "remove"][d as usize]
                )
            } else {
                self.compile_command(&local, compiled, templates)?
            };
            return Ok(format!("as:{source}:{action}"));
        }
        let friendly_cast = c.friendly_cast();
        let swapped_cast = (c.kind == 15 && matches!(c.target, 22 | 24) && c.flags & 7 == 2)
            || (friendly_cast && c.flags & 2 != 0);
        let selects_creature = matches!(
            (c.kind, c.target),
            (0 | 26 | 74 | 85, 10 | 11 | 24) | (15, 10) | (61..=66 | 69, 24)
        );
        let swaps_creature = selects_creature && !matches!(c.kind, 15 | 26);
        if c.flags & 3 != 0 && !swaps_creature && !swapped_cast && !friendly_cast {
            return Err(format!("command:{}:source-target-swap", c.kind));
        }
        if matches!(c.kind, 72 | 75) {
            let operation = if c.kind == 72 {
                "assist-unit"
            } else {
                "add-threat"
            };
            if let (23, [event, 0], 0) = (c.target, c.target_params, c.flags & 4) {
                if event == 0 {
                    return Err(unsupported());
                }
                return Ok(format!("{operation}:map-event:{event}"));
            }
            return Ok(format!("{operation}:{}", c.target()?));
        }
        if c.kind == 35 && c.flags & 4 == 0 {
            return match (c.longs, c.target, c.target_params) {
                ([0, 0, 0, 0], 0, [0, 0]) => Ok("turn-to-target".into()),
                ([0, 0, 0, 0], 25, [radius, 0]) if radius > 0 => {
                    Ok(format!("turn-to-player:{radius}"))
                }
                ([1, 0, 0, 0], 0, [0, 0]) if c.position[3].is_finite() => {
                    Ok(format!("face-orientation:{}", c.position[3]))
                }
                _ => Err(unsupported()),
            };
        }
        // d9173eca ScriptCommand_ModifyFlags and ScriptCommand_SetPhase read only source.
        // Infantry 1518402 selects its victim and Zul'Farrak 727602/728602 select spawn
        // 81524 without swapping it in.
        let source_only = c.flags & 7 == 0 && matches!((c.kind, c.target), (4, 1) | (44..=46, 11));
        let target = if source_only {
            "provided".to_owned()
        } else if friendly_cast {
            let [range, argument] = c.target_params;
            let initial = if c.flags & 1 != 0 { "swap." } else { "" };
            format!("friendly.{initial}{}.{range}.{argument}", c.target)
        } else if swapped_cast {
            let selector = Command {
                flags: c.flags & !2,
                ..c.clone()
            };
            if c.target == 24 {
                delayed::creature_selection(self, templates, &selector)?
            } else {
                selector.map_event_unit()?
            }
        } else if selects_creature {
            delayed::creature_selection(self, templates, c)?
        } else if matches!(c.kind, 0 | 15 | 26 | 61..=66 | 69 | 74 | 85)
            && matches!(c.target, 22 | 23)
        {
            c.map_event_unit()?
        } else {
            c.target()?
        };
        let actor = source_only || (c.target == 0 && c.flags & 3 == 0);
        let no_extra = d == 0 && e == 0;
        match c.kind {
            0 => {
                let (mode, _) = speech_mode(a).ok_or_else(unsupported)?;
                let ids = self.speech_ids(c, &mut compiled.texts)?;
                Ok(format!("speak:{mode}:{target}:{ids}"))
            }
            // The targeted rows use one animation and turn to the unit after two seconds.
            1 if c.ints[0] == 1 && b == 0 && matches!(c.target, 0 | 1) => {
                Ok(format!("targeted-emote:{a}:{target}"))
            }
            1 if actor && c.ints[0] == 0 => {
                let count = 1 + c.longs[1..].iter().take_while(|id| **id != 0).count();
                if c.longs[..count].iter().any(|id| *id > i32::MAX as u32) {
                    return Err(unsupported());
                }
                Ok(if count == 1 {
                    format!("emote:{a}:self")
                } else {
                    format!("random-emote:{}", joined(&c.longs[..count]))
                })
            }
            2 if actor => match (a, b) {
                (147, 0) => Ok("npc-flags:clear".into()),
                (147, 1) => Ok("npc-flags:gossip".into()),
                (147, 2) => Ok("npc-flags:quest".into()),
                (147, 3) => Ok("npc-flags:gossip-and-quest".into()),
                // d9173eca UpdateFields.h FIELD_UNIT_FIELD_RESISTANCES_02 through _06.
                (157..=161, value) => Ok(format!("resistance:{}:{}", a - 155, value as i32)),
                (29, max) => Ok(format!("max-mana:{max}")),
                (165, ap) => Ok(format!("attack-power:{ap}")),
                (23, 0) => Ok("mana:empty".into()),
                (37, 0) => Ok("virtual-main-hand:clear".into()),
                _ => Err(unsupported()),
            },
            4 if actor && a == 147 && b & !SCRIPT_NPC_FLAGS == 0 && d <= 2 => Ok(format!(
                "npc-flags:{b}:{}",
                ["toggle", "add", "remove"][d as usize]
            )),
            4 if actor && a == 46 && b & !SCRIPT_UNIT_FLAGS == 0 && d <= 2 => {
                let flag = match b {
                    _ if d == 0 => return Ok(format!("modify-unit-flags:{b}:toggle")),
                    2 => "not-attackable",
                    256 => "immune-to-players",
                    512 => "immune-to-creatures",
                    768 => "immune-to-players-and-creatures",
                    33554432 if d == 1 => "not-selectable",
                    _ => {
                        return Ok(format!(
                            "modify-unit-flags:{b}:{}",
                            ["toggle", "add", "remove"][d as usize]
                        ))
                    }
                };
                Ok(format!(
                    "unit-flags:{}:{flag}",
                    if d == 1 { "set" } else { "clear" }
                ))
            }
            5 if c.target <= 1 => self.interrupt_casts(c),
            6 if actor => c.teleport(),
            30 if a != 0 => Ok(format!("taxi-path:{a}:{target}")),
            70 if target == "provided" && self.quests.contains(&a) => Ok(format!("fail-quest:{a}")),
            83 if target == "provided" => Ok("talk-credit".into()),
            70 if self.quests.contains(&a) => Ok(format!("fail-quest:{a}:{target}")),
            83 => Ok(format!("talk-credit:{target}")),
            7 if c.target == 0
                && c.flags & 7 == 0
                && d <= 1
                && e == 0
                && self.quests.contains(&a) =>
            {
                compiled.quests.insert(a);
                Ok(format!("script-quest-event:{a}:{b}:{d}"))
            }
            8 if a != 0 && c.target == 0 && c.flags & 7 == 0 && no_extra => {
                let policy = if b == 0 {
                    "selected-character"
                } else {
                    "eligible-group"
                };
                Ok(format!("kill-credit:{a}:{policy}"))
            }
            // Fixed-position summons with no attack target. UNIQUE_TEMP counts
            // living temporary creatures. SET_RUN is independent of the child script.
            10 if actor
                && a != 0
                && c.flags & 7 == 0
                && c.position[..3] != [0.0; 3]
                && templates.contains(&u64::from(a))
                && !super::fixture_id(a)
                && c.ints[0..2] != [0, 0] =>
            {
                let suffix = match c.ints {
                    [8, 0, -1, 1] if e > 0 => format!("limit:{}:{e}", d.max(1)),
                    [run @ (0 | 1), id @ 1..=i32::MAX, -1, 1 | 10]
                        if no_extra && ScriptTable::Generic.relay_id(id as u32).is_some() =>
                    {
                        compiled.relays.insert(id as u32);
                        let mode = if run == 1 { "run-script" } else { "script" };
                        format!("{mode}:{id}:{}", super::RELAY_CATALOGUE_VERSION_PLACEHOLDER)
                    }
                    _ => return Err(unsupported()),
                };
                Ok(format!("{}:{suffix}", compile_summon(c, compiled)?))
            }
            10 if actor
                && a != 0
                && no_extra
                && c.ints[0..2] == [0, 0]
                && !super::fixture_id(a)
                && templates.contains(&u64::from(a)) =>
            {
                compile_summon(c, compiled)
            }
            74 if target == "self" => self.add_aura(c),
            74 => Ok(format!("{}:{target}", self.add_aura(c)?)),
            85 => Ok(format!("send-script-event:{a}:{b}:{target}")),
            14 if actor && c.longs == [0; 4] => Ok("remove-all-auras".into()),
            14 if actor && b == 0 && self.spells.contains(&a) => {
                Ok(format!("remove-aura:{a}:self"))
            }
            15 if b & !CARRIED_CAST_FLAGS == 0 => {
                if !self.spells.contains(&a) {
                    return Err(format!("command:{}:missing-spell", c.kind));
                }
                if let Some(entry) = self.guardian_entries.get(&a) {
                    if !templates.contains(&u64::from(*entry)) {
                        return Err("guardian-template-dependency".into());
                    }
                    compiled.templates.insert(u64::from(*entry));
                }
                let roles = if friendly_cast && c.flags & 4 != 0 {
                    if swapped_cast {
                        "selected:caster"
                    } else {
                        "actor:caster"
                    }
                } else if swapped_cast {
                    "selected:actor"
                } else {
                    "actor:selected"
                };
                Ok(format!(
                    "cast:{a}:{target}:{}:{}:{roles}:{}:0:{}:0:0:{}",
                    u8::from(b & 1 != 0),
                    if b & 2 != 0 { "triggered" } else { "direct" },
                    u8::from(b & 32 != 0),
                    u8::from(b & 256 != 0),
                    u8::from(b & 4 != 0)
                ))
            }
            16 => Ok(format!("play-sound:{a}:{b}:{target}")),
            36 => Ok(format!("{}:{target}", self.meeting_stone(c)?)),
            17 | 40 => Ok(format!("{}:{target}", self.item_command(c)?)),
            18 if actor && b == 0 && no_extra => Ok(format!("force-despawn:{a}")),
            18 if actor && no_extra => Ok(format!("force-despawn:{a}:{b}")),
            // The target selection never changes the source without a swap.
            19 if c.flags & !(4 | 8) == 0 => self.equipment(c),
            20 if b > 1 => Err("command:20:datalong2-must-be-boolean".into()),
            20 if actor && (a != 19 || c.flags == 0) && matches!(a, 6 | 7 | 19) => {
                c.targeted_motion()
            }
            20 if actor && a == 2 => Ok(c.movement_waypoints()),
            20 if actor && a == 15 => c.follow(),
            20 if actor && e == 0 => Ok(format!("push-idle:{}", c.idle_movement()?)),
            20 if actor => Ok(format!("idle:{}", c.idle_movement()?)),
            22 if actor && a == 0 => Ok("restore-faction".into()),
            // CreatureDefines.h TEMPFACTION_RESTORE_COMBAT_STOP (243401 and 981606).
            22 if actor && matches!(b, 2 | 3) && no_extra && self.factions.contains(&a) => {
                Ok(format!("faction-until-combat-stop:{a}"))
            }
            22 if actor && matches!(b, 4 | 5) && no_extra && self.factions.contains(&a) => {
                Ok(format!("faction-until-home:{a}"))
            }
            22 if actor && a != 0 && b <= 1 && no_extra => Ok(format!("faction:{a}")),
            23 | 24 if actor => {
                let (instruction, entry) = c.display_change(templates)?;
                compiled.templates.extend(entry);
                Ok(instruction)
            }
            27 if actor
                && a != 0
                && b == 0
                && !super::fixture_id(a)
                && templates.contains(&u64::from(a)) =>
            {
                compiled.templates.insert(u64::from(a));
                Ok(format!("update-creature-template:{a}"))
            }
            25 if actor && a <= 1 => Ok(format!(
                "walking:{}",
                if a == 1 {
                    "run-default"
                } else {
                    "walk-default"
                }
            )),
            26 => Ok(format!("attack-start:{target}")),
            28 if actor && a <= 8 => Ok(format!("set-stand-state:{a}")),
            29 if a == 0 && c.flags & 3 == 0 => {
                let percent = c.threat_percent()?;
                Ok(format!("threat-selected:{percent}:{target}"))
            }
            29 if c.flags & 3 == 0 => c.modify_threat(),
            32 if target == "provided" && c.flags & !8 == 0 => self.terminate_condition(c),
            33 if actor => Ok("evade:0".into()),
            42 if c.target <= 1 && a <= 1 => Ok(format!("auto-attack:{a}")),
            43 if c.target <= 1 && a <= 1 => Ok(format!("combat-movement:{a}")),
            44 if actor && a < 32 && b <= 2 => Ok(match b {
                0 => format!("phase:{a}"),
                1 => format!("phase-inc-checked:{a}"),
                _ => format!("phase-inc-checked:-{a}"),
            }),
            45 | 46 if actor => c.random_phase(),
            47 if actor && a <= 1 => self.flee(a != 0, &mut compiled.texts),
            48 if actor && target == "self" && c.longs == [100, 1, 0, 0] => {
                Ok("lethal-self-damage".into())
            }
            48 => Err("command:48:requires-lethal-self-damage".into()),
            49 if c.target <= 1 && a == 1 => Ok("zone-combat".into()),
            49 if c.target <= 1 && a == 0 => Ok("zone-combat-refresh".into()),
            50 if c.target <= 1 => Ok(format!("help:{}", c.help_radius()?)),
            51 if c.target <= 1 && a <= 2 => Ok(format!("sheath:{a}")),
            // d9173eca ScriptCommand_Invincibility tests isPercent for truth, including
            // Miss Danna's UINT32_MAX. Zero disables either form of the threshold.
            52 if actor && b != 0 && (1..=100).contains(&a) => {
                Ok(format!("lethal-floor-percent:{a}"))
            }
            52 if c.target <= 1 && (a == 0 || (b == 0 && a == 1)) => Ok(format!(
                "lethal-floor:{}",
                if a == 1 { "on" } else { "off" }
            )),
            54 if actor => Ok(format!("set-variable:{a}:{b}")),
            // Command 55 acts only on the source, even when the target is the opponent.
            55 if c.target <= 1 => self.creature_spells(c),
            56 if c.target <= 1 => Ok(format!("remove-guardians:{a}")),
            59 if actor && a <= 2 => Ok(format!(
                "set-react-state:{}",
                ["passive", "defensive", "aggressive"][a as usize]
            )),
            61..=66 | 69 => {
                let (instruction, callbacks) = self.map_event(c)?;
                compiled.relays.extend(callbacks);
                Ok(format!("{instruction}:{target}"))
            }
            34 | 67 if actor => c.home_or_default_movement(),
            60 if actor => c.start_waypoints(),
            77 if c.target <= 1 && a <= 1 => Ok(format!("set-fly:{a}")),
            84 if c.target <= 1 => self.set_gossip_menu(a),
            93 if actor && a <= 1 && c.flags & 4 == 0 => Ok(format!("follow-escort:{a}")),
            86 if a <= 1 => Ok(format!("set-pvp:{a}:{target}")),
            88 if c.target <= 1 => c.command_state(),
            _ => Err(unsupported()),
        }
    }

    fn summon_object(&self, c: &Command) -> std::result::Result<String, String> {
        let [entry, seconds, _, _] = c.longs;
        if entry == 0 || !self.world.gameobject_templates.contains(&entry) {
            return Err(format!("command:76:gameobject-template:{entry}"));
        }
        if !c.position.iter().all(|v| v.is_finite()) {
            return Err("command:76:position".into());
        }
        let [x, y, z, o] = c.position;
        Ok(format!("summon-object:{entry}:{seconds}:{x}:{y}:{z}:{o}"))
    }

    fn set_gossip_menu(&self, menu: u32) -> std::result::Result<String, String> {
        // Zero selects the generic menu in vmangos. Removing an override would
        // instead restore the creature template's menu.
        if menu != 0 && !self.gossip_menus.contains(&menu) {
            return Err("command:84:gossip-menu".into());
        }
        Ok(format!("set-gossip-menu:{menu}"))
    }
}

fn spawn_maps(rows: &[Row]) -> Result<BTreeMap<u32, BTreeSet<u32>>> {
    let mut maps: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for row in rows {
        let map = row.number("map")?;
        for column in ["id", "id2", "id3", "id4", "id5"] {
            let entry = row.number(column)?;
            if entry != 0 {
                maps.entry(entry).or_default().insert(map);
            }
        }
    }
    Ok(maps)
}

fn compile_summon(
    command: &Command,
    compiled: &mut Compiled,
) -> std::result::Result<String, String> {
    let [entry, duration, _, _] = command.longs;
    let unsupported = || format!("command:{}:parameters", command.kind);
    let attack = match command.ints[2] {
        -1 => "self".to_owned(),
        0 => command.target()?,
        1 => "opponent".to_owned(),
        2 => "second-threat".to_owned(),
        3 => "last-threat".to_owned(),
        4 => "random-threat".to_owned(),
        5 => "random-threat-except-highest".to_owned(),
        6 => "nearest-threat".to_owned(),
        7 => "farthest-hostile".to_owned(),
        _ => return Err(unsupported()),
    };
    let despawn = delayed::despawn_rule(command.ints[3]).ok_or_else(unsupported)?;
    compiled.templates.insert(u64::from(entry));
    if command.position[..3] == [0.0; 3] {
        Ok(format!(
            "spawn-at-actor:{entry}:{attack}:{duration}:{despawn}"
        ))
    } else {
        let id = command.order.checked_add(1).ok_or_else(unsupported)?;
        compiled
            .summons
            .insert(id, summon_row(id, command.position, duration));
        Ok(format!("summon:{entry}:{id}:{attack}:{despawn}"))
    }
}

impl Command {
    fn teleport(&self) -> Result<String, String> {
        let [map, options, ..] = self.longs;
        let [x, y, z, o] = self.position;
        if options != 0 {
            return Err(format!("command:6:unsupported-teleport-options:{options}"));
        }
        if !self.position.into_iter().all(f32::is_finite) {
            return Err("command:6:position".into());
        }
        Ok(format!("teleport:{map}:{x}:{y}:{z}:{o}"))
    }

    fn random_phase(&self) -> Result<String, String> {
        let [a, b, d, e] = self.longs;
        match self.kind {
            45 if self.longs.iter().all(|v| *v < 32) => {
                let count = if e != 0 {
                    4
                } else if d != 0 {
                    3
                } else {
                    2
                };
                Ok(format!("phase-random:{}", joined(&self.longs[..count])))
            }
            46 if a <= b && b < 32 => Ok(if a == b {
                format!("phase:{a}")
            } else {
                format!("phase-range:{a}:{b}")
            }),
            _ => Err(format!("command:{}:parameters", self.kind)),
        }
    }

    // ScriptCommand_ModifyThreat selects again using datalong, independently of target_type.
    fn threat_percent(&self) -> std::result::Result<i32, String> {
        let percent = self.position[0];
        // ThreatManager takes int32, so script.x is truncated toward zero.
        if !(i32::MIN as f32..-(i32::MIN as f32)).contains(&percent) {
            return Err("command:29:percent".into());
        }
        Ok(percent as i32)
    }

    fn modify_threat(&self) -> std::result::Result<String, String> {
        let percent = self.threat_percent()?;
        match self.longs {
            [selector @ 0..=7, ..] => {
                let target = Command {
                    target: selector,
                    target_params: [0; 2],
                    flags: 0,
                    ..self.clone()
                }
                .target()?;
                Ok(format!("threat-selected:{percent}:{target}"))
            }
            [8, ..] => Ok(format!("threat-all:{percent}")),
            [selector, ..] => Err(format!("command:29:threat-selector:{selector}")),
        }
    }

    // ScriptCommand_Morph and ScriptCommand_Mount treat zero as a reset in either mode.
    fn display_change(
        &self,
        templates: &HashSet<u64>,
    ) -> std::result::Result<(String, Option<u64>), String> {
        let [id, is_display, permanent, _] = self.longs;
        let action = match (self.kind, permanent) {
            (23, _) => "morph",
            (_, 0) => "mount",
            _ => "default-mount",
        };
        let entry = (id != 0 && is_display == 0).then_some(id);
        if entry
            .is_some_and(|entry| super::fixture_id(entry) || !templates.contains(&u64::from(entry)))
        {
            return Err(format!("command:{}:template", self.kind));
        }
        let mode = if entry.is_some() { "template" } else { "model" };
        Ok((
            format!("script-display:{action}:{mode}:{id}"),
            entry.map(u64::from),
        ))
    }

    fn home_or_default_movement(&self) -> std::result::Result<String, String> {
        match (self.kind, self.longs) {
            (34, [0, ..]) if self.position.iter().all(|v| v.is_finite()) => {
                let [x, y, z, facing] = self.position;
                Ok(format!("set-home:{x}:{y}:{z}:{facing}"))
            }
            (34, [1, ..]) => Ok("set-home:current".into()),
            (34, [2, ..]) => Ok("set-home:reset".into()),
            (67, [kind @ 0..=2, replace, radius, _]) => {
                let replace = u8::from(replace != 0);
                let motion = match kind {
                    0 => "stationary".into(),
                    1 => format!("random:{radius}"),
                    _ => "patrol".into(),
                };
                Ok(format!("default-movement:{replace}:{motion}"))
            }
            _ => Err(format!("command:{}:parameters", self.kind)),
        }
    }

    // ScriptCommand_SetMovementType calls MoveWaypoint(intParam, 0, 0, 0, 0, boolParam).
    // The default path searches by spawn first and then by creature entry.
    fn movement_waypoints(&self) -> String {
        let [_, repeat, point, clear] = self.longs;
        let action = if clear == 0 {
            "push-waypoints"
        } else {
            "start-waypoints"
        };
        format!("{action}:0:{point}:0:{}:0:0", u8::from(repeat != 0))
    }

    fn start_waypoints(&self) -> std::result::Result<String, String> {
        let [origin, point, delay, repeat] = self.longs;
        let [guid, entry, ..] = self.ints;
        if origin > 3 || guid < 0 || entry < 0 {
            return Err("command:60:parameters".into());
        }
        Ok(format!(
            "start-waypoints:{origin}:{point}:{delay}:{}:{guid}:{entry}",
            u8::from(repeat != 0)
        ))
    }

    /// Map::ScriptCommand_SetMovementType and RandomMovementGenerator. Zero uses the spawn's wander distance around home
    /// or the generator's initial five yards around the current position.
    fn idle_movement(&self) -> std::result::Result<String, String> {
        let radius = self.position[0];
        match self.longs {
            [0, 0, 0, 0 | 1] => Ok("stationary".into()),
            [1, current @ (0 | 1), 0, 0 | 1]
                if radius.fract() == 0.0 && (0.0..u32::MAX as f32).contains(&radius) =>
            {
                let anchor = if current == 1 { "current" } else { "home" };
                let yards = if current == 1 && radius == 0.0 {
                    5
                } else {
                    radius as u32
                };
                Ok(format!("random-{anchor}:{yards}"))
            }
            [0 | 1, ..] => Err("command:20:idle-parameters".into()),
            [motion, ..] => Err(format!("command:20:unsupported-motion:{motion}")),
        }
    }

    fn targeted_motion(&self) -> std::result::Result<String, String> {
        let [offset, _, _, angle] = self.position;
        match self.longs {
            [6, victim @ (0 | 1), _, _]
                if offset.is_finite() && offset >= 0.0 && angle.is_finite() =>
            {
                Ok(format!("chase:{victim}:{offset}:{angle}"))
            }
            [7, 0, 0, 0] => Ok("move-home".into()),
            [19, 0, mana, 0]
                if mana <= 100
                    && offset.fract() == 0.0
                    && (1.0..u32::MAX as f32).contains(&offset) =>
            {
                Ok(format!("distance-from-target:{offset}:{mana}"))
            }
            _ => Err("command:20:parameters".into()),
        }
    }

    /// ScriptCommand_SetMovementType FOLLOW_MOTION_TYPE reads only `x` and `o`: MoveFollow's
    /// offset, and its angle from the target's facing, drawn at random when negative.
    fn follow(&self) -> std::result::Result<String, String> {
        let [offset, .., angle] = self.position;
        if !offset.is_finite() || offset < 0.0 || !angle.is_finite() {
            return Err("command:20:parameters".into());
        }
        Ok(if angle < 0.0 {
            format!("follow:{offset}:random")
        } else {
            format!("follow:{offset}:{angle}")
        })
    }

    fn help_radius(&self) -> std::result::Result<u32, String> {
        let radius = self.position[0];
        if radius.fract() != 0.0 || !(0.0..u32::MAX as f32).contains(&radius) {
            return Err("command:50:parameters".into());
        }
        Ok(radius as u32)
    }

    fn command_state(&self) -> std::result::Result<String, String> {
        match self.longs[0] {
            0 => Ok("command-state:stay".into()),
            1 => Ok("command-state:follow".into()),
            2 => Ok("command-state:attack".into()),
            3 => Ok("command-state:dismiss".into()),
            _ => Err("command:88:parameters".into()),
        }
    }

    fn custom_animation(&self) -> std::result::Result<String, String> {
        let id = self.longs[0];
        if id > 3 {
            return Err(format!("command:89:animation:{id}"));
        }
        Ok(format!("custom-anim:{id}"))
    }

    // Preserve the existing wire forms when an instruction already resolves its
    // own participants. Other commands share the relay lookup before dispatch.
    fn needs_pair(&self) -> bool {
        if self.friendly_cast() || matches!(self.kind, 70 | 78 | 79 | 91) {
            return false;
        }
        let flags = self.flags & 7;
        let guarded = self.condition != 0 && (self.target != 0 || flags != 0);
        let native_guard = matches!(self.kind, 0 | 15 | 38 | 39 | 61..=66 | 68 | 69 | 90 | 92)
            || self.extra_creature_action();
        if guarded && !native_guard {
            return true;
        }
        // Adjusting the actor still requires a successful threat lookup. Atiesh
        // selects random threat before resetting equipment, Amarassan his victim.
        if matches!(self.kind, 19 | 55) && matches!(self.target, 1..=7) {
            return true;
        }
        match self.target {
            12 => self.kind != 3 || flags != 0 || guarded,
            15..=21 => true,
            10 | 11 | 24 => {
                if flags & 1 != 0 || flags & 6 == 4 {
                    return true;
                }
                match self.kind {
                    0 | 39 | 68 | 90 | 92 => false,
                    26 => flags != 0,
                    15 => {
                        !(self.target == 10 && flags == 0
                            || self.target == 24 && flags == 2 && !guarded)
                    }
                    61..=66 | 69 => self.target != 24,
                    71 if self.target == 11 && flags == 2 => false,
                    85 if self.target == 10 && flags == 2 => false,
                    3 | 10 if flags == 0 && !guarded => false,
                    _ => !self.extra_creature_action(),
                }
            }
            22 | 23 if matches!(self.kind, 15 | 26) && flags == 0 => false,
            22 if self.kind == 15 && flags == 2 && !guarded => false,
            22 | 23 => true,
            14 if self.kind == 39 && flags == 0 => false,
            // The summoning circle instruction resolves its own random source.
            // Stripping the selector here also loses the uniqueness check center.
            29 if self.kind == 10 && flags == 6 && !guarded => false,
            28 | 29 => true,
            13 | 14 => {
                !matches!(self.kind, 3 | 9 | 11..=13 | 80..=82 | 87 | 89)
                    || flags & 5 != 0
                    || guarded
            }
            26 if self.kind == 15 && flags == 0 => false,
            25..=27 => true,
            0 if self.kind == 73 && flags == 1 && !guarded => false,
            _ => {
                flags & 3 != 0 && !self.extra_creature_action()
                    || flags & 4 != 0 && self.target != 0
                    || guarded && matches!(self.kind, 38 | 39 | 68 | 90 | 92) && self.target != 0
            }
        }
    }

    fn friendly_cast(&self) -> bool {
        self.kind == 15 && matches!(self.target, 16..=21 | 27)
    }
    // vMaNGOS d9173eca ScriptCommands.cpp:1224-1286. The raw operand is
    // uint32, while the final source (after swaps) supplies the entire GUID.
    fn instance_write(&self) -> Result<String, String> {
        let [field, value, operation, _] = self.longs;
        match (self.kind, field, operation) {
            (37, 10, 0..=2) => Ok(format!("eternal-flames:{operation}:{value}")),
            (38, _, 0) => Ok(format!("instance-guid:{field}:{value}")),
            (38, _, 1) => Ok(format!("instance-guid:{field}:source")),
            _ => Err(format!("command:{}:parameters", self.kind)),
        }
    }

    fn extra_creature_action(&self) -> bool {
        let swapped = match self.target {
            0 => self.target_params == [0; 2] && matches!(self.flags & 7, 1 | 2),
            10 | 11 | 24 => self.flags & 7 == 2,
            _ => false,
        };
        swapped
            && (matches!(self.kind, 5 | 34 | 42 | 43 | 55 | 60 | 67 | 73)
                || (self.kind == 52 && (self.longs[0] == 0 || self.longs[1] == 0))
                || (self.kind == 0 && self.target == 0)
                || (self.kind == 4 && matches!(self.longs[0], 46 | 147))
                || (self.kind == 1 && self.ints[0] == 0 && self.longs[1] == 0)
                || (self.kind == 20 && matches!(self.longs, [0, 0, 0, 0 | 1]))
                || (self.kind == 44 && self.longs[1] == 0))
    }

    fn map_event_unit(&self) -> std::result::Result<String, String> {
        let role = match self.target {
            22 => "source",
            23 => "target",
            other => return Err(format!("target:{other}")),
        };
        let [event, unused] = self.target_params;
        if event == 0 || unused != 0 || self.flags & 7 != 0 {
            return Err(format!("target:{}:parameters", self.target));
        }
        Ok(format!("map-event-{role}.{event}"))
    }

    fn relay_target(&self) -> std::result::Result<String, String> {
        // TARGET_T_RANDOM_CREATURE_WITH_ENTRY followed by SWAP_FINAL_TARGETS.
        if self.target == 28 && self.flags & !(8 | 16) == 2 {
            let [entry, radius] = self.target_params;
            if entry != 0 && radius != 0 {
                return Ok(format!("nearby-source.{entry}.{radius}"));
            }
        }
        if self.flags & !(4 | 8 | 16) != 0 {
            return Err("start-script-source-target-swap".into());
        }
        if matches!(self.target, 22 | 23) {
            return self.map_event_unit();
        }
        self.target()
    }

    fn target(&self) -> std::result::Result<String, String> {
        use lyracore_shared::creature_spell_list::select_flag;
        // CheckScriptTargets only warns about unused parameters on these selectors.
        let param = match self.target {
            2..=7 | 26 => self.target_params[0],
            8 | 9 => 0,
            _ if self.target_params == [0, 0] => 0,
            _ => return Err(format!("target:{}:parameters", self.target)),
        };
        if matches!(self.target, 2..=7) && param & !select_flag::ALL != 0 {
            return Err(format!("target:{}:parameters", self.target));
        }
        if self.flags & 4 != 0 {
            if self.target != 0 {
                return Err("target:self-with-selection".into());
            }
            return Ok("self".into());
        }
        if self.target == 26 {
            return Ok(format!("nearest-hostile-player.{param}"));
        }
        let name = match self.target {
            0 => "provided",
            1 => "opponent",
            2 => "second-threat",
            3 => "last-threat",
            4 => "random-threat",
            5 => "random-threat-except-highest",
            6 => "nearest-threat",
            7 => "farthest-hostile",
            8 => "owner-or-self",
            9 => "owner",
            _ => return Err(format!("target:{}", self.target)),
        };
        Ok(if param == 0 {
            name.into()
        } else {
            format!("{name}.{param}")
        })
    }
}

impl Event {
    fn read(row: &Row) -> Result<Self> {
        Ok(Self {
            id: row.number("id")?,
            entry: row.number("creature_id")?,
            condition: row.number("condition_id")?,
            kind: row.number("event_type")?,
            inverse_phases: row.number("event_inverse_phase_mask")?,
            chance: row.number("event_chance")?,
            flags: row.number("event_flags")?,
            params: array(|i| {
                let column = format!("event_param{}", i + 1);
                let value: i64 = row.number(&column)?;
                if i == 1 && matches!(row.number::<u32>("event_type")?, 8 | 36) && value == -1 {
                    Ok(u32::MAX)
                } else {
                    u32::try_from(value).with_context(|| {
                        format!("creature_ai_events.{column}: invalid unsigned parameter")
                    })
                }
            })?,
            actions: array(|i| row.number(&format!("action{}_script", i + 1)))?,
        })
    }

    fn compile(&self) -> std::result::Result<(String, String), String> {
        let [a, b, c, d] = self.params;
        let unsupported = || format!("event:{}:parameters", self.kind);
        let percentage = |name| {
            if a <= 100 && b <= a {
                Ok(format!("{name}:{b}:{a}"))
            } else {
                Err(unsupported())
            }
        };
        let trigger = match self.kind {
            0 | 1 if a <= b => format!(
                "{}:{a}:{b}",
                if self.kind == 0 {
                    "timer-combat"
                } else {
                    "timer-ooc"
                }
            ),
            2 => percentage("health")?,
            3 => percentage("power")?,
            4 => "aggro".into(),
            5 if c <= 1 => format!("kill:{c}"),
            6 => "death:always".into(),
            7 => "evade".into(),
            8 if b != 0 => format!("spell-hit:{a}:{b}"),
            9 if a <= b => format!("range:{a}:{b}"),
            10 if a == 0 => format!("ooc-los:any:{b}"),
            10 if matches!(a, 1 | 2) => format!("ooc-los:{}:{b}:0:always", a - 1),
            11 => "spawn:always".into(),
            12 => percentage("target-health")?,
            13 => "target-casting".into(),
            14 => format!("friendly-health:{a}:{b}:0"),
            15 => format!("friendly-cc:{b}"),
            16 => format!("friendly-missing-aura:{a}:{b}:nearby-engaged"),
            17 => format!("summoned:{a}"),
            18 => percentage("target-power")?,
            21 => "home".into(),
            22 => format!("receive-emote:{a}:always"),
            23 => format!("aura:{a}:{b}"),
            24 => format!("target-aura:{a}:{b}"),
            25 => format!("summoned-death:{a}"),
            26 => format!("summoned-despawn:{a}"),
            27 => format!("missing-aura:{a}:{b}"),
            28 => format!("target-missing-aura:{a}:{b}"),
            29 if a == 2 => format!("movement-inform:waypoint:{b}"),
            29 if a == 9 => format!("movement-inform:point:{b}"),
            30 => "leave-combat".into(),
            31 => format!("script-event:{a}:{b}"),
            32 => format!("group-member-died:{a}:{}", u8::from(b != 0)),
            33 => "target-rooted".into(),
            34 if a < lyracore_shared::eventai::TOTAL_AURAS => format!("hit-by-aura:{a}"),
            35 => "stealth-alert".into(),
            36 if b != 0 => format!("spell-hit-target:{a}:{b}"),
            _ => return Err(unsupported()),
        };
        let recurrence = match self.kind {
            22 => "repeat-event".into(),
            4 | 6 | 7 | 21 | 30 => "once".into(),
            2 | 3 | 12 | 18 if c == 0 && d == 0 => "once".into(),
            _ if self.flags & 1 == 0 => "once".into(),
            11 | 31 | 32 => "repeat-event".into(),
            _ => {
                let (min, max) = match self.kind {
                    5 | 13 | 33 | 35 => (a, b),
                    17 | 25 | 26 => (b, c),
                    _ => (c, d),
                };
                if min > max {
                    return Err(unsupported());
                }
                format!("repeat:{min}:{max}")
            }
        };
        Ok((trigger, recurrence))
    }
}

fn joined(values: &[u32]) -> String {
    values
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(".")
}

fn census(values: impl Iterator<Item = u32>) -> BTreeMap<u32, usize> {
    let mut counts = BTreeMap::new();
    for value in values {
        *counts.entry(value).or_default() += 1;
    }
    counts
}

#[cfg(test)]
#[path = "u2_c_muigin.rs"]
mod u2_c_muigin;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_source::{sqlite_fixture, FixtureTable};
    use rusqlite::types::Value;

    #[test]
    fn native_script_texts_keep_signed_ids_and_speech_metadata() {
        let db = crate::world_source::fixture_sql(
            "CREATE TABLE script_texts (entry INTEGER PRIMARY KEY, content_default TEXT,
                sound INTEGER, type INTEGER, language INTEGER, emote INTEGER);
             INSERT INTO script_texts VALUES (-1000000,'placeholder',0,0,0,0),
                 (-1531006,'split',8618,1,7,5),(-1531033,'secret',0,5,0,0),(-1531034,'normal',0,4,0,0);",
        );
        let mut source = source();
        for row in db.rows("script_texts").unwrap().iter() {
            if let Some((id, line)) = script_text(row).unwrap() {
                source.broadcasts.insert(id, line);
            }
        }
        let (plan, _) = source.assemble(&HashSet::new(), &HashSet::new());
        assert_eq!(plan.broadcast_rows.len(), 3);
        assert_eq!(
            source.broadcasts[&(-1531034i32 as u32)]
                .row
                .get("chat_type"),
            Some(&lyracore_shared::chat::broadcast_chat::CREATURE_WHISPER.into())
        );
        let split = &source.broadcasts[&(-1531006i32 as u32)].row;
        assert_eq!(split.get("male_text"), Some(&"split".into()));
        assert_eq!(split.get("sound_id"), Some(&8618u32.into()));
        assert_eq!(split.get("emote_id_1"), Some(&5u32.into()));
        assert_eq!(split.get("language_id"), Some(&7u8.into()));
        assert_eq!(
            source.broadcasts[&(-1531033i32 as u32)]
                .row
                .get("chat_type"),
            Some(&lyracore_shared::chat::broadcast_chat::CREATURE_BOSS_WHISPER.into())
        );
    }

    fn condition_fixture() -> crate::world_source::WorldSource {
        let fields = [
            "condition_entry",
            "type",
            "value1",
            "value2",
            "value3",
            "value4",
            "flags",
        ];
        let values = [
            [990, 33, 0, 0, 0, 0, 0],
            [991, 33, 1, 0, 0, 0, 0],
            [1706, 33, 34, 0, 0, 0, 0],
            [4622, 33, 229, 0, 0, 0, 0],
            [509, 33, 509, 0, 0, 0, 0],
            [15, 15, 60, 0, 0, 0, 0],
            [16, 6, 469, 0, 0, 0, 0],
            [17, 6, 67, 0, 0, 0, 0],
            [18, 9, 41, 0, 0, 0, 0],
            [19, 9, 41, 1, 0, 0, 0],
            [20, 0, 0, 0, 0, 0, 0],
            [21, 24, 10, 0, 0, 0, 0],
            [22, -1, 20, 21, 0, 0, 0],
            [23, -2, 20, 21, 0, 0, 0],
            [24, -3, 20, 0, 0, 0, 0],
            [25, -3, 24, 0, 0, 0, 0],
            [110, 12, 2, 0, 0, 0, 0],
            [309, 12, 1, 0, 0, 0, 1],
            [26, 12, 2, 5, 0, 0, 0],
            [27, -2, 110, 309, 0, 0, 0],
            [1383, 11, 30050, 7, 1, 0, 0],
            [1384, 11, 30050, 11, 2, 0, 0],
            [1385, -1, 1383, 1384, 0, 0, 0],
            [28, 34, 1, 0, 0, 0, 0],
            [29, 99, 1, 0, 0, 0, 0],
        ];
        let rows: Vec<Vec<_>> = values
            .into_iter()
            .map(|values| fields.into_iter().zip(values.map(Value::Integer)).collect())
            .collect();
        sqlite_fixture(&[FixtureTable {
            name: "conditions",
            columns: &fields.map(|name| (name, "INTEGER")),
            key: &["condition_entry"],
            rows: &rows.iter().map(Vec::as_slice).collect::<Vec<_>>(),
        }])
        .unwrap()
    }

    #[test]
    fn condition_reader_uses_vmangos_numbers_and_passes_other_translated_conditions_whole() {
        let database = condition_fixture();
        let (predicates, _) = predicates(&database).unwrap();
        for (id, map) in [(990, 0), (991, 1), (1706, 34), (4622, 229), (509, 509)] {
            assert_eq!(predicates[&id], Some(format!("map.{map}")));
        }
        assert_eq!(predicates[&15].as_deref(), Some("condition.15"));
        assert_eq!(predicates[&16].as_deref(), Some("alliance"));
        assert_eq!(predicates[&17].as_deref(), Some("horde"));
        assert_eq!(predicates[&18].as_deref(), Some("quest-taken.41"));
        assert_eq!(predicates[&19].as_deref(), Some("quest-incomplete.41"));
        for id in [20, 21, 22, 23, 25] {
            assert_eq!(predicates[&id].as_deref(), Some("always"));
        }
        assert_eq!(predicates[&110].as_deref(), Some("event.2"));
        assert_eq!(predicates[&309].as_deref(), Some("not-event.1"));
        for id in [24, 26, 27, 28, 1383, 1384, 1385] {
            assert_eq!(predicates[&id], Some(format!("condition.{id}")));
        }
        assert_eq!(predicates[&29], None);
    }

    pub(super) fn source() -> Source {
        Source {
            guardian_entries: BTreeMap::new(),
            named_creatures: BTreeMap::new(),
            source_maps: BTreeMap::new(),
            events: Vec::new(),
            event_ai_entries: BTreeSet::from([100]),
            scripts: BTreeMap::new(),
            delayed: BTreeMap::new(),
            broadcasts: BTreeMap::new(),
            predicates: BTreeMap::from([(0, Some("always".into()))]),
            evaluable: BTreeSet::new(),
            quests: BTreeSet::from([41]),
            spells: BTreeSet::from([42]),
            game_events: BTreeSet::new(),
            items: BTreeSet::new(),
            spell_lists: BTreeSet::new(),
            factions: BTreeSet::new(),
            gossip_menus: BTreeSet::new(),
            world: ScriptWorld::default(),
        }
    }

    #[test]
    fn script_credit_retains_distance_and_group_fields() {
        let source = source();
        for (distance, group) in [(0, 0), (20, 0), (50, 1), (0, 1)] {
            let mut compiled = Compiled::default();
            let encoded = source
                .compile_command(
                    &step(7, [41, distance, group, 0]),
                    &mut compiled,
                    &HashSet::new(),
                )
                .unwrap();
            assert_eq!(encoded, format!("script-quest-event:41:{distance}:{group}"));
            assert_eq!(compiled.quests, BTreeSet::from([41]));
        }
    }

    #[test]
    fn both_escort_starts_send_one_script_event_and_leave_other_scripts_alone() {
        let source = crate::world_source::script_fixture(
            "gossip_scripts",
            "INSERT INTO gossip_scripts(id,priority,command,datalong,datalong2,dataint2) VALUES
                (202,0,37,4,1,0),(202,1,22,250,1,0),(202,2,4,147,1,0),
                (202,4,60,3,0,367801),(202,3,61,3678,0,0),(203,0,37,4,1,0);",
        );
        let scripts = commands(&source, "gossip_scripts").unwrap();
        let start = &scripts[&202];
        assert_eq!(start.len(), 1);
        assert_eq!((start[0].kind, start[0].longs), (85, [0; 4]));
        assert_eq!(scripts[&203][0].kind, 37);
        let old = crate::world_source::script_fixture(
            "gossip_scripts",
            "INSERT INTO gossip_scripts(id,command) VALUES (202,85);",
        );
        let scripts = commands(&old, "gossip_scripts").unwrap();
        assert_eq!(scripts[&202][0].kind, 85);
    }

    #[test]
    fn mutanus_still_reports_death_when_the_source_also_scripts_the_awakening() {
        let source = crate::world_source::script_fixture(
            "creature_ai_scripts",
            "INSERT INTO creature_ai_scripts(id,priority,command,datalong,datalong2) VALUES
                (365403,0,37,5,3),(365403,1,39,367890,0);",
        );
        let scripts = commands(&source, "creature_ai_scripts").unwrap();
        let death = &scripts[&365403];
        assert_eq!(death.len(), 1);
        assert_eq!((death[0].kind, death[0].longs), (37, [5, 3, 0, 0]));
    }

    #[test]
    fn altar_summon_keeps_its_child_script_and_the_death_commands_identity() {
        let mut death = step(37, [13, 3, 0, 0]);
        death.id = 482901;
        death.order = 42;
        let mut scripts = BTreeMap::from([(death.id, vec![death])]);
        let mut summon = step(10, [6729, 60, 0, 0]);
        summon.ints = [0, 123, -1, 1];
        keep_altar_summon(&mut scripts, &[summon, step(37, [14, 3, 0, 0])]);
        let kept = &scripts[&482901][0];
        assert_eq!(
            (kept.id, kept.order, kept.kind, kept.ints[1]),
            (482901, 42, 10, 123)
        );
    }

    pub(super) fn step(kind: u32, longs: [u32; 4]) -> Command {
        Command {
            id: 10,
            delay: 0,
            priority: 0,
            order: 0,
            kind,
            longs,
            ints: [0; 4],
            target: 0,
            target_params: [0; 2],
            flags: 0,
            position: [0.0; 4],
            condition: 0,
        }
    }

    pub(super) fn event(actions: [u32; 3]) -> Event {
        Event {
            id: 1,
            entry: 100,
            condition: 0,
            kind: 4,
            inverse_phases: 0,
            chance: 100,
            flags: 0,
            params: [0; 4],
            actions,
        }
    }

    #[test]
    fn summon_despawn_uses_the_entry_and_summon_repeat_window() {
        let mut despawn = event([1, 0, 0]);
        despawn.kind = 26;
        despawn.flags = 1;
        despawn.params = [123, 400, 500, 0];
        assert_eq!(
            despawn.compile().unwrap(),
            ("summoned-despawn:123".into(), "repeat:400:500".into())
        );
        despawn.params.swap(1, 2);
        assert!(despawn.compile().is_err());
    }

    #[test]
    fn group_death_repeats_per_notification_and_matches_leader_status() {
        let mut death = event([392707, 0, 0]);
        death.kind = 32;
        death.flags = 1;
        let mut source = source();
        source.scripts.insert(392707, vec![step(44, [1, 1, 0, 0])]);
        source.events.push(death.clone());
        let entries = HashSet::from([100]);
        let (plan, _) = source.assemble(&entries, &entries);
        assert!(plan.definition_rows[0].contains(
            "group-member-died:0:0,100,4294967295,repeat-event,lists:0:1:,script:0:0:always,phase-inc-checked:1"
        ));
        death.flags = 0;
        death.params = [3927, 2, 0, 0];
        assert_eq!(
            death.compile().unwrap(),
            ("group-member-died:3927:1".into(), "once".into())
        );
    }

    #[test]
    fn escort_assistance_keeps_the_scripted_event_target() {
        let source = source();
        let compile = |command: &Command| {
            source.compile_command(command, &mut Compiled::default(), &HashSet::new())
        };
        let mut assist = step(72, [0; 4]);
        assist.target = 23;
        assist.target_params = [5944, 0];
        assert_eq!(compile(&assist).unwrap(), "assist-unit:map-event:5944");
        assist.target_params = [0, 0];
        assert!(compile(&assist).is_err());
        assert_eq!(compile(&step(75, [0; 4])).unwrap(), "add-threat:provided");
        let mut attack = step(26, [0; 4]);
        attack.target = 22;
        attack.target_params = [1273, 0];
        assert_eq!(
            compile(&attack).unwrap(),
            "attack-start:map-event-source.1273"
        );
        attack.target = 23;
        assert_eq!(
            compile(&attack).unwrap(),
            "attack-start:map-event-target.1273"
        );
        assert_eq!(attack.relay_target().unwrap(), "map-event-target.1273");
        attack.flags = 4;
        assert!(compile(&attack).is_err());
    }

    #[test]
    fn leaving_combat_is_once_and_the_guard_can_stop_both_sides() {
        let mut leave = event([10, 0, 0]);
        leave.kind = 30;
        for flags in [0, 1] {
            leave.flags = flags;
            assert_eq!(
                leave.compile().unwrap(),
                ("leave-combat".into(), "once".into())
            );
        }
        let mut stop = step(73, [0; 4]);
        let source = source();
        let compile = |command: &Command| {
            source.compile_command(command, &mut Compiled::default(), &HashSet::new())
        };
        assert_eq!(compile(&stop).unwrap(), "combat-stop:self");
        stop.flags = 1;
        assert_eq!(compile(&stop).unwrap(), "combat-stop:provided");
        stop.flags = 2;
        stop.target = 24;
        stop.target_params = [5944, 1840];
        assert!(compile(&stop).is_err());
    }

    #[test]
    fn turns_keep_the_three_eventai_world_source_forms() {
        let source = source();
        let compile = |command: &Command| {
            source.compile_command(command, &mut Compiled::default(), &HashSet::new())
        };
        let mut command = step(35, [0; 4]);
        assert_eq!(compile(&command).unwrap(), "turn-to-target");
        command.target = 25;
        command.target_params = [20, 0];
        command.flags = 16;
        assert_eq!(compile(&command).unwrap(), "turn-to-player:20");
        command.target_params = [20, 1];
        assert!(compile(&command).is_err());

        let mut command = step(35, [1, 0, 0, 0]);
        command.position[3] = 4.12791;
        assert_eq!(compile(&command).unwrap(), "face-orientation:4.12791");
        command.longs[0] = 2;
        assert!(compile(&command).is_err());
    }

    #[test]
    fn distancing_keeps_the_target_radius_and_minimum_mana_percentage() {
        let source = source();
        let compile = |command: &Command| {
            source.compile_command(command, &mut Compiled::default(), &HashSet::new())
        };
        for (yards, mana) in [(12, 20), (15, 5), (20, 0)] {
            let mut command = step(20, [19, 0, mana, 0]);
            command.position[0] = yards as f32;
            assert_eq!(
                compile(&command).unwrap(),
                format!("distance-from-target:{yards}:{mana}")
            );
            command.flags = 4;
            assert!(compile(&command).is_err());
        }
        let mut command = step(20, [19, 0, 0, 0]);
        for yards in [0.0, -1.0, 1.5, f32::NAN] {
            command.position[0] = yards;
            assert!(compile(&command).is_err());
        }
        command.position[0] = 12.0;
        command.longs[2] = 101;
        assert!(compile(&command).is_err());
    }

    #[test]
    fn named_command_reader_orders_priority_ascending_and_preserves_ties() {
        let columns = "id delay priority command datalong datalong2 datalong3 datalong4 dataint dataint2 dataint3 dataint4 target_type target_param1 target_param2 data_flags condition_id x y z o"
            .split_whitespace().rev().map(|column| (column, "INTEGER NOT NULL DEFAULT 0")).collect::<Vec<_>>();
        let rows = [
            vec![
                ("id", Value::Integer(10)),
                ("priority", Value::Integer(2)),
                ("datalong", Value::Integer(3)),
            ],
            vec![
                ("id", Value::Integer(10)),
                ("priority", Value::Integer(1)),
                ("datalong", Value::Integer(1)),
            ],
            vec![
                ("id", Value::Integer(10)),
                ("priority", Value::Integer(1)),
                ("datalong", Value::Integer(2)),
            ],
        ];
        let row_refs = rows.iter().map(Vec::as_slice).collect::<Vec<_>>();
        let database = sqlite_fixture(&[FixtureTable {
            name: "creature_ai_scripts",
            columns: &columns,
            key: &[],
            rows: &row_refs,
        }])
        .unwrap();
        let result = commands(&database, "creature_ai_scripts").unwrap();
        assert_eq!(
            result[&10]
                .iter()
                .map(|step| step.longs[0])
                .collect::<Vec<_>>(),
            [1, 2, 3]
        );
    }

    #[test]
    fn termination_requires_a_known_condition_and_optional_quest() {
        let mut source = source();
        let compile = |source: &Source, command: Command| {
            source.compile_command(&command, &mut Compiled::default(), &HashSet::new())
        };
        let stop = step(32, [3982, 41, 1, 0]);
        assert_eq!(compile(&source, stop.clone()), Err("condition:3982".into()));
        source.evaluable.insert(3982);
        assert_eq!(
            compile(&source, stop),
            Ok("terminate-condition:3982:41:1".into())
        );
        assert!(compile(&source, step(32, [3982, 42, 1, 0])).is_err());
        assert!(compile(&source, step(32, [3982, 0, 2, 0])).is_err());
        let mut swapped = step(32, [3982, 0, 0, 0]);
        swapped.flags = 2;
        assert!(compile(&source, swapped).is_err());
    }

    #[test]
    fn reveler_relay_selects_a_nearby_source_before_swapping() {
        let mut relay = step(39, [1569406, 0, 0, 0]);
        relay.target = 28;
        relay.target_params = [15694, 30];
        relay.flags = 2;
        assert_eq!(relay.relay_target().unwrap(), "nearby-source.15694.30");
        relay.flags = 1;
        assert!(relay.relay_target().is_err());
        relay.flags = 2;
        relay.target_params[1] = 0;
        assert!(relay.relay_target().is_err());
    }

    #[test]
    fn direct_hostile_and_owner_casts_preserve_the_selector_and_flags() {
        let mut source = source();
        for (target, param, spell, selector) in [
            (2, 0, 42, "second-threat"),
            (3, 0, 42, "last-threat"),
            (4, 771, 12479, "random-threat.771"),
            (5, 259, 17950, "random-threat-except-highest.259"),
            (6, 0, 42, "nearest-threat"),
            (7, 1, 28431, "farthest-hostile.1"),
            (8, 0, 16048, "owner-or-self"),
            (9, 0, 26097, "owner"),
            (26, 30, 42, "nearest-hostile-player.30"),
            (26, 0, 42, "nearest-hostile-player.0"),
        ] {
            source.spells.insert(spell);
            let mut cast = step(15, [spell, 0, 0, 0]);
            cast.target = target;
            cast.target_params = [param, 0];
            assert_eq!(
                source
                    .compile_command(&cast, &mut Compiled::default(), &HashSet::new())
                    .unwrap(),
                format!("cast:{spell}:{selector}:0:direct:actor:selected:0:0:0:0:0:0")
            );
            cast.target_params[1] = 1;
            assert_eq!(cast.target().unwrap(), selector);
        }
    }

    #[test]
    fn direct_cast_guards_keep_their_selected_unit_and_abort_bit() {
        let mut source = source();
        source.evaluable.extend([500, 12398]);
        let mut charge = step(15, [42, 0, 0, 0]);
        charge.target = 7;
        charge.target_params = [1, 0];
        charge.condition = 500;
        let mut strike = step(15, [42, 6, 0, 0]);
        strike.flags = 8;
        strike.condition = 12398;
        source.scripts.insert(10, vec![charge, strike]);
        let templates = HashSet::from([100]);
        let compile = |source: &Source| {
            source.compile_event(
                &event([10, 0, 0]),
                &templates,
                &delayed::Scripts::compile(source, &templates),
            )
        };
        let (rule, _) = compile(&source).unwrap();
        assert!(rule.contains("lists:0:2:1:500.12398"));
        assert!(rule.contains("cast:42:farthest-hostile.1:0:direct"));
        source.scripts.get_mut(&10).unwrap()[0].target_params = [32, 0];
        assert!(compile(&source).is_err());
    }

    #[test]
    fn horde_axe_thrower_keeps_both_position_guards_on_its_idle_moves() {
        let mut source = source();
        source.evaluable.extend([487, 488]);
        let mut rule = event([945804, 0, 0]);
        rule.kind = 1;
        rule.entry = 9458;
        rule.flags = 1;
        rule.params = [0, 30000, 20000, 30000];
        let moves = [
            (487, [-288.089, -1874.42, 92.743, 5.0]),
            (488, [-219.482, -1930.82, 93.553, 5.0]),
        ]
        .into_iter()
        .map(|(condition, position)| Command {
            condition,
            position,
            flags: 4,
            ..step(3, [3, 0, 5, 0])
        })
        .collect();
        source.scripts.insert(945804, moves);
        let entries = HashSet::from([9458]);
        let (encoded, compiled) = source
            .compile_event(
                &rule,
                &entries,
                &delayed::Scripts::compile(&source, &entries),
            )
            .unwrap();
        assert_eq!(compiled.guards, [487, 488]);
        assert!(encoded.contains("-288.089") && encoded.contains("-219.482"));
    }

    #[test]
    fn a_command_guard_is_not_promoted_to_an_event_condition() {
        let mut source = source();
        let mut gated = step(44, [1, 0, 0, 0]);
        gated.condition = 2428;
        source
            .scripts
            .insert(10, vec![gated, step(44, [2, 0, 0, 0])]);
        let templates = HashSet::from([100]);
        let compile = |source: &Source| {
            source.compile_event(
                &event([10, 0, 0]),
                &templates,
                &delayed::Scripts::compile(source, &templates),
            )
        };
        assert!(compile(&source).is_err());
        source.evaluable.insert(2428);
        assert!(compile(&source)
            .unwrap()
            .0
            .contains("lists:0:2::2428.0,script:0:0:always"));
    }

    #[test]
    fn command_lists_keep_boundaries_random_selection_abort_bits_and_event_flags() {
        let mut source = source();
        let mut aborting = step(44, [1, 0, 0, 0]);
        aborting.flags = 8;
        source
            .scripts
            .insert(10, vec![aborting, step(44, [2, 0, 0, 0])]);
        source.scripts.insert(11, vec![step(44, [3, 0, 0, 0])]);
        let mut event = event([10, 11, 0]);
        event.flags = 2 | 4 | 8;
        let (rule, _) = source
            .compile_event(
                &event,
                &HashSet::from([100]),
                &delayed::Scripts::compile(&source, &HashSet::from([100])),
            )
            .unwrap();
        assert_eq!(
            rule,
            "1,aggro,100,4294967295,once,lists:1:2.3:0,script:1:1:always,phase:1+phase:2+phase:3"
        );
    }

    #[test]
    fn scoped_templates_follow_display_summon_and_guardian_dependencies_to_closure() {
        let source = crate::vmangos_spell::guardian_fixture();
        let connection = source.fixture_connection();
        for table in ScriptTable::ALL {
            connection
                .execute_batch(&format!(
                    "CREATE TABLE {} (command INTEGER,datalong INTEGER,datalong2 INTEGER);",
                    table.source_table()
                ))
                .unwrap();
        }
        connection.execute_batch("INSERT INTO generic_scripts VALUES (24,106,0),(23,107,1),(23,0,0),(23,999,0),(27,10042,0);
            CREATE TABLE creature_template (entry INTEGER, patch INTEGER, PRIMARY KEY (entry, patch));
            INSERT INTO creature_template VALUES (106,10),(107,10),(10042,10);
            CREATE TABLE creature_ai_events (creature_id INTEGER,action1_script INTEGER,action2_script INTEGER,action3_script INTEGER);
            CREATE TABLE creature_ai_scripts (id INTEGER,command INTEGER,datalong INTEGER,datalong2 INTEGER);
            INSERT INTO creature_ai_events VALUES (100,10,0,0),(101,11,0,0),(636,12,0,0),(999,13,0,0);
            INSERT INTO creature_ai_scripts VALUES (10,23,101,0),(11,15,5200,4),(12,23,5099001,0),(12,10,103,0),(12,27,104,0),(12,24,105,0),(12,24,108,1),(13,23,102,0);").unwrap();
        let mut entries = HashSet::from([100]);
        include_required_templates(&source, &mut entries).unwrap();
        assert_eq!(
            entries,
            HashSet::from([100, 101, 103, 104, 105, 106, 636, 10042])
        );
        entries.extend([3854, 4274]);
        include_required_templates(&source, &mut entries).unwrap();
        assert!(entries.contains(&5058) && entries.contains(&4627));
    }

    #[test]
    fn a_guardian_cast_keeps_its_template_dependency() {
        let mut source = source();
        source.spells.insert(5200);
        source.guardian_entries.insert(5200, 636);
        let cast = Command {
            flags: 4,
            ..step(15, [5200, 4, 0, 0])
        };
        let mut compiled = Compiled::default();
        assert_eq!(
            source
                .compile_command(&cast, &mut compiled, &HashSet::from([636]))
                .unwrap(),
            "cast:5200:self:0:direct:actor:selected:0:0:0:0:0:1"
        );
        assert_eq!(compiled.templates, BTreeSet::from([636]));
        assert_eq!(
            source
                .compile_command(&cast, &mut Compiled::default(), &HashSet::new())
                .unwrap_err(),
            "guardian-template-dependency"
        );
    }

    #[test]
    fn friendly_cast_selectors_keep_range_argument_and_final_roles() {
        let source = source();
        for target in [16, 17, 18, 19, 20, 21, 27] {
            for (flags, roles) in [
                (0, "actor:selected"),
                (2, "selected:actor"),
                (4, "actor:caster"),
                (6, "selected:caster"),
            ] {
                for (initial, prefix) in [(0, ""), (1, "swap.")] {
                    let command = Command {
                        target,
                        target_params: [30, 50],
                        flags: flags | initial,
                        ..step(15, [42, 0, 0, 0])
                    };
                    assert_eq!(
                        source
                            .compile_command(&command, &mut Compiled::default(), &HashSet::new())
                            .unwrap(),
                        format!(
                            "cast:42:friendly.{prefix}{target}.30.50:0:direct:{roles}:0:0:0:0:0:0"
                        )
                    );
                }
            }
        }
    }

    #[test]
    fn a_cast_carries_each_flag_vmangos_cast_spell_reads() {
        let source = source();
        for (flags, carried) in [
            (0, "0:direct:actor:selected:0:0:0:0:0:0"),
            (4, "0:direct:actor:selected:0:0:0:0:0:1"),
            (7, "1:triggered:actor:selected:0:0:0:0:0:1"),
            (38, "0:triggered:actor:selected:1:0:0:0:0:1"),
            (256, "0:direct:actor:selected:0:0:1:0:0:0"),
        ] {
            assert_eq!(
                source
                    .compile_command(
                        &step(15, [42, flags, 0, 0]),
                        &mut Compiled::default(),
                        &HashSet::new()
                    )
                    .unwrap(),
                format!("cast:42:provided:{carried}"),
                "flags {flags}"
            );
        }
    }

    #[test]
    fn a_cast_ignores_datalong3_and_datalong4_as_vmangos_does() {
        assert_eq!(
            source()
                .compile_command(
                    &step(15, [42, 0, 7, 9]),
                    &mut Compiled::default(),
                    &HashSet::new()
                )
                .unwrap(),
            "cast:42:provided:0:direct:actor:selected:0:0:0:0:0:0"
        );
    }

    #[test]
    fn a_cast_flag_the_module_cannot_honour_drops_the_command() {
        for flags in [8, 16, 64, 128, 512] {
            assert_eq!(
                source()
                    .compile_command(
                        &step(15, [42, flags, 0, 0]),
                        &mut Compiled::default(),
                        &HashSet::new()
                    )
                    .unwrap_err(),
                "command:15:parameters",
                "flags {flags}"
            );
        }
    }

    #[test]
    fn direct_casts_accept_custom_spells_within_the_template_store() {
        let database = crate::vmangos_spell::fixture();
        database
            .fixture_connection()
            .execute_batch(
                "DELETE FROM spell_template;
                 INSERT INTO spell_template (entry,build) VALUES (42,5875),(33392,5875);
                 INSERT INTO spell_mod (Id) VALUES (33007),(33020),(33021),(33029),(33393);
                 INSERT INTO spell_effect_mod (Id,EffectIndex) VALUES (33030,0);",
            )
            .unwrap();
        let mut source = source();
        source.spells = database
            .columns("spell_template", &["entry"])
            .unwrap()
            .iter()
            .map(|row| row.number("entry").unwrap())
            .collect();
        assert_eq!(
            source.spells,
            BTreeSet::from([42, 33007, 33020, 33021, 33029, 33392])
        );
        for (spell, flags, force) in [(33007, 7, 1), (33020, 7, 1), (33021, 7, 1), (33029, 3, 0)] {
            let mut cast = step(15, [spell, flags, 0, 0]);
            cast.flags = 4;
            assert_eq!(
                source
                    .compile_command(&cast, &mut Compiled::default(), &HashSet::new())
                    .unwrap(),
                format!("cast:{spell}:self:1:triggered:actor:selected:0:0:0:0:0:{force}")
            );
        }
    }

    #[test]
    fn direct_faction_changes_restore_on_combat_stop() {
        let mut source = source();
        source.factions.extend([97, 754]);
        let compile = |longs| {
            source.compile_command(&step(22, longs), &mut Compiled::default(), &HashSet::new())
        };
        for faction in [97, 754] {
            for flags in [2, 3] {
                assert_eq!(
                    compile([faction, flags, 0, 0]).unwrap(),
                    format!("faction-until-combat-stop:{faction}")
                );
            }
        }
        assert!(compile([98, 2, 0, 0]).is_err());
        assert!(compile([97, 2, 1, 0]).is_err());
    }

    #[test]
    fn a_cast_of_a_spell_the_world_source_lacks_names_the_missing_spell() {
        assert_eq!(
            source()
                .compile_command(
                    &step(15, [43, 7, 0, 0]),
                    &mut Compiled::default(),
                    &HashSet::new()
                )
                .unwrap_err(),
            "command:15:missing-spell"
        );
    }

    #[test]
    fn unsupported_target_or_command_condition_drops_the_whole_rule() {
        let mut source = source();
        for rejected in [
            Command {
                target: 11,
                target_params: [17, 0],
                ..step(15, [42, 0, 0, 0])
            },
            Command {
                condition: 7,
                ..step(44, [2, 0, 0, 0])
            },
            Command {
                flags: 32,
                ..step(15, [42, 0, 0, 0])
            },
        ] {
            source
                .scripts
                .insert(10, vec![step(44, [1, 0, 0, 0]), rejected]);
            source.events = vec![event([10, 0, 0])];
            let (plan, manifest) = source.assemble(&HashSet::from([100]), &HashSet::from([100]));
            assert!(plan.definition_rows.is_empty());
            assert_eq!(manifest["counts"]["dropped_rules"], 1);
        }
    }

    #[test]
    fn spell_school_wildcard_is_checked_separately_from_unsigned_parameters() {
        let columns = "id creature_id condition_id event_type event_inverse_phase_mask event_chance event_flags event_param1 event_param2 event_param3 event_param4 action1_script action2_script action3_script"
            .split_whitespace().map(|column| (column, "INTEGER NOT NULL DEFAULT 0")).collect::<Vec<_>>();
        for (kind, parameter, accepted) in [
            (8, -1, true),
            (36, -1, true),
            (8, -2, false),
            (0, -1, false),
        ] {
            let source = sqlite_fixture(&[FixtureTable {
                name: "creature_ai_events",
                columns: &columns,
                key: &[],
                rows: &[&[
                    ("event_type", Value::Integer(kind)),
                    ("event_param2", Value::Integer(parameter)),
                ]],
            }])
            .unwrap();
            let rows = source.rows("creature_ai_events").unwrap();
            let read = Event::read(&rows[0]);
            assert_eq!(read.is_ok(), accepted);
            if accepted {
                assert_eq!(read.unwrap().params[1], u32::MAX);
            }
        }
    }

    #[test]
    fn root_and_aura_triggers_use_their_own_repeat_parameters() {
        let mut event = event([10, 0, 0]);
        event.flags = 1;
        event.params = [12, 30, 40, 50];
        event.kind = 33;
        assert_eq!(
            event.compile().unwrap(),
            ("target-rooted".into(), "repeat:12:30".into())
        );
        event.kind = 34;
        assert_eq!(
            event.compile().unwrap(),
            ("hit-by-aura:12".into(), "repeat:40:50".into())
        );
        event.params[0] = 193;
        assert!(event.compile().is_err());
    }

    fn compile_script_attack(
        id: u32,
        event_id: u32,
        flags: u32,
        mut commands: Vec<Command>,
    ) -> (String, Compiled) {
        let mut source = source();
        source.spells.insert(13360);
        let mut signal = event([id, 0, 0]);
        signal.id = u64::from(id);
        signal.entry = id / 100;
        signal.kind = 31;
        signal.flags = flags;
        signal.params = [event_id, 1, 0, 0];
        let mut templates = HashSet::from([u64::from(signal.entry)]);
        for command in &mut commands {
            command.id = id;
            if command.target == 10 {
                templates.insert(u64::from(command.target_params[0]));
            }
        }
        source.scripts.insert(id, commands);
        let scripts = delayed::Scripts::compile(&source, &templates);
        source.compile_event(&signal, &templates, &scripts).unwrap()
    }

    #[test]
    fn isillien_and_crimson_elite_drop_protection_before_attacking_taelan() {
        for (id, mask) in [(184002, 642), (1212801, 898)] {
            let mut attack = step(26, [0; 4]);
            attack.priority = 1;
            attack.target = 22;
            attack.target_params = [5944, 0];
            let (_, compiled) =
                compile_script_attack(id, 5944, 0, vec![step(4, [46, mask, 2, 0]), attack]);
            assert_eq!(
                compiled.instructions,
                [
                    format!("modify-unit-flags:{mask}:remove"),
                    "attack-start:map-event-source.5944".to_string(),
                ]
            );
        }
    }

    #[test]
    fn isillien_removes_pacification_before_attacking_the_player_at_home() {
        let mut source = source();
        let mut home = event([184004, 0, 0]);
        home.id = 184004;
        home.entry = 1840;
        home.kind = 21;
        home.inverse_phases = 5;
        let mut remove = step(4, [46, 131970, 2, 0]);
        remove.id = 184004;
        let mut attack = step(26, [0; 4]);
        attack.id = 184004;
        attack.target = 23;
        attack.target_params = [5944, 0];
        source.scripts.insert(184004, vec![remove, attack]);
        let templates = HashSet::from([1840]);
        let scripts = delayed::Scripts::compile(&source, &templates);
        let (rule, compiled) = source.compile_event(&home, &templates, &scripts).unwrap();
        assert!(rule.starts_with("184004,home,100,4294967290,once,"));
        assert_eq!(
            compiled.instructions,
            [
                "modify-unit-flags:131970:remove",
                "attack-start:map-event-target.5944",
            ]
        );
    }

    #[test]
    fn scarlet_cavalier_attacks_the_event_source_and_receives_its_knockdown() {
        let mut attack = step(26, [0; 4]);
        attack.target = 22;
        attack.target_params = [5862, 0];
        let knockdown = Command {
            kind: 15,
            longs: [13360, 2, 0, 0],
            flags: 2,
            ..attack.clone()
        };
        let (rule, compiled) = compile_script_attack(183602, 5862, 0, vec![attack, knockdown]);
        assert!(rule.starts_with("183602,script-event:5862:1,100,4294967295,once,"));
        assert_eq!(
            compiled.instructions,
            [
                "attack-start:map-event-source.5862",
                "cast:13360:map-event-source.5862:0:triggered:selected:actor:0:0:0:0:0:0",
            ]
        );
    }

    #[test]
    fn script_event_filters_on_both_id_and_data_without_a_timer() {
        for (id, opponent, event_id) in [
            (492201, 4923, 4400),
            (509201, 5091, 4401),
            (509401, 5093, 4402),
        ] {
            let mut attack = step(26, [0; 4]);
            attack.target = 10;
            attack.target_params = [opponent, 30];
            let (rule, compiled) = compile_script_attack(id, event_id, 1, vec![attack]);
            assert!(rule.contains(&format!(
                ",script-event:{event_id}:1,100,4294967295,repeat-event,"
            )));
            assert_eq!(
                compiled.instructions,
                [format!("attack-start:target.nearby-creature.{opponent}.30")]
            );
        }
        for id in [504401, 504501, 504602] {
            let mut attack = step(26, [0; 4]);
            attack.target = 22;
            attack.target_params = [1273, 0];
            let (rule, compiled) =
                compile_script_attack(id, 1273, 0, vec![step(22, [151, 0, 0, 0]), attack]);
            assert!(rule.contains(",script-event:1273:1,100,4294967295,once,"));
            assert_eq!(
                compiled.instructions,
                ["faction:151", "attack-start:map-event-source.1273"]
            );
        }
    }

    #[test]
    fn stealth_alert_uses_the_first_two_parameters_for_repeats() {
        let mut event = event([705301, 0, 0]);
        event.kind = 35;
        event.flags = 1;
        event.params = [10_000, 10_000, 0, 0];
        assert_eq!(
            event.compile().unwrap(),
            ("stealth-alert".into(), "repeat:10000:10000".into())
        );
        event.params[1] = 9_999;
        assert_eq!(event.compile().unwrap_err(), "event:35:parameters");
    }

    #[test]
    fn event_recurrence_applies_the_vmangos_loader_rules() {
        let mut event = event([1, 0, 0]);
        for (kind, flags, params, expected) in [
            (30, 1, [0; 4], "once"),
            (22, 0, [101, 0, 0, 0], "repeat-event"),
            (2, 1, [50, 0, 0, 0], "once"),
            (2, 1, [50, 0, 0, 200], "repeat:0:200"),
            (29, 1, [9, 1, 5_000, 5_000], "repeat:5000:5000"),
            (34, 1, [67, 0, 100, 200], "repeat:100:200"),
        ] {
            event.kind = kind;
            event.flags = flags;
            event.params = params;
            assert_eq!(event.compile().unwrap().1, expected, "event type {kind}");
        }
    }

    #[test]
    fn sight_reactions_keep_the_repeat_window_and_reject_unknown_values() {
        let mut event = event([10, 11, 0]);
        event.kind = 10;
        event.flags = 3;
        for (reaction, expected) in [
            (0, "ooc-los:any:50"),
            (1, "ooc-los:0:50:0:always"),
            (2, "ooc-los:1:50:0:always"),
        ] {
            event.params = [reaction, 50, 10_000, 90_000];
            assert_eq!(
                event.compile().unwrap(),
                (expected.to_string(), "repeat:10000:90000".to_string())
            );
        }
        event.params[0] = 3;
        assert_eq!(event.compile().unwrap_err(), "event:10:parameters");
    }

    #[test]
    fn deadwood_avenger_death_signals_a_nearby_avenger_to_enrage_and_speak() {
        let mut source = source();
        source.spells.insert(8599);
        source.broadcasts.insert(
            1151,
            Broadcast {
                row: crate::load::Row::new()
                    .with("id", 1151u32)
                    .with("male_text", "rage"),
                supported: true,
            },
        );
        let mut send = step(85, [7157, 7157, 0, 0]);
        send.id = 715701;
        send.target = 10;
        send.target_params = [7157, 10];
        send.flags = 18;
        source.scripts.insert(send.id, vec![send]);
        let mut enrage = step(15, [8599, 1, 0, 0]);
        enrage.id = 715702;
        enrage.flags = 4;
        let mut speak = step(0, [0; 4]);
        speak.id = 715702;
        speak.ints[0] = 1151;
        source.scripts.insert(enrage.id, vec![enrage, speak]);

        let templates = HashSet::from([7157]);
        let scripts = delayed::Scripts::compile(&source, &templates);
        let mut death = event([715701, 0, 0]);
        death.id = 715701;
        death.entry = 7157;
        death.kind = 6;
        let (_, sender) = source.compile_event(&death, &templates, &scripts).unwrap();
        assert_eq!(sender.instructions, ["send-nearby-event:7157:10:7157:7157"]);

        let mut signal = event([715702, 0, 0]);
        signal.id = 715702;
        signal.entry = 7157;
        signal.kind = 31;
        signal.params = [7157, 7157, 0, 0];
        let (rule, recipient) = source.compile_event(&signal, &templates, &scripts).unwrap();
        assert!(rule.starts_with("715702,script-event:7157:7157,"));
        assert!(recipient.instructions[0].starts_with("cast:8599:self:"));
        assert!(recipient.instructions[1].starts_with("speak:say:"));
        assert_eq!(recipient.texts, BTreeSet::from([1151]));
    }

    #[test]
    fn marauding_owlbeast_roams_about_the_point_it_reached() {
        let mut source = source();
        let mut roam = step(20, [1, 1, 0, 0]);
        roam.position[0] = 10.0;
        roam.id = 780802;
        source.scripts.insert(780802, vec![roam]);
        let mut rule = event([780802, 0, 0]);
        rule.id = 780802;
        rule.entry = 7808;
        rule.kind = 29;
        rule.params = [9, 1, 0, 0];
        let templates = HashSet::from([7808]);
        let (encoded, _) = source
            .compile_event(
                &rule,
                &templates,
                &delayed::Scripts::compile(&source, &templates),
            )
            .unwrap();
        assert_eq!(encoded, "780802,movement-inform:point:1,100,4294967295,once,lists:0:1:,script:0:0:always,push-idle:random-current:10");
    }

    #[test]
    fn source_event_numbers_do_not_inherit_classic_meanings() {
        let mut event = event([10, 0, 0]);
        event.kind = 29;
        assert_eq!(event.compile().unwrap_err(), "event:29:parameters");
        event.flags = 1;
        event.params = [9, 1, 5000, 5000];
        assert_eq!(
            event.compile().unwrap(),
            ("movement-inform:point:1".into(), "repeat:5000:5000".into())
        );
        event.params = [2, 37, 0, 0];
        assert_eq!(event.compile().unwrap().0, "movement-inform:waypoint:37");
        event.params = [9, 0, 1, 0];
        assert!(event.compile().is_err());
        event.kind = 36;
        event.params = [42, u32::MAX, 0, 0];
        assert_eq!(event.compile().unwrap().0, "spell-hit-target:42:4294967295");
    }

    #[test]
    fn direct_field_phase_and_health_commands_keep_world_source_operands() {
        let mut source = source();
        source.factions.extend([97, 754]);
        let compile = |c: Command| {
            source
                .compile_command(&c, &mut Compiled::default(), &HashSet::new())
                .unwrap()
        };
        for school in 2..=6 {
            for value in [0, 300 + school] {
                let mut field = step(2, [155 + school, value, 0, 0]);
                field.flags = 4;
                assert_eq!(compile(field), format!("resistance:{school}:{value}"));
            }
        }
        let mut infantry = step(4, [46, 512, 2, 0]);
        infantry.target = 1;
        assert_eq!(compile(infantry), "unit-flags:clear:immune-to-creatures");
        let mut phase = step(44, [1, 0, 0, 0]);
        phase.target = 11;
        phase.target_params = [81524, 0];
        assert_eq!(compile(phase), "phase:1");
        for (kind, longs, expected) in [
            (4, [46, 33554752, 1, 0], "modify-unit-flags:33554752:add"),
            (4, [46, 0, 1, 0], "modify-unit-flags:0:add"),
            (4, [147, 4, 2, 0], "npc-flags:4:remove"),
            (2, [147, 1, 0, 0], "npc-flags:gossip"),
            (2, [147, 2, 0, 0], "npc-flags:quest"),
            (22, [97, 2, 0, 0], "faction-until-combat-stop:97"),
            (22, [754, 2, 0, 0], "faction-until-combat-stop:754"),
            (52, [1, 1, 0, 0], "lethal-floor-percent:1"),
            (52, [1, u32::MAX, 0, 0], "lethal-floor-percent:1"),
            (52, [0, 1, 0, 0], "lethal-floor:off"),
        ] {
            assert_eq!(compile(step(kind, longs)), expected);
        }
    }

    #[test]
    fn random_phase_zero_is_a_choice_only_in_the_first_two_slots() {
        let source = source();
        let mut compiled = Compiled::default();
        let templates = HashSet::new();
        for (longs, expected) in [
            ([0, 2, 0, 0], "phase-random:0.2"),
            ([1, 2, 3, 0], "phase-random:1.2.3"),
            ([1, 2, 0, 4], "phase-random:1.2.0.4"),
        ] {
            assert_eq!(
                source
                    .compile_command(&step(45, longs), &mut compiled, &templates)
                    .unwrap(),
                expected
            );
        }
        assert_eq!(
            source
                .compile_command(&step(46, [3, 3, 0, 0]), &mut compiled, &templates)
                .unwrap(),
            "phase:3"
        );
    }

    #[test]
    fn spell_hit_updates_the_actor_only_with_an_importable_template() {
        let mut source = source();
        let mut hit = event([10, 0, 0]);
        hit.kind = 8;
        hit.params = [23359, u32::MAX, 0, 0];
        hit.flags = 1;
        source.events.push(hit);
        let entries = HashSet::from([100]);
        let templates = HashSet::from([100, 14604, 5_099_001]);
        source.scripts.insert(10, vec![step(27, [14604, 0, 0, 0])]);
        let (plan, _) = source.assemble(&entries, &templates);
        assert_eq!(plan.forced_template_entries, BTreeSet::from([14604]));
        assert!(plan.definition_rows[0].contains("update-creature-template:14604"));

        for entry in [0, 14603, 5_099_001] {
            source.scripts.insert(10, vec![step(27, [entry, 0, 0, 0])]);
            assert!(source
                .assemble(&entries, &templates)
                .0
                .definition_rows
                .is_empty());
        }
    }

    #[test]
    fn display_templates_are_dependencies_and_fixture_entries_are_refused() {
        let mut source = source();
        source.scripts.insert(10, vec![step(23, [101, 0, 0, 0])]);
        source.events = vec![event([10, 0, 0])];
        let (plan, _) = source.assemble(&HashSet::from([100]), &HashSet::from([100, 101]));
        assert_eq!(plan.forced_template_entries, BTreeSet::from([101]));
        source.events[0].entry = 5_099_001;
        source.event_ai_entries.insert(5_099_001);
        let (plan, manifest) = source.assemble(
            &HashSet::from([5_099_001]),
            &HashSet::from([5_099_001, 101]),
        );
        assert!(plan.definition_rows.is_empty());
        assert_eq!(manifest["counts"]["dropped_rules"], 1);
    }
    #[test]
    fn summon_census_distinguishes_translated_commands_from_emitted_rules() {
        let mut source = source();
        let mut summon = step(10, [101, 1000, 0, 0]);
        summon.ints[3] = 2;
        source.scripts.insert(10, vec![summon.clone()]);
        source.events.push(event([10, 0, 0]));
        let templates = HashSet::from([100, 101]);
        let (plan, manifest) = source.assemble(&templates, &templates);
        assert!(plan.definition_rows[0].contains("spawn-at-actor:101:"));
        assert_eq!(manifest["summon_commands"][0]["supported"], true);
        assert_eq!(manifest["summon_commands"][0]["emitted"], true);
        summon.target = 10;
        source.scripts.insert(10, vec![summon]);
        let (plan, manifest) = source.assemble(&templates, &templates);
        assert!(plan.definition_rows.is_empty());
        assert_eq!(manifest["summon_commands"][0]["supported"], false);
        assert_eq!(manifest["summon_commands"][0]["reason"], "target:10");
    }

    #[test]
    fn saurfang_imports_the_frenzy_emote_and_both_replies() {
        let mut source = source();
        for id in [11525u32, 11526, 11529] {
            source.broadcasts.insert(
                id,
                Broadcast {
                    row: crate::load::Row::new().with("id", id),
                    supported: true,
                },
            );
        }
        let entries = HashSet::from([15855]);
        let (plan, _) = source.assemble(&entries, &entries);
        assert!(plan.broadcast_rows.is_empty());
        let (plan, _) = source.assemble(&entries, &HashSet::from([15855, 14720]));
        assert_eq!(plan.broadcast_rows.len(), 3);
    }

    #[test]
    fn elemental_totem_imports_the_aura_casters_line_without_an_ai_script() {
        let mut source = source();
        for id in [5428u32, 5429] {
            source.broadcasts.insert(
                id,
                Broadcast {
                    row: crate::load::Row::new().with("id", id),
                    supported: true,
                },
            );
        }
        let (plan, _) = source.assemble(&HashSet::new(), &HashSet::new());
        assert_eq!(plan.broadcast_rows.len(), 1);
        assert_eq!(plan.broadcast_rows[0].get("id"), Some(&5428u32.into()));
    }

    #[test]
    fn moira_imports_the_shaken_emote_without_a_priestess_spawn() {
        let mut source = source();
        source.broadcasts.insert(
            5429,
            Broadcast {
                row: crate::load::Row::new().with("id", 5429u32),
                supported: true,
            },
        );
        for (entry, expected) in [(8929, 1), (9019, 0)] {
            let entries = HashSet::from([entry]);
            let (plan, _) = source.assemble(&entries, &entries);
            assert_eq!(plan.broadcast_rows.len(), expected);
        }
    }

    #[test]
    fn erland_imports_both_replies_and_all_three_aggro_lines() {
        let mut source = source();
        for id in [
            481u32, 482, 484, 534, 535, 536, 537, 538, 539, 541, 543, 544,
        ] {
            source.broadcasts.insert(
                id,
                Broadcast {
                    row: crate::load::Row::new().with("id", id),
                    supported: true,
                },
            );
        }
        let entries = HashSet::from([1978]);
        let (plan, _) = source.assemble(&entries, &entries);
        assert_eq!(plan.broadcast_rows.len(), 12);
    }

    #[test]
    fn outdoor_mouth_imports_all_nine_yells_without_local_speaker_spawns() {
        let mut source = source();
        for id in (13121u32..=13126).chain(13163..=13165) {
            source.broadcasts.insert(
                id,
                Broadcast {
                    row: crate::load::Row::new().with("id", id),
                    supported: true,
                },
            );
        }
        let entries = HashSet::from([16421]);
        let (plan, _) = source.assemble(&entries, &entries);
        assert!(plan.broadcast_rows.is_empty());
        let (plan, _) = source.assemble(&entries, &HashSet::from([16421, 16995]));
        assert_eq!(plan.broadcast_rows.len(), 9);
    }

    #[test]
    fn nightmare_dragons_import_aggro_and_special_speech_without_eventai_commands() {
        let mut source = source();
        for id in 10880u32..=10887 {
            source.broadcasts.insert(
                id,
                Broadcast {
                    row: crate::load::Row::new().with("id", id),
                    supported: true,
                },
            );
        }
        let entries = HashSet::new();
        for speaker in 14887..=14890 {
            let (plan, _) = source.assemble(&entries, &HashSet::from([speaker]));
            assert_eq!(plan.broadcast_rows.len(), 2);
        }
        let (plan, _) = source.assemble(&entries, &(14887..=14890).collect());
        assert_eq!(plan.broadcast_rows.len(), 8);
    }

    #[test]
    fn slaughter_square_imports_the_baron_ramstein_and_black_guard_yells() {
        let mut src = source();
        for (speaker, line) in [(10440, 6398u32), (10439, 6425), (10394, 6415)] {
            src.broadcasts.insert(
                line,
                Broadcast {
                    row: crate::load::Row::new().with("id", line),
                    supported: true,
                },
            );
            let (plan, _) = src.assemble(&HashSet::new(), &HashSet::from([speaker]));
            assert_eq!(plan.broadcast_rows.len(), 1);
        }
    }
    #[test]
    fn masters_eye_intro_emote_is_imported_for_the_eye_without_eventai() {
        let mut source = source();
        source.broadcasts.insert(
            11700,
            Broadcast {
                row: crate::load::Row::new().with("id", 11700u32),
                supported: true,
            },
        );
        let eye = HashSet::from([15963]);
        let (plan, _) = source.assemble(&eye, &eye);
        assert_eq!(plan.broadcast_rows.len(), 1);
        let (absent, _) = source.assemble(&HashSet::new(), &eye);
        assert!(absent.broadcast_rows.is_empty());
    }

    #[test]
    fn dungeon_speech_follows_speaker_templates_without_an_eventai_command() {
        let mut source = source();
        for id in [
            2973u32, 7798, 8838, 8839, 8840, 8841, 8842, 8843, 8844, 8845, 8846, 8847, 8848, 8849,
            9407, 9416, 9418, 9424, 9727, 9477, 9478, 9504, 9505, 9507, 10054, 10055, 10056, 10057,
            10243, 10245, 10373, 10374, 10375, 10376, 10377, 10378, 10686, 10694, 10695, 10696,
            10801, 10802, 10803, 10804, 10805, 10806, 10807, 10810, 5266, 1344, 1345, 3012, 2704,
            6540, 6811, 6542, 6541, 6813, 6543, 6544, 6545, 6612, 6643, 7540, 7544, 7550, 7551,
            7552, 1961, 1712, 1713, 1716, 1715, 10450, 10579, 10446, 10505, 10601, 2842, 11191,
            11193, 11194, 11195, 11196, 6199, 6200, 1292, 1372, 1294, 1373, 1309, 1310, 1374, 1313,
            1499, 1315, 8265, 4169, 5828, 5827, 1743, 1744, 2360, 5269, 2369, 2358, 3090, 1241,
            1236, 1237, 1243, 1244, 1250, 1251, 1252, 1253, 925, 926, 927, 928, 929, 930, 931, 932,
            933, 935, 936, 937, 941, 1189, 1188, 1854, 1628, 1629, 1855, 2076, 1856, 10461, 10472,
            10608, 10609, 10610, 2283, 2281, 8284, 8278, 8282, 8280, 8281, 4714, 5170, 9726, 9702,
            9703, 9704, 9705, 9706, 9769, 9770, 9771, 9742, 8355, 8359, 8361, 6447, 3881, 3927,
            3929, 3948, 3949, 4364, 4490, 4703, 5286, 9848, 9849, 9850, 9851, 9852, 9853, 9854,
            9855, 9856, 6217, 6220, 6289, 6451, 6452, 6453, 6454, 6455, 6527, 7797, 8948, 8949,
            8950, 8951, 8952, 8953, 8954, 8955, 9348, 9411, 9413, 9472, 9481, 11727, 11812, 11816,
            11817, 11931, 11932, 6441, 6442, 9907, 9845, 2421, 2301, 2318, 2355, 2320, 4079, 4080,
            4081, 5285, 4122, 4123, 4124, 4125, 10456, 10457, 5393, 5394, 5395, 5396, 5397, 5398,
            5399, 5400, 5401, 5402, 5403, 5404, 5405, 5406, 9785, 5774,
        ] {
            source.broadcasts.insert(
                id,
                Broadcast {
                    row: crate::load::Row::new().with("id", id),
                    supported: true,
                },
            );
        }
        let entries = HashSet::new();
        for (speaker, count) in [
            (620, 2),
            (10556, 1),
            (14500, 9),
            (12923, 3),
            (12924, 3),
            (12925, 3),
            (12936, 3),
            (12937, 3),
            (12938, 3),
            (12858, 5),
            (6177, 1),
            (6172, 1),
            (15077, 3),
            (14515, 3),
            (5391, 6),
            (3584, 2),
            (2917, 13),
            (3692, 8),
            (6182, 5),
            (4962, 3),
            (4963, 1),
            (12818, 1),
            (4484, 10),
            (6487, 2),
            (11382, 3),
            (4961, 5),
            (12277, 5),
            (11218, 10),
            (6669, 2),
            (646, 2),
            (9499, 1),
            (9033, 1),
            (10812, 3),
            (11583, 9),
        ] {
            // Native handlers only need dialogue for speakers selected by the import.
            let templates = HashSet::from([speaker]);
            let (excluded, _) = source.assemble(&entries, &templates);
            assert!(excluded.broadcast_rows.is_empty(), "speaker {speaker}");
            let (plan, _) = source.assemble(&templates, &templates);
            assert_eq!(plan.broadcast_rows.len(), count, "speaker {speaker}");
        }
        // Summoned speakers can have a template without a local spawn.
        for (speaker, count) in [
            (6238, 1),
            (6248, 4),
            (7956, 8),
            (8579, 2),
            (9999, 12),
            (9997, 2),
            (14530, 1),
            (14503, 1),
            (3977, 1),
            (7850, 3),
            (7897, 2),
            (12464, 1),
            (16573, 1),
            (11486, 1),
            (11497, 2),
            (11498, 1),
            (14325, 5),
            (14506, 1),
            (11946, 9),
            (11948, 9),
            (11947, 3),
            (11949, 3),
            (15209, 4),
            (15211, 4),
            (15212, 4),
            (15307, 4),
            (15206, 4),
            (15207, 4),
            (15208, 4),
            (15220, 4),
            (15203, 4),
            (15204, 4),
            (15205, 4),
            (15305, 4),
            (11261, 1),
            (3695, 1),
            (4971, 1),
            (15362, 5),
            (6575, 1),
            (15117, 1),
            (5709, 1),
            (5710, 2),
            (5721, 2),
            (14321, 1),
            (14323, 1),
            (14326, 1),
            (14324, 1),
            (13716, 8),
            (14353, 2),
            (11501, 1),
            (11489, 1),
            (10162, 2),
            (10399, 2),
            (11136, 5),
            (10440, 1),
            (16031, 3),
            (100, 0),
        ] {
            let (plan, _) = source.assemble(&entries, &HashSet::from([speaker]));
            assert_eq!(plan.broadcast_rows.len(), count, "speaker {speaker}");
        }
    }

    #[test]
    fn scripted_ai_speech_imports_for_its_speaker_templates() {
        let mut source = source();
        for id in [
            2655u32, 6204, 6205, 6206, 6207, 1376, 3165, 3167, 7797, 1751,
        ] {
            source.broadcasts.insert(
                id,
                Broadcast {
                    row: crate::load::Row::new().with("id", id),
                    supported: true,
                },
            );
        }
        let entries = HashSet::new();
        for (speaker, count) in [
            (3974, 1),
            (3983, 4),
            (3981, 1),
            (7168, 2),
            (9028, 1),
            (4967, 1),
        ] {
            let (plan, _) = source.assemble(&entries, &HashSet::from([speaker]));
            assert_eq!(plan.broadcast_rows.len(), count, "speaker {speaker}");
        }
    }

    #[test]
    fn zulfarrak_dialogue_follows_the_prisoners_antusul_and_ukorz_in_scope() {
        let mut source = source();
        for id in [3744u32, 3785, 3811, 3882, 3884, 4166, 6067] {
            source.broadcasts.insert(
                id,
                Broadcast {
                    row: crate::load::Row::new().with("id", id),
                    supported: true,
                },
            );
        }
        for (speaker, count) in [(7604, 2), (7607, 3), (8127, 1), (7267, 1), (7606, 0)] {
            let entries = HashSet::from([speaker]);
            let (plan, _) = source.assemble(&entries, &entries);
            assert_eq!(plan.broadcast_rows.len(), count);
        }
    }

    #[test]
    fn obsidion_uses_scripted_dialogue_and_replaces_the_database_knock_away() {
        let mut source = source();
        for id in 4391u32..=4399 {
            source.broadcasts.insert(
                id,
                Broadcast {
                    row: crate::load::Row::new().with("id", id),
                    supported: true,
                },
            );
        }
        source.event_ai_entries.insert(8400);
        let mut rule = event([840001, 0, 0]);
        rule.entry = 8400;
        source.events.push(rule);
        let entries = HashSet::from([8400]);
        let (plan, manifest) = source.assemble(&entries, &entries);
        assert_eq!(plan.broadcast_rows.len(), 8);
        assert_eq!(manifest["counts"]["excluded_rules"], 1);
        assert!(plan.definition_rows.is_empty());
    }

    #[test]
    fn havenfire_peasants_and_the_dreadsteed_use_only_their_named_callbacks() {
        let mut source = source();
        for (entry, id) in [
            (14484, 1448401),
            (14485, 1448501),
            (14502, 1450201),
            (14502, 1450203),
        ] {
            source.event_ai_entries.insert(entry);
            let mut rule = event([id, 0, 0]);
            rule.entry = entry;
            source.events.push(rule);
        }
        let entries = HashSet::from([14484, 14485, 14502]);
        let (plan, manifest) = source.assemble(&entries, &entries);
        assert_eq!(manifest["counts"]["excluded_rules"], 4);
        assert!(plan.definition_rows.is_empty());
    }

    #[test]
    fn argelmach_and_tervosh_scripts_replace_their_eventai() {
        let mut source = source();
        for (entry, id) in [(8983, 898301), (4967, 496702)] {
            source.event_ai_entries.insert(entry);
            let mut rule = event([id, 0, 0]);
            rule.entry = entry;
            source.events.push(rule);
        }
        let entries = HashSet::from([8983, 4967]);
        let (plan, manifest) = source.assemble(&entries, &entries);
        assert_eq!(manifest["counts"]["excluded_rules"], 2);
        assert!(plan.definition_rows.is_empty());
    }

    #[test]
    fn named_object_dialogue_loads_for_the_speakers_in_scope() {
        let mut source = source();
        for id in [
            16u32, 1148, 1149, 1255, 1256, 1257, 1258, 1259, 1263, 1264, 1265, 1267, 1268, 1269,
            1271, 1272, 1273, 1276, 2101, 2102, 2103, 5004, 5005, 5008, 5023, 5026, 5029, 5036,
            5474, 6433, 6456, 6457, 6458, 6460, 6461, 6463, 6466, 6468, 6801, 6802, 9592, 10677,
            10755, 11313, 11343, 11345, 11346, 11347, 11441, 11473, 11474, 11445, 11446, 11447,
            11695, 13004, 13005, 13006, 13007, 13008, 13009, 13469, 13470, 13476, 13477, 13478,
            13479, 13480, 13481,
        ] {
            source.broadcasts.insert(
                id,
                Broadcast {
                    row: crate::load::Row::new().with("id", id),
                    supported: true,
                },
            );
        }
        for (speaker, count) in [
            (646, 2),
            (1000, 1),
            (3673, 1),
            (3678, 12),
            (3679, 5),
            (9598, 8),
            (11016, 11),
            (11832, 1),
            (12435, 1),
            (15263, 3),
            (15299, 5),
            (15340, 3),
            (15355, 1),
            (15956, 5),
            (16168, 1),
            (16446, 1),
            (17079, 4),
            (17080, 4),
            (634, 0),
        ] {
            let entries = HashSet::from([speaker]);
            let (plan, _) = source.assemble(&entries, &entries);
            assert_eq!(plan.broadcast_rows.len(), count);
        }
    }

    #[test]
    fn flee_keeps_the_source_emote_in_the_same_command_list() {
        let mut source = source();
        source.broadcasts.insert(
            1150,
            Broadcast {
                row: crate::load::Row::new()
                    .with("id", 1150u32)
                    .with("male_text", "flee"),
                supported: true,
            },
        );
        source.scripts.insert(10, vec![step(47, [0; 4])]);
        source.events.push(event([10, 0, 0]));
        let (plan, manifest) = source.assemble(&HashSet::from([100]), &HashSet::from([100]));
        assert!(plan.definition_rows[0].contains("lists:0:1:"));
        assert!(plan.definition_rows[0].ends_with("flee:1150"));
        assert_eq!(manifest["limitations"], serde_json::json!([]));
        assert_eq!(plan.broadcast_rows.len(), 1);
    }

    #[test]
    fn horde_laborer_seeks_assistance_with_the_flee_emote() {
        let mut source = source();
        source.broadcasts.insert(
            1150,
            Broadcast {
                row: crate::load::Row::new()
                    .with("id", 1150u32)
                    .with("male_text", "flee"),
                supported: true,
            },
        );
        let mut compiled = Compiled::default();
        assert_eq!(
            source
                .compile_command(&step(47, [1, 0, 0, 0]), &mut compiled, &HashSet::new())
                .unwrap(),
            "seek-assistance:1150"
        );
        assert!(compiled.texts.contains(&1150));
    }

    #[test]
    fn direct_summons_keep_the_selected_defender_and_the_swapped_circle() {
        let mut source = source();
        let templates = HashSet::from([11288, 11289, 8438]);
        let mut compiled = Compiled::default();
        let mut defender = step(10, [11288, 40000, 0, 0]);
        defender.target = 10;
        defender.target_params = [11289, 20];
        defender.ints[3] = 2;
        assert_eq!(
            source
                .compile_command(&defender, &mut compiled, &templates)
                .unwrap(),
            "spawn-at-actor:11288:target.nearby-creature.11289.20:40000:timed-or-corpse"
        );
        let mut keeper = step(10, [8438, 300000, 4, 100]);
        keeper.target = 29;
        keeper.target_params = [148998, 50];
        keeper.flags = 6;
        keeper.ints = [8, 0, -1, 1];
        assert!(!keeper.needs_pair());
        assert!(source
            .compile_command(&keeper, &mut compiled, &templates)
            .is_err());
        source.world.gameobject_templates.insert(148998);
        assert_eq!(
            source
                .compile_command(&keeper, &mut compiled, &templates)
                .unwrap(),
            "spawn-at-random-object:148998:50:8438:300000:4:100"
        );
        keeper.flags = 4;
        assert!(source
            .compile_command(&keeper, &mut compiled, &templates)
            .is_err());
    }

    #[test]
    fn direct_summons_pin_child_scripts_without_losing_guards_or_abort_flags() {
        for (entry, id, flags, run, mode, guard) in [
            (2062, 45205, 8, 0, "script", 0),
            (5043, 504301, 0, 1, "run-script", 0),
            (8497, 850214, 0, 0, "script", 8509),
        ] {
            let mut source = source();
            let mut summon = step(10, [entry, 240000, 0, 0]);
            summon.position = [-396.638, 1511.03, 18.952, 4.66003];
            summon.ints = [run, id, -1, 1];
            summon.flags = flags;
            summon.condition = guard;
            source.evaluable.insert(guard);
            source.scripts.insert(10, vec![summon]);
            source.events.push(event([10, 0, 0]));
            let entries = HashSet::from([100, u64::from(entry)]);
            assert!(source
                .assemble(&entries, &entries)
                .0
                .definition_rows
                .is_empty());
            source.delayed.insert(
                "generic_scripts",
                BTreeMap::from([(id as u32, vec![step(63, [452, 0, 0, 0])])]),
            );
            let (plan, manifest) = source.assemble(&entries, &entries);
            let version = crate::eventai::encoded_catalogue_version(&plan.relay_definition_rows);
            assert!(plan.definition_rows[0].ends_with(&format!(
                "summon:{entry}:1:self:timed-or-dead:{mode}:{id}:{version}"
            )));
            assert_eq!(manifest["summon_commands"][0]["emitted"], true);
            if flags == 8 {
                assert!(plan.definition_rows[0].contains("lists:0:1:0,"));
            }
            if guard != 0 {
                assert!(plan.definition_rows[0].contains(":8509,script:"));
            }
        }
    }

    #[test]
    fn rot_hide_and_sethir_limit_living_temporary_summons() {
        let mut source = source();
        source.events.push(event([10, 0, 0]));
        for (entry, count) in [(1983, 1), (6911, 6)] {
            let mut summon = step(10, [entry, 150000, count, 100]);
            summon.position = [1073.84, 1543.37, 28.6752, 0.174533];
            summon.ints = [8, 0, -1, 1];
            source.scripts.insert(10, vec![summon]);
            let (plan, _) = source.assemble(
                &HashSet::from([100]),
                &HashSet::from([100, u64::from(entry)]),
            );
            assert!(plan.definition_rows[0].ends_with(&format!(
                "summon:{entry}:1:self:timed-or-dead:limit:{count}:100"
            )));
        }
    }

    pub(super) fn pest_route() -> Vec<Command> {
        let mut route = vec![step(59, [0; 4])];
        for (delay, position) in [
            (3, [-6190.68, -1099.47, -215.189, 0.]),
            (9, [-6202.63, -1114.64, -220.1, 0.]),
            (12, [15., 0., 0., 0.]),
        ] {
            let mut c = if delay == 12 {
                step(20, [1, 1, 0, 1])
            } else {
                step(3, [0, 0, 5, 2])
            };
            c.delay = delay;
            c.flags = 4;
            c.condition = 117;
            c.position = position;
            route.push(c);
        }
        route
    }

    #[test]
    fn muigin_requires_the_bloodpetal_pest_route_and_pins_its_version() {
        let mut source = source();
        source.events.push(event([10, 0, 0]));
        let mut summon = step(10, [9157, 660000, 0, 0]);
        summon.ints = [1, 915701, -1, 10];
        summon.position = [-6213.66, -1056.38, -197.906, 0.0];
        source.scripts.insert(10, vec![summon]);
        let entries = HashSet::from([100, 9157]);
        assert!(source
            .assemble(&entries, &entries)
            .0
            .definition_rows
            .is_empty());
        source.evaluable.insert(117);
        let route = pest_route();
        source
            .delayed
            .insert("generic_scripts", BTreeMap::from([(915701, route)]));
        let (plan, _) = source.assemble(&entries, &entries);
        let version = crate::eventai::encoded_catalogue_version(&plan.relay_definition_rows);
        assert!(plan.definition_rows[0].ends_with(&format!(
            "summon:9157:1:self:timed-combat-or-corpse:run-script:915701:{version}"
        )));
        assert!(plan.relay_definition_rows[0].contains("random-current:15"));
    }

    #[test]
    fn summons_keep_their_position_attack_target_and_template_dependency() {
        let mut source = source();
        let mut summon = step(10, [101, 30000, 0, 0]);
        summon.ints = [0, 0, 1, 1];
        source.events.push(event([10, 0, 0]));
        for (position, instruction) in [
            ([0.0; 4], "spawn-at-actor:101:opponent:30000:timed-or-dead"),
            ([2.0, 3.0, 4.0, 1.0], "summon:101:1:opponent:timed-or-dead"),
        ] {
            summon.position = position;
            source.scripts.insert(10, vec![summon.clone()]);
            let (plan, _) = source.assemble(&HashSet::from([100]), &HashSet::from([100, 101]));
            assert!(plan.definition_rows[0].ends_with(instruction));
            assert_eq!(plan.forced_template_entries, BTreeSet::from([101]));
            if position[0] != 0.0 {
                assert_eq!(
                    plan.summon_rows
                        .iter()
                        .map(crate::load::Row::text)
                        .collect::<Vec<_>>(),
                    ["id=1,x=2,y=3,z=4,orientation=1,lifetime_ms=30000"]
                );
            }
        }
        summon.position = [0.0; 4];
        summon.ints[2] = 0;
        summon.flags = 4;
        source.scripts.insert(10, vec![summon.clone()]);
        let (plan, _) = source.assemble(&HashSet::from([100]), &HashSet::from([100, 101]));
        assert!(plan.definition_rows[0].ends_with("spawn-at-actor:101:self:30000:timed-or-dead"));
        summon.ints[3] = 7;
        source.scripts.insert(10, vec![summon.clone()]);
        let (plan, _) = source.assemble(&HashSet::from([100]), &HashSet::from([100, 101]));
        assert!(plan.definition_rows[0].ends_with("spawn-at-actor:101:self:30000:with-corpse"));
        summon.longs[2] = 6;
        source.scripts.insert(10, vec![summon]);
        let (plan, _) = source.assemble(&HashSet::from([100]), &HashSet::from([100, 101]));
        assert!(plan.definition_rows.is_empty());
    }

    #[test]
    fn random_emotes_keep_only_the_contiguous_source_choices() {
        let source = source();
        for (choices, expected) in [
            ([0; 4], "emote:0:self"),
            ([0, 18, 0, 0], "random-emote:0.18"),
            ([18, 20, 0, 0], "random-emote:18.20"),
            ([4, 21, 22, 11], "random-emote:4.21.22.11"),
            ([4, 0, 22, 11], "emote:4:self"),
        ] {
            assert_eq!(
                source
                    .compile_command(&step(1, choices), &mut Compiled::default(), &HashSet::new())
                    .unwrap(),
                expected
            );
        }
        let mut targeted = step(1, [66, 0, 0, 0]);
        targeted.ints[0] = 1;
        for (target, expected) in [(0, "provided"), (1, "opponent")] {
            targeted.target = target;
            assert_eq!(
                source
                    .compile_command(&targeted, &mut Compiled::default(), &HashSet::new())
                    .unwrap(),
                format!("targeted-emote:66:{expected}")
            );
        }
        let mut targeted = step(1, [4, 21, 0, 0]);
        targeted.ints[0] = 1;
        assert_eq!(
            source
                .compile_command(&targeted, &mut Compiled::default(), &HashSet::new())
                .unwrap_err(),
            "command:1:parameters"
        );
    }

    #[test]
    fn alternate_spawn_entries_participate_in_encounter_map_checks() {
        let dump = crate::world_source::fixture_sql("CREATE TABLE creature (
            guid INTEGER PRIMARY KEY, id INTEGER, id2 INTEGER, id3 INTEGER, id4 INTEGER, id5 INTEGER,
            map INTEGER, patch_min INTEGER DEFAULT 0, patch_max INTEGER DEFAULT 10);
            INSERT INTO creature (guid,id,id2,id3,id4,id5,map) VALUES
            (1,4832,0,0,0,0,48),(2,10,4832,20,30,40,0);");
        let mut source = source();
        source.source_maps = spawn_maps(&dump.rows("creature").unwrap()).unwrap();
        assert_eq!(source.source_maps[&4832], BTreeSet::from([0, 48]));
        assert!(!source.source_maps.contains_key(&0));
        for entry in [10, 20, 30, 40] {
            assert_eq!(source.source_maps[&entry], BTreeSet::from([0]));
        }
        assert_eq!(
            source
                .encounter_command(4832, &step(37, [10, 3, 0, 0]))
                .unwrap(),
            "notify-encounter:blackfathom-deeps-kelris:complete"
        );
    }

    #[test]
    fn the_six_dwarves_report_home_to_the_lyceum() {
        let mut source = source();
        for entry in [9034, 9035, 9036, 9037, 9038, 9040] {
            assert_eq!(
                source
                    .encounter_command(entry, &step(37, [4, 2, 0, 0]))
                    .unwrap(),
                "notify-encounter:blackrock-depths-lyceum:fail"
            );
        }
        source.source_maps.insert(9034, BTreeSet::from([33]));
        assert_eq!(
            source
                .encounter_command(9034, &step(37, [4, 2, 0, 0]))
                .unwrap_err(),
            "encounter-cross-map:9034:4"
        );
    }

    #[test]
    fn mograines_first_death_is_not_a_failure_and_revival_is_not_completion() {
        let mut source = source();
        for (entry, state, signal) in [
            (3976, 1, "begin"),
            (3976, 2, "mograine-fell"),
            (3976, 3, "mograine-revived"),
            (3976, 0, "reset"),
            (3977, 0, "reset"),
        ] {
            assert_eq!(
                source
                    .encounter_command(entry, &step(37, [1, state, 0, 0]))
                    .unwrap(),
                format!("notify-encounter:scarlet-monastery-mograine:{signal}")
            );
        }
        assert!(source
            .encounter_command(3977, &step(37, [1, 2, 0, 0]))
            .is_err());
        assert!(source
            .encounter_command(3976, &step(37, [1, 4, 0, 0]))
            .is_err());
        source.source_maps.insert(3976, BTreeSet::from([33]));
        assert!(source
            .encounter_command(3976, &step(37, [1, 1, 0, 0]))
            .is_err());
    }

    #[test]
    fn antusul_aggro_evade_and_death_share_the_area_trigger_field() {
        let mut source = source();
        source.source_maps.insert(8127, BTreeSet::from([209]));
        for (state, signal) in [(1, "begin"), (0, "reset"), (3, "complete")] {
            assert_eq!(
                source
                    .encounter_command(8127, &step(37, [5, state, 0, 0]))
                    .unwrap(),
                format!("notify-encounter:zul-farrak-antusul:{signal}")
            );
        }
        assert!(source
            .encounter_command(8127, &step(37, [4, 1, 0, 0]))
            .is_err());
    }

    #[test]
    fn both_aurius_triggers_keep_the_fake_death_sequence() {
        let mut source = source();
        let templates = HashSet::from([10917]);
        source.broadcasts.insert(
            6237,
            Broadcast {
                row: crate::load::Row::new(),
                supported: true,
            },
        );
        source.scripts.insert(
            1091703,
            vec![
                step(20, [0, 0, 0, 1]),
                step(4, [46, 2, 1, 0]),
                step(73, [0; 4]),
                step(44, [2, 0, 0, 0]),
                step(37, [7, 2, 0, 0]),
                Command {
                    ints: [6237, 0, 0, 0],
                    ..step(0, [0; 4])
                },
                step(18, [300000, 0, 0, 0]),
                step(28, [7, 0, 0, 0]),
            ],
        );
        let scripts = delayed::Scripts::compile(&source, &templates);
        for (id, kind, params) in [
            (1091703, 1, [10000, 10000, 0, 0]),
            (1091704, 2, [30, 1, 0, 0]),
        ] {
            let trigger = Event {
                id,
                kind,
                params,
                inverse_phases: 5,
                entry: 10917,
                flags: 0,
                ..event([1091703, 0, 0])
            };
            let (_, compiled) = source
                .compile_event(&trigger, &templates, &scripts)
                .unwrap();
            assert_eq!(compiled.instructions.len(), 8);
            assert_eq!(
                compiled.instructions[4],
                "notify-encounter:stratholme-aurius:fail"
            );
            assert_eq!(compiled.instructions[6], "force-despawn:300000");
            assert_eq!(compiled.instructions[7], "set-stand-state:7");
        }
    }

    #[test]
    fn instance_notifications_keep_each_encounters_map_field_and_signal() {
        let source = source();
        for (entry, command, expected) in [
            (4789, [4, 1, 0, 0], "blackfathom-deeps-shrine-four:begin"),
            (5710, [6, 1, 0, 0], "sunken-temple-jammalan:begin"),
            (5709, [9, 1, 0, 0], "sunken-temple-eranikus:begin"),
            (1853, [0, 3, 0, 0], "scholomance-gandling:complete"),
            (10506, [7, 3, 0, 0], "scholomance-kirtonos:complete"),
            (5712, [5, 3, 0, 0], "sunken-temple-protectors:complete"),
            (5713, [5, 3, 0, 0], "sunken-temple-protectors:complete"),
            (5714, [5, 3, 0, 0], "sunken-temple-protectors:complete"),
            (5715, [5, 3, 0, 0], "sunken-temple-protectors:complete"),
            (5716, [5, 3, 0, 0], "sunken-temple-protectors:complete"),
            (5717, [5, 3, 0, 0], "sunken-temple-protectors:complete"),
            (9156, [43, 3, 0, 0], "blackrock-depths-flamelash:complete"),
            (9545, [100, 2, 0, 0], "blackrock-depths-bar-patrons:fail"),
            (9547, [100, 2, 0, 0], "blackrock-depths-bar-patrons:fail"),
            (9554, [100, 2, 0, 0], "blackrock-depths-bar-patrons:fail"),
            (10363, [7, 3, 0, 0], "blackrock-spire-drakkisath:complete"),
            (10394, [4, 3, 0, 0], "stratholme-ramstein:complete"),
            (10416, [4, 3, 0, 0], "stratholme-ramstein:complete"),
            (10417, [4, 3, 0, 0], "stratholme-ramstein:complete"),
            (10439, [4, 3, 0, 0], "stratholme-ramstein:complete"),
            (11030, [4, 3, 0, 0], "stratholme-ramstein:complete"),
            (10917, [7, 2, 0, 0], "stratholme-aurius:fail"),
            (11982, [5, 3, 0, 0], "molten-core-magmadar:complete"),
            (12557, [0, 1, 0, 0], "blackwing-lair-razorgore:begin"),
            (13533, [0, 1, 0, 0], "maraudon-larva-spewer:begin"),
            (14322, [6, 4, 0, 0], "dire-maul-kreeg:special"),
            (7349, [1, 1, 1, 0], "razorfen-downs-gong:begin"),
            (7351, [1, 1, 1, 0], "razorfen-downs-gong:begin"),
            (3671, [0, 4, 0, 0], "wailing-caverns-anacondra:special"),
            (11391, [5, 4, 0, 0], "zul-gurub-ohgan:special"),
        ] {
            assert_eq!(
                source.encounter_command(entry, &step(37, command)).unwrap(),
                format!("notify-encounter:{expected}")
            );
        }
    }

    #[test]
    fn encounter_fields_and_states_follow_vmangos_instance_scripts() {
        let mut source = source();
        for (entry, field, binding) in [
            (3670, 2, "pythas"),
            (3671, 0, "anacondra"),
            (3673, 3, "serpentis"),
        ] {
            assert_eq!(
                source
                    .encounter_command(entry, &step(37, [field, 0, 0, 0]))
                    .unwrap(),
                format!("notify-encounter:wailing-caverns-{binding}:reset")
            );
        }
        source.source_maps.insert(15341, BTreeSet::from([1, 509]));
        for (state, signal) in [(1, "begin"), (3, "complete")] {
            assert_eq!(
                source
                    .encounter_command(15341, &step(37, [2, state, 0, 0]))
                    .unwrap(),
                format!("notify-encounter:ruins-of-ahnqiraj-rajaxx:{signal}")
            );
        }
        assert_eq!(
            source
                .encounter_command(4832, &step(37, [10, 3, 0, 0]))
                .unwrap(),
            "notify-encounter:blackfathom-deeps-kelris:complete"
        );
        assert_eq!(
            source
                .encounter_command(4625, &step(37, [1, 3, 0, 0]))
                .unwrap(),
            "notify-encounter:razorfen-kraul-ward-keepers:complete"
        );
        assert_eq!(
            source
                .encounter_command(11492, &step(37, [11, 4, 0, 0]))
                .unwrap(),
            "notify-encounter:dire-maul-alzzin:break-alzzin-crumble-wall"
        );
        for (entry, field, state, expected) in [
            (4832, 1, 3, "encounter-binding:4832:1"),
            (9034, 4, 3, "encounter-binding:9034:4"),
            (9039, 4, 2, "encounter-binding:9039:4"),
            (8440, 8, 4, "encounter-state:8440:8:4"),
        ] {
            assert_eq!(
                source
                    .encounter_command(entry, &step(37, [field, state, 0, 0]))
                    .unwrap_err(),
                expected
            );
        }
        source.source_maps.insert(4832, BTreeSet::from([0]));
        assert_eq!(
            source
                .encounter_command(4832, &step(37, [10, 3, 0, 0]))
                .unwrap_err(),
            "encounter-cross-map:4832:10"
        );
        source.source_maps.insert(4832, BTreeSet::from([48, 0]));
        assert_eq!(
            source
                .encounter_command(4832, &step(37, [10, 3, 0, 0]))
                .unwrap(),
            "notify-encounter:blackfathom-deeps-kelris:complete"
        );
    }

    #[test]
    fn rajaxx_uses_map_condition_and_faction_without_classic_projection() {
        let mut source = source();
        source.event_ai_entries.insert(15341);
        let database = condition_fixture();
        source.predicates = predicates(&database).unwrap().0;
        source.events = vec![Event {
            id: 1534106,
            entry: 15341,
            kind: 11,
            condition: 509,
            ..event([10, 0, 0])
        }];
        source.scripts.insert(10, vec![step(22, [310, 0, 0, 0])]);
        let (plan, _) = source.assemble(&HashSet::from([15341]), &HashSet::from([15341]));
        assert_eq!(plan.definition_rows.len(), 1);
        assert!(plan.definition_rows[0].contains("script:0:0:map.509,faction:310"));
        assert!(!plan.definition_rows[0].contains("rajaxx-spawn-protection"));
        source.scripts.insert(10, vec![step(4, [46, 832, 1, 0])]);
        let (plan, _) = source.assemble(&HashSet::from([15341]), &HashSet::from([15341]));
        assert_eq!(plan.definition_rows.len(), 1);
        assert!(plan.definition_rows[0].contains("modify-unit-flags:832:add"));
        assert!(!plan.definition_rows[0].contains("rajaxx-spawn-protection"));
    }
}

fn localized_line(
    base: &crate::load::Row,
    key: u32,
    male: &str,
    female: &str,
) -> Option<crate::load::Row> {
    use crate::load::Value;
    let has_female = matches!(base.get("female_text"),Some(Value::Text(s)) if !s.is_empty());
    if male.is_empty() && (!has_female || female.is_empty()) {
        return None;
    }
    let mut row = base.clone();
    row.replace_value("id", key);
    if !male.is_empty() {
        row.replace_value("male_text", male);
    }
    if has_female && !female.is_empty() {
        row.replace_value("female_text", female);
    }
    Some(row)
}

#[test]
fn dark_iron_raider_uses_the_listeners_german_broadcast() {
    use crate::load::{Row, Value};
    use lyracore_shared::chat::localized_broadcast_id;
    let base = Row::new()
        .with("id", 512u32)
        .with("male_text", "Get him!")
        .with("female_text", "");
    let key = localized_broadcast_id(512, 3).unwrap();
    let de = localized_line(&base, key, "Schnappt ihn!", "").unwrap();
    assert!(matches!(de.get("male_text"),Some(Value::Text(s)) if s=="Schnappt ihn!"));
    assert!(matches!(base.get("male_text"),Some(Value::Text(s)) if s=="Get him!"));
    assert!(localized_line(&base, key, "", "").is_none());
    assert!(localized_broadcast_id(512, 0).is_none());
    assert!(localized_broadcast_id((-112i32) as u32, 3).is_none());
}

#[cfg(test)]
#[path = "eventai_named_rules.rs"]
mod named_rules;
