use std::collections::{BTreeMap, BTreeSet, HashSet};

use anyhow::Result;
use lyracore_shared::battleground::arathi;
use lyracore_shared::eventai::ScriptTable;

use crate::dump::{qt, TableRows};
use crate::load::{Row, TableLoad};
use crate::world_import_scope::{WorldImportProfile, WorldImportScope};

use super::{
    build_mail_loot, build_quests, collect_gameobject_spawns, loot_findings, quest_loads, DumpPlan,
    QuestEtl, WorldImportArgs,
};

pub(super) fn greeting_rows(
    dump: &(impl TableRows + ?Sized),
    (creatures, gameobjects): (&HashSet<u64>, &HashSet<u64>),
) -> Result<Vec<Row>> {
    let mut greetings = Vec::new();
    let columns = [
        "entry",
        "type",
        "content_default",
        "emote_delay",
        "emote_id",
    ];
    for row in dump.columns("quest_greeting", &columns)?.iter() {
        let entry = row.number::<u32>("entry")?;
        let gameobject = row.number::<u8>("type")? == 1;
        let givers = if gameobject { gameobjects } else { creatures };
        if givers.contains(&u64::from(entry)) {
            greetings.push(
                Row::new()
                    .with("id", lyracore_shared::quest::greeting_id(entry, gameobject))
                    .with("title", row.text("content_default")?)
                    .with("emote_delay", row.number::<u32>("emote_delay")?)
                    .with("emote", row.number::<u32>("emote_id")?),
            );
        }
    }
    Ok(greetings)
}

#[derive(Clone, Copy)]
struct QuestLink {
    disabled: bool,
    auto_complete: bool,
    prev: i64,
    next: i64,
    breadcrumb_for: u64,
}

/// Availability and links for every source quest, including those outside the catalogue.
pub(super) struct QuestLinks(BTreeMap<u64, QuestLink>);

impl QuestLinks {
    pub(super) fn read(rows: &[crate::world_source::Row]) -> Result<Self> {
        rows.iter()
            .map(|row| {
                let method = row.number::<u32>(qt::METHOD)?;
                Ok((
                    row.number("entry")?,
                    QuestLink {
                        disabled: method & 1 != 0,
                        auto_complete: method == 0,
                        prev: row.number(qt::PREV_QUEST_ID)?,
                        next: row.number(qt::NEXT_QUEST_ID)?,
                        breadcrumb_for: row.number(qt::BREADCRUMB_FOR_QUEST_ID)?,
                    },
                ))
            })
            .collect::<Result<_>>()
            .map(Self)
    }

    // ObjectMgr clears references to nonexistent quests. A real target needs its
    // own requirements even if none of its givers are in the selected catalogue.
    fn breadcrumb_for(&self, entry: u64) -> u64 {
        self.0
            .get(&entry)
            .map(|link| link.breadcrumb_for)
            .filter(|target| self.0.contains_key(target))
            .unwrap_or(0)
    }

    pub(super) fn selected(
        &self,
        givers: &HashSet<u64>,
        item_starts: &HashSet<u64>,
    ) -> HashSet<u64> {
        let mut selected = HashSet::new();
        for (&entry, link) in &self.0 {
            // An item can open a disabled quest's details even though it cannot be accepted.
            let roots = if link.disabled { item_starts } else { givers };
            if !roots.contains(&entry) {
                continue;
            }
            let mut quest = entry;
            while quest != 0 && selected.insert(quest) {
                quest = self.breadcrumb_for(quest);
            }
        }
        selected
    }

    pub(super) fn acceptance_row(&self, entry: u64, start_spell: u32) -> Option<Row> {
        let link = self.0.get(&entry)?;
        let breadcrumb_for = self.breadcrumb_for(entry);
        (link.disabled || link.auto_complete || start_spell != 0 || breadcrumb_for != 0).then(
            || {
                Row::new()
                    .with("quest_entry", entry)
                    .with("auto_complete", link.auto_complete)
                    .with("start_spell", start_spell)
                    .with("breadcrumb_for", breadcrumb_for)
                    .with("disabled", link.disabled)
            },
        )
    }

