use std::collections::BTreeMap;
use std::sync::Mutex;

use lyracore_package_delta::{packed_spell_effect_id, FieldValue, Table};

use lyracore_shared::import_sql::canonical;

use crate::load::{Row, Value};
pub(crate) use crate::spell_rows::{GameSpell, GameSpellEffect};

/// `columns` named as one `load_rows` row. The Base Snapshot keeps the Rust field names, such as
/// `p0`, which SpacetimeDB 2.14 publishes as `p_0`.
fn named_row(columns: Vec<(&'static str, FieldValue)>) -> Row {
    columns.into_iter().fold(Row::new(), |row, (name, value)| {
        row.with(published_name(name), field_value(value))
    })
}

// Leaks one published name per snapshot column, so the many rows share it.
fn published_name(name: &'static str) -> &'static str {
    static NAMES: Mutex<BTreeMap<&'static str, &'static str>> = Mutex::new(BTreeMap::new());
    NAMES
        .lock()
        .expect("naming a column does not panic")
        .entry(name)
        .or_insert_with(|| canonical(name).leak())
}

fn field_value(value: FieldValue) -> Value {
    match value {
        FieldValue::U8(n) => n.into(),
        FieldValue::U16(n) => n.into(),
        FieldValue::U32(n) => n.into(),
        FieldValue::U64(n) => n.into(),
        FieldValue::I32(n) => n.into(),
        FieldValue::F32(x) => x.into(),
        FieldValue::Bool(b) => b.into(),
        FieldValue::Str(text) => text.into(),
    }
}

const SNAPSHOT_VERSION: u32 = 1;

impl GameSpell {
    /// The `game_spell` row this header stores.
    pub(crate) fn load_row(&self) -> Row {
        named_row(self.columns())
    }
}

impl GameSpellEffect {
    pub(crate) fn row_id(&self) -> u64 {
        packed_spell_effect_id(self.spell_id, self.effect_index)
    }

    /// The `game_spell_effect` row this effect stores.
    pub(crate) fn load_row(&self) -> Row {
        named_row(self.columns()).with("id", self.row_id())
    }
}

#[derive(serde::Serialize)]
pub(crate) struct ReagentRow {
    pub id: u64,
    pub spell_id: u32,
    pub item_entry: u32,
    pub count: u32,
}

impl ReagentRow {
    pub(crate) fn load_row(&self) -> Row {
        Row::new()
            .with("id", self.id)
            .with("spell_id", self.spell_id)
            .with("item_entry", self.item_entry)
            .with("count", self.count)
    }
}

#[derive(serde::Serialize)]
pub(crate) struct AiMetadataRow {
    pub spell_id: u32,
    pub exclude_caster: bool,
    pub aura_1: u32,
    pub aura_2: u32,
    pub aura_3: u32,
    pub effect_delay: u8,
    pub later_source: bool,
}

impl AiMetadataRow {
    pub(crate) fn load_row(&self) -> Row {
        Row::new()
            .with("spell_id", self.spell_id)
            .with("exclude_caster", self.exclude_caster)
            .with("aura_1", self.aura_1)
            .with("aura_2", self.aura_2)
            .with("aura_3", self.aura_3)
            .with("effect_delay", self.effect_delay)
            .with("later_source", self.later_source)
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TrainerRow {
    pub id: u64,
    pub trainer_entry: u32,
    pub spell_id: u32,
    pub cost: u32,
    pub required_level: u8,
    pub learn_skill_line: u32,
    pub learn_skill_cap: u32,
    #[serde(default)]
    pub required_skill: u32,
    #[serde(default)]
    pub required_skill_value: u32,
}

impl TrainerRow {
    pub(crate) fn load_row(&self) -> Row {
        Row::new()
            .with("id", self.id)
            .with("trainer_entry", self.trainer_entry)
            .with("spell_id", self.spell_id)
            .with("cost", self.cost)
            .with("required_level", self.required_level)
            .with("learn_skill_line", self.learn_skill_line)
            .with("learn_skill_cap", self.learn_skill_cap)
            .with("required_skill", self.required_skill)
            .with("required_skill_value", self.required_skill_value)
    }
}

#[derive(Default)]
pub(crate) struct SpellRows {
    pub(crate) headers: Vec<GameSpell>,
    pub(crate) effects: Vec<GameSpellEffect>,
    // Fishing markers replace the source effects at the same id, which the plan drops.
    pub(crate) fishing: Vec<GameSpellEffect>,
    pub(crate) tools: Vec<(u32, [u32; 2])>,
    pub(crate) reagents: Vec<ReagentRow>,
    pub(crate) eventai_metadata: Vec<AiMetadataRow>,
    pub(crate) follow_ups: Vec<(u32, u32)>,
    pub(crate) area_modes: Vec<(u32, u8, u8)>,
    pub(crate) trainers: Vec<TrainerRow>,
    pub(crate) forms: crate::spell_form::FormRows,
}

impl SpellRows {
    pub(crate) fn resolved_effects(&self) -> BTreeMap<u64, &GameSpellEffect> {
        let mut resolved = BTreeMap::new();
        for row in self.effects.iter().chain(&self.fishing) {
            resolved.insert(row.row_id(), row);
        }
        resolved
    }

    fn resolved_headers(&self) -> BTreeMap<u32, &GameSpell> {
        self.headers.iter().map(|row| (row.spell_id, row)).collect()
    }
}

pub(crate) fn write_snapshot(rows: &SpellRows) -> String {
    let mut out = format!("{{\"version\":{SNAPSHOT_VERSION},\"game_spell\":[");
    for (index, header) in rows.resolved_headers().values().enumerate() {
        if index > 0 {
            out.push(',');
        }
        write_row(&mut out, Table::Spell, header.columns());
    }
    out.push_str("],\"game_spell_effect\":[");
    for (index, effect) in rows.resolved_effects().values().enumerate() {
        if index > 0 {
            out.push(',');
        }
        write_row(&mut out, Table::SpellEffect, effect.columns());
    }
    out.push_str("]}");
    out
}

/// The columns a Datascript may claim, with the keys that name the row.
fn snapshot_columns(
    table: Table,
    columns: Vec<(&'static str, FieldValue)>,
) -> impl Iterator<Item = (&'static str, FieldValue)> {
    columns
        .into_iter()
        .filter(move |(name, _)| !table.unclaimable_columns().contains(name))
}

fn write_row(out: &mut String, table: Table, columns: Vec<(&'static str, FieldValue)>) {
    out.push('{');
    for (index, (name, value)) in snapshot_columns(table, columns).enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push('"');
        out.push_str(name);
        out.push_str("\":");
        out.push_str(&value.to_string());
    }
    out.push('}');
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn header(spell_id: u32, name: &str) -> GameSpell {
        GameSpell {
            spell_id,
            name: name.to_owned(),
            cost: 30,
            cast_time_ms: 2500,
            gcd_ms: 1500,
            range_yd: 35,
            duration_ms: 8000,
            school_mask: 4,
            dispel_type: 1,
            aura_interrupt: 1,
            spell_level: 1,
            is_negative: true,
            family_name: 3,
            family_flags: 18_446_744_073_709_551_615,
            max_duration_ms: 8000,
            equipped_item_class: -1,
            gcd_category: 133,
            interrupt_flags: 0x0F,
            prevention_type: 1,
            max_affected_targets: 5,
            speed_yps: 24.0,
            ..Default::default()
        }
    }

    fn effect(spell_id: u32, effect_index: u8) -> GameSpellEffect {
        GameSpellEffect {
            spell_id,
            effect_index,
            kind: 2,
            base_points: 14,
            die_sides: 4,
            target: 1,
            radius_yd: 12.5,
            p0_kind: 255,
            bonus_coefficient: -1.0,
            ..Default::default()
        }
    }

    #[test]
    fn the_snapshot_names_every_claimable_column_of_both_tables() {
        let names = |table, columns| {
            snapshot_columns(table, columns)
                .map(|(name, _)| name)
                .collect::<Vec<_>>()
        };
        let header_names = names(Table::Spell, header(133, "Fireball").columns());
        let effect_names = names(Table::SpellEffect, effect(133, 0).columns());

        let mut expected_header = vec!["spell_id"];
        expected_header.extend(Table::Spell.columns().iter().map(|c| c.name));
        let mut expected_effect = vec!["spell_id", "effect_index"];
        expected_effect.extend(Table::SpellEffect.columns().iter().map(|c| c.name));

        assert_eq!(header_names, expected_header);
        assert_eq!(effect_names, expected_effect);
    }

    #[test]
    fn an_effect_row_derives_its_packed_key_rather_than_carrying_one() {
        assert_eq!(effect(133, 2).row_id(), (133 << 2) | 2);
    }

    #[test]
    fn a_stored_row_names_the_columns_the_snapshot_omits_by_their_published_names() {
        let mut spell = header(133, "Fireball");
        spell.max_duration_ms = 13000;
        let row = spell.load_row();
        assert_eq!(row.get("max_duration_ms"), Some(&Value::Int(13000)));
        assert_eq!(row.get("family_flags"), Some(&Value::Int(u64::MAX.into())));

        let mut effect = effect(133, 0);
        effect.points_per_combo = 3.5;
        effect.p0_kind = 4;
        let row = effect.load_row();
        assert_eq!(row.get("id"), Some(&Value::Int(133 << 2)));
        assert_eq!(row.get("points_per_combo"), Some(&Value::Float(3.5)));
        assert_eq!(row.get("p_0_kind"), Some(&Value::Int(4)));
        assert_eq!(row.get("p0_kind"), None);
    }

    #[test]
    fn the_snapshot_writes_an_unsigned_64_bit_value_as_a_decimal_string() {
        let rows = SpellRows {
            headers: vec![header(133, "Fireball")],
            ..SpellRows::default()
        };

        let json = write_snapshot(&rows);

        assert!(
            json.contains(r#""family_flags":"18446744073709551615""#),
            "{json}"
        );
        assert!(json.contains(r#""name":"Fireball""#), "{json}");
        assert!(json.contains(r#""is_negative":true"#), "{json}");
    }

    #[test]
    fn a_float_column_always_carries_a_decimal_point() {
        let rows = SpellRows {
            effects: vec![effect(133, 0)],
            ..SpellRows::default()
        };

        let json = write_snapshot(&rows);

        assert!(json.contains(r#""per_level":0.0"#), "{json}");
        assert!(json.contains(r#""radius_yd":12.5"#), "{json}");
    }

    #[test]
    fn rows_are_primary_key_sorted_whatever_order_they_arrived_in() {
        let rows = SpellRows {
            headers: [133_u32, 6, 400]
                .into_iter()
                .map(|id| header(id, "spell"))
                .collect(),
            effects: [(133_u32, 2_u8), (6, 0), (133, 0)]
                .into_iter()
                .map(|(spell, index)| effect(spell, index))
                .collect(),
            ..SpellRows::default()
        };

        let json = write_snapshot(&rows);

        let spells: Vec<&str> = json
            .match_indices(r#"{"spell_id":"#)
            .map(|(_, s)| s)
            .collect();
        assert_eq!(spells.len(), 6);
        assert!(
            json.find(r#""spell_id":6,"name""#) < json.find(r#""spell_id":133,"name""#),
            "{json}"
        );
        assert!(
            json.find(r#""spell_id":133,"effect_index":0"#)
                < json.find(r#""spell_id":133,"effect_index":2"#),
            "{json}"
        );
    }

    #[test]
    fn a_curated_fishing_marker_replaces_the_row_it_lands_on() {
        let mut marker = effect(7620, 0);
        marker.kind = 0x1C;
        let rows = SpellRows {
            effects: vec![effect(7620, 0)],
            fishing: vec![marker],
            ..SpellRows::default()
        };

        let json = write_snapshot(&rows);

        assert_eq!(json.matches(r#""spell_id":7620"#).count(), 1, "{json}");
        assert!(json.contains(r#""effect_index":0,"kind":28"#), "{json}");
    }

    #[test]
    fn an_empty_snapshot_is_still_a_snapshot() {
        assert_eq!(
            write_snapshot(&SpellRows::default()),
            r#"{"version":1,"game_spell":[],"game_spell_effect":[]}"#
        );
    }
}
