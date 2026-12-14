#[path = "dbc_source.rs"]
mod source;
pub(crate) use source::{findings, world_plan as replacement_plan};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use lyracore_package_delta::packed_race_class_id;
use wow_dbc::vanilla_tables::auction_house::AuctionHouse as DbcAuctionHouse;
use wow_dbc::vanilla_tables::char_base_info::CharBaseInfo as DbcCharBaseInfo;
use wow_dbc::vanilla_tables::char_start_outfit::CharStartOutfit as DbcCharStartOutfit;
use wow_dbc::vanilla_tables::chr_races::{ChrRaces, ChrRacesKey};
use wow_dbc::vanilla_tables::creature_display_info::{CreatureDisplayInfo, CreatureDisplayInfoKey};
use wow_dbc::vanilla_tables::creature_display_info_extra::CreatureDisplayInfoExtra;
use wow_dbc::vanilla_tables::creature_family::CreatureFamily as DbcCreatureFamily;
use wow_dbc::vanilla_tables::creature_model_data::CreatureModelData;
use wow_dbc::vanilla_tables::item_set::ItemSet as DbcItemSet;
use wow_dbc::vanilla_tables::lock::Lock as DbcLock;
use wow_dbc::vanilla_tables::mail_template::MailTemplate as DbcMailTemplate;
use wow_dbc::vanilla_tables::skill_line::SkillLine as DbcSkillLine;
use wow_dbc::vanilla_tables::skill_race_class_info::SkillRaceClassInfo as DbcSkillRaceClassInfo;
use wow_dbc::vanilla_tables::taxi_nodes::TaxiNodes as DbcTaxiNodes;
use wow_dbc::vanilla_tables::taxi_path::TaxiPath as DbcTaxiPath;
use wow_dbc::vanilla_tables::taxi_path_node::TaxiPathNode as DbcTaxiPathNode;
use wow_dbc::vanilla_tables::world_safe_locs::WorldSafeLocs as DbcWorldSafeLocs;
use wow_dbc::{DbcTable, Indexable};
use wow_mpq::PatchChain;
use wow_world_base::vanilla::LockType;

use crate::load::{Row, TableLoad};
use crate::shard::Shard;

pub(crate) fn open_chain(data_dir: &Path) -> Result<PatchChain> {
    let mut chain = PatchChain::new();
    let mut added = 0u32;
    for (name, prio) in [("dbc.MPQ", 0i32), ("patch.MPQ", 100), ("patch-2.MPQ", 200)] {
        let path = data_dir.join(name);
        if path.exists() {
            chain
                .add_archive(&path, prio)
                .with_context(|| format!("open MPQ {}", path.display()))?;
            added += 1;
        }
    }
    if added == 0 {
        bail!(
            "no client MPQ archives in {} (expected dbc.MPQ — point --dbc at the client's Data/ dir)",
            data_dir.display()
        );
    }
    Ok(chain)
}

pub(crate) fn ui_baseline_archives(data_dir: &Path) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = vec![data_dir.join("interface.MPQ")];
    if let Some(locale) = client_locale(data_dir) {
        let dir = data_dir.join(&locale);
        candidates.push(dir.join(format!("locale-{locale}.MPQ")));
        candidates.push(data_dir.join("patch.MPQ"));
        candidates.push(data_dir.join("patch-2.MPQ"));
        candidates.push(dir.join(format!("patch-{locale}.MPQ")));
        candidates.push(dir.join(format!("patch-2-{locale}.MPQ")));
    } else {
        candidates.push(data_dir.join("patch.MPQ"));
        candidates.push(data_dir.join("patch-2.MPQ"));
    }
    candidates.retain(|p| p.exists());
    candidates
}

fn client_locale(data_dir: &Path) -> Option<String> {
    let mut found: Vec<String> = fs::read_dir(data_dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            data_dir
                .join(name)
                .join(format!("locale-{name}.MPQ"))
                .is_file()
        })
        .collect();
    found.sort();
    found.into_iter().next()
}

pub(crate) fn open_ui_baseline_chain(data_dir: &Path) -> Result<PatchChain> {
    let archives = ui_baseline_archives(data_dir);
    if archives.is_empty() {
        bail!(
            "no client UI archives in {} (expected interface.MPQ or a locale archive under Data/<locale>/)",
            data_dir.display()
        );
    }
    let mut chain = PatchChain::new();
    for (prio, path) in archives.iter().enumerate() {
        chain
            .add_archive(path, prio as i32)
            .with_context(|| format!("open MPQ {}", path.display()))?;
    }
    Ok(chain)
}

pub(crate) fn read_table<T: DbcTable>(chain: &mut PatchChain) -> Result<T> {
    let in_archive = format!("DBFilesClient\\{}", T::FILENAME);
    let bytes = chain
        .read_file(&in_archive)
        .with_context(|| format!("read {in_archive} from the client MPQs"))?;
    T::read(&mut Cursor::new(bytes)).with_context(|| {
        format!(
            "parse {} (wrong client version? expected build-5875 schema)",
            T::FILENAME
        )
    })
}

pub(crate) fn run_from_dump(
    data_dir: &str,
    mount_dump: &(impl crate::dump::TableRows + ?Sized),
    apply: bool,
    shard: &Shard,
) -> Result<()> {
    let loads = catalogue_loads(data_dir, mount_dump)?;
    if apply {
        let batches = shard.prepare_loads(&loads)?;
        shard.load(&batches)?;
        eprintln!("dbc: loaded client catalogues ({} tables)", loads.len());
    } else {
        for load in &loads {
            println!("-- DBC catalogue: {} {} rows", load.table, load.rows.len());
        }
    }
    Ok(())
}

pub(crate) fn catalogue(table: &'static str, rows: Vec<Row>) -> TableLoad {
    TableLoad::new(lyracore_package_delta::DBC_FAMILY, table, rows)
}

fn transport_animation(
    table: &wow_dbc::vanilla_tables::transport_animation::TransportAnimation,
) -> Result<TableLoad> {
    let mut nodes = BTreeMap::new();
    for row in table.rows() {
        let time = u32::try_from(row.time_index)?;
        let key = (u64::from(row.transport) << 32) | u64::from(time);
        nodes.insert(
            key,
            Row::new()
                .with("key", key)
                .with("entry", row.transport)
                .with("time_ms", time)
                .with("x", row.location_x)
                .with("y", row.location_y)
                .with("z", row.location_z),
        );
    }
    Ok(catalogue(
        "game_transport_animation",
        nodes.into_values().collect(),
    ))
}

pub(crate) fn catalogue_loads(
    data_dir: &str,
    mount_dump: &(impl crate::dump::TableRows + ?Sized),
) -> Result<Vec<TableLoad>> {
    let dir = Path::new(data_dir);
    let mut chain = open_chain(dir)?;
    eprintln!("dbc: opened MPQ chain from {}", dir.display());

    let races: ChrRaces = read_table(&mut chain)?;
    let human = races
        .get(ChrRacesKey::new(1))
        .context("ChrRaces has no race 1 (Human) — truncated extract?")?;
    println!(
        "ChrRaces: {} races; Human male_display = {} (expect 49)",
        races.rows().len(),
        human.male_display.id
    );

    let cdi: CreatureDisplayInfo = read_table(&mut chain)?;
    match cdi.get(CreatureDisplayInfoKey::new(304)) {
        Some(row) => println!(
            "CreatureDisplayInfo: {} rows; display 304 (chicken) model_scale = {}",
            cdi.rows().len(),
            row.creature_model_scale
        ),
        None => println!(
            "CreatureDisplayInfo: {} rows; display 304 NOT found (truncated extract?)",
            cdi.rows().len()
        ),
    }

    eprintln!("dbc: toolchain OK — read + parsed real client DBCs, wrote no .dbc to the tree.");

    let factions = source::faction_template(mount_dump)?;
    let fn_count = factions.rows.len();
    let gf = source::faction(mount_dump)?;
    let gf_count = gf.rows.len();
    let maps = crate::map_catalogue::catalogue(mount_dump, &read_table(&mut chain)?)?;
    let (auction_house_load, auction_house_count) =
        auction_houses(&read_table::<DbcAuctionHouse>(&mut chain)?)?;
    let (mail_template_load, mail_template_count) =
        mail_templates(&read_table::<DbcMailTemplate>(&mut chain)?)?;
    let (char_base_load, cbi_count) = char_base_info(&read_table(&mut chain)?);
    let (race_load, race_count) = race_info(&races);
    let mountable = mountable_displays(
        &cdi,
        &read_table(&mut chain)?,
        &read_table(&mut chain)?,
        &races,
    );
    let (start_item_load, si_count) = start_items(&read_table(&mut chain)?);
    let (properties, _) = crate::item_property::catalogue(&mut chain)?;
    let durability = crate::durability::catalogue(&mut chain)?;
    let (durability_cost_count, durability_quality_count) =
        (durability[0].rows.len(), durability[1].rows.len());

    let areas = source::area(mount_dump)?;
    let area_count = areas.rows.len();
    let triggers = source::area_trigger(mount_dump)?;
    let trigger_count = triggers.rows.len();
    let safe_locs: DbcWorldSafeLocs = read_table(&mut chain)?;
    let (graveyard_load, graveyard_count) =
        graveyards(&safe_locs, &source::safe_loc_facings(mount_dump)?);

    let families: DbcCreatureFamily = read_table(&mut chain)?;
    let (family_load, family_count) = creature_families(&families);
    let diet_family_count = families.rows().iter().filter(|r| r.category != 0).count();

    let (lock_load, lock_count, lock_unmapped) = locks(&read_table::<DbcLock>(&mut chain)?);
    let item_sets: DbcItemSet = read_table(&mut chain)?;
    let (item_set_load, item_set_bonus_count) = item_set_bonuses(&item_sets);

    let taxi_nodes: DbcTaxiNodes = source::taxi_nodes(mount_dump)?;
    let taxi_paths: DbcTaxiPath = read_table(&mut chain)?;
    let taxi_path_nodes: DbcTaxiPathNode = read_table(&mut chain)?;
    let TaxiCatalogue {
        loads: taxi,
        counts: taxi_counts,
        warnings: taxi_warnings,
    } = taxi_catalogue(
        &taxi_nodes,
        &taxi_paths,
        &taxi_path_nodes,
        mount_dump,
        &cdi.rows().iter().map(|row| row.id.id).collect(),
    )?;
    for warning in taxi_warnings {
        eprintln!("{warning}");
    }
    let transports = crate::transport::catalogue(
        Some(dir),
        lyracore_package_delta::DBC_FAMILY,
        &taxi_paths,
        &taxi_path_nodes,
        mount_dump,
    )?;
    for warning in &transports.warnings {
        eprintln!("{warning}");
    }

    let line_table: DbcSkillLine = read_table(&mut chain)?;
    let availability_table: DbcSkillRaceClassInfo = read_table(&mut chain)?;
    let (skill_line_load, sl_count) = skill_lines(&line_table);
    let ((ability_load, sa_count), autolearn_count) = {
        let count = mount_dump
            .rows("skill_line_ability")?
            .iter()
            .map(|row| row.number::<i32>("learn_on_get_skill"))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .filter(|method| *method == AUTOLEARN_ACQUIRE_METHOD)
            .count();
        let abilities = source::skill_ability(mount_dump)?;
        let n = abilities.rows.len();
        ((abilities, n), count)
    };
    let (availability_load, sav_count) = skill_availability(&availability_table);

    println!("FactionTemplate: {fn_count} templates; Faction: {gf_count} factions");
    println!("CharBaseInfo: {cbi_count} combinations; ChrRaces: {race_count} races; CharStartOutfit: {si_count} items");
    println!("SkillLine: {sl_count} lines");
    println!("SkillLineAbility: {sa_count} abilities ({autolearn_count} autolearn)");
    println!("SkillRaceClassInfo: {sav_count} availability rows");
    println!("AuctionHouse: {auction_house_count} houses");
    println!("MailTemplate: {mail_template_count} templates");
    println!(
        "DurabilityCosts/DurabilityQuality: {durability_cost_count} costs, {durability_quality_count} quality modifiers"
    );
    println!("AreaTable: {area_count} areas");
    println!("AreaTrigger: {trigger_count} triggers");
    println!("WorldSafeLocs: {graveyard_count} graveyards");
    println!("CreatureFamily: {family_count} families ({diet_family_count} with a pet diet)");
    println!(
        "ItemSet: {} sets, {item_set_bonus_count} bonuses",
        item_sets.rows().len()
    );
    if lock_unmapped.is_empty() {
        println!("Lock: {lock_count} lock indices");
    } else {
        println!(
            "Lock: {lock_count} lock indices ({} distinct UNMAPPED LockType id(s) {:?} — extend \
             LOCKTYPE_TO_SKILL_LINE; those rows import with SkillLine 0)",
            lock_unmapped.len(),
            lock_unmapped
        );
    }
    println!(
        "TaxiNodes/TaxiPath/TaxiPathNode: {} nodes, {} directed paths, {} ordered points",
        taxi_counts.nodes, taxi_counts.paths, taxi_counts.path_nodes
    );
    println!(
        "Transports: {} single-map routes",
        transports.load.rows.len()
    );
    let mut loads = vec![maps];
    loads.extend(properties);
    loads.extend(durability);
    loads.extend([
        factions,
        gf,
        auction_house_load,
        mail_template_load,
        char_base_load,
        race_load,
        mountable,
        start_item_load,
        skill_line_load,
        ability_load,
        availability_load,
        areas,
        triggers,
        graveyard_load,
        family_load,
        lock_load,
        item_set_load,
    ]);
    loads.extend(taxi);
    loads.push(transports.load);
    loads.push(transport_animation(&read_table(&mut chain)?)?);
    Ok(loads)
}