    // vmangos ObjectMgr::LoadQuests drops a PrevQuestId naming no quest or a breadcrumb.
    fn previous(&self, entry: u64) -> Option<i64> {
        let prev = self.0.get(&entry)?.prev;
        self.0
            .get(&prev.unsigned_abs())
            .filter(|target| prev != 0 && target.breadcrumb_for == 0)
            .map(|_| prev)
    }

    pub(super) fn rewarded_prerequisite(&self, entry: u64) -> u64 {
        self.previous(entry)
            .filter(|prev| *prev > 0)
            .map_or(0, i64::unsigned_abs)
    }

    /// `game_quest_prerequisite` rows: the `prevQuests` entries `prev_quest_id` does not hold.
    pub(super) fn prerequisite_rows(&self, imported: &HashSet<u64>) -> Vec<Row> {
        let mut lists: BTreeMap<u64, Vec<(u64, bool)>> = BTreeMap::new();
        for &entry in self.0.keys().filter(|entry| imported.contains(entry)) {
            if let Some(prev) = self.previous(entry).filter(|prev| *prev < 0) {
                lists
                    .entry(entry)
                    .or_default()
                    .push((prev.unsigned_abs(), true));
            }
        }
        for (&source, link) in &self.0 {
            let target = link.next.unsigned_abs();
            if link.next == 0 || !imported.contains(&target) {
                continue;
            }
            let predecessor = (source, link.next < 0);
            let list = lists.entry(target).or_default();
            if !list.contains(&predecessor)
                && predecessor != (self.rewarded_prerequisite(target), false)
            {
                list.push(predecessor);
            }
        }
        lists
            .into_iter()
            .flat_map(|(quest, list)| {
                list.into_iter()
                    .map(move |(prev, must_be_active)| (quest, prev, must_be_active))
            })
            .enumerate()
            .map(|(index, (quest, prev, must_be_active))| {
                Row::new()
                    .with("id", index + 1)
                    .with("quest_entry", quest)
                    .with("prev_quest_entry", prev)
                    .with("must_be_active", must_be_active)
            })
            .collect()
    }
}

fn placed_creatures(dump: &impl TableRows, scope: &WorldImportScope) -> Result<HashSet<u64>> {
    let mut entries = HashSet::new();
    for row in dump.rows("creature")?.iter() {
        if row.number::<u32>("spawn_flags")? & 2 != 0 {
            continue;
        }
        if !scope.contains(
            row.number("map")?,
            row.number("position_x")?,
            row.number("position_y")?,
            row.number("position_z")?,
        ) {
            continue;
        }
        entries.extend(
            crate::creature_population::vmangos_entry_choices(row)?
                .into_iter()
                .map(u64::from),
        );
    }
    Ok(entries)
}

// vmangos SPELL_EFFECT_QUEST_COMPLETE.
const QUEST_COMPLETE_EFFECT: u32 = 16;

/// The spell each item's use casts: its first on-use slot, as the Module picks it.
fn item_use_spells(dump: &impl TableRows) -> Result<BTreeSet<u32>> {
    let columns: Vec<String> = (1..=5)
        .flat_map(|slot| [format!("spellid_{slot}"), format!("spelltrigger_{slot}")])
        .collect();
    let columns: Vec<&str> = columns.iter().map(String::as_str).collect();
    let mut spells = BTreeSet::new();
    for row in dump.columns("item_template", &columns)?.iter() {
        for slot in 1..=5 {
            let spell: u32 = row.number(&format!("spellid_{slot}"))?;
            if spell != 0 && row.number::<u32>(&format!("spelltrigger_{slot}"))? == 0 {
                spells.insert(spell);
                // Uther's and Grom's Tribute select a child spell by the user's race.
                match spell {
                    24194 => spells.extend(24105..=24108),
                    24195 => spells.extend(24101..=24104),
                    _ => {}
                }
                break;
            }
        }
    }
    Ok(spells)
}

