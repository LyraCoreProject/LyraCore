use std::collections::{BTreeSet, HashSet};

use super::*;

#[cfg(test)]
fn plan(source: &impl TableRows) -> Result<DumpPlan> {
    plan_with_client(source, None)
}

// SpellMgr::LoadSpellChains reads Talent.dbc before skill abilities. Most
// passive talents have no skill-line successor and no SQL spell_chain rows.
fn talent_links(ranks: &[u32], known: impl Fn(u32) -> bool) -> Vec<(u32, u32)> {
    ranks
        .windows(2)
        .filter_map(|pair| {
            let (prev, next) = (pair[0], pair[1]);
            (prev != 0 && next != 0 && known(prev) && known(next)).then_some((prev, next))
        })
        .collect()
}

pub(super) fn plan_with_client(source: &impl TableRows, client: Option<&str>) -> Result<DumpPlan> {
    let catalogue = spell::source_catalogue(source)?;
    let skipped = source.skipped_ids("spell_template");
    let known = |id: u32| id == 0 || catalogue.ids.contains(&u64::from(id));
    let mut chains = Vec::new();
    let mut explicit = BTreeSet::new();
    for row in source.rows("spell_chain")?.iter() {
        let id: u32 = row.number("spell_id")?;
        let previous: u32 = row.number("prev_spell")?;
        let first: u32 = row.number("first_spell")?;
        let rank: u8 = row.number("rank")?;
        let required: u32 = row.number("req_spell")?;
        let spells = [id, previous, first, required];
        if spells.iter().any(|spell| skipped.contains(spell)) {
            continue;
        }
        anyhow::ensure!(
            id != 0 && spells.into_iter().all(known),
            "spell_chain {id}: missing spell"
        );
        explicit.insert(id);
        chains.push(spell_chain(id, previous, first, rank, required));
    }
    let mut links = Vec::new();
    let mut abilities = HashSet::new();
    for row in source
        .columns("skill_line_ability", &["spell_id", "superseded_by_spell"])?
        .iter()
    {
        let id: u32 = row.number("spell_id")?;
        let next: u32 = row.number("superseded_by_spell")?;
        if skipped.contains(&id) || skipped.contains(&next) {
            continue;
        }
        abilities.insert(id);
        if next != 0 {
            // GetSpellBookSuccessorSpellId reads even an obsolete forward id.
            links.push((id, next));
        }
    }
    let successors = book_successors(&links)?;
    // SpellMgr::LoadSpellChains corrects Apprentice Herb Gathering and
    // skips Seal of Righteousness only after reading the raw book links.
    links.retain(|&(id, _)| !matches!(id, 2366 | 20154));
    if abilities.contains(&2366) {
        links.push((2366, 2368));
    }
    // LoadSpellChains skips obsolete forward targets with no ability row of their own.
    // They still retire the old spell in the book (e.g. Scare Beast 1513 -> 1528).
    // LoadSpellChains ignores missing templates on either end. A book link alone
    // never grants the absent spell or synthesizes a chain row.
    links.retain(|&(id, next)| known(id) && known(next) && abilities.contains(&next));
    if let Some(client) = client {
        use wow_dbc::{vanilla_tables::talent::Talent, DbcTable};
        let mut chain = crate::dbc::open_chain(std::path::Path::new(client))?;
        let talents: Talent = crate::dbc::read_table(&mut chain)?;
        for talent in talents.rows() {
            links.extend(talent_links(&talent.spell_rank, known));
        }
    }
    chains.extend(derived_spell_rank_rows(&links, &explicit)?);

    let mut learns = Vec::new();
    let mut parents = HashSet::new();
    for row in source.rows("spell_learn_spell")?.iter() {
        let parent: u32 = row.number("entry")?;
        let learn: u32 = row.number("SpellID")?;
        let active: u8 = row.number("Active")?;
        if skipped.contains(&parent) || skipped.contains(&learn) {
            continue;
        }
        anyhow::ensure!(
            known(parent) && known(learn) && parent != 0 && learn != 0,
            "spell_learn_spell {parent}: missing spell {learn}"
        );
        anyhow::ensure!(
            active <= 1,
            "spell_learn_spell {parent}: unknown Active {active}"
        );
        parents.insert(parent);
        let id = learns.len() + 1;
        learns.push(
            Row::new()
                .with("id", id)
                .with("parent_spell", parent)
                .with("learn_spell", learn)
                .with("inactive", active == 0),
        );
    }
    use lyracore_shared::constants::armor_proficiency as armor;
    for (parent, learn) in [
        (armor::PLATE_TRAINER_SPELL_ID, armor::PLATE_PASSIVE_SPELL_ID),
        (armor::MAIL_TRAINER_SPELL_ID, armor::MAIL_PASSIVE_SPELL_ID),
    ] {
        if !parents.contains(&parent) && known(parent) && known(learn) {
            let id = learns.len() + 1;
            learns.push(
                Row::new()
                    .with("id", id)
                    .with("parent_spell", parent)
                    .with("learn_spell", learn)
                    .with("inactive", false),
            );
        }
    }

    let procs = procs(source, &catalogue)?;
    let mut enchant_rates = Vec::new();
    for row in source.rows("spell_proc_item_enchant")?.iter() {
        let id: u32 = row.number("entry")?;
        if skipped.contains(&id) {
            continue;
        }
        let ppm: f32 = row.number("ppmRate")?;
        anyhow::ensure!(
            id != 0 && known(id),
            "spell_proc_item_enchant {id}: missing spell"
        );
        anyhow::ensure!(ppm.is_finite(), "spell_proc_item_enchant {id}: invalid PPM");
        enchant_rates.push(Row::new().with("spell_id", id).with("ppm_rate", ppm));
    }
    let mut enchant_charges = Vec::new();
    for row in source.rows("spell_enchant_charges")?.iter() {
        let id: u32 = row.number("entry")?;
        if skipped.contains(&id) {
            continue;
        }
        let charges: u32 = row.number("charges")?;
        anyhow::ensure!(
            id != 0 && known(id),
            "spell_enchant_charges {id}: missing spell"
        );
        enchant_charges.push(Row::new().with("spell_id", id).with("charges", charges));
    }
    let threats = super::vmangos_spell_threat::rows(source, known)?;
    let positions = spell_target_positions(source, known)?;
    let cones = spell_cones(source, known)?;
    let load = |table, rows| TableLoad::new(lyracore_package_delta::SPELLMETA_FAMILY, table, rows);
    let loads = vec![
        load("game_spell_area", spell_areas(source, known)?),
        load("game_spell_book_successor", successors),
        load("game_spell_chain", chains),
        load("game_spell_learn", learns),
        load("game_spell_proc_event", procs),
        load("game_enchant_proc_rate", enchant_rates),
        load("game_spell_enchant_charges", enchant_charges),
        load("game_spell_threat", threats),
        load("game_spell_script_target", script_targets(source, known)?),
        load("game_spell_target_position", positions),
        load("game_spell_cone", cones),
    ];
    Ok(DumpPlan {
        stamps: vec![(
            lyracore_package_delta::SPELLMETA_FAMILY,
            crate::load::row_count(&loads),
        )],
        loads,
        world_source_manifest: Some(serde_json::to_string_pretty(
            &serde_json::json!({"format_version":1,"source":"vmangos","family":"spellmeta","patch":10,"client_build":5875,"findings":[
            ]}),
        )?),
        ..Default::default()
    })
}

