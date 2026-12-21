use super::{census, joined, Command, Source, CARRIED_CAST_FLAGS};
use lyracore_shared::eventai::ScriptTable;
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// What a script command's source or target is known to be when the script is compiled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Creature,
    Character,
    /// A unit of either kind: a generic script's target, which can also be nothing.
    Unit,
    GameObject,
    /// A participant whose type is known only when the script runs.
    Any,
}

impl Kind {
    fn is_unit(self) -> bool {
        matches!(self, Self::Creature | Self::Character | Self::Unit)
    }
}

/// One side of a command after vmangos `Map::FindScriptFinalTargets`.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Party {
    /// The object the script started from.
    Source(Kind),
    /// Who the script started for.
    Target(Kind),
    Found {
        subject: String,
        kind: Kind,
    },
}

impl Party {
    fn kind(&self) -> Kind {
        match self {
            Self::Source(kind) | Self::Target(kind) | Self::Found { kind, .. } => *kind,
        }
    }

    fn acts(&self) -> String {
        match self {
            Self::Source(_) => "source".into(),
            Self::Target(_) => "selected".into(),
            Self::Found { subject, .. } => subject.clone(),
        }
    }

    fn is_acted_on(&self) -> String {
        match self {
            Self::Target(_) => "optional-selected".into(),
            other => other.acts(),
        }
    }
}

/// The source and target a table's scripts start with: a waypoint arrival starts its creature's,
/// a use starts a GameObject's for its user, and a spell, use or loot starts an event's.
fn roles(table: ScriptTable) -> (Party, Party) {
    let (source, target) = match table {
        ScriptTable::Generic | ScriptTable::CreatureSpell => (Kind::Creature, Kind::Unit),
        ScriptTable::QuestStart | ScriptTable::QuestEnd | ScriptTable::Gossip => {
            (Kind::Creature, Kind::Character)
        }
        ScriptTable::CreatureMovement => (Kind::Creature, Kind::Creature),
        ScriptTable::GameObject => (Kind::Character, Kind::GameObject),
        ScriptTable::Spell => (Kind::Unit, Kind::Unit),
        ScriptTable::Event => (Kind::Unit, Kind::Any),
        ScriptTable::AreaTrigger => (Kind::Character, Kind::Character),
    };
    (Party::Source(source), Party::Target(target))
}

#[derive(Default)]
pub(super) struct Script {
    steps: Vec<String>,
    dependencies: Vec<u32>,
    map_events: lyracore_shared::eventai::MapEventDependencies,
    pub(super) texts: BTreeSet<u32>,
    pub(super) quests: BTreeSet<u32>,
    pub(super) starts: BTreeSet<super::Start>,
    scheduled: usize,
}

impl Script {
    pub(super) fn encode(&self, id: u32) -> String {
        let steps = self.steps.join("~");
        let mut hash = blake3::Hasher::new();
        hash.update(b"lyracore-relay-definition-v1");
        hash.update(format!("{id}@parallel@map-or-instance@{steps}").as_bytes());
        let version = u64::from_le_bytes(hash.finalize().as_bytes()[..8].try_into().unwrap());
        format!("{id}@{version}@parallel@map-or-instance@{steps}")
    }
}

/// Every script of every table, keyed by its Relay Definition id.
pub(super) struct Scripts {
    pub(super) definitions: BTreeMap<u32, Script>,
    findings: BTreeMap<u32, String>,
}

impl Scripts {
    /// `imported` holds the creature templates the import stores.
    pub(super) fn compile(source: &Source, imported: &HashSet<u64>) -> Self {
        let mut scripts = Self {
            definitions: BTreeMap::new(),
            findings: BTreeMap::new(),
        };
        for table in ScriptTable::ALL {
            let Some(rows) = source.delayed.get(table.source_table()) else {
                continue;
            };
            for (id, commands) in rows {
                let Some(relay_id) = table.relay_id(*id) else {
                    continue;
                };
                match compile_script(source, imported, table, *id, commands) {
                    Ok(script) => {
                        scripts.definitions.insert(relay_id, script);
                    }
                    Err(reason) => {
                        scripts.findings.insert(relay_id, reason);
                    }
                }
            }
        }
        scripts
    }

    pub(super) fn closure(
        &self,
        roots: impl IntoIterator<Item = u32>,
    ) -> Result<BTreeSet<u32>, String> {
        let mut included = BTreeSet::new();
        for root in roots
            .into_iter()
            .filter(|id| *id != 0)
            .collect::<BTreeSet<_>>()
        {
            self.visit(root, &mut Vec::new(), &mut included, &mut [0; 2])?;
        }
        Ok(included)
    }

    fn visit(
        &self,
        id: u32,
        path: &mut Vec<u32>,
        included: &mut BTreeSet<u32>,
        counts: &mut [usize; 2],
    ) -> Result<(), String> {
        if path.contains(&id) || path.len() >= super::super::RELAY_MAX_DEPTH {
            return Err(format!("script:{id}:cycle-or-depth"));
        }
        let script = self.definitions.get(&id).ok_or_else(|| {
            format!(
                "script:{id}:{}",
                self.findings.get(&id).map_or("missing", String::as_str)
            )
        })?;
        counts[0] += script.steps.len();
        counts[1] += script.scheduled;
        if counts[0] > super::super::RELAY_STEP_BUDGET
            || counts[1] > super::super::RELAY_SCHEDULED_WORK_BUDGET
        {
            return Err(format!("script:{id}:work-budget"));
        }
        included.insert(id);
        path.push(id);
        for dependency in &script.dependencies {
            self.visit(*dependency, path, included, counts)?;
        }
        path.pop();
        Ok(())
    }

    /// Why the script of `table` with `id` cannot run whole, with every script it starts.
    pub(super) fn refusal(&self, table: ScriptTable, id: u32) -> Option<String> {
        match table.relay_id(id) {
            Some(relay_id) => self.closure([relay_id]).err(),
            None => Some("script-id".into()),
        }
    }

    pub(super) fn manifest(
        &self,
        tables: &BTreeMap<&str, BTreeMap<u32, Vec<Command>>>,
        used: &BTreeSet<u32>,
    ) -> serde_json::Value {
        let tables = ScriptTable::ALL.into_iter().filter_map(|table| {
            let name = table.source_table();
            let groups = tables.get(name)?;
            let findings = groups.keys().filter(|id| !table.relay_id(**id).is_some_and(|relay| used.contains(&relay))).map(|id| {
                let reason = self.refusal(table, *id).unwrap_or_else(|| if table == ScriptTable::Generic { "no-translated-event-starts-script" } else { "no-imported-row-starts-script" }.into());
                serde_json::json!({"id":id,"reason":reason})
            }).collect::<Vec<_>>();
            Some((name.to_owned(), serde_json::json!({
                "key": if table == ScriptTable::GameObject { "gameobject-guid" } else { "id" },
                "rows":groups.values().map(Vec::len).sum::<usize>(), "subjects":groups.len(),
                "commands":census(groups.values().flatten().map(|c| c.kind)),
                "targets":census(groups.values().flatten().map(|c| c.target)),
                "flags":census(groups.values().flatten().map(|c| c.flags)),
                "unsupported":findings
            })))
        }).collect::<BTreeMap<_, _>>();
        serde_json::json!(tables)
    }
}

pub(super) fn choices(command: &Command) -> Result<Vec<u32>, String> {
    let mut choices = Vec::new();
    for (id, chance) in command.longs.into_iter().zip(command.ints) {
        if id == 0 {
            continue;
        }
        let chance = usize::try_from(chance).map_err(|_| "script-choice-weight")?;
        if super::super::fixture_id(id) || chance > 100 || choices.len() + chance > 100 {
            return Err("script-choice-weight-or-fixture-id".into());
        }
        choices.extend(std::iter::repeat_n(id, chance));
    }
    choices.resize(100, 0);
    Ok(choices)
}

/// The Module's name for a vmangos `TempSummonType`.
pub(super) fn despawn_rule(summon_type: i32) -> Option<&'static str> {
    Some(match summon_type {
        1 => "timed-or-dead",
        2 => "timed-or-corpse",
        3 => "timed",
        4 => "timed-out-of-combat",
        5 => "at-death",
        6 => "corpse-timed",
        7 => "with-corpse",
        8 => "manual",
        9 => "timed-combat-or-dead",
        10 => "timed-combat-or-corpse",
        11 => "timed-death",
        _ => return None,
    })
}

// vmangos eDataFlags: swap initial targets, swap final targets, target self, abort on failure.
const SWAP_INITIAL: u32 = 1;
const SWAP_FINAL: u32 = 2;
const TARGET_SELF: u32 = 4;
const ABORT_ON_FAILURE: u32 = 8;
// Map::FindScriptInitialTargets checks nonempty GUIDs before any swaps or searches.
const SKIP_MISSING_TARGETS: u32 = 16;

fn group_command(source: &Source, command: &Command) -> Result<String, String> {
    let [value, group, ..] = command.longs;
    let [distance, _, _, angle] = command.position;
    match command.kind {
        78 if value <= 0xff && distance.is_finite() && distance >= 0.0 && angle.is_finite() => {
            Ok(format!("join-group:{value}:{distance}:{angle}"))
        }
        79 => Ok("leave-group".into()),
        91 => Ok(format!(
            "load-creature:{}:{}",
            source.script_creature_guid(value)?,
            u8::from(group != 0)
        )),
        _ => Err(format!("command:{}:parameters", command.kind)),
    }
}

pub(super) fn direct_group(
    source: &Source,
    imported: &HashSet<u64>,
    command: &Command,
) -> Result<String, String> {
    let table = ScriptTable::Generic;
    let (actor, target) = parties(source, imported, Some((table, roles(table))), command)?;
    if command.kind == 70 {
        return Ok(format!(
            "group:{}>{}/fail-quest:{}",
            actor.acts(),
            target.is_acted_on(),
            command.longs[0]
        ));
    }
    if command.kind == 91 && command.target == 0 && command.condition == 0 {
        return Ok(format!(
            "group:source>optional-selected/{}",
            group_command(source, command)?
        ));
    }
    Ok(format!(
        "group:{}>{}/{}",
        actor.acts(),
        target.is_acted_on(),
        group_command(source, command)?
    ))
}

pub(super) fn direct_move(
    source: &Source,
    imported: &HashSet<u64>,
    command: &Command,
) -> Result<String, String> {
    if !matches!(command.target, 0 | 10..=14 | 22..=24) {
        return Err(format!("target:{}", command.target));
    }
    if matches!(command.target, 10 | 13) && command.target_params.contains(&0) {
        return Err(format!("target:{}:parameters", command.target));
    }
    let (_, target) = parties(source, imported, None, command)?;
    let selector = match target {
        Party::Target(_) => String::new(),
        _ => format!("at:{}:", target.acts().replace(':', ".")),
    };
    Ok(format!(
        "point-move:{}:{selector}{}",
        command.longs[3] & 1,
        command.move_to()?
    ))
}

pub(super) fn direct_appearance(
    source: &Source,
    imported: &HashSet<u64>,
    command: &Command,
    action: &str,
) -> Result<String, String> {
    // This direct instruction uses the relay resolver, including searches from a swapped source.
    let table = ScriptTable::Generic;
    let (actor, target) = parties(source, imported, Some((table, roles(table))), command)?;
    Ok(format!(
        "appearance:{}:{}>{}/{action}",
        u8::from(command.flags & ABORT_ON_FAILURE != 0),
        actor.is_acted_on(),
        target.is_acted_on()
    ))
}
// Map events store WorldObjects. Object-only commands validate the actual
// participant at execution, including entries shared by a creature and an object.
fn map_event_kind(command: &Command, fallback: Kind) -> Kind {
    match command.kind {
        2 | 4 if command.longs[0] == 9 => Kind::GameObject,
        9 | 11..=13 | 80..=82 | 87 | 89 => Kind::GameObject,
        _ => fallback,
    }
}

pub(super) fn direct_selector(
    source: &Source,
    imported: &HashSet<u64>,
    command: &Command,
) -> Result<String, String> {
    if command.flags & !31 != 0 {
        return Err("command-flags".into());
    }
    // Keep the lookup even when TARGET_SELF discards it after the final swap.
    let lookup = Command {
        flags: command.flags & SWAP_INITIAL,
        ..command.clone()
    };
    let subject = match command.target {
        0 if command.target_params == [0; 2] => "provided".into(),
        2..=7 => format!("unit:{}", lookup.target()?),
        16..=21 => {
            let [range, argument] = command.target_params;
            format!("friendly:{}.{}.{argument}", command.target, range)
        }
        _ => {
            let table = ScriptTable::Generic;
            let (_, target) = parties(source, imported, Some((table, roles(table))), &lookup)?;
            target.acts()
        }
    };
    Ok(format!("pair:{}:{subject}/", command.flags & 7))
}

// ScriptCommand_OpenDoor and ScriptCommand_CloseDoor resolve zero from
// the final participants. Only an explicit spawn is checked at import.
fn door_instruction(source: &Source, command: &Command) -> Result<String, String> {
    let [door, secs, ..] = command.longs;
    let action = if command.kind == 11 {
        "open-door"
    } else {
        "close-door"
    };
    let guid = if door == 0 {
        0
    } else if source.world.doors.contains(&door) {
        crate::world_import::go_guid(door)
    } else {
        return Err(format!("command:{}:door", command.kind));
    };
    Ok(format!("{action}:{guid}:{}", secs.max(3)))
}

pub(super) fn resolved_object(source: &Source, command: &Command) -> Result<String, String> {
    match command.kind {
        11 | 12 => {
            let mut instruction = door_instruction(source, command)?;
            if command.longs[0] == 0 {
                instruction.push_str(":selected");
            }
            Ok(instruction)
        }
        13 => Ok("activate-object:use:selected".into()),
        87 => Ok("reset-door-or-button".into()),
        _ => Ok(format!(
            "resolved-object:{}",
            gameobject_command(source, command)?
        )),
    }
}

/// Direct EventAI selects one creature before applying the final swap and self flag.
pub(super) fn creature_selection(
    source: &Source,
    imported: &HashSet<u64>,
    command: &Command,
) -> Result<String, String> {
    if command.flags & SWAP_INITIAL != 0
        || command.flags & TARGET_SELF != 0 && command.flags & SWAP_FINAL == 0
    {
        return Err("creature-selection:flags".into());
    }
    let (actor, target) = parties(source, imported, None, command)?;
    let (role, selected) = match (&actor, &target) {
        (Party::Source(_), found) => ("target", found),
        (found, Party::Source(_)) => ("source", found),
        (found, other) if found == other => ("self", found),
        _ => return Err("creature-selection:pair".into()),
    };
    let Party::Found {
        subject,
        kind: Kind::Creature,
    } = selected
    else {
        return Err("creature-selection:subject".into());
    };
    if command.target == 10 && command.target_params.contains(&0) {
        return Err("target:10:parameters".into());
    }
    Ok(format!("{role}.{}", subject.replace(':', ".")))
}

/// vmangos `Map::FindScriptFinalTargets`, with each `target_type` the Relay can resolve.
fn parties(
    source: &Source,
    imported: &HashSet<u64>,
    initial: Option<(ScriptTable, (Party, Party))>,
    command: &Command,
) -> Result<(Party, Party), String> {
    let table = initial.as_ref().map(|(table, _)| *table);
    let delayed = table.is_some();
    let (mut actor, mut target) = initial
        .map(|(_, pair)| pair)
        .unwrap_or_else(|| roles(ScriptTable::Generic));
    // Generic children can inherit a GameObject on either side (notably from command 68).
    // An EventAI action can also receive one as its provided target.
    if matches!(command.kind, 11..=13 | 80 | 81 | 87 | 89) && command.target == 0 {
        match table {
            Some(ScriptTable::Generic) => {
                (actor, target) = (Party::Source(Kind::Any), Party::Target(Kind::Any))
            }
            None => target = Party::Target(Kind::Any),
            _ => {}
        }
    }
    if command.flags
        & !(SWAP_INITIAL | SWAP_FINAL | TARGET_SELF | ABORT_ON_FAILURE | SKIP_MISSING_TARGETS)
        != 0
    {
        return Err("command-flags".into());
    }
    if command.flags & SWAP_INITIAL != 0 {
        std::mem::swap(&mut actor, &mut target);
    }
    let [first, second] = command.target_params;
    // Search from the initial actor, even if the final swap or self flag hides it.
    let origin = if matches!(actor, Party::Target(_)) {
        if !delayed && matches!(command.target, 10 | 13 | 25) {
            return Err(format!("target:{}:search-from-target", command.target));
        }
        "selected-"
    } else {
        ""
    };
    let unused = |parameter: u32| {
        (parameter == 0)
            .then_some(())
            .ok_or_else(|| format!("target:{}:parameters", command.target))
    };
    match command.target {
        0 => {
            if command.target_params != [0, 0] {
                return Err("target:0".into());
            }
        }
        1 | 8 | 9
            if delayed && actor.kind().is_unit()
                || command.target == 9 && matches!(actor, Party::Source(Kind::Creature)) =>
        {
            unused(first)?;
            unused(second)?;
            let subject = match command.target {
                1 => "victim",
                8 => "owner-or-self",
                _ => "owner",
            };
            let unit = actor.acts();
            target = Party::Found {
                subject: format!("{unit}-{subject}"),
                kind: Kind::Unit,
            };
        }
        10 | 28 if delayed || command.target == 10 => {
            if !imported.contains(&u64::from(first)) {
                return Err(format!("target:{}:template:{first}", command.target));
            }
            let search = if command.target == 10 {
                "nearby"
            } else {
                "random"
            };
            target = Party::Found {
                subject: format!("{origin}{search}-creature:{first}:{second}"),
                kind: Kind::Creature,
            };
        }
        11 => {
            unused(second)?;
            target = Party::Found {
                subject: format!("creature-guid:{}", source.script_creature_guid(first)?),
                kind: Kind::Creature,
            };
        }
        12 => {
            unused(second)?;
            target = Party::Found {
                subject: format!("instance-creature:{first}"),
                kind: Kind::Creature,
            };
        }
        13 | 29 if delayed || command.target == 13 => {
            if !source.world.object_types.contains_key(&first)
                && !source.world.gameobject_templates.contains(&first)
            {
                return Err(format!("target:{}:template:{first}", command.target));
            }
            let search = if command.target == 13 {
                "nearby"
            } else {
                "random"
            };
            target = Party::Found {
                subject: format!("{origin}{search}-gameobject:{first}:{second}"),
                kind: Kind::GameObject,
            };
        }
        14 => {
            unused(second)?;
            if !source.world.gameobject_spawns.contains_key(&first) {
                return Err(format!("target:14:spawn:{first}"));
            }
            target = Party::Found {
                subject: format!("gameobject-guid:{}", crate::world_import::go_guid(first)),
                kind: Kind::GameObject,
            };
        }
        15 => {
            unused(second)?;
            target = Party::Found {
                subject: format!("instance-gameobject:{first}"),
                kind: Kind::GameObject,
            };
        }
        22 | 23 if first > 0 => {
            let role = if command.target == 22 {
                "source"
            } else {
                "target"
            };
            unused(second)?;
            target = Party::Found {
                subject: format!("map-event-{role}:{first}"),
                kind: map_event_kind(command, Kind::Unit),
            };
        }
        24 if first > 0 && second > 0 => {
            if !imported.contains(&u64::from(second))
                && !source.world.object_types.contains_key(&second)
                && !source.world.gameobject_templates.contains(&second)
            {
                return Err(format!("target:24:template:{second}"));
            }
            target = Party::Found {
                subject: format!("map-event-extra-creature:{first}:{second}"),
                kind: map_event_kind(command, Kind::Creature),
            };
        }
        25..=27
            if first > 0
                && (delayed || command.target == 25 && matches!(command.kind, 15 | 26 | 35))
                && (command.target == 25 || actor.kind().is_unit()) =>
        {
            unused(second)?;
            let search = match command.target {
                25 => "nearest-player",
                26 => "nearest-hostile-player",
                _ => "nearest-friendly-player",
            };
            target = Party::Found {
                subject: format!("{origin}{search}:{first}"),
                kind: Kind::Character,
            };
        }
        other => return Err(format!("target:{other}")),
    }
    if command.flags & SWAP_FINAL != 0 {
        std::mem::swap(&mut actor, &mut target);
    }
    if command.flags & TARGET_SELF != 0 {
        target = actor.clone();
    }
    Ok((actor, target))
}

/// Direct EventAI has no participant pair on the wire. Keep the same object selector
/// as a delayed command, including when the final swap puts the object first.
pub(super) fn direct_object_command(
    source: &Source,
    imported: &HashSet<u64>,
    command: &Command,
) -> Result<String, String> {
    let (actor, target) = parties(source, imported, None, command)?;
    let compiling = Compiling {
        source,
        imported,
        command,
        actor: &actor,
        target: &target,
    };
    let instruction = compiling.object_command()?;
    if matches!(command.kind, 11 | 12) && command.longs[0] != 0 {
        // Only a button left in the final target slot follows a named door.
        if matches!(target, Party::Source(_)) {
            return Ok(format!("{instruction}:source"));
        }
        if command.target == 0 {
            return Ok(instruction);
        }
    }
    let selector = match (&actor, &target) {
        (a, b)
            if a == b && command.kind != 13 && matches!(a.kind(), Kind::GameObject | Kind::Any) =>
        {
            a.acts()
        }
        (Party::Source(_), other) | (other, Party::Source(_))
            if matches!(other.kind(), Kind::GameObject | Kind::Any) =>
        {
            other.acts()
        }
        _ => return Err(compiling.refused("participants")),
    };
    Ok(format!("{instruction}:{selector}"))
}

// Commands 41 and 76 consume the final source, even when it is an object.
pub(super) fn direct_object_source(
    source: &Source,
    imported: &HashSet<u64>,
    command: &Command,
) -> Result<String, String> {
    let (actor, _) = parties(source, imported, None, command)?;
    let action = if command.kind == 41 {
        "remove-object".to_owned()
    } else {
        source.summon_object(command)?
    };
    if matches!(actor, Party::Source(_)) {
        return Ok(action);
    }
    if !matches!(
        actor,
        Party::Target(_)
            | Party::Found {
                kind: Kind::Creature | Kind::GameObject,
                ..
            }
    ) {
        return Err(format!("command:{}:source-kind", command.kind));
    }
    Ok(format!("object-source:{}>{action}", actor.acts()))
}

pub(super) fn eventai_gameobject(
    source: &Source,
    imported: &HashSet<u64>,
    command: &Command,
) -> Result<String, String> {
    let (actor, target) = parties(source, imported, None, command)?;
    if matches!(command.kind, 2 | 4) && actor.kind() != Kind::GameObject {
        return Err(format!("command:{}:source-kind", command.kind));
    }
    let subject = match (&target, &actor) {
        (
            Party::Found {
                subject,
                kind: Kind::GameObject,
            },
            _,
        )
        | (
            _,
            Party::Found {
                subject,
                kind: Kind::GameObject,
            },
        ) => subject.as_str(),
        _ if command.target == 0
            && command.longs[0] != 0
            && matches!(command.kind, 9 | 81 | 82) =>
        {
            "source"
        }
        (Party::Target(Kind::Any), _) | (_, Party::Target(Kind::Any)) => "selected",
        _ => return Err(format!("command:{}:gameobject-target", command.kind)),
    };
    let action = gameobject_command(source, command)?;
    Ok(format!("gameobject:{subject}>{action}"))
}

fn gameobject_command(source: &Source, command: &Command) -> Result<String, String> {
    let [value, seconds, ..] = command.longs;
    if command.kind == 9 && value != 0 && source.world.fishing_holes.contains(&value) {
        return Err("command:9:fishing-hole".into());
    }
    // A pool point may be absent, already active, or on another map. Preserve
    // the command so its failure policy runs at the authored time.
    if let Some(guid) = source.world.pooled_gameobjects.get(&value) {
        match command.kind {
            9 => return Ok(format!("respawn-gameobject:{guid}:{}", seconds.max(5))),
            81 => return Ok(format!("despawn-go:{guid}:{seconds}")),
            _ => {}
        }
    }
    match command.kind {
        // Zero selects a participant at execution, not a static spawn.
        9 if value == 0 => Ok(format!("respawn-gameobject:0:{}", seconds.max(5))),
        9 if source.world.summoned_gameobjects.contains(&value) => Ok(format!(
            "respawn-gameobject:{}:{}",
            crate::world_import::go_guid(value),
            seconds.max(5)
        )),
        2 if value == 9 => Ok(format!("set-go-flags:{seconds}")),
        4 if value == 9 && command.longs[2] <= 2 => Ok(format!(
            "modify-go-flags:{seconds}:{}",
            ["toggle", "add", "remove"][command.longs[2] as usize]
        )),
        89 => command.custom_animation(),
        80 if value <= 2 => Ok(format!("set-go-state:{value}")),
        80 => Err("command:80:state".into()),
        81 if value == 0 => Ok(format!("despawn-go:0:{seconds}")),
        81 | 82 if value != 0 && source.world.gameobject_spawns.contains_key(&value) => {
            let guid = crate::world_import::go_guid(value);
            if command.kind == 81 {
                Ok(format!("despawn-go:{guid}:{seconds}"))
            } else {
                Ok(format!("load-gameobject:{guid}"))
            }
        }
        _ => Err(format!("command:{}:spawn", command.kind)),
    }
}

fn compile_script(
    source: &Source,
    imported: &HashSet<u64>,
    table: ScriptTable,
    id: u32,
    commands: &[Command],
) -> Result<Script, String> {
    if id == 0 || super::super::fixture_id(id) {
        return Err("script-id".into());
    }
    let compile = |pair| compile_with_roles(source, imported, table, id, commands, pair);
    // d9173eca Player::AddQuest, RewardQuest and OnGossipSelect keep the giver
    // first except for a GameObject option. Compile every caller of the same id.
    let (creature, greeting, option) = match table {
        ScriptTable::Gossip => {
            let gossip = &source.world.gossip;
            (
                gossip.creature.contains(&id),
                gossip.object_greetings.contains(&id),
                gossip.object_options.contains(&id),
            )
        }
        ScriptTable::QuestStart | ScriptTable::QuestEnd => {
            let quests = &source.world.quests;
            (
                quests.creature.contains(&(table, id)),
                quests.gameobject.contains(&(table, id)),
                false,
            )
        }
        // All three Thekal resurrection callers pass the fallen instance
        // creature as the target. The child swaps it into the actor slot.
        ScriptTable::Generic if id == 14509 => {
            return compile((Party::Source(Kind::Creature), Party::Target(Kind::Creature)))
        }
        _ => return compile(roles(table)),
    };
    let mut compiled = None;
    for (used, pair) in [
        (creature || !(greeting || option), roles(table)),
        (
            greeting,
            (
                Party::Source(Kind::GameObject),
                Party::Target(Kind::Character),
            ),
        ),
        (option, roles(ScriptTable::GameObject)),
    ] {
        if used {
            let script = compile(pair)?;
            if compiled
                .as_ref()
                .is_some_and(|prior: &Script| prior.steps != script.steps)
            {
                return Err("incompatible-participants".into());
            }
            compiled = Some(script);
        }
    }
    compiled.ok_or_else(|| "missing-participants".into())
}

fn compile_with_roles(
    source: &Source,
    imported: &HashSet<u64>,
    table: ScriptTable,
    id: u32,
    commands: &[Command],
    roles: (Party, Party),
) -> Result<Script, String> {
    let mut script = Script::default();
    let mut policy = None;
    for (order, command) in commands.iter().enumerate() {
        if command.kind == 74 && !source.spells.contains(&command.longs[0]) {
            continue;
        }
        let (actor, target) = parties(source, imported, Some((table, roles.clone())), command)?;
        let offset = command.delay.checked_mul(1000).ok_or("delay-overflow")?;
        let aborts = command.flags & ABORT_ON_FAILURE != 0;
        let header = |step_order| format!("{offset},{},{step_order}", command.priority);
        if policy != Some(aborts) {
            script.steps.push(format!(
                "{},source>source,failure-policy:{}",
                header(order * 2),
                if aborts { "abort" } else { "continue" }
            ));
            script.scheduled += usize::from(offset != 0);
            policy = Some(aborts);
        }
        // An inherited generic source may be a rune. Field 9 is GAMEOBJECT_FLAGS.
        let actor = if table == ScriptTable::Generic
            && matches!(command.kind, 2 | 4)
            && command.longs[0] == 9
            && matches!(actor, Party::Source(_))
        {
            Party::Source(Kind::GameObject)
        } else {
            actor
        };
        // A GUID-only command needs the map even when a swap left the actor empty.
        let pair = if command.kind == 23 && matches!(actor, Party::Target(_)) {
            format!("optional-selected>{}", target.is_acted_on())
        } else if command.kind == 92 && command.condition == 0 && matches!(actor, Party::Target(_))
        {
            // The zone command only needs the map and final target. A waypoint has no invoker.
            format!("source>{}", target.is_acted_on())
        } else if matches!(command.kind, 81 | 82 | 91)
            && command.longs[0] != 0
            && command.target == 0
            && command.condition == 0
        {
            "source>optional-selected".to_owned()
        } else {
            format!("{}>{}", actor.acts(), target.is_acted_on())
        };
        // vmangos `Map::ScriptsProcess` checks a command's condition on its final source and
        // target, and a failed condition fails the command; the guard shares the failure-policy
        // step's place.
        let condition = guard(source, command.condition)?;
        let guard = if command.flags & SKIP_MISSING_TARGETS != 0 {
            Some(format!("require-initial:{}", condition.unwrap_or(0)))
        } else {
            condition.map(|id| format!("skip-unless:{id}"))
        };
        if let Some(guard) = guard {
            script
                .steps
                .push(format!("{},{pair},{guard}", header(order * 2)));
            script.scheduled += usize::from(offset != 0);
        }
        let compiling = Compiling {
            source,
            imported,
            command,
            actor: &actor,
            target: &target,
        };
        let instruction = match (table, id, command.kind, command.longs, command.flags) {
            (ScriptTable::CreatureMovement, 7981502 | 147803, 78, [1, 0, 0, 0], SWAP_FINAL)
                if command.target == 11 =>
            {
                let [distance, _, _, angle] = command.position;
                format!("join-patrol:{distance}:{angle}")
            }
            (ScriptTable::CreatureMovement, 7981501 | 7981530 | 147894, 79, [0, 0, 0, 0], 0) => {
                "leave-patrol".into()
            }
            // SetData fields belong to the script's instance, not a global field namespace.
            (ScriptTable::CreatureMovement, 54127, 37, [0, 1, 0, 0], 0)
                if command.condition == 0 =>
            {
                "instance-start:larva".into()
            }
            (ScriptTable::GameObject, 32686, 37, [12, 1, 0, 0], 0) if command.condition == 502 => {
                "instance-start:aquanis".into()
            }
            (ScriptTable::Event, 8175, 37, [13, 1, 0, 0], 0) if command.condition == 0 => {
                "instance-start:tannin".into()
            }
            (ScriptTable::CreatureMovement, 384911 | 385012, 37, [1, 3, 0, 0], 0) => {
                source.encounter_command(id / 100, command)?
            }
            // instance_uldaman.cpp::SetData. These field numbers are map-local.
            (ScriptTable::Event, 2228, 37, [1, 1, 0, 0], 0) if command.target == 0 => {
                "notify-encounter:uldaman-stone-keepers:begin".into()
            }
            (ScriptTable::Event, 2268, 37, [2, 1, 0, 0], 0) if command.target == 0 => {
                "notify-encounter:uldaman-archaedas:begin".into()
            }
            (ScriptTable::Generic, 10000, 37, [5, 3, 0, 0], 0) => {
                source.encounter_command(10000, command)?
            }
            (ScriptTable::QuestEnd, 5122, 37, [7, 1, 0, 0], 0) if command.target == 0 => {
                "instance-encounter:aurius:1".into()
            }
            (ScriptTable::Gossip, 197000, 37, [9, 3, 0, 0], 0) if command.target == 0 => {
                "instance-encounter:ribbly:3".into()
            }
            (ScriptTable::Gossip, 560100, 37, [5, 3, 0, 0], 0) if command.target == 0 => {
                "instance-encounter:ironbark:3".into()
            }
            (ScriptTable::Gossip, 604500, 37, [6045, 0, 0, 0], 0) if command.target == 0 => {
                "instance-encounter:nefarius:0".into()
            }
            (ScriptTable::Gossip, 1947, 37, [3, 1, 0, 0], 0) => {
                source.encounter_command(9039, command)?
            }
            (ScriptTable::Gossip, 574000, 37, [6, 3, 0, 0], 0) if command.condition == 5740 => {
                source.encounter_command(14353, command)?
            }
            (ScriptTable::Generic, 14508, 37, [7, 4, 0, 0], 0) => {
                source.encounter_command(14509, command)?
            }
            (ScriptTable::Generic, 9232, 37, [1, 3, 0, 0], 0) => {
                source.encounter_command(3976, command)?
            }
            // Command 37 has no creature operand. The Scryer can be a GameObject,
            // and both Andorov and Emberseer write field 1 on different maps.
            (ScriptTable::Generic, _, 37, [field @ (1 | 8 | 15), state, 0, 0], 0)
                if command.target == 0 && command.target_params == [0; 2] =>
            {
                let name = match (id, field, state) {
                    (843600, 15, 2) | (843601, 15, 1) | (843611, 15, 3) => "darkreaver",
                    (850200, 8, 1) | (850201, 8, 3) | (850204, 8, 2) => "avatar",
                    (154710, 1, 1) | (153912, 1, 2) | (153411, 1, 3) => "andorov",
                    (48841, 1, 3) => "emberseer",
                    _ => return Err("command:37:parameters".into()),
                };
                format!("instance-encounter:{name}:{state}")
            }
            _ => compiling.instruction(&mut script)?,
        };
        source.collect_starts(command, &mut script.starts);
        script
            .steps
            .push(format!("{},{pair},{instruction}", header(order * 2 + 1)));
        script.scheduled += usize::from(offset != 0);
    }
    if script.steps.is_empty() {
        return Err("no-loadable-commands".into());
    }
    Ok(script)
}

/// The condition a command's step is guarded by; `None` when it always holds.
fn guard(source: &Source, condition: u32) -> Result<Option<u32>, String> {
    if source.predicates.get(&condition).and_then(Option::as_deref) == Some("always") {
        Ok(None)
    } else if source.evaluable.contains(&condition) {
        Ok(Some(condition))
    } else {
        Err(format!("condition:{condition}"))
    }
}

struct Compiling<'a> {
    source: &'a Source,
    imported: &'a HashSet<u64>,
    command: &'a Command,
    actor: &'a Party,
    target: &'a Party,
}

