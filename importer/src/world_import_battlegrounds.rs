// Before changing what the family keeps, read docs/data-ingestion.md#battlegrounds-family.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use lyracore_shared::battleground as shared;

use super::{collect_gameobject_spawns, go_guid, world_guid, DumpPlan, WorldImportArgs};
use crate::creature_population;
use crate::dump::{got, parse_table, TableRows};
use crate::load::{Row, TableLoad};

pub(crate) const FAMILY: &str = shared::IMPORT_FAMILY;
const GO_TYPE_TRAP: u32 = 6;

/// One `creature_battleground` or `gameobject_battleground` row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EventLink {
    db_guid: u32,
    event: u8,
    variant: u8,
    is_gameobject: bool,
}

/// An authored spawn the import kept: its map and its identity on the Shard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct KeptSpawn {
    map: i64,
    guid: u64,
}

#[derive(Debug, Default, PartialEq)]
struct EventSpawns {
    /// `(map, spawn guid, is GameObject, event, variant)` in source order.
    rows: Vec<(i64, u64, bool, u8, u8)>,
    /// Links whose spawn the import did not keep.
    absent: usize,
    /// Links to an event `battleground_events` does not describe for the spawn's map.
    undescribed: usize,
}

/// As vmangos `LoadBattleEventIndexes`: a link needs both events, a kept spawn, a described event.
fn event_spawns(
    links: &[EventLink],
    creatures: &BTreeMap<u32, KeptSpawn>,
    objects: &BTreeMap<u32, KeptSpawn>,
    described: &BTreeSet<(i64, u8, u8)>,
) -> EventSpawns {
    let mut resolved = EventSpawns::default();
    for link in links {
        if link.event == shared::event::NONE || link.variant == shared::event::NONE {
            continue;
        }
        let kept = if link.is_gameobject {
            objects.get(&link.db_guid)
        } else {
            creatures.get(&link.db_guid)
        };
        let Some(spawn) = kept else {
            resolved.absent += 1;
            continue;
        };
        if !described.contains(&(spawn.map, link.event, link.variant)) {
            resolved.undescribed += 1;
            continue;
        }
        resolved.rows.push((
            spawn.map,
            spawn.guid,
            link.is_gameobject,
            link.event,
            link.variant,
        ));
    }
    resolved
}

/// vmangos `GameObject::Update`: a battleground buff is a trap with a spell, radius 0, cooldown 3.
fn is_buff_trap(radius: i64, spell_id: i64, cooldown: i64) -> bool {
    radius == 0 && spell_id != 0 && cooldown == 3
}

fn buff_entries(dump: &(impl TableRows + ?Sized)) -> Result<BTreeSet<u64>> {
    let mut entries = BTreeSet::new();
    for row in parse_table(dump, "gameobject_template")?.iter() {
        if row.number::<u32>(got::TYPE)? == GO_TYPE_TRAP
            && is_buff_trap(
                row.number(got::DATA2)?,
                row.number(got::DATA3)?,
                row.number(got::DATA5)?,
            )
        {
            entries.insert(row.number(got::ENTRY)?);
        }
    }
    Ok(entries)
}

fn links(
    dump: &(impl TableRows + ?Sized),
    table: &str,
    is_gameobject: bool,
) -> Result<Vec<EventLink>> {
    parse_table(dump, table)?
        .iter()
        .map(|row| {
            Ok(EventLink {
                db_guid: row.number("guid")?,
                event: row.number("event1")?,
                variant: row.number("event2")?,
                is_gameobject,
            })
        })
        .collect()
}

