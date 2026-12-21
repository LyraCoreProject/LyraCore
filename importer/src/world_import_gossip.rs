use std::collections::{BTreeMap, BTreeSet};

use lyracore_shared::condition::flag;
use lyracore_shared::constants::{gossip_condition, gossip_option, localized_text};
use lyracore_shared::eventai::{gossip_script_scope, ScriptTable};

use super::*;
use crate::load::Row as NamedRow;
use crate::world_source::Row;

const DEFAULT_GREETING: u64 = 0x00ff_ffff;

type Findings = BTreeMap<&'static str, BTreeSet<String>>;
struct OptionRow {
    npc_flags: u32,
    /// The option's own columns, from `icon` to `cond_value_2`.
    fields: NamedRow,
    script: u32,
    point: u32,
    coded: bool,
    label_key: u64,
    male_label: String,
    female_label: String,
}

/// Include replacement menus before following submenu links, so their scripts compile too.
fn creature_menus(
    dump: &impl TableRows,
    entries: &std::collections::HashSet<u64>,
) -> Result<BTreeSet<u64>> {
    let mut menus = BTreeSet::from([0]);
    for creature in dump
        .columns("creature_template", &["entry", "gossip_menu_id"])?
        .iter()
    {
        let entry = creature.number::<u32>("entry")?;
        if entries.contains(&u64::from(entry)) {
            if entry == 16226 {
                menus.insert(7168);
            }
            // The fourth Fanglord switches the Disciple from 201 to 202.
            if entry == 3678 {
                menus.insert(202);
            }
            if let Some(pair) = lyracore_shared::gossip::amorous_menus(entry) {
                menus.extend(pair.map(u64::from));
            }
            menus.insert(creature.number::<u64>("gossip_menu_id")?);
        }
    }
    // Command 84 can assign a menu to a creature that never names it in its template.
    for table in std::iter::once("creature_ai_scripts")
        .chain(ScriptTable::ALL.map(ScriptTable::source_table))
    {
        for row in dump.columns(table, &["command", "datalong"])?.iter() {
            if row.number::<u32>("command")? == 84 {
                menus.insert(row.number::<u64>("datalong")?);
            }
        }
    }
    follow_links(dump, menus, false)
}

fn object_menus(dump: &impl TableRows) -> Result<BTreeSet<u64>> {
    let mut roots = BTreeSet::new();
    for row in dump.rows("gameobject_template")?.iter() {
        match row.number::<u8>("type")? {
            GO_QUESTGIVER => {
                roots.insert(row.number("data3")?);
            }
            GO_GOOBER if row.has_column("data19") && row.number::<i64>("data7")? <= 0 => {
                let menu = row.number::<u64>("data19")?;
                if menu != 0 {
                    roots.insert(menu);
                }
            }
            _ => {}
        }
    }
    follow_links(dump, roots, true)
}

fn follow_links(
    dump: &impl TableRows,
    mut menus: BTreeSet<u64>,
    object: bool,
) -> Result<BTreeSet<u64>> {
    if menus.is_empty() {
        return Ok(menus);
    }
    let mut submenus: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    for option in dump.rows("gossip_menu_option")?.iter() {
        let links = submenus.entry(option.number("menu_id")?).or_default();
        // Vendor actions use this column for an inventory mask.
        if option.number::<u32>("option_id")? != gossip_option::GOSSIP
            || (!object && option.number::<u32>("npc_option_npcflag")? == 0)
        {
            continue;
        }
        let submenu = option.number::<i64>("action_menu_id")?;
        if submenu > 0 {
            links.insert(submenu as u64);
        }
    }
    if object && menus.iter().any(|menu| !submenus.contains_key(menu)) {
        menus.insert(0);
    }
    let mut pending: Vec<u64> = menus.iter().copied().collect();
    while let Some(menu) = pending.pop() {
        for &submenu in submenus.get(&menu).into_iter().flatten() {
            if menus.insert(submenu) {
                pending.push(submenu);
            }
        }
    }
    Ok(menus)
}

