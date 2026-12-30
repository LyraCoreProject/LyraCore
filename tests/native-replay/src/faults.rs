// Check each diagnosis so an unrelated failure cannot pass the self-test.
use super::*;
use spacetimedb_primitives::TableId;
use spacetimedb_sats::{AlgebraicValue, ProductValue, bsatn::ToBsatn};
use spacetimedb_schema::schema::{Schema, TableSchema};

#[derive(Default)]
pub struct Faults(BTreeSet<&'static str>);

impl Faults {
    pub fn finish(&self) -> Result<()> {
        ensure!(self.0.len() == 20, "only caught these faults: {:?}", self.0);
        println!("Caught all {} planted faults", self.0.len());
        Ok(())
    }

    fn check(&mut self, name: &'static str, expected: &str, result: Result<()>) -> Result<()> {
        let error = result
            .err()
            .with_context(|| format!("missed fault {name}"))?;
        ensure!(
            error.to_string().contains(expected),
            "wrong diagnosis for {name}: {error}"
        );
        self.0.insert(name);
        Ok(())
    }

    /// The Host deleted a row of this table and did not tell the rules.
    pub fn untold(&mut self, table: &'static str, result: Result<()>) -> Result<()> {
        let result = result.map_err(|error| anyhow::anyhow!("{error:#}"));
        self.check(table, "read_finished", result)
    }

    pub fn observe(
        &mut self,
        def: &ModuleDef,
        input: &Input,
        clean: &Observed,
        rows: &Tables,
    ) -> Result<()> {
        if self.0.len() >= 18 {
            return Ok(());
        }
        let mut test = |name, expected: &str, change: fn(&mut Observed)| -> Result<()> {
            if self.0.contains(name) {
                return Ok(());
            }
            let mut bad = clean.clone();
            change(&mut bad);
            self.check(name, expected, compare::results(def, clean, &bad))
        };
        if clean.error.is_some() {
            test("refusal", "error text", |o| {
                o.error.as_mut().unwrap().push('!')
            })?;
        }
        if !clean.ids.is_empty() {
            test("allocation", "ID 0", |o| o.ids[0].1 += 1)?;
        }
        if clean.effects.iter().any(|e| e.0 == "draw") {
            test("draw", "draw", |o| {
                o.effects.iter_mut().find(|e| e.0 == "draw").unwrap().2[0] ^= 1
            })?;
        }
        if clean.deliveries.values().any(|ids| ids.len() > 1) {
            test("packet order", "packet 0", |o| {
                o.deliveries
                    .values_mut()
                    .find(|ids| ids.len() > 1)
                    .unwrap()
                    .swap(0, 1)
            })?;
        }
        if (clean.inserted.get("game_native_packet")).is_some_and(|rows| rows.len() > 1) {
            test("event order", "insert row 0 game_native_packet", |o| {
                o.inserted.get_mut("game_native_packet").unwrap().swap(0, 1)
            })?;
        }
        if clean.inserted.contains_key("game_native_packet") {
            test("receiver", "game_native_packet.audience", |o| {
                o.inserted.get_mut("game_native_packet").unwrap()[0][9] ^= 1
            })?;
            test(
                "authentication",
                "game_native_packet.authentication_complete",
                |o| {
                    *o.inserted.get_mut("game_native_packet").unwrap()[0]
                        .last_mut()
                        .unwrap() ^= 1
                },
            )?;
        }
        if clean.inserted.contains_key("game_native_logon_reaper") {
            test("arm", "game_native_logon_reaper", |o| {
                o.inserted.remove("game_native_logon_reaper");
            })?;
        }
        if clean.deleted.contains_key("game_native_member_stats") {
            test("cancel", "game_native_member_stats", |o| {
                o.deleted.get_mut("game_native_member_stats").unwrap().pop();
            })?;
        }
        if input.name() == "replay_delete" {
            test("range deletion", "remove game_creature_waypoint", |o| {
                let n = &mut o.effects.iter_mut().find(|e| e.0 == "remove").unwrap().2;
                assert_eq!(n[0], 2);
                n[0] = 1;
            })?;
            test("reversed scan", "read game_creature_waypoint", |o| {
                let first = o
                    .effects
                    .iter()
                    .position(|e| e.0 == "read" && e.1 == "game_creature_waypoint")
                    .unwrap();
                o.effects[first..first + 4].reverse();
            })?;
        }

        for (name, table, trigger) in [
            ("index", "game_character.guid index", true),
            ("chat", "game_chat_channel_member", true),
            (
                "undo",
                "game_creature_tick_cursor",
                input.name() == "replay_delete" && clean.error.is_some(),
            ),
            (
                "missing mail",
                "game_mail",
                matches!(input, Input::Restart { .. }),
            ),
            (
                "duplicate item",
                "game_item_instance",
                matches!(input, Input::Restart { .. }),
            ),
            (
                "wrong XP",
                "game_character",
                matches!(input, Input::Restart { .. }),
            ),
            (
                "one-sided trade",
                "game_item_instance",
                input.name() == "gw_accept_trade"
                    && clean.inserted.contains_key("game_item_instance"),
            ),
        ] {
            if self.0.contains(name) || !trigger || !rows.contains_key(table) {
                continue;
            }
            let mut bad = rows.clone();
            let values = bad.get_mut(table).unwrap();
            let expected = match name {
                "duplicate item" => {
                    values.push(values[0].clone());
                    table
                }
                "one-sided trade" => {
                    let sold = &clean.inserted[table][0];
                    let row = values
                        .iter_mut()
                        .find(|row| *row == sold)
                        .context("traded item missing")?;
                    row.clone_from(&clean.deleted[table][0]);
                    "owner_guid"
                }
                "wrong XP" => {
                    let field = "xp";
                    let schema = TableSchema::from_module_def(
                        def,
                        def.tables().find(|t| &*t.accessor_name == table).unwrap(),
                        (),
                        TableId::SENTINEL,
                    );
                    let index = schema.get_column_id_by_name(field).unwrap().0 as usize;
                    let mut row = ProductValue::decode(&schema.row_type, &mut &values[0][..])?;
                    let AlgebraicValue::U32(xp) = &mut row.elements[index] else {
                        bail!("unexpected XP type");
                    };
                    *xp += 1;
                    values[0] = row.to_bsatn_vec()?;
                    field
                }
                _ => {
                    values.pop();
                    table
                }
            };
            self.check(name, expected, compare::tables(def, "snapshot", rows, &bad))?;
        }
        Ok(())
    }
}