/// vmangos `GetSpellBookSuccessorSpellId`: the SkillLineAbility forward link of each spell.
fn book_successors(links: &[(u32, u32)]) -> Result<Vec<Row>> {
    let mut successors = std::collections::BTreeMap::new();
    for &(spell, next) in links
        .iter()
        .filter(|&&(spell, next)| spell != 0 && next != 0)
    {
        anyhow::ensure!(
            successors
                .insert(spell, next)
                .is_none_or(|seen| seen == next),
            "skill_line_ability {spell}: more than one forward spell"
        );
    }
    Ok(successors
        .into_iter()
        .map(|(spell, next)| {
            Row::new()
                .with("spell_id", spell)
                .with("successor_spell_id", next)
        })
        .collect())
}

// The pinned source has only location and aura requirements. Reject new
// predicates instead of silently widening where a spell may be used.
fn spell_areas(source: &impl TableRows, known: impl Fn(u32) -> bool) -> Result<Vec<Row>> {
    let mut areas = Vec::new();
    let skipped = source.skipped_ids("spell_template");
    for row in source.rows("spell_area")?.iter() {
        let spell: u32 = row.number("spell")?;
        let area: u32 = row.number("area")?;
        let aura: i32 = row.number("aura_spell")?;
        if skipped.contains(&spell) || skipped.contains(&aura.unsigned_abs()) {
            continue;
        }
        let autocast: u8 = row.number("autocast")?;
        anyhow::ensure!(
            spell != 0 && known(spell) && known(aura.unsigned_abs()) && area != 0 && autocast <= 1,
            "invalid spell_area for spell {spell} in area {area}"
        );
        anyhow::ensure!(
            row.number::<u32>("quest_start")? == 0
                && row.number::<u8>("quest_start_active")? == 0
                && row.number::<u32>("quest_end")? == 0
                && row.number::<u32>("racemask")? == 0
                && row.number::<u8>("gender")? == 2,
            "unsupported spell_area predicate for spell {spell}"
        );
        areas.push(
            Row::new()
                .with("id", areas.len() as u64 + 1)
                .with("spell_id", spell)
                .with("area_id", area)
                .with("aura_spell", aura)
                .with("autocast", autocast != 0),
        );
    }
    Ok(areas)
}