/// GameObject greetings start from the object. Clicks start from the Character.
pub(super) fn script_roots(
    dump: &impl TableRows,
    entries: &std::collections::HashSet<u64>,
) -> Result<eventai::vmangos::GossipScripts> {
    let creatures = creature_menus(dump, entries)?;
    let objects = object_menus(dump)?;
    let mut scripts = eventai::vmangos::GossipScripts::default();
    for option in dump.rows("gossip_menu_option")?.iter() {
        let script = option.number::<u32>("action_script_id")?;
        let action = option.number::<u32>("option_id")?;
        if script == 0 || action == gossip_option::QUESTGIVER {
            continue;
        }
        let menu = option.number::<u64>("menu_id")?;
        if creatures.contains(&menu) && option.number::<u32>("npc_option_npcflag")? != 0 {
            scripts.creature.insert(script);
        }
        if objects.contains(&menu) && action == gossip_option::GOSSIP {
            scripts.object_options.insert(script);
        }
    }
    for greeting in dump.rows("gossip_menu")?.iter() {
        let script = greeting.number::<u32>("script_id")?;
        let menu = greeting.number::<u64>("entry")?;
        if script != 0 && creatures.contains(&menu) {
            scripts.creature.insert(script);
        }
        if script != 0 && menu != 0 && objects.contains(&menu) {
            scripts.object_greetings.insert(script);
        }
    }
    Ok(scripts)
}

#[derive(Default)]
struct ScriptRows(Vec<crate::load::Row>);

impl ScriptRows {
    fn push(&mut self, scope: u8, owner: u64, text_id: u64, script: u32) {
        self.0.push(
            crate::load::Row::new()
                .with("id", self.0.len() + 1)
                .with("scope", scope)
                .with("owner", owner)
                .with("text_id", text_id)
                .with("script_id", script),
        );
    }
}

/// The rows that name an option or a greeting beside its own row.
#[derive(Default)]
struct SideRows {
    scripts: ScriptRows,
    details: Vec<NamedRow>,
}