fn auction_houses(table: &DbcAuctionHouse) -> Result<(TableLoad, usize)> {
    if table.rows().is_empty() {
        bail!("AuctionHouse.dbc contains no rows");
    }

    let mut seen_ids = HashSet::new();
    let mut seen_factions = HashSet::new();
    let mut rows = Vec::with_capacity(table.rows().len());
    for row in table.rows() {
        let id = row.id.id;
        if id == 0 {
            bail!("AuctionHouse.dbc contains invalid house id 0");
        }
        if !seen_ids.insert(id) {
            bail!("AuctionHouse.dbc contains duplicate house id {id}");
        }
        if row.faction.id == 0 {
            bail!("AuctionHouse.dbc house {id} has invalid parent faction 0");
        }
        if !seen_factions.insert(row.faction.id) {
            bail!(
                "AuctionHouse.dbc contains duplicate parent faction {}",
                row.faction.id
            );
        }
        if !(0..=100).contains(&row.deposit_rate) {
            bail!(
                "AuctionHouse.dbc house {id} has invalid deposit rate {} (expected 0..=100)",
                row.deposit_rate
            );
        }
        if !(0..=100).contains(&row.consignment_rate) {
            bail!(
                "AuctionHouse.dbc house {id} has invalid consignment rate {} (expected 0..=100)",
                row.consignment_rate
            );
        }
        rows.push((
            id,
            Row::new()
                .with("id", id)
                .with("faction", row.faction.id)
                .with("deposit_rate", row.deposit_rate)
                .with("consignment_rate", row.consignment_rate)
                .with("name", row.name.en_gb.as_str()),
        ));
    }
    rows.sort_unstable_by_key(|(id, _)| *id);

    let count = rows.len();
    let rows = rows.into_iter().map(|(_, row)| row).collect();
    Ok((catalogue("game_auction_house", rows), count))
}

fn mail_templates(table: &DbcMailTemplate) -> Result<(TableLoad, usize)> {
    if table.rows().is_empty() {
        bail!("MailTemplate.dbc contains no rows");
    }

    let mut seen_ids = HashSet::new();
    let mut rows = Vec::with_capacity(table.rows().len());
    for row in table.rows() {
        let id = row.id.id;
        if id == 0 {
            bail!("MailTemplate.dbc contains invalid template id 0");
        }
        if !seen_ids.insert(id) {
            bail!("MailTemplate.dbc contains duplicate template id {id}");
        }
        rows.push((
            id,
            Row::new()
                .with("id", id)
                .with("body", row.body.en_gb.as_str()),
        ));
    }
    rows.sort_unstable_by_key(|(id, _)| *id);

    let count = rows.len();
    let rows = rows.into_iter().map(|(_, row)| row).collect();
    Ok((catalogue("game_mail_template", rows), count))
}

fn char_base_info(cbi: &DbcCharBaseInfo) -> (TableLoad, usize) {
    let rows: Vec<Row> = cbi
        .rows()
        .iter()
        .map(|r| {
            Row::new()
                .with(
                    "race_class",
                    packed_race_class_id(r.race.id as u8, r.class.id as u8),
                )
                .with("race", r.race.id)
                .with("class", r.class.id)
        })
        .collect();
    let n = rows.len();
    (catalogue("game_char_base_info", rows), n)
}

pub(crate) fn outfit_item_set(
    chain: &mut PatchChain,
) -> Result<std::collections::HashSet<(u64, i32)>> {
    let outfits: DbcCharStartOutfit = read_table(chain)?;
    let mut seen: std::collections::HashSet<(u64, i32)> = std::collections::HashSet::new();
    for o in outfits.rows().iter() {
        let (race, class) = (o.race.id, o.class.id);
        if race == 0 || class == 0 {
            continue;
        }
        let race_class = packed_race_class_id(race as u8, class as u8);
        for &item in o.item_id.iter() {
            if item > 0 {
                seen.insert((race_class, item));
            }
        }
    }
    Ok(seen)
}

fn start_items(outfits: &DbcCharStartOutfit) -> (TableLoad, usize) {
    let mut seen: std::collections::HashSet<(u64, i32)> = std::collections::HashSet::new();
    let mut rows: Vec<Row> = Vec::new();
    let mut id: u64 = 1;
    for o in outfits.rows().iter() {
        let (race, class) = (o.race.id, o.class.id);
        if race == 0 || class == 0 {
            continue;
        }
        let race_class = packed_race_class_id(race as u8, class as u8);
        for &item in o.item_id.iter() {
            if item > 0 && seen.insert((race_class, item)) {
                rows.push(start_item(id, race_class, item, 1));
                id += 1;
            }
        }
    }
    let n = rows.len();
    (catalogue("game_start_item", rows), n)
}

pub(crate) fn start_item(id: u64, race_class: u64, item_entry: i32, count: u32) -> Row {
    Row::new()
        .with("id", id)
        .with("race_class", race_class)
        .with("item_entry", item_entry)
        .with("count", count)
}

const AUTOLEARN_ACQUIRE_METHOD: i32 = 1;

fn skill_lines(table: &DbcSkillLine) -> (TableLoad, usize) {
    let rows: Vec<Row> = table
        .rows()
        .iter()
        .map(|r| {
            Row::new()
                .with("skill_line", r.id.id)
                .with("category", r.category.id)
                .with("name", r.display_name.en_gb.as_str())
        })
        .collect();
    let n = rows.len();
    (catalogue("game_skill_line", rows), n)
}

fn skill_availability(table: &DbcSkillRaceClassInfo) -> (TableLoad, usize) {
    let rows: Vec<Row> = table
        .rows()
        .iter()
        .enumerate()
        .map(|(i, r)| {
            Row::new()
                .with("id", i as u64 + 1)
                .with("skill_line", r.skill_line.id)
                .with("race_mask", r.race_mask.id)
                .with("class_mask", r.class_mask.id)
                .with("flags", r.flags)
                .with("min_level", r.min_level)
        })
        .collect();
    let n = rows.len();
    (catalogue("game_skill_availability", rows), n)
}

// vmangos AddItemsSetItem reads the eight spell and threshold slots; a zero spell is an empty one.
fn item_set_bonuses(table: &DbcItemSet) -> (TableLoad, usize) {
    let mut rows = Vec::new();
    for set in table.rows() {
        let set_id = set.id.id as u32;
        for (index, (spell, threshold)) in set.set_spell.iter().zip(set.set_threshold).enumerate() {
            if *spell == 0 {
                continue;
            }
            rows.push(
                Row::new()
                    .with("id", set_id * 8 + index as u32)
                    .with("set_id", set_id)
                    .with("spell_id", *spell)
                    .with("item_count", threshold.min(u32::from(u8::MAX)) as u8)
                    .with("required_skill", set.required_skill.id)
                    .with("required_skill_rank", set.required_skill_rank),
            );
        }
    }
    let n = rows.len();
    (catalogue("game_item_set_bonus", rows), n)
}

// Unit::IsInDisallowedMountForm looks up the transformed display's race, not the caster's.
fn mountable_displays(
    displays: &CreatureDisplayInfo,
    extras: &CreatureDisplayInfoExtra,
    models: &CreatureModelData,
    races: &ChrRaces,
) -> TableLoad {
    let races_by_extra: HashMap<_, _> = extras
        .rows()
        .iter()
        .map(|extra| (extra.id.id, extra.display_race.id))
        .collect();
    let model_flags: HashMap<_, _> = models
        .rows()
        .iter()
        .map(|model| (model.id.id, model.flags))
        .collect();
    let rows = displays
        .rows()
        .iter()
        .filter_map(|display| {
            let race = *races_by_extra.get(&display.extended_display_info.id)?;
            let model = model_flags.get(&display.model.id).copied();
            let race = races
                .get(ChrRacesKey::new(race))
                .map(|r| u32::from(r.flags.as_int()));
            can_mount(model, race).then(|| Row::new().with("display_id", display.id.id))
        })
        .collect();
    catalogue("game_mountable_display", rows)
}

fn can_mount(model: Option<i32>, race: Option<u32>) -> bool {
    model.is_none_or(|flags| flags & 0x80 != 0) || race.is_none_or(|flags| flags & 0x04 != 0)
}

fn race_info(races: &ChrRaces) -> (TableLoad, usize) {
    let rows: Vec<Row> = races
        .rows()
        .iter()
        .filter(|r| r.id.id != 0)
        .map(|r| {
            Row::new()
                .with("race", r.id.id)
                .with("male_display", r.male_display.id)
                .with("female_display", r.female_display.id)
                .with("faction_template", r.faction.id)
                .with("res_sickness_spell", r.res_sickness_spell.id)
        })
        .collect();
    let n = rows.len();
    (catalogue("game_race_info", rows), n)
}