/// Add native event handlers and quest-complete spells to the script credit census.
fn with_module_credit_quests(
    dump: &impl TableRows,
    credit_sources: &BTreeSet<u32>,
) -> Result<BTreeSet<u32>> {
    let mut credit_spells = item_use_spells(dump)?;
    credit_spells.extend(lyracore_importer::spell_overrides::taming_rod_credit_spells());
    // Alterac Valley's general kill and the wild trap in Omen's Moonlight.
    credit_spells.extend([23658, 26394]);
    let mut sources = credit_sources.clone();
    // Named area triggers, including the six orphan visits.
    sources.extend([273, 910, 911, 1265, 1479, 1558, 1687, 1800]);
    sources.extend([1560, 2845]); // Tooga and Shay reach their destinations.
    sources.extend([5821, 5943]); // Both legs of the Gizelton caravan.
    sources.insert(6403); // Windsor's Stormwind scene.
    sources.extend(arathi::FOUR_BASES_QUESTS);
    sources.extend(arathi::FIVE_BASES_QUESTS);
    sources.insert(309); // Miran delivers the shipment.
    sources.extend([660, 665, 667]); // Kinelory, Professor Phizzlethorpe and Shakes O'Breen.
    sources.insert(435); // Erland grants group credit at waypoint 13.
    sources.extend([863, 898]); // Wizzlecrank and Gilthares award escort credit.
    sources.insert(1090); // Piznik's defense.
    sources.extend([1144, 3525]); // Razorfen escorts Willix and Belnistrasz.
    sources.extend([1222, 1270]); // Stinky’s Escape, both factions.
    sources.insert(4121); // Grark’s execution at the end of the escort.
    sources.insert(2904); // Kernobee reaches the Clockwerk Run exit.
    sources.extend([731, 945, 976, 994, 995, 1249, 1393, 1440, 1651, 6482]); // Native escort waypoint and surrender credit.
    sources.extend([1447, 1640]); // Dashel and Bartleby yield to their challengers.
    sources.extend([5321, 6132]); // Kerlonian and Melizza.
    sources.insert(4322); // Marshal Reginald Windsor reaches waypoint 32.
    sources.insert(6544); // Torek reaches Splintertree.
    sources.extend([6622, 6624]); // Triage awards credit after fifteen bandages.
    sources.insert(4245); // A-Me 01 reaches home at waypoint 37.
    sources.insert(1950); // Plucky gives the phrase through gossip.
    sources.insert(2742); // Rin'ji grants group credit on reaching the road.
    sources.extend([4261, 5203]); // Arei and Arko’narin in Felwood.
    sources.extend([4770, 4904]); // Pao’ka and Lakota grant group credit on arrival.
    sources.extend([8447, 8736]); // Keeper Remulos in Moonglade.
    sources.insert(8519); // Anachronos recovers the second scepter fragment.
    sources.insert(7046); // Celebras completes the ritual after the tome is read.
    sources.insert(2936); // go_table_theka grants event credit at the Tablet of Theka.
    let columns = [
        "entry",
        "effect1",
        "effect2",
        "effect3",
        "effectMiscValue1",
        "effectMiscValue2",
        "effectMiscValue3",
    ];
    for row in dump.columns("spell_template", &columns)?.iter() {
        if !credit_spells.contains(&row.number::<u32>("entry")?) {
            continue;
        }
        for slot in 1..=3 {
            if row.number::<u32>(&format!("effect{slot}"))? == QUEST_COMPLETE_EFFECT {
                let quest = row.number::<i64>(&format!("effectMiscValue{slot}"))?;
                if let Ok(quest @ 1..) = u32::try_from(quest) {
                    sources.insert(quest);
                }
            }
        }
    }
    Ok(sources)
}

