use core::fmt;

use crate::delta::{Claim, PackageDelta, PrimaryKey, DELTA_VERSION};
use crate::schema::FieldValue;

pub(crate) fn write_delta(delta: &PackageDelta) -> String {
    let mut out = String::new();
    out.push_str("{\"version\":");
    out.push_str(&DELTA_VERSION.to_string());
    out.push_str(",\"package\":");
    write_json_string(&mut out, delta.package().as_str());
    out.push_str(",\"source_hash\":");
    write_json_string(&mut out, delta.source_hash().as_str());
    out.push_str(",\"claims\":[");
    for (index, claim) in delta.claims().iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        write_claim(&mut out, claim);
    }
    out.push_str("]}");
    out
}

fn write_claim(out: &mut String, claim: &Claim) {
    out.push_str("{\"table\":");
    write_json_string(out, claim.table().as_str());
    out.push_str(",\"key\":");
    write_key(out, claim.key());
    out.push_str(",\"operation\":");
    write_json_string(out, claim.operation().as_str());
    out.push_str(",\"fields\":{");
    for (index, (name, value)) in claim.fields().iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        write_json_string(out, name);
        out.push(':');
        write_value(out, value);
    }
    out.push_str("}}");
}

fn write_key(out: &mut String, key: PrimaryKey) {
    match key {
        PrimaryKey::Spell { spell_id }
        | PrimaryKey::SpellChain { spell_id }
        | PrimaryKey::SpellProcEvent { spell_id }
        | PrimaryKey::SpellFollowUp { spell_id } => {
            write_members(out, &[("spell_id", spell_id.into())]);
        }
        PrimaryKey::SpellEffect {
            spell_id,
            effect_index,
        } => write_members(
            out,
            &[
                ("spell_id", spell_id.into()),
                ("effect_index", effect_index.into()),
            ],
        ),
        PrimaryKey::Item { entry }
        | PrimaryKey::Quest { entry }
        | PrimaryKey::GossipMenu { entry }
        | PrimaryKey::CreatureTemplate { entry }
        | PrimaryKey::GameobjectTemplate { entry }
        | PrimaryKey::GameobjectTrap { entry } => write_members(out, &[("entry", entry.into())]),
        PrimaryKey::QuestText { quest_entry } | PrimaryKey::QuestFlags { quest_entry } => {
            write_members(out, &[("quest_entry", quest_entry.into())]);
        }
        PrimaryKey::QuestObjective {
            quest_entry,
            obj_index,
        }
        | PrimaryKey::QuestCastObjective {
            quest_entry,
            obj_index,
        } => write_members(
            out,
            &[
                ("quest_entry", quest_entry.into()),
                ("obj_index", obj_index.into()),
            ],
        ),
        PrimaryKey::QuestRewardItem {
            quest_entry,
            item_entry,
        } => write_members(
            out,
            &[
                ("quest_entry", quest_entry.into()),
                ("item_entry", item_entry.into()),
            ],
        ),
        PrimaryKey::QuestRewardChoice {
            quest_entry,
            choice_index,
        } => write_members(
            out,
            &[
                ("quest_entry", quest_entry.into()),
                ("choice_index", choice_index.into()),
            ],
        ),
        PrimaryKey::PickpocketLoot { id }
        | PrimaryKey::GameobjectLoot { id }
        | PrimaryKey::SkinningLoot { id }
        | PrimaryKey::FishingLoot { id }
        | PrimaryKey::CreatureSpell { id }
        | PrimaryKey::CreatureSpellListSlot { id }
        | PrimaryKey::TrainerSpell { id }
        | PrimaryKey::NpcTextSlot { id }
        | PrimaryKey::CreateinfoSpell { id }
        | PrimaryKey::SpellLearn { id }
        | PrimaryKey::QuestEventRequirement { id } => write_members(out, &[("id", id)]),
        PrimaryKey::CreatureAiBroadcastText { id } | PrimaryKey::CreatureAiSummon { id } => {
            write_members(out, &[("id", id.into())]);
        }
        PrimaryKey::CreatureCast { creature_entry }
        | PrimaryKey::CreatureSpellList { creature_entry } => {
            write_members(out, &[("creature_entry", creature_entry.into())]);
        }
        PrimaryKey::GossipMenuProfile { menu_id } => {
            write_members(out, &[("menu_id", menu_id.into())]);
        }
        PrimaryKey::GossipMenuProfileOption { row_id } | PrimaryKey::GossipOption { row_id } => {
            write_members(out, &[("row_id", row_id.into())]);
        }
        PrimaryKey::NpcText { text_id } => write_members(out, &[("text_id", text_id.into())]),
        PrimaryKey::ClassLevelStats { class, level } => {
            write_members(out, &[("class", class.into()), ("level", level.into())]);
        }
        PrimaryKey::LevelStats { race, class, level } => write_members(
            out,
            &[
                ("race", race.into()),
                ("class", class.into()),
                ("level", level.into()),
            ],
        ),
        PrimaryKey::StartPosition { race, class } => {
            write_members(out, &[("race", race.into()), ("class", class.into())]);
        }
        PrimaryKey::GraveyardZone { row_id } | PrimaryKey::CreateinfoAction { row_id } => {
            write_members(out, &[("row_id", row_id)]);
        }
        PrimaryKey::AreatriggerTeleport { trigger_id } => {
            write_members(out, &[("trigger_id", trigger_id.into())]);
        }
        PrimaryKey::CreatureSpawn {
            map_id,
            entry,
            spawn_id,
        } => write_members(
            out,
            &[
                ("map_id", map_id.into()),
                ("entry", entry.into()),
                ("spawn_id", spawn_id.into()),
            ],
        ),
        PrimaryKey::GameobjectSpawn { map_id, spawn_id } => write_members(
            out,
            &[("map_id", map_id.into()), ("spawn_id", spawn_id.into())],
        ),
        PrimaryKey::Form { form_id } => write_members(out, &[("form_id", form_id.into())]),
        PrimaryKey::FormSpell { form_id, spell_id } => write_members(
            out,
            &[("form_id", form_id.into()), ("spell_id", spell_id.into())],
        ),
        PrimaryKey::SpellForm { spell_id, form_id } => write_members(
            out,
            &[("spell_id", spell_id.into()), ("form_id", form_id.into())],
        ),
    }
}