impl SideRows {
    fn push_option(
        &mut self,
        options: &mut Vec<NamedRow>,
        scope: u8,
        (owner_column, owner): (&'static str, u64),
        index: usize,
        option: &OptionRow,
    ) {
        let row_id = options.len() as u64 + 1;
        options.push(
            NamedRow::new()
                .with("row_id", row_id)
                .with(owner_column, owner)
                .with("option_index", index)
                .and(&option.fields),
        );
        if option.script != 0 {
            self.scripts.push(scope, row_id, 0, option.script);
        }
        let profile = scope == gossip_script_scope::PROFILE_OPTION;
        let id = self.details.len() + 1;
        self.details.push(
            NamedRow::new()
                .with("id", id)
                .with("scope", scope)
                .with("owner", row_id)
                .with("poi_id", option.point)
                .with("male_text", option.male_label.as_str())
                .with("female_text", option.female_label.as_str())
                .with("npc_flags", if profile { option.npc_flags } else { 0 })
                .with("coded", option.coded)
                .with("label_key", option.label_key),
        );
    }
}

type Broadcast = BTreeMap<u64, (String, String, [u32; 8])>;

fn finding(findings: &mut Findings, code: &'static str, key: impl ToString) {
    findings.entry(code).or_default().insert(key.to_string());
}

// HandleNpcTextQueryOpcode sends language and three timed emotes. Chat type
// and sound belong to spoken broadcasts and have no NPC text packet fields.
fn broadcast(dump: &impl TableRows) -> Result<Broadcast> {
    let mut output = BTreeMap::new();
    for row in dump.rows("broadcast_text")?.iter() {
        let id = row.number::<u64>("entry")?;
        output.insert(
            id,
            (
                row.optional_text("male_text")?
                    .unwrap_or_default()
                    .to_string(),
                row.optional_text("female_text")?
                    .unwrap_or_default()
                    .to_string(),
                [
                    row.number::<u32>("language_id")?,
                    row.number::<u32>("emote_delay1")?,
                    row.number::<u32>("emote_id1")?,
                    row.number::<u32>("emote_delay2")?,
                    row.number::<u32>("emote_id2")?,
                    row.number::<u32>("emote_delay3")?,
                    row.number::<u32>("emote_id3")?,
                    u32::try_from(id)?,
                ],
            ),
        );
    }
    Ok(output)
}

fn slots(
    dump: &impl TableRows,
    broadcast: &Broadcast,
    findings: &mut Findings,
) -> Result<BTreeMap<u64, [NpcTextSlot; 8]>> {
    let mut output = BTreeMap::new();
    for row in dump.rows("npc_text")?.iter() {
        let id = row.number::<u64>("ID")?;
        let mut slots = core::array::from_fn(|_| None);
        for (index, slot) in slots.iter_mut().enumerate() {
            let reference = row.number::<u64>(&format!("BroadcastTextID{index}"))?;
            let probability = row.number::<f32>(&format!("Probability{index}"))?;
            anyhow::ensure!(
                probability.is_finite() && probability >= 0.0,
                "npc_text {id}: invalid probability"
            );
            if let Some((male, female, metadata)) = broadcast.get(&reference) {
                *slot = Some((male.clone(), female.clone(), probability, *metadata));
            } else if reference != 0 {
                finding(
                    findings,
                    "gossip.missing-broadcast",
                    format!("{id}:{index}"),
                );
            }
        }
        output.insert(id, slots);
    }
    Ok(output)
}

/// The option's label, and the label a female Character reads when that is another one.
fn option_labels(
    row: &Row,
    broadcast: &Broadcast,
    findings: &mut Findings,
) -> Result<(String, String)> {
    let reference = row.number::<u64>("option_broadcast_text")?;
    if reference != 0 {
        if let Some((male, female, _)) = broadcast.get(&reference) {
            return Ok((male.clone(), female.clone()));
        }
        finding(findings, "gossip.missing-option-broadcast", reference);
    }
    let label = row.optional_text("option_text")?.unwrap_or_default();
    Ok((label.to_string(), String::new()))
}

fn points_of_interest(dump: &impl TableRows) -> Result<BTreeMap<u32, NamedRow>> {
    dump.rows("points_of_interest")?
        .iter()
        .map(|row| {
            let entry = row.number::<u32>("entry")?;
            let point = NamedRow::new()
                .with("entry", entry)
                .with("x", row.number::<f32>("x")?)
                .with("y", row.number::<f32>("y")?)
                .with("icon", row.number::<u32>("icon")?)
                .with("flags", row.number::<u32>("flags")?)
                .with("data", row.number::<u32>("data")?)
                .with("name", row.optional_text("icon_name")?.unwrap_or_default());
            Ok((entry, point))
        })
        .collect()
}

/// vmangos `ObjectMgr::LoadGossipMenuItems` drops a point of interest the source lacks.
fn option_point(
    row: &Row,
    key: &str,
    points: &BTreeMap<u32, NamedRow>,
    findings: &mut Findings,
) -> Result<u32> {
    let point = row.number::<u32>("action_poi_id")?;
    if point != 0 && !points.contains_key(&point) {
        finding(findings, "gossip.missing-poi", key);
        return Ok(0);
    }
    Ok(point)
}

fn condition_unavailable(id: u32, conditions: &conditions::Conditions) -> bool {
    conditions::unavailable(id, conditions).is_some()
}

/// Unreachable menus can outlive their last caller in the selected patch.
/// Only a reachable caller missing a compiled relay is a compatibility gap.
struct Bindings<'a> {
    reachable: BTreeSet<u64>,
    accepted: &'a BTreeSet<(ScriptTable, u32)>,
}