/// The quests whose reward spell can keep something back when its cast is accepted, which the Module
/// takes for the delivery (`module/src/quest/reward_spell.rs`). What a Character keeps must not fly
/// to it, must not come from a spell that this one casts, and an Item must not share the spell with
/// anything else, because it goes by mail instead of the cast when the bags are full. A script of the
/// spell runs later, so any script counts. What the Module does itself for a dummy is not seen here.
fn rewards_that_pay_late(dump: &impl TableRows, entries: &HashSet<u64>) -> Result<Vec<u32>> {
    const CREATE_ITEM: u32 = 24;
    const LEARN_SPELL: u32 = 36;
    const LEARN_PET_SPELL: u32 = 57;
    // With a skill step, honor, reputation and a skill.
    const KEPT: [u32; 8] = [
        QUEST_COMPLETE_EFFECT,
        CREATE_ITEM,
        LEARN_SPELL,
        44,
        45,
        LEARN_PET_SPELL,
        103,
        118,
    ];
    struct Reward {
        flies: bool,
        scripted: bool,
        effects: Vec<u32>,
        casts: Vec<u32>,
    }
    impl Reward {
        fn gives_to_keep(&self) -> bool {
            self.effects.iter().any(|effect| KEPT.contains(effect))
        }
    }
    let columns = [
        "entry",
        "speed",
        "effect1",
        "effect2",
        "effect3",
        "effectTriggerSpell1",
        "effectTriggerSpell2",
        "effectTriggerSpell3",
    ];
    let scripted = dump
        .columns("spell_scripts", &["id"])?
        .iter()
        .map(|row| row.number::<u32>("id"))
        .collect::<Result<HashSet<_>>>()?;
    let mut spells = BTreeMap::new();
    for row in dump.columns("spell_template", &columns)?.iter() {
        let id: u32 = row.number("entry")?;
        let mut spell = Reward {
            flies: row.number::<f32>("speed")? != 0.0,
            scripted: scripted.contains(&id),
            effects: Vec::new(),
            casts: Vec::new(),
        };
        for slot in 1..=3 {
            let effect: u32 = row.number(&format!("effect{slot}"))?;
            let other: u32 = row.number(&format!("effectTriggerSpell{slot}"))?;
            if effect != 0 {
                spell.effects.push(effect);
            }
            if other != 0 && !matches!(effect, 0 | LEARN_SPELL | LEARN_PET_SPELL) {
                spell.casts.push(other);
            }
        }
        spells.insert(id, spell);
    }
    let pays_late = |id: u32| {
        let Some(spell) = spells.get(&id) else {
            return false;
        };
        let creates_more_than_items = spell.effects.contains(&CREATE_ITEM)
            && spell.effects.iter().any(|&effect| effect != CREATE_ITEM);
        if spell.scripted || creates_more_than_items || (spell.flies && spell.gives_to_keep()) {
            return true;
        }
        let (mut casts, mut seen) = (spell.casts.clone(), BTreeSet::from([id]));
        while let Some(child) = casts.pop() {
            if let Some(child) = spells.get(&child).filter(|_| seen.insert(child)) {
                if child.scripted || child.gives_to_keep() {
                    return true;
                }
                casts.extend(&child.casts);
            }
        }
        false
    };
    let mut quests = Vec::new();
    for row in dump
        .columns(
            "quest_template",
            &["entry", qt::REW_SPELL, qt::REW_SPELL_CAST],
        )?
        .iter()
    {
        let (shown, cast): (u32, u32) =
            (row.number(qt::REW_SPELL)?, row.number(qt::REW_SPELL_CAST)?);
        if entries.contains(&row.number("entry")?)
            && pays_late(if cast == 0 { shown } else { cast })
        {
            quests.push(row.number("entry")?);
        }
    }
    quests.sort_unstable();
    Ok(quests)
}