// Spell::SetTargetMap checks the entry, type and inverse mask for areas.
// conditionId is only evaluated by the single-target CheckScriptTargeting path.
fn script_targets(source: &impl TableRows, known: impl Fn(u32) -> bool) -> Result<Vec<Row>> {
    let mut targets = Vec::new();
    for row in source.rows("spell_script_target")?.iter() {
        let spell: u32 = row.number("entry")?;
        let kind: u8 = row.number("type")?;
        let entry: u32 = row.number("targetEntry")?;
        let mask: u32 = row.number("inverseEffectMask")?;
        if spell != 0 && known(spell) && kind <= 3 && (entry != 0 || matches!(kind, 0 | 3)) {
            targets.push(
                Row::new()
                    .with("id", targets.len() as u64 + 1)
                    .with("spell_id", spell)
                    .with("target_type", kind)
                    .with("target_entry", entry)
                    .with("inverse_effect_mask", mask)
                    .with("condition_id", row.number::<u32>("conditionId")?),
            );
        }
    }
    Ok(targets)
}

/// vmangos `SpellMgr::LoadSpellTargetPositions`: one place for each spell.
fn spell_target_positions(
    source: &impl TableRows,
    known: impl Fn(u32) -> bool,
) -> Result<Vec<Row>> {
    let mut rows = Vec::new();
    let mut spells = HashSet::new();
    let skipped = source.skipped_ids("spell_template");
    for row in source.rows("spell_target_position")?.iter() {
        let id: u32 = row.number("id")?;
        if skipped.contains(&id) {
            continue;
        }
        let map: u32 = row.number("target_map")?;
        let (x, y, z): (f32, f32, f32) = (
            row.number("target_position_x")?,
            row.number("target_position_y")?,
            row.number("target_position_z")?,
        );
        let orientation: f32 = row.number("target_orientation")?;
        anyhow::ensure!(
            id != 0 && known(id),
            "spell_target_position {id}: missing spell"
        );
        anyhow::ensure!(
            [x, y, z, orientation].iter().all(|n| n.is_finite()),
            "spell_target_position {id}: invalid position"
        );
        anyhow::ensure!(
            spells.insert(id),
            "spell_target_position {id}: more than one position"
        );
        rows.push(
            Row::new()
                .with("spell_id", id)
                .with("map_id", map)
                .with("x", x)
                .with("y", y)
                .with("z", z)
                .with("orientation", orientation),
        );
    }
    Ok(rows)
}

/// vmangos `SpellMgr::LoadSpellCones`: a cone's width, from -360 to 360 degrees.
fn spell_cones(source: &impl TableRows, known: impl Fn(u32) -> bool) -> Result<Vec<Row>> {
    let mut cones = std::collections::BTreeMap::new();
    let skipped = source.skipped_ids("spell_template");
    for row in source.rows("spell_cone")?.iter() {
        let id: u32 = row.number("entry")?;
        if skipped.contains(&id) {
            continue;
        }
        let degrees: i16 = row.number("cone_degrees")?;
        anyhow::ensure!(id != 0 && known(id), "spell_cone {id}: missing spell");
        anyhow::ensure!(
            (-360..=360).contains(&degrees),
            "spell_cone {id}: angle {degrees} outside -360 to 360"
        );
        cones.insert(id, (degrees, 0));
    }
    for (id, turn) in SHADOW_BOLT_WHIRL_TURNS {
        if known(id) {
            cones.insert(id, (SHADOW_BOLT_WHIRL_DEGREES, turn));
        }
    }
    Ok(cones
        .into_iter()
        .map(|(id, (degrees, turn))| {
            Row::new()
                .with("spell_id", id)
                .with("cone_degrees", degrees)
                .with("turn_degrees", turn)
        })
        .collect())
}

