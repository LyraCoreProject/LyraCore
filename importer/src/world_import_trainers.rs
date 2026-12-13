use std::collections::{BTreeMap, HashSet};

use anyhow::{bail, Context, Result};

use crate::dump::TableRows;
use crate::load::{Row as NamedRow, TableLoad};
use crate::world_source::Row;
use lyracore_shared::constants::npc_flags;
use lyracore_shared::trainer::trainer_type;
use wow_world_base::vanilla::SpellEffect;

use super::{vmangos_creature_entries, DumpPlan, WorldImportArgs};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Offer {
    spell: u32,
    cost: u32,
    level: u8,
    skill: u32,
    skill_value: u32,
}

fn offers(dump: &impl TableRows, table: &str) -> Result<BTreeMap<u64, BTreeMap<u32, Offer>>> {
    let mut owners: BTreeMap<u64, BTreeMap<u32, Offer>> = BTreeMap::new();
    for row in dump.rows(table)?.iter() {
        let entry = row.number("entry")?;
        let offer = Offer {
            spell: row.number("spell")?,
            cost: row.number("spellcost")?,
            level: row.number("reqlevel")?,
            skill: row.number("reqskill")?,
            skill_value: row.number("reqskillvalue")?,
        };
        if let Some(previous) = owners
            .entry(entry)
            .or_default()
            .insert(offer.spell, offer.clone())
        {
            anyhow::ensure!(
                previous == offer,
                "{table}: conflicting offers for {entry}/{}",
                offer.spell
            );
        }
    }
    Ok(owners)
}

fn spell_columns() -> Vec<String> {
    let mut columns = vec!["entry".into(), "spellLevel".into()];
    for slot in 1..=3 {
        for prefix in [
            "effect",
            "effectTriggerSpell",
            "effectMiscValue",
            "effectBasePoints",
            "effectDieSides",
            "effectRealPointsPerLevel",
            "effectDicePerLevel",
        ] {
            columns.push(format!("{prefix}{slot}"));
        }
    }
    columns
}

fn skill_grant(spell: &Row) -> Result<Option<(u32, u32)>> {
    let mut grant = None;
    for slot in 1..=3 {
        if spell.number::<u32>(&format!("effect{slot}"))? != SpellEffect::SkillStep.as_int() {
            continue;
        }
        let step = spell
            .number::<i64>(&format!("effectBasePoints{slot}"))?
            .checked_add(1)
            .context("trainer skill step overflow")?;
        if !(1..=4).contains(&step)
            || spell.number::<i32>(&format!("effectDieSides{slot}"))? != 1
            || spell.number::<f64>(&format!("effectRealPointsPerLevel{slot}"))? != 0.0
            || spell.number::<f64>(&format!("effectDicePerLevel{slot}"))? != 0.0
            || grant.is_some()
        {
            bail!("trainer skill grant needs a single constant tier from 1 through 4");
        }
        // vmangos EffectLearnSkill gives each constant step 75 ranks; see docs/data-ingestion.md.
        grant = Some((
            spell.number(&format!("effectMiscValue{slot}"))?,
            step as u32 * 75,
        ));
    }
    Ok(grant)
}

// LANG_NPC_TAINER_HELLO is the fallback when a creature has no greeting row.
fn greetings(dump: &impl TableRows, entries: &HashSet<u64>) -> Result<Vec<NamedRow>> {
    let mut rows = Vec::new();
    for (table, server) in [("mangos_string", true), ("npc_trainer_greeting", false)] {
        for row in dump.columns(table, &["entry", "content_default"])?.iter() {
            let entry = row.number::<u64>("entry")?;
            let trainer_entry = match (server, entry) {
                (true, 51) => 0,
                (false, id) if id != 0 && entries.contains(&id) => id,
                _ => continue,
            };
            rows.push(
                NamedRow::new()
                    .with("trainer_entry", trainer_entry)
                    .with("greeting", row.text("content_default")?),
            );
        }
    }
    Ok(rows)
}