// Player::CanCompleteQuest checks the event bit even if the grant source
// is missing. Exploration objectives have a separate area-trigger gate.
fn event_quests(dump: &impl TableRows, entries: &HashSet<u64>) -> Result<Vec<u32>> {
    let explored = dump
        .rows("areatrigger_involvedrelation")?
        .iter()
        .map(|row| row.number::<u64>("quest"))
        .collect::<Result<HashSet<_>>>()?;
    let mut quests = Vec::new();
    for row in dump.rows("quest_template")?.iter() {
        let entry = row.number::<u64>("entry")?;
        if entries.contains(&entry)
            && !explored.contains(&entry)
            && row.number::<u32>("SpecialFlags")? & 2 != 0
        {
            quests.push(row.number("entry")?);
        }
    }
    Ok(quests)
}

fn event_requirements(quests: &[u32]) -> Vec<Row> {
    quests
        .iter()
        .enumerate()
        .map(|(index, &entry)| Row::new().with("id", index + 1).with("quest_entry", entry))
        .collect()
}

struct Catalogue {
    quests: QuestEtl,
    givers: Givers,
    item_templates: HashSet<u64>,
    goober_entries: HashSet<u64>,
}

fn full_world(args: &WorldImportArgs) -> bool {
    args.world_profile
        .is_some_and(|profile| profile.name() == "full-world")
}

fn catalogue_scope(args: &WorldImportArgs) -> Result<WorldImportScope> {
    let mut scope = match args.world_profile {
        Some(profile) => WorldImportScope::quest_catalogue(profile)?,
        None => args.scope.clone(),
    };
    scope.extend_forced_creatures(&args.include_creatures);
    Ok(scope)
}

fn catalogue_creatures(
    dump: &impl TableRows,
    args: &WorldImportArgs,
    scope: &WorldImportScope,
) -> Result<HashSet<u64>> {
    let mut entries = if args
        .world_profile
        .is_some_and(WorldImportProfile::imports_all_templates)
    {
        dump.columns("creature_template", &["entry"])?
            .iter()
            .map(|row| row.number("entry"))
            .collect::<Result<_>>()?
    } else {
        placed_creatures(dump, scope)?
    };
    entries.extend(scope.forced_creature_entries.iter().copied());
    Ok(entries)
}

// ObjectMgr::LoadQuests only clears a delivery count when the item prototype is
// missing. The items family imports every selected template. Local loot and
// vendor lists omit e.g. crafted items and rewards from previous quests.
fn delivery_item_templates(dump: &impl TableRows) -> Result<HashSet<u64>> {
    dump.columns("item_template", &["entry"])?
        .iter()
        .map(|row| row.number("entry"))
        .collect()
}

/// A script can create a giver without any placement. Full profiles share
/// the script catalogue, including summons made on another partition.
fn include_summoned_givers(
    dump: &impl TableRows,
    args: &WorldImportArgs,
    creatures: &mut HashSet<u64>,
    objects: &mut HashSet<u64>,
) -> Result<()> {
    // ObjectMgr::LoadQuestRelationsHelper binds templates, not placements.
    // Full World includes runtime transformations and native script summons
    // that cannot be inferred from the placement and command tables.
    if full_world(args) {
        let templates = |table| -> Result<HashSet<u64>> {
            dump.columns(table, &["entry"])?
                .iter()
                .map(|row| row.number("entry"))
                .collect()
        };
        creatures.extend(templates("creature_template")?);
        objects.extend(templates("gameobject_template")?);
        return Ok(());
    }
    if args
        .world_profile
        .is_some_and(WorldImportProfile::imports_all_templates)
    {
        for table in ScriptTable::ALL
            .map(ScriptTable::source_table)
            .into_iter()
            .chain(["creature_ai_scripts"])
        {
            for row in dump.columns(table, &["command", "datalong"])?.iter() {
                match row.number::<u32>("command")? {
                    10 => {
                        creatures.insert(row.number("datalong")?);
                    }
                    76 => {
                        objects.insert(row.number("datalong")?);
                    }
                    _ => {}
                }
            }
        }
    }
    // Belnistrasz creates the turn-in brazier in his native escort.
    if creatures.contains(&8516) {
        objects.insert(152097);
    }
    Ok(())
}

