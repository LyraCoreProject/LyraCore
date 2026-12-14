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

/// Item spells whose cast the Module refuses on the target their item names. Release Rageclaw
/// 10617's item must be used on Rageclaw's corpse, a hostile unit, and its dummy effect aims at an
/// ally, so `check_target_faction` refuses it.
const REFUSED_ITEM_CREDIT_SPELLS: [u32; 1] = [10617];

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
                if !REFUSED_ITEM_CREDIT_SPELLS.contains(&spell) {
                    spells.insert(spell);
                }
                break;
            }
        }
    }
    Ok(spells)
}

/// `credit_sources` and the quests whose event the Module meets without a script: a quest
/// complete spell that a taming rod's channel or an item's use casts, and Arathi Basin's Control
/// quests.
fn with_module_credit_quests(
    dump: &impl TableRows,
    credit_sources: &BTreeSet<u32>,
) -> Result<BTreeSet<u32>> {
    let mut credit_spells = item_use_spells(dump)?;
    credit_spells.extend(lyracore_importer::spell_overrides::taming_rod_credit_spells());
    let mut sources = credit_sources.clone();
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
    sources.insert(6544); // Torek reaches Splintertree.
                          // Triage awards credit after the fifteenth successful bandage.
    sources.insert(6622);
    sources.insert(6624);
    sources.insert(4245); // A-Me 01 reaches home at waypoint 37.
    sources.insert(1950); // Plucky gives the phrase through gossip.
    sources.insert(2742); // Rin'ji grants group credit on reaching the road.
    sources.extend([4261, 5203]); // Arei and Arko’narin in Felwood.
    sources.extend([4770, 4904]); // Pao’ka and Lakota grant group credit on arrival.
    sources.extend([8447, 8736]); // Keeper Remulos in Moonglade.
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

fn event_requirements(
    dump: &impl TableRows,
    entries: &HashSet<u64>,
    credit_sources: &BTreeSet<u32>,
) -> Result<(Vec<Row>, Vec<u32>)> {
    let explored = dump
        .rows("areatrigger_involvedrelation")?
        .iter()
        .map(|row| row.number::<u64>("quest"))
        .collect::<Result<HashSet<_>>>()?;
    let mut rows = Vec::new();
    let mut without_source = Vec::new();
    for row in dump.rows("quest_template")?.iter() {
        let entry = row.number::<u64>("entry")?;
        if entries.contains(&entry)
            && !explored.contains(&entry)
            && row.number::<u32>("SpecialFlags")? & 2 != 0
        {
            let entry: u32 = row.number("entry")?;
            // Preserve the two script-only quest gates; see conformance/unsupported-vmangos.md for 2608.
            if credit_sources.contains(&entry) || matches!(entry, 2460 | 2608) {
                let id = rows.len() + 1;
                rows.push(Row::new().with("id", id).with("quest_entry", entry));
            }
            if !credit_sources.contains(&entry) {
                without_source.push(entry);
            }
        }
    }
    Ok((rows, without_source))
}

struct Catalogue {
    quests: QuestEtl,
    item_templates: HashSet<u64>,
    goober_entries: HashSet<u64>,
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

fn catalogue(dump: &impl TableRows, args: &WorldImportArgs) -> Result<Catalogue> {
    let scope = catalogue_scope(args)?;
    let entries = catalogue_creatures(dump, args, &scope)?;
    let mut catalogue_go = collect_gameobject_spawns(dump, &scope)?;
    let mut local_go = collect_gameobject_spawns(dump, &args.scope)?;
    let local_creatures = placed_creatures(dump, &args.scope)?;
    // Belnistrasz summons the quest turn-in brazier. It has no static spawn.
    if entries.contains(&8516) {
        catalogue_go.used_go.insert(152097);
    }
    if local_creatures.contains(&8516) {
        local_go.used_go.insert(152097);
    }
    let item_templates = delivery_item_templates(dump)?;
    let quests = build_quests(
        dump,
        &entries,
        &catalogue_go.used_go,
        &catalogue_go.goober_entries,
        &item_templates,
        Some((&local_creatures, &local_go.used_go)),
    )?;
    Ok(Catalogue {
        quests,
        item_templates,
        goober_entries: catalogue_go.goober_entries,
    })
}

pub(super) fn event_requirement_rows(
    dump: &impl TableRows,
    args: &WorldImportArgs,
    credit_sources: &BTreeSet<u32>,
) -> Result<Vec<Row>> {
    let scope = catalogue_scope(args)?;
    let creatures = catalogue_creatures(dump, args, &scope)?;
    let gameobjects = collect_gameobject_spawns(dump, &scope)?.used_go;
    let mut entries = HashSet::new();
    for (table, owners) in [
        ("creature_questrelation", &creatures),
        ("creature_involvedrelation", &creatures),
        ("gameobject_questrelation", &gameobjects),
        ("gameobject_involvedrelation", &gameobjects),
    ] {
        entries.extend(
            super::quest_relations(dump, table, owners)?
                .into_iter()
                .map(|(_, quest)| quest),
        );
    }
    let credit_sources = with_module_credit_quests(dump, credit_sources)?;
    Ok(event_requirements(dump, &entries, &credit_sources)?.0)
}

/// The quests a giver placed in the import's own scope starts or ends, by the giver's kind.
struct Givers {
    creature: [HashSet<u64>; 2],
    gameobject: [HashSet<u64>; 2],
    object_scripts: HashSet<(ScriptTable, u32)>,
}

// The delayed compiler assumes a creature source. A GameObject may summon,
// respawn a named object or check for a creature. A final swap makes a
// nearby creature act, e.g. attack the player in The Legend of Stalvan. Reject the
// entire script if another step needs an acting unit, e.g. a cauldron TALK.
fn object_scripts(dump: &impl TableRows) -> Result<HashSet<(ScriptTable, u32)>> {
    let mut scripts = HashSet::new();
    let mut refused = HashSet::new();
    for (_, table, ..) in SCRIPT_EDGES {
        for row in dump
            .columns(
                table.source_table(),
                &["id", "command", "target_type", "data_flags"],
            )?
            .iter()
        {
            let key = (table, row.number("id")?);
            let command = row.number::<u32>("command")?;
            let target = row.number::<u32>("target_type")?;
            let flags = row.number::<u32>("data_flags")?;
            if matches!(
                (command, target, flags),
                (9 | 10 | 31, 0, 0) | (26, 10, 3) | (0 | 1 | 3 | 28, 10, 2)
            ) {
                scripts.insert(key);
            } else {
                refused.insert(key);
            }
        }
    }
    scripts.retain(|key| !refused.contains(key));
    Ok(scripts)
}

impl Givers {
    fn supports(&self, edge: usize, entry: u64, script: u32) -> bool {
        if self.gameobject[edge].contains(&entry) {
            // The same script row is used for both kinds of giver.
            self.object_scripts
                .contains(&(SCRIPT_EDGES[edge].1, script))
        } else {
            self.creature[edge].contains(&entry)
        }
    }

    fn read(dump: &impl TableRows, args: &WorldImportArgs) -> Result<Self> {
        let creatures = placed_creatures(dump, &args.scope)?;
        let gameobjects = collect_gameobject_spawns(dump, &args.scope)?.used_go;
        let quests = |table, owners| -> Result<HashSet<u64>> {
            Ok(super::quest_relations(dump, table, owners)?
                .into_iter()
                .map(|(_, quest)| quest)
                .collect())
        };
        Ok(Self {
            object_scripts: object_scripts(dump)?,
            creature: [
                quests("creature_questrelation", &creatures)?,
                quests("creature_involvedrelation", &creatures)?,
            ],
            gameobject: [
                quests("gameobject_questrelation", &gameobjects)?,
                quests("gameobject_involvedrelation", &gameobjects)?,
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
) -> Result<BTreeSet<(ScriptTable, u32)>> {
    script_roots_of(dump, &Givers::read(dump, args)?)
}

fn script_roots_of(dump: &impl TableRows, givers: &Givers) -> Result<BTreeSet<(ScriptTable, u32)>> {
    let mut roots = BTreeSet::new();
    for row in dump.rows("quest_template")?.iter() {
        let entry = row.number::<u64>("entry")?;
        for (edge, (column, table, ..)) in SCRIPT_EDGES.into_iter().enumerate() {
            let script = row.number::<u32>(column)?;
            if script != 0 && givers.supports(edge, entry, script) {
                roots.insert((table, script));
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
            if givers.supports(edge, entry, script)
                && creature_ai.scripts.contains(&(table, script))
            {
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
        item_templates,
        goober_entries,
    } = catalogue(dump, args)?;
    let (mail, _) = build_mail_loot(dump, &quests.reward_mail_template_ids)?;
    let template_count = quests.templates.len() as u64;
    let (creature_ai, _) = super::vmangos_creature_ai(dump, args)?;
    let credit_sources = with_module_credit_quests(dump, &creature_ai.quest_event_entries)?;
    let (_, without_source) = event_requirements(dump, &quests.entries, &credit_sources)?;
    let (scripts, script_findings) = script_rows(
        dump,
        &Givers::read(dump, args)?,
        &quests.entries,
        &creature_ai,
    )?;
    let manifest = serde_json::to_string_pretty(&findings(
        dump,
        &quests,
        &item_templates,
        &goober_entries,
        &without_source,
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
        add(
            "quests.flags",
            row.number::<u32>("QuestFlags")? != 0 || row.number::<u32>("SpecialFlags")? & !3 != 0,
        );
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
                target < 0 && count != 0 && !goobers.contains(&target.unsigned_abs()),
            );
        }
    }
    let mut findings = counts.into_iter().map(|(code, occurrences)| serde_json::json!({"code":code,"classification":"unsupported","occurrences":occurrences})).collect::<Vec<_>>();
    if !without_source.is_empty() {
        findings.push(serde_json::json!({
            "code": "quests.event-credit-without-source",
            "classification": "unsupported",
            "occurrences": without_source.len(),
            "source_ids": without_source,
        }));
    }
    findings.extend(loot_findings(dump, &["mail_loot_template"])?);
    Ok(
        serde_json::json!({"format_version":1,"source":"vmangos","family":"quests","patch":crate::source_selection::PATCH,"client_build":crate::source_selection::CLIENT_BUILD,"findings":findings}),
    )
}

#[cfg(test)]
#[path = "world_import_quests_tests.rs"]
pub(crate) mod tests;
