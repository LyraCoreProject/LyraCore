use std::collections::{BTreeMap, BTreeSet};

use lyracore_shared::constants::{gossip_condition, gossip_option};
use lyracore_shared::eventai::{gossip_script_scope, ScriptTable};
use lyracore_shared::gossip::{evaluate_reference, CharacterFacts, QuestState};

use super::*;
use crate::load::Row as NamedRow;
use crate::world_source::Row;

const DEFAULT_GREETING: u64 = 0x00ff_ffff;

type Findings = BTreeMap<&'static str, BTreeSet<String>>;
struct OptionRow {
    key: String,
    npc_flags: u32,
    /// The option's own columns, from `icon` to `cond_value_2`.
    fields: NamedRow,
    script: u32,
}

/// The menus a creature of `entries` opens: its own, menu 0 and the submenus options lead to.
fn creature_menus(
    dump: &impl TableRows,
    entries: &std::collections::HashSet<u64>,
) -> Result<BTreeSet<u64>> {
    let mut menus = BTreeSet::from([0]);
    for creature in dump
        .columns("creature_template", &["entry", "gossip_menu_id"])?
        .iter()
    {
        if entries.contains(&creature.number::<u64>("entry")?) {
            menus.insert(creature.number::<u64>("gossip_menu_id")?);
        }
    }
    let mut submenus: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    for option in dump.rows("gossip_menu_option")?.iter() {
        if let Ok(submenu) = u64::try_from(option.number::<i64>("action_menu_id")?) {
            submenus
                .entry(option.number("menu_id")?)
                .or_default()
                .insert(submenu);
        }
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

/// The scripts a creature starts: vmangos `Player::OnGossipSelect` and `Player::GetGossipTextId`.
pub(super) fn script_roots(
    dump: &impl TableRows,
    entries: &std::collections::HashSet<u64>,
) -> Result<BTreeSet<(ScriptTable, u32)>> {
    let menus = creature_menus(dump, entries)?;
    let mut roots = BTreeSet::new();
    for option in dump.rows("gossip_menu_option")?.iter() {
        let script = option.number::<u32>("action_script_id")?;
        // The plan imports no quest-giver option, so nothing selects one.
        if script != 0
            && option.number::<u32>("option_id")? != gossip_option::QUESTGIVER
            && menus.contains(&option.number::<u64>("menu_id")?)
        {
            roots.insert((ScriptTable::Gossip, script));
        }
    }
    for greeting in dump.rows("gossip_menu")?.iter() {
        let script = greeting.number::<u32>("script_id")?;
        if script != 0 && menus.contains(&greeting.number::<u64>("entry")?) {
            roots.insert((ScriptTable::Gossip, script));
        }
    }
    Ok(roots)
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

type Broadcast = BTreeMap<u64, (String, String)>;

fn finding(findings: &mut Findings, code: &'static str, key: impl ToString) {
    findings.entry(code).or_default().insert(key.to_string());
}

fn broadcast(dump: &impl TableRows, findings: &mut Findings) -> Result<Broadcast> {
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
            ),
        );
        for column in [
            "chat_type",
            "sound_id",
            "language_id",
            "emote_id1",
            "emote_id2",
            "emote_id3",
            "emote_delay1",
            "emote_delay2",
            "emote_delay3",
        ] {
            if row.number::<u32>(column)? != 0 {
                finding(findings, "gossip.broadcast-metadata", id);
            }
        }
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
        let mut slots = core::array::from_fn(|_| (String::new(), String::new(), 0.0));
        for (index, slot) in slots.iter_mut().enumerate() {
            let reference = row.number::<u64>(&format!("BroadcastTextID{index}"))?;
            let probability = row.number::<f32>(&format!("Probability{index}"))?;
            anyhow::ensure!(
                probability.is_finite() && probability >= 0.0,
                "npc_text {id}: invalid probability"
            );
            if let Some((male, female)) = broadcast.get(&reference) {
                *slot = (male.clone(), female.clone(), probability);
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

fn option_text(row: &Row, broadcast: &Broadcast, findings: &mut Findings) -> Result<String> {
    let reference = row.number::<u64>("option_broadcast_text")?;
    if reference != 0 {
        if let Some((male, female)) = broadcast.get(&reference) {
            if !male.is_empty() && !female.is_empty() && male != female {
                finding(findings, "gossip.option-gender", reference);
            }
            return Ok(if male.is_empty() { female } else { male }.clone());
        }
        finding(findings, "gossip.missing-option-broadcast", reference);
    }
    Ok(row
        .optional_text("option_text")?
        .unwrap_or_default()
        .to_string())
}

fn condition_unavailable(id: u32, conditions: &gossip_conditions::Conditions) -> bool {
    evaluate_reference(
        id,
        CharacterFacts {
            race: 1,
            class: 1,
            level: 1,
        },
        |_| QuestState::Absent,
        |_| false,
        |id| conditions.get(&id).copied(),
    )
    .is_err()
}

/// `runs` tells whether a menu's script starts from a creature and the import kept it.
fn options(
    dump: &impl TableRows,
    broadcast: &Broadcast,
    conditions: &gossip_conditions::Conditions,
    runs: &dyn Fn(u64, u32) -> bool,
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
        if action == gossip_option::QUESTGIVER {
            continue;
        }
        let key = format!("{menu}:{id}");
        let text = option_text(row, broadcast, findings)?;
        let icon = row.number::<u32>("option_icon")?;
        let target = row.number::<i64>("action_menu_id")?;
        let (mut kind, mut a, mut b) = gossip_conditions::resolve(row, conditions)?;
        let script = row.number::<u32>("action_script_id")?;
        if script != 0 && !runs(menu, script) {
            finding(findings, "gossip.option-script", &key);
        }
        for (column, code) in [
            ("action_poi_id", "gossip.option-poi"),
            ("box_coded", "gossip.option-input"),
            ("box_money", "gossip.option-payment"),
        ] {
            if row.number::<u64>(column)? != 0 {
                finding(findings, code, &key);
                if matches!(column, "box_money" | "box_coded") {
                    (kind, a, b) = (gossip_condition::NEVER, 0, 0);
                }
            }
        }
        if row.number::<u64>("box_broadcast_text")? != 0
            || !row
                .optional_text("box_text")?
                .unwrap_or_default()
                .is_empty()
        {
            finding(findings, "gossip.option-confirmation", &key);
        }
        if !matches!(action, 1 | 3 | 4 | 5 | 6 | 8 | 9 | 10 | 11 | 16) {
            finding(findings, "gossip.option-action", &key);
            (kind, a, b) = (gossip_condition::NEVER, 0, 0);
        }
        let condition = row.number::<u32>("condition_id")?;
        if condition != 0 && condition_unavailable(condition, conditions) {
            finding(findings, "gossip.option-condition", &key);
        }
        let target = if target == -1 {
            0
        } else {
            u32::try_from(target).context("gossip action menu outside u32 or close sentinel -1")?
        };
        let npc_flags = row.number::<u32>("npc_option_npcflag")?;
        menus.entry(menu).or_default().push(OptionRow {
            key,
            npc_flags,
            fields: NamedRow::new()
                .with("icon", icon)
                .with("text", text)
                .with("action", action)
                .with("action_menu_id", target)
                .with("cond_type", kind)
                .with("cond_value_1", a)
                .with("cond_value_2", b),
            script: if runs(menu, script) { script } else { 0 },
        });
    }
    Ok(menus)
}

fn condition_findings(conditions: &gossip_conditions::Conditions, findings: &mut Findings) {
    for (&id, condition) in conditions {
        if matches!(
            condition.kind,
            lyracore_shared::gossip::ConditionKind::Unsupported(_)
        ) {
            finding(findings, "gossip.condition-kind", id);
        }
        if condition.flags & !1 != 0 {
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
        for (index, (male, female, probability)) in slots.iter().enumerate() {
            if male.is_empty() && female.is_empty() && *probability == 0.0 {
                continue;
            }
            let row_id = gossip.npc_text_slot_rows.len() + 1;
            gossip.npc_text_slot_rows.push(
                NamedRow::new()
                    .with("id", row_id)
                    .with("text_id", id)
                    .with("slot_index", index)
                    .with("text_male", male.as_str())
                    .with("text_female", female.as_str())
                    .with("probability", *probability),
            );
        }
    }
}

pub(super) fn plan(dump: &impl TableRows, args: &WorldImportArgs) -> Result<DumpPlan> {
    let (creature_ai, _) = vmangos_creature_ai(dump, args)?;
    plan_with_scripts(dump, args, &creature_ai.scripts)
}

/// `accepted` holds the scripts whose Relay Definitions the creature-ai catalogue carries.
fn plan_with_scripts(
    dump: &impl TableRows,
    args: &WorldImportArgs,
    accepted: &BTreeSet<(ScriptTable, u32)>,
) -> Result<DumpPlan> {
    let entries = vmangos_creature_entries(dump, args)?;
    let creature_menus = creature_menus(dump, &entries)?;
    let runs = |menu: u64, script: u32| {
        script != 0
            && creature_menus.contains(&menu)
            && accepted.contains(&(ScriptTable::Gossip, script))
    };
    let mut scripts = ScriptRows::default();
    let mut findings = Findings::new();
    for row in dump.rows("npc_gossip")?.iter() {
        let guid = row.number::<u32>("npc_guid")?;
        row.number::<u32>("textid")?;
        finding(&mut findings, "gossip.spawn-greeting", guid);
    }
    let broadcast = broadcast(dump, &mut findings)?;
    let texts = slots(dump, &broadcast, &mut findings)?;
    let conditions = gossip_conditions::read(dump)?;
    condition_findings(&conditions, &mut findings);
    let options = options(dump, &broadcast, &conditions, &runs, &mut findings)?;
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
        if runs(menu, script) {
            greeting_scripts
                .entry(menu)
                .or_default()
                .push((text, script));
        } else if script != 0 {
            finding(
                &mut findings,
                "gossip.menu-script",
                format!("{menu}:{text}"),
            );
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
        condition_rows: gossip_conditions::rows_of(&conditions),
    };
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
            scripts.push(gossip_script_scope::ENTRY_GREETING, entry, text, script);
        }
        if let Some(options) = options.get(&menu).or_else(|| options.get(&0)) {
            let npc_flags = creature.number::<u32>("npc_flags")?;
            for (index, option) in options
                .iter()
                .filter(|option| option.npc_flags & npc_flags != 0)
                .enumerate()
            {
                let row_id = gossip.option_rows.len() as u64 + 1;
                gossip.option_rows.push(
                    NamedRow::new()
                        .with("row_id", row_id)
                        .with("entry", entry)
                        .with("option_index", index)
                        .and(&option.fields),
                );
                if option.script != 0 {
                    scripts.push(gossip_script_scope::ENTRY_OPTION, row_id, 0, option.script);
                }
            }
        }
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
            scripts.push(gossip_script_scope::PROFILE_GREETING, menu, text, script);
        }
        if let Some(options) = options.get(&menu) {
            for (index, option) in options.iter().enumerate() {
                if option.npc_flags != 0 {
                    finding(&mut findings, "gossip.profile-npc-flags", &option.key);
                }
                let row_id = gossip.profile_option_rows.len() as u64 + 1;
                gossip.profile_option_rows.push(
                    NamedRow::new()
                        .with("row_id", row_id)
                        .with("menu_id", menu)
                        .with("option_index", index)
                        .and(&option.fields),
                );
                if option.script != 0 {
                    scripts.push(
                        gossip_script_scope::PROFILE_OPTION,
                        row_id,
                        0,
                        option.script,
                    );
                }
            }
        }
    }
    let needed = menus
        .values()
        .copied()
        .chain(conditional.values().flatten().map(|&(text, _)| text))
        .filter(|id| *id != 0 && *id != DEFAULT_GREETING)
        .collect::<BTreeSet<_>>();
    push_npc_texts(needed, &texts, &mut gossip, &mut findings);
    let mut loads = gossip_loads(gossip);
    loads.push(TableLoad::new(
        lyracore_package_delta::GOSSIP_FAMILY,
        "game_gossip_script",
        scripts.0,
    ));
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