fn local_givers(
    dump: &impl TableRows,
    args: &WorldImportArgs,
) -> Result<(HashSet<u64>, HashSet<u64>)> {
    let mut creatures = placed_creatures(dump, &args.scope)?;
    let mut objects = collect_gameobject_spawns(dump, &args.scope)?.used_go;
    include_summoned_givers(dump, args, &mut creatures, &mut objects)?;
    Ok((creatures, objects))
}

fn catalogue(dump: &impl TableRows, args: &WorldImportArgs) -> Result<Catalogue> {
    let scope = catalogue_scope(args)?;
    let mut entries = catalogue_creatures(dump, args, &scope)?;
    let mut catalogue_go = collect_gameobject_spawns(dump, &scope)?;
    include_summoned_givers(dump, args, &mut entries, &mut catalogue_go.used_go)?;
    let (local_creatures, local_go) = local_givers(dump, args)?;
    let item_templates = delivery_item_templates(dump)?;
    let quests = build_quests(
        dump,
        &entries,
        &catalogue_go.used_go,
        &catalogue_go.goober_entries,
        &item_templates,
        full_world(args),
        Some((&local_creatures, &local_go)),
    )?;
    Ok(Catalogue {
        quests,
        givers: Givers::from_owners(dump, &local_creatures, &local_go)?,
        item_templates,
        goober_entries: catalogue_go.goober_entries,
    })
}

pub(super) fn event_requirement_rows(
    dump: &impl TableRows,
    args: &WorldImportArgs,
) -> Result<Vec<Row>> {
    if full_world(args) {
        let entries = dump
            .columns("quest_template", &["entry"])?
            .iter()
            .map(|row| row.number("entry"))
            .collect::<Result<HashSet<u64>>>()?;
        return Ok(event_requirements(&event_quests(dump, &entries)?));
    }
    let scope = catalogue_scope(args)?;
    let mut creatures = catalogue_creatures(dump, args, &scope)?;
    let mut gameobjects = collect_gameobject_spawns(dump, &scope)?.used_go;
    include_summoned_givers(dump, args, &mut creatures, &mut gameobjects)?;
    let givers = Givers::from_owners(dump, &creatures, &gameobjects)?;
    let entries = givers
        .creature
        .into_iter()
        .chain(givers.gameobject)
        .flatten()
        .collect();
    Ok(event_requirements(&event_quests(dump, &entries)?))
}

/// Quests started or ended by placed and summoned givers.
struct Givers {
    creature: [HashSet<u64>; 2],
    gameobject: [HashSet<u64>; 2],
}

impl Givers {
    fn supports(&self, edge: usize, entry: u64) -> bool {
        self.gameobject[edge].contains(&entry) || self.creature[edge].contains(&entry)
    }

    fn read(dump: &impl TableRows, args: &WorldImportArgs) -> Result<Self> {
        let (creatures, gameobjects) = local_givers(dump, args)?;
        Self::from_owners(dump, &creatures, &gameobjects)
    }

    fn from_owners(
        dump: &impl TableRows,
        creatures: &HashSet<u64>,
        gameobjects: &HashSet<u64>,
    ) -> Result<Self> {
        let quests = |table, owners| -> Result<HashSet<u64>> {
            Ok(super::quest_relations(dump, table, owners)?
                .into_iter()
                .map(|(_, quest)| quest)
                .collect())
        };
        Ok(Self {
            creature: [
                quests("creature_questrelation", creatures)?,
                quests("creature_involvedrelation", creatures)?,
            ],
            gameobject: [
                quests("gameobject_questrelation", gameobjects)?,
                quests("gameobject_involvedrelation", gameobjects)?,
            ],
        })
    }
}