// vmangos `SetTargetMap` TARGET_ENUM_UNITS_ENEMY_IN_CONE_54 gives each Shadow Bolt Whirl a 120 degree
// arc turned from the caster's facing, whatever its `spell_cone` row says.
const SHADOW_BOLT_WHIRL_DEGREES: i16 = 120;
const SHADOW_BOLT_WHIRL_TURNS: [(u32, i16); 8] = [
    (24820, 0),
    (24821, 45),
    (24822, 90),
    (24823, 135),
    (24835, -180),
    (24836, -135),
    (24837, -90),
    (24838, -45),
];

fn procs(source: &impl TableRows, catalogue: &spell::SpellCatalogue) -> Result<Vec<Row>> {
    let mut rows = Vec::new();
    let skipped = source.skipped_ids("spell_template");
    for row in source.rows("spell_proc_event")?.iter() {
        let id: u32 = row.number("entry")?;
        if skipped.contains(&id) {
            continue;
        }
        anyhow::ensure!(
            id != 0
                && id < lyracore_package_delta::ids::FIXTURE_SPELL_ID_FLOOR
                && catalogue.ids.contains(&u64::from(id)),
            "spell_proc_event {id}: invalid source spell"
        );
        let school: u8 = row.number("SchoolMask")?;
        let family: u8 = row.number("SpellFamilyName")?;
        let masks = [
            row.number::<u64>("SpellFamilyMask0")?,
            row.number("SpellFamilyMask1")?,
            row.number("SpellFamilyMask2")?,
        ];
        // Keep the legacy mask for single-effect readers. The Module freezes
        // the exact mask of each effect, including a zero (unrestricted) mask.
        let primary = catalogue
            .proc_effects
            .get(&id)
            .and_then(|slots| slots.first())
            .copied()
            .unwrap_or(0);
        let flags: u32 = row.number("procFlags")?;
        let extra: u32 = row.number("procEx")?;
        let ppm: f32 = row.number("ppmRate")?;
        let chance: f32 = row.number("CustomChance")?;
        // SpellMgr passes this value unchanged to AddCooldown, whose duration is in ms.
        let cooldown: u32 = row.number("Cooldown")?;
        anyhow::ensure!(
            ppm.is_finite() && ppm >= 0.0 && chance.is_finite(),
            "spell_proc_event {id}: invalid chance or PPM"
        );
        let chance = chance.round().clamp(0.0, 100.0) as u8;
        rows.push(
            Row::new()
                .with("spell_id", id)
                .with("proc_flags", flags)
                .with("proc_ex", extra)
                .with("school_mask", school)
                .with("family_name", family)
                .with("family_flags", masks[primary])
                .with("ppm_rate", ppm)
                .with("custom_chance", chance)
                .with("icd_ms", cooldown)
                .with("effect_masks", true)
                .with("mask_0", masks[0])
                .with("mask_1", masks[1])
                .with("mask_2", masks[2]),
        );
    }
    Ok(rows)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn spellmeta_cannot_replace_talent_ranks_without_client_data() {
        let args =
            crate::cli::world_import_args(["--dump", "world.sqlite", "--family", "spellmeta"]);
        let error = build_vmangos_plan(&fixture(), &args).err().unwrap();
        assert!(error.to_string().contains("spellmeta requires --dbc"));
    }

    #[test]
    fn higher_interrupt_talents_share_the_first_ranks_proc_mask_without_book_supersession() {
        let mut links = vec![];
        for ranks in [[11255, 12598, 0], [12311, 12958, 0], [13754, 13867, 0]] {
            links.extend(talent_links(&ranks, |_| true));
        }
        let rows = derived_spell_rank_rows(&links, &BTreeSet::new()).unwrap();
        assert_eq!(rows.len(), 6);
        for (first, second) in links {
            let expected = format!(
                "spell_id={second},prev_spell={first},first_spell={first},rank=2,req_spell=0"
            );
            assert!(rows.iter().any(|row| row.text() == expected));
        }
    }

    #[test]
    fn derived_ranks_are_ordered_and_ignore_duplicate_or_zero_links() {
        assert_eq!(
            derived_spell_rank_rows(
                &[(284, 285), (78, 284), (78, 284), (0, 78), (285, 0)],
                &BTreeSet::new(),
            )
            .unwrap()
            .iter()
            .map(Row::text)
            .collect::<Vec<_>>(),
            [
                "spell_id=78,prev_spell=0,first_spell=78,rank=1,req_spell=0",
                "spell_id=284,prev_spell=78,first_spell=78,rank=2,req_spell=0",
                "spell_id=285,prev_spell=284,first_spell=78,rank=3,req_spell=0"
            ]
        );
    }

    #[test]
    fn derived_ranks_preserve_explicit_partial_families() {
        for explicit in [
            BTreeSet::from([133, 143]),
            BTreeSet::from([143]),
            BTreeSet::from([145]),
        ] {
            assert_eq!(
                crate::load::texts(
                    &derived_spell_rank_rows(&[(133, 143), (143, 145), (78, 284)], &explicit)
                        .unwrap()
                ),
                [
                    "spell_id=78,prev_spell=0,first_spell=78,rank=1,req_spell=0",
                    "spell_id=284,prev_spell=78,first_spell=78,rank=2,req_spell=0"
                ]
            );
        }
    }

    #[test]
    fn derived_ranks_ignore_ambiguity_and_cycles_in_explicit_families() {
        assert_eq!(
            derived_spell_rank_rows(
                &[(133, 143), (133, 145), (143, 133), (78, 284)],
                &BTreeSet::from([145]),
            )
            .unwrap()
            .iter()
            .map(Row::text)
            .collect::<Vec<_>>(),
            [
                "spell_id=78,prev_spell=0,first_spell=78,rank=1,req_spell=0",
                "spell_id=284,prev_spell=78,first_spell=78,rank=2,req_spell=0"
            ]
        );
    }

    #[test]
    fn derived_ranks_refuse_ambiguous_families() {
        for (links, expected) in [
            ([(1, 2), (1, 3)], "ambiguous client spell rank link 1 -> 3"),
            ([(1, 3), (2, 3)], "ambiguous client spell rank link 2 -> 3"),
        ] {
            assert_eq!(
                derived_spell_rank_rows(&links, &BTreeSet::new())
                    .unwrap_err()
                    .to_string(),
                expected
            );
        }
    }

    #[test]
    fn derived_ranks_refuse_cycles() {
        for links in [
            vec![(1, 1)],
            vec![(1, 2), (2, 1)],
            vec![(1, 2), (2, 3), (3, 1)],
        ] {
            assert_eq!(
                derived_spell_rank_rows(&links, &BTreeSet::new())
                    .unwrap_err()
                    .to_string(),
                "client spell rank links contain a cycle"
            );
        }
    }

    #[test]
    fn derived_ranks_accept_255_ranks_and_refuse_256() {
        let mut links: Vec<_> = (1..255).map(|spell| (spell, spell + 1)).collect();
        let rows = derived_spell_rank_rows(&links, &BTreeSet::new()).unwrap();
        assert_eq!(rows.len(), 255);
        assert_eq!(
            rows.first().unwrap().text(),
            "spell_id=1,prev_spell=0,first_spell=1,rank=1,req_spell=0"
        );
        assert_eq!(
            rows.last().unwrap().text(),
            "spell_id=255,prev_spell=254,first_spell=1,rank=255,req_spell=0"
        );
        links.push((255, 256));
        assert_eq!(
            derived_spell_rank_rows(&links, &BTreeSet::new())
                .unwrap_err()
                .to_string(),
            "cyclic or oversized client spell family 1"
        );
    }

    fn fixture() -> WorldSource {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        crate::vmangos_spell::create_mod_tables(&connection);
        connection.execute_batch("CREATE TABLE spell_template (entry INTEGER,build INTEGER,effect1 INTEGER,effect2 INTEGER,effect3 INTEGER,effectApplyAuraName1 INTEGER,effectApplyAuraName2 INTEGER,effectApplyAuraName3 INTEGER,PRIMARY KEY(entry,build));
            INSERT INTO spell_template VALUES (10,5875,6,0,0,42,0,0),(20,5875,2,0,0,0,0,0),(30,5875,2,0,0,0,0,0),(40,5875,2,0,0,0,0,0);
            CREATE TABLE spell_chain (spell_id INTEGER,prev_spell INTEGER,first_spell INTEGER,rank INTEGER,req_spell INTEGER,build_min INTEGER,build_max INTEGER);
            INSERT INTO spell_chain VALUES (10,0,10,1,0,0,5875),(20,0,20,1,0,0,5000),(20,10,10,2,0,5001,5875);
            CREATE TABLE skill_line_ability (id INTEGER,build INTEGER,spell_id INTEGER,superseded_by_spell INTEGER,PRIMARY KEY(id,build));
            INSERT INTO skill_line_ability VALUES (1,5875,30,40),(1,6000,40,30),(6,5875,40,0);
            CREATE TABLE spell_learn_spell (entry INTEGER,SpellID INTEGER,Active INTEGER,build_min INTEGER,build_max INTEGER);
            INSERT INTO spell_learn_spell VALUES (10,20,0,0,5875);
            CREATE TABLE spell_proc_event (entry INTEGER,SchoolMask INTEGER,SpellFamilyName INTEGER,SpellFamilyMask0 INTEGER,SpellFamilyMask1 INTEGER,SpellFamilyMask2 INTEGER,procFlags INTEGER,procEx INTEGER,ppmRate REAL,CustomChance REAL,Cooldown INTEGER,build_min INTEGER,build_max INTEGER);
            INSERT INTO spell_proc_event VALUES (10,4,3,5,99,88,64,2,1.5,12.5,3500,0,5875);
            CREATE TABLE spell_proc_item_enchant (entry INTEGER PRIMARY KEY,ppmRate REAL);
            INSERT INTO spell_proc_item_enchant VALUES (20,1.6);
            CREATE TABLE spell_enchant_charges (entry INTEGER PRIMARY KEY,charges INTEGER);
            INSERT INTO spell_enchant_charges VALUES (20,40);
            CREATE TABLE spell_threat (entry INTEGER,threat REAL,multiplier REAL,inverse_effect_mask INTEGER,build_min INTEGER,build_max INTEGER,PRIMARY KEY(entry,build_min,build_max));
            INSERT INTO spell_threat VALUES (10,20.5,2.25,2,0,5875),(20,99.0,1.0,0,0,5000);
            CREATE TABLE spell_script_target (entry INTEGER,type INTEGER,targetEntry INTEGER,inverseEffectMask INTEGER,conditionId INTEGER,build_min INTEGER,build_max INTEGER,PRIMARY KEY(entry,type,targetEntry));
            INSERT INTO spell_script_target VALUES (30,1,11054,2,122,0,5875),(30,2,6172,1,0,0,5000),(30,3,0,4,0,5875,6000);
            CREATE TABLE spell_target_position (id INTEGER,target_map INTEGER,target_position_x REAL,target_position_y REAL,target_position_z REAL,target_orientation REAL,build_min INTEGER,build_max INTEGER,PRIMARY KEY(id,target_map));
            INSERT INTO spell_target_position VALUES (30,249,-52.5,-277.75,-92.75,1.75,0,5875),(40,1,1.0,2.0,3.0,0.0,0,5000);
            CREATE TABLE spell_area (spell INTEGER,area INTEGER,quest_start INTEGER,quest_start_active INTEGER,quest_end INTEGER,aura_spell INTEGER,racemask INTEGER,gender INTEGER,autocast INTEGER,PRIMARY KEY(spell,area,quest_start,quest_start_active,aura_spell,racemask,gender));
            INSERT INTO spell_area VALUES (20,3428,0,0,0,0,0,2,0),(30,139,0,0,0,10,0,2,1),(30,2057,0,0,0,10,0,2,1);
            CREATE TABLE spell_cone (entry INTEGER PRIMARY KEY,cone_degrees INTEGER);
            INSERT INTO spell_cone VALUES (20,-120);").unwrap();
        WorldSource::fixture(connection)
    }

    #[test]
    fn spell_areas_keep_mount_zones_and_alternative_aura_locations() {
        let source = fixture();
        crate::vmangos_profile::SourceProfile::load(true)
            .unwrap()
            .check_table(source.fixture_connection(), "spell_area")
            .unwrap();
        let plan = plan(&source).unwrap();
        assert_eq!(
            crate::load::loaded_text(&plan.loads, "game_spell_area"),
            [
                "id=1,spell_id=20,area_id=3428,aura_spell=0,autocast=false",
                "id=2,spell_id=30,area_id=139,aura_spell=10,autocast=true",
                "id=3,spell_id=30,area_id=2057,aura_spell=10,autocast=true",
            ]
        );
    }

    #[test]
    fn script_targets_keep_active_entries_and_inverse_masks() {
        let source = fixture();
        crate::vmangos_profile::SourceProfile::load(true)
            .unwrap()
            .check_table(source.fixture_connection(), "spell_script_target")
            .unwrap();
        let plan = plan(&source).unwrap();
        assert_eq!(
            crate::load::loaded_text(&plan.loads, "game_spell_script_target"),
            [
                "id=1,spell_id=30,target_type=1,target_entry=11054,inverse_effect_mask=2,condition_id=122",
                "id=2,spell_id=30,target_type=3,target_entry=0,inverse_effect_mask=4,condition_id=0",
            ]
        );
    }

    #[test]
    fn source_metadata_selects_builds_derives_missing_ranks_and_uses_the_active_proc_mask() {
        let plan = plan(&fixture()).unwrap();
        let rows = |table| crate::load::loaded_text(&plan.loads, table);
        let chains = rows("game_spell_chain");
        for chain in [
            "spell_id=20,prev_spell=10,first_spell=10,rank=2,req_spell=0",
            "spell_id=30,prev_spell=0,first_spell=30,rank=1,req_spell=0",
            "spell_id=40,prev_spell=30,first_spell=30,rank=2,req_spell=0",
        ] {
            assert!(chains.iter().any(|row| row == chain), "{chain}: {chains:?}");
        }
        assert_eq!(
            rows("game_spell_proc_event"),
            ["spell_id=10,proc_flags=64,proc_ex=2,school_mask=4,family_name=3,family_flags=5,ppm_rate=1.5,custom_chance=13,icd_ms=3500,effect_masks=true,mask_0=5,mask_1=99,mask_2=88"]
        );
        assert_eq!(
            rows("game_spell_learn"),
            ["id=1,parent_spell=10,learn_spell=20,inactive=true"]
        );
        assert_eq!(
            rows("game_spell_book_successor"),
            ["spell_id=30,successor_spell_id=40"]
        );
        assert_eq!(rows("game_enchant_proc_rate"), ["spell_id=20,ppm_rate=1.6"]);
        assert_eq!(
            rows("game_spell_enchant_charges"),
            ["spell_id=20,charges=40"]
        );
        assert_eq!(
            rows("game_spell_threat"),
            ["spell_id=10,threat=20,multiplier=2.25,inverse_effect_mask=2"]
        );
        assert_eq!(
            rows("game_spell_target_position"),
            ["spell_id=30,map_id=249,x=-52.5,y=-277.75,z=-92.75,orientation=1.75"]
        );
        assert_eq!(
            rows("game_spell_cone"),
            ["spell_id=20,cone_degrees=-120,turn_degrees=0"]
        );
    }

    #[test]
    fn inactive_links_remain_known_dependencies_without_a_book_grant() {
        let source = fixture();
        source
            .fixture_connection()
            .execute("INSERT INTO spell_learn_spell VALUES (10,30,1,0,5875)", [])
            .unwrap();
        let plan = plan(&source).unwrap();
        let rows = crate::load::loaded_text(&plan.loads, "game_spell_learn");
        assert!(rows
            .iter()
            .any(|r| r.ends_with("learn_spell=20,inactive=true")));
        assert!(rows
            .iter()
            .any(|r| r.ends_with("learn_spell=30,inactive=false")));
    }

    #[test]
    fn herb_gathering_and_seal_override_only_the_rank_chain() {
        let source = fixture();
        source
            .fixture_connection()
            .execute_batch(
                "INSERT INTO spell_template VALUES
                (2366,5875,2,0,0,0,0,0),(2368,5875,2,0,0,0,0,0),
                (20154,5875,2,0,0,0,0,0),(21084,5875,2,0,0,0,0,0);
             INSERT INTO skill_line_ability VALUES
                (3,5875,2366,0),(4,5875,2368,0),(5,5875,20154,21084),(7,5875,21084,0);",
            )
            .unwrap();
        let plan = plan(&source).unwrap();
        let rows = |table| crate::load::loaded_text(&plan.loads, table);
        let chains = rows("game_spell_chain");
        assert!(chains
            .iter()
            .any(|r| r == "spell_id=2368,prev_spell=2366,first_spell=2366,rank=2,req_spell=0"));
        assert!(!chains.iter().any(|r| r.starts_with("spell_id=21084,")));
        assert_eq!(
            rows("game_spell_book_successor"),
            [
                "spell_id=30,successor_spell_id=40",
                "spell_id=20154,successor_spell_id=21084",
            ]
        );
    }

    #[test]
    fn a_forward_target_without_an_ability_retires_the_spell_without_creating_ranks() {
        let source = fixture();
        source
            .fixture_connection()
            .execute("DELETE FROM skill_line_ability WHERE spell_id=40", [])
            .unwrap();
        let plan = plan(&source).unwrap();
        assert_eq!(
            crate::load::loaded_text(&plan.loads, "game_spell_book_successor"),
            ["spell_id=30,successor_spell_id=40"]
        );
        assert_eq!(
            crate::load::loaded_text(&plan.loads, "game_spell_chain").len(),
            2
        );
    }

    #[test]
    fn every_forward_link_is_a_book_successor_even_into_a_first_rank_or_out_of_a_chain() {
        let source = fixture();
        let connection = source.fixture_connection();
        connection
            .execute_batch(
                "INSERT INTO spell_template VALUES (50,5875,2,0,0,0,0,0),(60,5875,2,0,0,0,0,0);
                 INSERT INTO spell_chain VALUES (60,0,60,1,0,0,5875);
                 INSERT INTO skill_line_ability VALUES (3,5875,50,60),(4,5875,10,60),(5,5875,50,60);",
            )
            .unwrap();
        let plan = plan(&source).unwrap();
        let rows = |table| crate::load::loaded_text(&plan.loads, table);
        assert_eq!(
            rows("game_spell_book_successor"),
            [
                "spell_id=10,successor_spell_id=60",
                "spell_id=30,successor_spell_id=40",
                "spell_id=50,successor_spell_id=60",
            ],
            "Seal of Righteousness 20154 to 21084, a spell in a chain, and a repeated link"
        );
        let chains = rows("game_spell_chain");
        assert!(
            chains
                .iter()
                .any(|row| row == "spell_id=60,prev_spell=0,first_spell=60,rank=1,req_spell=0"),
            "a link into a first rank leaves its chain row alone: {chains:?}"
        );
        assert!(!chains.iter().any(|row| row.starts_with("spell_id=50,")));
    }

    #[test]
    fn a_spell_with_two_forward_spells_fails_the_import() {
        let source = fixture();
        source
            .fixture_connection()
            .execute("INSERT INTO skill_line_ability VALUES (2,5875,30,20)", [])
            .unwrap();
        let error = plan(&source).err().unwrap().to_string();
        assert_eq!(error, "skill_line_ability 30: more than one forward spell");
    }

    #[test]
    fn distinct_active_proc_masks_survive_in_slot_order() {
        let source = fixture();
        let connection = source.fixture_connection();
        connection
            .execute(
                "UPDATE spell_template SET effect2=6,effectApplyAuraName2=43 WHERE entry=10",
                [],
            )
            .unwrap();
        let plan = plan(&source).unwrap();
        let rows = crate::load::loaded_text(&plan.loads, "game_spell_proc_event");
        assert!(rows[0].ends_with("effect_masks=true,mask_0=5,mask_1=99,mask_2=88"));
    }

    #[test]
    fn absent_forward_spell_is_a_book_successor_but_never_a_rank() {
        let source = fixture();
        let connection = source.fixture_connection();
        connection
            .execute("INSERT INTO skill_line_ability VALUES (2,5875,40,999)", [])
            .unwrap();
        let plan = plan(&source).unwrap();
        assert!(
            crate::load::loaded_text(&plan.loads, "game_spell_book_successor")
                .iter()
                .any(|row| row == "spell_id=40,successor_spell_id=999")
        );
        assert!(!crate::load::loaded_text(&plan.loads, "game_spell_chain")
            .iter()
            .any(|row| row.contains("999")));
    }

    #[test]
    fn invalid_proc_numbers_fail_instead_of_dropping_the_overlay() {
        let source = fixture();
        let connection = source.fixture_connection();
        connection
            .execute("UPDATE spell_proc_event SET CustomChance='invalid'", [])
            .unwrap();
        let error = plan(&source).err().unwrap().to_string();
        assert!(error.contains("spell_proc_event.CustomChance"));
    }

    /// One load of every table the `spellmeta` family builds.
    pub(crate) fn sample_loads() -> Vec<TableLoad> {
        plan(&fixture()).unwrap().loads
    }
}