impl Compiling<'_> {
    fn refused(&self, why: &str) -> String {
        format!("command:{}:{why}", self.command.kind)
    }

    fn creature_acts(&self) -> Result<(), String> {
        if self.actor.kind() == Kind::Creature {
            Ok(())
        } else {
            Err(self.refused("source-kind"))
        }
    }

    fn unit_target(&self) -> Result<(), String> {
        if self.target.kind().is_unit() {
            Ok(())
        } else {
            Err(self.refused("target-kind"))
        }
    }

    fn imported_template(&self, entry: u32) -> Result<(), String> {
        if entry != 0
            && !super::super::fixture_id(entry)
            && self.imported.contains(&u64::from(entry))
        {
            Ok(())
        } else {
            Err(self.refused("template"))
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep the script opcode match exhaustive in one place"
    )]
    fn instruction(&self, script: &mut Script) -> Result<String, String> {
        let c = self.command;
        let source = self.source;
        let [a, b, d, e] = c.longs;
        let no_extra = d == 0 && e == 0;
        let instruction = match c.kind {
            0 => {
                // ScriptCommand_Talk passes ToUnit(target) to DoScriptText. A
                // GameObject (e.g. the cauldron in quest 584) becomes null.
                let (_, chat) = super::speech_mode(a).ok_or_else(|| self.refused("parameters"))?;
                let ids = source.speech_ids(c, &mut script.texts)?;
                Ok(if a == 0 {
                    format!("talk:{ids}")
                } else {
                    format!("talk-as:{chat}:{ids}")
                })
            }
            // The targeted rows use one animation and turn to the unit after two seconds.
            1 if c.ints[0] == 1 && b == 0 => {
                self.creature_acts()?;
                self.unit_target()?;
                script.scheduled += 2;
                Ok(format!("targeted-emote:{a}"))
            }
            1 if c.ints[0] == 0 => {
                let count = 1 + c.longs[1..].iter().take_while(|id| **id != 0).count();
                Ok(format!("emote:{}", joined(&c.longs[..count])))
            }
            3 => {
                let movement = c.move_to()?;
                Ok(if e & 1 != 0 {
                    format!("{movement}:forced")
                } else {
                    movement
                })
            }
            2 | 4 if a == 9 && self.actor.kind() == Kind::GameObject => {
                gameobject_command(source, c)
            }
            2 if a == 147 && b <= 3 && no_extra => {
                self.creature_acts()?;
                Ok(format!("set-npc-flags:{b}"))
            }
            4 if d <= 2 => {
                let (field, named) = match a {
                    46 => ("unit", super::SCRIPT_UNIT_FLAGS),
                    147 => (
                        "npc",
                        lyracore_shared::constants::npc_flags::SCRIPT_NPC_FLAGS,
                    ),
                    _ => return Err(self.refused("field")),
                };
                if b == 0 || b & !named != 0 {
                    return Err(self.refused("flags"));
                }
                Ok(format!(
                    "modify-{field}-flags:{b}:{}",
                    ["toggle", "add", "remove"][d as usize]
                ))
            }
            5 => source.interrupt_casts(c),
            6 => c.teleport(),
            7 if d <= 1 && e == 0 && source.quests.contains(&a) => {
                script.quests.insert(a);
                Ok(format!("creature-control:script-quest-event:{a}:{b}:{d}"))
            }
            8 if a != 0 && no_extra => {
                let kind = if b == 0 {
                    "kill-credit"
                } else {
                    "group-kill-credit"
                };
                Ok(format!("creature-control:{kind}:{a}"))
            }
            9 => gameobject_command(source, c),
            10 => self.summon(script),
            11..=13 | 87 => self.object_command(),
            14 if b == 0 && (a == 0 || source.spells.contains(&a)) => {
                Ok(format!("creature-control:remove-aura:{a}"))
            }
            15 if b & !CARRIED_CAST_FLAGS == 0 => {
                if !source.spells.contains(&a) {
                    return Err(self.refused("missing-spell"));
                }
                // ScriptCommand_CastSpell accepts SpellCaster objects. Naga Beam
                // and the Arathi Cannon both cast on the selected object itself.
                let object_visual = self.actor == self.target
                    && self.actor.kind() == Kind::GameObject
                    && matches!(a, 4170 | 19473)
                    && b == 0;
                let conjure = self.actor.kind() == Kind::Character
                    && self.target.kind() == Kind::GameObject
                    && lyracore_shared::eventai::is_object_conjure(a)
                    && b == 2;
                if !object_visual && !conjure {
                    self.unit_target()?;
                }
                Ok(format!(
                    "cast-options:{a}:{}:{}:{}:{}:{}",
                    u8::from(b & 2 != 0),
                    u8::from(b & 1 != 0),
                    u8::from(b & 32 != 0),
                    u8::from(b & 256 != 0),
                    u8::from(b & 4 != 0)
                ))
            }
            16 => Ok(format!("play-sound:{a}:{b}")),
            36 => source.meeting_stone(c),
            17 | 40 => source.item_command(c),
            53 | 57 | 58 => source.event_or_cooldown(c),
            18 if b == 0 && no_extra => Ok(format!("despawn-source:{a}")),
            18 if no_extra => Ok(format!("despawn-source:{a}:{b}")),
            19 => source.equipment(c),
            20 if b > 1 => Err(self.refused("datalong2-must-be-boolean")),
            20 if a == 2 => Ok(c.movement_waypoints()),
            20 if a == 15 => {
                self.unit_target()?;
                c.follow()
            }
            20 if matches!(a, 6 | 7 | 19) => c.targeted_motion(),
            20 if e == 0 => Ok(format!("push-idle:{}", c.idle_movement()?)),
            20 => Ok(format!("set-movement:{}:inherit", c.idle_movement()?)),
            21 if a <= 1 => Ok(format!("set-active:{a}")),
            // vmangos TemporaryFactionFlags: 1 restores at respawn, 2 when combat stops.
            22 if a == 0 => Ok("restore-faction".into()),
            22 if matches!(b, 4 | 5) && no_extra && source.factions.contains(&a) => {
                Ok(format!("faction-until-home:{a}"))
            }
            22 if b <= 3 && no_extra => {
                if !source.factions.contains(&a) {
                    return Err(self.refused("faction-template"));
                }
                Ok(format!(
                    "set-faction:{a}:{}",
                    if b & 2 == 0 {
                        "permanent"
                    } else {
                        "combat-stop-or-respawn"
                    }
                ))
            }
            23 | 24 => c
                .display_change(self.imported)
                .map(|(instruction, _)| instruction),
            25 if a <= 1 => Ok(format!("set-run:{a}")),
            26 => {
                self.unit_target()?;
                Ok("attack-start".into())
            }
            27 => {
                self.imported_template(a)?;
                Ok(format!("update-creature-template:{a}"))
            }
            28 if a <= 8 => Ok(format!("set-stand-state:{a}")),
            29 => {
                if a == 0 {
                    self.unit_target()?;
                }
                Ok(format!("creature-control:{}", c.modify_threat()?))
            }
            // vmangos eTerminateScriptOptions: 0 ends the script when no such creature is near.
            31 if a != 0 && d <= 1 && matches!(self.actor, Party::Source(_)) => {
                self.imported_template(a)?;
                Ok(format!(
                    "terminate-if-{}:nearby-creature:{a}:{b}",
                    if d == 0 { "missing" } else { "present" }
                ))
            }
            32 => source.terminate_condition(c),
            33 if c.longs == [0; 4] => Ok("evade:0".into()),
            35 if a == 0 => Ok("turn-to-target".into()),
            35 if a == 1 => Ok(format!("face-orientation:{}", c.position[3])),
            42 if a <= 1 => Ok(format!("creature-control:melee:{a}")),
            43 if a <= 1 => Ok(format!("creature-control:combat-movement:{a}")),
            44 if a < 32 && b <= 2 => Ok(match b {
                0 => format!("creature-control:phase:{a}"),
                1 => format!("creature-control:phase-inc:{a}"),
                _ => format!("creature-control:phase-inc:-{a}"),
            }),
            46 if a == b => Ok(format!("creature-control:{}", c.random_phase()?)),
            45 | 46 => c.random_phase(),
            47 if a <= 1 => Ok(format!(
                "creature-control:{}",
                source.flee(a != 0, &mut script.texts)?
            )),
            48 if c.longs == [100, 1, 0, 0] && self.actor == self.target => {
                Ok("creature-control:lethal-self-damage".into())
            }
            48 => Err(self.refused("requires-lethal-self-damage")),
            49 if a <= 1 => Ok(format!("creature-control:zone-combat:{a}")),
            50 => Ok(format!("creature-control:help:{}", c.help_radius()?)),
            51 if a <= 2 => Ok(format!("creature-control:sheath:{a}")),
            52 if b == 0 && a <= 1 => Ok(format!("creature-control:lethal-floor:{a}")),
            52 if b != 0 && a <= 100 && no_extra => Ok(format!("health-floor-percent:{a}")),
            37 | 38 => c.instance_write(),
            54 => Ok(format!("set-variable:{a}:{b}")),
            55 => source.creature_spells(c),
            56 => Ok(format!("creature-control:remove-guardians:{a}")),
            59 if a <= 2 => Ok(format!(
                "creature-control:react-state:{}",
                ["passive", "defensive", "aggressive"][a as usize]
            )),
            61..=66 | 69 => {
                let (instruction, callbacks) = source.map_event(c)?;
                script
                    .dependencies
                    .extend(script.map_events.charge(c.kind, a, callbacks));
                Ok(instruction)
            }
            78 | 79 | 91 => group_command(source, c),
            71 => Ok(format!("respawn-creature:{}", u8::from(a != 0))),
            70 if source.quests.contains(&a) => Ok(format!("creature-control:fail-quest:{a}")),
            83 => Ok("creature-control:talk-credit".into()),
            72 | 75 => {
                self.unit_target()?;
                Ok(if c.kind == 72 {
                    "assist-unit"
                } else {
                    "add-threat"
                }
                .into())
            }
            85 => Ok(format!("send-script-event:{a}:{b}")),
            // ScriptCommand_RemoveObject fails only this step for a player
            // (Demon Portal). Never redirect it to the used object.
            41 => Ok("remove-object".into()),
            73 => Ok("combat-stop".into()),
            74 => source.add_aura(c),
            76 => source.summon_object(c),
            89 => c.custom_animation(),
            34 | 67 => c.home_or_default_movement(),
            60 => c.start_waypoints(),
            80..=82 => gameobject_command(source, c),
            84 => source.set_gossip_menu(a),
            93 if a <= 1 => {
                if a == 1 {
                    self.unit_target()?;
                }
                Ok(format!("follow-escort:{a}"))
            }
            30 if a != 0 => Ok(format!("taxi-path:{a}")),
            77 if a <= 1 => Ok(format!("set-fly:{a}")),
            86 if a <= 1 => Ok(format!("set-pvp:{a}")),
            88 => Ok(format!("creature-control:{}", c.command_state()?)),
            68 | 90 | 92 => {
                let instruction = source.start_for_all(c, self.imported)?;
                script.dependencies.push(a);
                script.scheduled += 1;
                Ok(instruction)
            }
            39 => {
                let choices = choices(c)?;
                script.dependencies.extend(
                    choices
                        .iter()
                        .copied()
                        .filter(|id| *id != 0)
                        .collect::<BTreeSet<_>>(),
                );
                Ok(format!("start-choices:{}", joined(&choices)))
            }
            _ => Err(self.refused("parameters")),
        }?;
        match c.kind {
            // Object commands check their own participants. Termination accepts any source.
            9
            | 11..=13
            | 16
            | 17
            | 31
            | 32
            | 37
            | 38
            | 54
            | 61..=66
            | 68
            | 69
            | 76
            | 80..=82
            | 87
            | 89 => {}
            19 | 23 | 24 | 30 | 40 | 41 | 53 | 70 | 78 | 79 | 83 | 86 | 91 | 92 => {}
            26 if matches!(self.actor, Party::Target(Kind::Unit))
                || matches!(c.target, 22 | 23) => {}
            33 | 34 if self.target.kind() == Kind::Creature => {}
            20 if matches!(a, 6 | 7 | 19) && self.target.kind() == Kind::Creature => {}
            // vMaNGOS d9173eca ScriptCommand_StartScript passes both WorldObjects
            // unchanged, including the user and object of a GameObject script.
            39 => {}
            // A SEND_EVENT caster can be a creature. These commands check the
            // concrete source in the relay, just as Map::ScriptCommand_* does.
            3 | 18 | 25 if self.actor.kind() == Kind::Unit => {}
            4 if a == 147 && self.actor.kind() == Kind::Unit => {}
            20 if a == 2 && self.actor.kind() == Kind::Unit => {}
            26 if self.actor.kind() == Kind::Any => {}
            0 if self.actor.kind().is_unit() => {}
            0 | 2 | 4 | 15 if self.actor.kind() == Kind::GameObject => {}
            // QuestExplored and KillCredit resolve the player at execution. An
            // object greeting and an option can share a script with opposite roles.
            7 | 8 => {}
            // ScriptCommand_SummonCreature accepts any WorldObject.
            10 => {}
            // A creature or a Character can interrupt spells, grant credit, turn or stop combat.
            1 | 5 | 6 | 14 | 15 | 35 | 57 | 58 | 73 | 74 | 77 | 90
                if self.actor.kind().is_unit() => {}
            5 | 6 | 35 | 73 | 74 => return Err(self.refused("source-kind")),
            _ => self.creature_acts()?,
        }
        Ok(instruction)
    }

    fn object_command(&self) -> Result<String, String> {
        use lyracore_shared::constants::go_type;
        let c = self.command;
        let has_object = [self.target, self.actor]
            .iter()
            .any(|party| matches!(party.kind(), Kind::GameObject | Kind::Any));
        if matches!(c.kind, 11 | 12) {
            if c.longs[0] == 0 && !has_object {
                return Err(self.refused("door"));
            }
            return door_instruction(self.source, c);
        }
        if c.kind == 87 && c.target == 0 && has_object {
            return Ok("reset-door-or-button".into());
        }
        if c.kind == 13 && c.target == 0 && self.actor != self.target && has_object {
            return Ok("activate-object:use".into());
        }
        if matches!(c.target, 15 | 22..=24) && has_object {
            return match c.kind {
                13 if self.actor != self.target => Ok("activate-object:use".into()),
                87 => Ok("reset-door-or-button".into()),
                _ => Err(self.refused("participants")),
            };
        }
        let world = &self.source.world;
        let entry = match c.target {
            13 | 29 => Some(c.target_params[0]),
            14 => world.gameobject_spawns.get(&c.target_params[0]).copied(),
            _ => None,
        };
        let Some(&(kind, spell)) = entry.and_then(|entry| world.object_types.get(&entry)) else {
            return Err(self.refused("object"));
        };
        let (object, user) = if self.target.kind() == Kind::GameObject {
            (self.target, self.actor)
        } else {
            (self.actor, self.target)
        };
        if !matches!(
            object,
            Party::Found {
                kind: Kind::GameObject,
                ..
            }
        ) {
            return Err(self.refused("object"));
        }
        if c.kind == 87 && matches!(kind, go_type::DOOR | go_type::BUTTON) {
            return Ok("reset-door-or-button".into());
        }
        if c.kind == 13 && user.kind().is_unit() {
            if kind == go_type::TRAP && spell != 0 && !self.source.spells.contains(&spell) {
                return Err(self.refused("object-type"));
            }
            return Ok("activate-object:use".into());
        }
        Err(self.refused("participants"))
    }
}

impl Command {
    /// vmangos `Map::ScriptCommand_MoveTo`; docs/data-ingestion.md#script-tables has what is kept.
    pub(super) fn move_to(&self) -> Result<String, String> {
        const PATHFINDING: u32 = 0x1;
        const WALK: u32 = 0x2;
        const RUN: u32 = 0x4;
        const FORCE_DESTINATION: u32 = 0x40;
        let [coordinates, travel_ms, options, flags] = self.longs;
        let [point_id, unused @ ..] = self.ints;
        if coordinates > 3 {
            return Err("command:3:coordinates-type".into());
        }
        const FLY: u32 = 0x8;
        const PATH_MODIFIERS: u32 = FORCE_DESTINATION | 0x80 | 0x100;
        if options & !(PATHFINDING | WALK | RUN | FLY | PATH_MODIFIERS) != 0 {
            return Err("command:3:movement-options".into());
        }
        // SF_MOVETO_FORCED and SF_MOVETO_POINT_MOVEGEN.
        if flags & !3 != 0 || unused != [0; 3] {
            return Err("command:3:parameters".into());
        }
        let movement = if options & RUN != 0 {
            "run"
        } else if options & WALK != 0 {
            "walk"
        } else {
            "inherit"
        };
        let [x, y, z, o] = self.position;
        if !self.position.into_iter().all(f32::is_finite) {
            return Err("command:3:position".into());
        }
        let mode = match coordinates {
            1 => "offset:",
            2 if o < 0.0 => "toward:",
            2 => "around:",
            3 => "random:",
            _ => "",
        };
        let facing = if coordinates == 3 || o > 0.0 {
            o.to_string()
        } else {
            "none".into()
        };
        // '+' separates instructions in an EventAI rule. Route options
        // must stay inside the movement instruction in both wire formats.
        let mut route = if options & PATHFINDING != 0 {
            "path".to_owned()
        } else {
            "straight".to_owned()
        };
        if options & FLY != 0 {
            route.push_str(".fly");
        }
        if options & PATHFINDING != 0 {
            if options & FORCE_DESTINATION != 0 {
                route.push_str(".force");
            }
            if options & 0x80 != 0 {
                route.push_str(".gentle");
            }
            if options & 0x100 != 0 {
                route.push_str(".line");
            }
        }
        // MonsterMoveWithSpeed ignores dataint. Only MovePoint reports an arrival.
        let command = if flags & 2 != 0 {
            format!("move-inform:{}", point_id as u32)
        } else {
            "move".into()
        };
        Ok(format!(
            "{command}:{mode}{movement}:{x}:{y}:{z}:{facing}:{travel_ms}:{route}"
        ))
    }
}

impl Compiling<'_> {
    /// vmangos `Map::ScriptCommand_SummonCreature`.
    fn summon(&self, script: &mut Script) -> Result<String, String> {
        const SET_RUN: i32 = 0x1;
        const ACTIVE: i32 = 0x2;
        const UNIQUE: i32 = 0x4;
        const UNIQUE_TEMP: i32 = 0x8;
        const NULL_AI: i32 = 0x10;
        let c = self.command;
        let [entry, despawn_ms, unique_limit, unique_distance] = c.longs;
        let [flags, script_id, attack_target, despawn_type] = c.ints;
        self.imported_template(entry)?;
        // These NULL_AI templates have no EventAI rules to suppress.
        let null_ai = flags & NULL_AI != 0;
        if flags & !(SET_RUN | ACTIVE | UNIQUE | UNIQUE_TEMP | NULL_AI) != 0
            || null_ai && !matches!(entry, 5914 | 10936 | 15552)
        {
            return Err(self.refused("flags"));
        }
        let despawn = despawn_rule(despawn_type).ok_or_else(|| self.refused("despawn-type"))?;
        let attacks = match attack_target {
            -1 => 0,
            8 => 8,
            // vmangos `ToUnit` of a GameObject target leaves the summon no one to attack.
            0 if self.target.kind() == Kind::GameObject => 0,
            // Event targets can be absent or a spell focus. The relay attempts
            // AttackStart only when the final target resolves to a live unit.
            0 => 1,
            _ => return Err(self.refused("attack-target")),
        };
        let [x, y, z, o] = c.position;
        let limit = if flags & (UNIQUE | UNIQUE_TEMP) == 0 {
            0
        } else {
            unique_limit.max(1)
        };
        let script_id = u32::try_from(script_id).map_err(|_| self.refused("script"))?;
        if script_id != 0 {
            if super::super::fixture_id(script_id) {
                return Err(self.refused("script"));
            }
            script.dependencies.push(script_id);
        }
        Ok(format!(
            "summon:{entry}:{despawn_ms}:{}:{}:{x}:{y}:{z}:{o}:{despawn}:{limit}:{unique_distance}:{}:{}:{script_id}:{}{}",
            u8::from(flags & ACTIVE != 0),
            u8::from(flags & SET_RUN != 0),
            u8::from(flags & UNIQUE == 0),
            // vmangos IsRespawnableTempSummonType: these count the dead too.
            u8::from(matches!(despawn_type, 3 | 4 | 8)),
            if null_ai {0} else {attacks},
            if null_ai { ":null-ai" } else { "" },
        ))
    }
}

