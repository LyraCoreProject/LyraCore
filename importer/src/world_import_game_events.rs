// vmangos `GameEventMgr::LoadFromDB` for spawns, creature data, quests and mail;
// docs/schema.md#game-events first.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{bail, Context, Result};
use lyracore_shared::game_event::DARKMOON_FAIRE_EVENTS;

use super::{
    collect_gameobject_spawns, gameobject_pools, go_guid, world_guid, DumpPlan, WorldImportArgs,
    ALL_PLAYABLE_RACE_MASK,
};
use crate::creature_population;
use crate::dump::{parse_table, TableRows};
use crate::load::{Row, TableLoad};

pub(crate) const FAMILY: &str = lyracore_package_delta::EVENT_FAMILY;

const DAY_SECS: i64 = 86_400;

/// Where a world GameObject placement went in the gameobjects family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Placement {
    Static,
    Pooled {
        root: u64,
    },
    /// In a pool that never spawns, or outside the World Import Scope.
    Absent,
}

/// The import's Game Event Links: spawn links and the top-level pools events gate.
#[derive(Debug, Default)]
struct Links {
    /// `(spawn guid, event entry, while inactive)`.
    spawns: Vec<(u64, u32, bool)>,
    pools: BTreeMap<u64, u32>,
    absent: usize,
}

impl Links {
    fn add(&mut self, spawn_guid: u64, event: i32) {
        self.spawns
            .push((spawn_guid, event.unsigned_abs(), event < 0));
    }
}

/// Resolves `game_event_gameobject` rows against where their placements went. A positive event on
/// a pooled placement gates its whole top-level pool, the first such event winning, and a negative
/// one links the placement's pool point, as vmangos `GameEventMgr::LoadFromDB` does.
fn resolve_object_links(
    links: &mut Links,
    rows: impl IntoIterator<Item = (u32, i32)>,
    placement: impl Fn(u32) -> Placement,
) {
    for (guid, event) in rows {
        match placement(guid) {
            Placement::Static => links.add(go_guid(guid), event),
            Placement::Pooled { root } if event > 0 => {
                links.pools.entry(root).or_insert(event.unsigned_abs());
            }
            Placement::Pooled { .. } => links.add(gameobject_pools::point_guid(guid), event),
            Placement::Absent => links.absent += 1,
        }
    }
}

/// Unix seconds of a vmangos `YYYY-MM-DD HH:MM:SS` time on the Realm Clock, which is UTC. The
/// zero date reads as 0, as MySQL `UNIX_TIMESTAMP` gives it.
fn source_time_secs(text: &str) -> Result<i64> {
    calendar_secs(text).with_context(|| format!("game_event: invalid time {text:?}"))
}

fn calendar_secs(text: &str) -> Option<i64> {
    let fields = |part: &str, separator: char| -> Option<Vec<i64>> {
        part.split(separator)
            .map(|field| field.parse().ok())
            .collect()
    };
    let (date, time) = text.trim().split_once(' ')?;
    let [year, month, day] = <[i64; 3]>::try_from(fields(date, '-')?).ok()?;
    let [hour, minute, second] = <[i64; 3]>::try_from(fields(time, ':')?).ok()?;
    if [year, month, day, hour, minute, second] == [0; 6] {
        return Some(0);
    }
    if !(0..24).contains(&hour) || !(0..60).contains(&minute) || !(0..60).contains(&second) {
        return None;
    }
    let (month, day) = (u32::try_from(month).ok()?, u32::try_from(day).ok()?);
    if !(1..=12).contains(&month) {
        return None;
    }
    let days = lyracore_shared::calendar::days_from_civil(year, month, day);
    (lyracore_shared::calendar::civil_from_days(days) == (year, month, day))
        .then_some(days * DAY_SECS + hour * 3_600 + minute * 60 + second)
}