// Source column, script table, and the manifest codes for a script not kept and a GameObject giver.
const SCRIPT_EDGES: [(&str, ScriptTable, &str, &str); 2] = [
    (
        "StartScript",
        ScriptTable::QuestStart,
        "quests.start-script",
        "quests.start-script-gameobject-giver",
    ),
    (
        "CompleteScript",
        ScriptTable::QuestEnd,
        "quests.complete-script",
        "quests.complete-script-gameobject-giver",
    ),
];

/// The scripts a creature or GameObject giver starts, as vmangos `Player::AddQuest` and `Player::RewardQuest` do.
pub(super) fn script_roots(
    dump: &impl TableRows,
    args: &WorldImportArgs,
) -> Result<crate::eventai::vmangos::QuestScripts> {
    script_roots_of(dump, &Givers::read(dump, args)?)
}

fn script_roots_of(
    dump: &impl TableRows,
    givers: &Givers,
) -> Result<crate::eventai::vmangos::QuestScripts> {
    let mut roots = crate::eventai::vmangos::QuestScripts::default();
    for row in dump.rows("quest_template")?.iter() {
        let entry = row.number::<u64>("entry")?;
        for (edge, (column, table, ..)) in SCRIPT_EDGES.into_iter().enumerate() {
            let script = row.number::<u32>(column)?;
            if script == 0 {
                continue;
            }
            if givers.creature[edge].contains(&entry) {
                roots.creature.insert((table, script));
            }
            if givers.gameobject[edge].contains(&entry) {
                roots.gameobject.insert((table, script));
            }
        }
    }
    Ok(roots)
}

/// The `game_quest_script` rows and the count of quests under each `SCRIPT_EDGES` finding code.
fn script_rows(
    dump: &impl TableRows,
    givers: &Givers,
    quests: &HashSet<u64>,
    creature_ai: &crate::eventai::EventAiPlan,
) -> Result<(Vec<Row>, BTreeMap<&'static str, usize>)> {
    let mut rows = Vec::new();
    let mut findings = BTreeMap::new();
    for row in dump.rows("quest_template")?.iter() {
        let entry = row.number::<u64>("entry")?;
        if !quests.contains(&entry) {
            continue;
        }
        let quest: u32 = row.number("entry")?;
        let mut kept = [0u32; 2];
        for (edge, (column, table, not_kept, gameobject_giver)) in
            SCRIPT_EDGES.into_iter().enumerate()
        {
            let script = row.number::<u32>(column)?;
            if script == 0 {
                continue;
            }
            if givers.supports(edge, entry) && creature_ai.scripts.contains(&(table, script)) {
                kept[edge] = script;
            } else {
                *findings.entry(not_kept).or_default() += 1;
                if givers.gameobject[edge].contains(&entry) {
                    *findings.entry(gameobject_giver).or_default() += 1;
                }
            }
        }
        if kept != [0, 0] {
            rows.push(
                Row::new()
                    .with("quest_entry", entry)
                    .with("start_script", kept[0])
                    .with("complete_script", kept[1])
                    .with(
                        "start_script_credits",
                        creature_ai.script_credit.contains(&(
                            ScriptTable::QuestStart,
                            kept[0],
                            quest,
                        )),
                    ),
            );
        }
    }
    Ok((rows, findings))
}