fn template_rows(
    dump: &(impl TableRows + ?Sized),
    facing: &BTreeMap<u32, f64>,
) -> Result<(Vec<Row>, Vec<u32>)> {
    let mut rows = Vec::new();
    let mut unknown = Vec::new();
    for row in parse_table(dump, "battleground_template")?.iter() {
        let kind: u32 = row.number("id")?;
        let Some(map_id) = u8::try_from(kind).ok().and_then(shared::map_of) else {
            unknown.push(kind);
            continue;
        };
        let alliance_start: u32 = row.number("alliance_start_location")?;
        let horde_start: u32 = row.number("horde_start_location")?;
        let facing_of = |loc: u32| facing.get(&loc).copied().unwrap_or(0.0);
        rows.push(
            Row::new()
                .with("kind", kind)
                .with("map_id", map_id)
                .with(
                    "min_players_per_team",
                    row.number::<u32>("min_players_per_team")?,
                )
                .with(
                    "max_players_per_team",
                    row.number::<u32>("max_players_per_team")?,
                )
                .with("min_level", row.number::<u32>("min_level")?)
                .with("max_level", row.number::<u32>("max_level")?)
                .with(
                    "alliance_win_spell",
                    row.number::<u32>("alliance_win_spell")?,
                )
                .with(
                    "alliance_lose_spell",
                    row.number::<u32>("alliance_lose_spell")?,
                )
                .with("horde_win_spell", row.number::<u32>("horde_win_spell")?)
                .with("horde_lose_spell", row.number::<u32>("horde_lose_spell")?)
                .with("alliance_start_loc", alliance_start)
                .with("horde_start_loc", horde_start)
                .with("alliance_start_o", facing_of(alliance_start))
                .with("horde_start_o", facing_of(horde_start))
                .with("player_loot_id", row.number::<u32>("player_loot_id")?),
        );
    }
    Ok((rows, unknown))
}