fn write_members(out: &mut String, members: &[(&str, u64)]) {
    out.push('{');
    for (index, (name, value)) in members.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        write_json_string(out, name);
        out.push(':');
        out.push_str(&value.to_string());
    }
    out.push('}');
}

fn write_value(out: &mut String, value: &FieldValue) {
    out.push_str("{\"type\":");
    write_json_string(out, value.field_type().as_str());
    out.push_str(",\"value\":");
    out.push_str(&scalar_literal(value));
    out.push('}');
}

pub(crate) fn scalar_literal(value: &FieldValue) -> String {
    let mut out = String::new();
    match value {
        FieldValue::U8(n) => out.push_str(&n.to_string()),
        FieldValue::U16(n) => out.push_str(&n.to_string()),
        FieldValue::U32(n) => out.push_str(&n.to_string()),
        FieldValue::U64(n) => {
            out.push('"');
            out.push_str(&n.to_string());
            out.push('"');
        }
        FieldValue::I32(n) => out.push_str(&n.to_string()),
        FieldValue::F32(n) => write_f32(&mut out, *n),
        FieldValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        FieldValue::Str(s) => write_json_string(&mut out, s),
    }
    out
}

fn write_f32(out: &mut String, value: f32) {
    let text = value.to_string();
    out.push_str(&text);
    if !text.contains('.') {
        out.push_str(".0");
    }
}

pub(crate) fn write_json_string(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                use fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