fn graveyards(table: &DbcWorldSafeLocs, facings: &BTreeMap<u32, f32>) -> (TableLoad, usize) {
    let rows: Vec<Row> = table
        .rows()
        .iter()
        .map(|r| {
            Row::new()
                .with("id", r.id.id)
                .with("map_id", r.map.id)
                .with("x", r.location_x)
                .with("y", r.location_y)
                .with("z", r.location_z)
                .with("o", facings.get(&r.id.id).copied().unwrap_or(0.0))
                .with("name", r.area_name.en_gb.as_str())
        })
        .collect();
    let n = rows.len();
    (catalogue("game_graveyard", rows), n)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TaxiCounts {
    nodes: usize,
    paths: usize,
    path_nodes: usize,
}

#[derive(Debug, PartialEq)]
struct TaxiCatalogue {
    loads: Vec<TableLoad>,
    counts: TaxiCounts,
    warnings: Vec<String>,
}

fn taxi_mount_displays(
    dump: &(impl crate::dump::TableRows + ?Sized),
    display_ids: &HashSet<u32>,
) -> Result<HashMap<u32, u32>> {
    let mut mounts = HashMap::new();
    for row in dump
        .columns(
            "creature_template",
            &[
                "entry",
                "display_id1",
                "display_id2",
                "display_id3",
                "display_id4",
            ],
        )?
        .iter()
    {
        let entry: u32 = row.number("entry")?;
        let mut display = 0;
        for column in ["display_id1", "display_id2", "display_id3", "display_id4"] {
            let model = row.number::<u32>(column)?;
            if display == 0 {
                display = model;
            }
        }
        if !display_ids.contains(&display) {
            display = 0;
        }
        anyhow::ensure!(
            mounts.insert(entry, display).is_none(),
            "duplicate taxi mount creature {entry}"
        );
    }
    Ok(mounts)
}

const SPELL_EFFECT_SEND_TAXI: u32 = 123;

fn spell_taxi_path_ids(dump: &(impl crate::dump::TableRows + ?Sized)) -> Result<HashSet<u32>> {
    let columns = [
        "effect1",
        "effect2",
        "effect3",
        "effectMiscValue1",
        "effectMiscValue2",
        "effectMiscValue3",
    ];
    let mut path_ids = HashSet::new();
    for row in dump.columns("spell_template", &columns)?.iter() {
        for index in 1..=3 {
            if row.number::<u32>(&format!("effect{index}"))? == SPELL_EFFECT_SEND_TAXI {
                let misc_value: i32 = row.number(&format!("effectMiscValue{index}"))?;
                path_ids.insert(misc_value as u32);
            }
        }
    }
    Ok(path_ids)
}

/// A node leaves the taxi network only when every path out of it is a spell path (vmangos
/// `sTaxiNodesMask`, `DBCStores.cpp:366-405`).
fn taxi_network_nodes(paths: &DbcTaxiPath, spell_paths: &HashSet<u32>) -> HashMap<u32, bool> {
    let mut network = HashMap::new();
    for row in paths.rows() {
        *network.entry(row.source_taxi_node.id).or_insert(false) |=
            !spell_paths.contains(&row.id.id);
    }
    network
}

#[allow(clippy::too_many_lines)]
fn taxi_catalogue(
    nodes: &DbcTaxiNodes,
    paths: &DbcTaxiPath,
    path_nodes: &DbcTaxiPathNode,
    mount_dump: &(impl crate::dump::TableRows + ?Sized),
    display_ids: &HashSet<u32>,
) -> Result<TaxiCatalogue> {
    use lyracore_shared::constants::taxi_fixture as fixture;
    use lyracore_shared::constants::taxi_protocol;

    if nodes.rows().is_empty() {
        bail!("taxi DBC catalogue is incomplete: TaxiNodes=0 rows");
    }

    let mounts = taxi_mount_displays(mount_dump, display_ids)?;
    let network = taxi_network_nodes(paths, &spell_taxi_path_ids(mount_dump)?);
    let mut warnings = Vec::new();
    let mut node_ids = HashSet::with_capacity(nodes.rows().len());
    let mut node_rows = Vec::with_capacity(nodes.rows().len() + 2);
    for row in nodes.rows() {
        let id = row.id.id;
        if id >= fixture::STORAGE_ID_FLOOR {
            bail!(
                "TaxiNodes.dbc id {id} enters LyraCore's reserved fixture namespace (>= {})",
                fixture::STORAGE_ID_FLOOR
            );
        }
        if !(taxi_protocol::CLIENT_NODE_ID_MIN..=taxi_protocol::CLIENT_NODE_ID_MAX).contains(&id) {
            bail!(
                "TaxiNodes.dbc id {id} is outside the vanilla client taxi-mask range {}..={}",
                taxi_protocol::CLIENT_NODE_ID_MIN,
                taxi_protocol::CLIENT_NODE_ID_MAX,
            );
        }
        if !node_ids.insert(id) {
            bail!("TaxiNodes.dbc contains duplicate node id {id}");
        }
        if ![row.location_x, row.location_y, row.location_z]
            .into_iter()
            .all(f32::is_finite)
        {
            bail!("TaxiNodes.dbc node {id} has a non-finite position");
        }
        // Vanilla TaxiNodes stores creature-template entries despite the reader field name.
        let entries = row.mount_creature_display_info;
        let displays = [0, 1].map(|faction| {
            let entry = if entries[faction] == 0 {
                entries[1 - faction]
            } else {
                entries[faction]
            };
            let display = if entry == 0 {
                0
            } else {
                mounts.get(&entry).copied().unwrap_or(0)
            };
            if entry != 0 && display == 0 {
                warnings.push(format!(
                    "dbc: WARN TaxiNodes.dbc node {id} faction slot {faction}: creature {entry} has no valid mount display; flights unavailable"
                ));
            }
            display
        });
        node_rows.push((
            id,
            Row::new()
                .with("id", id)
                .with("client_node_id", id)
                .with("map_id", row.map.id)
                .with("x", row.location_x)
                .with("y", row.location_y)
                .with("z", row.location_z)
                .with("name", row.name.en_gb.as_str())
                .with("mount_display_horde", displays[0])
                .with("mount_display_alliance", displays[1])
                .with("own_mount_horde", entries[0] != 0)
                .with("own_mount_alliance", entries[1] != 0)
                .with("in_taxi_network", network.get(&id).copied().unwrap_or(true)),
        ));
    }
    for client_node_id in [
        fixture::SOURCE_CLIENT_NODE_ID,
        fixture::DESTINATION_CLIENT_NODE_ID,
    ] {
        if node_ids.contains(&client_node_id) {
            bail!(
                "TaxiNodes.dbc node {client_node_id} collides with a reserved fixture client node id"
            );
        }
    }
    if paths.rows().is_empty() {
        bail!("taxi DBC catalogue is incomplete: TaxiPath=0 rows");
    }

    let mut path_ids = HashSet::with_capacity(paths.rows().len());
    let mut route_keys = HashSet::with_capacity(paths.rows().len());
    let mut path_rows = Vec::with_capacity(paths.rows().len() + 1);
    for row in paths.rows() {
        let id = row.id.id;
        let source = row.source_taxi_node.id;
        let destination = row.destination_taxi_node.id;
        if id >= fixture::STORAGE_ID_FLOOR {
            bail!(
                "TaxiPath.dbc id {id} enters LyraCore's reserved fixture namespace (>= {})",
                fixture::STORAGE_ID_FLOOR
            );
        }
        if !path_ids.insert(id) {
            bail!("TaxiPath.dbc contains duplicate path id {id}");
        }
        if !node_ids.contains(&source) {
            bail!("TaxiPath.dbc path {id} references missing source node {source}");
        }
        if !node_ids.contains(&destination) {
            bail!("TaxiPath.dbc path {id} references missing destination node {destination}");
        }
        if !route_keys.insert((source, destination)) {
            bail!(
                "TaxiPath.dbc contains more than one directed route from node {source} to node {destination}"
            );
        }
        let fare = u32::try_from(row.cost)
            .with_context(|| format!("TaxiPath.dbc path {id} has negative fare {}", row.cost))?;
        path_rows.push((id, taxi_path(id, source, destination, fare)));
    }
    if path_nodes.rows().is_empty() {
        bail!("taxi DBC catalogue is incomplete: TaxiPathNode=0 rows");
    }

    let mut point_ids = HashSet::with_capacity(path_nodes.rows().len());
    let mut point_ordinals = HashSet::with_capacity(path_nodes.rows().len());
    let mut paths_with_points = HashSet::with_capacity(paths.rows().len());
    let mut point_rows = Vec::with_capacity(path_nodes.rows().len() + fixture::POINT_IDS.len());
    let mut dangling_points = Vec::new();
    for row in path_nodes.rows() {
        let id = row.id.id;
        let path_id = row.taxi_path.id;
        if id >= fixture::STORAGE_ID_FLOOR {
            bail!(
                "TaxiPathNode.dbc id {id} enters LyraCore's reserved fixture namespace (>= {})",
                fixture::STORAGE_ID_FLOOR
            );
        }
        if !point_ids.insert(id) {
            bail!("TaxiPathNode.dbc contains duplicate point id {id}");
        }
        if ![row.location_x, row.location_y, row.location_z]
            .into_iter()
            .all(f32::is_finite)
        {
            bail!("TaxiPathNode.dbc point {id} has a non-finite position");
        }
        let node_index = u32::try_from(row.node_index).with_context(|| {
            format!(
                "TaxiPathNode.dbc point {id} has negative node index {}",
                row.node_index
            )
        })?;
        if !point_ordinals.insert((path_id, node_index)) {
            bail!("TaxiPathNode.dbc repeats node index {node_index} on path {path_id}");
        }
        if row.delay < 0 {
            bail!(
                "TaxiPathNode.dbc point {id} has negative delay {}",
                row.delay
            );
        }
        // TaxiPathNode.dbc stores the wait in seconds.
        let delay_ms = row.delay.checked_mul(1000).with_context(|| {
            format!(
                "TaxiPathNode.dbc point {id} has delay {} out of range",
                row.delay
            )
        })?;
        if !path_ids.contains(&path_id) {
            dangling_points.push((id, path_id));
            continue;
        }
        paths_with_points.insert(path_id);
        point_rows.push((
            (path_id, node_index, id),
            Row::new()
                .with("id", id)
                .with("path_id", path_id)
                .with("node_index", node_index)
                .with("map_id", row.map.id)
                .with("x", row.location_x)
                .with("y", row.location_y)
                .with("z", row.location_z)
                .with("flags", row.flags)
                .with("delay_ms", delay_ms),
        ));
    }
    let mut empty_paths: Vec<u32> = path_ids
        .iter()
        .copied()
        .filter(|id| !paths_with_points.contains(id))
        .collect();
    empty_paths.sort_unstable();
    path_rows.retain(|(id, _)| paths_with_points.contains(id));

    let counts = TaxiCounts {
        nodes: node_rows.len(),
        paths: path_rows.len(),
        path_nodes: point_rows.len(),
    };

    node_rows.extend([
        (
            fixture::SOURCE_NODE_STORAGE_ID,
            Row::new()
                .with("id", fixture::SOURCE_NODE_STORAGE_ID)
                .with("client_node_id", fixture::SOURCE_CLIENT_NODE_ID)
                .with("map_id", fixture::MAP_ID)
                .with("x", fixture::SOURCE_X)
                .with("y", fixture::SOURCE_Y)
                .with("z", fixture::SOURCE_Z)
                .with("name", fixture::SOURCE_NAME)
                .with("mount_display_horde", fixture::MOUNT_DISPLAY_HORDE)
                .with("mount_display_alliance", fixture::MOUNT_DISPLAY_ALLIANCE)
                .with("own_mount_horde", true)
                .with("own_mount_alliance", true)
                .with("in_taxi_network", true),
        ),
        (
            fixture::DESTINATION_NODE_STORAGE_ID,
            Row::new()
                .with("id", fixture::DESTINATION_NODE_STORAGE_ID)
                .with("client_node_id", fixture::DESTINATION_CLIENT_NODE_ID)
                .with("map_id", fixture::MAP_ID)
                .with("x", fixture::DESTINATION_X)
                .with("y", fixture::DESTINATION_Y)
                .with("z", fixture::DESTINATION_Z)
                .with("name", fixture::DESTINATION_NAME)
                .with("mount_display_horde", fixture::MOUNT_DISPLAY_HORDE)
                .with("mount_display_alliance", fixture::MOUNT_DISPLAY_ALLIANCE)
                .with("own_mount_horde", true)
                .with("own_mount_alliance", true)
                .with("in_taxi_network", true),
        ),
    ]);
    path_rows.push((
        fixture::PATH_ID,
        taxi_path(
            fixture::PATH_ID,
            fixture::SOURCE_NODE_STORAGE_ID,
            fixture::DESTINATION_NODE_STORAGE_ID,
            fixture::FARE,
        ),
    ));
    for (id, node_index, x, y, z) in [
        (
            fixture::POINT_IDS[0],
            0,
            fixture::SOURCE_X,
            fixture::SOURCE_Y,
            fixture::SOURCE_Z,
        ),
        (
            fixture::POINT_IDS[1],
            1,
            fixture::MIDPOINT_X,
            fixture::MIDPOINT_Y,
            fixture::MIDPOINT_Z,
        ),
        (
            fixture::POINT_IDS[2],
            2,
            fixture::DESTINATION_X,
            fixture::DESTINATION_Y,
            fixture::DESTINATION_Z,
        ),
    ] {
        point_rows.push((
            (fixture::PATH_ID, node_index, id),
            Row::new()
                .with("id", id)
                .with("path_id", fixture::PATH_ID)
                .with("node_index", node_index)
                .with("map_id", fixture::MAP_ID)
                .with("x", x)
                .with("y", y)
                .with("z", z)
                .with("flags", 0)
                .with("delay_ms", 0),
        ));
    }

    let transition_rows = taxi_transitions(mount_dump, path_nodes, &mut warnings)?;
    node_rows.sort_by_key(|(id, _)| *id);
    path_rows.sort_by_key(|(id, _)| *id);
    point_rows.sort_by_key(|(key, _)| *key);
    let loads = vec![
        catalogue(
            "game_taxi_node",
            node_rows.into_iter().map(|(_, row)| row).collect(),
        ),
        catalogue(
            "game_taxi_path",
            path_rows.into_iter().map(|(_, row)| row).collect(),
        ),
        catalogue(
            "game_taxi_path_node",
            point_rows.into_iter().map(|(_, row)| row).collect(),
        ),
        catalogue("game_taxi_path_transition", transition_rows),
    ];
    dangling_points.sort_unstable();
    warnings.sort_unstable();
    warnings.extend(dangling_points.into_iter().map(|(id, path_id)| {
        format!("dbc: WARN TaxiPathNode.dbc point {id} references missing path {path_id}; omitted")
    }));
    warnings.extend(empty_paths.into_iter().map(|path_id| {
        format!("dbc: WARN TaxiPath.dbc path {path_id} has no TaxiPathNode.dbc points; omitted")
    }));
    Ok(TaxiCatalogue {
        loads,
        counts,
        warnings,
    })
}

/// vmangos `ObjectMgr::LoadTaxiPathTransitions`: it skips a row naming a point its path lacks.
fn taxi_transitions(
    dump: &(impl crate::dump::TableRows + ?Sized),
    path_nodes: &DbcTaxiPathNode,
    warnings: &mut Vec<String>,
) -> Result<Vec<Row>> {
    let mut points = HashMap::<u32, u32>::new();
    for row in path_nodes.rows() {
        *points.entry(row.taxi_path.id).or_default() += 1;
    }
    let mut rows = std::collections::BTreeMap::new();
    for row in dump.rows("taxi_path_transitions")?.iter() {
        let [in_path, out_path, in_node, out_node] =
            ["in_path", "out_path", "in_node", "out_node"].map(|column| row.number::<u32>(column));
        let (in_path, out_path, in_node, out_node) = (in_path?, out_path?, in_node?, out_node?);
        if points.get(&in_path).is_none_or(|&len| in_node >= len)
            || points.get(&out_path).is_none_or(|&len| out_node >= len)
        {
            warnings.push(format!(
                "dbc: WARN taxi_path_transitions {in_path} -> {out_path} names a point TaxiPathNode.dbc lacks; omitted"
            ));
            continue;
        }
        rows.insert(
            u64::from(in_path) << 32 | u64::from(out_path),
            (in_node, out_node),
        );
    }
    Ok(rows
        .into_iter()
        .map(|(id, (in_node, out_node))| {
            Row::new()
                .with("id", id)
                .with("in_node", in_node)
                .with("out_node", out_node)
        })
        .collect())
}

fn taxi_path(id: u32, source_node_id: u32, destination_node_id: u32, fare: u32) -> Row {
    Row::new()
        .with("id", id)
        .with("source_node_id", source_node_id)
        .with("destination_node_id", destination_node_id)
        .with("fare", fare)
}

// wow_dbc 0.3.0 reads the 1.12 CreatureFamily.dbc with a later layout: its `pet_food_mask` is
// skillLine[0], its `pet_talent_type` skillLine[1] and its `category` the pet food mask.
fn creature_families(table: &DbcCreatureFamily) -> (TableLoad, usize) {
    let rows: Vec<Row> = table
        .rows()
        .iter()
        .map(|r| {
            Row::new()
                .with("family_id", r.id.id)
                .with("name", r.name.en_gb.as_str())
                .with("pet_food_mask", r.category)
                .with("pet_talent_type", r.pet_talent_type)
                .with("category", r.category)
                .with("skill_line", r.pet_food_mask.max(0))
                .with("min_scale", r.min_scale)
                .with("min_scale_level", r.min_scale_level.max(0))
                .with("max_scale", r.max_scale)
                .with("max_scale_level", r.max_scale_level.max(0))
        })
        .collect();
    let n = rows.len();
    (catalogue("game_creature_family", rows), n)
}

// LockType.dbc ids require conversion to SkillLine ids.
const LOCKTYPE_TO_SKILL_LINE: &[(u32, u32)] = &[(1, 633), (2, 182), (3, 186)];

fn locktype_skill_line(locktype_id: u32) -> Option<u32> {
    LOCKTYPE_TO_SKILL_LINE
        .iter()
        .find(|&&(id, _)| id == locktype_id)
        .map(|&(_, skill)| skill)
}

// The eight Lock.dbc indices are alternative ways to open one lock.
fn locks(table: &DbcLock) -> (TableLoad, usize, std::collections::BTreeSet<u32>) {
    let mut rows: Vec<Row> = Vec::new();
    let mut row_id: u64 = 1;
    let mut unmapped_locktype_ids: std::collections::BTreeSet<u32> =
        std::collections::BTreeSet::new();
    for r in table.rows() {
        for i in 0..8usize {
            let (kind, property): (u8, u32) = match r.ty[i] {
                LockType::None => continue,
                LockType::ItemRequired => (1, r.property[i]),
                LockType::LocktypeReference => {
                    let locktype_id = r.property[i];
                    match locktype_skill_line(locktype_id) {
                        Some(skill) => (2, skill),
                        None => {
                            // The lock type id stays, as the kind-3 `property`: a spell's
                            // OPEN_LOCK misc value names it and the Module matches it.
                            unmapped_locktype_ids.insert(locktype_id);
                            (3, locktype_id)
                        }
                    }
                }
            };
            let required_skill = r.required_skill[i].max(0) as u32;
            rows.push(
                Row::new()
                    .with("id", row_id)
                    .with("lock_id", r.id.id)
                    .with("index", i)
                    .with("kind", kind)
                    .with("property", property)
                    .with("required_skill", required_skill),
            );
            row_id += 1;
        }
    }
    let n = rows.len();
    (catalogue("game_lock", rows), n, unmapped_locktype_ids)
}

#[derive(Default)]
pub(crate) struct DisplayGeometry {
    pub scales: HashMap<u32, f32>,
    pub heights: HashMap<u32, f32>,
}

// Unit::GetScaleForDisplayId and UpdateModelData use the model behind the display.
fn display_geometry(scale: f32, model: f32, height: f32) -> (f32, f32) {
    let native = display_scale(scale, Some(model));
    let collision = if model > 0.0 && height > 0.0 {
        height / model
    } else {
        2.0
    };
    (native, collision)
}

pub(crate) fn load_display_geometry(data_dir: &str) -> Result<DisplayGeometry> {
    use wow_dbc::vanilla_tables::creature_model_data::CreatureModelData;
    let mut chain = open_chain(Path::new(data_dir))?;
    let displays: CreatureDisplayInfo = read_table(&mut chain)?;
    let models: CreatureModelData = read_table(&mut chain)?;
    let mut geometry = DisplayGeometry::default();
    for row in displays.rows() {
        let (scale, height) = models.get(row.model).map_or(
            (display_scale(row.creature_model_scale, None), 2.0),
            |model| {
                // CreatureModelDatafmt reads column 15 as collisionHeight. wow_dbc labels it mount_height.
                display_geometry(
                    row.creature_model_scale,
                    model.model_scale,
                    model.mount_height,
                )
            },
        );
        geometry.scales.insert(row.id.id, scale);
        geometry.heights.insert(row.id.id, height);
    }
    Ok(geometry)
}

#[test]
fn collision_height_is_normalized_by_the_client_model_scale() {
    assert_eq!(display_geometry(1.25, 2.0, 5.0), (2.5, 2.5));
    assert_eq!(display_geometry(1.0, 0.0, 5.0), (1.0, 2.0));
}

// Unit::GetScaleForDisplayId validates the product, including a zero model scale.
fn display_scale(display: f32, model: Option<f32>) -> f32 {
    let scale = display * model.unwrap_or(1.0);
    if scale > 0.0 {
        scale
    } else {
        1.0
    }
}

#[test]
fn an_event_display_uses_the_native_model_multiplier_before_gender_selection() {
    assert_eq!(display_scale(1.5, Some(0.5)), 0.75);
    assert_eq!(display_scale(1.5, None), 1.5);
    assert_eq!(display_scale(1.5, Some(0.0)), 1.0);
}

pub fn load_display_scales(data_dir: &str) -> Result<HashMap<u32, f32>> {
    Ok(load_display_geometry(data_dir)?.scales)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use wow_dbc::vanilla_tables::auction_house::{AuctionHouseKey, AuctionHouseRow};
    use wow_dbc::vanilla_tables::chr_classes::ChrClassesKey;
    use wow_dbc::vanilla_tables::chr_races::ChrRacesKey as SkillChrRacesKey;
    use wow_dbc::vanilla_tables::creature_family::{CreatureFamilyKey, CreatureFamilyRow};

    use wow_dbc::vanilla_tables::item_set::{ItemSetKey, ItemSetRow};
    use wow_dbc::vanilla_tables::lock::{LockKey, LockRow};
    use wow_dbc::vanilla_tables::mail_template::{MailTemplateKey, MailTemplateRow};
    use wow_dbc::vanilla_tables::map::MapKey;
    use wow_dbc::vanilla_tables::skill_costs_data::SkillCostsDataKey;
    use wow_dbc::vanilla_tables::skill_line::{SkillLineKey, SkillLineRow};

    use wow_dbc::vanilla_tables::skill_line_category::SkillLineCategoryKey;
    use wow_dbc::vanilla_tables::skill_race_class_info::{
        SkillRaceClassInfoKey, SkillRaceClassInfoRow,
    };
    use wow_dbc::vanilla_tables::skill_tiers::SkillTiersKey;

    use wow_dbc::vanilla_tables::spell_icon::SpellIconKey;
    use wow_dbc::vanilla_tables::taxi_nodes::{TaxiNodesKey, TaxiNodesRow};
    use wow_dbc::vanilla_tables::taxi_path::{TaxiPathKey, TaxiPathRow};
    use wow_dbc::vanilla_tables::taxi_path_node::{TaxiPathNodeKey, TaxiPathNodeRow};
    use wow_dbc::vanilla_tables::world_safe_locs::{WorldSafeLocsKey, WorldSafeLocsRow};

    use wow_dbc::LocalizedString;

    fn placeholder_data_dir(tag: &str, names: &[&str]) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("dbc-ui-baseline-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for name in names {
            let path = dir.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"").unwrap();
        }
        dir
    }

    #[test]
    fn mountable_display_requires_both_known_records_to_disallow_riding_before_refusing() {
        assert!(!can_mount(Some(1), Some(2)));
        assert!(can_mount(Some(0x80), Some(0)));
        assert!(can_mount(Some(0), Some(4)));
        assert!(can_mount(None, Some(0)));
        assert!(can_mount(Some(0), None));
    }

    #[test]
    fn ui_baseline_chain_never_reads_the_packers_own_patch_3() {
        let dir = placeholder_data_dir(
            "no-patch-3",
            &[
                "dbc.MPQ",
                "interface.MPQ",
                "patch.MPQ",
                "patch-2.MPQ",
                "patch-3.MPQ",
                "enUS/locale-enUS.MPQ",
                "enUS/patch-enUS.MPQ",
                "enUS/patch-3-enUS.MPQ",
            ],
        );
        let listed: Vec<String> = ui_baseline_archives(&dir)
            .iter()
            .map(|p| p.strip_prefix(&dir).unwrap().to_string_lossy().into_owned())
            .collect();
        let _ = fs::remove_dir_all(&dir);

        assert_eq!(
            listed,
            [
                "interface.MPQ",
                "enUS/locale-enUS.MPQ",
                "patch.MPQ",
                "patch-2.MPQ",
                "enUS/patch-enUS.MPQ",
            ],
            "load order, and patch-3 in either spelling is our own output"
        );
    }

    #[test]
    fn ui_baseline_chain_skips_archives_a_client_does_not_have() {
        let dir = placeholder_data_dir("sparse", &["dbc.MPQ", "interface.MPQ"]);
        let listed = ui_baseline_archives(&dir);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert!(listed[0].ends_with("interface.MPQ"), "{listed:?}");
    }

    fn auction_house_row(
        id: u32,
        faction: u32,
        deposit_rate: i32,
        consignment_rate: i32,
        name: &str,
    ) -> AuctionHouseRow {
        AuctionHouseRow {
            id: AuctionHouseKey::new(id),
            faction: wow_dbc::vanilla_tables::faction::FactionKey::new(faction),
            deposit_rate,
            consignment_rate,
            name: LocalizedString {
                en_gb: name.to_string(),
                ..Default::default()
            },
        }
    }

    #[test]
    fn auction_house_sql_is_validated_deterministic_and_escapes_names() {
        let table = DbcAuctionHouse {
            rows: vec![
                auction_house_row(7, 120, 25, 15, "Booty Bay's Auction House"),
                auction_house_row(1, 12, 5, 5, "Stormwind Auction House"),
            ],
        };

        let (first, count) = auction_houses(&table).unwrap();
        assert_eq!(count, 2);
        assert_eq!((first.family, first.table), ("dbc", "game_auction_house"));
        assert_eq!(
            first.text(),
            [
            "id=1,faction=12,deposit_rate=5,consignment_rate=5,name='Stormwind Auction House'",
            "id=7,faction=120,deposit_rate=25,consignment_rate=15,name='Booty Bay''s Auction House'",
        ]
        );

        let reversed = DbcAuctionHouse {
            rows: table.rows.into_iter().rev().collect(),
        };
        assert_eq!(auction_houses(&reversed).unwrap().0, first);

        for (rows, reason) in [
            (
                vec![auction_house_row(1, 0, 5, 5, "missing faction")],
                "AuctionHouse.dbc house 1 has invalid parent faction 0",
            ),
            (
                vec![auction_house_row(1, 12, -1, 5, "negative deposit")],
                "AuctionHouse.dbc house 1 has invalid deposit rate -1 (expected 0..=100)",
            ),
            (
                vec![auction_house_row(1, 12, 5, 101, "excessive cut")],
                "AuctionHouse.dbc house 1 has invalid consignment rate 101 (expected 0..=100)",
            ),
            (
                vec![
                    auction_house_row(1, 12, 5, 5, "first"),
                    auction_house_row(1, 29, 5, 5, "duplicate"),
                ],
                "AuctionHouse.dbc contains duplicate house id 1",
            ),
            (
                vec![
                    auction_house_row(1, 12, 5, 5, "first"),
                    auction_house_row(2, 12, 5, 5, "ambiguous faction"),
                ],
                "AuctionHouse.dbc contains duplicate parent faction 12",
            ),
        ] {
            assert_eq!(
                auction_houses(&DbcAuctionHouse { rows })
                    .unwrap_err()
                    .to_string(),
                reason
            );
        }
    }

    fn mail_template_row(id: u32, body: &str) -> MailTemplateRow {
        MailTemplateRow {
            id: MailTemplateKey::new(id),
            body: LocalizedString {
                en_gb: body.to_string(),
                ..Default::default()
            },
        }
    }

    #[test]
    fn mail_template_sql_is_validated_deterministic_and_escapes_body() {
        let table = DbcMailTemplate {
            rows: vec![
                mail_template_row(99, "Here's your reward, $N."),
                mail_template_row(1, "$B$BEnjoy."),
            ],
        };

        let (first, count) = mail_templates(&table).unwrap();
        assert_eq!(count, 2);
        assert_eq!((first.family, first.table), ("dbc", "game_mail_template"));
        assert_eq!(
            first.text(),
            [
                "id=1,body='$B$BEnjoy.'",
                "id=99,body='Here''s your reward, $N.'",
            ]
        );

        let reversed = DbcMailTemplate {
            rows: table.rows.into_iter().rev().collect(),
        };
        assert_eq!(mail_templates(&reversed).unwrap().0, first);

        for (rows, reason) in [
            (vec![], "MailTemplate.dbc contains no rows"),
            (
                vec![mail_template_row(0, "invalid id")],
                "MailTemplate.dbc contains invalid template id 0",
            ),
            (
                vec![
                    mail_template_row(1, "first"),
                    mail_template_row(1, "duplicate"),
                ],
                "MailTemplate.dbc contains duplicate template id 1",
            ),
        ] {
            assert_eq!(
                mail_templates(&DbcMailTemplate { rows })
                    .unwrap_err()
                    .to_string(),
                reason
            );
        }
    }

    fn world_safe_locs_row(
        id: u32,
        map: u32,
        x: f32,
        y: f32,
        z: f32,
        name: &str,
    ) -> WorldSafeLocsRow {
        WorldSafeLocsRow {
            id: WorldSafeLocsKey::new(id),
            map: MapKey::new(map),
            location_x: x,
            location_y: y,
            location_z: z,
            area_name: LocalizedString {
                en_gb: name.to_string(),
                ..Default::default()
            },
        }
    }

    fn taxi_node_row(id: u32, name: &str, mounts: [u32; 2], x: f32) -> TaxiNodesRow {
        TaxiNodesRow {
            id: TaxiNodesKey::new(id),
            map: MapKey::new(0),
            location_x: x,
            location_y: 2.0,
            location_z: 3.0,
            name: LocalizedString {
                en_gb: name.to_string(),
                ..Default::default()
            },
            mount_creature_display_info: mounts,
        }
    }

    fn taxi_path_row(id: u32, source: u32, destination: u32, cost: i32) -> TaxiPathRow {
        TaxiPathRow {
            id: TaxiPathKey::new(id),
            source_taxi_node: TaxiNodesKey::new(source),
            destination_taxi_node: TaxiNodesKey::new(destination),
            cost,
        }
    }

    fn taxi_point_row(
        id: u32,
        path_id: u32,
        node_index: i32,
        x: f32,
        flags: i32,
        delay: i32,
    ) -> TaxiPathNodeRow {
        TaxiPathNodeRow {
            id: TaxiPathNodeKey::new(id),
            taxi_path: TaxiPathKey::new(path_id),
            node_index,
            map: MapKey::new(0),
            location_x: x,
            location_y: 5.0,
            location_z: 6.0,
            flags,
            delay,
        }
    }

    fn mount_source(rows: &str) -> crate::world_source::WorldSource {
        taxi_source(rows, "", "")
    }

    fn taxi_source(
        rows: &str,
        spells: &str,
        transitions: &str,
    ) -> crate::world_source::WorldSource {
        crate::world_source::fixture_sql(&format!(
            "CREATE TABLE creature_template (entry INTEGER PRIMARY KEY, patch INTEGER DEFAULT 10,
                display_id1 INTEGER, display_id2 INTEGER, display_id3 INTEGER, display_id4 INTEGER);
             INSERT INTO creature_template (entry,display_id1,display_id2,display_id3,display_id4) VALUES {rows};
             CREATE TABLE spell_template (entry INTEGER, build INTEGER,
                effect1 INTEGER, effect2 INTEGER, effect3 INTEGER,
                effectMiscValue1 INTEGER, effectMiscValue2 INTEGER, effectMiscValue3 INTEGER,
                PRIMARY KEY (entry, build));
             INSERT INTO spell_template VALUES (1,5875,0,0,0,0,0,0){spells};
             CREATE TABLE taxi_path_transitions (in_path INTEGER, out_path INTEGER,
                in_node INTEGER, out_node INTEGER, build_min INTEGER);
             {transitions}"
        ))
    }

    fn rows_of(loads: &[TableLoad], table: &str) -> Vec<String> {
        loads
            .iter()
            .find(|load| load.table == table)
            .unwrap_or_else(|| panic!("no {table} load"))
            .text()
    }

    const SOURCE_NODE: &str =
        "id=10,client_node_id=10,map_id=0,x=10,y=2,z=3,name='O''Ryan''s Source'";

    const MOUNTS: &str = "(1100,295,0,0,0),(1101,1147,0,0,0),(2200,295,0,0,0),(2201,1147,0,0,0)";

    fn catalogue_with_mounts(
        nodes: &DbcTaxiNodes,
        paths: &DbcTaxiPath,
        points: &DbcTaxiPathNode,
    ) -> Result<TaxiCatalogue> {
        super::taxi_catalogue(
            nodes,
            paths,
            points,
            &mount_source(MOUNTS),
            &HashSet::from([295, 1147]),
        )
    }

    fn synthetic_taxi_catalogue() -> (DbcTaxiNodes, DbcTaxiPath, DbcTaxiPathNode) {
        (
            DbcTaxiNodes {
                rows: vec![
                    taxi_node_row(20, "Destination", [2200, 2201], 20.0),
                    taxi_node_row(10, "O'Ryan's Source", [1100, 1101], 10.0),
                ],
            },
            DbcTaxiPath {
                rows: vec![taxi_path_row(70, 10, 20, 125)],
            },
            DbcTaxiPathNode {
                rows: vec![
                    taxi_point_row(703, 70, 2, 30.0, i32::MIN, 900),
                    taxi_point_row(701, 70, 0, 10.0, 1, 0),
                    taxi_point_row(702, 70, 1, 20.0, 2, 450),
                ],
            },
        )
    }

    #[test]
    fn taxi_mount_fallback_requires_an_absent_faction_entry() {
        let (mut nodes, paths, points) = synthetic_taxi_catalogue();
        for (entries, expected, own, warning_count) in [
            ([0, 1101], [1147, 1147], [false, true], 0),
            ([1100, 0], [295, 295], [true, false], 0),
            ([0, 0], [0, 0], [false, false], 0),
            ([9999, 1101], [0, 1147], [true, true], 1),
            ([1100, 9999], [295, 0], [true, true], 1),
        ] {
            nodes.rows[1].mount_creature_display_info = entries;
            let catalogue = catalogue_with_mounts(&nodes, &paths, &points).unwrap();
            let expected = format!(
                "{SOURCE_NODE},mount_display_horde={},mount_display_alliance={},own_mount_horde={},own_mount_alliance={},in_taxi_network=true",
                expected[0], expected[1], own[0], own[1]
            );
            assert!(
                rows_of(&catalogue.loads, "game_taxi_node").contains(&expected),
                "{entries:?}"
            );
            assert_eq!(catalogue.warnings.len(), warning_count);
            if warning_count != 0 {
                assert!(catalogue.warnings[0].contains("creature 9999"));
            }
        }
    }

    #[test]
    fn a_node_leaves_the_taxi_network_only_when_every_path_out_of_it_is_a_spell_path() {
        let (mut nodes, mut paths, points) = synthetic_taxi_catalogue();
        for id in [30, 40, 50] {
            nodes.rows.push(taxi_node_row(
                id,
                "Network fixture",
                [1100, 1101],
                id as f32,
            ));
        }
        paths.rows.extend([
            taxi_path_row(71, 30, 20, 10),
            taxi_path_row(72, 40, 20, 10),
            taxi_path_row(73, 40, 10, 10),
        ]);
        let source = taxi_source(
            "(1100,295,0,0,0),(1101,1147,0,0,0)",
            ",(2,5875,123,0,0,71,0,0),(3,5875,0,0,123,0,0,72),(4,5875,5,0,0,73,0,0)",
            "",
        );
        let catalogue = super::taxi_catalogue(
            &nodes,
            &paths,
            &points,
            &source,
            &HashSet::from([295, 1147]),
        )
        .unwrap();
        let rows = rows_of(&catalogue.loads, "game_taxi_node");
        for (node, in_network) in [(10, true), (20, true), (30, false), (40, true), (50, true)] {
            let row = rows
                .iter()
                .find(|row| row.starts_with(&format!("id={node},client_node_id={node},map_id=0,")))
                .unwrap();
            assert!(
                row.ends_with(&format!(
                    ",own_mount_horde=true,own_mount_alliance=true,in_taxi_network={in_network}"
                )),
                "node {node}: {row}"
            );
        }
    }

    #[test]
    fn taxi_mounts_use_the_first_nonzero_template_model() {
        let (nodes, paths, points) = synthetic_taxi_catalogue();
        let catalogue = super::taxi_catalogue(
            &nodes,
            &paths,
            &points,
            &mount_source("(1100,0,295,1147,0),(1101,0,0,0,1147)"),
            &HashSet::from([295, 1147]),
        )
        .unwrap();
        assert!(rows_of(&catalogue.loads, "game_taxi_node").contains(&format!(
            "{SOURCE_NODE},mount_display_horde=295,mount_display_alliance=1147,own_mount_horde=true,own_mount_alliance=true,in_taxi_network=true"
        )));
    }

    #[test]
    fn taxi_mounts_without_a_client_display_stay_unavailable() {
        let (nodes, paths, points) = synthetic_taxi_catalogue();
        let catalogue = super::taxi_catalogue(
            &nodes,
            &paths,
            &points,
            &mount_source("(1100,9999,0,0,0),(1101,0,0,0,0)"),
            &HashSet::from([295, 1147]),
        )
        .unwrap();
        assert!(rows_of(&catalogue.loads, "game_taxi_node").contains(&format!(
            "{SOURCE_NODE},mount_display_horde=0,mount_display_alliance=0,own_mount_horde=true,own_mount_alliance=true,in_taxi_network=true"
        )));
        assert!(catalogue
            .warnings
            .iter()
            .any(|warning| warning.contains("creature 1100")));
        assert!(catalogue
            .warnings
            .iter()
            .any(|warning| warning.contains("creature 1101")));
    }

    #[test]
    fn taxi_catalogue_preserves_direction_fare_mounts_and_point_order() {
        let (nodes, paths, points) = synthetic_taxi_catalogue();
        let TaxiCatalogue {
            loads,
            counts,
            warnings,
        } = catalogue_with_mounts(&nodes, &paths, &points).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(
            counts,
            TaxiCounts {
                nodes: 2,
                paths: 1,
                path_nodes: 3,
            }
        );
        assert_eq!(
            loads
                .iter()
                .map(|load| (load.family, load.table))
                .collect::<Vec<_>>(),
            [
                ("dbc", "game_taxi_node"),
                ("dbc", "game_taxi_path"),
                ("dbc", "game_taxi_path_node"),
                ("dbc", "game_taxi_path_transition"),
            ]
        );

        let node_rows = rows_of(&loads, "game_taxi_node");
        assert!(
            node_rows.contains(&format!("{SOURCE_NODE},mount_display_horde=295,mount_display_alliance=1147,own_mount_horde=true,own_mount_alliance=true,in_taxi_network=true")),
            "Horde/Alliance creature entries must resolve to displays: {node_rows:?}"
        );

        let path_rows = rows_of(&loads, "game_taxi_path");
        assert!(
            path_rows.contains(&"id=70,source_node_id=10,destination_node_id=20,fare=125".into()),
            "{path_rows:?}"
        );
        assert!(
            !path_rows.contains(&"id=70,source_node_id=20,destination_node_id=10,fare=125".into()),
            "a directed path must not grow an inferred reverse: {path_rows:?}"
        );

        let point_rows = rows_of(&loads, "game_taxi_path_node");
        let at = |row: &str| point_rows.iter().position(|point| point == row).unwrap();
        let p0 = at("id=701,path_id=70,node_index=0,map_id=0,x=10,y=5,z=6,flags=1,delay_ms=0");
        let p1 = at("id=702,path_id=70,node_index=1,map_id=0,x=20,y=5,z=6,flags=2,delay_ms=450000");
        let p2 = at("id=703,path_id=70,node_index=2,map_id=0,x=30,y=5,z=6,flags=-2147483648,delay_ms=900000");
        assert!(
            p0 < p1 && p1 < p2,
            "path points are not ordered: {point_rows:?}"
        );
    }

    #[test]
    fn taxi_catalogue_keeps_valid_geometry_when_a_point_references_an_absent_path() {
        let (nodes, paths, mut points) = synthetic_taxi_catalogue();
        points.rows.push(taxi_point_row(5221, 248, 0, 40.0, 0, 0));

        let TaxiCatalogue {
            loads,
            counts,
            warnings,
        } = catalogue_with_mounts(&nodes, &paths, &points).unwrap();

        assert_eq!(counts.path_nodes, 3);
        assert_eq!(
            warnings,
            ["dbc: WARN TaxiPathNode.dbc point 5221 references missing path 248; omitted"]
        );
        assert!(rows_of(&loads, "game_taxi_path")
            .contains(&"id=70,source_node_id=10,destination_node_id=20,fare=125".into()));
        let points = rows_of(&loads, "game_taxi_path_node").join("\n");
        assert!(
            points.contains("id=701,path_id=70,node_index=0,"),
            "{points}"
        );
        assert!(!points.contains("id=5221,"), "{points}");
    }

    #[test]
    fn taxi_catalogue_keeps_valid_geometry_when_a_path_has_no_points() {
        let (nodes, mut paths, points) = synthetic_taxi_catalogue();
        paths.rows.push(taxi_path_row(472, 20, 10, 50));

        let TaxiCatalogue {
            loads,
            counts,
            warnings,
        } = catalogue_with_mounts(&nodes, &paths, &points).unwrap();

        assert_eq!(
            counts,
            TaxiCounts {
                nodes: 2,
                paths: 1,
                path_nodes: 3,
            }
        );
        assert_eq!(
            warnings,
            ["dbc: WARN TaxiPath.dbc path 472 has no TaxiPathNode.dbc points; omitted"]
        );
        let paths = rows_of(&loads, "game_taxi_path").join("\n");
        assert!(
            paths.contains("id=70,source_node_id=10,destination_node_id=20,fare=125"),
            "{paths}"
        );
        assert!(!paths.contains("id=472,"), "{paths}");

        let points = rows_of(&loads, "game_taxi_path_node").join("\n");
        let p0 = points.find("id=701,path_id=70,node_index=0,").unwrap();
        let p1 = points.find("id=702,path_id=70,node_index=1,").unwrap();
        let p2 = points.find("id=703,path_id=70,node_index=2,").unwrap();
        assert!(p0 < p1 && p1 < p2, "{points}");
    }

    #[test]
    fn taxi_catalogue_is_deterministic_and_restores_the_reserved_fixture() {
        use lyracore_shared::constants::taxi_fixture as fixture;

        let (nodes, paths, points) = synthetic_taxi_catalogue();
        let first = catalogue_with_mounts(&nodes, &paths, &points)
            .unwrap()
            .loads;

        let mut nodes_reversed = nodes.clone();
        nodes_reversed.rows.reverse();
        let mut points_reversed = points.clone();
        points_reversed.rows.reverse();
        let second = catalogue_with_mounts(&nodes_reversed, &paths, &points_reversed)
            .unwrap()
            .loads;
        assert_eq!(
            first, second,
            "DBC record order must not change emitted SQL"
        );

        let all = first
            .iter()
            .flat_map(TableLoad::text)
            .collect::<Vec<_>>()
            .join("\n");
        for id in [
            fixture::SOURCE_NODE_STORAGE_ID,
            fixture::DESTINATION_NODE_STORAGE_ID,
            fixture::PATH_ID,
            fixture::POINT_IDS[0],
            fixture::POINT_IDS[1],
            fixture::POINT_IDS[2],
        ] {
            assert!(
                all.contains(&id.to_string()),
                "successful replacement omitted reserved fixture id {id}"
            );
        }

        use lyracore_shared::constants::taxi_protocol;
        assert_eq!(taxi_protocol::CLIENT_NODE_ID_MAX, 8 * u32::BITS);
        assert_eq!(
            fixture::DESTINATION_CLIENT_NODE_ID,
            taxi_protocol::CLIENT_NODE_ID_MAX,
            "the fixture pins the final representable vanilla taxi-mask bit"
        );
        assert!(
            all.contains(&format!(
                "id={},client_node_id={},map_id=0,",
                fixture::SOURCE_NODE_STORAGE_ID,
                fixture::SOURCE_CLIENT_NODE_ID
            )) && all.contains(&format!(
                "id={},client_node_id={},map_id=0,",
                fixture::DESTINATION_NODE_STORAGE_ID,
                fixture::DESTINATION_CLIENT_NODE_ID
            )),
            "fixture storage ids and client ids must remain separate: {all}"
        );
    }

    #[test]
    fn taxi_catalogue_rejects_dangling_path_endpoints_before_any_load() {
        let (nodes, _, _) = synthetic_taxi_catalogue();
        let bad_path = DbcTaxiPath {
            rows: vec![taxi_path_row(70, 10, 999, 125)],
        };
        let no_points = DbcTaxiPathNode { rows: vec![] };
        let err = catalogue_with_mounts(&nodes, &bad_path, &no_points)
            .unwrap_err()
            .to_string();
        assert!(err.contains("missing destination node 999"), "{err}");
    }

    #[test]
    fn taxi_catalogue_rejects_an_empty_file_before_any_load() {
        let (nodes, paths, _) = synthetic_taxi_catalogue();
        let err = catalogue_with_mounts(&nodes, &paths, &DbcTaxiPathNode { rows: vec![] })
            .unwrap_err()
            .to_string();
        assert!(err.contains("TaxiPathNode=0 rows"), "{err}");
    }

    #[test]
    fn taxi_catalogue_rejects_negative_fares_indices_delays_and_id_collisions() {
        let (nodes, _, _) = synthetic_taxi_catalogue();
        let negative_fare = DbcTaxiPath {
            rows: vec![taxi_path_row(70, 10, 20, -1)],
        };
        let point = DbcTaxiPathNode {
            rows: vec![taxi_point_row(701, 70, 0, 10.0, 0, 0)],
        };
        assert!(catalogue_with_mounts(&nodes, &negative_fare, &point)
            .unwrap_err()
            .to_string()
            .contains("negative fare"));

        let path = DbcTaxiPath {
            rows: vec![taxi_path_row(70, 10, 20, 1)],
        };
        let negative_index = DbcTaxiPathNode {
            rows: vec![taxi_point_row(701, 70, -1, 10.0, 0, 0)],
        };
        assert!(catalogue_with_mounts(&nodes, &path, &negative_index)
            .unwrap_err()
            .to_string()
            .contains("negative node index"));

        let negative_delay = DbcTaxiPathNode {
            rows: vec![taxi_point_row(701, 70, 0, 10.0, 0, -1)],
        };
        assert!(catalogue_with_mounts(&nodes, &path, &negative_delay)
            .unwrap_err()
            .to_string()
            .contains("negative delay"));

        let reserved_nodes = DbcTaxiNodes {
            rows: vec![taxi_node_row(
                lyracore_shared::constants::taxi_fixture::STORAGE_ID_FLOOR,
                "collision",
                [1, 2],
                0.0,
            )],
        };
        assert!(catalogue_with_mounts(
            &reserved_nodes,
            &DbcTaxiPath { rows: vec![] },
            &DbcTaxiPathNode { rows: vec![] }
        )
        .unwrap_err()
        .to_string()
        .contains("reserved fixture namespace"));

        for id in [
            0,
            lyracore_shared::constants::taxi_protocol::CLIENT_NODE_ID_MAX + 1,
        ] {
            let out_of_range = DbcTaxiNodes {
                rows: vec![taxi_node_row(id, "unrepresentable", [1, 2], 0.0)],
            };
            assert!(catalogue_with_mounts(
                &out_of_range,
                &DbcTaxiPath { rows: vec![] },
                &DbcTaxiPathNode { rows: vec![] }
            )
            .unwrap_err()
            .to_string()
            .contains("outside the vanilla client taxi-mask range"));
        }

        let wire_collision = DbcTaxiNodes {
            rows: vec![taxi_node_row(
                lyracore_shared::constants::taxi_fixture::SOURCE_CLIENT_NODE_ID,
                "wire collision",
                [1, 2],
                0.0,
            )],
        };
        assert!(catalogue_with_mounts(
            &wire_collision,
            &DbcTaxiPath { rows: vec![] },
            &DbcTaxiPathNode { rows: vec![] }
        )
        .unwrap_err()
        .to_string()
        .contains("reserved fixture client node id"));
    }

    #[test]
    fn graveyard_sql_shape() {
        let table = DbcWorldSafeLocs {
            rows: vec![
                world_safe_locs_row(105, 0, -8935.33, -188.646, 80.4165, "Northshire Abbey"),
                world_safe_locs_row(80, 0, -10650.0, 1180.0, 34.0, "Sentinel Hill"),
            ],
        };
        let (load, n) = graveyards(&table, &BTreeMap::from([(105, 2.72271)]));
        assert_eq!(n, 2);
        assert_eq!((load.family, load.table), ("dbc", "game_graveyard"));
        assert_eq!(
            load.text(),
            [
                "id=105,map_id=0,x=-8935.33,y=-188.646,z=80.4165,o=2.72271,name='Northshire Abbey'",
                "id=80,map_id=0,x=-10650,y=1180,z=34,o=0,name='Sentinel Hill'",
            ]
        );
    }

    fn creature_family_row(
        id: u32,
        name: &str,
        pet_food_mask: i32,
        pet_talent_type: i32,
        category: i32,
    ) -> CreatureFamilyRow {
        CreatureFamilyRow {
            id: CreatureFamilyKey::new(id),
            min_scale: 0.0,
            min_scale_level: 0,
            max_scale: 0.0,
            max_scale_level: 0,
            pet_food_mask,
            pet_talent_type,
            category,
            name: LocalizedString {
                en_gb: name.to_string(),
                ..Default::default()
            },
            icon_path: String::new(),
        }
    }

    #[test]
    fn creature_family_rows_take_the_diet_and_skill_line_from_the_1_12_columns() {
        let table = DbcCreatureFamily {
            rows: vec![
                CreatureFamilyRow {
                    min_scale: 0.7,
                    min_scale_level: 1,
                    max_scale: 1.0,
                    max_scale_level: 60,
                    ..creature_family_row(1, "Wolf", 208, 270, 1)
                },
                creature_family_row(3, "O'Ryan's Beast", 0, 0, 0),
            ],
        };
        let (load, n) = creature_families(&table);
        assert_eq!(n, 2);
        assert_eq!((load.family, load.table), ("dbc", "game_creature_family"));
        assert_eq!(
            load.text(),
            [
                "family_id=1,name='Wolf',pet_food_mask=1,pet_talent_type=270,category=1,skill_line=208,min_scale=0.7,min_scale_level=1,max_scale=1,max_scale_level=60",
                "family_id=3,name='O''Ryan''s Beast',pet_food_mask=0,pet_talent_type=0,category=0,skill_line=0,min_scale=0,min_scale_level=0,max_scale=0,max_scale_level=0",
            ]
        );
        let with_a_diet = table.rows().iter().filter(|r| r.category != 0).count();
        assert_eq!(with_a_diet, 1, "only the Wolf row has a pet diet");
    }

    fn lock_row(id: u32, entries: &[(LockType, u32, i32)]) -> LockRow {
        let mut ty = [LockType::None; 8];
        let mut property = [0u32; 8];
        let mut required_skill = [0i32; 8];
        for (i, &(t, p, r)) in entries.iter().enumerate() {
            ty[i] = t;
            property[i] = p;
            required_skill[i] = r;
        }
        LockRow {
            id: LockKey::new(id),
            ty,
            property,
            required_skill,
            action: [0i32; 8],
        }
    }

    #[test]
    fn lock_sql_emits_only_non_none_indices_with_item_and_skill_kinds() {
        let table = DbcLock {
            rows: vec![
                lock_row(1, &[(LockType::ItemRequired, 12345, 0)]),
                lock_row(
                    2,
                    &[
                        (LockType::LocktypeReference, 1, 100),
                        (LockType::LocktypeReference, 3, 1),
                    ],
                ),
                lock_row(3, &[(LockType::LocktypeReference, 999, 50)]),
            ],
        };
        let (load, n, unmapped) = locks(&table);
        assert_eq!(n, 4);
        assert_eq!((load.family, load.table), ("dbc", "game_lock"));
        assert_eq!(
            load.text(),
            [
                "id=1,lock_id=1,index=0,kind=1,property=12345,required_skill=0",
                "id=2,lock_id=2,index=0,kind=2,property=633,required_skill=100",
                "id=3,lock_id=2,index=1,kind=2,property=186,required_skill=1",
                "id=4,lock_id=3,index=0,kind=3,property=999,required_skill=50",
            ]
        );
        assert_eq!(
            unmapped,
            std::collections::BTreeSet::from([999u32]),
            "only the truly-unmapped id is flagged"
        );
    }

    #[test]
    fn lock_sql_all_none_lock_emits_no_rows() {
        let table = DbcLock {
            rows: vec![lock_row(9, &[])],
        };
        let (_, n, unmapped) = locks(&table);
        assert_eq!(n, 0);
        assert!(unmapped.is_empty());
    }

    #[test]
    fn locktype_skill_line_covers_the_three_repo_verified_ids_only() {
        assert_eq!(locktype_skill_line(1), Some(633));
        assert_eq!(locktype_skill_line(2), Some(182));
        assert_eq!(locktype_skill_line(3), Some(186));
        assert_eq!(locktype_skill_line(4), None);
        assert_eq!(locktype_skill_line(0), None);
    }

    fn skill_line_row(id: u32, category: u32, name: &str) -> SkillLineRow {
        SkillLineRow {
            id: SkillLineKey::new(id),
            category: SkillLineCategoryKey::new(category),
            skill_costs: SkillCostsDataKey::new(0),
            display_name: LocalizedString {
                en_gb: name.to_string(),
                ..Default::default()
            },
            description: LocalizedString::default(),
            spell_icon: SpellIconKey::new(0),
        }
    }

    fn skill_availability_row(
        id: u32,
        skill_line: u32,
        race_mask: u32,
        class_mask: u32,
        flags: i32,
        min_level: i32,
        skill_tier: u32,
    ) -> SkillRaceClassInfoRow {
        SkillRaceClassInfoRow {
            id: SkillRaceClassInfoKey::new(id),
            skill_line: SkillLineKey::new(skill_line),
            race_mask: SkillChrRacesKey::new(race_mask),
            class_mask: ChrClassesKey::new(class_mask),
            flags,
            min_level,
            skill_tier: SkillTiersKey::new(skill_tier),
            skill_cost: SkillCostsDataKey::new(0),
        }
    }

    #[test]
    fn skill_line_sql_shape_and_escaping() {
        let table = DbcSkillLine {
            rows: vec![
                skill_line_row(185, 11, "Cooking"),
                skill_line_row(44, 7, "Axes"),
                skill_line_row(999, 0, "O'Ryan's Line"),
            ],
        };
        let (load, n) = skill_lines(&table);
        assert_eq!(n, 3);
        assert_eq!((load.family, load.table), ("dbc", "game_skill_line"));
        assert_eq!(
            load.text(),
            [
                "skill_line=185,category=11,name='Cooking'",
                "skill_line=44,category=7,name='Axes'",
                "skill_line=999,category=0,name='O''Ryan''s Line'",
            ]
        );
    }

    #[test]
    fn skill_availability_sql_shape() {
        let table = DbcSkillRaceClassInfo {
            rows: vec![
                skill_availability_row(1, 185, 0xFFFF_FFFF, 0xFFFF_FFFF, 0, 1, 10),
                skill_availability_row(2, 44, 1, 1, 0, 1, 0),
            ],
        };
        let (load, n) = skill_availability(&table);
        assert_eq!(n, 2);
        assert_eq!(
            (load.family, load.table),
            ("dbc", "game_skill_availability")
        );
        assert_eq!(
            load.text(),
            [
            "id=1,skill_line=185,race_mask=4294967295,class_mask=4294967295,flags=0,min_level=1",
            "id=2,skill_line=44,race_mask=1,class_mask=1,flags=0,min_level=1",
        ]
        );
    }

    fn item_set_row(
        id: i32,
        spells: [u32; 8],
        thresholds: [u32; 8],
        skill: (u32, u32),
    ) -> ItemSetRow {
        ItemSetRow {
            id: ItemSetKey::new(id),
            name: LocalizedString::default(),
            items: [0; 10],
            bank_item: [0; 7],
            set_spell: spells,
            set_threshold: thresholds,
            required_skill: SkillLineKey::new(skill.0),
            required_skill_rank: skill.1,
        }
    }

    #[test]
    fn item_set_bonuses_keep_each_spell_with_its_threshold_and_the_sets_skill() {
        let table = DbcItemSet {
            rows: vec![
                item_set_row(
                    528,
                    [28787, 28789, 28775, 28774, 0, 0, 0, 0],
                    [8, 6, 2, 4, 0, 0, 0, 0],
                    (0, 0),
                ),
                item_set_row(
                    421,
                    [23687, 0, 0, 0, 0, 0, 0, 0],
                    [3, 0, 0, 0, 0, 0, 0, 0],
                    (197, 300),
                ),
            ],
        };
        let (load, n) = item_set_bonuses(&table);
        assert_eq!(n, 5);
        assert_eq!((load.family, load.table), ("dbc", "game_item_set_bonus"));
        assert_eq!(
            load.text(),
            [
                "id=4224,set_id=528,spell_id=28787,item_count=8,required_skill=0,required_skill_rank=0",
                "id=4225,set_id=528,spell_id=28789,item_count=6,required_skill=0,required_skill_rank=0",
                "id=4226,set_id=528,spell_id=28775,item_count=2,required_skill=0,required_skill_rank=0",
                "id=4227,set_id=528,spell_id=28774,item_count=4,required_skill=0,required_skill_rank=0",
                "id=3368,set_id=421,spell_id=23687,item_count=3,required_skill=197,required_skill_rank=300",
            ]
        );
    }

    fn race_row(
        id: u32,
        male: u32,
        female: u32,
        faction: u32,
    ) -> wow_dbc::vanilla_tables::chr_races::ChrRacesRow {
        use wow_dbc::vanilla_tables::{
            cinematic_sequences::CinematicSequencesKey, creature_type::CreatureTypeKey,
            faction_template::FactionTemplateKey, sound_entries::SoundEntriesKey, spell::SpellKey,
        };
        wow_dbc::vanilla_tables::chr_races::ChrRacesRow {
            id: SkillChrRacesKey::new(id),
            flags: wow_world_base::vanilla::CharacterRaceFlags::new(0),
            faction: FactionTemplateKey::new(faction),
            exploration_sound: SoundEntriesKey::new(0),
            male_display: CreatureDisplayInfoKey::new(male),
            female_display: CreatureDisplayInfoKey::new(female),
            client_prefix: String::new(),
            speed_modifier: 1.0,
            base_lang: wow_world_base::vanilla::Language::Common,
            creature_type: CreatureTypeKey::new(7),
            login_effect: SpellKey::new(0),
            unknown1: 0,
            res_sickness_spell: SpellKey::new(15007),
            splash_sound_entry: SoundEntriesKey::new(0),
            unknown2: 0,
            client_file_path: String::new(),
            cinematic_sequence: CinematicSequencesKey::new(0),
            name: LocalizedString::default(),
            facial_hair_customisation: Default::default(),
            hair_customisation: String::new(),
        }
    }

    fn races() -> ChrRaces {
        ChrRaces {
            rows: vec![race_row(0, 1, 2, 3), race_row(2, 51, 52, 2)],
        }
    }

    fn char_bases() -> DbcCharBaseInfo {
        DbcCharBaseInfo {
            rows: vec![wow_dbc::vanilla_tables::char_base_info::CharBaseInfoRow {
                race: SkillChrRacesKey::new(2),
                class: ChrClassesKey::new(3),
            }],
        }
    }

    fn outfits() -> DbcCharStartOutfit {
        let outfit = |id, race, items: [i32; 3]| {
            let mut item_id = [0; 12];
            item_id[..3].copy_from_slice(&items);
            wow_dbc::vanilla_tables::char_start_outfit::CharStartOutfitRow {
                id: wow_dbc::vanilla_tables::char_start_outfit::CharStartOutfitKey::new(id),
                race: SkillChrRacesKey::new(race),
                class: ChrClassesKey::new(1),
                gender: wow_world_base::vanilla::Gender::Male,
                outfit_id: 0,
                item_id,
                display_id: [0; 12],
                inv_slot_id: [0; 12],
            }
        };
        DbcCharStartOutfit {
            rows: vec![
                outfit(1, 1, [25, 39, 0]),
                outfit(2, 1, [25, 40, -1]),
                outfit(3, 0, [99, 0, 0]),
            ],
        }
    }

    #[test]
    fn char_base_info_packs_each_race_and_class() {
        let (load, n) = char_base_info(&char_bases());

        assert_eq!(n, 1);
        assert_eq!((load.family, load.table), ("dbc", "game_char_base_info"));
        assert_eq!(load.text(), ["race_class=515,race=2,class=3"]);
    }

    #[test]
    fn race_info_keeps_displays_and_faction_and_skips_race_zero() {
        let (load, n) = race_info(&races());

        assert_eq!(n, 1);
        assert_eq!((load.family, load.table), ("dbc", "game_race_info"));
        assert_eq!(
            load.text(),
            ["race=2,male_display=51,female_display=52,faction_template=2,res_sickness_spell=15007"]
        );
    }

    #[test]
    fn start_items_number_each_outfit_item_once_from_one_below_the_createinfo_floor() {
        let (load, n) = start_items(&outfits());

        assert_eq!(n, 3);
        assert_eq!((load.family, load.table), ("dbc", "game_start_item"));
        assert_eq!(
            load.text(),
            [
                "id=1,race_class=257,item_entry=25,count=1",
                "id=2,race_class=257,item_entry=39,count=1",
                "id=3,race_class=257,item_entry=40,count=1",
            ]
        );
    }

    /// One load of every table the client catalogue builds, each with rows.
    pub(crate) fn sample_loads() -> Vec<TableLoad> {
        let (nodes, mut paths, mut points) = synthetic_taxi_catalogue();
        paths.rows.push(taxi_path_row(71, 20, 10, 125));
        points.rows.extend([
            taxi_point_row(711, 71, 0, 20.0, 0, 0),
            taxi_point_row(712, 71, 1, 10.0, 0, 0),
        ]);
        let source = taxi_source(
            MOUNTS,
            "",
            "INSERT INTO taxi_path_transitions VALUES (70,71,1,0,5875);",
        );
        let mut loads = vec![
            transport_animation(&wow_dbc::vanilla_tables::transport_animation::TransportAnimation {
                rows: vec![wow_dbc::vanilla_tables::transport_animation::TransportAnimationRow {
                    id: wow_dbc::vanilla_tables::transport_animation::TransportAnimationKey::new(1),
                    transport: 123, time_index: 0, location_x: 1.0, location_y: 0.0, location_z: 1.0,
                    sequence: wow_dbc::vanilla_tables::animation_data::AnimationDataKey::new(0),
                }]
            }).unwrap(),
            catalogue(
                "game_mountable_display",
                vec![Row::new().with("display_id", 49u32)],
            ),
            auction_houses(&DbcAuctionHouse {
                rows: vec![auction_house_row(
                    7,
                    120,
                    25,
                    15,
                    "Booty Bay's Auction House",
                )],
            })
            .unwrap()
            .0,
            mail_templates(&DbcMailTemplate {
                rows: vec![mail_template_row(1, "Enjoy.")],
            })
            .unwrap()
            .0,
            char_base_info(&char_bases()).0,
            race_info(&races()).0,
            start_items(&outfits()).0,
            skill_lines(&DbcSkillLine {
                rows: vec![skill_line_row(185, 11, "Cooking")],
            })
            .0,
            skill_availability(&DbcSkillRaceClassInfo {
                rows: vec![skill_availability_row(1, 185, 0xFFFF_FFFF, 1, 0, 1, 10)],
            })
            .0,
            graveyards(
                &DbcWorldSafeLocs {
                    rows: vec![world_safe_locs_row(
                        105, 0, -8935.33, -188.646, 80.4165, "Abbey",
                    )],
                },
                &BTreeMap::new(),
            )
            .0,
            creature_families(&DbcCreatureFamily {
                rows: vec![creature_family_row(1, "Wolf", 1, 0, 8)],
            })
            .0,
            locks(&DbcLock {
                rows: vec![lock_row(1, &[(LockType::ItemRequired, 12345, 0)])],
            })
            .0,
            item_set_bonuses(&DbcItemSet {
                rows: vec![item_set_row(
                    528,
                    [28775, 0, 0, 0, 0, 0, 0, 0],
                    [2, 0, 0, 0, 0, 0, 0, 0],
                    (0, 0),
                )],
            })
            .0,
        ];
        loads.extend(
            super::taxi_catalogue(
                &nodes,
                &paths,
                &points,
                &source,
                &HashSet::from([295, 1147]),
            )
            .unwrap()
            .loads,
        );
        loads.extend(source::tests::sample_loads());
        loads
    }
}