impl Bindings<'_> {
    fn bind(&self, menu: u64, script: u32, missing: impl FnOnce()) -> u32 {
        if script == 0 || !self.reachable.contains(&menu) {
            return 0;
        }
        if self.accepted.contains(&(ScriptTable::Gossip, script)) {
            return script;
        }
        missing();
        0
    }
}

fn options(
    dump: &impl TableRows,
    broadcast: &Broadcast,
    conditions: &conditions::Conditions,
    bindings: &Bindings<'_>,
    objects: &BTreeSet<u64>,
    points: &BTreeMap<u32, NamedRow>,
    findings: &mut Findings,
) -> Result<BTreeMap<u64, Vec<OptionRow>>> {
    let mut menus: BTreeMap<u64, Vec<OptionRow>> = BTreeMap::new();
    let rows = dump.rows("gossip_menu_option")?;
    let mut ordered = rows
        .iter()
        .map(|row| {
            Ok((
                (row.number::<u64>("menu_id")?, row.number::<u32>("id")?),
                row,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    ordered.sort_by_key(|(key, _)| *key);
    for ((menu, id), row) in ordered {
        menus.entry(menu).or_default();
        let action = row.number::<u32>("option_id")?;
        let condition = row.number::<u32>("condition_id")?;
        // Even an unconditional quest row prevents an object root from falling back to menu zero.
        if action == gossip_option::QUESTGIVER && condition == 0 && !objects.contains(&menu) {
            continue;
        }
        let key = format!("{menu}:{id}");
        let (text, female_text) = option_labels(row, broadcast, findings)?;
        let point = option_point(row, &key, points, findings)?;
        let icon = row.number::<u32>("option_icon")?;
        let target = row.number::<i64>("action_menu_id")?;
        let (mut kind, mut a, mut b) = conditions::resolve(row, conditions)?;
        let script = if action == gossip_option::QUESTGIVER {
            0
        } else {
            row.number::<u32>("action_script_id")?
        };
        let script = bindings.bind(menu, script, || {
            finding(findings, "gossip.option-script", &key)
        });
        // Player::PrepareGossipMenu hides ordinary armorer rows. A special menu may
        // still supply a selectable armorer line to Player::OnGossipSelect.
        if action == gossip_option::ARMORER {
            (kind, a, b) = (gossip_condition::NEVER, 0, 0);
        } else if !matches!(action, 1..=17) {
            finding(findings, "gossip.option-action", &key);
            (kind, a, b) = (gossip_condition::NEVER, 0, 0);
        }
        if condition != 0 && condition_unavailable(condition, conditions) {
            finding(findings, "gossip.option-condition", &key);
        }
        let target = if target == -1 {
            gossip_option::CLOSE_MENU
        } else {
            u32::try_from(target).context("gossip action menu outside u32 or close sentinel -1")?
        };
        // Player::PrepareGossipMenu evaluates this condition before the row's flag mask.
        let npc_flags = if action == gossip_option::QUESTGIVER {
            lyracore_shared::constants::npc_flags::QUESTGIVER
        } else {
            row.number::<u32>("npc_option_npcflag")?
        };
        // No creature can match an empty source mask. Zero in a legacy detail means unrestricted.
        if npc_flags == 0 && action == gossip_option::GOSSIP {
            (kind, a, b) = (gossip_condition::GAMEOBJECT, condition, 0);
        } else if npc_flags == 0 {
            (kind, a, b) = (gossip_condition::NEVER, 0, 0);
        }
        menus.entry(menu).or_default().push(OptionRow {
            npc_flags,
            point,
            coded: row.number::<u64>("box_coded")? != 0,
            label_key: match row.number::<u32>("option_broadcast_text")? {
                0 => localized_text::key(
                    localized_text::GOSSIP,
                    localized_text::gossip_option(menu.try_into()?, id.try_into()?),
                ),
                broadcast => localized_text::key(localized_text::MALE, broadcast),
            },
            male_label: text.clone(),
            female_label: female_text,
            fields: NamedRow::new()
                .with("icon", icon)
                .with("text", text)
                .with("action", action)
                .with("action_menu_id", target)
                .with("cond_type", kind)
                .with("cond_value_1", a)
                .with("cond_value_2", b),
            script,
        });
    }
    Ok(menus)
}

fn condition_findings(conditions: &conditions::Conditions, findings: &mut Findings) {
    for (&id, condition) in conditions {
        if matches!(
            condition.kind,
            lyracore_shared::condition::ConditionKind::Unsupported(_)
        ) {
            finding(findings, "gossip.condition-kind", id);
        }
        if condition.flags & !(flag::REVERSE_RESULT | flag::SWAP_TARGETS) != 0 {
            finding(findings, "gossip.condition-flags", id);
        }
    }
}

fn push_npc_texts(
    needed: BTreeSet<u64>,
    texts: &BTreeMap<u64, [NpcTextSlot; 8]>,
    gossip: &mut GossipEtl,
    findings: &mut Findings,
) {
    for id in needed {
        let Some(slots) = texts.get(&id) else {
            finding(findings, "gossip.missing-npc-text", id);
            continue;
        };
        gossip.npc_text_rows.push(
            NamedRow::new()
                .with("text_id", id)
                .with("text", slots_first_nonempty(slots)),
        );
        for (index, slot) in slots.iter().enumerate() {
            let Some((male, female, probability, metadata)) = slot else {
                continue;
            };
            let row_id = gossip.npc_text_slot_rows.len() + 1;
            gossip.npc_text_slot_rows.push(
                NamedRow::new()
                    .with("id", row_id)
                    .with("text_id", id)
                    .with("slot_index", index)
                    .with("text_male", male.as_str())
                    .with("text_female", female.as_str())
                    .with("probability", *probability)
                    .with("language_id", metadata[0])
                    .with("emote_delay_1", metadata[1])
                    .with("emote_id_1", metadata[2])
                    .with("emote_delay_2", metadata[3])
                    .with("emote_id_2", metadata[4])
                    .with("emote_delay_3", metadata[5])
                    .with("emote_id_3", metadata[6])
                    .with("broadcast_id", metadata[7]),
            );
        }
    }
}

pub(super) fn plan(dump: &impl TableRows, args: &WorldImportArgs) -> Result<DumpPlan> {
    let (creature_ai, _) = vmangos_creature_ai(dump, args)?;
    plan_with_scripts(dump, args, &creature_ai.scripts)
}

/// `accepted` holds the scripts whose Relay Definitions the creature-ai catalogue carries.
#[expect(
    clippy::too_many_lines,
    reason = "Keep menu, option and script dependency selection in one pass"
)]
fn plan_with_scripts(
    dump: &impl TableRows,
    args: &WorldImportArgs,
    accepted: &BTreeSet<(ScriptTable, u32)>,
) -> Result<DumpPlan> {
    let entries = vmangos_creature_entries(dump, args)?;
    let objects = object_menus(dump)?;
    let mut reachable = creature_menus(dump, &entries)?;
    reachable.extend(&objects);
    let bindings = Bindings {
        reachable,
        accepted,
    };
    let mut side = SideRows::default();
    let mut findings = Findings::new();
    let broadcast = broadcast(dump)?;
    let texts = slots(dump, &broadcast, &mut findings)?;
    let conditions = conditions::read(dump)?;
    condition_findings(&conditions, &mut findings);
    let points = points_of_interest(dump)?;
    let options = options(
        dump,
        &broadcast,
        &conditions,
        &bindings,
        &objects,
        &points,
        &mut findings,
    )?;
    let mut menus = BTreeMap::new();
    let rows = dump.rows("gossip_menu")?;
    let mut greetings = rows
        .iter()
        .map(|row| {
            Ok((
                (row.number::<u64>("entry")?, row.number::<u64>("text_id")?),
                row,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    greetings.sort_by_key(|(key, _)| *key);
    let mut conditional: BTreeMap<u64, Vec<(u64, u32)>> = BTreeMap::new();
    let mut greeting_scripts: BTreeMap<u64, Vec<(u64, u32)>> = BTreeMap::new();
    for ((menu, text), row) in greetings {
        menus.entry(menu).or_insert(DEFAULT_GREETING);
        let mut condition = row.number::<u32>("condition_id")?;
        if condition != 0 && !conditions.contains_key(&condition) {
            finding(
                &mut findings,
                "gossip.conditional-greeting",
                format!("{menu}:{text}"),
            );
            condition = 0;
        }
        if condition == 0 {
            menus.insert(menu, text);
        } else {
            conditional.entry(menu).or_default().push((text, condition));
            if condition_unavailable(condition, &conditions) {
                finding(
                    &mut findings,
                    "gossip.conditional-greeting",
                    format!("{menu}:{text}"),
                );
            }
        }
        let script = row.number::<u32>("script_id")?;
        let script = bindings.bind(menu, script, || {
            finding(
                &mut findings,
                "gossip.menu-script",
                format!("{menu}:{text}"),
            );
        });
        if script != 0 {
            greeting_scripts
                .entry(menu)
                .or_default()
                .push((text, script));
        }
    }
    let mut gossip = GossipEtl {
        menu_rows: Vec::new(),
        npc_text_rows: Vec::new(),
        npc_text_slot_rows: Vec::new(),
        option_rows: Vec::new(),
        profile_rows: Vec::new(),
        profile_option_rows: Vec::new(),
        greeting_rows: Vec::new(),
        profile_greeting_rows: Vec::new(),
        condition_rows: conditions::rows_of(&conditions),
        point_of_interest_rows: points.into_values().collect(),
    };
    let mut spawn_greeting_entries = BTreeSet::new();
    for creature in dump
        .columns(
            "creature_template",
            &["entry", "gossip_menu_id", "npc_flags"],
        )?
        .iter()
    {
        let entry = creature.number::<u64>("entry")?;
        if !entries.contains(&entry) {
            continue;
        }
        let menu = creature.number::<u64>("gossip_menu_id")?;
        if menu == 0 {
            spawn_greeting_entries.insert(entry);
        }
        if let Some(&text) = menus.get(&menu).filter(|text| **text != 0) {
            gossip
                .menu_rows
                .push(NamedRow::new().with("entry", entry).with("text_id", text));
        } else if menu != 0 && !menus.contains_key(&menu) {
            finding(&mut findings, "gossip.missing-menu", entry);
        }
        for &(text, condition) in conditional.get(&menu).into_iter().flatten() {
            let row_id = gossip.greeting_rows.len() + 1;
            gossip
                .greeting_rows
                .push(greeting(row_id, "entry", entry, text, condition));
        }
        for &(text, script) in greeting_scripts.get(&menu).into_iter().flatten() {
            side.scripts
                .push(gossip_script_scope::ENTRY_GREETING, entry, text, script);
        }
        if entry == 7998 {
            let text = broadcast
                .get(&4084)
                .map(|line| line.0.as_str())
                .filter(|text| !text.is_empty())
                .unwrap_or("I am ready to begin.");
            side.push_option(
                &mut gossip.option_rows,
                gossip_script_scope::ENTRY_OPTION,
                ("entry", entry),
                0,
                &OptionRow {
                    npc_flags: 0,
                    script: 0,
                    point: 0,
                    coded: false,
                    label_key: localized_text::key(localized_text::MALE, 4084),
                    male_label: text.into(),
                    female_label: broadcast
                        .get(&4084)
                        .map(|line| line.1.clone())
                        .unwrap_or_default(),
                    fields: NamedRow::new()
                        .with("icon", 0u32)
                        .with("text", text)
                        .with("action", gossip_option::GOSSIP)
                        .with("action_menu_id", gossip_option::CLOSE_MENU)
                        .with("cond_type", gossip_condition::NONE)
                        .with("cond_value_1", 0u32)
                        .with("cond_value_2", 0u32),
                },
            );
            continue;
        }
        if let Some(options) = options.get(&menu).or_else(|| options.get(&0)) {
            let mut npc_flags = creature.number::<u32>("npc_flags")?;
            // Windsor enables the prisoners at his pause. Victor enables gossip on reset.
            if matches!(entry, 9022 | 9679 | 10162) {
                npc_flags |= lyracore_shared::constants::npc_flags::GOSSIP;
            }
            for (index, option) in options
                .iter()
                .filter(|option| option.npc_flags & npc_flags != 0)
                .enumerate()
            {
                side.push_option(
                    &mut gossip.option_rows,
                    gossip_script_scope::ENTRY_OPTION,
                    ("entry", entry),
                    index,
                    option,
                );
            }
        }
    }
    // Object menus may have options without a greeting. Menu zero supplies default options.
    for &menu in &objects {
        if menu == 0 {
            continue;
        }
        menus.entry(menu).or_insert(DEFAULT_GREETING);
    }
    for (&menu, &text) in &menus {
        gossip
            .profile_rows
            .push(NamedRow::new().with("menu_id", menu).with("text_id", text));
        for &(text, condition) in conditional.get(&menu).into_iter().flatten() {
            let row_id = gossip.profile_greeting_rows.len() + 1;
            gossip
                .profile_greeting_rows
                .push(greeting(row_id, "menu_id", menu, text, condition));
        }
        for &(text, script) in greeting_scripts.get(&menu).into_iter().flatten() {
            side.scripts
                .push(gossip_script_scope::PROFILE_GREETING, menu, text, script);
        }
    }
    // Profile zero has no greeting row. Its options are the fallback for object roots.
    for menu in menus
        .keys()
        .copied()
        .chain((objects.contains(&0) && !menus.contains_key(&0)).then_some(0))
    {
        if let Some(options) = options.get(&menu) {
            for (index, option) in options.iter().enumerate() {
                side.push_option(
                    &mut gossip.profile_option_rows,
                    gossip_script_scope::PROFILE_OPTION,
                    ("menu_id", menu),
                    index,
                    option,
                );
            }
        }
    }
    // ObjectMgr::LoadNpcGossips ignores unknown spawns and text ids. LyraCore packs the
    // template entry into a spawn's guid, so a different creature cannot inherit its greeting.
    let mut spawn_texts = BTreeMap::new();
    for row in dump.rows("npc_gossip")?.iter() {
        let guid = row.number::<u64>("npc_guid")?;
        let text = row.number::<u64>("textid")?;
        if texts.contains_key(&text) && text != 0 {
            spawn_texts.insert(guid, text);
        }
    }
    let mut spawn_rows = Vec::new();
    let mut needed = menus
        .values()
        .copied()
        .chain(conditional.values().flatten().map(|&(text, _)| text))
        .filter(|id| *id != 0 && *id != DEFAULT_GREETING)
        .collect::<BTreeSet<_>>();
    if entries.contains(&6669) {
        needed.insert(718);
    }
    if entries.contains(&16365) {
        needed.extend([8507, 8516]);
    } // Text 8508 is absent from the source dump.
    if entries.contains(&6626) {
        needed.extend([720, 738]); // Plucky’s greeting and answer bypass gossip_menu.
    }
    // Alterac Valley selects these replies from the current stock at each collector.
    if entries.contains(&13176) || entries.contains(&13257) {
        needed.extend([6073, 6217, 6218, 6778, 6779, 6780, 6781, 6782, 6783, 6784]);
    }
    if entries.contains(&12096) || entries.contains(&12097) {
        needed.extend([6255, 6731, 6732, 6733]);
    }
    if entries.contains(&13236) {
        needed.extend([6098, 6099, 6100]);
    }
    if entries.contains(&13442) {
        needed.extend([6175, 6176, 6177]);
    }
    if entries.contains(&13856) || entries.contains(&13857) {
        needed.insert(6440);
    }
    if entries.contains(&16285) || entries.contains(&16359) {
        // Argent Emissary greeting, replies, victory variants and zone reports.
        needed.extend([
            8434, 8471, 8486, 8573, 8551, 8554, 8555, 8481, 8593, 8483, 8484, 8482, 8594, 8480,
        ]);
    }
    // Collector greetings are chosen by the event script, outside gossip_menu.
    for &entry in &entries {
        if let Some((_, ids)) = lyracore_shared::gossip::collector(u32::try_from(entry)?) {
            needed.extend(ids.into_iter().filter(|&id| id != 0).map(u64::from));
        }
    }
    if !spawn_texts.is_empty() {
        for row in dump.columns("creature", &["guid", "id"])?.iter() {
            let guid = row.number::<u64>("guid")?;
            let Some(&text) = spawn_texts.get(&guid) else {
                continue;
            };
            let entry = row.number::<u64>("id")?;
            if spawn_greeting_entries.contains(&entry) {
                spawn_rows.push(
                    NamedRow::new()
                        .with("guid", world_guid(entry, guid))
                        .with("text_id", text),
                );
                needed.insert(text);
            }
        }
    }
    push_npc_texts(needed, &texts, &mut gossip, &mut findings);
    let mut loads = gossip_loads(gossip);
    for (table, rows) in [
        ("game_gossip_spawn_greeting", spawn_rows),
        ("game_gossip_script", side.scripts.0),
        ("game_gossip_option_detail", side.details),
    ] {
        loads.push(TableLoad::new(
            lyracore_package_delta::GOSSIP_FAMILY,
            table,
            rows,
        ));
    }
    let count = crate::load::row_count(&loads);
    let findings = findings.into_iter().map(|(code, keys)| serde_json::json!({"code":code,"classification":"unsupported","occurrences":keys.len()})).collect::<Vec<_>>();
    Ok(DumpPlan {
        loads,
        stamps: vec![(lyracore_package_delta::GOSSIP_FAMILY, count)],
        world_source_manifest: Some(serde_json::to_string_pretty(
            &serde_json::json!({"format_version":1,"source":"vmangos","family":"gossip","patch":crate::source_selection::PATCH,"client_build":crate::source_selection::CLIENT_BUILD,"findings":findings}),
        )?),
        ..Default::default()
    })
}

#[cfg(test)]
#[path = "world_import_gossip_tests.rs"]
pub(crate) mod tests;

fn greeting(row_id: usize, owner: &'static str, key: u64, text: u64, condition: u32) -> NamedRow {
    NamedRow::new()
        .with("row_id", row_id)
        .with(owner, key)
        .with("text_id", text)
        .with("condition_id", condition)
}

#[test]
#[ignore = "requires LYRACORE_VMANGOS_SQLITE"]
fn full_world_option_and_greeting_condition_graphs_are_translatable() {
    let path = std::env::var("LYRACORE_VMANGOS_SQLITE").unwrap();
    let source = crate::world_source::WorldSource::open(std::path::Path::new(&path)).unwrap();
    let conditions = conditions::read(&source).unwrap();
    for (table, expected) in [("gossip_menu_option", 1152), ("gossip_menu", 1280)] {
        let mut count = 0;
        for row in source.rows(table).unwrap().iter() {
            let id = row.number::<u32>("condition_id").unwrap();
            if id != 0 {
                count += 1;
                assert_eq!(
                    conditions::unavailable(id, &conditions),
                    None,
                    "{table} condition {id}"
                );
            }
        }
        assert_eq!(count, expected, "conditional rows in {table}");
    }
}