/// `game_event` rows by entry. Entry 0 is reserved in vmangos and skipped.
fn definitions(dump: &(impl TableRows + ?Sized)) -> Result<BTreeMap<u32, Row>> {
    let mut rows = BTreeMap::new();
    for row in parse_table(dump, "game_event")?.iter() {
        let entry: u32 = row.number("entry")?;
        let length: u32 = row.number("length")?;
        if entry == 0 || length == 0 {
            continue;
        }
        let start = source_time_secs(row.text("start_time")?)?;
        let end = source_time_secs(row.text("end_time")?)?;
        let occurrence: u32 = row.number("occurence")?;
        let scripted = row.number::<u8>("hardcoded")? != 0;
        let min = row.number::<u32>("patch_min")?;
        let max = row.number::<u32>("patch_max")?;
        // GameEventMgr repairs malformed ranges to 0..=10.
        let disabled = row.number::<u8>("disabled")? != 0
            || (min <= max && max <= 10 && !(min..=max).contains(&crate::source_selection::PATCH));
        let description = row.optional_text("description")?.unwrap_or_default();
        let row = definition(
            entry,
            (start, end),
            (occurrence, length),
            row.number("holiday")?,
            scripted,
            disabled,
            description.trim(),
        );
        if rows.insert(entry, row).is_some() {
            bail!("game_event {entry}: duplicate entry");
        }
    }
    Ok(rows)
}

/// One `game_event` row; its start and end are Realm Clock seconds.
fn definition(
    entry: u32,
    (start, end): (i64, i64),
    (occurrence, length): (u32, u32),
    holiday_id: u32,
    scripted: bool,
    disabled: bool,
    description: &str,
) -> Row {
    Row::new()
        .with("event_entry", entry)
        .with("start_secs", start)
        .with("end_secs", end)
        .with("occurrence_mins", occurrence)
        .with("length_mins", length)
        .with("scripted", scripted)
        .with("disabled", disabled)
        .with("description", description)
        .with("holiday_id", holiday_id)
}

fn signed_links(dump: &(impl TableRows + ?Sized), table: &str) -> Result<Vec<(u32, i32)>> {
    let mut links = Vec::new();
    for row in parse_table(dump, table)?.iter() {
        let guid: u32 = row.number("guid")?;
        let event: i32 = row.number("event")?;
        if event == 0 {
            continue;
        }
        links.push((guid, event));
    }
    Ok(links)
}

/// `game_event_quest` as quest to event. Event 0 is reserved in vmangos and skipped; of a quest's
/// several events the first is kept.
fn event_quests(
    rows: impl IntoIterator<Item = (u32, u32)>,
    valid: impl Fn(u32) -> bool,
) -> BTreeMap<u32, u32> {
    let mut quests = BTreeMap::new();
    for (quest, event) in rows
        .into_iter()
        .filter(|&(_, event)| event != 0 && valid(event))
    {
        quests.entry(quest).or_insert(event);
    }
    quests
}

/// A `game_event_creature_data` row after patch selection.
#[derive(Clone, Copy, Debug)]
struct SourceCreatureData {
    guid: u32,
    event: u32,
    entry: u32,
    display: u32,
    equipment: u32,
    start_spell: u32,
    end_spell: u32,
}

/// What the World Source holds that a creature data row names.
struct CreatureDataSources<'a> {
    /// Each kept creature placement's spawn guid, by source guid.
    spawns: &'a BTreeMap<u32, u64>,
    /// `creature_equip_template` item choices by equipment entry.
    equipment: &'a EquipmentChoices,
    creature_templates: &'a BTreeSet<u32>,
    spells: &'a BTreeSet<u32>,
    alternates: &'a BTreeMap<u32, u32>,
}

/// A `game_event_creature_data` row as the Module applies it.
#[derive(Debug, PartialEq)]
struct CreatureData {
    spawn_guid: u64,
    event: u32,
    entry: u32,
    display: u32,
    alternate: u32,
    equipment: [u32; 3],
    choices: Vec<[u32; 4]>,
    start_spell: u32,
    end_spell: u32,
}