#[cfg(test)]
#[path = "u2_b_tests.rs"]
mod u2_b_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eventai::vmangos::tests::{event, source, step};

    fn spoken(source: &mut Source, id: u32) {
        source.broadcasts.insert(
            id,
            super::super::Broadcast {
                row: crate::load::Row::new(),
                supported: true,
            },
        );
    }

    fn start_from(source: &mut Source, table: ScriptTable, id: u32, commands: Vec<Command>) {
        source
            .delayed
            .entry(table.source_table())
            .or_default()
            .insert(id, commands);
        source.world.roots.insert((table, id));
    }

    fn steps_of(row: &str) -> &str {
        row.rsplit('@').next().unwrap()
    }

    fn compiled(source: &Source, commands: &[Command]) -> Result<Vec<String>, String> {
        compile_script(
            source,
            &HashSet::from([100, 101]),
            ScriptTable::QuestEnd,
            5,
            commands,
        )
        .map(|script| {
            script
                .steps
                .into_iter()
                .filter(|step| !step.contains("failure-policy"))
                .map(|step| step.splitn(4, ',').nth(3).unwrap().to_owned())
                .collect()
        })
    }

    #[test]
    fn bile_spewer_aggro_evade_and_death_drive_slaughter_square() {
        let mut src = source();
        src.spells.insert(16865);
        let entries = HashSet::from([10416, 10697]);
        for (kind, state, signal) in [(4, 4, "special"), (7, 2, "fail"), (6, 1, "begin")] {
            let mut commands = vec![step(37, [4, state, 0, 0])];
            if kind == 6 {
                let mut slime = step(15, [16865, 3, 0, 0]);
                slime.flags = 4;
                commands.push(slime);
            }
            src.scripts.insert(10, commands);
            let mut trigger = event([10, 0, 0]);
            trigger.entry = 10416;
            trigger.kind = kind;
            let (_, plan) = src
                .compile_event(&trigger, &entries, &Scripts::compile(&src, &entries))
                .unwrap();
            assert_eq!(
                plan.instructions[0],
                format!("notify-encounter:stratholme-ramstein:{signal}")
            );
            if kind == 6 {
                assert!(plan.instructions[1].contains("16865"));
            }
        }
    }

    #[test]
    fn crimson_gallant_group_deaths_keep_their_own_yells_and_undead_groups() {
        let mut src = source();
        script_conditions(&mut src,"(302,58,0,0,0,0,0),(54147,57,54147,0,0,0,0),(54231,57,54231,0,0,0,0),(52144,57,52144,0,0,0,0),(54148,-1,302,54147,0,0,0),(54232,-1,302,54231,0,0,0),(52145,-1,302,52144,0,0,0)");
        assert!(src.evaluable.contains(&52145));
        src.named_creatures.insert(52129, 10424);
        let entries = HashSet::from([10424, 10391]);
        for (condition, line, spawn) in [(54148, 6438, 52130), (54232, 6439, 52135)] {
            spoken(&mut src, line);
            src.world.creature_spawns.insert(spawn, 10391);
            let mut yell = aimed(0, [0; 4], (11, [52129, 0]), 2);
            yell.ints[0] = line as i32;
            src.scripts
                .insert(10, vec![yell, step(91, [spawn, 1, 0, 0])]);
            let mut trigger = event([10, 0, 0]);
            trigger.entry = 10424;
            trigger.kind = 6;
            trigger.condition = condition;
            let (rule, plan) = src
                .compile_event(&trigger, &entries, &Scripts::compile(&src, &entries))
                .unwrap();
            assert!(rule.contains(&format!("condition.{condition}")));
            assert!(plan.texts.contains(&line));
            assert!(plan.instructions[1].ends_with(&format!(
                "load-creature:{}:1",
                src.script_creature_guid(spawn).unwrap()
            )));
        }
    }

    #[test]
    fn rivendare_raise_dead_keeps_six_casts_and_both_lines() {
        let mut src = source();
        let mut commands = Vec::new();
        for id in 17475..=17480 {
            src.spells.insert(id);
            commands.push(step(15, [id, 2, 0, 0]));
        }
        for (line, delay) in [(6511, 0), (6512, 12)] {
            spoken(&mut src, line);
            let mut speech = step(0, [0; 4]);
            speech.ints[0] = line as i32;
            speech.delay = delay;
            commands.push(speech);
        }
        let script = compile_script(
            &src,
            &HashSet::from([10440, 11197]),
            ScriptTable::CreatureSpell,
            17473,
            &commands,
        )
        .unwrap();
        assert_eq!(script.texts, BTreeSet::from([6511, 6512]));
        for id in 17475..=17480 {
            assert!(script
                .steps
                .iter()
                .any(|step| step.contains(&id.to_string())));
        }
    }

    #[test]
    fn rivendare_wipe_fails_aurius_only_while_active_and_always_removes_guardians() {
        let mut src = source();
        script_conditions(&mut src, "(3756,34,7,1,0,0,0),(3758,34,5,3,0,0,0)");
        let mut aurius = step(37, [7, 2, 0, 0]);
        aurius.condition = 3756;
        src.scripts
            .insert(10, vec![aurius, step(37, [5, 2, 0, 0]), step(56, [0; 4])]);
        let entries = HashSet::from([10440, 10917]);
        let mut trigger = event([10, 0, 0]);
        trigger.entry = 10440;
        trigger.kind = 7;
        let (_, plan) = src
            .compile_event(&trigger, &entries, &Scripts::compile(&src, &entries))
            .unwrap();
        assert_eq!(plan.guards, [3756, 0, 0]);
        assert_eq!(
            plan.instructions,
            [
                "notify-encounter:stratholme-aurius:fail",
                "notify-encounter:stratholme-baron:fail",
                "remove-guardians:0"
            ]
        );
        trigger.entry = 10917;
        trigger.kind = 1;
        trigger.condition = 3758;
        trigger.inverse_phases = 3;
        src.scripts.insert(10, vec![step(4, [147, 3, 0, 0])]);
        let (rule, plan) = src
            .compile_event(&trigger, &entries, &Scripts::compile(&src, &entries))
            .unwrap();
        assert!(rule.contains("condition.3758"));
        assert_eq!(plan.instructions, ["npc-flags:3:toggle"]);
    }

    #[test]
    fn kirtonos_intro_keeps_both_protection_flags_and_the_emote() {
        let mut src = source();
        spoken(&mut src, 5788);
        let mut line = step(0, [0; 4]);
        line.ints[0] = 5788;
        src.scripts.insert(
            10,
            vec![step(4, [46, 33554434, 1, 0]), line, step(59, [0; 4])],
        );
        let entries = HashSet::from([10506]);
        let mut trigger = event([10, 0, 0]);
        trigger.entry = 10506;
        trigger.kind = 11;
        let (_, plan) = src
            .compile_event(&trigger, &entries, &Scripts::compile(&src, &entries))
            .unwrap();
        assert_eq!(plan.instructions[0], "modify-unit-flags:33554434:add");
        assert!(plan.texts.contains(&5788));
        assert_eq!(plan.instructions.len(), 3);
    }

    #[test]
    fn kirtonos_pulses_on_aggro_then_alternates_both_transform_relays() {
        let mut src = source();
        script_conditions(&mut src, "(1970,1,16467,0,0,0,0),(1971,1,16467,0,0,0,1)");
        src.spells.insert(16467);
        src.items.insert(11365);
        let entries = HashSet::from([10506]);
        let pulse = aimed(49, [1, 0, 0, 0], (1, [0; 2]), 0);
        src.scripts.insert(10, vec![pulse]);
        let mut trigger = event([10, 0, 0]);
        trigger.entry = 10506;
        let (_, plan) = src
            .compile_event(&trigger, &entries, &Scripts::compile(&src, &entries))
            .unwrap();
        assert!(plan.instructions[0].ends_with("zone-combat"));
        let mut starts = Vec::new();
        for (id, condition, kind, weapon) in [(1050604, 1971, 15, 11365), (1050605, 1970, 14, 0)] {
            let mut start = launch_script(id);
            start.flags = 4;
            start.condition = condition;
            starts.push(start);
            let mut equip = step(19, [0; 4]);
            equip.ints[0] = weapon;
            start_from(
                &mut src,
                ScriptTable::Generic,
                id,
                vec![step(kind, [16467, 0, 0, 0]), equip],
            );
        }
        src.scripts.insert(10, starts);
        trigger.kind = 0;
        trigger.flags = 1;
        trigger.params = [16000, 18000, 22000, 22000];
        let (_, plan) = src
            .compile_event(&trigger, &entries, &Scripts::compile(&src, &entries))
            .unwrap();
        assert_eq!(plan.guards, [1971, 1970]);
        assert_eq!(plan.relays.len(), 2);
    }

    #[test]
    fn spirit_of_the_damned_keeps_the_guard_and_abort_on_scourge_strike() {
        let mut src = source();
        script_conditions(&mut src, "(12398,28,1,0,0,0,1)");
        src.spells.insert(28265);
        let mut strike = step(15, [28265, 6, 0, 0]);
        strike.flags = 8;
        strike.condition = 12398;
        src.scripts.insert(10, vec![strike]);
        let mut trigger = event([10, 0, 0]);
        trigger.entry = 16379;
        trigger.kind = 9;
        trigger.flags = 13;
        trigger.params = [0, 30, 5000, 10000];
        let entries = HashSet::from([16379]);
        let (_, plan) = src
            .compile_event(&trigger, &entries, &Scripts::compile(&src, &entries))
            .unwrap();
        assert_eq!(plan.guards, [12398]);
        assert_eq!(plan.aborts, [0]);
        assert!(plan.instructions[0].contains("28265"));
    }

    #[test]
    fn delayed_flee_requires_a_creature_and_the_flee_emote() {
        let mut source = source();
        let mut flee = step(47, [0; 4]);
        flee.delay = 2;
        assert!(compiled(&source, std::slice::from_ref(&flee)).is_err());
        spoken(&mut source, 1150);
        let script = compile_script(
            &source,
            &HashSet::new(),
            ScriptTable::QuestEnd,
            5,
            std::slice::from_ref(&flee),
        )
        .unwrap();
        assert!(script.steps[1].starts_with("2000,"));
        assert!(script.steps[1].ends_with(",creature-control:flee:1150"));
        assert_eq!(script.texts, BTreeSet::from([1150]));
        assert!(compiled_for(&source, ScriptTable::GameObject, flee.clone()).is_err());
        flee.longs[0] = 1;
        assert!(compiled(&source, &[flee])
            .unwrap()
            .last()
            .unwrap()
            .ends_with("creature-control:seek-assistance:1150"));
    }

    #[test]
    fn jarven_and_the_altars_change_only_the_selected_objects_flags() {
        let mut source = source();
        for (entry, radius, kind, mask, mode, wire) in [
            (270, 10, 4, 16, 1, "modify-go-flags:16:add"),
            (270, 10, 4, 16, 2, "modify-go-flags:16:remove"),
            (103016, 150, 4, 16, 2, "modify-go-flags:16:remove"),
            (177404, 30, 2, 0, 0, "set-go-flags:0"),
        ] {
            source.world.object_types.insert(entry, (5, 0));
            let command = aimed(kind, [9, mask, mode, 0], (13, [entry, radius]), SWAP_FINAL);
            let subject = format!("nearby-gameobject:{entry}:{radius}");
            assert_eq!(
                source
                    .compile_command(&command, &mut Default::default(), &HashSet::new())
                    .unwrap(),
                format!("gameobject:{subject}>{wire}")
            );
            assert_eq!(
                compiled(&source, &[command]).unwrap(),
                [format!("{subject}>source,{wire}")]
            );
        }
    }

    #[test]
    fn regthar_respawns_each_smoke_emitter_for_sixty_seconds() {
        let mut source = source();
        for spawn in 56100..=56109 {
            let cmd = step(9, [spawn, 60, 0, 0]);
            let event =
                |s: &Source| s.compile_command(&cmd, &mut Default::default(), &HashSet::new());
            assert!(event(&source).is_err());
            source.world.summoned_gameobjects.insert(spawn);
            let guid = crate::world_import::go_guid(spawn);
            assert_eq!(
                event(&source).unwrap(),
                format!("gameobject:source>respawn-gameobject:{guid}:60")
            );
        }
    }

    #[test]
    fn thekal_can_clear_all_auras_without_a_spell_zero_template() {
        let source = source();
        let result = compiled_for(&source, ScriptTable::Generic, step(14, [0; 4])).unwrap();
        assert!(result.ends_with(",creature-control:remove-aura:0"));
        assert!(compiled(&source, &[step(14, [987654, 0, 0, 0])]).is_err());
    }

    #[test]
    fn object_removal_preserves_the_final_source_even_for_a_player() {
        let mut source = source();
        source.world.gameobject_spawns.insert(700, 180);
        let mut remove = step(41, [0; 4]);
        assert!(
            compiled_for(&source, ScriptTable::GameObject, remove.clone())
                .unwrap()
                .ends_with("source>optional-selected,remove-object")
        );
        remove.flags = SWAP_INITIAL;
        assert!(
            compiled_for(&source, ScriptTable::GameObject, remove.clone())
                .unwrap()
                .ends_with("selected>source,remove-object")
        );
        remove.flags = SWAP_FINAL | TARGET_SELF;
        remove.target = 14;
        remove.target_params = [700, 0];
        let named = compiled_for(&source, ScriptTable::QuestEnd, remove).unwrap();
        assert!(named.ends_with(",remove-object"));
        assert!(named.contains(&crate::world_import::go_guid(700).to_string()));
    }

    #[test]
    fn script_event_delivery_keeps_swapped_receivers_and_zero_ids() {
        let source = source();
        let direct = step(85, [0, 7166, 0, 0]);
        assert_eq!(
            source
                .compile_command(&direct, &mut Default::default(), &HashSet::new())
                .unwrap(),
            "send-script-event:0:7166:provided"
        );
        assert_eq!(
            compiled_for(&source, ScriptTable::Gossip, direct).unwrap(),
            "source>optional-selected,send-script-event:0:7166"
        );
        let mut command = step(85, [7157, 7157, 0, 0]);
        command.target = 10;
        command.target_params = [7157, 10];
        command.flags = 18;
        assert_eq!(
            source
                .compile_command(&command, &mut Default::default(), &HashSet::from([7157]))
                .unwrap(),
            "send-nearby-event:7157:10:7157:7157"
        );
        assert!(source
            .compile_command(&command, &mut Default::default(), &HashSet::new())
            .is_err());
        assert!(compiled_for(&source, ScriptTable::Gossip, step(85, [0; 4]))
            .unwrap()
            .ends_with("send-script-event:0:0"));
    }

    #[test]
    fn both_compilers_keep_the_land_mine_stun_and_thekal_recovery() {
        let source = source();
        for (mode, action) in [(1, "add"), (2, "remove")] {
            let command = step(4, [46, 262144, mode, 0]);
            let wire = format!("modify-unit-flags:262144:{action}");
            assert_eq!(
                source
                    .compile_command(&command, &mut Default::default(), &HashSet::new())
                    .unwrap(),
                wire
            );
            assert!(compiled(&source, &[command]).unwrap()[0].ends_with(&wire));
        }
    }

    #[test]
    fn both_compilers_keep_saved_variable_zeroes_and_unsigned_values() {
        let source = source();
        for (index, value) in [(0, 0), (30011, 6), (1, u32::MAX)] {
            let mut command = step(54, [index, value, 0, 0]);
            let direct = source
                .compile_command(&command, &mut Default::default(), &HashSet::new())
                .unwrap();
            assert_eq!(direct, format!("set-variable:{index}:{value}"));
            command.flags = SWAP_FINAL;
            assert_eq!(
                compiled(&source, &[command]).unwrap(),
                [format!("selected>source,{direct}")]
            );
        }
    }

    #[test]
    fn delayed_phase_choices_preserve_zero_slots_and_inclusive_ranges() {
        let source = source();
        for (kind, args, instruction) in [
            (45, [0, 0, 0, 0], "phase-random:0.0"),
            (45, [1, 2, 0, 4], "phase-random:1.2.0.4"),
            (46, [7, 9, 0, 0], "phase-range:7:9"),
            (46, [7, 7, 0, 0], "creature-control:phase:7"),
        ] {
            assert_eq!(
                compiled(&source, &[step(kind, args)]).unwrap(),
                [format!("source>optional-selected,{instruction}")]
            );
        }
        assert!(compiled(&source, &[step(45, [0, 32, 0, 0])]).is_err());
        assert!(compiled(&source, &[step(46, [2, 1, 0, 0])]).is_err());
    }

    #[test]
    fn both_compilers_keep_object_seconds_coordinates_and_animation_targets() {
        let source = placed();
        let event =
            |c: &Command| source.compile_command(c, &mut Default::default(), &HashSet::new());
        let mut summon = step(76, [180, 300, 0, 0]);
        summon.position = [0.0, -7.5, 0.0, 1.25];
        let wire = "summon-object:180:300:0:-7.5:0:1.25";
        assert_eq!(event(&summon).unwrap(), wire);
        assert_eq!(
            compiled(&source, std::slice::from_ref(&summon)).unwrap(),
            [format!("source>optional-selected,{wire}")]
        );
        summon.longs[0] = 181;
        assert!(event(&summon).is_err());
        assert!(compiled(&source, &[summon]).is_err());

        let guid = crate::world_import::go_guid(700);
        for flags in [0, SWAP_FINAL] {
            let nearby = aimed(89, [2, 0, 0, 0], (13, [180, 10]), flags);
            assert_eq!(
                event(&nearby).unwrap(),
                "gameobject:nearby-gameobject:180:10>custom-anim:2"
            );
            let anim = aimed(89, [2, 0, 0, 0], (14, [700, 0]), flags);
            assert_eq!(event(&anim).unwrap(), format!("custom-anim:2:{guid}"));
            let pair = if flags == 0 {
                format!("source>gameobject-guid:{guid}")
            } else {
                format!("gameobject-guid:{guid}>source")
            };
            assert_eq!(
                compiled(&source, &[anim]).unwrap(),
                [format!("{pair},custom-anim:2")]
            );
        }
        let invalid = aimed(89, [4, 0, 0, 0], (14, [700, 0]), 0);
        assert!(event(&invalid).is_err());
        assert!(compiled(&source, &[invalid]).is_err());
    }

    #[test]
    fn both_compilers_keep_the_map_event_operands_and_final_participants() {
        let mut source = source();
        source.evaluable.insert(42);
        for (kind, data, params, expected) in [
            (61, [0, 200, 0, 0], [42, 7, 0, 8], "61:0:200:0:0:42:7:0:8"),
            (62, [4400, 1, 0, 0], [0; 4], "62:4400:1:0:0:0:0:0:0"),
            (63, [452, 0, 0, 0], [0, 7, 42, 8], "63:452:0:0:0:0:7:42:8"),
            (64, [452, 42, 2, 0], [0; 4], "64:452:42:2:0:0:0:0:0"),
            (65, [4021, 0, 1, 1], [0; 4], "65:4021:0:1:1:0:0:0:0"),
            (66, [4400, 1, 1, 0], [0; 4], "66:4400:1:1:0:0:0:0:0"),
            (69, [590, 0, 0, 0], [0, -1, -1, 8], "69:590:0:0:0:0:-1:-1:8"),
        ] {
            let mut command = step(kind, data);
            command.ints = params;
            command.target = 1;
            let direct = source
                .compile_command(&command, &mut Default::default(), &HashSet::new())
                .unwrap();
            assert_eq!(direct, format!("map-event:{expected}:opponent"));
            command.target = 0;
            command.flags = SWAP_FINAL;
            assert_eq!(
                compiled(&source, &[command]).unwrap(),
                [format!("selected>source,map-event:{expected}")]
            );
        }
    }

    #[test]
    fn direct_map_commands_keep_the_final_extra_creature_and_guard() {
        let mut source = source();
        source.evaluable.insert(42);
        let mut add = aimed(63, [5944, 0, 0, 0], (24, [5944, 1840]), SWAP_FINAL);
        add.condition = 42;
        source.scripts.insert(10, vec![add]);
        let imported = HashSet::from([100, 1840]);
        let scripts = Scripts::compile(&source, &imported);
        let (_, compiled) = source
            .compile_event(&event([10, 0, 0]), &imported, &scripts)
            .unwrap();
        assert_eq!(compiled.guards, [42]);
        assert_eq!(
            compiled.instructions,
            ["map-event:63:5944:0:0:0:0:0:0:0:source.map-event-extra-creature.5944.1840"]
        );
    }

    pub(super) fn script_conditions(source: &mut Source, rows: &str) {
        let db = crate::world_source::fixture_sql(&format!(
            "CREATE TABLE conditions (condition_entry INTEGER PRIMARY KEY, type INTEGER,
             value1 INTEGER, value2 INTEGER, value3 INTEGER, value4 INTEGER, flags INTEGER);
             INSERT INTO conditions VALUES {rows};"
        ));
        (source.predicates, source.evaluable) = super::super::predicates(&db).unwrap();
    }

    pub(super) fn launch_script(id: u32) -> Command {
        let mut start = step(39, [id, 0, 0, 0]);
        start.ints[0] = 100;
        start
    }

    #[test]
    fn zaricotl_switches_faction_until_respawn_on_player_kill() {
        let mut source = source();
        spoken(&mut source, 907);
        source.scripts.insert(
            293101,
            vec![
                Command {
                    ints: [907, 0, 0, 0],
                    ..step(0, [0; 4])
                },
                step(22, [15, 1, 0, 0]),
            ],
        );
        let entries = HashSet::from([2931]);
        let scripts = Scripts::compile(&source, &entries);
        let mut kill = event([293101, 0, 0]);
        kill.entry = 2931;
        kill.kind = 5;
        kill.params = [0, 0, 1, 0];
        let (rule, result) = source.compile_event(&kill, &entries, &scripts).unwrap();
        assert!(rule.contains(",kill:1,"));
        assert_eq!(result.texts, BTreeSet::from([907]));
        assert_eq!(result.instructions[1], "faction:15");
        source.scripts.get_mut(&293101).unwrap()[1].longs[1] = 2;
        assert!(source.compile_event(&kill, &entries, &scripts).is_err());
    }

    #[test]
    fn ataeric_and_the_taskmaster_keep_their_guarded_retreats() {
        let mut source = source();
        script_conditions(&mut source, "(2428,38,8,2,0,0,0),(20792,1,20792,1,0,0,0)");
        let entries = HashSet::from([2120, 4417]);
        source.delayed.entry("generic_scripts").or_default().insert(
            2,
            vec![Command {
                delay: 3,
                ..step(20, [0; 4])
            }],
        );
        let scripts = Scripts::compile(&source, &entries);
        for (id, kind, params, condition) in [
            (212002, 24, [512, 1, 15000, 15000], 2428),
            (212003, 9, [0, 5, 5000, 5000], 20792),
        ] {
            let mut retreat = step(20, [19, 0, 20, 0]);
            retreat.position[0] = 15.;
            retreat.condition = condition;
            source.scripts.insert(id, vec![retreat]);
            let mut trigger = event([id, 0, 0]);
            trigger.entry = 2120;
            trigger.kind = kind;
            trigger.flags = 1;
            trigger.inverse_phases = if kind == 9 { 2 } else { 0 };
            trigger.params = params;
            let (_, result) = source.compile_event(&trigger, &entries, &scripts).unwrap();
            assert_eq!(result.guards, [condition]);
            assert_eq!(result.instructions, ["distance-from-target:15:20"]);
        }
        let mut retreat = step(3, [2, 2500, 5, 2]);
        retreat.position[0] = 20.;
        retreat.condition = 2428;
        let mut idle = launch_script(2);
        idle.condition = 2428;
        source.scripts.insert(441701, vec![retreat, idle]);
        let mut timer = event([441701, 0, 0]);
        timer.entry = 4417;
        timer.kind = 0;
        timer.flags = 1;
        timer.params = [15000, 20000, 15000, 20000];
        let (_, result) = source.compile_event(&timer, &entries, &scripts).unwrap();
        assert_eq!(result.guards, [2428, 2428]);
        assert!(result.instructions[0].ends_with("around:run:20:0:0:none:2500:path"));
        assert!(result.relays.contains(&2));
    }

    #[test]
    fn son_of_flame_summons_only_an_unreachable_victim() {
        let mut source = source();
        script_conditions(&mut source, "(84,13,0,0,0,0,0)");
        source.spells.insert(21727);
        let mut cast = aimed(15, [21727, 0, 0, 0], (1, [0; 2]), ABORT_ON_FAILURE);
        cast.condition = 84;
        source.scripts.insert(1214301, vec![cast]);
        let entries = HashSet::from([12143]);
        let scripts = Scripts::compile(&source, &entries);
        let mut range = event([1214301, 0, 0]);
        range.entry = 12143;
        range.kind = 9;
        range.params = [15, 100, 5000, 5000];
        range.flags = 13;
        let (_, result) = source.compile_event(&range, &entries, &scripts).unwrap();
        assert_eq!(result.guards, [84]);
        assert_eq!(result.aborts, [0]);
        assert!(result.instructions[0].starts_with("cast:21727:opponent:"));
    }

    #[test]
    fn gil_checks_for_the_nearby_creature_before_both_speech_timers() {
        let mut source = source();
        script_conditions(&mut source, "(3504,20,1307,20,0,0,3)");
        let entries = HashSet::from([3504, 1307]);
        let scripts = Scripts::compile(&source, &entries);
        for (id, start, ints) in [
            (350401, 0, [1092, 1099, 1098, 1093]),
            (350402, 60000, [1100, 1094, 1097, 1095]),
        ] {
            for text in ints {
                spoken(&mut source, text as u32);
            }
            source.scripts.insert(
                id,
                vec![Command {
                    ints,
                    ..step(0, [0; 4])
                }],
            );
            let mut timer = event([id, 0, 0]);
            timer.entry = 3504;
            timer.condition = 3504;
            timer.kind = 1;
            timer.flags = 1;
            timer.params = [start, start, 180000, 180000];
            let (rule, result) = source.compile_event(&timer, &entries, &scripts).unwrap();
            assert!(rule.contains("condition.3504"));
            assert_eq!(result.texts.len(), 4);
        }
    }

    #[test]
    fn pyrewood_councilmen_guard_the_quest_completion_relay_on_death() {
        let mut source = source();
        script_conditions(
            &mut source,
            "(121,46,0,0,0,0,1),(45201,36,452,0,0,0,0),
            (45202,47,452,121,0,0,0),(45203,-1,45201,45202,0,0,0)",
        );
        source.quests.insert(452);
        source.factions.insert(68);
        spoken(&mut source, 545);
        let say = Command {
            delay: 2,
            ints: [545, 0, 0, 0],
            ..step(0, [0; 4])
        };
        source.delayed.entry("generic_scripts").or_default().insert(
            45204,
            vec![
                step(22, [68, 0, 0, 0]),
                Command {
                    delay: 2,
                    ..step(4, [147, 2, 1, 0])
                },
                Command {
                    delay: 2,
                    ..step(7, [452, 60, 1, 0])
                },
                say,
            ],
        );
        let entries = HashSet::from([2065, 2067]);
        let scripts = Scripts::compile(&source, &entries);
        for entry in [2065, 2067] {
            let id = entry * 100 + 1;
            let mut launch = launch_script(45204);
            launch.condition = 45203;
            source.scripts.insert(id, vec![launch]);
            let mut death = event([id, 0, 0]);
            death.entry = entry;
            death.kind = 6;
            let (_, result) = source.compile_event(&death, &entries, &scripts).unwrap();
            assert_eq!(result.guards, [45203]);
            assert!(result.relays.contains(&45204));
            assert!(scripts.definitions[&45204].quests.contains(&452));
        }
    }

    #[test]
    fn midsummer_guards_the_bonfire_despawn_and_all_six_capital_trap_relays() {
        let mut source = source();
        script_conditions(
            &mut source,
            "(308,12,1,0,0,0,0),(309,12,1,0,0,0,1),
        (201,4,1519,0,0,0,0),(207,4,1497,0,0,0,0),(202,4,1638,0,0,0,0),
        (199,4,1537,0,0,0,0),(204,4,1637,0,0,0,0),(991,33,1,0,0,0,0),
        (1520,-1,201,308,0,0,0),(1498,-1,207,308,0,0,0),(1639,-1,202,308,0,0,0),
        (1538,-1,199,308,0,0,0),(1640,-1,204,308,0,0,0),(1659,-1,308,991,0,0,0)",
        );
        let mut despawn = step(18, [0; 4]);
        despawn.flags = TARGET_SELF;
        despawn.condition = 309;
        source.scripts.insert(1659203, vec![despawn]);
        source.spells.insert(29235);
        source
            .world
            .object_types
            .insert(181431, (lyracore_shared::constants::go_type::TRAP, 29235));
        source.world.gameobject_templates.insert(181431);
        let mut starts = Vec::new();
        for (id, condition, first, last) in [
            (9330, 1520, 36920, 36947),
            (9326, 1498, 36962, 36987),
            (9325, 1639, 36988, 37005),
            (9331, 1538, 36948, 36961),
            (9324, 1640, 37006, 37033),
            (9332, 1659, 37034, 37064),
        ] {
            let mut start = launch_script(id);
            start.condition = condition;
            starts.push(start);
            let traps = (first..=last)
                .map(|spawn| {
                    source.world.gameobject_spawns.insert(spawn, 181431);
                    aimed(13, [0; 4], (14, [spawn, 0]), 0)
                })
                .collect();
            start_from(&mut source, ScriptTable::Generic, id, traps);
        }
        start_from(&mut source, ScriptTable::QuestEnd, 9323, starts);
        let entries = HashSet::from([16592, 16817, 16818]);
        let scripts = Scripts::compile(&source, &entries);
        let mut idle = event([1659203, 0, 0]);
        idle.entry = 16592;
        idle.kind = 1;
        idle.condition = 309;
        idle.params = [0, 0, 12000, 12000];
        let (_, compiled) = source.compile_event(&idle, &entries, &scripts).unwrap();
        assert_eq!(compiled.guards, [309]);
        assert_eq!(compiled.instructions, ["pair:4:provided/force-despawn:0"]);
        let root = ScriptTable::QuestEnd.relay_id(9323).unwrap();
        assert_eq!(scripts.closure([root]).unwrap().len(), 7);
        let script = scripts.definitions[&root].encode(root);
        for condition in [1520, 1498, 1639, 1538, 1640, 1659] {
            assert!(script.contains(&format!("skip-unless:{condition}")));
        }
    }

    #[test]
    fn thalnos_keeps_the_scorn_event_guard_and_three_voiced_lines() {
        let mut source = source();
        script_conditions(&mut source, "(14693,12,17,0,0,0,0)");
        let entries = HashSet::from([4543, 14693]);
        let scripts = Scripts::compile(&source, &entries);
        let mut summon = step(10, [14693, 0, 0, 0]);
        summon.ints = [0, 0, -1, 7];
        summon.position = [1798.01, 1223.17, 18.274, 4.71161];
        summon.condition = 14693;
        source.scripts.insert(454301, vec![summon]);
        let mut death = event([454301, 0, 0]);
        death.entry = 4543;
        death.kind = 6;
        let (_, result) = source.compile_event(&death, &entries, &scripts).unwrap();
        assert_eq!(result.guards, [14693]);
        assert_eq!(result.instructions, ["summon:14693:1:self:with-corpse"]);
        for (id, kind, params, text, sound) in [
            (454302, 2, [50, 1, 0, 0], 6202, 5846),
            (454303, 5, [10000, 10000, 0, 0], 6203, 5845),
            (454304, 4, [0; 4], 6201, 5844),
        ] {
            spoken(&mut source, text);
            let say = Command {
                ints: [text as i32, 0, 0, 0],
                ..step(0, [0; 4])
            };
            source
                .scripts
                .insert(id, vec![say, step(16, [sound, 2, 0, 0])]);
            let mut trigger = event([id, 0, 0]);
            trigger.entry = 4543;
            trigger.kind = kind;
            trigger.flags = u32::from(kind == 5);
            trigger.params = params;
            let (_, result) = source.compile_event(&trigger, &entries, &scripts).unwrap();
            assert!(result.texts.contains(&text));
            assert_eq!(
                result.instructions[1],
                format!("play-sound:{sound}:2:provided")
            );
        }
    }

    #[test]
    fn grave_quests_keep_elizas_attack_the_forlorn_spirit_and_morgans_speech() {
        let mut source = source();
        for id in [110, 1014, 1015] {
            spoken(&mut source, id);
        }
        let mut eliza = step(10, [314, 3000000, 0, 0]);
        eliza.delay = 1;
        eliza.ints = [8, 314, -1, 1];
        eliza.position = [-10270., 53.9225, 41.8903, 6.15428];
        start_from(&mut source, ScriptTable::QuestEnd, 254, vec![eliza]);
        let mut say = step(0, [0; 4]);
        say.ints[0] = 110;
        source.delayed.entry("generic_scripts").or_default().insert(
            314,
            vec![
                say,
                Command {
                    delay: 4,
                    ..step(4, [46, 256, 2, 0])
                },
                Command {
                    delay: 4,
                    priority: 1,
                    ..step(26, [0; 4])
                },
            ],
        );
        for (table, quest, unique) in [
            (ScriptTable::QuestEnd, 67, 0),
            (ScriptTable::QuestStart, 74, 4),
        ] {
            let mut spirit = step(10, [2044, 300000, 0, 0]);
            spirit.delay = if quest == 67 { 0 } else { 2 };
            spirit.ints = [unique, 0, -1, 1];
            spirit.position = if quest == 67 {
                [-10953.3, 1568.47, 46.978, 3.392]
            } else {
                [-8842.9, 984.95, 98.704, 5.712]
            };
            let mut attack = aimed(26, [0; 4], (10, [2044, 30]), SWAP_INITIAL | SWAP_FINAL);
            attack.delay = if quest == 67 { 3 } else { 4 };
            start_from(&mut source, table, quest, vec![spirit, attack]);
        }
        let mut morgan = step(10, [3301, 20000, 0, 0]);
        morgan.ints = [0, 0, -1, 1];
        morgan.position = [-10238., 353.657, 50.951, 2.7];
        let mut response = vec![
            morgan,
            Command {
                delay: 2,
                ..aimed(1, [2, 0, 0, 0], (10, [3301, 10]), SWAP_FINAL)
            },
        ];
        for (delay, id) in [(4, 1014), (10, 1015)] {
            response.push(Command {
                delay,
                ints: [id, 0, 0, 0],
                ..aimed(0, [0; 4], (10, [3301, 10]), SWAP_FINAL)
            });
        }
        response.push(Command {
            delay: 14,
            ..aimed(28, [8, 0, 0, 0], (10, [3301, 5]), SWAP_FINAL)
        });
        start_from(&mut source, ScriptTable::QuestEnd, 231, response);
        let scripts = Scripts::compile(&source, &HashSet::from([314, 2044, 3301]));
        let roots = source
            .world
            .roots
            .iter()
            .map(|(table, id)| table.relay_id(*id).unwrap());
        let kept = scripts.closure(roots).unwrap();
        assert_eq!(kept.len(), 5);
        assert!(kept.contains(&314));
        for (table, quest) in [(ScriptTable::QuestEnd, 67), (ScriptTable::QuestStart, 74)] {
            let steps = &scripts.definitions[&table.relay_id(quest).unwrap()].steps;
            assert!(steps[2]
                .ends_with("selected-nearby-creature:2044:30>optional-selected,attack-start"));
        }
        let ghost = &scripts.definitions[&ScriptTable::QuestEnd.relay_id(231).unwrap()];
        assert_eq!(ghost.texts, BTreeSet::from([1014, 1015]));
        assert!(ghost.steps.last().unwrap().ends_with("set-stand-state:8"));
    }

    #[test]
    fn remote_detonate_selects_each_workers_line_and_sends_the_crew_home() {
        let mut source = source();
        script_conditions(
            &mut source,
            "(117,43,0,0,0,0,1),(3316,16,3988,0,0,0,0),
            (3317,16,3989,0,0,0,0),(3318,16,3991,0,0,0,0)",
        );
        source.world.object_types.insert(20899, (0, 0));
        let wagon = |kind, data, flags| aimed(kind, data, (13, [20899, 50]), flags);
        let mut detonate = vec![
            wagon(13, [0; 4], 10),
            aimed(41, [0; 4], (0, [0; 2]), SWAP_INITIAL),
        ];
        let mut lines = Vec::new();
        for (entry, condition, ints) in [
            (3988, 3316, [1568, 1571, 1572, 0]),
            (3989, 3317, [1570, 0, 0, 0]),
            (3991, 3318, [1569, 1573, 0, 0]),
        ] {
            detonate.push(Command {
                delay: 3,
                ..wagon(68, [20899, 2, entry, 100], 14)
            });
            for text in ints.into_iter().filter(|id| *id != 0) {
                spoken(&mut source, text as u32);
            }
            lines.push(Command {
                condition,
                ints,
                ..step(0, [0; 4])
            });
        }
        start_from(&mut source, ScriptTable::Event, 691, detonate);
        let mut approach = step(3, [2, 0, 5, 0]);
        approach.position[0] = 10.;
        approach.delay = 1;
        let mut chance = launch_script(20900);
        chance.delay = 5;
        chance.ints[0] = 20;
        let mut home = step(20, [7, 0, 0, 0]);
        home.flags = TARGET_SELF;
        home.condition = 117;
        home.delay = 25;
        source.delayed.insert(
            "generic_scripts",
            BTreeMap::from([
                (20899, vec![step(25, [1, 0, 0, 0]), approach, chance, home]),
                (20900, lines),
            ]),
        );
        let scripts = Scripts::compile(&source, &HashSet::from([3988, 3989, 3991]));
        let root = ScriptTable::Event.relay_id(691).unwrap();
        assert_eq!(
            scripts.closure([root]).unwrap(),
            BTreeSet::from([root, 20899, 20900])
        );
        assert_eq!(scripts.definitions[&20900].texts.len(), 6);
        let steps = &scripts.definitions[&20899].steps;
        assert!(steps.last().unwrap().ends_with("source>source,move-home"));
        assert!(steps.iter().any(|s| s.ends_with("skip-unless:117")));
    }

    #[test]
    fn miblons_bait_returns_him_home_before_reopening_gossip() {
        let mut source = source();
        let mut launch = launch_script(9467);
        launch.target = 10;
        launch.target_params = [9467, 50];
        launch.flags = SWAP_INITIAL | SWAP_FINAL;
        source.world.gameobject_spawns.insert(17428, 164729);
        let door = Command {
            delay: 5,
            ..step(81, [17428, 180, 0, 0])
        };
        start_from(&mut source, ScriptTable::Event, 3718, vec![launch, door]);
        let mut approach = step(3, [2, 0, 5, 0]);
        approach.position[0] = 3.;
        approach.delay = 4;
        let mut commands = vec![
            step(4, [147, 1, 2, 0]),
            Command {
                delay: 2,
                ..step(35, [0; 4])
            },
            Command {
                delay: 3,
                ..step(25, [1, 0, 0, 0])
            },
            approach,
        ];
        for (delay, chat, id) in [(2, 2, 4836), (7, 2, 4768), (10, 0, 4766), (13, 0, 4771)] {
            spoken(&mut source, id);
            commands.push(Command {
                delay,
                ints: [id as i32, 0, 0, 0],
                ..step(0, [chat, 0, 0, 0])
            });
        }
        commands.push(Command {
            delay: 18,
            ..step(20, [7, 0, 0, 0])
        });
        commands.push(Command {
            delay: 20,
            ..step(4, [147, 1, 1, 0])
        });
        commands.sort_by_key(|c| c.delay);
        source
            .delayed
            .entry("generic_scripts")
            .or_default()
            .insert(9467, commands);
        let scripts = Scripts::compile(&source, &HashSet::from([9467]));
        let root = ScriptTable::Event.relay_id(3718).unwrap();
        assert!(scripts.closure([root]).unwrap().contains(&9467));
        let child = &scripts.definitions[&9467];
        assert_eq!(child.texts.len(), 4);
        assert_eq!(
            child.steps[9],
            "18000,0,17,source>optional-selected,move-home"
        );
        assert!(child.steps[10].ends_with("modify-npc-flags:1:add"));
    }

    #[test]
    fn the_binding_registers_the_summoned_felhunter_before_turning_hostile() {
        let mut source = source();
        script_conditions(&mut source, "(121,46,0,0,0,0,1)");
        source.factions.insert(14);
        let mut summon = step(10, [6268, 120000, 0, 0]);
        summon.position = [-768.601, -3721.96, 42.4778, 2.79253];
        summon.ints = [0, 17952, -1, 1];
        start_from(&mut source, ScriptTable::Event, 1449, vec![summon]);
        let mut add = step(63, [1795, 0, 0, 0]);
        add.ints = [121, 0, 0, 3];
        let mut hostile = step(22, [14, 0, 0, 0]);
        hostile.delay = 2;
        source.delayed.insert(
            "generic_scripts",
            BTreeMap::from([(17952, vec![add, hostile]), (3, vec![step(18, [0; 4])])]),
        );
        let scripts = Scripts::compile(&source, &HashSet::from([6268]));
        let root = ScriptTable::Event.relay_id(1449).unwrap();
        assert_eq!(
            scripts.closure([root]).unwrap(),
            BTreeSet::from([root, 17952, 3])
        );
        let steps = &scripts.definitions[&17952].steps;
        assert!(steps[1].ends_with("map-event:63:1795:0:0:0:121:0:0:3"));
        assert_eq!(
            steps[2],
            "2000,0,3,source>optional-selected,set-faction:14:permanent"
        );
    }

    #[test]
    fn scarlet_subterfuge_registers_all_four_speakers_with_taelan() {
        let mut source = source();
        script_conditions(
            &mut source,
            "(116,46,0,0,0,0,0),(117,43,0,0,0,0,1),(118,-1,116,117,0,0,2),
            (121,46,0,0,0,0,1),(6301,47,5862,121,0,0,0)",
        );
        let mut quest = vec![step(61, [5862, 120, 0, 0])];
        let mut children =
            BTreeMap::from([(5862, vec![step(4, [147, 2, 1, 0]), step(44, [1, 0, 0, 0])])]);
        let speakers = [(48188, 7319), (48190, 7321), (49594, 7323), (52005, 7322)];
        for (spawn, text) in speakers {
            source.world.creature_spawns.insert(spawn, 1836);
            quest.push(Command {
                target: 11,
                target_params: [spawn, 0],
                flags: SWAP_FINAL,
                condition: 118,
                ..launch_script(spawn)
            });
            spoken(&mut source, text);
            let mut say = step(0, [0; 4]);
            say.ints[0] = text as i32;
            let mut add = step(63, [5862, 0, 0, 0]);
            add.delay = 2;
            let mut approach = aimed(3, [2, 2000, 2, 0], (10, [1842, 20]), 0);
            approach.delay = 3;
            approach.position = [1.5, 0., 0., -1.];
            children.insert(spawn, vec![say, add, approach]);
        }
        let mut edit = step(69, [5862, 0, 0, 0]);
        edit.ints = [0, 0, 6301, 5862];
        quest.push(edit);
        source.delayed.insert("generic_scripts", children);
        start_from(&mut source, ScriptTable::QuestEnd, 5862, quest);
        let scripts = Scripts::compile(&source, &HashSet::from([1836, 1842]));
        let root = ScriptTable::QuestEnd.relay_id(5862).unwrap();
        let included = scripts.closure([root]).unwrap();
        assert!(included.contains(&5862));
        for (spawn, text) in speakers {
            assert!(included.contains(&spawn));
            let child = &scripts.definitions[&spawn];
            assert!(child.texts.contains(&text));
            assert!(child.steps[2].ends_with("map-event:63:5862:0:0:0:0:0:0:0"));
        }
    }

    #[test]
    fn practicing_guard_stops_both_combatants_before_resting() {
        let mut source = source();
        script_conditions(&mut source, "(6567,20,4952,5,0,0,2)");
        source.scripts.insert(
            495102,
            vec![
                aimed(26, [0; 4], (10, [4952, 5]), 0),
                step(44, [1, 0, 0, 0]),
            ],
        );
        source.scripts.insert(
            495103,
            vec![
                launch_script(495103),
                step(44, [2, 0, 0, 0]),
                step(73, [0; 4]),
                aimed(73, [0; 4], (0, [0; 2]), SWAP_INITIAL),
            ],
        );
        let rest = [(2, 28, 1), (30, 28, 0), (32, 44, 0)]
            .into_iter()
            .map(|(delay, kind, value)| Command {
                delay,
                ..step(kind, [value, 0, 0, 0])
            })
            .collect();
        source
            .delayed
            .entry("generic_scripts")
            .or_default()
            .insert(495103, rest);
        let entries = HashSet::from([4951, 4952]);
        let scripts = Scripts::compile(&source, &entries);
        let mut practice = event([495102, 0, 0]);
        practice.entry = 4951;
        practice.kind = 1;
        practice.condition = 6567;
        practice.params = [1000; 4];
        practice.flags = 1;
        let (rule, start) = source.compile_event(&practice, &entries, &scripts).unwrap();
        assert!(rule.contains("condition.6567"));
        assert_eq!(
            start.instructions,
            ["attack-start:target.nearby-creature.4952.5", "phase:1"]
        );
        let mut stop = event([495103, 0, 0]);
        stop.entry = 4951;
        stop.kind = 0;
        stop.params = [120000, 120000, 0, 0];
        let (_, end) = source.compile_event(&stop, &entries, &scripts).unwrap();
        assert_eq!(
            end.instructions[2..],
            ["combat-stop:self", "combat-stop:provided"]
        );
        assert_eq!(end.relays, BTreeSet::from([495103]));
        assert!(scripts.definitions[&495103].steps[3].starts_with("32000,"));
    }

    #[test]
    fn call_of_water_orders_each_nearby_corrupt_spirit_to_kill_itself() {
        let mut source = source();
        start_from(
            &mut source,
            ScriptTable::Generic,
            100,
            vec![step(68, [5897, 2, 5897, 50])],
        );
        source.delayed.entry("generic_scripts").or_default().insert(
            5897,
            vec![aimed(48, [100, 1, 0, 0], (0, [0; 2]), TARGET_SELF)],
        );
        let scripts = Scripts::compile(&source, &HashSet::from([5897]));
        assert_eq!(scripts.closure([100]).unwrap(), BTreeSet::from([100, 5897]));
        assert!(scripts.definitions[&100].steps[1].ends_with("start-for-all:5897:2:5897:50"));
        assert!(scripts.definitions[&5897].steps[1]
            .ends_with("source>source,creature-control:lethal-self-damage"));
    }

    #[test]
    fn amnennars_death_targets_only_nearby_frost_spectres() {
        let mut source = source();
        source
            .scripts
            .insert(735807, vec![step(68, [8585, 2, 8585, 50])]);
        source.delayed.entry("generic_scripts").or_default().insert(
            8585,
            vec![aimed(48, [100, 1, 0, 0], (0, [0; 2]), TARGET_SELF)],
        );
        let mut death = event([735807, 0, 0]);
        death.entry = 7358;
        death.kind = 6;
        let entries = HashSet::from([7358, 8585]);
        let scripts = Scripts::compile(&source, &entries);
        let (_, kill) = source.compile_event(&death, &entries, &scripts).unwrap();
        assert_eq!(kill.relays, BTreeSet::from([8585]));
        assert!(kill.instructions[0].starts_with("start-for-all:8585:2:8585:50:provided:"));
        assert!(scripts.definitions[&8585].steps[1]
            .ends_with("source>source,creature-control:lethal-self-damage"));
    }

    #[test]
    fn krangs_lesson_keeps_the_novices_and_both_named_fighters() {
        let mut source = source();
        source
            .world
            .creature_spawns
            .extend([(24781, 10599), (24784, 10600)]);
        source.scripts.insert(306301, vec![launch_script(306301)]);
        let mut lesson = Vec::new();
        let scripts = source.delayed.entry("generic_scripts").or_default();
        for (id, delay, kind, value) in [
            (1072101, 0, 28, 0),
            (1072103, 36, 44, 1),
            (1072104, 70, 44, 0),
            (1072102, 71, 28, 1),
        ] {
            lesson.push(Command {
                delay,
                ..step(68, [id, 2, 10721, 100])
            });
            scripts.insert(id, vec![step(kind, [value, 0, 0, 0])]);
        }
        for (spawn, opponent, id) in [(24781, 24784, 2478101), (24784, 24781, 2478401)] {
            lesson.push(Command {
                delay: 38,
                target: 11,
                target_params: [spawn, 0],
                flags: SWAP_FINAL,
                ..launch_script(id)
            });
            scripts.insert(id, vec![aimed(26, [0; 4], (11, [opponent, 0]), 0)]);
        }
        lesson.push(Command {
            delay: 3,
            ints: [6005, 0, 0, 0],
            ..step(0, [0; 4])
        });
        lesson.sort_by_key(|step| step.delay);
        scripts.insert(306301, lesson);
        spoken(&mut source, 6005);
        let entries = HashSet::from([3063, 10599, 10600, 10721]);
        let scripts = Scripts::compile(&source, &entries);
        let mut intro = event([306301, 0, 0]);
        intro.entry = 3063;
        intro.kind = 1;
        intro.flags = 1;
        intro.params = [60000, 60000, 360000, 360000];
        let (_, compiled) = source.compile_event(&intro, &entries, &scripts).unwrap();
        assert_eq!(
            compiled.relays,
            BTreeSet::from([306301, 1072101, 1072102, 1072103, 1072104, 2478101, 2478401])
        );
        assert!(scripts.definitions[&306301].texts.contains(&6005));
        for (id, entry, spawn) in [(2478101, 10600, 24784), (2478401, 10599, 24781)] {
            let opponent = crate::world_import::world_guid(entry, spawn);
            assert!(scripts.definitions[&id].steps[1]
                .ends_with(&format!("source>creature-guid:{opponent},attack-start")));
        }
    }

    #[test]
    fn critons_three_duels_keep_the_winner_guards_evade_and_return_home() {
        let mut source = source();
        let entries = HashSet::from([4922, 4923, 4924, 5090, 5091, 5092, 5093, 5094, 5096]);
        for text in [1771, 1794, 1795] {
            spoken(&mut source, text);
        }
        script_conditions(
            &mut source,
            "(4403,36,4403,0,0,0,0),(4404,36,4404,0,0,0,0),
        (4405,36,4405,0,0,0,0),(4406,36,4406,0,0,0,0),
        (4407,36,4407,0,0,0,0),(4408,36,4408,0,0,0,0)",
        );
        let mut opening = aimed(0, [0; 4], (10, [5093, 30]), 0);
        opening.ints[0] = 1771;
        source
            .scripts
            .insert(492402, vec![opening, launch_script(492402)]);

        // The two outcomes share a callback. The winner's active event selects
        // Szigeti's line there. Each fighter also has an individual reset.
        let scripts = source.delayed.entry("generic_scripts").or_default();
        for (id, fight, next, fighters) in [
            (492402, 4400, 44400, [(4922, 44403), (4923, 44402)]),
            (44400, 4401, 44401, [(5091, 44407), (5092, 44406)]),
            (44401, 4402, 44414, [(5093, 44409), (5094, 44408)]),
        ] {
            let mut start = step(61, [fight, 120, 0, 0]);
            start.flags = ABORT_ON_FAILURE;
            start.ints = [0, next, 0, next];
            let commands = scripts.entry(id).or_default();
            commands.push(start);
            for (guard, reset) in fighters {
                let mut register = aimed(63, [fight, 0, 0, 0], (10, [guard, 30]), SWAP_FINAL);
                register.ints = [0, reset, 0, reset];
                commands.push(register);
            }
            commands.push(step(66, [fight, 1, 1, 0]));
            for (offset, text) in [(0, 1795), (1, 1794)] {
                let mut line = aimed(0, [0; 4], (10, [5090, 30]), SWAP_FINAL);
                line.condition = 4403 + (fight - 4400) * 2 + offset;
                line.ints[0] = text;
                scripts.entry(next as u32).or_default().push(line);
            }
            for (_, reset) in fighters {
                scripts.insert(reset as u32, vec![step(33, [0; 4]), step(44, [0; 4])]);
            }
        }
        let mut home = aimed(20, [7, 0, 0, 0], (10, [5096, 30]), SWAP_FINAL);
        home.delay = 25;
        scripts.get_mut(&44414).unwrap().push(home);
        let scripts = Scripts::compile(&source, &entries);
        let mut duel = event([492402, 0, 0]);
        duel.entry = 4924;
        duel.kind = 1;
        duel.flags = 1;
        duel.params = [60000, 60000, 900000, 900000];
        let (_, compiled) = source.compile_event(&duel, &entries, &scripts).unwrap();
        assert_eq!(
            compiled.relays,
            BTreeSet::from([492402, 44400, 44401, 44402, 44403, 44406, 44407, 44408, 44409, 44414])
        );
        assert!(compiled.instructions[0].contains("target.nearby-creature.5093.30"));
        for reset in [44402, 44403, 44406, 44407, 44408, 44409] {
            assert!(
                scripts.definitions[&reset].steps[1].ends_with("source>optional-selected,evade:0")
            );
        }
        for (id, condition) in [(44400, 4403), (44401, 4405), (44414, 4407)] {
            assert!(scripts.definitions[&id]
                .steps
                .iter()
                .any(|step| step.ends_with(&format!(
                    "nearby-creature:5090:30>source,skip-unless:{condition}"
                ))));
        }
        let home = scripts.definitions[&44414].steps.last().unwrap();
        assert!(home.starts_with("25000,0,"));
        assert!(home.ends_with("nearby-creature:5096:30>source,move-home"));
    }

    #[test]
    fn guard_duels_end_the_fight_before_starting_the_winners_event() {
        // creature_ai_scripts 492202, 492302, 509101, 509202, 509302 and 509402.
        for (id, fight, success, winner, opponent) in [
            (492202, 4400, 1, 4404, 0),
            (492302, 4400, 0, 4403, 1),
            (509101, 4401, 1, 4406, 0),
            (509202, 4401, 0, 4405, 1),
            (509302, 4402, 1, 4408, 1),
            (509402, 4402, 0, 4407, 1),
        ] {
            let mut source = source();
            let end = aimed(62, [fight, success, 0, 0], (opponent, [0; 2]), 0);
            let start = aimed(61, [winner, 30, 0, 0], (u32::from(id == 509302), [0; 2]), 0);
            source.scripts.insert(id, vec![end, start]);
            let imported = HashSet::from([100]);
            let scripts = Scripts::compile(&source, &imported);
            let (_, compiled) = source
                .compile_event(&event([id, 0, 0]), &imported, &scripts)
                .unwrap();
            let end_target = if opponent == 1 {
                "opponent"
            } else {
                "provided"
            };
            let start_target = if id == 509302 { "opponent" } else { "provided" };
            assert_eq!(
                compiled.instructions,
                [
                    format!("map-event:62:{fight}:{success}:0:0:0:0:0:0:{end_target}"),
                    format!("map-event:61:{winner}:30:0:0:0:0:0:0:{start_target}"),
                ]
            );
        }
    }

    #[test]
    fn the_attack_credits_the_map_target_from_the_creatures_position_after_the_guard() {
        let mut source = source();
        source.quests.insert(434);
        source.evaluable.insert(42);
        let mut credit = aimed(7, [434, 80, 1, 0], (23, [434, 0]), SWAP_FINAL);
        credit.condition = 42;
        assert_eq!(
            compiled_for(&source, ScriptTable::CreatureMovement, credit).unwrap(),
            "map-event-target:434>source,skip-unless:42~map-event-target:434>source,creature-control:script-quest-event:434:80:1"
        );
    }

    #[test]
    fn in_dreams_keeps_the_extra_actor_for_every_action_at_half_health() {
        let mut source = source();
        spoken(&mut source, 7381);
        source.spells.insert(18969);
        let extra = |kind, longs| aimed(kind, longs, (24, [5944, 1840]), SWAP_FINAL);
        let mut talk = extra(0, [0; 4]);
        talk.ints[0] = 7381;
        let mut clear = extra(55, [0; 4]);
        clear.ints[0] = 100;
        source.scripts.insert(
            184204,
            vec![
                talk,
                extra(44, [1, 0, 0, 0]),
                extra(20, [0, 0, 0, 1]),
                extra(42, [0; 4]),
                extra(15, [18969, 7, 0, 0]),
                clear,
                extra(5, [0; 4]),
            ],
        );
        let mut trigger = event([184204, 0, 0]);
        trigger.id = 184204;
        trigger.entry = 1842;
        trigger.kind = 2;
        trigger.inverse_phases = 23;
        trigger.params = [50, 1, 0, 0];
        let imported = HashSet::from([1840, 1842]);
        let scripts = Scripts::compile(&source, &imported);
        let (_, compiled) = source.compile_event(&trigger, &imported, &scripts).unwrap();
        let actor = "source.map-event-extra-creature.5944.1840";
        assert_eq!(compiled.instructions, [
            format!("speak:say:{actor}:7381"),
            format!("as:{actor}:phase:1"),
            format!("as:{actor}:idle:stationary"),
            format!("as:{actor}:auto-attack:0"),
            "cast:18969:target.map-event-extra-creature.5944.1840:1:triggered:selected:actor:0:0:0:0:0:1".into(),
            format!("as:{actor}:spell-list:{}", joined(&[0; 100])),
            format!("as:{actor}:interrupt-casts:0"),
        ]);
        assert!(source
            .compile_event(&trigger, &HashSet::from([1842]), &scripts)
            .is_err());
    }

    #[test]
    fn map_events_require_evaluable_conditions_but_edits_can_leave_them_unchanged() {
        let source = source();
        let mut edit = step(69, [590, 0, 0, 0]);
        edit.ints = [-1, -1, 42, 0];
        assert_eq!(
            compiled(&source, &[edit.clone()]).unwrap_err(),
            "condition:42"
        );
        edit.ints[2] = -1;
        assert!(compiled(&source, &[edit]).is_ok());
        assert_eq!(
            compiled(&source, &[step(64, [590, 42, 1, 0])]).unwrap_err(),
            "condition:42"
        );
    }

    #[test]
    fn aynasha_starts_the_template_route_only_from_the_success_callback() {
        let mut source = source();
        source.evaluable.extend([1014, 121, 5713]);
        source.quests.insert(5713);
        let mut start = step(61, [5713, 600, 0, 0]);
        start.flags = ABORT_ON_FAILURE;
        start.ints = [0, 571302, 1014, 571301];
        let mut marosh = step(10, [11714, 60000, 0, 0]);
        marosh.delay = 100;
        marosh.ints = [1, 571308, -1, 1];
        marosh.position = [4385.79, -4.06348, 68.2891, 1.0821];
        start_from(
            &mut source,
            ScriptTable::QuestStart,
            5713,
            vec![start, marosh],
        );
        let mut leave = step(20, [2, 0, 0, 1]);
        let mut add = step(63, [5713, 0, 0, 0]);
        add.ints = [121, 0, 0, 0];
        let boss = vec![leave.clone(), add];
        leave.delay = 13;
        source.delayed.insert(
            "generic_scripts",
            BTreeMap::from([
                (571301, vec![step(70, [5713, 0, 0, 0])]),
                (571302, vec![step(7, [5713, 60, 1, 0]), leave]),
                (571308, boss),
            ]),
        );
        let scripts = Scripts::compile(&source, &HashSet::from([11711, 11714]));
        let root = ScriptTable::QuestStart.relay_id(5713).unwrap();
        assert_eq!(
            scripts.closure([root]).unwrap(),
            BTreeSet::from([root, 571301, 571302, 571308])
        );
        let quest = scripts.definitions[&root].encode(root);
        assert!(quest.contains("map-event:61:5713:600:0:0:0:571302:1014:571301"));
        assert!(!quest.contains("start-waypoints"));
        let success = scripts.definitions[&571302].encode(571302);
        assert!(success.contains("script-quest-event:5713:60:1"));
        assert!(success.contains("start-waypoints:0:0:0:0:0:0"));
        let stop = compiled_for(
            &source,
            ScriptTable::CreatureMovement,
            step(20, [0, 0, 0, 1]),
        )
        .unwrap();
        assert!(stop.contains("set-movement:stationary:inherit"));
    }

    #[test]
    fn event_and_world_roots_require_the_entire_map_event_callback_graph() {
        let mut source = source();
        let mut start = step(61, [590, 30, 0, 0]);
        start.ints = [0, 20, 0, 21];
        source.scripts.insert(10, vec![start.clone()]);
        source.events.push(event([10, 0, 0]));
        start_from(&mut source, ScriptTable::QuestStart, 9, vec![start]);
        let mut add = step(63, [590, 0, 0, 0]);
        add.ints = [0, 22, 0, 22];
        let end = step(62, [590, 1, 0, 0]);
        source.delayed.insert(
            "generic_scripts",
            BTreeMap::from([(20, vec![add]), (21, vec![end.clone()])]),
        );
        let entries = HashSet::from([100]);
        let (plan, _) = source.assemble(&entries, &entries);
        assert!(
            plan.definition_rows.is_empty()
                && plan.scripts.is_empty()
                && plan.relay_definition_rows.is_empty()
        );

        source
            .delayed
            .get_mut("generic_scripts")
            .unwrap()
            .insert(22, vec![end]);
        let (plan, _) = source.assemble(&entries, &entries);
        assert_eq!(plan.definition_rows.len(), 1);
        assert!(plan.scripts.contains(&(ScriptTable::QuestStart, 9)));
        assert_eq!(plan.relay_definition_rows.len(), 4);
        for id in [20, 21, 22] {
            assert!(plan
                .relay_definition_rows
                .iter()
                .any(|row| row.starts_with(&format!("{id}@"))));
        }

        // A valid object event can summon another object that leads back to
        // the first. Neither an unused template nor a rejected parent is a root.
        let mut source = self::source();
        source
            .world
            .gameobject_templates
            .extend([180, 181, 182, 183]);
        source.world.object_events.placed.insert(180);
        for (entry, next) in [(180, 181), (181, 180), (182, 182), (183, 183)] {
            source
                .world
                .object_events
                .events
                .entry(entry)
                .or_default()
                .insert(entry);
            source
                .delayed
                .entry(ScriptTable::Event.source_table())
                .or_default()
                .insert(entry, vec![step(76, [next, 300, 0, 0])]);
        }
        start_from(
            &mut source,
            ScriptTable::QuestStart,
            9,
            vec![step(76, [182, 300, 0, 0]), step(999, [0; 4])],
        );
        let (plan, _) = source.assemble(&entries, &entries);
        assert_eq!(
            plan.scripts,
            std::collections::BTreeSet::from([
                (ScriptTable::Event, 180),
                (ScriptTable::Event, 181)
            ])
        );

        // Having a template and a valid rule doesn't mean its creature
        // actually enters the bounded import.
        source.events.push(event([10, 0, 0]));
        source.scripts.insert(10, vec![step(76, [183, 300, 0, 0])]);
        let (unplaced, _) = source.assemble(&entries, &entries);
        assert_eq!(unplaced.scripts, plan.scripts);
        source.world.object_events.actors.insert(100);
        let (placed, _) = source.assemble(&entries, &entries);
        assert!(placed.scripts.contains(&(ScriptTable::Event, 183)));
        assert!(!placed.scripts.contains(&(ScriptTable::Event, 182)));
    }

    #[test]
    fn direct_actor_changes_still_resolve_the_selected_unit() {
        let mut src = source();
        src.spell_lists.insert(59160);
        src.spells.insert(28313);
        let equipment = aimed(19, [1, 0, 0, 0], (4, [0; 2]), 0);
        let mut spells = aimed(55, [59160, 0, 0, 0], (1, [0; 2]), 0);
        spells.ints[0] = 100;
        let aura = aimed(74, [28313, 8, 0, 0], (0, [0; 2]), SWAP_INITIAL);
        src.scripts.insert(10, vec![equipment, spells, aura]);
        let entries = HashSet::from([100]);
        let (_, plan) = src
            .compile_event(
                &event([10, 0, 0]),
                &entries,
                &Scripts::compile(&src, &entries),
            )
            .unwrap();
        assert_eq!(
            plan.instructions[0],
            "pair:0:unit:random-threat/set-equipment:1:0:0:0"
        );
        assert_eq!(
            plan.instructions[1],
            format!("pair:0:source-victim/spell-list:{}", joined(&[59160; 100]))
        );
        assert_eq!(
            plan.instructions[2],
            "pair:1:provided/add-aura:28313:1:provided"
        );
    }

    #[test]
    fn both_compilers_keep_signed_equipment_slots_and_check_items() {
        let mut source = source();
        source.items.extend([2705, 6088]);
        for (reset, slots, expected) in [
            (0, [2705, -1, -1, 0], "set-equipment:0:2705:-1:-1"),
            (0, [0, 0, 6088, 0], "set-equipment:0:0:0:6088"),
            (1, [0; 4], "set-equipment:1:0:0:0"),
        ] {
            let mut command = step(19, [reset, 0, 0, 0]);
            command.ints = slots;
            assert_eq!(
                compiled(&source, std::slice::from_ref(&command)).unwrap(),
                [format!("source>optional-selected,{expected}")]
            );
            // EventAI 1638702 selects random threat but still resets the actor.
            command.target = if reset == 1 { 4 } else { 0 };
            assert_eq!(
                source
                    .compile_command(&command, &mut Default::default(), &HashSet::new())
                    .unwrap(),
                expected
            );
        }
        let mut missing = step(19, [0; 4]);
        missing.ints = [-1, 999999, 0, 0];
        assert!(source
            .compile_command(&missing, &mut Default::default(), &HashSet::new())
            .is_err());
        assert!(compiled(&source, &[missing]).is_err());
    }

    #[test]
    fn both_compilers_set_an_existing_gossip_menu_on_the_creature_source() {
        let mut source = source();
        source.gossip_menus.extend([0, 6931, 7167, 7228]);
        let menu = |id| step(84, [id, 0, 0, 0]);
        let eventai = |command: &Command| {
            source.compile_command(
                command,
                &mut super::super::Compiled::default(),
                &HashSet::new(),
            )
        };
        assert_eq!(eventai(&menu(6931)), Ok("set-gossip-menu:6931".into()));
        for (table, id) in [
            (ScriptTable::Gossip, 7228),
            (ScriptTable::CreatureMovement, 7167),
        ] {
            assert_eq!(
                compiled_for(&source, table, menu(id)),
                Ok(format!("source>optional-selected,set-gossip-menu:{id}"))
            );
        }
        assert_eq!(eventai(&menu(0)).unwrap(), "set-gossip-menu:0");
        assert!(compiled_for(&source, ScriptTable::Gossip, menu(0))
            .unwrap()
            .ends_with("set-gossip-menu:0"));
        {
            let id = 9999;
            assert!(eventai(&menu(id)).is_err());
            assert!(compiled_for(&source, ScriptTable::Gossip, menu(id)).is_err());
        }
        let mut swapped = menu(6931);
        swapped.flags = SWAP_INITIAL;
        assert!(eventai(&swapped).is_err());
        assert_eq!(
            compiled_for(&source, ScriptTable::Gossip, swapped),
            Err("command:84:source-kind".into())
        );
    }

    #[test]
    fn talk_and_failure_accept_object_pairs_swaps_and_selected_players() {
        let source = source();
        for (kind, id, wire) in [(83, 0, "talk-credit"), (70, 41, "fail-quest:41")] {
            let mut command = step(kind, [id, 0, 0, 0]);
            let direct = |c: &Command| {
                source.compile_command(c, &mut super::super::Compiled::default(), &HashSet::new())
            };
            for (flags, pair) in [
                (0, "source>optional-selected"),
                (SWAP_INITIAL, "selected>source"),
            ] {
                command.flags = flags;
                assert_eq!(direct(&command).unwrap(), wire);
                assert_eq!(
                    compiled_for(&source, ScriptTable::GameObject, command.clone()).unwrap(),
                    format!("{pair},creature-control:{wire}")
                );
            }
            command.flags = 0;
            command.target = 1;
            assert_eq!(direct(&command).unwrap(), format!("{wire}:opponent"));
        }
    }

    #[test]
    fn both_compilers_keep_failure_and_talk_separate_from_event_credit() {
        let source = source();
        let mut native = super::super::Compiled::default();
        for (command, encoded) in [
            (step(70, [41, 0, 0, 0]), "fail-quest:41"),
            (step(83, [0; 4]), "talk-credit"),
        ] {
            assert_eq!(
                source
                    .compile_command(&command, &mut native, &HashSet::new())
                    .unwrap(),
                encoded
            );
            let mut swapped = command.clone();
            swapped.flags = SWAP_INITIAL;
            let script = compile_script(
                &source,
                &HashSet::new(),
                ScriptTable::Generic,
                5,
                &[command, swapped],
            )
            .unwrap();
            assert!(script.quests.is_empty());
            assert_eq!(
                script.steps[1],
                format!("0,0,1,source>optional-selected,creature-control:{encoded}")
            );
            assert_eq!(
                script.steps[2],
                format!("0,0,3,selected>source,creature-control:{encoded}")
            );
        }
        assert!(native.quests.is_empty());
        let missing = step(70, [42, 0, 0, 0]);
        assert!(source
            .compile_command(&missing, &mut native, &HashSet::new())
            .is_err());
        assert!(compiled(&source, &[missing]).is_err());

        // Event 9417 searches for the creature from the spell caster.
        let mut credit = step(83, [0; 4]);
        credit.target = 10;
        credit.target_params = [100, 100];
        assert_eq!(
            compiled_for(&source, ScriptTable::Event, credit),
            Ok("source>nearby-creature:100:100,creature-control:talk-credit".into())
        );
    }

    #[test]
    fn kill_credit_treats_any_nonzero_group_switch_as_group_credit() {
        let source = source();
        // Free Metzen (gossip_scripts 6763) uses 5 for isGroupCredit.
        for (flag, kind, policy) in [
            (0, "kill-credit", "selected-character"),
            (1, "group-kill-credit", "eligible-group"),
            (5, "group-kill-credit", "eligible-group"),
        ] {
            let command = step(8, [15664, flag, 0, 0]);
            assert_eq!(
                source
                    .compile_command(
                        &command,
                        &mut super::super::Compiled::default(),
                        &HashSet::new()
                    )
                    .unwrap(),
                format!("kill-credit:15664:{policy}")
            );
            // Gossip selects a player. GameObject scripts start from the player.
            for table in [ScriptTable::Gossip, ScriptTable::GameObject] {
                assert_eq!(
                    compiled_for(&source, table, step(8, [15664, flag, 0, 0])),
                    Ok(format!(
                        "source>optional-selected,creature-control:{kind}:15664"
                    ))
                );
            }
        }
    }

    #[test]
    fn meeting_stone_scripts_keep_the_dungeon_area() {
        let source = source();
        let command = step(36, [1581, 0, 0, 0]);
        assert_eq!(
            source
                .compile_command(&command, &mut Default::default(), &HashSet::new())
                .unwrap(),
            "meeting-stone:1581:provided"
        );
        assert_eq!(
            compiled_for(&source, ScriptTable::Gossip, command).unwrap(),
            "source>optional-selected,meeting-stone:1581"
        );
        assert!(compiled_for(&source, ScriptTable::Gossip, step(36, [0; 4])).is_err());
    }

    #[test]
    fn spell_scripts_grant_an_item_and_cast_the_mount_flourish_for_the_rider() {
        // ScriptMgr::LoadSpellScripts and SpellEffects.cpp:4571, d9173eca.
        let mut source = source();
        // Use a fixture item to exercise the grant independently of the source catalogue.
        source.items.insert(7586);
        source.spells.extend([11513, 5784, 31725]);
        start_from(
            &mut source,
            ScriptTable::Spell,
            11513,
            vec![step(17, [7586, 1, 0, 0])],
        );
        start_from(
            &mut source,
            ScriptTable::Spell,
            5784,
            vec![step(15, [31725, 2, 0, 0])],
        );
        let (plan, _) = source.assemble(&HashSet::from([100]), &HashSet::from([100]));
        assert!(ScriptTable::Spell.character_is_source());
        for (id, instruction) in [
            (11513, "create-item:7586:1"),
            (5784, "cast-options:31725:1:0:0:0:0"),
        ] {
            let relay = ScriptTable::Spell.relay_id(id).unwrap();
            let row = plan
                .relay_definition_rows
                .iter()
                .find(|row| row.starts_with(&format!("{relay}@")))
                .unwrap();
            assert!(steps_of(row).ends_with(&format!("source>optional-selected,{instruction}")));
        }
    }

    #[test]
    fn both_compilers_remove_items_and_reject_missing_items_or_zero_counts() {
        let mut source = source();
        source.items.insert(7586);
        let direct = |command: &Command| {
            source.compile_command(command, &mut Default::default(), &HashSet::new())
        };
        let mut remove = step(40, [7586, 2, 0, 0]);
        assert_eq!(direct(&remove).unwrap(), "remove-item:7586:2:provided");
        remove.flags = SWAP_FINAL;
        assert_eq!(direct(&remove).unwrap(), "remove-item:7586:2:provided");
        assert_eq!(
            compiled_for(&source, ScriptTable::QuestEnd, remove).unwrap(),
            "selected>source,remove-item:7586:2"
        );
        for args in [[0, 1, 0, 0], [7586, 0, 0, 0], [42, 1, 0, 0]] {
            let command = step(40, args);
            assert!(direct(&command).is_err());
            assert!(compiled(&source, &[command]).is_err());
        }
    }

    #[test]
    fn both_compilers_keep_the_event_switch_and_overwrite_independent() {
        let mut source = source();
        source.game_events.insert(7);
        for (start, overwrite) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            let command = step(53, [7, start, overwrite, 0]);
            let wire = format!("game-event:7:{start}:{overwrite}");
            assert_eq!(
                source
                    .compile_command(&command, &mut Default::default(), &HashSet::new())
                    .unwrap(),
                wire
            );
            assert_eq!(
                compiled_for(&source, ScriptTable::GameObject, command).unwrap(),
                format!("source>optional-selected,{wire}")
            );
        }
        assert!(compiled(&source, &[step(53, [8, 1, 0, 0])]).is_err());
    }

    #[test]
    fn both_compilers_time_the_source_cooldown_and_clear_one_or_all() {
        let source = source();
        let direct = |command: &Command| {
            source.compile_command(command, &mut Default::default(), &HashSet::new())
        };
        for (kind, args, wire) in [
            (57, [42, 8, 0, 0], "add-cooldown:42:8000"),
            (58, [42, 0, 0, 0], "remove-cooldown:42"),
            (58, [0; 4], "remove-cooldown:0"),
        ] {
            let mut command = step(kind, args);
            assert_eq!(direct(&command).unwrap(), format!("{wire}:self"));
            command.flags = SWAP_FINAL;
            assert_eq!(direct(&command).unwrap(), format!("{wire}:provided"));
            assert_eq!(
                compiled_for(&source, ScriptTable::QuestEnd, command).unwrap(),
                format!("selected>source,{wire}")
            );
        }
        for command in [
            step(57, [42, 0, 0, 0]),
            step(57, [42, u32::MAX, 0, 0]),
            step(57, [99, 1, 0, 0]),
            step(58, [99, 0, 0, 0]),
        ] {
            assert!(direct(&command).is_err());
            assert!(compiled(&source, &[command]).is_err());
        }
    }

    #[test]
    fn both_compilers_check_the_item_and_keep_the_full_amount() {
        let mut source = source();
        source.items.insert(7586);
        let direct = |command: &Command| {
            source.compile_command(command, &mut Default::default(), &HashSet::new())
        };
        let mut command = step(17, [7586, 2, 0, 0]);
        assert_eq!(direct(&command).unwrap(), "create-item:7586:2:provided");
        assert_eq!(
            compiled_for(&source, ScriptTable::Gossip, command.clone()).unwrap(),
            "source>optional-selected,create-item:7586:2"
        );
        command.flags = SWAP_INITIAL;
        assert_eq!(
            compiled_for(&source, ScriptTable::QuestStart, command).unwrap(),
            "selected>source,create-item:7586:2"
        );
        for (entry, count, error) in [(7586, 0, "amount"), (42, 1, "missing-item")] {
            let command = step(17, [entry, count, 0, 0]);
            let expected = format!("command:17:{error}");
            assert_eq!(direct(&command).unwrap_err(), expected);
            assert_eq!(compiled(&source, &[command]).unwrap_err(), expected);
        }
    }

    #[test]
    fn both_compilers_keep_sound_flags_separate_from_script_flags() {
        let source = source();
        let mut object = step(16, [5780, 3, 0, 0]);
        object.flags = SWAP_INITIAL;
        assert_eq!(
            compiled_for(&source, ScriptTable::GameObject, object),
            Ok("selected>source,play-sound:5780:3".into())
        );
        for flags in 0..=7 {
            let command = step(16, [5780, flags, 0, 0]);
            assert_eq!(
                source
                    .compile_command(
                        &command,
                        &mut super::super::Compiled::default(),
                        &HashSet::new()
                    )
                    .unwrap(),
                format!("play-sound:5780:{flags}:provided")
            );
            assert_eq!(
                compiled(&source, &[command]).unwrap(),
                [format!("source>optional-selected,play-sound:5780:{flags}")]
            );
        }
    }

    #[test]
    fn swapped_morph_and_aborting_dismount_keep_their_final_participants() {
        let source = source();
        for (kind, flags, expected) in [
            (
                23,
                SWAP_FINAL,
                "appearance:0:optional-selected>source/script-display:morph:model:0",
            ),
            (
                24,
                SWAP_FINAL | ABORT_ON_FAILURE,
                "appearance:1:optional-selected>source/script-display:mount:model:0",
            ),
        ] {
            let mut command = step(kind, [0; 4]);
            command.flags = flags;
            assert_eq!(
                source
                    .compile_command(&command, &mut Default::default(), &HashSet::new())
                    .unwrap(),
                expected
            );
        }
    }

    #[test]
    fn display_validation_skips_unknown_raw_models_in_both_script_tables() {
        let mut source = source();
        let rows = vec![
            step(23, [999, 1, 0, 0]),
            step(24, [999, 1, 1, 0]),
            step(23, [999, 0, 0, 0]),
            step(24, [0, 1, 0, 0]),
            step(23, [89, 1, 0, 0]),
        ];
        source.scripts.insert(1, rows.clone());
        start_from(&mut source, ScriptTable::Generic, 1, rows);
        source.validate_displays(&std::collections::HashMap::from([(89, 1.0)]));
        for commands in [
            &source.scripts[&1],
            &source.delayed[ScriptTable::Generic.source_table()][&1],
        ] {
            assert_eq!(
                commands.iter().map(|c| c.longs[0]).collect::<Vec<_>>(),
                [999, 0, 89]
            );
            assert_eq!(commands[0].longs[1], 0);
        }
    }

    #[test]
    fn both_compilers_distinguish_models_templates_resets_and_default_mounts() {
        let source = source();
        for (kind, args, expected) in [
            (23, [15736, 1, 0, 0], "morph:model:15736"),
            (23, [101, 0, 0, 0], "morph:template:101"),
            (23, [0, 0, 0, 0], "morph:model:0"),
            (24, [101, 0, 0, 0], "mount:template:101"),
            (24, [239, 1, 1, 0], "default-mount:model:239"),
            (24, [0, 1, 0, 0], "mount:model:0"),
            (24, [0, 0, 1, 0], "default-mount:model:0"),
        ] {
            let command = step(kind, args);
            let mut rule = super::super::Compiled::default();
            let instruction = source
                .compile_command(&command, &mut rule, &HashSet::from([101]))
                .unwrap();
            assert_eq!(instruction, format!("script-display:{expected}"));
            assert_eq!(rule.templates.contains(&101), args[0] == 101);
            assert_eq!(
                compiled(&source, &[command]).unwrap(),
                [format!("source>optional-selected,{instruction}")]
            );
        }
        for kind in [23, 24] {
            let command = step(kind, [999, 0, 0, 0]);
            assert!(source
                .compile_command(
                    &command,
                    &mut super::super::Compiled::default(),
                    &HashSet::new()
                )
                .is_err());
            assert!(compiled(&source, &[command]).is_err());
        }
    }

    fn spell_list_speech(script: u32, chat: u32, text: u32) -> String {
        let mut src = source();
        spoken(&mut src, text);
        let mut talk = step(0, [chat, 0, 0, 0]);
        talk.ints[0] = text as i32;
        start_from(&mut src, ScriptTable::CreatureSpell, script, vec![talk]);
        let scripts = Scripts::compile(&src, &HashSet::from([100]));
        let id = ScriptTable::CreatureSpell.relay_id(script).unwrap();
        let definition = &scripts.definitions[&id];
        assert_eq!(definition.texts, BTreeSet::from([text]));
        definition.steps.last().unwrap().clone()
    }

    #[test]
    fn nathanos_spell_list_leaves_half_the_yell_rolls_silent() {
        let mut src = source();
        let mut launch = launch_script(19096);
        launch.ints[0] = 50;
        start_from(&mut src, ScriptTable::CreatureSpell, 19096, vec![launch]);
        spoken(&mut src, 7462);
        let mut yell = step(0, [0; 4]);
        yell.ints[0] = 7462;
        src.delayed
            .insert("generic_scripts", BTreeMap::from([(19096, vec![yell])]));
        let scripts = Scripts::compile(&src, &HashSet::from([11878]));
        let root = ScriptTable::CreatureSpell.relay_id(19096).unwrap();
        assert_eq!(
            scripts.closure([root]).unwrap(),
            BTreeSet::from([root, 19096])
        );
        let mut rolls = [0; 100];
        rolls[..50].fill(19096);
        assert!(scripts.definitions[&root]
            .steps
            .last()
            .unwrap()
            .ends_with(&format!("start-choices:{}", joined(&rolls))));
        assert!(scripts.definitions[&19096]
            .steps
            .last()
            .unwrap()
            .ends_with("talk:7462"));
    }

    #[test]
    fn azuregos_arcane_vacuum_starts_its_broadcast() {
        assert!(spell_list_speech(21147, 0, 9071).ends_with("source>optional-selected,talk:9071"));
    }

    #[test]
    fn enrage_lists_share_the_same_broadcast_script() {
        assert!(spell_list_speech(3019, 0, 7798).ends_with("source>optional-selected,talk:7798"));
    }

    #[test]
    fn guardian_of_blizzard_overrides_the_broadcast_with_a_yell() {
        let yell = lyracore_shared::chat::broadcast_chat::YELL;
        assert!(spell_list_speech(57640, 1, 2077)
            .ends_with(&format!("source>optional-selected,talk-as:{yell}:2077")));
    }

    #[test]
    fn arugals_curse_addresses_the_selected_unit() {
        assert!(spell_list_speech(7621, 0, 6535).ends_with("source>optional-selected,talk:6535"));
    }

    #[test]
    fn arugal_moves_around_the_thundershock_target_after_one_second() {
        let mut movement = step(3, [2, 0, 0, 0]);
        movement.position[0] = 10.;
        movement.delay = 1;
        let script = compile_script(
            &source(),
            &HashSet::from([4275]),
            ScriptTable::CreatureSpell,
            7803,
            &[movement],
        )
        .unwrap();
        let step = script.steps.last().unwrap();
        assert!(step.starts_with("1000,"));
        assert!(
            step.ends_with("source>optional-selected,move:around:inherit:10:0:0:none:0:straight")
        );
    }

    #[test]
    fn spell_list_threat_scripts_keep_the_cast_target_in_their_own_namespace() {
        let source = source();
        let mut command = step(29, [0; 4]);
        command.position[0] = -100.0;
        assert_eq!(
            compiled_for(&source, ScriptTable::CreatureSpell, command).unwrap(),
            "source>optional-selected,creature-control:threat-selected:-100:provided"
        );
        assert_ne!(
            ScriptTable::CreatureSpell.relay_id(12540),
            ScriptTable::AreaTrigger.relay_id(12540)
        );
    }

    #[test]
    fn both_compilers_keep_the_threat_selector_and_signed_x_percentage() {
        let source = source();
        let compile = |c: &Command| {
            source.compile_command(c, &mut super::super::Compiled::default(), &HashSet::new())
        };
        for (selector, percent, instruction) in [
            (0, -100.0, "threat-selected:-100:provided"),
            (1, -100.0, "threat-selected:-100:opponent"),
            (1, -95.0, "threat-selected:-95:opponent"),
            (1, -30.0, "threat-selected:-30:opponent"),
            (1, 50.0, "threat-selected:50:opponent"),
            (1, 100.0, "threat-selected:100:opponent"),
            (2, -100.9, "threat-selected:-100:second-threat"),
            (3, -101.0, "threat-selected:-101:last-threat"),
            (4, 125.5, "threat-selected:125:random-threat"),
            (5, 0.5, "threat-selected:0:random-threat-except-highest"),
            (6, 25.0, "threat-selected:25:nearest-threat"),
            (7, 101.0, "threat-selected:101:farthest-hostile"),
            (8, -100.0, "threat-all:-100"),
        ] {
            let mut command = step(29, [selector, 0, 0, 0]);
            command.position[0] = percent;
            assert_eq!(compile(&command).unwrap(), instruction);
            assert_eq!(
                compiled(&source, &[command]).unwrap(),
                [format!(
                    "source>optional-selected,creature-control:{instruction}"
                )]
            );
        }
        for (selector, percent) in [
            (9, -100.0),
            (8, f32::INFINITY),
            (1, 2147483648.0),
            (1, f32::NAN),
        ] {
            let mut command = step(29, [selector, 0, 0, 0]);
            command.position[0] = percent;
            assert!(compile(&command).is_err());
            assert!(compiled(&source, &[command]).is_err());
        }
    }

    #[test]
    fn both_compilers_keep_idle_motion_and_the_random_center_without_changing_gait() {
        let source = source();
        let compile = |c: &Command| {
            source.compile_command(c, &mut super::super::Compiled::default(), &HashSet::new())
        };
        for (args, radius, motion) in [
            ([0, 0, 0, 1], 0.0, "stationary"),
            ([0, 0, 0, 0], 0.0, "stationary"),
            ([1, 0, 0, 0], 3.0, "random-home:3"),
            ([1, 0, 0, 0], 0.0, "random-home:0"),
            ([1, 1, 0, 0], 0.0, "random-current:5"),
            ([1, 1, 0, 1], 15.0, "random-current:15"),
        ] {
            let mut command = step(20, args);
            command.position[0] = radius;
            let (direct, delayed) = if args[3] == 0 {
                (format!("push-idle:{motion}"), format!("push-idle:{motion}"))
            } else {
                (
                    format!("idle:{motion}"),
                    format!("set-movement:{motion}:inherit"),
                )
            };
            assert_eq!(compile(&command).unwrap(), direct);
            assert_eq!(
                compiled(&source, &[command]).unwrap(),
                [format!("source>optional-selected,{delayed}")]
            );
        }
        for (args, radius) in [
            ([1, 0, 0, 0], -1.0),
            ([1, 1, 0, 0], 2.5),
            ([1, 2, 0, 0], 3.0),
            ([0, 0, 0, 2], 0.0),
            ([19, 0, 101, 0], 15.0),
        ] {
            let mut command = step(20, args);
            command.position[0] = radius;
            assert!(compile(&command).is_err());
            assert!(compiled(&source, &[command]).is_err());
        }
        let midway = step(20, [2, 0, 12, 0]);
        assert_eq!(compile(&midway).unwrap(), "push-waypoints:0:12:0:0:0:0");
        assert_eq!(
            compiled(&source, &[midway]).unwrap(),
            ["source>optional-selected,push-waypoints:0:12:0:0:0:0"]
        );
        // Delayed commands use the same mana gate as direct EventAI.
        let mut distancing = step(20, [19, 0, 20, 0]);
        distancing.position[0] = 15.0;
        assert_eq!(compile(&distancing).unwrap(), "distance-from-target:15:20");
        assert_eq!(
            compiled(&source, &[distancing]).unwrap(),
            ["source>optional-selected,distance-from-target:15:20"]
        );
    }

    #[test]
    fn both_compilers_reject_invalid_movement_booleans_and_nonlethal_damage() {
        let source = source();
        for (command, reason) in [
            (
                step(20, [2, 2, 0, 0]),
                "command:20:datalong2-must-be-boolean",
            ),
            (
                step(20, [15, 2, 0, 0]),
                "command:20:datalong2-must-be-boolean",
            ),
            (
                aimed(48, [50, 1, 0, 0], (0, [0; 2]), TARGET_SELF),
                "command:48:requires-lethal-self-damage",
            ),
        ] {
            assert_eq!(
                source
                    .compile_command(&command, &mut Default::default(), &HashSet::new())
                    .unwrap_err(),
                reason
            );
            assert_eq!(compiled(&source, &[command]).unwrap_err(), reason);
        }
    }

    #[test]
    fn both_compilers_keep_victim_chase_and_targeted_home_distinct_from_evade() {
        let source = source();
        for (motion, victim, expected) in [
            (6, 1, "chase:1:4:0.5"),
            (6, 0, "chase:0:4:0.5"),
            (7, 0, "move-home"),
        ] {
            let mut command = step(20, [motion, victim, 0, 0]);
            command.position = [4.0, 0.0, 0.0, 0.5];
            assert_eq!(
                source
                    .compile_command(&command, &mut Default::default(), &HashSet::new())
                    .unwrap(),
                expected
            );
            assert_eq!(
                compiled(&source, &[command]).unwrap(),
                [format!("source>optional-selected,{expected}")]
            );
        }
    }

    /// Niby follows Impsy three yards behind its facing (generic script 14469 at 26 seconds); the
    /// Deeprun Rat's negative angle (creature_ai_scripts 1301601) picks one at random.
    #[test]
    fn both_compilers_follow_the_target_at_the_authored_offset_and_angle() {
        let source = source();
        let compile = |c: &Command| {
            source.compile_command(c, &mut super::super::Compiled::default(), &HashSet::new())
        };
        for (offset, angle, motion) in [
            (3.0, 0.0, "follow:3:0"),
            (2.0, 1.57, "follow:2:1.57"),
            (5.0, -1.0, "follow:5:random"),
        ] {
            let mut command = step(20, [15, 0, 0, 0]);
            command.position[0] = offset;
            command.position[3] = angle;
            assert_eq!(compile(&command).unwrap(), motion);
            assert_eq!(
                compiled(&source, &[command]).unwrap(),
                [format!("source>optional-selected,{motion}")]
            );
        }
        for (offset, angle) in [(-1.0, 0.0), (f32::NAN, 0.0), (3.0, f32::INFINITY)] {
            let mut command = step(20, [15, 0, 0, 0]);
            command.position[0] = offset;
            command.position[3] = angle;
            assert!(compile(&command).is_err());
            assert!(compiled(&source, &[command]).is_err());
        }
        // The follower must be a creature.
        let mut swapped = step(20, [15, 0, 0, 0]);
        swapped.flags = SWAP_FINAL;
        assert!(compiled(&source, &[swapped]).is_err());
    }

    #[test]
    fn mana_surge_keeps_its_guarded_wander_after_the_summon() {
        let mut source = source();
        source.evaluable.insert(117);
        source.world.summoned_gameobjects.insert(28294);
        let mut wander = step(20, [1, 0, 0, 0]);
        wander.flags = TARGET_SELF;
        wander.condition = 117;
        wander.position[0] = 8.0;
        source
            .delayed
            .insert("generic_scripts", BTreeMap::from([(6550, vec![wander])]));
        let mut summon = step(10, [6550, 60000, 0, 0]);
        summon.delay = 10;
        summon.ints = [0, 6550, -1, 2];
        summon.position = [-4019.22, -3383.91, 38.2265, 0.0];
        start_from(
            &mut source,
            ScriptTable::Event,
            1653,
            vec![step(9, [28294, 200, 0, 0]), summon],
        );
        let entries = HashSet::from([6550]);
        let (plan, _) = source.assemble(&entries, &entries);
        assert!(plan.scripts.contains(&(ScriptTable::Event, 1653)));
        assert!(plan.relay_definition_rows.iter().any(|row| {
            row.starts_with("6550@")
                && row.contains("source>source,skip-unless:117")
                && row.contains("source>source,push-idle:random-home:8")
        }));
    }

    #[test]
    fn wildhammer_message_keeps_falstads_line_and_flags_the_player() {
        let mut source = source();
        spoken(&mut source, 10009);
        source.world.creature_spawns.insert(92849, 5635);
        let mut line = step(0, [0; 4]);
        line.ints[0] = 10009;
        line.target = 11;
        line.target_params = [92849, 0];
        line.flags = SWAP_FINAL;
        let flag = step(86, [1, 0, 0, 0]);
        let script = compile_script(
            &source,
            &HashSet::from([5635]),
            ScriptTable::Event,
            8608,
            &[line, flag.clone()],
        )
        .unwrap();
        assert!(script
            .steps
            .iter()
            .any(|s| s.ends_with(">source,talk:10009")));
        assert!(script
            .steps
            .iter()
            .any(|s| s.ends_with("source>optional-selected,set-pvp:1")));
        let direct = source
            .compile_command(
                &flag,
                &mut super::super::Compiled::default(),
                &HashSet::new(),
            )
            .unwrap();
        assert_eq!(direct, "set-pvp:1:provided");
    }

    #[test]
    fn teleport_keeps_the_source_pose_and_refuses_unsupported_options() {
        let source = source();
        let mut c = step(6, [0; 4]);
        c.position = [2942.58, -1390.09, 167.421, 4.2586];
        let direct = |c: &Command| {
            source.compile_command(c, &mut super::super::Compiled::default(), &HashSet::new())
        };
        assert_eq!(
            direct(&c).unwrap(),
            "teleport:0:2942.58:-1390.09:167.421:4.2586"
        );
        c.longs[0] = 409;
        c.flags = SWAP_INITIAL;
        assert_eq!(
            compiled_for(&source, ScriptTable::Gossip, c.clone()).unwrap(),
            "selected>source,teleport:409:2942.58:-1390.09:167.421:4.2586"
        );
        c.flags = 0;
        c.longs[1] = 1;
        let finding = "command:6:unsupported-teleport-options:1";
        assert_eq!(direct(&c).unwrap_err(), finding);
        assert_eq!(compiled(&source, &[c]).unwrap_err(), finding);
    }

    #[test]
    fn aura_overrides_and_the_chosen_caster_survive_both_compilers() {
        let source = source();
        for flags in [1, 2, 4, 7, 15] {
            let mut c = step(74, [42, flags, 0, 0]);
            c.target = 1;
            let aura = format!("add-aura:42:flags.{flags}");
            assert_eq!(
                source
                    .compile_command(&c, &mut Default::default(), &HashSet::new())
                    .unwrap(),
                format!("{aura}:opponent")
            );
            assert!(compiled(&source, &[c]).unwrap()[0].ends_with(&aura));
        }
    }

    #[test]
    fn add_aura_keeps_the_source_recipient_and_target_caster() {
        let mut source = source();
        source.spells.extend([28313, 11048, 16609]);
        source.world.creature_spawns.insert(45707, 8856);
        let direct = |c: &Command| {
            source.compile_command(c, &mut super::super::Compiled::default(), &HashSet::new())
        };
        let absent = step(74, [33006, 0, 0, 0]);
        assert_eq!(
            compiled(&source, &[absent, step(74, [16609, 0, 0, 0])]).unwrap(),
            ["source>optional-selected,add-aura:16609:0"]
        );
        let mut fear = step(74, [28313, 8, 0, 0]);
        fear.flags = TARGET_SELF;
        assert_eq!(direct(&fear).unwrap(), "add-aura:28313:1");
        assert_eq!(
            compiled(&source, &[fear]).unwrap(),
            ["source>source,add-aura:28313:1"]
        );
        let mut spybot = step(74, [11048, 0, 0, 0]);
        spybot.flags = SWAP_FINAL;
        spybot.target = 11;
        spybot.target_params = [45707, 0];
        let guid = crate::world_import::world_guid(8856, 45707);
        assert_eq!(
            compiled(&source, &[spybot]).unwrap(),
            [format!("creature-guid:{guid}>source,add-aura:11048:0")]
        );
        let blessing = step(74, [16609, 0, 0, 0]);
        assert_eq!(direct(&blessing).unwrap(), "add-aura:16609:0:provided");
        assert_eq!(
            compiled_for(&source, ScriptTable::Generic, blessing).unwrap(),
            "source>optional-selected,add-aura:16609:0"
        );
        let mut swapped = step(74, [42, 0, 0, 0]);
        swapped.flags = SWAP_INITIAL;
        assert_eq!(direct(&swapped).unwrap(), "add-aura:42:0:source.provided");
        assert!(compiled_for(&source, ScriptTable::GameObject, swapped.clone()).is_err());
        assert_eq!(
            compiled_for(&source, ScriptTable::Gossip, swapped).unwrap(),
            "selected>source,add-aura:42:0"
        );
        for mut invalid in [step(74, [33006, 0, 0, 0]), step(74, [42, 16, 0, 0])] {
            invalid.flags = TARGET_SELF;
            assert!(direct(&invalid).is_err());
            assert!(compiled(&source, &[invalid]).is_err());
        }
    }

    /// Quest end script 985: Terenthis channels at 20 seconds, stops with `withDelayed` at 23 and
    /// speaks again at 24. The interruption no longer hides the rest of the dialogue.
    #[test]
    fn a_delayed_interruption_keeps_the_later_quest_end_dialogue() {
        let mut source = source();
        spoken(&mut source, 1246);
        spoken(&mut source, 1230);
        let mut before = step(0, [0; 4]);
        before.delay = 20;
        before.ints[0] = 1246;
        let mut channel = step(15, [42, 0, 0, 0]);
        channel.delay = 20;
        let mut stop = step(5, [1, 0, 0, 0]);
        stop.delay = 23;
        let mut after = step(0, [0; 4]);
        after.delay = 24;
        after.ints[0] = 1230;
        let script = compile_script(
            &source,
            &HashSet::new(),
            ScriptTable::QuestEnd,
            985,
            &[before, channel, stop, after],
        )
        .unwrap();
        let steps: Vec<_> = script
            .steps
            .iter()
            .filter(|step| !step.contains("failure-policy"))
            .map(|step| {
                let fields: Vec<_> = step.splitn(4, ',').collect();
                (fields[0].to_owned(), fields[3].to_owned())
            })
            .collect();
        assert_eq!(steps.len(), 4);
        assert_eq!(
            steps[2],
            (
                "23000".into(),
                "source>optional-selected,interrupt-casts:0:delayed".into()
            )
        );
        assert_eq!(steps[3].0, "24000");
        assert!(steps[3].1.ends_with("talk:1230"), "{:?}", steps[3]);
        assert_eq!(script.texts, BTreeSet::from([1230, 1246]));
    }

    #[test]
    fn both_compilers_interrupt_the_source_and_validate_the_optional_spell() {
        let source = source();
        let compile = |c: &Command| {
            source.compile_command(c, &mut super::super::Compiled::default(), &HashSet::new())
        };
        for spell in [0, 42] {
            let mut command = step(5, [0, spell, 0, 0]);
            command.flags = TARGET_SELF;
            let instruction = format!("interrupt-casts:{spell}");
            assert_eq!(
                compiled(&source, std::slice::from_ref(&command)).unwrap(),
                [format!("source>source,{instruction}")]
            );
            command.flags = SWAP_FINAL;
            assert_eq!(
                compiled(&source, std::slice::from_ref(&command)).unwrap(),
                [format!("selected>source,{instruction}")]
            );
            command.flags = 0;
            command.target = 1;
            assert_eq!(compile(&command).unwrap(), instruction);
            command.flags = SWAP_FINAL;
            assert!(compile(&command).is_err());
        }
        let command = step(5, [0, 99, 0, 0]);
        assert!(compile(&command).is_err());
        assert!(compiled(&source, &[command]).is_err());
        // Terenthis stops his channel with `withDelayed` set (quest end script 985).
        for (with_delayed, spell) in [(1, 0), (7, 42)] {
            let mut command = step(5, [with_delayed, spell, 0, 0]);
            command.flags = TARGET_SELF;
            let instruction = format!("interrupt-casts:{spell}:delayed");
            assert_eq!(
                compiled(&source, std::slice::from_ref(&command)).unwrap(),
                [format!("source>source,{instruction}")]
            );
            command.flags = 0;
            command.target = 1;
            assert_eq!(compile(&command).unwrap(), instruction);
        }
    }

    #[test]
    fn both_compilers_keep_the_source_combat_switches_pulse_and_help_radius() {
        let source = source();
        let compile = |c: &Command| {
            source.compile_command(c, &mut super::super::Compiled::default(), &HashSet::new())
        };
        for (kind, value, native, relay) in [
            (42, 0, "auto-attack:0", "melee:0"),
            (43, 1, "combat-movement:1", "combat-movement:1"),
            (49, 0, "zone-combat-refresh", "zone-combat:0"),
            (49, 1, "zone-combat", "zone-combat:1"),
            (50, 99, "help:17", "help:17"),
            (51, 2, "sheath:2", "sheath:2"),
            (52, 1, "lethal-floor:on", "lethal-floor:1"),
            (56, 0, "remove-guardians:0", "remove-guardians:0"),
            (88, 0, "command-state:stay", "command-state:stay"),
            (88, 1, "command-state:follow", "command-state:follow"),
            (88, 2, "command-state:attack", "command-state:attack"),
            (88, 3, "command-state:dismiss", "command-state:dismiss"),
        ] {
            let mut command = step(kind, [value, 0, 0, 0]);
            command.position[0] = 17.0;
            assert_eq!(
                compiled(&source, std::slice::from_ref(&command)).unwrap(),
                [format!("source>optional-selected,creature-control:{relay}")]
            );
            command.target = 1;
            assert_eq!(compile(&command).unwrap(), native);
            command.flags = SWAP_INITIAL;
            assert!(compile(&command).is_err());
        }
        let percent = step(52, [1, 1, 0, 0]);
        assert_eq!(compile(&percent).unwrap(), "lethal-floor-percent:1");
        assert!(compiled(&source, &[percent]).unwrap()[0].ends_with("health-floor-percent:1"));
        for invalid in [
            step(51, [3, 0, 0, 0]),
            step(52, [2, 0, 0, 0]),
            step(52, [101, 1, 0, 0]),
            step(88, [4, 0, 0, 0]),
            step(88, [256, 0, 0, 0]),
        ] {
            assert!(compile(&invalid).is_err());
            assert!(compiled(&source, &[invalid]).is_err());
        }
        let mut invalid = step(50, [0; 4]);
        for radius in [-1.0, 1.5, f32::NAN, f32::INFINITY, u32::MAX as f32] {
            invalid.position[0] = radius;
            assert!(compile(&invalid).is_err());
            assert!(compiled(&source, std::slice::from_ref(&invalid)).is_err());
        }
    }

    #[test]
    fn both_compilers_keep_spell_list_weights_and_clear_on_a_miss() {
        let mut source = source();
        source.spell_lists.extend([11, 22]);
        let mut command = step(55, [11, 0, 22, 0]);
        command.ints = [20, 10, 40, 0];
        let compile = |c: &Command| {
            source.compile_command(c, &mut super::super::Compiled::default(), &HashSet::new())
        };
        let encoded = compile(&command).unwrap();
        let expected = [vec![11; 20], vec![0; 10], vec![22; 40], vec![0; 30]].concat();
        assert_eq!(encoded, format!("spell-list:{}", joined(&expected)));
        assert_eq!(
            compiled(&source, std::slice::from_ref(&command)).unwrap(),
            [format!("source>optional-selected,{encoded}")]
        );
        command.target = 1;
        assert_eq!(compile(&command).unwrap(), encoded);
        command.flags = SWAP_INITIAL;
        assert!(compile(&command).is_err());
        command.flags = 0;
        for weights in [[-1, 0, 40, 0], [0, 0, 40, 0], [61, 0, 40, 0]] {
            command.ints = weights;
            assert!(compile(&command).is_err());
        }
        command.ints = [20, 0, 40, 0];
        command.longs[0] = 99;
        assert!(compile(&command).is_err());
        assert!(compiled(&source, &[command]).is_err());
    }

    #[test]
    fn uldaman_altar_events_bind_only_their_own_set_data_commands() {
        let mut source = source();
        for (event, field, name) in [(2228, 1, "stone-keepers"), (2268, 2, "archaedas")] {
            let begin = step(37, [field, 1, 0, 0]);
            start_from(&mut source, ScriptTable::Event, event, vec![begin.clone()]);
            for (table, command) in [
                (ScriptTable::Generic, begin),
                (ScriptTable::Event, step(37, [3 - field, 1, 0, 0])),
                (ScriptTable::Event, step(37, [field, 3, 0, 0])),
                (ScriptTable::Event, step(37, [field, 1, 1, 0])),
            ] {
                assert!(
                    compile_script(&source, &HashSet::new(), table, event, &[command]).is_err()
                );
            }
            let (plan, _) = source.assemble(&HashSet::new(), &HashSet::new());
            assert!(plan.scripts.contains(&(ScriptTable::Event, event)));
            let id = ScriptTable::Event.relay_id(event).unwrap();
            assert!(plan.relay_definition_rows.iter().any(|row| {
                row.starts_with(&format!("{id}@"))
                    && row.ends_with(&format!(
                        "0,0,1,source>optional-selected,notify-encounter:uldaman-{name}:begin"
                    ))
            }));
        }
    }

    #[test]
    fn mizzle_keeps_the_tribute_completion_guard() {
        let mut source = source();
        source.evaluable.insert(5740);
        let mut award = step(37, [6, 3, 0, 0]);
        award.condition = 5740;
        let compile = |command| {
            compile_script(
                &source,
                &HashSet::new(),
                ScriptTable::Gossip,
                574000,
                &[command],
            )
        };
        let script = compile(award.clone()).unwrap();
        assert!(script.steps[1].ends_with(",skip-unless:5740"));
        assert!(script.steps[2].ends_with(",notify-encounter:dire-maul-gordok-tribute:complete"));
        award.condition = 0;
        assert!(compile(award).is_err());
    }

    #[test]
    fn doomrel_challenge_keeps_the_speech_and_tomb_start_together() {
        let mut source = source();
        spoken(&mut source, 4894);
        let mut say = step(0, [0; 4]);
        say.ints[0] = 4894;
        let begin = step(37, [3, 1, 0, 0]);
        let script = compile_script(
            &source,
            &HashSet::new(),
            ScriptTable::Gossip,
            1947,
            &[say, begin],
        )
        .unwrap();
        assert!(script.steps[1].ends_with(",talk:4894"));
        assert!(script.steps[2].ends_with(",notify-encounter:blackrock-depths-tomb-of-seven:begin"));
        for (table, id, field) in [
            (ScriptTable::QuestStart, 1947, 3),
            (ScriptTable::Gossip, 1948, 3),
            (ScriptTable::Gossip, 1947, 4),
        ] {
            assert!(compile_script(
                &source,
                &HashSet::new(),
                table,
                id,
                &[step(37, [field, 1, 0, 0])],
            )
            .is_err());
        }
    }

    #[test]
    fn summoned_givers_start_water_spirit_paths_and_create_the_spectral_lockbox() {
        let mut source = source();
        let start = ScriptTable::QuestStart;
        source
            .world
            .quests
            .creature
            .extend([(start, 96), (start, 2701)]);
        source.world.creature_spawns.insert(11006, 6748);
        source.world.gameobject_templates.extend([141980, 141981]);
        let mut giver = step(60, [2, 2, 0, 0]);
        giver.ints[1] = 5895;
        giver.delay = 12;
        let mut spirit = step(60, [1, 2, 0, 0]);
        spirit.delay = 13;
        spirit.ints[0] = 11006;
        spirit.target = 11;
        spirit.target_params = [11006, 0];
        spirit.flags = SWAP_FINAL;
        let entries = HashSet::from([5895, 6748, 7750]);
        let water = compile_script(&source, &entries, start, 96, &[giver, spirit]).unwrap();
        assert!(water
            .steps
            .iter()
            .any(|s| s.starts_with("12000,") && s.ends_with("start-waypoints:2:2:0:0:0:5895")));
        assert!(water.steps.iter().any(|s| s.starts_with("13000,")
            && s.contains("creature-guid:")
            && s.ends_with("start-waypoints:1:2:0:0:11006:0")));
        let objects = [141980, 141981].map(|entry| step(76, [entry, 300, 0, 0]));
        let lockbox = compile_script(&source, &entries, start, 2701, &objects).unwrap();
        for entry in [141980, 141981] {
            assert!(lockbox
                .steps
                .iter()
                .any(|s| s.contains(&format!("summon-object:{entry}:300:"))));
        }
    }

    #[test]
    fn a_quest_start_script_keeps_its_commands_in_order_with_their_delays() {
        let mut source = source();
        spoken(&mut source, 55);
        let mut say = step(0, [0; 4]);
        say.ints[0] = 55;
        let mut wave = step(1, [3, 0, 0, 0]);
        wave.delay = 2;
        let mut credit = step(7, [41, 0, 0, 0]);
        credit.delay = 5;
        start_from(
            &mut source,
            ScriptTable::QuestStart,
            77,
            vec![say, wave, credit],
        );
        let (plan, _) = source.assemble(&HashSet::from([100]), &HashSet::from([100]));
        assert_eq!(
            plan.scripts,
            BTreeSet::from([(ScriptTable::QuestStart, 77)])
        );
        let row = &plan.relay_definition_rows[0];
        let relay_id = ScriptTable::QuestStart.relay_id(77).unwrap();
        assert!(row.starts_with(&format!("{relay_id}@")), "{row}");
        assert_eq!(
            steps_of(row),
            "0,0,0,source>source,failure-policy:continue\
             ~0,0,1,source>optional-selected,talk:55\
             ~2000,0,3,source>optional-selected,emote:3\
             ~5000,0,5,source>optional-selected,creature-control:script-quest-event:41:0:0"
        );
        assert_eq!(plan.quest_event_entries, BTreeSet::from([41]));
        assert_eq!(plan.broadcast_rows.len(), 1);
    }

    // vmangos `Unit::HandleEmote` clears UNIT_NPC_EMOTESTATE for emote 0.
    #[test]
    fn an_emote_of_zero_clears_the_state_and_can_be_one_random_choice() {
        let source = source();
        for (choices, expected) in [([0; 4], "emote:0"), ([0, 10, 0, 0], "emote:0.10")] {
            assert_eq!(
                compiled(&source, &[step(1, choices)]).unwrap(),
                [format!("source>optional-selected,{expected}")]
            );
        }
    }

    #[test]
    fn a_targeted_response_keeps_its_script_delay_before_the_creature_turns() {
        let mut response = step(1, [11, 0, 0, 0]);
        response.ints[0] = 1;
        response.delay = 2;
        let script = compile_script(
            &source(),
            &HashSet::new(),
            ScriptTable::Generic,
            132801,
            &[response],
        )
        .unwrap();
        assert_eq!(
            script.steps[1],
            "2000,0,1,source>optional-selected,targeted-emote:11"
        );
        assert_eq!(script.scheduled, 4);
    }

    #[test]
    fn a_command_the_module_cannot_run_refuses_the_whole_script() {
        let mut source = source();
        start_from(
            &mut source,
            ScriptTable::QuestEnd,
            9,
            vec![step(28, [8, 0, 0, 0]), step(17, [5, 1, 0, 0])],
        );
        let (plan, manifest) = source.assemble(&HashSet::from([100]), &HashSet::from([100]));
        assert!(plan.relay_definition_rows.is_empty());
        assert!(plan.scripts.is_empty());
        let relay_id = ScriptTable::QuestEnd.relay_id(9).unwrap();
        assert_eq!(
            manifest["scripts"]["quest_end_scripts"]["unsupported"][0],
            serde_json::json!({
                "id": 9,
                "reason": format!("script:{relay_id}:command:17:missing-item"),
            })
        );
    }

    #[test]
    fn a_script_runs_only_when_every_script_it_starts_runs() {
        let mut source = source();
        let mut start = step(39, [20, 0, 0, 0]);
        start.ints[0] = 100;
        start_from(&mut source, ScriptTable::Gossip, 30, vec![start]);
        source.delayed.insert(
            "generic_scripts",
            BTreeMap::from([(20, vec![step(17, [5, 1, 0, 0])])]),
        );
        let (plan, _) = source.assemble(&HashSet::from([100]), &HashSet::from([100]));
        assert!(plan.scripts.is_empty());
        assert!(plan.relay_definition_rows.is_empty());

        source
            .delayed
            .get_mut("generic_scripts")
            .unwrap()
            .insert(20, vec![step(28, [3, 0, 0, 0])]);
        let (plan, _) = source.assemble(&HashSet::from([100]), &HashSet::from([100]));
        assert_eq!(plan.scripts, BTreeSet::from([(ScriptTable::Gossip, 30)]));
        let ids = plan
            .relay_definition_rows
            .iter()
            .map(|row| row.split('@').next().unwrap().parse::<u32>().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(ids, [20, ScriptTable::Gossip.relay_id(30).unwrap()]);
    }

    fn compiled_for(
        source: &Source,
        table: ScriptTable,
        command: Command,
    ) -> Result<String, String> {
        compile_script(source, &HashSet::from([100]), table, 5, &[command]).map(|script| {
            script
                .steps
                .iter()
                .filter(|step| !step.contains("failure-policy"))
                .map(|step| step.splitn(4, ',').nth(3).unwrap())
                .collect::<Vec<_>>()
                .join("~")
        })
    }

    #[test]
    fn kodo_gossip_checks_the_swapped_pair_before_removing_the_players_aura() {
        let mut source = source();
        script_conditions(&mut source, "(18172,1,18172,0,0,0,2)");
        source.spells.insert(18172);
        let mut credit = aimed(83, [0; 4], (0, [0; 2]), SWAP_INITIAL);
        credit.condition = 18172;
        let mut remove = aimed(14, [18172, 0, 0, 0], (0, [0; 2]), SWAP_INITIAL);
        remove.delay = 1;
        let script = compile_script(
            &source,
            &HashSet::new(),
            ScriptTable::Gossip,
            3650,
            &[credit, remove],
        )
        .unwrap();
        assert_eq!(
            script.steps[1..],
            [
                "0,0,0,selected>source,skip-unless:18172",
                "0,0,1,selected>source,creature-control:talk-credit",
                "1000,0,3,selected>source,creature-control:remove-aura:18172"
            ]
        );
    }

    #[test]
    fn missing_gossip_aura_does_not_suppress_rabines_line_or_create_an_empty_relay() {
        let mut source = source();
        spoken(&mut source, 9545);
        let mut talk = step(0, [0; 4]);
        talk.ints[0] = 9545;
        let aura = aimed(74, [33006, 0, 0, 0], (0, [0; 2]), SWAP_INITIAL);
        let script = compile_script(
            &source,
            &HashSet::new(),
            ScriptTable::Gossip,
            5767,
            &[aura, talk],
        )
        .unwrap();
        assert_eq!(script.steps.len(), 2);
        assert!(script.steps[1].ends_with(",talk:9545"));
        assert_eq!(
            compiled_for(&source, ScriptTable::Gossip, step(74, [33031, 0, 0, 0])).unwrap_err(),
            "no-loadable-commands"
        );
    }

    #[test]
    fn object_quest_givers_keep_their_own_flags_speech_children_and_group_credit() {
        let mut source = placed();
        let end = ScriptTable::QuestEnd;
        let start = ScriptTable::QuestStart;
        source
            .world
            .quests
            .gameobject
            .extend([(end, 5), (start, 5)]);
        spoken(&mut source, 6553);
        let mut talk = step(0, [0; 4]);
        talk.ints[0] = 6553;
        assert_eq!(
            compiled_for(&source, end, talk).unwrap(),
            "source>optional-selected,talk:6553"
        );
        let flags = step(4, [9, 16, 1, 0]);
        assert_eq!(
            compiled_for(&source, end, flags.clone()).unwrap(),
            "source>optional-selected,modify-go-flags:16:add"
        );
        assert!(compiled_for(&source, start, launch_script(100))
            .unwrap()
            .contains("start-choices:100"));
        assert_eq!(
            compiled_for(&source, start, step(7, [41, 0, 1, 0])).unwrap(),
            "source>optional-selected,creature-control:script-quest-event:41:0:1"
        );
        assert!(compiled_for(&source, start, step(28, [8, 0, 0, 0])).is_err());
        source.world.quests.creature.insert((end, 5));
        assert!(compiled_for(&source, end, flags).is_err());
    }

    #[test]
    fn thandol_span_checks_the_object_and_player_before_summoning() {
        let mut source = source();
        script_conditions(&mut source, "(390,20,4062,50,0,0,1)");
        source
            .world
            .quests
            .gameobject
            .insert((ScriptTable::QuestStart, 632));
        let mut summon = step(10, [4062, 300000, 0, 0]);
        summon.condition = 390;
        summon.ints = [0, 63101, -1, 1];
        summon.position = [-2370.93, -2523.82, 74.639, 2.56563];
        let script = compile_script(
            &source,
            &HashSet::from([4062]),
            ScriptTable::QuestStart,
            632,
            &[summon],
        )
        .unwrap();
        assert_eq!(
            script.steps[1],
            "0,0,0,source>optional-selected,skip-unless:390"
        );
        assert!(script.steps[2].starts_with("0,0,1,source>optional-selected,summon:4062:"));
        assert_eq!(script.dependencies, [63101]);
    }

    #[test]
    fn delayed_quest_commands_keep_the_percentage_floor_and_service_flags() {
        let source = source();
        assert_eq!(
            compiled_for(&source, ScriptTable::QuestStart, step(52, [5, 1, 0, 0])).unwrap(),
            "source>optional-selected,health-floor-percent:5"
        );
        for mask in [6, 7, 19] {
            assert_eq!(
                compiled_for(&source, ScriptTable::QuestEnd, step(4, [147, mask, 2, 0])).unwrap(),
                format!("source>optional-selected,modify-npc-flags:{mask}:remove")
            );
        }
    }

    #[test]
    fn object_options_credit_the_player_without_reversing_later_commands() {
        let mut source = source();
        let table = ScriptTable::Gossip;
        for text in 9446..=9448 {
            spoken(&mut source, text);
        }
        for (id, quest, distance) in [
            (2177, 4285, 50),
            (2178, 4287, 50),
            (2179, 4288, 50),
            (574301, 7482, 0),
            (574302, 7481, 0),
        ] {
            source.world.gossip.object_options.insert(id);
            source.quests.insert(quest);
            let mut commands = vec![step(7, [quest, distance, 0, 0])];
            if distance == 0 {
                let mut start = step(61, [quest, 20, 0, 0]);
                start.delay = 1;
                start.flags = ABORT_ON_FAILURE;
                commands.push(start);
                for (delay, text, angle) in [
                    (2, 0, 0.7),
                    (4, 9446, 0.0),
                    (7, 9447, 0.0),
                    (13, 9448, 0.0),
                    (20, 0, 3.07178),
                ] {
                    let (kind, mode) = if text == 0 { (35, 1) } else { (0, 0) };
                    let mut lorekeeper =
                        aimed(kind, [mode, 0, 0, 0], (10, [14368, 20]), SWAP_FINAL);
                    lorekeeper.delay = delay;
                    lorekeeper.ints[0] = text;
                    lorekeeper.position[3] = angle;
                    commands.push(lorekeeper);
                }
            }
            let script =
                compile_script(&source, &HashSet::from([14368]), table, id, &commands).unwrap();
            assert_eq!(script.quests, BTreeSet::from([quest]));
            assert_eq!(
                script.steps[1],
                format!("0,0,1,source>optional-selected,creature-control:script-quest-event:{quest}:{distance}:0")
            );
            if distance == 0 {
                assert_eq!(
                    script.steps[3],
                    format!(
                        "1000,0,3,source>optional-selected,map-event:61:{quest}:20:0:0:0:0:0:0"
                    )
                );
                assert_eq!(script.texts, BTreeSet::from([9446, 9447, 9448]));
                assert!(script
                    .steps
                    .last()
                    .unwrap()
                    .contains("nearby-creature:14368:20>source,face-orientation:"));
            }
        }
    }

    #[test]
    fn object_option_checks_the_same_pair_for_the_condition_and_quest_credit() {
        let mut source = source();
        source.world.gossip.object_options.insert(5);
        source.evaluable.insert(985);
        let mut command = step(7, [41, 50, 0, 0]);
        command.condition = 985;
        assert_eq!(
            compiled_for(&source, ScriptTable::Gossip, command).unwrap(),
            "source>optional-selected,skip-unless:985~source>optional-selected,creature-control:script-quest-event:41:50:0"
        );
    }

    #[test]
    fn wrenix_conjures_keep_the_apparatus_as_the_triggered_cast_target() {
        let mut source = source();
        source.spells.extend([9977, 9949]);
        for (id, spell) in [(52401, 9977), (52402, 9949)] {
            // Menu 524 is shared by creature 7166 and game object 123311.
            source.world.gossip.creature.insert(id);
            source.world.gossip.object_options.insert(id);
            let cast = |spell, flags| {
                compile_script(
                    &source,
                    &HashSet::new(),
                    ScriptTable::Gossip,
                    id,
                    &[step(15, [spell, flags, 0, 0])],
                )
            };
            assert_eq!(
                cast(spell, 2).unwrap().steps[1],
                format!("0,0,1,source>optional-selected,cast-options:{spell}:1:0:0:0:0")
            );
            for rejected in [cast(42, 2), cast(spell, 0)] {
                assert!(matches!(rejected, Err(reason) if reason == "command:15:target-kind"));
            }
        }
    }

    #[test]
    fn gameobject_gossip_compiles_for_each_starting_pair() {
        let mut source = source();
        let credit = step(8, [15664, 0, 0, 0]);
        source.world.gossip.object_options.insert(5);
        assert!(compiled_for(&source, ScriptTable::Gossip, credit.clone()).is_ok());
        source.world.gossip.object_greetings.insert(5);
        assert!(compiled_for(&source, ScriptTable::Gossip, credit).is_ok());
        assert_eq!(
            compiled_for(&source, ScriptTable::Gossip, step(7, [41, 20, 1, 0])).unwrap(),
            "source>optional-selected,creature-control:script-quest-event:41:20:1"
        );
        assert!(compiled_for(&source, ScriptTable::Gossip, step(54, [1, 2, 0, 0])).is_ok());
    }

    #[test]
    fn gameobject_commands_keep_swapped_searches_spawn_guids_and_respawn_seconds() {
        let mut source = source();
        source.world.gameobject_templates.extend([149433, 177784]);
        source
            .world
            .gameobject_spawns
            .extend([(17087, 149433), (33531, 177784)]);
        source
            .world
            .object_types
            .extend([(149433, (1, 0)), (177784, (1, 0))]);
        let direct =
            |c: &Command| source.compile_command(c, &mut Default::default(), &HashSet::new());
        let delayed = |c| compiled_for(&source, ScriptTable::Generic, c);
        let mut open = step(80, [0; 4]);
        open.flags = SWAP_FINAL;
        open.target = 13;
        open.target_params = [149433, 100];
        assert_eq!(
            direct(&open).unwrap(),
            "gameobject:nearby-gameobject:149433:100>set-go-state:0"
        );
        assert_eq!(
            delayed(open.clone()).unwrap(),
            "nearby-gameobject:149433:100>source,set-go-state:0"
        );
        open.longs[0] = 3;
        assert!(direct(&open).is_err());
        assert!(delayed(open).is_err());

        let mut nearby = step(81, [0; 4]);
        nearby.target = 13;
        nearby.target_params = [177784, 20];
        assert_eq!(
            direct(&nearby).unwrap(),
            "gameobject:nearby-gameobject:177784:20>despawn-go:0:0"
        );
        let spawn = crate::world_import::go_guid(17087);
        let mut despawn = step(81, [17087, 41, 0, 0]);
        despawn.flags = SWAP_FINAL;
        assert_eq!(
            direct(&despawn).unwrap(),
            format!("gameobject:source>despawn-go:{spawn}:41")
        );
        assert_eq!(
            delayed(despawn).unwrap(),
            format!("source>optional-selected,despawn-go:{spawn}:41")
        );
        let load = step(82, [33531, 0, 0, 0]);
        let guid = crate::world_import::go_guid(33531);
        assert_eq!(
            direct(&load).unwrap(),
            format!("gameobject:source>load-gameobject:{guid}")
        );
        assert_eq!(
            delayed(load).unwrap(),
            format!("source>optional-selected,load-gameobject:{guid}")
        );
        for invalid in [
            step(81, [99, 0, 0, 0]),
            step(82, [0; 4]),
            step(82, [99, 0, 0, 0]),
        ] {
            assert!(direct(&invalid).is_err());
            assert!(delayed(invalid).is_err());
        }
    }

    #[test]
    fn both_compilers_keep_home_modes_and_default_motion_parameters() {
        let source = source();
        for (kind, longs, encoded) in [
            (34, [0; 4], "set-home:314.867:90.3021:101.646:0"),
            (34, [1, 0, 0, 0], "set-home:current"),
            (34, [2, 0, 0, 0], "set-home:reset"),
            (67, [1, 1, 5, 0], "default-movement:1:random:5"),
            (67, [1, 0, 8, 0], "default-movement:0:random:8"),
            (67, [2, 0, 8, 0], "default-movement:0:patrol"),
        ] {
            let mut command = step(kind, longs);
            command.position = [314.867, 90.3021, 101.646, 0.0];
            let compile =
                |c: &Command| source.compile_command(c, &mut Default::default(), &HashSet::new());
            let delayed = |c| compiled_for(&source, ScriptTable::CreatureMovement, c);
            assert_eq!(compile(&command).unwrap(), encoded);
            assert_eq!(
                delayed(command.clone()).unwrap(),
                format!("source>optional-selected,{encoded}")
            );
            command.longs[0] = 3;
            assert!(compile(&command).is_err());
            assert!(delayed(command).is_err());
        }
    }

    #[test]
    fn home_and_evade_can_fall_back_to_the_creature_target() {
        let source = source();
        let mut command = step(34, [1, 0, 0, 0]);
        command.flags = SWAP_FINAL;
        assert_eq!(
            compiled_for(&source, ScriptTable::Gossip, command.clone()).unwrap(),
            "selected>source,set-home:current"
        );
        command.kind = 67;
        assert!(compiled_for(&source, ScriptTable::Gossip, command).is_err());
        for (kind, data, action) in [(33, 0, "evade:0"), (20, 7, "move-home")] {
            let command = aimed(kind, [data, 0, 0, 0], (0, [0; 2]), SWAP_FINAL);
            assert_eq!(
                compiled_for(&source, ScriptTable::Gossip, command.clone()).unwrap(),
                format!("selected>source,{action}")
            );
            assert!(compiled_for(&source, ScriptTable::AreaTrigger, command).is_err());
        }
    }

    #[test]
    fn selarin_walks_and_speaks_to_terenthis_on_both_escort_rewards() {
        let mut source = source();
        let mut commands = Vec::new();
        // Quests 994 and 995 share quest_end_scripts 994. Terenthis remains
        // the source except when the nearby sentinel is selected and swapped.
        for (delay, kind, value, sentinel) in [
            (1, 20, 2, true),
            (9, 0, 1302, true),
            (9, 1, 1, true),
            (12, 25, 0, true),
            (14, 1, 1, false),
            (14, 0, 1305, false),
            (20, 0, 1303, true),
            (20, 1, 1, true),
            (25, 0, 1304, true),
            (25, 1, 1, true),
        ] {
            let args = if kind == 0 { [0; 4] } else { [value, 0, 0, 0] };
            let mut command = if sentinel {
                aimed(kind, args, (10, [3694, 40]), SWAP_FINAL)
            } else {
                step(kind, args)
            };
            command.delay = delay;
            if kind == 0 {
                spoken(&mut source, value);
                command.ints[0] = value as i32;
            }
            commands.push(command);
        }
        start_from(&mut source, ScriptTable::QuestEnd, 994, commands);
        let scripts = Scripts::compile(&source, &HashSet::from([3693, 3694]));
        let quest = &scripts.definitions[&ScriptTable::QuestEnd.relay_id(994).unwrap()];
        assert!(quest
            .steps
            .iter()
            .any(|s| s.ends_with("nearby-creature:3694:40>source,push-waypoints:0:0:0:0:0:0")));
        for line in 1302..=1305 {
            assert!(quest
                .steps
                .iter()
                .any(|s| s.ends_with(&format!("talk:{line}"))));
        }
    }

    #[test]
    fn falfindel_walks_once_and_the_forest_spirits_repeat_the_default_path() {
        let mut source = source();
        spoken(&mut source, 1397);
        let mut walk = step(20, [2, 0, 0, 0]);
        walk.delay = 2;
        let mut say = step(0, [0; 4]);
        say.delay = 3;
        say.ints[0] = 1397;
        let mut restore = step(4, [147, 2, 1, 0]);
        restore.delay = 75;
        start_from(
            &mut source,
            ScriptTable::QuestEnd,
            1059,
            vec![step(4, [147, 2, 2, 0]), walk, say, restore],
        );
        source.scripts.insert(405901, vec![step(20, [2, 1, 0, 0])]);
        let mut spirit = event([405901, 0, 0]);
        spirit.entry = 4059;
        spirit.kind = 1;
        spirit.params = [8000, 10500, 0, 0];
        let entries = HashSet::from([4048, 4059]);
        let scripts = Scripts::compile(&source, &entries);
        let quest = &scripts.definitions[&ScriptTable::QuestEnd.relay_id(1059).unwrap()];
        assert_eq!(
            quest.steps[2],
            "2000,0,3,source>optional-selected,push-waypoints:0:0:0:0:0:0"
        );
        assert!(quest.steps[3].ends_with("talk:1397"));
        let (_, start) = source.compile_event(&spirit, &entries, &scripts).unwrap();
        assert_eq!(start.instructions, ["push-waypoints:0:0:0:1:0:0"]);
        let mut midway = aimed(20, [2, 0, 12, 0], (10, [100, 40]), SWAP_FINAL);
        midway.delay = 1;
        assert_eq!(
            compiled_for(&source, ScriptTable::QuestEnd, midway).unwrap(),
            "nearby-creature:100:40>source,push-waypoints:0:12:0:0:0:0"
        );
    }

    #[test]
    fn pusillin_changes_menu_and_runs_special_path_four_hundred() {
        let mut source = source();
        source.gossip_menus.insert(5710);
        spoken(&mut source, 9349);
        let mut say = step(0, [0; 4]);
        say.ints[0] = 9349;
        let mut run = step(60, [3, 0, 0, 0]);
        run.delay = 1;
        run.ints[1] = 400;
        start_from(
            &mut source,
            ScriptTable::Gossip,
            5709,
            vec![
                say,
                step(4, [147, 1, 2, 0]),
                step(84, [5710, 0, 0, 0]),
                step(25, [1, 0, 0, 0]),
                run,
            ],
        );
        let scripts = Scripts::compile(&source, &HashSet::from([14354]));
        let steps = &scripts.definitions[&ScriptTable::Gossip.relay_id(5709).unwrap()].steps;
        assert!(steps[3].ends_with("5710"));
        assert!(steps[4].ends_with("set-run:1"));
        assert_eq!(
            steps[5],
            "1000,0,9,source>optional-selected,start-waypoints:3:0:0:0:0:400"
        );
    }

    #[test]
    fn both_compilers_keep_the_waypoint_origin_cursor_delay_repeat_and_overrides() {
        let source = source();
        let mut command = step(60, [3, 15, 5000, 1]);
        command.ints = [149701, 149701, 0, 0];
        let encoded = "start-waypoints:3:15:5000:1:149701:149701";
        let compile =
            |c: &Command| source.compile_command(c, &mut Default::default(), &HashSet::new());
        assert_eq!(compile(&command).unwrap(), encoded);
        assert_eq!(
            compiled_for(&source, ScriptTable::CreatureMovement, command.clone()).unwrap(),
            format!("source>optional-selected,{encoded}")
        );
        command.longs[0] = 4;
        assert!(compile(&command).is_err());
        assert!(compiled_for(&source, ScriptTable::CreatureMovement, command).is_err());
    }

    #[test]
    fn inherited_objects_survive_final_swaps_and_require_distinct_users() {
        let source = source();
        for (kind, wire) in [
            (11, "open-door:0:3"),
            (12, "close-door:0:3"),
            (13, "activate-object:use"),
        ] {
            for (flags, pair) in [
                (0, "source>optional-selected"),
                (SWAP_FINAL, "selected>source"),
            ] {
                let command = aimed(kind, [0; 4], (0, [0, 0]), flags);
                assert_eq!(
                    source.compile_command(&command, &mut Default::default(), &HashSet::new()),
                    Ok(format!("{wire}:selected"))
                );
                for table in [
                    ScriptTable::Generic,
                    ScriptTable::GameObject,
                    ScriptTable::Event,
                ] {
                    assert_eq!(
                        compiled_for(&source, table, command.clone()),
                        Ok(format!("{pair},{wire}"))
                    );
                }
                assert!(compiled_for(&source, ScriptTable::CreatureMovement, command).is_err());
            }
        }
    }

    #[test]
    fn lunar_festival_area_scripts_keep_the_firecracker_guard_and_inherited_user() {
        let mut source = source();
        source.evaluable.insert(7779);
        let mut scripts = BTreeMap::new();
        for (parent, child) in [(1589101, 1589103), (1589201, 1589203)] {
            let mut start = step(68, [child, 0, 0, 25]);
            start.delay = 4;
            let mut activate = step(13, [0; 4]);
            activate.condition = 7779;
            scripts.insert(parent, vec![start]);
            scripts.insert(child, vec![activate]);
        }
        source.delayed.insert("generic_scripts", scripts);
        let scripts = Scripts::compile(&source, &HashSet::new());
        for (parent, child) in [(1589101, 1589103), (1589201, 1589203)] {
            assert_eq!(
                scripts.closure([parent]),
                Ok(BTreeSet::from([parent, child]))
            );
            assert_eq!(
                scripts.definitions[&parent].steps[1],
                format!("4000,0,1,source>optional-selected,start-for-all:{child}:0:0:25")
            );
            assert_eq!(
                &scripts.definitions[&child].steps[1..],
                [
                    "0,0,0,source>optional-selected,skip-unless:7779",
                    "0,0,1,source>optional-selected,activate-object:use",
                ]
            );
        }
    }

    #[test]
    fn direct_and_delayed_commands_keep_inherited_objects_after_a_swap() {
        let source = placed();
        let direct =
            |c: &Command| source.compile_command(c, &mut Default::default(), &HashSet::new());
        for (kind, longs, wire) in [
            (80, [2, 0, 0, 0], "set-go-state:2"),
            (81, [0, 41, 0, 0], "despawn-go:0:41"),
            (89, [3, 0, 0, 0], "custom-anim:3"),
        ] {
            for (flags, pair) in [
                (0, "source>optional-selected"),
                (SWAP_FINAL, "selected>source"),
            ] {
                let command = aimed(kind, longs, (0, [0; 2]), flags);
                assert_eq!(direct(&command), Ok(format!("gameobject:selected>{wire}")));
                assert_eq!(
                    compiled_for(&source, ScriptTable::Generic, command),
                    Ok(format!("{pair},{wire}"))
                );
            }
        }
        let reset = aimed(87, [0; 4], (0, [0; 2]), SWAP_FINAL);
        assert_eq!(direct(&reset).unwrap(), "reset-door-or-button:selected");
        assert_eq!(
            compiled_for(&source, ScriptTable::Generic, reset).unwrap(),
            "selected>source,reset-door-or-button"
        );
    }

    #[test]
    fn removal_and_summoning_use_the_final_source_in_both_compilers() {
        let source = placed();
        let direct =
            |c: &Command| source.compile_command(c, &mut Default::default(), &HashSet::new());
        assert_eq!(direct(&step(41, [0; 4])).unwrap(), "remove-object");
        let spawn = crate::world_import::go_guid(700);
        for (kind, longs) in [(41, [0; 4]), (76, [180, 55, 0, 0])] {
            let command = aimed(kind, longs, (14, [700, 0]), SWAP_FINAL);
            let action = if kind == 41 {
                "remove-object".to_owned()
            } else {
                source.summon_object(&command).unwrap()
            };
            assert_eq!(
                direct(&command).unwrap(),
                format!("object-source:gameobject-guid:{spawn}>{action}")
            );
            assert_eq!(
                compiled_for(&source, ScriptTable::Generic, command).unwrap(),
                format!("gameobject-guid:{spawn}>source,{action}")
            );
        }
    }

    #[test]
    fn activation_accepts_a_spellless_trap_with_animation_or_charges() {
        let mut source = placed();
        source.world.object_types.insert(180, (6, 0));
        let command = aimed(13, [0; 4], (14, [700, 0]), SWAP_FINAL);
        let direct = source
            .compile_command(&command, &mut Default::default(), &HashSet::new())
            .unwrap();
        assert!(direct.starts_with("activate-object:use:gameobject-guid:"));
        assert!(compiled_for(&source, ScriptTable::Generic, command)
            .unwrap()
            .ends_with(">source,activate-object:use"));
    }

    #[test]
    fn both_compilers_keep_the_door_timer_and_object_selectors() {
        let mut source = placed();
        source.world.doors.insert(15576);
        source.world.object_types.insert(157923, (0, 0));
        source.world.object_types.insert(170353, (1, 0));
        source.world.object_types.insert(179557, (6, 42));
        source.world.gameobject_spawns.insert(251493, 179557);
        let door = crate::world_import::go_guid(15576);
        let trap = crate::world_import::go_guid(251493);
        let direct = |command: &Command| {
            source.compile_command(command, &mut Default::default(), &HashSet::new())
        };
        for secs in [0, 7200] {
            let open = step(11, [15576, secs, 0, 0]);
            assert_eq!(
                direct(&open),
                Ok(format!("open-door:{door}:{}", secs.max(3)))
            );
            let close = step(12, [15576, secs, 0, 0]);
            let wire = format!("close-door:{door}:{}", secs.max(3));
            assert_eq!(direct(&close), Ok(wire.clone()));
            assert_eq!(
                compiled_for(&source, ScriptTable::GameObject, close),
                Ok(format!("source>optional-selected,{wire}"))
            );
        }
        let close = aimed(12, [0, 1, 0, 0], (13, [157923, 10]), SWAP_FINAL);
        assert_eq!(
            direct(&close),
            Ok("close-door:0:3:nearby-gameobject:157923:10".into())
        );
        let swapped = aimed(12, [15576, 5, 0, 0], (0, [0, 0]), SWAP_FINAL);
        assert_eq!(direct(&swapped), Ok(format!("close-door:{door}:5:source")));
        for (kind, wire) in [(13, "activate-object:use"), (87, "reset-door-or-button")] {
            let hologram = aimed(kind, [0; 4], (13, [170353, 10]), 0);
            let nearby = "nearby-gameobject:170353:10";
            assert_eq!(direct(&hologram), Ok(format!("{wire}:{nearby}")));
            assert_eq!(
                compiled_for(&source, ScriptTable::Gossip, hologram),
                Ok(format!("source>{nearby},{wire}"))
            );
        }
        let swapped = aimed(13, [0; 4], (14, [251493, 0]), SWAP_FINAL);
        assert_eq!(
            direct(&swapped),
            Ok(format!("activate-object:use:gameobject-guid:{trap}"))
        );
        assert_eq!(
            compiled_for(&source, ScriptTable::CreatureMovement, swapped),
            Ok(format!("gameobject-guid:{trap}>source,activate-object:use"))
        );
        for refused in [
            step(12, [700, 3, 0, 0]),
            aimed(13, [0; 4], (0, [0, 0]), TARGET_SELF),
            aimed(13, [0; 4], (14, [700, 0]), TARGET_SELF),
            aimed(87, [0; 4], (14, [251493, 0]), 0),
        ] {
            assert!(direct(&refused).is_err());
            assert!(compiled_for(&source, ScriptTable::Generic, refused).is_err());
        }
    }

    #[test]
    fn custom_send_events_start_creature_scripts_and_replace_overridden_slots() {
        let db = crate::vmangos_spell::fixture();
        db.fixture_connection()
            .execute_batch(
                "
            UPDATE spell_template SET effect1=61, effectMiscValue1=99 WHERE entry=10;
            INSERT INTO spell_template (entry,build,name) VALUES (33392,5875,'Last');
            INSERT INTO spell_mod (Id) VALUES (33007),(33013);
            INSERT INTO spell_effect_mod (Id,EffectIndex,Effect,EffectMiscValue) VALUES
                (33007,0,61,2489),(33013,0,61,9530),(10,0,61,9543),(10,2,77,0),
                (33008,0,61,999);
        ",
            )
            .unwrap();
        let mut source = source();
        source.set_script_world(&db, Default::default()).unwrap();
        assert!(source.spells.contains(&33007));
        assert!(!source.spells.contains(&33008));
        assert_eq!(
            source.world.roots,
            BTreeSet::from([
                (ScriptTable::Event, 2489),
                (ScriptTable::Event, 9530),
                (ScriptTable::Event, 9543),
                (ScriptTable::Spell, 10),
            ])
        );
        spoken(&mut source, 9730);
        let mut move_to = step(3, [0, 1000, 0, 0]);
        move_to.position = [1672.66, 1195.93, 0.956351, 0.734422];
        move_to.delay = 1;
        let mut shout = step(0, [6, 0, 0, 0]);
        shout.ints[0] = 9730;
        source.delayed.insert(
            "event_scripts",
            BTreeMap::from([
                (2489, vec![move_to]),
                (
                    9530,
                    vec![
                        shout,
                        step(1, [5, 0, 0, 0]),
                        step(4, [147, 1, 2, 0]),
                        step(20, [2, 0, 0, 0]),
                    ],
                ),
            ]),
        );
        let (plan, _) = source.assemble(&HashSet::from([100]), &HashSet::from([100]));
        for id in [2489, 9530] {
            assert!(plan.scripts.contains(&(ScriptTable::Event, id)));
        }
    }

    #[test]
    fn snapshot_drift_nightmares_have_no_autonomous_combat() {
        let mut summon = step(10, [5914, 300000, 0, 0]);
        summon.ints = [16, 0, -1, 3];
        let script = compile_script(
            &source(),
            &HashSet::from([5914]),
            ScriptTable::Generic,
            367882,
            &[summon],
        )
        .unwrap();
        assert!(script.steps[1].ends_with(":0:0:null-ai"));
    }

    #[test]
    fn redpath_and_weavil_keep_their_child_scripts_without_autonomous_combat() {
        for (table, entry, child, flags, swap) in [
            (ScriptTable::GameObject, 10936, 10936, 24, SWAP_INITIAL),
            (ScriptTable::Event, 15552, 9528, 16, 0),
        ] {
            let mut summon = step(10, [entry, 6000, 1, 30]);
            summon.flags = swap;
            summon.ints = [flags, child, 0, 3];
            let script = compile_script(
                &source(),
                &HashSet::from([u64::from(entry)]),
                table,
                5,
                &[summon],
            )
            .unwrap();
            assert_eq!(script.dependencies, [child as u32]);
            assert!(script.steps[1].ends_with(&format!(":{child}:0:null-ai")));
        }
    }

    #[test]
    fn object_self_casts_resolve_the_emitter_from_the_authored_search_origin() {
        let mut source = placed();
        source.spells.extend([4170, 19473, 42]);
        for (spell, flags, origin) in [(4170, 6, ""), (19473, 7, "selected-")] {
            let cast = aimed(15, [spell, 0, 0, 0], (13, [180, 5]), flags);
            let object = format!("{origin}nearby-gameobject:180:5");
            assert_eq!(
                compiled_for(&source, ScriptTable::GameObject, cast).unwrap(),
                format!("{object}>{object},cast-options:{spell}:0:0:0:0:0")
            );
        }
        let cast = aimed(15, [42, 0, 0, 0], (13, [180, 5]), 6);
        assert!(compiled_for(&source, ScriptTable::GameObject, cast).is_err());
    }

    #[test]
    fn gameobject_users_start_children_and_summon_at_contact() {
        let mut source = placed();
        let mut summon = step(10, [100, 60000, 0, 0]);
        summon.ints = [0, 0, 0, 1];
        start_from(
            &mut source,
            ScriptTable::GameObject,
            30899,
            vec![summon.clone(), step(41, [0; 4]), step(82, [700, 0, 0, 0])],
        );
        start_from(
            &mut source,
            ScriptTable::GameObject,
            48995,
            vec![launch_script(175891)],
        );
        source
            .delayed
            .insert("generic_scripts", BTreeMap::from([(175891, vec![summon])]));
        let scripts = Scripts::compile(&source, &HashSet::from([100]));
        let portal = ScriptTable::GameObject.relay_id(30899).unwrap();
        let relic = ScriptTable::GameObject.relay_id(48995).unwrap();
        assert_eq!(
            scripts.closure([portal, relic]).unwrap(),
            BTreeSet::from([portal, relic, 175891])
        );
        let steps = &scripts.definitions[&portal].steps;
        assert!(steps[1].ends_with(
            "source>optional-selected,summon:100:60000:0:0:0:0:0:0:timed-or-dead:0:0:1:0:0:0"
        ));
        assert!(steps[2].ends_with("source>optional-selected,remove-object"));
        assert!(steps[3].contains("load-gameobject:"));
        assert!(scripts.definitions[&relic].steps[1]
            .contains("source>optional-selected,start-choices:175891"));
    }

    #[test]
    fn andorov_failure_targets_each_squad_member_before_the_group_despawn() {
        let mut source = source();
        let mut reset = vec![step(37, [1, 2, 0, 0])];
        for spawn in 301311..=301315 {
            let entry = if spawn == 301311 { 15471 } else { 15473 };
            source.world.creature_spawns.insert(spawn, entry);
            reset.push(aimed(34, [0; 4], (11, [spawn, 0]), SWAP_FINAL));
        }
        let mut group = launch_script(154711);
        group.kind = 90;
        group.delay = 1;
        reset.push(group);
        start_from(&mut source, ScriptTable::Generic, 153912, reset);
        start_from(
            &mut source,
            ScriptTable::Generic,
            154711,
            vec![step(18, [0, 900, 0, 0])],
        );
        let scripts = Scripts::compile(&source, &HashSet::new());
        assert_eq!(
            scripts.closure([153912]).unwrap(),
            BTreeSet::from([153912, 154711])
        );
        let steps = &scripts.definitions[&153912].steps;
        for (&spawn, &entry) in &source.world.creature_spawns {
            let guid = crate::world_import::world_guid(entry.into(), spawn.into());
            assert!(steps
                .iter()
                .any(|s| s.contains(&format!("creature-guid:{guid}>source,set-home:"))));
        }
    }

    #[test]
    fn named_fishing_holes_cannot_respawn_even_in_pools() {
        let mut source = source();
        source.world.summoned_gameobjects.extend([10, 11]);
        source
            .world
            .pooled_gameobjects
            .extend([(20, 120), (21, 121)]);
        source.world.fishing_holes.extend([10, 20]);
        for guid in [10, 20] {
            assert_eq!(
                gameobject_command(&source, &step(9, [guid, 1, 0, 0])).unwrap_err(),
                "command:9:fishing-hole"
            );
        }
        for guid in [0, 11, 21] {
            assert!(gameobject_command(&source, &step(9, [guid, 1, 0, 0])).is_ok());
        }
        assert_eq!(
            gameobject_command(&source, &step(81, [20, 1, 0, 0])).unwrap(),
            "despawn-go:120:1"
        );
    }

    #[test]
    fn hakkars_cross_map_pool_reference_keeps_the_next_step() {
        let mut source = source();
        let point = lyracore_shared::guid::gameobject_pool_point((1 << 40) | 100001);
        source.world.pooled_gameobjects.insert(100001, point);
        let script = compile_script(
            &source,
            &HashSet::new(),
            ScriptTable::QuestEnd,
            8183,
            &[step(9, [100001, 60, 0, 0]), step(1, [22, 0, 0, 0])],
        )
        .unwrap();
        assert!(script.steps[0].ends_with("failure-policy:continue"));
        assert!(script.steps[1].ends_with(&format!("respawn-gameobject:{point}:60")));
        assert_eq!(script.steps.len(), 3);
    }

    #[test]
    fn missing_participant_flag_guards_the_original_pair_before_a_search() {
        let mut source = placed();
        source.evaluable.insert(7);
        let mut attack = aimed(
            26,
            [0; 4],
            (22, [3379, 0]),
            SWAP_INITIAL | SKIP_MISSING_TARGETS,
        );
        attack.condition = 7;
        assert_eq!(compiled_for(&source, ScriptTable::Event, attack).unwrap(),
            "selected>map-event-source:3379,require-initial:7~selected>map-event-source:3379,attack-start");
        let point = lyracore_shared::guid::gameobject_pool_point((1 << 40) | 25531);
        source.world.pooled_gameobjects.insert(25531, point);
        let mut despawn = step(81, [25531, 60, 0, 0]);
        despawn.flags = SKIP_MISSING_TARGETS | ABORT_ON_FAILURE;
        let script = compile_script(
            &source,
            &HashSet::new(),
            ScriptTable::CreatureMovement,
            1066602,
            &[despawn],
        )
        .unwrap();
        assert!(script.steps[0].ends_with("failure-policy:abort"));
        assert!(script.steps[1].ends_with("require-initial:0"));
        assert!(script.steps[2].ends_with(&format!("despawn-go:{point}:60")));
    }

    #[test]
    fn each_table_starts_its_scripts_from_its_own_source() {
        let mut source = source();
        source.world.summoned_gameobjects.insert(900);
        source.world.doors.insert(901);
        let sit = || step(28, [3, 0, 0, 0]);
        assert_eq!(
            compiled_for(&source, ScriptTable::CreatureMovement, sit()),
            Ok("source>optional-selected,set-stand-state:3".into()),
            "a waypoint's creature acts in its own script"
        );
        for table in [ScriptTable::GameObject, ScriptTable::Event] {
            assert_eq!(
                compiled_for(&source, table, sit()),
                Err("command:28:source-kind".into()),
                "a Character or any unit starts {table:?} scripts, so a creature's command refuses"
            );
        }
        let spawn = crate::world_import::go_guid(900);
        let door = crate::world_import::go_guid(901);
        assert_eq!(
            compiled_for(&source, ScriptTable::GameObject, step(9, [0, 1, 0, 0])),
            Ok("source>optional-selected,respawn-gameobject:0:5".into())
        );
        assert_eq!(
            compiled_for(&source, ScriptTable::GameObject, step(9, [900, 0, 0, 0])),
            Ok(format!(
                "source>optional-selected,respawn-gameobject:{spawn}:5"
            )),
            "a summoned spawn shows for at least 5 seconds"
        );
        assert_eq!(
            compiled_for(&source, ScriptTable::Event, step(11, [901, 10, 0, 0])),
            Ok(format!("source>optional-selected,open-door:{door}:10"))
        );
        assert_eq!(
            compiled_for(&source, ScriptTable::Event, step(9, [901, 0, 0, 0])),
            Err("command:9:spawn".into()),
            "only a summoned spawn that is not a door can be respawned"
        );
    }

    #[test]
    fn quest_termination_keeps_the_condition_and_inversion_at_the_authored_delay() {
        let mut source = source();
        source.evaluable.extend([21149, 3982, 5713]);
        for (table, id, delay, condition, flags) in [
            (ScriptTable::QuestEnd, 1271, 0, 21149, 0),
            (ScriptTable::QuestStart, 3982, 30, 3982, 1),
            (ScriptTable::QuestStart, 5713, 49, 5713, 1),
            (ScriptTable::QuestStart, 5713, 99, 5713, 1),
            (ScriptTable::QuestStart, 5713, 119, 5713, 1),
        ] {
            let mut stop = step(32, [condition, 0, flags, 0]);
            stop.delay = delay;
            let script = compile_script(&source, &HashSet::new(), table, id, &[stop]).unwrap();
            assert_eq!(
                script.steps[1],
                format!(
                    "{},0,1,source>optional-selected,terminate-condition:{condition}:0:{flags}",
                    delay * 1000
                )
            );
        }
    }

    #[test]
    fn a_reveler_can_emote_from_the_original_relay_target() {
        let mut command = step(1, [1, 0, 0, 0]);
        command.flags = 1;
        assert!(compiled_for(&source(), ScriptTable::Generic, command)
            .unwrap()
            .contains("emote:1"));
    }

    #[test]
    fn active_and_reversed_event_conditions_guard_quest_end_and_creature_commands() {
        let mut source = source();
        script_conditions(&mut source, "(308,12,1,0,0,0,0),(309,12,1,0,0,0,1)");
        let entries = HashSet::from([16592]);
        let scripts = Scripts::compile(&source, &entries);
        for id in [308, 309] {
            let mut sit = step(28, [3, 0, 0, 0]);
            sit.condition = id;
            assert!(compiled_for(&source, ScriptTable::QuestEnd, sit.clone())
                .unwrap()
                .contains(&format!("skip-unless:{id}")));
            source.scripts.insert(1659203, vec![sit]);
            let mut rule = event([1659203, 0, 0]);
            rule.entry = 16592;
            rule.kind = 6;
            let (_, compiled) = source.compile_event(&rule, &entries, &scripts).unwrap();
            assert_eq!(compiled.guards, [id]);
        }
    }

    #[test]
    fn a_condition_the_evaluator_answers_guards_its_command() {
        let mut source = source();
        source.evaluable.insert(7);
        let mut sit = step(28, [3, 0, 0, 0]);
        sit.condition = 7;
        assert_eq!(
            compiled_for(&source, ScriptTable::QuestEnd, sit.clone()),
            Ok(
                "source>optional-selected,skip-unless:7~source>optional-selected,set-stand-state:3"
                    .into()
            )
        );
        sit.condition = 8;
        assert_eq!(
            compiled_for(&source, ScriptTable::QuestEnd, sit),
            Err("condition:8".into())
        );
    }

    // Scripts 1042401, 1042402, 1104301, 1104302 and 15981 guard a TARGET_SELF command with a
    // reversed condition 117, which vmangos checks on the creature itself.
    #[test]
    fn a_guard_checks_the_parties_its_command_resolves_to() {
        let mut source = source();
        source.evaluable.insert(117);
        let mut sit = aimed(28, [3, 0, 0, 0], (0, [0, 0]), TARGET_SELF);
        sit.condition = 117;
        assert_eq!(
            compiled_for(&source, ScriptTable::Generic, sit),
            Ok("source>source,skip-unless:117~source>source,set-stand-state:3".into())
        );
    }

    pub(super) fn aimed(
        kind: u32,
        longs: [u32; 4],
        target: (u32, [u32; 2]),
        flags: u32,
    ) -> Command {
        Command {
            target: target.0,
            target_params: target.1,
            flags,
            ..step(kind, longs)
        }
    }

    #[test]
    fn hakkar_emitters_cast_from_the_selected_spawn_at_molthor() {
        let mut source = placed();
        source.spells.insert(24425);
        for spawn in (99916..=99920).chain(600001..=600008) {
            source.world.gameobject_spawns.insert(spawn, 180);
            let cast = aimed(15, [24425, 0, 0, 0], (14, [spawn, 0]), SWAP_FINAL);
            let guid = crate::world_import::go_guid(spawn);
            assert_eq!(
                compiled(&source, &[cast]).unwrap(),
                [format!(
                    "gameobject-guid:{guid}>source,cast-options:24425:0:0:0:0:0"
                )]
            );
        }
        // Without the swap, the emitter would be an invalid unit target.
        assert!(compiled(&source, &[aimed(15, [24425, 0, 0, 0], (14, [99916, 0]), 0)]).is_err());
    }

    fn placed() -> Source {
        let mut source = source();
        source.world.creature_spawns.insert(900, 100);
        source.world.gameobject_spawns.insert(700, 180);
        source.world.object_types.insert(180, (1, 0));
        source.world.gameobject_templates.insert(180);
        source
    }

    #[test]
    fn shadowfang_escorts_and_intro_write_only_the_authored_fields() {
        let source = source();
        for (table, id, delay, field, name) in [
            (ScriptTable::CreatureMovement, 384911, 6, 1, "courtyard"),
            (ScriptTable::CreatureMovement, 385012, 5, 1, "courtyard"),
            (ScriptTable::Generic, 10000, 0, 5, "intro"),
        ] {
            let mut write = step(37, [field, 3, 0, 0]);
            write.delay = delay;
            let compile = |cmd| compile_script(&source, &HashSet::new(), table, id, &[cmd]);
            let script = compile(write.clone()).unwrap();
            let action = script.steps.last().unwrap();
            assert!(action.starts_with(&format!("{},", delay * 1000)));
            assert!(action.ends_with(&format!("notify-encounter:shadowfang-keep-{name}:complete")));
            write.longs[1] = 1;
            assert!(compile(write).is_err());
        }
    }

    #[test]
    fn fenrus_death_retains_both_arugal_and_the_delayed_voidwalkers() {
        let mut source = source();
        let templates = HashSet::from([4274, 4275, 4627]);
        let mut death = event([427403, 0, 0]);
        death.entry = 4274;
        death.kind = 6;
        let mut apparition = step(10, [4275, 14000, 0, 0]);
        apparition.ints = [0, 427403, -1, 3];
        apparition.position = [-137.29, 2169.59, 136.57, 2.81];
        let mut start = step(39, [9536, 0, 0, 0]);
        start.ints[0] = 100;
        source
            .scripts
            .insert(427403, vec![step(37, [3, 3, 0, 0]), apparition, start]);
        let mut walker = step(10, [4627, 9000000, 0, 0]);
        walker.delay = 14;
        walker.position = [-148.869, 2180.86, 128.448, 1.814];
        walker.ints = [0, 0, -1, 1];
        start_from(&mut source, ScriptTable::Generic, 9536, vec![walker]);
        let compile =
            |s: &Source| s.compile_event(&death, &templates, &Scripts::compile(s, &templates));
        assert!(compile(&source).is_err());
        let mut focus = aimed(13, [0; 4], (14, [32447, 0]), SWAP_FINAL);
        focus.delay = 8;
        source.world.gameobject_spawns.insert(32447, 18973);
        source.world.object_types.insert(18973, (10, 0));
        start_from(&mut source, ScriptTable::Generic, 427403, vec![focus]);
        let (rule, compiled) = compile(&source).unwrap();
        assert!(rule.contains("notify-encounter:shadowfang-keep-fenrus:complete+summon:4275:1:self:timed+start-script:9536"));
        assert_eq!(compiled.relays, BTreeSet::from([9536, 427403]));
        let scripts = Scripts::compile(&source, &templates);
        let spawn = scripts.definitions[&9536].steps.last().unwrap();
        assert!(spawn.starts_with("14000,") && spawn.contains("summon:4627:9000000:"));
        for (state, signal) in [(1, "begin"), (2, "fail"), (3, "complete")] {
            assert_eq!(
                source
                    .encounter_command(4627, &step(37, [6, state, 0, 0]))
                    .unwrap(),
                format!("notify-encounter:shadowfang-keep-voidwalker:{signal}")
            );
        }
    }

    #[test]
    fn scarlet_resurrection_keeps_both_spell_lists_and_the_delayed_revival() {
        let mut source = source();
        source.spell_lists.extend([39760, 39770]);
        source.spells.insert(9257);
        spoken(&mut source, 6532);
        spoken(&mut source, 6533);
        let mut say = step(0, [0; 4]);
        say.ints[0] = 6533;
        let mut list = step(55, [39760, 0, 0, 0]);
        list.ints[0] = 100;
        let mut child = vec![
            step(28, [0; 4]),
            say.clone(),
            step(15, [9257, 0, 0, 0]),
            step(4, [46, 33554944, 2, 0]),
            step(42, [1, 0, 0, 0]),
            step(43, [1, 0, 0, 0]),
            step(37, [1, 3, 0, 0]),
            step(44, [2, 0, 0, 0]),
            step(52, [0; 4]),
            list.clone(),
        ];
        for (i, command) in child.iter_mut().enumerate() {
            command.delay = if i < 3 { 3 } else { 4 };
            command.priority = (if i < 3 { i } else { i - 3 }) as u32;
        }
        start_from(&mut source, ScriptTable::Generic, 9232, child);
        list.longs[0] = 39770;
        say.ints[0] = 6532;
        let mut parent = vec![
            say,
            list,
            step(42, [1, 0, 0, 0]),
            step(43, [1, 0, 0, 0]),
            step(52, [0; 4]),
        ];
        for command in &mut parent {
            command.flags = SWAP_INITIAL;
        }
        let mut start = step(39, [9232, 0, 0, 0]);
        start.ints[0] = 100;
        parent.push(start);
        source.scripts.insert(397606, parent);
        let mut trigger = event([397606, 0, 0]);
        trigger.id = 397606;
        trigger.entry = 3976;
        trigger.kind = 8;
        trigger.inverse_phases = 5;
        trigger.params = [9232, u32::MAX, 0, 0];
        let imported = HashSet::from([3976, 3977]);
        let scripts = Scripts::compile(&source, &imported);
        let (_, rule) = source.compile_event(&trigger, &imported, &scripts).unwrap();
        assert_eq!(
            rule.instructions[1],
            format!("as:provided:spell-list:{}", joined(&[39770; 100]))
        );
        assert!(rule.relays.contains(&9232));
        let steps = &scripts.definitions[&9232].steps;
        assert!(steps[7].starts_with("4000,3,"));
        assert!(steps[7].ends_with(",notify-encounter:scarlet-monastery-mograine:mograine-revived"));
        assert!(steps[10].ends_with(&format!(",spell-list:{}", joined(&[39760; 100]))));
        assert!(compile_script(
            &source,
            &imported,
            ScriptTable::Generic,
            9233,
            &[step(37, [1, 3, 0, 0])]
        )
        .is_err());
    }

    #[test]
    fn whitemane_approaches_only_the_bound_instance_creature() {
        let mut source = source();
        let mut movement = aimed(3, [2, 0, 69, 2], (12, [2, 0]), 0);
        movement.ints[0] = 101;
        movement.position[0] = 3.0;
        let imported = HashSet::from([3977]);
        let scripts = Scripts::compile(&source, &imported);
        let mut trigger = event([397702, 0, 0]);
        trigger.entry = 3977;
        trigger.kind = 2;
        trigger.params = [50, 0, 0, 0];
        source.scripts.insert(397702, vec![movement.clone()]);
        let (_, rule) = source.compile_event(&trigger, &imported, &scripts).unwrap();
        assert_eq!(
            rule.instructions,
            ["notify-encounter:scarlet-monastery-mograine:approach-mograine"]
        );
        movement.target_params[0] = 3;
        source.scripts.insert(397702, vec![movement]);
        let (_, rule) = source.compile_event(&trigger, &imported, &scripts).unwrap();
        assert_eq!(
            rule.instructions,
            ["point-move:0:at:instance-creature.3:move-inform:101:around:run:3:0:0:none:0:path.force"]
        );
    }

    #[test]
    fn direct_swaps_keep_whitemane_and_the_mirage_racers_as_actors() {
        let mut source = placed();
        source.spell_lists.insert(39770);
        spoken(&mut source, 6532);
        let compile =
            |c: &Command| source.compile_command(c, &mut Default::default(), &HashSet::from([100]));
        let mut say = aimed(0, [0; 4], (0, [0; 2]), SWAP_INITIAL);
        say.ints[0] = 6532;
        assert_eq!(
            compile(&say).unwrap(),
            "as:provided:speak:say:provided:6532"
        );
        let mut list = aimed(55, [39770, 0, 0, 0], (0, [0; 2]), SWAP_INITIAL);
        list.ints[0] = 100;
        assert_eq!(
            compile(&list).unwrap(),
            format!("as:provided:spell-list:{}", joined(&[39770; 100]))
        );
        let mut race = aimed(60, [3, 0, 0, 0], (11, [900, 0]), SWAP_FINAL);
        race.ints[1] = 4251;
        let guid = source.script_creature_guid(900).unwrap();
        assert_eq!(
            compile(&race).unwrap(),
            format!("as:source.creature-guid.{guid}:start-waypoints:3:0:0:0:0:4251")
        );
        race.target_params[0] = 901;
        assert!(compile(&race).is_err());
    }

    #[test]
    fn lethal_damage_requires_the_same_creature_on_both_sides() {
        let source = source();
        let direct =
            |c: &Command| source.compile_command(c, &mut Default::default(), &HashSet::new());
        let mut hit = aimed(48, [100, 1, 0, 0], (0, [0; 2]), TARGET_SELF);
        assert_eq!(direct(&hit).unwrap(), "lethal-self-damage");
        assert_eq!(
            compiled(&source, std::slice::from_ref(&hit)).unwrap(),
            ["source>source,creature-control:lethal-self-damage"]
        );
        hit.flags = 0;
        assert!(direct(&hit).is_err());
        assert!(compiled(&source, std::slice::from_ref(&hit)).is_err());
        hit.flags = SWAP_FINAL | TARGET_SELF;
        hit.target = 10;
        hit.target_params = [100, 30];
        assert_eq!(
            compiled(&source, std::slice::from_ref(&hit)).unwrap(),
            ["nearby-creature:100:30>nearby-creature:100:30,creature-control:lethal-self-damage"]
        );
        hit.longs[0] = 99;
        assert!(compiled(&source, &[hit]).is_err());
    }

    #[test]
    fn direct_point_moves_keep_the_force_bit_and_arrival_id() {
        let source = source();
        let mut command = step(3, [0, 0, 68, 3]);
        command.ints[0] = 1;
        command.position = [-219.311, 2147.68, 80.9921, 3.63082];
        assert_eq!(
            source
                .compile_command(&command, &mut Default::default(), &HashSet::new())
                .unwrap(),
            "point-move:1:move-inform:1:run:-219.311:2147.68:80.9921:3.63082:0:straight"
        );
        command.longs[2] = 0x1cd;
        assert_eq!(
            source.compile_command(&command, &mut Default::default(), &HashSet::new()).unwrap(),
            "point-move:1:move-inform:1:run:-219.311:2147.68:80.9921:3.63082:0:path.fly.force.gentle.line"
        );
        command.longs[2] = 68;
        command.longs[0] = 2;
        command.target = 22;
        command.target_params = [3367, 0];
        command.position = [3.0, 0.0, 0.0, -1.0];
        assert_eq!(
            source
                .compile_command(&command, &mut Default::default(), &HashSet::new())
                .unwrap(),
            "point-move:1:at:map-event-source.3367:move-inform:1:toward:run:3:0:0:none:0:straight"
        );
        command.target = 0;
        command.target_params = [0; 2];
        command.longs = [3, 0, 4, 2];
        command.ints[0] = 3;
        command.position = [4012.0, -3418.92, 117.294, 5.0];
        assert_eq!(
            source
                .compile_command(&command, &mut Default::default(), &HashSet::new())
                .unwrap(),
            "point-move:0:move-inform:3:random:run:4012:-3418.92:117.294:5:0:straight"
        );
        let mut whitemane = aimed(3, [2, 0, 69, 2], (12, [2, 0]), 0);
        whitemane.position = [3.0, 0.0, 0.0, 0.0];
        whitemane.ints[0] = 101;
        assert_eq!(
            source
                .compile_command(&whitemane, &mut Default::default(), &HashSet::new())
                .unwrap(),
            "point-move:0:at:instance-creature.2:move-inform:101:around:run:3:0:0:none:0:path.force"
        );
        command.longs[0] = 4;
        assert!(source
            .compile_command(&command, &mut Default::default(), &HashSet::new())
            .is_err());
    }

    #[test]
    fn instance_guid_writes_keep_the_final_source_and_raw_zero() {
        // d9173eca ScriptCommands.cpp:1254-1286. Blackhand Summoner 981802
        // sends its GUID, while event_scripts 3094..3100 name statue fields.
        let source = source();
        let write = step(38, [0, 0, 1, 0]);
        let mut compiled = super::super::Compiled::default();
        assert_eq!(
            source
                .compile_command(&write, &mut compiled, &HashSet::new())
                .unwrap(),
            "instance-write:provided:0:instance-guid:0:source"
        );
        assert_eq!(
            compiled_for(&source, ScriptTable::Event, step(38, [148830, 0, 0, 0])).unwrap(),
            "source>optional-selected,instance-guid:148830:0"
        );
        assert_eq!(
            compiled_for(
                &source,
                ScriptTable::Event,
                Command {
                    flags: SWAP_FINAL,
                    ..write
                }
            )
            .unwrap(),
            "selected>source,instance-guid:0:source"
        );
        assert!(compiled_for(&source, ScriptTable::Event, step(38, [0, 0, 2, 0])).is_err());
    }

    #[test]
    fn quest_and_gossip_encounter_commands_are_scoped_to_the_authored_script() {
        use ScriptTable::{Gossip, QuestEnd};
        let source = source();
        for (table, id, field, state, name) in [
            (QuestEnd, 5122, 7, 1, "aurius"),
            (Gossip, 197000, 9, 3, "ribbly"),
            (Gossip, 560100, 5, 3, "ironbark"),
            (Gossip, 604500, 6045, 0, "nefarius"),
        ] {
            let compile = |table, state| {
                compile_script(
                    &source,
                    &HashSet::new(),
                    table,
                    id,
                    &[step(37, [field, state, 0, 0])],
                )
            };
            assert!(compile(table, state).unwrap().steps[1].ends_with(&format!(
                ",source>optional-selected,instance-encounter:{name}:{state}"
            )));
            assert!(compile(table, state + 1).is_err());
            assert!(compile(if table == Gossip { QuestEnd } else { Gossip }, state).is_err());
        }
    }

    #[test]
    fn ironbark_moves_before_opening_the_named_door_and_dying() {
        let mut source = source();
        source.world.gameobject_spawns.insert(363231, 176907);
        spoken(&mut source, 9099);
        spoken(&mut source, 9100);
        let commands = [
            step(37, [5, 3, 0, 0]),
            Command {
                position: [123.706, -278.828, -55.868, -10.0],
                ..step(3, [0, 10000, 65, 0])
            },
            Command {
                ints: [9099, 0, 0, 0],
                ..step(0, [0; 4])
            },
            Command {
                delay: 10,
                ..step(1, [35, 0, 0, 0])
            },
            Command {
                delay: 10,
                ints: [9100, 0, 0, 0],
                ..step(0, [0; 4])
            },
            Command {
                delay: 10,
                ..aimed(80, [2, 0, 0, 0], (14, [363231, 0]), SWAP_FINAL)
            },
            Command {
                delay: 12,
                flags: TARGET_SELF,
                ..step(48, [100, 1, 0, 0])
            },
        ];
        let script = compile_script(
            &source,
            &HashSet::new(),
            ScriptTable::Gossip,
            560100,
            &commands,
        )
        .unwrap();
        assert!(script.steps[1].ends_with("instance-encounter:ironbark:3"));
        assert!(script.steps[2].ends_with(":10000:path.force"));
        let door = crate::world_import::go_guid(363231);
        assert!(script.steps[6].starts_with("10000,"));
        assert!(script.steps[6].ends_with(&format!("gameobject-guid:{door}>source,set-go-state:2")));
        assert!(script.steps[7].starts_with("12000,"));
        assert!(script.steps[7].ends_with("source>source,creature-control:lethal-self-damage"));
    }

    #[test]
    fn generic_set_data_binds_the_script_field_and_authored_state_together() {
        let source = source();
        let compile = |id, field, state| {
            compile_script(
                &source,
                &HashSet::new(),
                ScriptTable::Generic,
                id,
                &[step(37, [field, state, 0, 0])],
            )
        };
        for (id, field, state, name) in [
            (843600, 15, 2, "darkreaver"),
            (843601, 15, 1, "darkreaver"),
            (843611, 15, 3, "darkreaver"),
            (850200, 8, 1, "avatar"),
            (850201, 8, 3, "avatar"),
            (850204, 8, 2, "avatar"),
            (154710, 1, 1, "andorov"),
            (153912, 1, 2, "andorov"),
            (153411, 1, 3, "andorov"),
            (48841, 1, 3, "emberseer"),
        ] {
            let script = compile(id, field, state).unwrap();
            assert!(script.steps[1].ends_with(&format!(
                ",source>optional-selected,instance-encounter:{name}:{state}"
            )));
            assert!(compile(id, field, state % 3 + 1).is_err());
        }
        // Wave seven starts Rajaxx separately. Its SetData completes Andorov.
        assert!(compile(153411, 2, 3).is_err());
        assert!(compile(843602, 15, 1).is_err());
    }

    #[test]
    fn avatar_failure_precedes_the_eternal_flame_reset() {
        let script = compile_script(
            &source(),
            &HashSet::new(),
            ScriptTable::Generic,
            850204,
            &[step(37, [8, 2, 0, 0]), step(37, [10, 0, 0, 0])],
        )
        .unwrap();
        assert!(script.steps[1].ends_with(",instance-encounter:avatar:2"));
        assert!(script.steps[2].ends_with(",eternal-flames:0:0"));
    }

    #[test]
    fn spewed_larva_arrival_only_binds_the_maraudon_waypoint() {
        let source = source();
        let compile = |id, value| {
            compile_script(
                &source,
                &HashSet::new(),
                ScriptTable::CreatureMovement,
                id,
                &[step(37, [0, value, 0, 0])],
            )
        };
        assert_eq!(
            compile(54127, 1).unwrap().steps[1],
            "0,0,1,source>optional-selected,instance-start:larva"
        );
        assert!(compile(54128, 1).is_err());
        assert!(compile(54127, 3).is_err());
    }

    #[test]
    fn fathom_stone_guards_both_the_unique_summon_and_aquanis_start() {
        let mut source = source();
        script_conditions(&mut source, "(502,34,12,0,0,0,0)");
        let mut summon = step(10, [12876, 180000, 1, 50]);
        summon.ints = [8, 0, 0, 1];
        summon.condition = 502;
        summon.position = [-780.439, -79.3731, -44.0216, 0.680678];
        let mut begin = step(37, [12, 1, 0, 0]);
        begin.priority = 1;
        begin.condition = 502;
        let compile = |begin| {
            compile_script(
                &source,
                &HashSet::from([12876]),
                ScriptTable::GameObject,
                32686,
                &[summon.clone(), begin],
            )
        };
        let script = compile(begin.clone()).unwrap();
        assert_eq!(
            script.steps[1],
            "0,0,0,source>optional-selected,skip-unless:502"
        );
        assert!(script.steps[2].contains("summon:12876:180000:"));
        assert!(script.steps[2].ends_with(":timed-or-dead:1:50:1:0:0:0"));
        assert_eq!(
            script.steps[3],
            "0,1,2,source>optional-selected,skip-unless:502"
        );
        assert_eq!(
            script.steps[4],
            "0,1,3,source>optional-selected,instance-start:aquanis"
        );
        begin.condition = 0;
        assert!(compile(begin).is_err());
    }

    #[test]
    fn bushwacker_yells_from_the_creature_nearest_the_selected_summon() {
        let mut source = source();
        spoken(&mut source, 9304);
        let mut yell = aimed(
            0,
            [1, 0, 0, 0],
            (10, [14351, 50]),
            SWAP_INITIAL | SWAP_FINAL,
        );
        yell.delay = 1;
        yell.ints[0] = 9304;
        script_conditions(&mut source, "(14351,34,13,1,0,0,0)");
        source.event_ai_entries.insert(14351);
        let mut spawn = event([1435109, 0, 0]);
        spawn.id = 1435109;
        spawn.entry = 14351;
        spawn.condition = 14351;
        spawn.kind = 11;
        source.events.push(spawn);
        let mut start = launch_script(8176);
        start.flags = TARGET_SELF;
        source.scripts.insert(1435109, vec![start]);
        source
            .delayed
            .insert("generic_scripts", BTreeMap::from([(8176, vec![yell])]));
        let entries = HashSet::from([14351]);
        let (plan, _) = source.assemble(&entries, &entries);
        assert!(plan
            .definition_rows
            .iter()
            .any(|row| row.contains("condition.14351")));
        assert!(plan.relay_definition_rows.iter().any(|row| row
            .contains("1000,0,1,selected-nearby-creature:14351:50>optional-selected,talk-as:")
            && row.contains(":9304")));
        assert_eq!(plan.broadcast_rows.len(), 1);
    }

    #[test]
    fn wandering_eye_waypoint_switches_the_nearest_eye_to_running() {
        let run = aimed(
            25,
            [1, 0, 0, 0],
            (10, [14386, 20]),
            SWAP_INITIAL | SWAP_FINAL,
        );
        let script = compile_script(
            &source(),
            &HashSet::from([14386]),
            ScriptTable::CreatureMovement,
            1,
            &[run],
        )
        .unwrap();
        assert!(script
            .steps
            .iter()
            .any(|s| s.ends_with("selected-nearby-creature:14386:20>optional-selected,set-run:1")));
    }

    #[test]
    fn ulathek_removes_the_players_taint_before_attacking() {
        let mut source = source();
        source.spells.insert(23179);
        let mut remove = aimed(14, [23179, 0, 0, 0], (0, [0; 2]), SWAP_INITIAL);
        remove.delay = 3;
        let mut attack = step(26, [0; 4]);
        attack.delay = 3;
        let script = compile_script(
            &source,
            &HashSet::new(),
            ScriptTable::Gossip,
            56002,
            &[remove, attack],
        )
        .unwrap();
        assert_eq!(
            script.steps[1..],
            [
                "3000,0,1,selected>source,creature-control:remove-aura:23179",
                "3000,0,3,source>optional-selected,attack-start"
            ]
        );
    }

    #[test]
    fn ogre_tannin_sets_the_spawn_condition_before_the_delayed_bushwacker() {
        let mut source = source();
        script_conditions(&mut source, "(14351,34,13,1,0,0,0)");
        assert!(source.evaluable.contains(&14351));
        let mut summon = step(10, [14351, 900000, 0, 0]);
        summon.delay = 1;
        summon.ints = [0, 0, -1, 1];
        summon.position = [539.868, 535.142, 27.9186, 0.0017457];
        start_from(
            &mut source,
            ScriptTable::Event,
            8175,
            vec![step(37, [13, 1, 0, 0]), summon],
        );
        let entries = HashSet::from([14351]);
        let (plan, _) = source.assemble(&entries, &entries);
        assert!(plan.scripts.contains(&(ScriptTable::Event, 8175)));
        assert!(plan.relay_definition_rows.iter().any(|row| {
            row.contains("0,0,1,source>optional-selected,instance-start:tannin")
                && row.contains("1000,0,3,source>optional-selected,summon:14351:900000:")
        }));
    }

    #[test]
    fn eternal_flame_850220_adds_to_the_instance_field() {
        // d9173eca instance_sunken_temple.cpp:502-503,567-568.
        let source = source();
        let script = compile_script(
            &source,
            &HashSet::new(),
            ScriptTable::Generic,
            850220,
            &[step(37, [10, 1, 1, 0])],
        )
        .unwrap();
        assert!(script
            .steps
            .last()
            .unwrap()
            .ends_with(",eternal-flames:1:1"));
        assert!(compiled_for(&source, ScriptTable::Generic, step(37, [9, 1, 1, 0])).is_err());
    }

    #[test]
    fn incarcerator_1031602_casts_on_the_nearest_emberseer() {
        // d9173eca ScriptMgr.cpp:2846-2852.
        let mut source = source();
        source.spells.insert(15281);
        let cast = aimed(15, [15281, 0, 0, 0], (10, [9816, 30]), 0);
        let mut result = super::super::Compiled::default();
        assert!(source
            .compile_command(&cast, &mut result, &HashSet::new())
            .is_err());
        assert_eq!(
            source
                .compile_command(&cast, &mut result, &HashSet::from([9816]))
                .unwrap(),
            "cast:15281:target.nearby-creature.9816.30:0:direct:actor:selected:0:0:0:0:0:0"
        );
    }

    #[test]
    fn zumrah_selector_can_be_encoded_without_importing_his_instance() {
        let mut source = source();
        source.named_creatures.insert(81524, 7271);
        assert_eq!(
            source.script_creature_guid(81524).unwrap(),
            crate::world_import::world_guid(7271, 81524)
        );
        assert!(!source.world.creature_spawns.contains_key(&81524));
        assert!(source.script_creature_guid(81525).is_err());
    }

    #[test]
    fn thekal_revives_the_selected_zealot_instead_of_the_caster() {
        let mut flag = step(4, [46, 33816576, 2, 0]);
        flag.flags = SWAP_INITIAL;
        let script = compile_script(
            &source(),
            &HashSet::new(),
            ScriptTable::Generic,
            14509,
            &[flag],
        )
        .unwrap();
        assert!(script.steps[1].ends_with("selected>source,modify-unit-flags:33816576:remove"));
    }

    #[test]
    fn delayed_generic_children_keep_rune_flags_and_thekal_death_time() {
        let source = source();
        for (id, command, wire) in [
            (175266, step(4, [9, 1, 2, 0]), "modify-go-flags:1:remove"),
            (
                14508,
                step(37, [7, 4, 0, 0]),
                "notify-encounter:zul-gurub-death-time:record-time",
            ),
            (6600, step(52, [10, 1, 0, 0]), "health-floor-percent:10"),
        ] {
            let script = compile_script(
                &source,
                &HashSet::new(),
                ScriptTable::Generic,
                id,
                &[command],
            )
            .unwrap();
            assert!(script.steps[1].ends_with(wire), "{:?}", script.steps);
        }
    }

    #[test]
    fn emberseer_981604_passes_each_rune_to_its_child_script() {
        // d9173eca ScriptMgr.cpp:2890-2897, ScriptCommands.cpp:1316-1325.
        let mut source = source();
        let imported = HashSet::from([100]);
        start_from(
            &mut source,
            ScriptTable::Generic,
            175266,
            vec![step(13, [0; 4])],
        );
        start_from(
            &mut source,
            ScriptTable::Generic,
            175267,
            vec![step(80, [0; 4])],
        );
        let mut actions = Vec::new();
        for (spawn, id) in [(397215, 175266), (397216, 175267)] {
            source.world.gameobject_spawns.insert(spawn, id);
            let mut start = aimed(39, [id, 0, 0, 0], (14, [spawn, 0]), 0);
            start.ints[0] = 100;
            actions.push(start);
        }
        source.scripts.insert(981604, actions);
        let scripts = Scripts::compile(&source, &imported);
        let trigger = event([981604, 0, 0]);
        let (_, compiled) = source.compile_event(&trigger, &imported, &scripts).unwrap();
        assert_eq!(compiled.relays, BTreeSet::from([175266, 175267]));
        for (wire, spawn) in compiled.instructions.iter().zip([397215, 397216]) {
            assert!(wire.contains(&format!(
                ":gameobject-guid.{}:",
                crate::world_import::go_guid(spawn)
            )));
        }
        source.world.gameobject_spawns.remove(&397215);
        assert!(source.compile_event(&trigger, &imported, &scripts).is_err());
    }

    #[test]
    fn instance_object_state_keeps_the_lookup_key() {
        // d9173eca ScriptMgr.cpp:2898-2905, ScriptCommands.cpp:2285-2296.
        let source = source();
        let set = aimed(80, [0; 4], (15, [175706, 0]), 0);
        assert_eq!(
            eventai_gameobject(&source, &HashSet::new(), &set).unwrap(),
            "gameobject:instance-gameobject:175706>set-go-state:0"
        );
        assert_eq!(
            compiled_for(&source, ScriptTable::Generic, set).unwrap(),
            "source>instance-gameobject:175706,set-go-state:0"
        );
    }

    #[test]
    fn taelan_184206_modifies_isilliens_unit_flags() {
        // d9173eca ScriptMgr.cpp:2952-2959, ScriptCommands.cpp:223-251.
        let source = source();
        let change = aimed(4, [46, 131584, 1, 0], (24, [5944, 1840]), SWAP_FINAL);
        let mut result = super::super::Compiled::default();
        assert_eq!(
            source
                .compile_command(&change, &mut result, &HashSet::from([1840]))
                .unwrap(),
            "as:source.map-event-extra-creature.5944.1840:modify-unit-flags:131584:add"
        );
    }

    #[test]
    fn direct_starts_search_from_the_initial_actor_and_attacks_swap_instance_creatures() {
        let mut source = placed();
        let mut start = aimed(
            39,
            [20, 0, 0, 0],
            (10, [100, 30]),
            SWAP_INITIAL | SWAP_FINAL,
        );
        start.ints[0] = 100;
        let mut attack = aimed(26, [0; 4], (12, [2, 0]), SWAP_FINAL | ABORT_ON_FAILURE);
        attack.condition = 3756;
        source.evaluable.insert(3756);
        let mut cast = aimed(15, [42, 0, 0, 0], (0, [0; 2]), SWAP_FINAL);
        cast.condition = 3756;
        source.scripts.insert(10, vec![start, attack, cast]);
        source.delayed.insert(
            "generic_scripts",
            BTreeMap::from([(20, vec![step(28, [3, 0, 0, 0])])]),
        );
        let imported = HashSet::from([100]);
        let scripts = Scripts::compile(&source, &imported);
        let (_, result) = source
            .compile_event(&event([10, 0, 0]), &imported, &scripts)
            .unwrap();
        assert!(result.instructions[0]
            .starts_with("pair:3:selected-nearby-creature:100:30/start-script:"));
        assert_eq!(
            result.instructions[1],
            "pair:2:instance-creature:2/attack-start:provided"
        );
        assert!(result.instructions[2].starts_with("pair:2:provided/cast:42:provided:"));
        assert_eq!(result.guards, [0, 3756, 3756]);
        assert_eq!(result.aborts, [1]);
        assert_eq!(result.relays, BTreeSet::from([20]));
    }

    #[test]
    fn both_engines_accept_map_event_objects_in_either_slot() {
        let mut source = placed();
        let imported = HashSet::from([100]);
        for (selector, params, subject) in [
            (22, [44, 0], "map-event-source:44"),
            (23, [44, 0], "map-event-target:44"),
            (24, [44, 180], "map-event-extra-creature:44:180"),
            (15, [9, 0], "instance-gameobject:9"),
        ] {
            for flags in [0, SWAP_FINAL] {
                let activate = aimed(13, [0; 4], (selector, params), flags);
                let pair = if flags == 0 {
                    format!("source>{subject}")
                } else {
                    format!("{subject}>source")
                };
                assert_eq!(
                    compiled(&source, std::slice::from_ref(&activate)).unwrap(),
                    [format!("{pair},activate-object:use")]
                );
                source.scripts.insert(10, vec![activate]);
                let scripts = Scripts::compile(&source, &imported);
                let (_, result) = source
                    .compile_event(&event([10, 0, 0]), &imported, &scripts)
                    .unwrap();
                assert_eq!(
                    result.instructions,
                    [format!(
                        "pair:{flags}:{subject}/activate-object:use:selected"
                    )]
                );
            }
        }
    }

    #[test]
    fn direct_creature_selectors_keep_the_final_pair_and_guard() {
        let mut source = placed();
        spoken(&mut source, 6436);
        let mut talk = aimed(0, [6, 0, 0, 0], (11, [900, 0]), SWAP_FINAL);
        talk.ints[0] = 6436;
        let attack = aimed(26, [0; 4], (10, [100, 30]), 0);
        let mut start = aimed(39, [20, 0, 0, 0], (24, [5944, 100]), SWAP_FINAL);
        start.ints[0] = 100;
        start.condition = 3756;
        source.evaluable.insert(3756);
        source.scripts.insert(10, vec![talk, attack, start]);
        source.delayed.insert(
            "generic_scripts",
            BTreeMap::from([(20, vec![step(28, [3, 0, 0, 0])])]),
        );
        let imported = HashSet::from([100]);
        let scripts = Scripts::compile(&source, &imported);
        let compile =
            |source: &Source| source.compile_event(&event([10, 0, 0]), &imported, &scripts);
        let (rule, _) = compile(&source).unwrap();
        let guid = source.script_creature_guid(900).unwrap();
        assert!(rule.contains(&format!("speak:zone-yell:source.creature-guid.{guid}:6436")));
        assert!(rule.contains("attack-start:target.nearby-creature.100.30"));
        assert!(rule.contains(":source.map-event-extra-creature.5944.100:"));
        assert!(rule.contains("lists:0:3::0.0.3756"));
        source.world.creature_spawns.clear();
        assert!(compile(&source).is_err());
    }

    #[test]
    fn group_join_keeps_the_final_pair_options_and_formation_offset() {
        let source = placed();
        let guid = source.script_creature_guid(900).unwrap();
        let mut join = aimed(78, [203, 0, 0, 0], (11, [900, 0]), SWAP_FINAL);
        join.position = [2.25, 12.0, 5.0, -1.5];
        let direct =
            |c: &Command| source.compile_command(c, &mut Default::default(), &HashSet::new());
        assert_eq!(
            direct(&join).unwrap(),
            format!("group:creature-guid:{guid}>source/join-group:203:2.25:-1.5")
        );
        assert_eq!(
            compiled(&source, std::slice::from_ref(&join)).unwrap(),
            [format!(
                "creature-guid:{guid}>source,join-group:203:2.25:-1.5"
            )]
        );
        join.longs[0] = 256;
        assert!(direct(&join).is_err());
        assert!(compiled(&source, &[join]).is_err());
    }

    #[test]
    fn group_leave_uses_the_swapped_source_without_needing_a_leader() {
        let source = placed();
        let guid = source.script_creature_guid(900).unwrap();
        let leave = aimed(79, [0; 4], (11, [900, 0]), SWAP_FINAL);
        assert_eq!(
            source
                .compile_command(&leave, &mut Default::default(), &HashSet::new())
                .unwrap(),
            format!("group:creature-guid:{guid}>source/leave-group")
        );
        assert_eq!(
            compiled(&source, &[leave]).unwrap(),
            [format!("creature-guid:{guid}>source,leave-group")]
        );
        assert_eq!(
            compiled(&source, &[step(79, [0; 4])]).unwrap(),
            ["source>optional-selected,leave-group"]
        );
    }

    #[test]
    fn load_creature_resolves_the_spawn_and_keeps_the_group_switch() {
        let source = placed();
        let guid = source.script_creature_guid(900).unwrap();
        let direct =
            |c: &Command| source.compile_command(c, &mut Default::default(), &HashSet::new());
        for (value, group) in [(0, 0), (1, 1), (9, 1)] {
            let load = step(91, [900, value, 0, 0]);
            assert_eq!(
                direct(&load).unwrap(),
                format!("group:source>optional-selected/load-creature:{guid}:{group}")
            );
            assert_eq!(
                compiled(&source, &[load]).unwrap(),
                [format!(
                    "source>optional-selected,load-creature:{guid}:{group}"
                )]
            );
        }
        assert!(direct(&step(91, [901, 1, 0, 0])).is_err());
        assert!(compiled(&source, &[step(91, [901, 1, 0, 0])]).is_err());
    }

    #[test]
    fn respawn_uses_the_final_creature_and_only_datalong_controls_even_alive() {
        let mut source = placed();
        source.world.creature_spawns.insert(303721, 5184);
        let sentry = crate::world_import::world_guid(5184, 303721);
        let compile =
            |c: &Command| source.compile_command(c, &mut Default::default(), &HashSet::new());
        assert_eq!(
            compile(&aimed(71, [0; 4], (11, [303721, 0]), 18)).unwrap(),
            format!("respawn-creature:{sentry}:0")
        );
        assert!(compile(&aimed(71, [0; 4], (11, [303722, 0]), 18)).is_err());
        assert!(compile(&aimed(71, [0; 4], (11, [303721, 0]), 0)).is_err());
        let spybot = aimed(71, [1, 1, 0, 0], (11, [900, 0]), SWAP_FINAL);
        let guid = crate::world_import::world_guid(100, 900);
        assert_eq!(
            compiled(&source, &[spybot]).unwrap(),
            [format!("creature-guid:{guid}>source,respawn-creature:1")]
        );
        assert_eq!(
            compiled(&source, &[step(71, [0; 4])]).unwrap(),
            ["source>optional-selected,respawn-creature:0"]
        );
        assert!(compiled(&source, &[aimed(71, [0; 4], (0, [0, 0]), SWAP_FINAL)]).is_err());
    }

    #[test]
    fn area_triggers_start_sarnos_greeting_and_aurius_delayed_script_for_the_entrant() {
        let mut source = source();
        let table = ScriptTable::AreaTrigger;
        spoken(&mut source, 3988);
        let mut say = aimed(0, [0; 4], (10, [7917, 50]), 18);
        say.ints[0] = 3988;
        start_from(&mut source, table, 1125, vec![say]);
        let mut start = aimed(39, [1091702, 0, 0, 0], (10, [10917, 30]), 18);
        start.ints[0] = 100;
        start_from(&mut source, table, 2187, vec![start]);
        let mut sequence = Vec::new();
        for (delay, kind, value) in [(0, 28, 0), (1, 35, 0), (2, 1, 2), (25, 35, 1), (26, 28, 8)] {
            let mut command = step(kind, [value, 0, 0, 0]);
            command.delay = delay;
            if delay == 25 {
                command.position[3] = 5.46288;
            }
            sequence.push(command);
        }
        source
            .delayed
            .insert("generic_scripts", BTreeMap::from([(1091702, sequence)]));
        let entries = HashSet::from([7917, 10917]);
        let (plan, _) = source.assemble(&entries, &entries);
        assert_eq!(plan.scripts, BTreeSet::from([(table, 1125), (table, 2187)]));
        assert_eq!(plan.broadcast_rows.len(), 1);
        let rows = &plan.relay_definition_rows;
        assert_eq!(rows.len(), 3);
        let response = steps_of(&rows[0]);
        assert!(response.contains("1000,0,3,source>optional-selected,turn-to-target"));
        assert!(response.contains("2000,0,5,source>optional-selected,emote:2"));
        assert!(response.contains("25000,0,7,source>optional-selected,face-orientation:5.46288"));
        assert!(response.contains("26000,0,9,source>optional-selected,set-stand-state:8"));
        assert!(steps_of(&rows[1]).contains("nearby-creature:7917:50>source,talk:3988"));
        assert!(
            steps_of(&rows[2]).contains("nearby-creature:10917:30>source,start-choices:1091702")
        );
    }

    // vmangos Map::FindScriptFinalTargets: swap, find the target, swap again, then target self.
    #[test]
    fn flags_and_target_types_choose_who_acts_and_on_whom() {
        let source = placed();
        let creature = crate::world_import::world_guid(100, 900);
        let gameobject = crate::world_import::go_guid(700);
        let sit = [8, 0, 0, 0];
        for (command, expected) in [
            (
                aimed(28, sit, (0, [0, 0]), 0),
                "source>optional-selected,set-stand-state:8".to_owned(),
            ),
            (
                aimed(28, sit, (10, [100, 30]), 0),
                "source>nearby-creature:100:30,set-stand-state:8".to_owned(),
            ),
            (
                aimed(28, sit, (10, [100, 30]), 2),
                "nearby-creature:100:30>source,set-stand-state:8".to_owned(),
            ),
            (
                aimed(28, sit, (11, [900, 0]), 2 | 4),
                format!("creature-guid:{creature}>creature-guid:{creature},set-stand-state:8"),
            ),
            (
                aimed(35, [0; 4], (0, [0, 0]), 1),
                "selected>source,turn-to-target".to_owned(),
            ),
            (
                aimed(35, [0; 4], (25, [10, 0]), 0),
                "source>nearest-player:10,turn-to-target".to_owned(),
            ),
            (
                aimed(35, [0; 4], (13, [180, 15]), 0),
                "source>nearby-gameobject:180:15,turn-to-target".to_owned(),
            ),
            (
                aimed(35, [0; 4], (14, [700, 0]), 0),
                format!("source>gameobject-guid:{gameobject},turn-to-target"),
            ),
            (
                aimed(15, [42, 0, 0, 0], (0, [0, 0]), 4),
                "source>source,cast-options:42:0:0:0:0:0".to_owned(),
            ),
            (
                aimed(15, [42, 7, 0, 0], (0, [0, 0]), 4),
                "source>source,cast-options:42:1:1:0:0:1".to_owned(),
            ),
            (
                aimed(26, [0; 4], (25, [30, 0]), 0),
                "source>nearest-player:30,attack-start".to_owned(),
            ),
            (
                aimed(26, [0; 4], (22, [648, 0]), 0),
                "source>map-event-source:648,attack-start".to_owned(),
            ),
            (
                aimed(35, [0; 4], (23, [4901, 0]), 0),
                "source>map-event-target:4901,turn-to-target".to_owned(),
            ),
            (
                aimed(28, sit, (24, [5944, 100]), SWAP_FINAL),
                "map-event-extra-creature:5944:100>source,set-stand-state:8".to_owned(),
            ),
            (
                aimed(72, [0; 4], (23, [5944, 0]), 0),
                "source>map-event-target:5944,assist-unit".to_owned(),
            ),
            (
                aimed(75, [0; 4], (10, [100, 30]), SWAP_FINAL),
                "nearby-creature:100:30>source,add-threat".to_owned(),
            ),
            (
                aimed(73, [0; 4], (11, [900, 0]), SWAP_FINAL),
                format!("creature-guid:{creature}>source,combat-stop"),
            ),
            (
                aimed(26, [0; 4], (0, [0, 0]), 1 | 2),
                "source>optional-selected,attack-start".to_owned(),
            ),
            (
                aimed(26, [0; 4], (11, [900, 0]), 1 | 2),
                format!("creature-guid:{creature}>optional-selected,attack-start"),
            ),
        ] {
            assert_eq!(compiled(&source, &[command]).unwrap(), [expected]);
        }
    }

    #[test]
    fn delayed_searches_keep_the_initial_actor_through_final_swaps_and_guards() {
        let mut source = placed();
        source.evaluable.insert(7);
        for (selector, params, subject) in [
            (1, [0, 0], "selected-victim"),
            (8, [0, 0], "selected-owner-or-self"),
            (9, [0, 0], "selected-owner"),
            (10, [100, 30], "selected-nearby-creature:100:30"),
            (13, [180, 30], "selected-nearby-gameobject:180:30"),
            (25, [20, 0], "selected-nearest-player:20"),
            (26, [20, 0], "selected-nearest-hostile-player:20"),
            (27, [20, 0], "selected-nearest-friendly-player:20"),
            (28, [100, 30], "selected-random-creature:100:30"),
            (29, [180, 30], "selected-random-gameobject:180:30"),
        ] {
            let turn = aimed(35, [0; 4], (selector, params), SWAP_INITIAL);
            assert_eq!(
                compiled(&source, &[turn]).unwrap(),
                [format!("selected>{subject},turn-to-target")]
            );
        }
        let mut sit = aimed(
            28,
            [8, 0, 0, 0],
            (28, [100, 30]),
            SWAP_INITIAL | SWAP_FINAL | TARGET_SELF,
        );
        sit.condition = 7;
        let pair = "selected-random-creature:100:30>selected-random-creature:100:30";
        assert_eq!(
            compiled(&source, &[sit]).unwrap(),
            [
                format!("{pair},skip-unless:7"),
                format!("{pair},set-stand-state:8")
            ]
        );
        let sit = aimed(28, [8, 0, 0, 0], (25, [10, 0]), 0);
        assert_eq!(
            compiled(&source, &[sit]).unwrap(),
            ["source>nearest-player:10,set-stand-state:8"]
        );
    }

    #[test]
    fn a_target_the_relay_cannot_resolve_refuses_the_script() {
        let source = placed();
        let sit = [8, 0, 0, 0];
        let mut say = aimed(0, [0; 4], (13, [180, 15]), 0);
        say.ints[0] = 55;
        let mut speaker = placed();
        spoken(&mut speaker, 55);
        assert_eq!(
            compiled(&speaker, &[say]).unwrap(),
            ["source>nearby-gameobject:180:15,talk:55"]
        );
        for (command, reason) in [
            (aimed(28, sit, (10, [100, 30]), 1), "command:28:source-kind"),
            (aimed(28, sit, (10, [555, 30]), 0), "target:10:template:555"),
            (aimed(28, sit, (11, [901, 0]), 0), "target:11:spawn:901"),
            (aimed(28, sit, (13, [181, 15]), 0), "target:13:template:181"),
            (aimed(28, sit, (14, [701, 0]), 0), "target:14:spawn:701"),
            (
                aimed(28, sit, (24, [5944, 555]), 0),
                "target:24:template:555",
            ),
            (aimed(28, sit, (23, [5944, 1]), 0), "target:23:parameters"),
            (aimed(28, sit, (28, [555, 30]), 0), "target:28:template:555"),
            (
                aimed(88, [0; 4], (0, [0, 0]), SWAP_FINAL),
                "command:88:source-kind",
            ),
            (aimed(0, [0; 4], (9, [1, 0]), 0), "target:9:parameters"),
            (aimed(28, sit, (0, [0, 0]), 1), "command:28:source-kind"),
            (aimed(28, sit, (0, [0, 0]), 32), "command-flags"),
            (
                aimed(26, [0; 4], (14, [700, 0]), 0),
                "command:26:target-kind",
            ),
        ] {
            assert_eq!(compiled(&source, &[command]).unwrap_err(), reason);
        }
    }

    #[test]
    fn suntara_marksman_inherits_the_waypoint_summon_and_both_delayed_casts() {
        let mut source = source();
        source.spells.extend([12198, 12244]);
        spoken(&mut source, 4358);
        let mut talk = step(0, [0; 4]);
        talk.ints[0] = 4358;
        let mut face = step(35, [1, 0, 0, 0]);
        face.delay = 3;
        face.position[3] = 3.56838;
        let cast = |id, delay| Command {
            delay,
            flags: 4,
            ..step(15, [id, 0, 0, 0])
        };
        let child = vec![talk, face, cast(12198, 3), cast(12244, 9)];
        let mut summon = step(10, [8338, 9313, 0, 0]);
        summon.ints = [0, 336702, -1, 1];
        summon.position = [-6369.84, -1974.87, 256.843, 3.54302];
        start_from(
            &mut source,
            ScriptTable::CreatureMovement,
            828474,
            vec![summon],
        );
        source
            .delayed
            .insert("generic_scripts", BTreeMap::from([(336702, child)]));
        let scripts = Scripts::compile(&source, &HashSet::from([8284, 8338]));
        let root = ScriptTable::CreatureMovement.relay_id(828474).unwrap();
        assert!(scripts.closure([root]).unwrap().contains(&336702));
        let steps = &scripts.definitions[&336702].steps;
        assert!(steps.iter().any(|s| s.contains("4358")));
        for (ms, spell) in [(3000, 12198), (9000, 12244)] {
            assert!(steps.iter().any(|s| s.starts_with(&format!("{ms},"))
                && s.contains(&format!("cast-options:{spell}:"))));
        }
    }

    #[test]
    fn ribbly_speaks_before_attacking_and_signalling_his_cronies() {
        let mut source = source();
        spoken(&mut source, 4973);
        source.factions.insert(14);
        let mut talk = step(0, [0; 4]);
        talk.ints[0] = 4973;
        let script = compile_script(
            &source,
            &HashSet::from([9543]),
            ScriptTable::Gossip,
            197000,
            &[
                step(22, [14, 1, 0, 0]),
                talk,
                step(26, [0; 4]),
                step(37, [9, 3, 0, 0]),
            ],
        )
        .unwrap();
        assert!(script.steps[2].contains("4973"));
        assert!(script
            .steps
            .last()
            .unwrap()
            .ends_with("instance-encounter:ribbly:3"));
    }

    #[test]
    fn a_summon_keeps_its_despawn_rule_its_limit_its_script_and_its_attack() {
        let mut source = source();
        source.delayed.insert(
            "generic_scripts",
            BTreeMap::from([(20, vec![step(28, [3, 0, 0, 0])])]),
        );
        // SF_SUMMONCREATURE_SET_RUN and UNIQUE_TEMP, script 20, attack the target, timed or dead.
        let mut summon = step(10, [101, 60_000, 2, 50]);
        summon.ints = [1 | 8, 20, 0, 1];
        summon.position = [1.5, 2.0, 3.0, 4.0];
        let script = compile_script(
            &source,
            &HashSet::from([100, 101]),
            ScriptTable::QuestEnd,
            5,
            std::slice::from_ref(&summon),
        )
        .unwrap();
        assert_eq!(
            script.steps[1],
            "0,0,1,source>optional-selected,summon:101:60000:0:1:1.5:2:3:4:timed-or-dead:2:50:1:0:20:1"
        );
        assert_eq!(script.dependencies, [20]);

        let with_ints = |ints| Command {
            ints,
            ..summon.clone()
        };
        assert_eq!(
            compiled(&source, &[with_ints([0, 0, -1, 3])]).unwrap(),
            ["source>optional-selected,summon:101:60000:0:0:1.5:2:3:4:timed:0:50:1:1:0:0"]
        );
        for (despawn_type, rule) in [
            (2, "timed-or-corpse"),
            (4, "timed-out-of-combat"),
            (5, "at-death"),
            (6, "corpse-timed"),
            (7, "with-corpse"),
            (8, "manual"),
            (9, "timed-combat-or-dead"),
            (10, "timed-combat-or-corpse"),
            (11, "timed-death"),
        ] {
            let steps = compiled(&source, &[with_ints([0, 0, -1, despawn_type])]).unwrap();
            assert!(steps[0].contains(&format!(":4:{rule}:0:50:")), "{steps:?}");
        }
        // UNIQUE_TEMP counts the dead for the types vmangos respawns.
        for (despawn_type, counts_dead) in [(7, 0), (8, 1)] {
            let steps = compiled(&source, &[with_ints([8, 0, -1, despawn_type])]).unwrap();
            assert!(
                steps[0].ends_with(&format!(":2:50:1:{counts_dead}:0:0")),
                "{steps:?}"
            );
        }
        for (command, reason) in [
            (
                Command {
                    longs: [102, 60_000, 2, 50],
                    ..summon.clone()
                },
                "command:10:template",
            ),
            (with_ints([0x10, 20, 0, 1]), "command:10:flags"),
            (with_ints([1 | 8, 20, 1, 1]), "command:10:attack-target"),
            (with_ints([1 | 8, 20, 0, 0]), "command:10:despawn-type"),
            (with_ints([1 | 8, 20, 0, 12]), "command:10:despawn-type"),
        ] {
            assert_eq!(compiled(&source, &[command]).unwrap_err(), reason);
        }
    }

    // MoveOptions: 0x1 pathfinding, 0x2 walk, 0x4 run, 0x8 fly, 0x40 force destination, 0x100 line.
    #[test]
    fn a_move_keeps_its_travel_time_gait_route_and_facing() {
        let source = source();
        let moved = |longs: [u32; 4], orientation: f32| {
            let mut command = step(3, longs);
            command.position = [10.5, -20.25, 3.0, orientation];
            compiled(&source, &[command])
        };
        for (longs, orientation, expected) in [
            (
                [0, 1800, 0x45, 2],
                0.0,
                "move-inform:0:run:10.5:-20.25:3:none:1800:path.force",
            ),
            (
                [0, 0, 0x2, 0],
                1.5,
                "move:walk:10.5:-20.25:3:1.5:0:straight",
            ),
            (
                [0, 0, 0, 1],
                0.0,
                "move:inherit:10.5:-20.25:3:none:0:straight:forced",
            ),
            (
                [1, 0, 1, 2],
                0.0,
                "move-inform:0:offset:inherit:10.5:-20.25:3:none:0:path",
            ),
            (
                [2, 0, 5, 0],
                1.5,
                "move:around:run:10.5:-20.25:3:1.5:0:path",
            ),
            (
                [3, 0, 322, 0],
                5.0,
                "move:random:walk:10.5:-20.25:3:5:0:straight",
            ),
        ] {
            assert_eq!(
                moved(longs, orientation).unwrap(),
                [format!("source>optional-selected,{expected}")]
            );
        }
        assert_eq!(
            moved([4, 0, 0, 0], 0.0).unwrap_err(),
            "command:3:coordinates-type"
        );
        for options in [0x10, 0x20, 0x200] {
            assert_eq!(
                moved([0, 0, options, 0], 0.0).unwrap_err(),
                "command:3:movement-options"
            );
        }
        let mut to_a_point = step(3, [0, 0, 0x1, 2]);
        to_a_point.position = [10.5, -20.25, 3.0, 0.0];
        to_a_point.ints = [7, 0, 0, 0];
        assert_eq!(
            compiled(&source, &[to_a_point]).unwrap(),
            ["source>optional-selected,move-inform:7:inherit:10.5:-20.25:3:none:0:path"]
        );
    }

    #[test]
    fn delayed_commands_keep_the_source_guid_after_forced_despawn() {
        let source = source();
        for delay in [0, 3000] {
            let mut later = step(71, [0; 4]);
            later.delay = 4;
            let steps = compiled(&source, &[step(18, [delay, 0, 0, 0]), later]).unwrap();
            assert!(steps
                .last()
                .unwrap()
                .ends_with("source>optional-selected,respawn-creature:0"));
        }
    }

    // vmangos TemporaryFactionFlags and SCRIPT_COMMAND_MODIFY_FLAGS options.
    #[test]
    fn fizzule_and_calvin_restore_faction_at_home_or_by_explicit_reset() {
        let mut source = source();
        source.factions.extend([35, 168]);
        for (faction, flags, expected) in [
            (35, 4, "faction-until-home:35"),
            (168, 5, "faction-until-home:168"),
            (0, 0, "restore-faction"),
            (0, 1, "restore-faction"),
        ] {
            let command = step(22, [faction, flags, 0, 0]);
            assert_eq!(
                source
                    .compile_command(&command, &mut Default::default(), &HashSet::new())
                    .unwrap(),
                expected
            );
            assert_eq!(
                compiled(&source, &[command]).unwrap(),
                [format!("source>optional-selected,{expected}")]
            );
        }
    }

    #[test]
    fn mathredis_replaces_gossip_with_questgiver_and_back() {
        let script = [step(2, [147, 1, 0, 0]), step(2, [147, 2, 0, 0])];
        assert_eq!(
            compiled(&source(), &script).unwrap(),
            [
                "source>optional-selected,set-npc-flags:1",
                "source>optional-selected,set-npc-flags:2",
            ]
        );
    }

    #[test]
    fn a_faction_or_flag_the_module_does_not_name_refuses_the_script() {
        let mut source = source();
        source.factions.insert(35);
        for (command, expected) in [
            (step(22, [35, 1, 0, 0]), "set-faction:35:permanent"),
            (
                step(22, [35, 3, 0, 0]),
                "set-faction:35:combat-stop-or-respawn",
            ),
            (step(4, [147, 3, 0, 0]), "modify-npc-flags:3:toggle"),
            (step(4, [46, 256, 2, 0]), "modify-unit-flags:256:remove"),
            (step(4, [46, 770, 2, 0]), "modify-unit-flags:770:remove"),
            (step(4, [46, 898, 1, 0]), "modify-unit-flags:898:add"),
            (step(4, [46, 642, 2, 0]), "modify-unit-flags:642:remove"),
            (step(4, [46, 131584, 1, 0]), "modify-unit-flags:131584:add"),
            (
                step(4, [46, 131970, 2, 0]),
                "modify-unit-flags:131970:remove",
            ),
        ] {
            assert_eq!(
                compiled(&source, &[command]).unwrap(),
                [format!("source>optional-selected,{expected}")]
            );
        }
        for (command, reason) in [
            (step(22, [36, 0, 0, 0]), "command:22:faction-template"),
            (step(22, [35, 8, 0, 0]), "command:22:parameters"),
            (step(4, [147, 8, 1, 0]), "command:4:flags"),
            (step(4, [46, 4, 1, 0]), "command:4:flags"),
            (step(4, [46, 131974, 2, 0]), "command:4:flags"),
            (step(4, [9, 16, 1, 0]), "command:4:field"),
        ] {
            assert_eq!(compiled(&source, &[command]).unwrap_err(), reason);
        }
    }

    #[test]
    fn fitzsimmons_keeps_three_random_lists_and_each_lists_own_lines() {
        let mut source = source();
        for (script, mode, ids) in [
            (123901, 2, [559, 562, 561, 0]),
            (123902, 0, [552, 553, 554, 556]),
            (123903, 0, [557, 552, 553, 554]),
        ] {
            let mut command = step(0, [mode, 0, 0, 0]);
            command.ints = ids;
            for id in ids.into_iter().filter(|id| *id != 0) {
                spoken(&mut source, id as u32);
            }
            source.scripts.insert(script, vec![command]);
        }
        let mut talk = event([123901, 123902, 123903]);
        talk.entry = 1239;
        talk.id = 123901;
        talk.kind = 1;
        talk.flags = 3;
        talk.params = [1000, 15000, 150000, 180000];
        let entries = HashSet::from([1239]);
        let (rule, compiled) = source
            .compile_event(&talk, &entries, &Scripts::compile(&source, &entries))
            .unwrap();
        assert!(rule.ends_with(
            "repeat:150000:180000,lists:1:1.2.3:,script:0:0:always,speak:emote:provided:559.562.561+speak:say:provided:552.553.554.556+speak:say:provided:557.552.553.554"
        ));
        assert_eq!(
            compiled.texts,
            BTreeSet::from([552, 553, 554, 556, 557, 559, 561, 562])
        );
    }

    #[test]
    fn both_compilers_keep_speech_overrides_and_stop_at_the_first_empty_slot() {
        let mut source = source();
        for id in [559, 562, 561, 7979] {
            spoken(&mut source, id);
        }
        let direct = |command: &Command| {
            source.compile_command(
                command,
                &mut super::super::Compiled::default(),
                &HashSet::new(),
            )
        };
        for (kind, mode, relay) in [
            (0, "say", "talk"),
            (1, "yell", "talk-as:1"),
            (2, "emote", "talk-as:2"),
            (3, "boss-emote", "talk-as:4"),
            (4, "whisper", "talk-as:5"),
            (6, "zone-yell", "talk-as:6"),
            (7, "zone-emote", "talk-as:7"),
        ] {
            let mut command = step(0, [kind, 0, 0, 0]);
            command.ints = [559, 562, 561, 0];
            assert_eq!(
                direct(&command).unwrap(),
                format!("speak:{mode}:provided:559.562.561")
            );
            assert_eq!(
                compiled(&source, &[command]).unwrap(),
                [format!("source>optional-selected,{relay}:559.562.561")]
            );
        }
        let mut command = step(0, [1, 0, 0, 0]);
        command.ints = [7979, 0, 9999, 0];
        assert_eq!(direct(&command).unwrap(), "speak:yell:provided:7979");
        command.longs[0] = 5;
        assert!(direct(&command).is_err());
        assert!(compiled(&source, &[command]).is_err());
    }

    #[test]
    fn examination_speech_and_credit_preserve_chat_type_and_delay() {
        let mut source = source();
        spoken(&mut source, 55);
        let mut speech = step(0, [2, 0, 0, 0]);
        speech.ints[0] = 55;
        speech.delay = 1;
        let mut credit = step(7, [41, 20, 1, 0]);
        credit.delay = 33;
        let script = compile_script(
            &source,
            &HashSet::new(),
            ScriptTable::Generic,
            2608,
            &[speech, credit],
        )
        .unwrap();
        let encoded = script.encode(2608);
        assert!(encoded.contains("1000,0,1,source>optional-selected,talk-as:2:55"));
        assert!(encoded.contains(
            "33000,0,3,source>optional-selected,creature-control:script-quest-event:41:20:1"
        ));
        assert_eq!(script.quests, BTreeSet::from([41]));
    }

    #[test]
    fn common_kitten_stays_for_the_transformation_then_follows_its_owner() {
        let mut source = source();
        source.event_ai_entries.insert(9937);
        source.spells.insert(16510);
        spoken(&mut source, 5939);
        spoken(&mut source, 5940);
        let mut spawn = event([993701, 0, 0]);
        spawn.id = 993701;
        spawn.entry = 9937;
        spawn.kind = 11;
        source.events.push(spawn);
        let mut start = step(39, [993701, 0, 0, 0]);
        start.ints[0] = 100;
        source
            .scripts
            .insert(993701, vec![step(59, [0; 4]), step(88, [0; 4]), start]);

        // Condition 9996 checks the approaching creature's entry after the subject swap.
        source
            .predicates
            .insert(9996, Some("condition.9996".into()));
        let mut arrival = event([993702, 0, 0]);
        arrival.id = 993702;
        arrival.entry = 9937;
        arrival.kind = 10;
        arrival.condition = 9996;
        arrival.params = [0, 20, 0, 0];
        source.events.push(arrival);
        source.scripts.insert(
            993702,
            vec![
                step(18, [60000, 0, 0, 0]),
                step(88, [0; 4]),
                step(4, [147, 1, 1, 0]),
            ],
        );

        let mut jump = step(0, [0; 4]);
        jump.ints[0] = 5939;
        let mut movement = step(3, [0, 1762, 0, 2]);
        movement.position = [4582.28, -216.298, 300.374, 0.0];
        let mut visual = step(15, [16510, 0, 0, 0]);
        visual.delay = 4;
        visual.flags = TARGET_SELF;
        let mut change = step(27, [10042, 0, 0, 0]);
        change.delay = 4;
        let mut emote = step(0, [0; 4]);
        emote.delay = 5;
        emote.target = 9;
        emote.ints[0] = 5940;
        let mut follow = step(88, [1, 0, 0, 0]);
        follow.delay = 5;
        source.delayed.insert(
            "generic_scripts",
            BTreeMap::from([(993701, vec![jump, movement, visual, change, emote, follow])]),
        );

        let entries = HashSet::from([9937, 10042]);
        let (plan, _) = source.assemble(&entries, &entries);
        assert!(plan.definition_rows[0]
            .contains("set-react-state:passive+command-state:stay+start-script:993701"));
        assert!(plan.definition_rows[0].contains("993702,ooc-los:any:20"));
        assert!(plan.definition_rows[0]
            .contains("condition.9996,force-despawn:60000+command-state:stay+npc-flags:1:add"));
        let relay = &plan.relay_definition_rows[0];
        assert!(relay.contains("4000,0,7,source>optional-selected,update-creature-template:10042"));
        assert!(relay.contains("5000,0,9,source>source-owner,talk:5940"));
        assert!(relay
            .contains("5000,0,11,source>optional-selected,creature-control:command-state:follow"));
    }

    #[test]
    fn mist_starts_following_and_clears_the_escort_before_respawning_on_failure() {
        let mut source = source();
        source.evaluable.extend([3519, 6303]);
        source.factions.insert(10);
        source.quests.insert(938);
        let mut start = step(61, [938, 540, 0, 0]);
        start.flags = ABORT_ON_FAILURE;
        start.ints = [3519, 93801, 6303, 93802];
        let follow = step(93, [1, 0, 0, 0]);
        let commands = [
            start,
            step(22, [10, 1, 0, 0]),
            step(4, [46, 512, 2, 0]),
            step(4, [147, 2, 2, 0]),
            follow.clone(),
        ];
        let entries = HashSet::from([100]);
        let start =
            compile_script(&source, &entries, ScriptTable::QuestStart, 938, &commands).unwrap();
        assert!(start
            .steps
            .last()
            .unwrap()
            .ends_with("source>optional-selected,follow-escort:1"));
        let failure = [
            step(70, [938, 0, 0, 0]),
            step(93, [0; 4]),
            step(4, [46, 768, 1, 0]),
            step(4, [147, 2, 1, 0]),
            step(22, [0; 4]),
            step(71, [1, 0, 0, 0]),
        ];
        let end = compile_script(&source, &entries, ScriptTable::Generic, 93802, &failure).unwrap();
        assert!(end.steps[2].ends_with(",follow-escort:0"));
        assert!(end.steps[5].ends_with(",restore-faction"));
        assert!(end.steps[6].ends_with(",respawn-creature:1"));
        assert_eq!(
            source
                .compile_command(&follow, &mut super::super::Compiled::default(), &entries)
                .unwrap(),
            "follow-escort:1"
        );
    }

    #[test]
    fn group_starts_pin_the_child_and_reject_missing_or_weighted_scripts() {
        let mut source = source();
        let mut start = step(90, [5, 0, 0, 0]);
        start.ints[0] = 100;
        let table = ScriptTable::CreatureMovement;
        assert_eq!(
            compiled_for(&source, table, start.clone()).unwrap(),
            "source>optional-selected,start-for-all:5:group:0:0"
        );
        source.scripts.insert(10, vec![start.clone()]);
        source.events.push(event([10, 0, 0]));
        let entries = HashSet::from([100]);
        assert!(source
            .assemble(&entries, &entries)
            .0
            .definition_rows
            .is_empty());
        source.delayed.insert(
            "generic_scripts",
            BTreeMap::from([(5, vec![step(34, [1, 0, 0, 0])])]),
        );
        let (plan, _) = source.assemble(&entries, &entries);
        let version = crate::eventai::encoded_catalogue_version(&plan.relay_definition_rows);
        assert!(plan.definition_rows[0]
            .contains(&format!("start-for-all:5:group:0:0:provided:{version}")));
        start.ints[0] = 50;
        assert!(compiled_for(&source, table, start).is_err());
    }

    #[test]
    fn dragonslayer_keeps_the_speaker_as_target_even_without_a_waypoint_invoker() {
        let mut source = source();
        let mut start = step(92, [21002, 1637, 1, 0]);
        start.flags = SWAP_INITIAL;
        assert_eq!(
            compiled_for(&source, ScriptTable::CreatureMovement, start.clone()).unwrap(),
            "source>source,start-for-all:21002:zone:1637:1"
        );
        start.flags = 0;
        source.scripts.insert(10, vec![start]);
        source.events.push(event([10, 0, 0]));
        source.spells.insert(22888);
        source.delayed.insert(
            "generic_scripts",
            BTreeMap::from([(21002, vec![step(74, [22888, 0, 0, 0])])]),
        );
        let entries = HashSet::from([100]);
        let (plan, _) = source.assemble(&entries, &entries);
        assert!(plan.definition_rows[0].contains("start-for-all:21002:zone:1637:1:provided:"));
        assert!(plan.relay_definition_rows[0].contains("add-aura:22888:0"));
    }

    #[test]
    fn sethir_starts_the_generic_script_for_players_with_himself_as_target() {
        let mut source = source();
        let mut start = step(68, [690902, 3, 0, 15]);
        start.flags = TARGET_SELF;
        source.scripts.insert(10, vec![start]);
        source.events.push(event([10, 0, 0]));
        let entries = HashSet::from([100]);
        let (plan, _) = source.assemble(&entries, &entries);
        assert!(plan.definition_rows.is_empty());

        let mut say = step(0, [0; 4]);
        say.flags = SWAP_INITIAL;
        say.ints[0] = 2981;
        say.condition = 20264;
        source.evaluable.insert(20264);
        spoken(&mut source, 2981);
        source
            .delayed
            .insert("generic_scripts", BTreeMap::from([(690902, vec![say])]));
        let (plan, _) = source.assemble(&entries, &entries);
        let version = crate::eventai::encoded_catalogue_version(&plan.relay_definition_rows);
        assert!(plan.definition_rows[0]
            .contains(&format!("start-for-all:690902:3:0:15:self:{version}")));
        let child = &plan.relay_definition_rows[0];
        assert!(child.contains("selected>source,skip-unless:20264"));
        assert!(child.contains("selected>source,talk:2981"));
    }

    #[test]
    fn delayed_area_starts_preserve_the_final_pair_and_require_a_valid_child() {
        let mut source = source();
        let mut start = step(68, [20899, 2, 3988, 100]);
        start.delay = 3;
        start.target = 13;
        start.target_params = [20899, 50];
        start.flags = SWAP_FINAL | TARGET_SELF | ABORT_ON_FAILURE;
        source.world.object_types.insert(20899, (0, 0));
        let script = compile_script(
            &source,
            &HashSet::from([3988]),
            ScriptTable::Event,
            691,
            &[start],
        )
        .unwrap();
        assert_eq!(script.dependencies, [20899]);
        assert_eq!(script.scheduled, 3);
        assert_eq!(script.steps[1], "3000,0,1,nearby-gameobject:20899:50>nearby-gameobject:20899:50,start-for-all:20899:2:3988:100");
        for longs in [
            [0, 1, 0, 1],
            [42, 4, 0, 1],
            [42, 2, 100, 0],
            [42, 2, 999, 1],
            [42, 0, 999, 1],
        ] {
            assert!(compiled_for(&source, ScriptTable::Generic, step(68, longs)).is_err());
        }
        assert!(compiled_for(&source, ScriptTable::Generic, step(68, [1589103, 0, 0, 25])).is_ok());
    }

    #[test]
    fn weighted_starts_preserve_unused_probability_and_delayed_order() {
        let mut source = source();
        let mut start = step(39, [20, 21, 0, 0]);
        start.ints = [30, 50, 0, 0];
        source.scripts.insert(10, vec![start]);
        source.events.push(event([10, 0, 0]));
        let mut later = step(28, [8, 0, 0, 0]);
        later.delay = 2;
        later.flags = 8;
        source.delayed.insert(
            "generic_scripts",
            BTreeMap::from([
                (20, vec![step(25, [1, 0, 0, 0]), later]),
                (21, vec![step(28, [3, 0, 0, 0])]),
            ]),
        );
        let (plan, _) = source.assemble(&HashSet::from([100]), &HashSet::from([100]));
        assert_eq!(plan.relay_definition_rows.len(), 2);
        assert!(plan.relay_definition_rows[0].contains("2000,0,2,source>source,failure-policy:abort~2000,0,3,source>optional-selected,set-stand-state:8"));
        let rule = &plan.definition_rows[0];
        let weights = rule
            .split("start-script:")
            .nth(1)
            .unwrap()
            .split(':')
            .next()
            .unwrap()
            .split('.')
            .collect::<Vec<_>>();
        assert_eq!(weights.iter().filter(|id| **id == "20").count(), 30);
        assert_eq!(weights.iter().filter(|id| **id == "21").count(), 50);
        assert_eq!(weights.iter().filter(|id| **id == "0").count(), 20);
    }

    #[test]
    fn snapshot_drift_reports_the_event_that_calls_a_skipped_script() {
        let mut source = source();
        let mut start = step(39, [20, 0, 0, 0]);
        start.ints[0] = 100;
        source.scripts.insert(10, vec![start]);
        source.events.push(event([10, 0, 0]));
        source
            .delayed
            .insert("generic_scripts", BTreeMap::from([(20, Vec::new())]));
        let (plan, report) = source.assemble(&HashSet::from([100]), &HashSet::from([100]));
        assert!(plan.definition_rows.is_empty());
        assert!(plan.relay_definition_rows.is_empty());
        assert_eq!(
            report["findings"][0]["code"],
            "eventai.script:20:no-loadable-commands"
        );
        assert_eq!(
            report["findings"][0]["source_ids"],
            serde_json::json!(["event:1:creature:100"])
        );
    }

    #[test]
    fn unsupported_child_rejects_its_calling_event_without_partial_scripts() {
        for change in [0, 1, 2, 3] {
            let mut source = source();
            let mut start = step(39, [20, 0, 0, 0]);
            start.ints[0] = 100;
            source.scripts.insert(10, vec![start.clone()]);
            source.events.push(event([10, 0, 0]));
            let mut child = step(28, [3, 0, 0, 0]);
            match change {
                0 => child.condition = 7,
                1 => child.target = 11,
                2 => child = start,
                _ => child = step(999, [0; 4]),
            }
            source
                .delayed
                .insert("generic_scripts", BTreeMap::from([(20, vec![child])]));
            let (plan, report) = source.assemble(&HashSet::from([100]), &HashSet::from([100]));
            assert!(plan.definition_rows.is_empty());
            assert!(plan.relay_definition_rows.is_empty());
            assert_eq!(report["counts"]["dropped_rules"], 1);
        }
    }

    #[test]
    fn andorov_wave_edits_charge_each_outcome_once() {
        let mut start = step(61, [15391, 180, 0, 0]);
        start.ints = [0, 153912, 0, 153921];
        let mut edit = step(69, [15391, 0, 0, 0]);
        edit.ints = [0, 153912, 15391, 153921];
        let mut source = source();
        source.evaluable.insert(15391);
        let script = compile_script(
            &source,
            &HashSet::new(),
            ScriptTable::Generic,
            153911,
            &[start, edit],
        )
        .unwrap();
        assert_eq!(script.dependencies, [153912, 153921]);
        assert!(script.steps.last().unwrap().contains("map-event:69:15391"));
    }

    #[test]
    fn repeated_child_starts_each_charge_the_expanded_work_budget() {
        let mut source = source();
        let mut start = step(39, [21, 0, 0, 0]);
        start.ints[0] = 100;
        source.delayed.insert(
            "generic_scripts",
            BTreeMap::from([
                (20, vec![start; 3]),
                (21, vec![step(28, [3, 0, 0, 0]); 1500]),
            ]),
        );
        let scripts = Scripts::compile(&source, &HashSet::new());
        assert!(scripts.closure([21]).is_ok());
        assert!(scripts.closure([20]).unwrap_err().ends_with("work-budget"));
    }
}