pub(super) fn plan(dump: &impl TableRows, args: &WorldImportArgs) -> Result<DumpPlan> {
    let Catalogue {
        quests,
        givers,
        item_templates,
        goober_entries,
    } = catalogue(dump, args)?;
    let (mail, _) = build_mail_loot(dump, &quests.reward_mail_template_ids)?;
    let template_count = quests.templates.len() as u64;
    let (creature_ai, _) = super::vmangos_creature_ai(dump, args)?;
    let credit_sources = with_module_credit_quests(dump, &creature_ai.quest_event_entries)?;
    let mut without_source = event_quests(dump, &quests.entries)?;
    without_source.retain(|entry| !credit_sources.contains(entry));
    let pays_late = rewards_that_pay_late(dump, &quests.entries)?;
    let (scripts, script_findings) = script_rows(dump, &givers, &quests.entries, &creature_ai)?;
    let manifest = serde_json::to_string_pretty(&findings(
        dump,
        &quests,
        &item_templates,
        &goober_entries,
        &without_source,
        &pays_late,
        script_findings,
    )?)?;
    let mut loads = quest_loads(quests, mail);
    loads.push(TableLoad::new(
        lyracore_package_delta::QUEST_FAMILY,
        "game_quest_script",
        scripts,
    ));
    Ok(DumpPlan {
        loads,
        stamps: vec![(lyracore_package_delta::QUEST_FAMILY, template_count)],
        world_source_manifest: Some(manifest),
        ..Default::default()
    })
}

fn findings(
    dump: &impl TableRows,
    quests: &QuestEtl,
    item_templates: &HashSet<u64>,
    goobers: &HashSet<u64>,
    without_source: &[u32],
    pays_late: &[u32],
    mut counts: BTreeMap<&'static str, usize>,
) -> Result<serde_json::Value> {
    let mut add = |code, present| {
        if present {
            *counts.entry(code).or_default() += 1;
        }
    };
    let mut conditions = None;
    for row in dump.rows("quest_template")?.iter() {
        if !quests.entries.contains(&row.number("entry")?) {
            continue;
        }
        // A quest whose condition the Module can never answer is never offered.
        let condition = row.number::<u32>("RequiredCondition")?;
        if condition != 0 {
            let conditions = match &mut conditions {
                Some(conditions) => conditions,
                unread @ None => unread.insert(crate::conditions::read(dump)?),
            };
            add(
                "quests.condition",
                crate::conditions::unavailable(condition, conditions).is_some(),
            );
        }
        add("quests.flags", row.number::<u32>("SpecialFlags")? & !3 != 0);
        for slot in 1..=4 {
            let item = row.number::<u64>(&format!("ReqItemId{slot}"))?;
            let count = row.number::<u32>(&format!("ReqItemCount{slot}"))?;
            add(
                "quests.unavailable-collect-objective",
                item != 0 && count != 0 && !item_templates.contains(&item),
            );
            let target = row.number::<i64>(&format!("ReqCreatureOrGOId{slot}"))?;
            let count = row.number::<u32>(&format!("ReqCreatureOrGOCount{slot}"))?;
            add(
                "quests.non-goober-objective",
                target < 0
                    && count != 0
                    && row.number::<u32>(&format!("ReqSpellCast{slot}"))? == 0
                    && !goobers.contains(&target.unsigned_abs()),
            );
        }
    }
    let mut findings = counts.into_iter().map(|(code, occurrences)| serde_json::json!({"code":code,"classification":"unsupported","occurrences":occurrences})).collect::<Vec<_>>();
    for (code, quests) in [
        ("quests.event-credit-without-source", without_source),
        ("quests.reward-spell-pays-late", pays_late),
    ] {
        if !quests.is_empty() {
            findings.push(serde_json::json!({
                "code": code,
                "classification": "unsupported",
                "occurrences": quests.len(),
                "source_ids": quests,
            }));
        }
    }
    findings.extend(loot_findings(dump, &["mail_loot_template"])?);
    Ok(
        serde_json::json!({"format_version":1,"source":"vmangos","family":"quests","patch":crate::source_selection::PATCH,"client_build":crate::source_selection::CLIENT_BUILD,"findings":findings}),
    )
}

#[cfg(test)]
#[path = "world_import_quests_tests.rs"]
pub(crate) mod tests;