#[derive(Debug, Default)]
struct CreatureDataPlan {
    rows: Vec<CreatureData>,
    /// Rows whose placement the import leaves out.
    absent: usize,
}

/// vmangos `GameEventMgr::LoadFromDB` for `game_event_creature_data`: event 0 is reserved, and an
/// equipment, entry or spell the World Source lacks becomes none. A row left with nothing to change
/// is dropped. Rows keep source guid then event order, the order the Module tries them in.
fn creature_data(
    rows: impl IntoIterator<Item = SourceCreatureData>,
    sources: &CreatureDataSources,
) -> CreatureDataPlan {
    let mut rows: Vec<SourceCreatureData> = rows.into_iter().filter(|row| row.event != 0).collect();
    rows.sort_by_key(|row| (row.guid, row.event));
    let mut plan = CreatureDataPlan::default();
    for row in rows {
        let Some(&spawn_guid) = sources.spawns.get(&row.guid) else {
            plan.absent += 1;
            continue;
        };
        let (equipment, choices) = match sources.equipment.get(&row.equipment).map(Vec::as_slice) {
            Some([[weight, a, b, c]]) if *weight != 0 && [*a, *b, *c] != [0; 3] => {
                ([*a, *b, *c], Vec::new())
            }
            Some(rows) if rows.iter().any(|choice| choice[0] != 0) => ([0; 3], rows.to_vec()),
            _ => ([0; 3], Vec::new()),
        };
        let known = |spell: u32| {
            if sources.spells.contains(&spell) {
                spell
            } else {
                0
            }
        };
        let data = CreatureData {
            spawn_guid,
            event: row.event,
            entry: if sources.creature_templates.contains(&row.entry) {
                row.entry
            } else {
                0
            },
            display: row.display,
            alternate: sources
                .alternates
                .get(&row.display)
                .copied()
                .filter(|id| sources.alternates.contains_key(id))
                .unwrap_or(0),
            equipment,
            choices,
            start_spell: known(row.start_spell),
            end_spell: known(row.end_spell),
        };
        if data.display != 0
            || data.entry != 0
            || data.equipment != [0; 3]
            || !data.choices.is_empty()
            || data.start_spell != 0
            || data.end_spell != 0
        {
            plan.rows.push(data);
        }
    }
    plan
}

fn source_creature_data(dump: &(impl TableRows + ?Sized)) -> Result<Vec<SourceCreatureData>> {
    parse_table(dump, "game_event_creature_data")?
        .iter()
        .map(|row| {
            Ok(SourceCreatureData {
                guid: row.number("guid")?,
                event: row.number("event")?,
                entry: row.number("entry_id")?,
                display: row.number("display_id")?,
                equipment: row.number("equipment_id")?,
                start_spell: row.number("spell_start")?,
                end_spell: row.number("spell_end")?,
            })
        })
        .collect()
}

// Probability followed by the three virtual slots.
type EquipmentChoices = BTreeMap<u32, Vec<[u32; 4]>>;

fn equipment_choices(dump: &(impl TableRows + ?Sized)) -> Result<EquipmentChoices> {
    let mut choices: EquipmentChoices = BTreeMap::new();
    for row in parse_table(dump, "creature_equip_template")?.iter() {
        choices.entry(row.number("entry")?).or_default().push([
            row.number("probability")?,
            row.number("item1")?,
            row.number("item2")?,
            row.number("item3")?,
        ]);
    }
    Ok(choices)
}