pub(super) fn plan(dump: &impl TableRows, args: &WorldImportArgs) -> Result<DumpPlan> {
    let entries = vmangos_creature_entries(dump, args)?;
    let direct = offers(dump, "npc_trainer")?;
    let shared = offers(dump, "npc_trainer_template")?;
    let columns = spell_columns();
    let spells = dump.columns(
        "spell_template",
        &columns.iter().map(String::as_str).collect::<Vec<_>>(),
    )?;
    let spells = spells
        .iter()
        .map(|row| Ok((row.number::<u32>("entry")?, row)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    let mut rows = Vec::new();
    let mut races = Vec::new();
    let mut prerequisites = Vec::new();
    let mut findings: BTreeMap<&str, HashSet<(u64, u32)>> = BTreeMap::new();
    for creature in dump
        .columns(
            "creature_template",
            &[
                "entry",
                "trainer_id",
                "npc_flags",
                "trainer_type",
                "trainer_race",
                "trainer_spell",
            ],
        )?
        .iter()
    {
        let entry = creature.number::<u64>("entry")?;
        if !entries.contains(&entry)
            || creature.number::<u32>("npc_flags")? & npc_flags::TRAINER == 0
        {
            continue;
        }
        let kind = creature.number::<u8>("trainer_type")?;
        let trainer_race = creature.number::<u8>("trainer_race")?;
        if kind == trainer_type::MOUNTS && trainer_race != 0 {
            races.push(
                NamedRow::new()
                    .with("trainer_entry", entry)
                    .with("race", trainer_race),
            );
        }
        let required = creature.number::<u32>("trainer_spell")?;
        if kind == trainer_type::TRADESKILLS && required != 0 {
            prerequisites.push(
                NamedRow::new()
                    .with("trainer_entry", entry)
                    .with("spell_id", required),
            );
        }
        // SendTrainerList walks direct offers first. LoadTrainers discards duplicates
        // from that group when the template also has the spell.
        let template_id = creature.number::<u64>("trainer_id")?;
        let template = shared.get(&template_id).filter(|_| template_id != 0);
        let personal = direct
            .get(&entry)
            .into_iter()
            .flat_map(|offers| offers.values())
            .filter(|offer| !template.is_some_and(|group| group.contains_key(&offer.spell)));
        for offer in personal.chain(template.into_iter().flat_map(|offers| offers.values())) {
            let key = (entry, offer.spell);
            let Some(spell) = spells.get(&offer.spell) else {
                findings
                    .entry("trainers.missing-spell")
                    .or_default()
                    .insert(key);
                continue;
            };
            if spell.number::<u32>("effect1")? != SpellEffect::LearnSpell.as_int() {
                findings
                    .entry("trainers.non-learning-spell")
                    .or_default()
                    .insert(key);
                continue;
            }
            let level = if offer.level == 0 {
                spell.number("spellLevel")?
            } else {
                offer.level
            };
            let (line, cap) = skill_grant(spell)
                .with_context(|| format!("trainer {entry} spell {}", offer.spell))?
                .unwrap_or((0, 75));
            let id = rows.len() + 1;
            rows.push(
                NamedRow::new()
                    .with("id", id)
                    .with("trainer_entry", entry)
                    .with("spell_id", offer.spell)
                    .with("cost", offer.cost)
                    .with("required_level", level)
                    .with("learn_skill_line", line)
                    .with("learn_skill_cap", cap)
                    .with("required_skill", offer.skill)
                    .with("required_skill_value", offer.skill_value),
            );
        }
    }
    let count = rows.len() as u64;
    let findings = findings.into_iter().map(|(code, keys)| serde_json::json!({"code":code,"classification":"unsupported","occurrences":keys.len()})).collect::<Vec<_>>();
    Ok(DumpPlan {
        loads: vec![
            TableLoad::new(
                lyracore_package_delta::TRAINER_FAMILY,
                "game_trainer_greeting",
                greetings(dump, &entries)?,
            ),
            TableLoad::new(
                lyracore_package_delta::TRAINER_FAMILY,
                "game_trainer_race",
                races,
            ),
            TableLoad::new(
                lyracore_package_delta::TRAINER_FAMILY,
                "game_trainer_prerequisite",
                prerequisites,
            ),
            TableLoad::new(
                lyracore_package_delta::TRAINER_FAMILY,
                "game_trainer_spell",
                rows,
            ),
        ],
        stamps: vec![(lyracore_package_delta::TRAINER_FAMILY, count)],
        world_source_manifest: Some(serde_json::to_string_pretty(
            &serde_json::json!({"format_version":1,"source":"vmangos","family":"trainers","patch":crate::source_selection::PATCH,"client_build":crate::source_selection::CLIENT_BUILD,"findings":findings}),
        )?),
        ..Default::default()
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::world_source::{sqlite_fixture, FixtureTable};
    use rusqlite::types::Value::Integer as N;

    fn trainer_source() -> crate::world_source::WorldSource {
        let mut names = spell_columns();
        names.push("build".into());
        names.reverse();
        let columns = names
            .iter()
            .map(|name| (name.as_str(), "INTEGER"))
            .collect::<Vec<_>>();
        let spell = |entry, build, level, skill, step, extra| {
            let mut row = columns
                .iter()
                .map(|(column, _)| (*column, N(0)))
                .collect::<Vec<_>>();
            for (key, value) in [
                ("entry", entry),
                ("build", build),
                ("spellLevel", level),
                ("effect1", 36),
                ("effectTriggerSpell1", entry + 100),
                ("effect2", if skill != 0 { 44 } else { extra }),
                ("effectMiscValue2", skill),
                ("effectBasePoints2", step),
                ("effectDieSides2", 1),
            ] {
                row.iter_mut().find(|(column, _)| *column == key).unwrap().1 = N(value);
            }
            row
        };
        let offer_columns = &[
            ("entry", "INTEGER"),
            ("spell", "INTEGER"),
            ("spellcost", "INTEGER"),
            ("reqskill", "INTEGER"),
            ("reqskillvalue", "INTEGER"),
            ("reqlevel", "INTEGER"),
            ("build_min", "INTEGER"),
            ("build_max", "INTEGER"),
        ];
        let offer = |entry, spell, cost, level, last| {
            [
                ("entry", N(entry)),
                ("spell", N(spell)),
                ("spellcost", N(cost)),
                ("reqskill", N(186)),
                ("reqskillvalue", N(50)),
                ("reqlevel", N(level)),
                ("build_min", N(0)),
                ("build_max", N(last)),
            ]
        };
        let texts = &[("entry", "INTEGER"), ("content_default", "TEXT")];
        let greeting = |id, text: &str| {
            [
                ("entry", N(id)),
                ("content_default", rusqlite::types::Value::Text(text.into())),
            ]
        };
        sqlite_fixture(&[
            FixtureTable {
                name: "mangos_string",
                columns: texts,
                key: &["entry"],
                rows: &[&greeting(51, "Ready?"), &greeting(52, "Unrelated")],
            },
            FixtureTable {
                name: "npc_trainer_greeting",
                columns: texts,
                key: &["entry"],
                rows: &[&greeting(100, "Welcome, $N!"), &greeting(999, "Absent")],
            },
            FixtureTable {
                name: "spell_template",
                columns: &columns,
                key: &["entry", "build"],
                rows: &[
                    &spell(700, 5860, 1, 0, 0, 0),
                    &spell(700, 5875, 10, 0, 0, 0),
                    &spell(700, 6000, 60, 0, 0, 0),
                    &spell(701, 5875, 0, 186, 1, 0),
                    &spell(702, 5875, 0, 0, 0, 36),
                ],
            },
            FixtureTable {
                name: "creature_template",
                columns: &[
                    ("entry", "INTEGER"),
                    ("patch", "INTEGER"),
                    ("trainer_id", "INTEGER"),
                    ("npc_flags", "INTEGER"),
                    ("trainer_type", "INTEGER"),
                    ("trainer_race", "INTEGER"),
                    ("trainer_spell", "INTEGER"),
                ],
                key: &["entry", "patch"],
                rows: &[
                    &[
                        ("entry", N(100)),
                        ("patch", N(9)),
                        ("trainer_id", N(6)),
                        ("npc_flags", N(16)),
                        ("trainer_type", N(1)),
                        ("trainer_spell", N(9787)),
                        ("trainer_race", N(7)),
                    ],
                    &[
                        ("entry", N(100)),
                        ("patch", N(10)),
                        ("trainer_id", N(7)),
                        ("npc_flags", N(16)),
                        ("trainer_type", N(1)),
                        ("trainer_spell", N(9787)),
                        ("trainer_race", N(2)),
                    ],
                    &[
                        ("entry", N(101)),
                        ("patch", N(10)),
                        ("trainer_id", N(0)),
                        ("npc_flags", N(16)),
                        ("trainer_type", N(2)),
                        ("trainer_spell", N(9787)),
                        ("trainer_race", N(4)),
                    ],
                    &[
                        ("entry", N(102)),
                        ("patch", N(10)),
                        ("trainer_id", N(7)),
                        ("npc_flags", N(0)),
                        ("trainer_type", N(1)),
                        ("trainer_spell", N(9787)),
                        ("trainer_race", N(3)),
                    ],
                ],
            },
            FixtureTable {
                name: "npc_trainer",
                columns: offer_columns,
                key: &[],
                rows: &[
                    &offer(100, 702, 7, 1, 5875),
                    &offer(100, 700, 99, 1, 5875),
                    &offer(101, 702, 5, 20, 5875),
                    &offer(101, 999, 1, 1, 5874),
                ],
            },
            FixtureTable {
                name: "npc_trainer_template",
                columns: offer_columns,
                key: &[],
                rows: &[&offer(7, 700, 30, 0, 5875), &offer(7, 701, 40, 15, 5875)],
            },
        ])
        .unwrap()
    }

    #[test]
    fn selected_shared_offers_win_and_skill_steps_replace_synthetic_tiers() {
        let source = trainer_source();
        let args = crate::cli::world_import_args([
            "--dump",
            "fixture.sqlite",
            "--family",
            "trainers",
            "--world-profile",
            "full-world",
        ]);
        let plan = plan(&source, &args).unwrap();
        assert_eq!(plan.stamps, [("trainers", 4)]);
        assert_eq!(
            crate::load::loaded_text(&plan.loads, "game_trainer_greeting"),
            [
                "trainer_entry=0,greeting='Ready?'",
                "trainer_entry=100,greeting='Welcome, $N!'"
            ]
        );
        assert_eq!(
            crate::load::loaded_text(&plan.loads, "game_trainer_race"),
            ["trainer_entry=100,race=2"]
        );
        assert_eq!(
            crate::load::loaded_text(&plan.loads, "game_trainer_prerequisite"),
            ["trainer_entry=101,spell_id=9787"]
        );
        assert_eq!(
            crate::load::loaded_text(&plan.loads, "game_trainer_spell"),
            [
            "id=1,trainer_entry=100,spell_id=702,cost=7,required_level=1,learn_skill_line=0,learn_skill_cap=75,required_skill=186,required_skill_value=50",
            "id=2,trainer_entry=100,spell_id=700,cost=30,required_level=10,learn_skill_line=0,learn_skill_cap=75,required_skill=186,required_skill_value=50",
            "id=3,trainer_entry=100,spell_id=701,cost=40,required_level=15,learn_skill_line=186,learn_skill_cap=150,required_skill=186,required_skill_value=50",
            "id=4,trainer_entry=101,spell_id=702,cost=5,required_level=20,learn_skill_line=0,learn_skill_cap=75,required_skill=186,required_skill_value=50",
        ]
        );
        let manifest: serde_json::Value =
            serde_json::from_str(plan.world_source_manifest.as_ref().unwrap()).unwrap();
        assert_eq!(manifest["findings"], serde_json::json!([]));
    }

    /// One load of the table the `trainers` family builds, with rows.
    pub(crate) fn sample_loads() -> Vec<TableLoad> {
        let args = crate::cli::world_import_args([
            "--dump",
            "fixture.sqlite",
            "--family",
            "trainers",
            "--world-profile",
            "full-world",
        ]);
        plan(&trainer_source(), &args).unwrap().loads
    }
}