pub(super) fn plan(dump: &(impl TableRows + ?Sized), args: &WorldImportArgs) -> Result<DumpPlan> {
    let facing: BTreeMap<u32, f64> = parse_table(dump, "world_safe_locs_facing")?
        .iter()
        .map(|row| Ok((row.number("id")?, row.number("orientation")?)))
        .collect::<Result<_>>()?;
    let (templates, unknown_templates) = template_rows(dump, &facing)?;

    // BattleGround::GetPlayerSkinRefLootId names a reference directly.
    let loot_ids: BTreeSet<u64> = templates
        .iter()
        .filter_map(|template| match template.get("player_loot_id") {
            Some(crate::load::Value::Int(id)) if *id > 0 => Some(*id as u64),
            _ => None,
        })
        .collect();
    let mut loot = Vec::new();
    if !loot_ids.is_empty() {
        let drops = super::vmangos_loot::parse_selected(dump, "reference_loot_template", |id| {
            loot_ids.contains(&id)
        })?;
        for id in loot_ids {
            for item in drops.get(&id).into_iter().flatten() {
                loot.push(item.row(loot.len() as u64 + 1, "loot_id", id));
            }
        }
    }

    let battlemasters: Vec<Row> = parse_table(dump, "battlemaster_entry")?
        .iter()
        .map(|row| {
            Ok(Row::new()
                .with("creature_entry", row.number::<u32>("entry")?)
                .with("kind", row.number::<u32>("bg_template")?))
        })
        .collect::<Result<_>>()?;

    let creatures: BTreeMap<u32, KeptSpawn> = creature_population::collect(dump, &args.scope)?
        .spawns
        .iter()
        .map(|spawn| {
            (
                spawn.0 as u32,
                KeptSpawn {
                    map: spawn.8,
                    guid: world_guid(spawn.1, spawn.0),
                },
            )
        })
        .collect();
    let placements = collect_gameobject_spawns(dump, &args.scope)?.placements;
    let objects: BTreeMap<u32, KeptSpawn> = placements
        .iter()
        .map(|placement| {
            (
                placement.db_guid,
                KeptSpawn {
                    map: placement.map,
                    guid: go_guid(placement.db_guid),
                },
            )
        })
        .collect();
    let buffs = buff_entries(dump)?;
    let on_battleground_map =
        |map: i64| u32::try_from(map).is_ok_and(|map| shared::kind_of_map(map).is_some());
    let buff_rows = placements
        .iter()
        .filter(|placement| on_battleground_map(placement.map) && buffs.contains(&placement.entry))
        .map(|placement| {
            (
                placement.map,
                go_guid(placement.db_guid),
                true,
                shared::event::NONE,
                0,
            )
        });
    let described: BTreeSet<(i64, u8, u8)> = parse_table(dump, "battleground_events")?
        .iter()
        .map(|row| {
            Ok((
                row.number("map")?,
                row.number("event1")?,
                row.number("event2")?,
            ))
        })
        .collect::<Result<_>>()?;
    let mut all_links = links(dump, "creature_battleground", false)?;
    all_links.extend(links(dump, "gameobject_battleground", true)?);
    let resolved = event_spawns(&all_links, &creatures, &objects, &described);
    let spawns: Vec<Row> = resolved
        .rows
        .iter()
        .copied()
        .chain(buff_rows)
        .zip(1u32..)
        .map(|((map, guid, is_gameobject, event, variant), id)| {
            Row::new()
                .with("id", id)
                .with("map_id", map)
                .with("spawn", guid)
                .with("is_gameobject", is_gameobject)
                .with("event", event)
                .with("variant", variant)
        })
        .collect();

    let entrances: Vec<Row> = parse_table(dump, "areatrigger_bg_entrance")?
        .iter()
        .map(|row| {
            Ok(Row::new()
                .with("trigger_id", row.number::<u32>("id")?)
                .with("kind", row.number::<u32>("bg_template")?)
                .with("team", row.number::<u32>("team")?)
                .with("exit_map", row.number::<u32>("exit_map")?)
                .with("exit_x", row.number::<f64>("exit_position_x")?)
                .with("exit_y", row.number::<f64>("exit_position_y")?)
                .with("exit_z", row.number::<f64>("exit_position_z")?)
                .with("exit_o", row.number::<f64>("exit_orientation")?))
        })
        .collect::<Result<_>>()?;

    let mut missing_texts: BTreeSet<u32> = shared::warsong::text::ALL
        .into_iter()
        .chain(shared::arathi::text::ALL)
        .chain([7335, 7336, 8718, 8719, 8723, 9130, 10638, 10639, 10640])
        .collect();
    let mut texts = Vec::new();
    for row in parse_table(dump, "broadcast_text")?.iter() {
        let id: u32 = row.number("entry")?;
        if missing_texts.remove(&id) {
            texts.push(
                Row::new()
                    .with("id", id)
                    .with("text", row.text("male_text")?),
            );
        }
    }

    // AV herald lines are server strings, disjoint from the selected broadcast IDs.
    for row in dump
        .columns("mangos_string", &["entry", "content_default"])?
        .iter()
    {
        let id: u32 = row.number("entry")?;
        if matches!(id, 650 | 651 | 759..=782 | 789..=793) {
            texts.push(
                Row::new()
                    .with("id", id)
                    .with("text", row.text("content_default")?),
            );
        }
    }

    let manifest = serde_json::json!({
        "format_version": 1,
        "source": "vmangos",
        "family": FAMILY,
        "findings": [
            {"code": "battleground_template_unknown_type", "classification": "unsupported", "occurrences": unknown_templates.len()},
            {"code": "battleground_event_spawn_absent", "classification": "out_of_scope", "occurrences": resolved.absent},
            {"code": "battleground_event_undescribed", "classification": "unsupported", "occurrences": resolved.undescribed},
            {"code": "battleground_text_missing", "classification": "unsupported", "occurrences": missing_texts.len()},
        ],
    });
    let row_count = (templates.len()
        + loot.len()
        + battlemasters.len()
        + spawns.len()
        + entrances.len()
        + texts.len()) as u64;
    let load = |table, rows| TableLoad::new(FAMILY, table, rows);
    Ok(DumpPlan {
        loads: vec![
            load("game_battleground_template", templates),
            load("game_battleground_loot", loot),
            load("game_battlemaster", battlemasters),
            load("game_battleground_spawn", spawns),
            load("game_battleground_entrance", entrances),
            load("game_battleground_text", texts),
        ],
        stamps: vec![(FAMILY, row_count)],
        world_source_manifest: Some(serde_json::to_string_pretty(&manifest)?),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alterac_valley_keeps_the_selected_player_loot_template() {
        use crate::world_source::{sqlite_fixture, FixtureTable};
        use rusqlite::types::Value::Integer;

        let columns = [
            "id",
            "patch",
            "min_players_per_team",
            "max_players_per_team",
            "min_level",
            "max_level",
            "alliance_win_spell",
            "alliance_lose_spell",
            "horde_win_spell",
            "horde_lose_spell",
            "alliance_start_location",
            "horde_start_location",
            "player_loot_id",
        ];
        let template = |patch, loot| {
            columns
                .into_iter()
                .zip(
                    [
                        1, patch, 20, 40, 51, 60, 24955, 24954, 24955, 24954, 611, 610, loot,
                    ]
                    .map(Integer),
                )
                .collect::<Vec<_>>()
        };
        let source = sqlite_fixture(&[FixtureTable {
            name: "battleground_template",
            columns: &columns.map(|name| (name, "INTEGER")),
            key: &["id", "patch"],
            rows: &[&template(0, 0), &template(6, 1), &template(11, 2)],
        }])
        .unwrap();
        let (rows, unknown) = template_rows(&source, &BTreeMap::new()).unwrap();
        assert!(unknown.is_empty());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].get("player_loot_id"), Some(&1u32.into()));
    }

    fn link(db_guid: u32, event: u8, variant: u8, is_gameobject: bool) -> EventLink {
        EventLink {
            db_guid,
            event,
            variant,
            is_gameobject,
        }
    }

    #[test]
    fn an_event_link_needs_a_kept_spawn_and_a_described_event_on_its_map() {
        let creatures = BTreeMap::from([(150_000, KeptSpawn { map: 489, guid: 7 })]);
        let objects = BTreeMap::from([
            (90_000, KeptSpawn { map: 489, guid: 8 }),
            (90_500, KeptSpawn { map: 30, guid: 9 }),
        ]);
        let described = BTreeSet::from([(489, 0, 0), (489, 2, 0)]);
        let links = [
            link(90_000, 0, 0, true),
            link(150_000, 2, 0, false),
            link(150_000, 255, 0, false),
            link(90_001, 1, 0, true),
            link(90_500, 0, 0, true),
        ];
        assert_eq!(
            event_spawns(&links, &creatures, &objects, &described),
            EventSpawns {
                rows: vec![(489, 8, true, 0, 0), (489, 7, false, 2, 0)],
                absent: 1,
                undescribed: 1,
            }
        );
    }

    #[test]
    fn a_buff_is_a_trap_with_a_spell_no_radius_and_a_three_second_cooldown() {
        assert!(is_buff_trap(0, 23451, 3));
        assert!(!is_buff_trap(2, 7897, 3), "a campfire has a radius");
        assert!(!is_buff_trap(4, 22498, 30), "a landmine");
        assert!(!is_buff_trap(0, 0, 3), "a banner aura casts nothing");
    }

    #[test]
    fn a_creature_and_a_gameobject_with_one_database_guid_stay_apart() {
        let creatures = BTreeMap::from([(5, KeptSpawn { map: 489, guid: 70 })]);
        let objects = BTreeMap::from([(5, KeptSpawn { map: 489, guid: 80 })]);
        let described = BTreeSet::from([(489, 2, 0)]);
        let links = [link(5, 2, 0, false), link(5, 2, 0, true)];
        assert_eq!(
            event_spawns(&links, &creatures, &objects, &described).rows,
            [(489, 70, false, 2, 0), (489, 80, true, 2, 0)]
        );
    }
}