fn entries(dump: &(impl TableRows + ?Sized), table: &str) -> Result<BTreeSet<u32>> {
    dump.columns(table, &["entry"])?
        .iter()
        .map(|row| row.number("entry"))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EventMail {
    event: i32,
    race_mask: u32,
    quest: u32,
    mail_template: u32,
    sender: u32,
}

/// What the World Source holds that a `game_event_mail` row names.
struct MailSources {
    /// Events of a length above 0, which vmangos `GameEventData::isValid` accepts.
    events: BTreeSet<u32>,
    quests: BTreeSet<u32>,
    creature_templates: BTreeSet<u32>,
}

/// The `game_event_mail` rows vmangos `GameEventMgr::LoadFromDB` keeps: a valid event, a race mask
/// that names a playable race, no quest or one that exists, and a creature sender. vmangos reads
/// `event` as unsigned, so a negative (event stop) row names no event and is dropped. The mail
/// template is client data, so the Module checks it when it sends.
fn event_mails(rows: impl IntoIterator<Item = EventMail>, sources: &MailSources) -> Vec<EventMail> {
    rows.into_iter()
        .filter(|mail| {
            u32::try_from(mail.event)
                .is_ok_and(|event| event != 0 && sources.events.contains(&event))
                && mail.race_mask & ALL_PLAYABLE_RACE_MASK != 0
                && (mail.quest == 0 || sources.quests.contains(&mail.quest))
                && sources.creature_templates.contains(&mail.sender)
        })
        .collect()
}

fn mail_sources(
    dump: &(impl TableRows + ?Sized),
    creature_templates: BTreeSet<u32>,
) -> Result<MailSources> {
    let events = creature_population::valid_events(dump)?;
    Ok(MailSources {
        events,
        quests: entries(dump, "quest_template")?,
        creature_templates,
    })
}

fn source_mails(dump: &(impl TableRows + ?Sized)) -> Result<Vec<EventMail>> {
    parse_table(dump, "game_event_mail")?
        .iter()
        .map(|row| {
            Ok(EventMail {
                event: row.number("event")?,
                race_mask: row.number("raceMask")?,
                quest: row.number("quest")?,
                mail_template: row.number("mailTemplateId")?,
                sender: row.number("senderEntry")?,
            })
        })
        .collect()
}

/// The scripted events whose script the Module still lacks in whole or in part, for the `events.scripted` finding.
fn unscripted_events(scripted: Vec<u32>) -> Vec<u32> {
    scripted
        .into_iter()
        .filter(|entry| !DARKMOON_FAIRE_EVENTS.contains(entry) && !matches!(*entry, 6 | 39 | 43))
        .collect()
}

pub(super) fn plan(dump: &(impl TableRows + ?Sized), args: &WorldImportArgs) -> Result<DumpPlan> {
    let definitions = definitions(dump)?;
    let creatures = creature_population::collect(dump, &args.scope)?;
    let objects = collect_gameobject_spawns(dump, &args.scope)?;
    let pools = gameobject_pools::collect(dump, &objects.placements)?;
    let kept: BTreeSet<u32> = objects.placements.iter().map(|p| p.db_guid).collect();

    let mut links = Links::default();
    for &(spawn_guid, event) in &creatures.event_links {
        links.add(spawn_guid, event);
    }
    resolve_object_links(
        &mut links,
        signed_links(dump, "game_event_gameobject")?
            .into_iter()
            .filter(|(_, event)| definitions.contains_key(&event.unsigned_abs())),
        |guid| match (kept.contains(&guid), pools.owns(guid), pools.root_of(guid)) {
            (false, _, _) | (true, true, None) => Placement::Absent,
            (true, true, Some(root)) => Placement::Pooled { root },
            (true, false, _) => Placement::Static,
        },
    );

    let quests = event_quests(
        parse_table(dump, "game_event_quest")?
            .iter()
            .map(|row| Ok((row.number("quest")?, row.number("event")?)))
            .collect::<Result<Vec<_>>>()?,
        |id| definitions.contains_key(&id),
    );
    let creature_templates = entries(dump, "creature_template")?;
    let mut rows = source_creature_data(dump)?;
    rows.retain(|row| definitions.contains_key(&row.event));
    // ObjectMgr::GetCreatureDisplayInfoRandomGender only substitutes an existing addon.
    let mut alternates = BTreeMap::new();
    if rows.iter().any(|row| row.display != 0) {
        let models = dump.columns(
            "creature_display_info_addon",
            &["display_id", "display_id_other_gender"],
        )?;
        alternates = models
            .iter()
            .map(|row| {
                Ok((
                    row.number::<u32>("display_id")?,
                    row.number::<u32>("display_id_other_gender")?,
                ))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
    }
    let event_creatures = creature_data(
        rows.into_iter()
            .filter(|row| definitions.contains_key(&row.event)),
        &CreatureDataSources {
            spawns: &creatures
                .spawns
                .iter()
                .map(|spawn| (spawn.0 as u32, world_guid(spawn.1, spawn.0)))
                .collect(),
            alternates: &alternates,
            equipment: &equipment_choices(dump)?,
            creature_templates: &creature_templates,
            spells: &entries(dump, "spell_template")?,
        },
    );
    let source_mails = source_mails(dump)?;
    let mails = if source_mails.is_empty() {
        Vec::new()
    } else {
        event_mails(source_mails, &mail_sources(dump, creature_templates)?)
    };

    let loads = event_loads(definitions, &links, &quests, &event_creatures, &mails);
    let rows = |table: &str| {
        loads
            .iter()
            .find(|load| load.table == table)
            .map_or(0, |load| load.rows.len())
    };
    eprintln!(
        "game events: {} links, {} event pools, {} event quests, {} creature data rows and {} \
         event mails; {} links and {} creature data rows name a spawn the import leaves out",
        rows("game_event_link"),
        rows("game_event_pool"),
        rows("game_event_quest"),
        rows("game_event_creature_data"),
        rows("game_event_mail"),
        links.absent,
        event_creatures.absent
    );

    let scripted = unscripted_events(
        parse_table(dump, "game_event")?
            .iter()
            .filter(|row| row.number::<u8>("hardcoded").is_ok_and(|flag| flag != 0))
            .map(|row| row.number("entry"))
            .collect::<Result<Vec<u32>>>()?,
    );
    let manifest = serde_json::json!({
        "format_version": 1,
        "source": "vmangos",
        "family": FAMILY,
        "patch": crate::source_selection::PATCH,
        "client_build": crate::source_selection::CLIENT_BUILD,
        "findings": [
            {"code": "events.scripted", "classification": "unsupported", "occurrences": scripted.len(), "source_ids": scripted},
        ],
    });
    Ok(DumpPlan {
        stamps: vec![(FAMILY, crate::load::row_count(&loads))],
        loads,
        world_source_manifest: Some(serde_json::to_string_pretty(&manifest)?),
        ..Default::default()
    })
}

/// The family's loads: definitions, links, event pools, quests, creature data and mails, then the
/// cleared statuses.
fn event_loads(
    definitions: BTreeMap<u32, Row>,
    links: &Links,
    quests: &BTreeMap<u32, u32>,
    event_creatures: &CreatureDataPlan,
    mails: &[EventMail],
) -> Vec<TableLoad> {
    let link_rows: Vec<Row> = links
        .spawns
        .iter()
        .zip(1u64..)
        .map(|(&(spawn_guid, event, while_inactive), link_id)| {
            Row::new()
                .with("link_id", link_id)
                .with("spawn_guid", spawn_guid)
                .with("event_entry", event)
                .with("while_inactive", while_inactive)
        })
        .collect();
    let pool_rows: Vec<Row> = links
        .pools
        .iter()
        .map(|(&pool, &event)| Row::new().with("pool_id", pool).with("event_entry", event))
        .collect();
    let quest_rows: Vec<Row> = quests
        .iter()
        .map(|(&quest, &event)| {
            Row::new()
                .with("quest_entry", quest)
                .with("event_entry", event)
        })
        .collect();
    let creature_data_rows: Vec<Row> = event_creatures
        .rows
        .iter()
        .zip(1u64..)
        .map(|(data, data_id)| {
            let [main_hand, off_hand, ranged] = data.equipment;
            let row = Row::new()
                .with("data_id", data_id)
                .with("spawn_guid", data.spawn_guid)
                .with("event_entry", data.event)
                .with("creature_entry", data.entry)
                .with("main_hand", main_hand)
                .with("off_hand", off_hand)
                .with("ranged", ranged)
                .with("start_spell", data.start_spell)
                .with("end_spell", data.end_spell)
                .with("display_id", data.display)
                .with("alternate_display_id", data.alternate);
            if data.choices.is_empty() {
                row
            } else {
                row.with(
                    "equipment_choices",
                    data.choices
                        .iter()
                        .flatten()
                        .flat_map(|v| v.to_le_bytes())
                        .collect::<Vec<u8>>(),
                )
            }
        })
        .collect();
    let mail_rows: Vec<Row> = mails
        .iter()
        .zip(1u64..)
        .map(|(mail, id)| {
            Row::new()
                .with("id", id)
                .with("event_entry", mail.event)
                .with("race_mask", mail.race_mask)
                .with("quest_entry", mail.quest)
                .with("mail_template_id", mail.mail_template)
                .with("sender_entry", mail.sender)
        })
        .collect();
    let load = |table, rows| TableLoad::new(FAMILY, table, rows);
    // An event pass that runs while the links reload settles on a partial link set. The
    // definitions' load clears the statuses first and this load clears them again last, so the
    // next pass walks every link again.
    vec![
        load("game_event", definitions.into_values().collect()),
        load("game_event_link", link_rows),
        load("game_event_pool", pool_rows),
        load("game_event_quest", quest_rows),
        load("game_event_creature_data", creature_data_rows),
        load("game_event_mail", mail_rows),
        load("game_event_status", Vec::new()),
    ]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn resolved(rows: &[(u32, i32)], placement: impl Fn(u32) -> Placement) -> Links {
        let mut links = Links::default();
        resolve_object_links(&mut links, rows.iter().copied(), placement);
        links
    }

    #[test]
    fn a_negative_event_links_its_spawn_to_show_while_the_event_does_not_run() {
        let links = resolved(&[(5, 7), (6, -27)], |_| Placement::Static);
        assert_eq!(
            links.spawns,
            [(go_guid(5), 7, false), (go_guid(6), 27, true)]
        );
    }

    #[test]
    fn a_link_to_a_placement_the_import_leaves_out_is_dropped() {
        let links = resolved(&[(5, 7)], |_| Placement::Absent);
        assert!(links.spawns.is_empty());
        assert_eq!(links.absent, 1);
    }

    #[test]
    fn a_pooled_placements_event_gates_its_top_level_pool_and_the_first_event_wins() {
        let links = resolved(&[(5, 7), (6, 11), (8, 12)], |guid| match guid {
            5 | 6 => Placement::Pooled { root: 40 },
            _ => Placement::Pooled { root: 41 },
        });
        assert!(links.spawns.is_empty());
        assert_eq!(links.pools, BTreeMap::from([(40, 7), (41, 12)]));
    }

    #[test]
    fn a_negative_event_on_a_pooled_placement_links_its_pool_point() {
        let links = resolved(&[(5, -7)], |_| Placement::Pooled { root: 40 });
        assert!(links.pools.is_empty());
        // The GameObject high part, the pool tag, the imported point band and the source guid.
        assert_eq!(links.spawns, [(0xF110_8100_0000_0005, 7, true)]);
    }

    #[test]
    fn a_quest_keeps_its_first_event_and_the_reserved_event_is_skipped() {
        assert_eq!(
            event_quests([(8, 10), (9, 0), (8, 12), (11, 12)], |_| true),
            BTreeMap::from([(8, 10), (11, 12)])
        );
    }

    fn source_row(
        guid: u32,
        event: u32,
        entry: u32,
        equipment: u32,
        start_spell: u32,
    ) -> SourceCreatureData {
        SourceCreatureData {
            guid,
            event,
            entry,
            display: 0,
            equipment,
            start_spell,
            end_spell: 0,
        }
    }

    fn creature_data_of(rows: &[SourceCreatureData]) -> CreatureDataPlan {
        creature_data(
            rows.iter().copied(),
            &CreatureDataSources {
                spawns: &BTreeMap::from([(76, 900), (77, 901)]),
                equipment: &BTreeMap::from([
                    (50_001, vec![[1, 2_715, 143, 0]]),
                    (60, vec![[3, 1, 0, 0], [1, 2, 0, 0]]),
                ]),
                creature_templates: &BTreeSet::from([15_724]),
                spells: &BTreeSet::from([26_115]),
                alternates: &BTreeMap::from([(1_234, 1_235), (1_235, 0), (1_236, 1_237)]),
            },
        )
    }

    #[test]
    fn a_creature_data_row_drops_what_the_world_source_lacks_and_a_row_left_empty() {
        let plan = creature_data_of(&[
            source_row(77, 34, 15_724, 0, 26_115),
            source_row(76, 35, 99, 7, 33_014),
            source_row(76, 27, 0, 50_001, 0),
            source_row(76, 0, 15_724, 0, 0),
            source_row(78, 34, 15_724, 0, 26_115),
        ]);
        assert_eq!(
            plan.rows,
            [
                CreatureData {
                    spawn_guid: 900,
                    event: 27,
                    entry: 0,
                    display: 0,
                    alternate: 0,
                    choices: Vec::new(),
                    equipment: [2_715, 143, 0],
                    start_spell: 0,
                    end_spell: 0,
                },
                CreatureData {
                    spawn_guid: 901,
                    event: 34,
                    entry: 15_724,
                    display: 0,
                    alternate: 0,
                    choices: Vec::new(),
                    equipment: [0; 3],
                    start_spell: 26_115,
                    end_spell: 0,
                },
            ]
        );
        assert_eq!(plan.absent, 1);
    }

    #[test]
    fn a_display_only_event_loads_both_models() {
        let plan = creature_data_of(&[SourceCreatureData {
            display: 1_234,
            ..source_row(76, 8, 0, 0, 0)
        }]);
        let loads = event_loads(
            BTreeMap::new(),
            &Links::default(),
            &BTreeMap::new(),
            &plan,
            &[],
        );
        assert_eq!(
            crate::load::loaded_text(&loads, "game_event_creature_data"),
            ["data_id=1,spawn_guid=900,event_entry=8,creature_entry=0,main_hand=0,off_hand=0,ranged=0,start_spell=0,end_spell=0,display_id=1234,alternate_display_id=1235"]
        );
    }

    #[test]
    fn event_equipment_preserves_weighted_choices_and_model() {
        let plan = creature_data_of(&[SourceCreatureData {
            display: 1_236,
            ..source_row(76, 8, 15_724, 60, 0)
        }]);
        assert_eq!(plan.rows[0].display, 1_236);
        assert_eq!(plan.rows[0].alternate, 0);
        assert_eq!(plan.rows[0].choices, [[3, 1, 0, 0], [1, 2, 0, 0]]);
        assert_eq!(plan.rows[0].equipment, [0; 3]);
    }

    #[test]
    fn only_a_start_row_of_a_valid_event_for_a_playable_race_from_a_creature_is_kept() {
        let kept = EventMail {
            event: 26,
            race_mask: 0x1,
            quest: 8_311,
            mail_template: 140,
            sender: 15_864,
        };
        let rows = [
            kept,
            EventMail { event: 0, ..kept },
            EventMail { event: -26, ..kept },
            EventMail { event: 27, ..kept },
            EventMail {
                race_mask: 0x100,
                ..kept
            },
            EventMail {
                quest: 8_312,
                ..kept
            },
            EventMail { sender: 1, ..kept },
        ];
        let sources = MailSources {
            events: BTreeSet::from([26]),
            quests: BTreeSet::from([8_311]),
            creature_templates: BTreeSet::from([15_864]),
        };
        assert_eq!(event_mails(rows, &sources), [kept]);
    }

    #[test]
    fn the_faire_fireworks_goblets_and_omen_minions_leave_the_scripted_finding() {
        assert_eq!(
            unscripted_events(vec![4, 5, 6, 13, 23, 24, 39, 43, 66]),
            [13, 66]
        );
    }

    #[test]
    fn a_source_time_reads_as_utc_seconds_and_the_zero_date_as_zero() {
        assert_eq!(
            source_time_secs("2020-06-21 20:00:00").unwrap(),
            1_592_769_600
        );
        assert_eq!(
            source_time_secs("2037-12-31 23:59:59").unwrap(),
            2_145_916_799
        );
        assert_eq!(source_time_secs("0000-00-00 00:00:00").unwrap(), 0);
    }

    #[test]
    fn a_source_time_that_is_no_calendar_time_is_refused() {
        for text in [
            "2021-02-29 00:00:00",
            "2021-13-01 00:00:00",
            "2021-01-01 24:00:00",
            "2021-01-01",
            "yesterday",
        ] {
            assert!(source_time_secs(text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_game_event_keeps_its_holiday_and_invalid_events_are_absent() {
        let events = crate::load::loaded_text(&sample_loads(), "game_event");
        assert!(events[0].ends_with("holiday_id=301"));
        assert!(!events
            .iter()
            .any(|event| event.starts_with("event_entry=9,")));
        assert_eq!(events.len(), 2);
    }

    #[test]
    fn out_of_patch_events_still_gate_links_but_invalid_events_do_not() {
        let loads = sample_loads();
        assert_eq!(
            crate::load::loaded_text(&loads, "game_event_quest"),
            [
                "quest_entry=100,event_entry=7",
                "quest_entry=101,event_entry=8"
            ]
        );
        let events = crate::load::loaded_text(&loads, "game_event");
        assert!(events[0].ends_with("holiday_id=301"));
        assert_eq!(events.len(), 2);
        assert!(events[1].contains("event_entry=8"));
        assert!(events[1].contains("disabled=true"));
    }

    /// One load of every table the `events` family builds, each with rows but the cleared
    /// statuses. Quest 101 links event 8, which is outside the selected patch, so `game_event` also
    /// holds its disabled row.
    pub(crate) fn sample_loads() -> Vec<TableLoad> {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE game_event (entry INTEGER, start_time TEXT, end_time TEXT,
                occurence INTEGER, length INTEGER, holiday INTEGER, hardcoded INTEGER, disabled INTEGER,
                description TEXT, patch_min INTEGER, patch_max INTEGER);
             INSERT INTO game_event VALUES
                (7,'2006-01-01 06:00:00','2030-12-31 06:00:00',10080,240,301,0,0,'Fishing Extravaganza',0,10),
                (8,'0000-00-00 00:00:00','0000-00-00 00:00:00',60,5,0,0,0,'Earlier',0,9),
                (9,'0000-00-00 00:00:00','0000-00-00 00:00:00',60,0,0,0,0,'Invalid',0,10);",
        );
        let mut links = resolved(&[(5, 7), (6, 7)], |guid| match guid {
            5 => Placement::Static,
            _ => Placement::Pooled { root: 900 },
        });
        links.add(world_guid(15_724, 77), 7);
        let mails = [EventMail {
            event: 7,
            race_mask: 1,
            quest: 100,
            mail_template: 5,
            sender: 15_724,
        }];
        let definitions = definitions(&source).unwrap();
        let quests = event_quests([(100, 9), (100, 7), (101, 8), (102, 999)], |id| {
            definitions.contains_key(&id)
        });
        event_loads(
            definitions,
            &links,
            &quests,
            &creature_data_of(&[source_row(77, 7, 15_724, 0, 26_115)]),
            &mails,
        )
    }
}
