use super::*;
use serde_json::{Value, json};
use spacetimedb_lib::scheduler::ScheduleAt;
use spacetimedb_primitives::TableId;
use spacetimedb_sats::{
    AlgebraicType, AlgebraicValue, ProductValue, WithTypespace, de::DeserializeSeed,
    serde::SerdeDeserializer,
};
use spacetimedb_schema::schema::{Schema, TableSchema};

pub const START: u64 = 1_800_000_010_000_000;
pub const OPERATOR: [u64; 4] = [u64::from_le_bytes([1; 8]); 4];

#[derive(Deserialize, Default, Clone)]
#[serde(default, deny_unknown_fields)]
struct Step {
    call: String,
    args: Vec<Value>,
    connection: u128,
    ms: Option<u64>,
    expect: Expect,
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Expect {
    #[default]
    Commit,
    Error,
    Either,
}

/// Every kind that `build.py` traces, and the calls that changed only live rows and ended without a commit.
/// A silent one would hide a difference.
const TRACED: [&str; 15] = [
    "clear", "count", "delete", "deleted", "draw", "find", "id", "insert", "key", "read", "remove",
    "scan", "unsaved", "update", "upsert",
];

#[derive(Default)]
pub struct Summary {
    pub faults: faults::Faults,
    refused: arguments::Refused,
    names: BTreeSet<String>,
    counts: BTreeMap<String, [usize; 4]>,
    packets: usize,
    deliveries: usize,
    draws: usize,
    timers: usize,
    traced: BTreeMap<String, usize>,
}

impl Summary {
    pub fn trace(&mut self, lines: BTreeMap<String, usize>) {
        for (kind, lines) in lines {
            *self.traced.entry(kind).or_default() += lines;
        }
    }

    pub fn report(&self, full: bool) -> Result<()> {
        if self.counts.is_empty() {
            return Ok(());
        }
        let mut out = std::fs::File::create("coverage.tsv")?;
        writeln!(out, "reducer\tcalls\tcommit\tchanged\terror")?;
        for (name, [calls, commit, changed, errors]) in &self.counts {
            writeln!(out, "{name}\t{calls}\t{commit}\t{changed}\t{errors}")?;
        }
        let count = |i: usize| self.counts.values().filter(|v| v[i] > 0).count();
        println!(
            "{}/{} reducers, {} committed, {} changed rows, {} packets, {} deliveries, {} timers, {} draws",
            self.counts.len(),
            self.names.len(),
            count(1),
            count(2),
            self.packets,
            self.deliveries,
            self.timers,
            self.draws
        );
        println!("Native trace {:?}", self.traced);
        if full {
            let silent: Vec<_> = TRACED
                .iter()
                .filter(|kind| !self.traced.contains_key(**kind))
                .collect();
            ensure!(silent.is_empty(), "no trace of {silent:?}");
            let missing: Vec<_> = self
                .names
                .iter()
                .filter(|n| !self.counts.contains_key(*n))
                .collect();
            ensure!(
                missing.is_empty() && self.names.len() >= 865,
                "missing reducers {missing:?}"
            );
            let gameplay = std::fs::read_to_string("cases/gameplay.txt")?;
            let required = gameplay.lines().collect::<BTreeSet<_>>();
            ensure!(
                required.len() == 101,
                "expected 101 distinct gameplay names"
            );
            let weak = required
                .iter()
                .filter(|&&name| !self.counts.get(name).is_some_and(|v| v[2] > 0))
                .collect::<Vec<_>>();
            ensure!(weak.is_empty(), "no successful row change for {weak:?}");
            println!("All 101 required gameplay reducers changed rows");
            self.refused.finish()?;
            self.faults.finish()?;
        }
        Ok(())
    }
}

fn example(def: &ModuleDef, ty: &AlgebraicType, field: &str) -> Value {
    use AlgebraicType::*;
    match ty {
        Ref(r) => example(def, &def.typespace()[*r], field),
        Product(p) => Value::Array(
            p.elements
                .iter()
                .map(|e| {
                    example(
                        def,
                        &e.algebraic_type,
                        e.name.as_deref().unwrap_or_default(),
                    )
                })
                .collect(),
        ),
        Sum(s) => {
            let tag = usize::from(ty.is_option());
            json!([tag, example(def, &s.variants[tag].algebraic_type, field)])
        }
        Array(_) => json!([]),
        String => json!("Fixture"),
        Bool => json!(false),
        I256 | U256 => json!("0x01"),
        F32 | F64 => json!(0.0),
        _ if matches!(
            field,
            "id" | "guid" | "level" | "count" | "amount" | "race" | "class" | "scheduled_id"
        ) || field.ends_with("_guid")
            || field.ends_with("_count") =>
        {
            json!(1)
        }
        _ => json!(0),
    }
}

pub fn timer<'a>(def: &'a ModuleDef, name: &str) -> Option<&'a str> {
    def.tables()
        .find_map(|t| (&*t.schedule.as_ref()?.function_name == name).then_some(&*t.accessor_name))
}

fn steps(name: &str) -> Result<Vec<Step>> {
    std::fs::read_to_string(format!("cases/{name}.jsonl"))?
        .lines()
        .map(|line| Ok(serde_json::from_str(line)?))
        .collect()
}

fn group(def: &ModuleDef, name: &str) -> &'static str {
    if timer(def, name).is_some() {
        return "timer";
    }
    if name.starts_with("idc_") {
        return "peer";
    }
    if name.ends_with("_answered") {
        return "answer";
    }
    if name.starts_with("debug_") || name.starts_with("party_command_fixture_") {
        return "debug";
    }
    if name.starts_with("gw_") {
        return "gateway";
    }
    "operator"
}

const CUSTOM: &[&str] = &[
    "replay_waypoints",
    "replay_held",
    "replay_delete",
    "read_finished",
    "replay_connect",
    "replay_place",
    // Only native rules have what these probe.
    "debug_probe_special_word",
    "debug_probe_held_creates",
];

pub fn suite(def: &ModuleDef) -> Result<Vec<String>> {
    let mut names = std::fs::read_dir("cases")?
        .map(|file| Ok(file?.path()))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .map(|p| p.file_stem().unwrap().to_str().unwrap().to_string())
        .collect::<Vec<_>>();
    names.retain(|n| n != "pair");
    names.sort();
    for category in ["timer", "gateway", "operator", "peer", "answer", "debug"] {
        for i in (0..batch(def, category).len()).step_by(24) {
            names.push(format!("{category}-{i}"));
            if category == "peer" {
                names.push(format!("realm-{i}"));
                names.push(format!("world-{i}"));
            }
        }
    }
    Ok(names)
}

fn batch(def: &ModuleDef, category: &str) -> Vec<String> {
    let mut names = vec![];
    for reducer in def.reducers() {
        let name = &*reducer.name;
        if CUSTOM.contains(&name)
            || reducer.lifecycle.is_some()
            || name.starts_with("native_shard_")
            || matches!(
                name,
                "debug_world_sessions"
                    | "native_world_open"
                    | "native_world_peer"
                    | "native_world_adopt"
                    | "native_world_receive"
                    | "native_world_motion"
                    | "native_world_turns"
                    | "native_world_reply"
                    | "native_logon_open"
                    | "native_logon_receive"
            )
        {
            continue;
        }
        if group(def, name) == category {
            names.push(name.to_string());
        }
    }
    names.sort();
    names
}

fn scenario(def: &ModuleDef, case: &str) -> Result<Vec<Step>> {
    let Some((category, start)) = case
        .rsplit_once('-')
        .and_then(|(k, i)| Some((k, i.parse::<usize>().ok()?)))
    else {
        return steps(case);
    };
    let mut calls = steps("pair")?;
    let category = if matches!(category, "realm" | "world") {
        let peer = json!([format!("0x{}", "01".repeat(32))]);
        let role = usize::from(category == "world");
        calls.push(Step {
            call: "operator_add_peer_shard".into(),
            args: vec![peer.clone(), json!("Fixture")],
            ..Default::default()
        });
        calls.push(Step {
            call: "operator_set_shard_role".into(),
            args: vec![json!([0, [role, peer]])],
            ..Default::default()
        });
        "peer"
    } else {
        category
    };
    let samples: BTreeMap<String, Vec<Value>> =
        serde_json::from_str(&std::fs::read_to_string("cases/samples.json")?)?;
    for name in batch(def, category).into_iter().skip(start).take(24) {
        let reducer = def.reducer(name.as_str()).unwrap();
        let args = samples.get(&name).cloned().unwrap_or_else(|| {
            reducer
                .params
                .elements
                .iter()
                .map(|e| {
                    example(
                        def,
                        &e.algebraic_type,
                        e.name.as_deref().unwrap_or_default(),
                    )
                })
                .collect()
        });
        calls.push(Step {
            call: name,
            args,
            expect: Expect::Either,
            ..Default::default()
        });
    }
    calls.push(Step {
        call: "$pending".into(),
        ..Default::default()
    });
    Ok(calls)
}

fn schema(def: &ModuleDef, table: &str) -> Result<TableSchema> {
    let t = def
        .tables()
        .find(|t| &*t.accessor_name == table)
        .with_context(|| format!("unknown table {table}"))?;
    Ok(TableSchema::from_module_def(def, t, (), TableId::SENTINEL))
}

pub fn query<const N: usize>(
    def: &ModuleDef,
    rows: &Tables,
    table: &str,
    fields: [&str; N],
) -> Result<Vec<[u64; N]>> {
    let schema = schema(def, table)?;
    let columns = fields.map(|f| schema.get_column_id_by_name(f).unwrap());
    rows.get(table)
        .into_iter()
        .flatten()
        .map(|bytes| {
            let row = ProductValue::decode(&schema.row_type, &mut &bytes[..])?;
            Ok(columns.map(|c| match row.elements[c.0 as usize] {
                AlgebraicValue::U64(n) => n,
                AlgebraicValue::U32(n) => n.into(),
                AlgebraicValue::U8(n) => n.into(),
                AlgebraicValue::F32(n) => f32::from(n).to_bits().into(),
                AlgebraicValue::Bool(v) => v.into(),
                _ => panic!("unexpected column type on {table}"),
            }))
        })
        .collect()
}

pub fn arguments(def: &ModuleDef, name: &str, args: Vec<Value>) -> Result<Vec<u8>> {
    let reducer = def.reducer(name).context("unregistered reducer")?;
    let args = def
        .arg_seed_for(reducer)
        .deserialize(SerdeDeserializer::new(Value::Array(args)))
        .map_err(|e| anyhow::anyhow!("arguments for {name}: {}", e.0))?;
    Ok(bsatn::to_vec(&args)?)
}

pub fn row(def: &ModuleDef, table: &str, fields: Value) -> Result<Vec<u8>> {
    let schema = schema(def, table)?;
    let row = WithTypespace::new(def.typespace(), &schema.row_type)
        .deserialize(SerdeDeserializer::new(fields))
        .map_err(|e| anyhow::anyhow!("{table}: {}", e.0))?;
    Ok(bsatn::to_vec(&row)?)
}

struct Recording<'a> {
    pair: &'a mut Pair,
    summary: &'a mut Summary,
    now: u64,
    out: BufWriter<std::fs::File>,
}

impl Recording<'_> {
    fn frame(&mut self, input: Input, expected: Expect) -> Result<()> {
        let number = self.pair.calls + 1;
        let name = input.name();
        let observed = self
            .pair
            .run(&input)
            .with_context(|| format!("call {number} {name} at {}", self.now))?;
        self.summary
            .faults
            .observe(&self.pair.def, &input, &observed, &self.pair.rows)?;
        let error = observed.error.clone();
        ensure!(
            expected == Expect::Either || (expected == Expect::Error) == error.is_some(),
            "call {number} {name} unexpected result {error:?}"
        );
        let changed =
            error.is_none() && (!observed.inserted.is_empty() || !observed.deleted.is_empty());
        let mut reply = None;
        if let Input::Call(call) = &input
            && !call.undo
        {
            if !CUSTOM.contains(&name) {
                let counts = self.summary.counts.entry(name.into()).or_default();
                counts[0] += 1;
                counts[1] += usize::from(error.is_none());
                counts[2] += usize::from(changed);
                counts[3] += usize::from(error.is_some());
            }
            self.summary.packets += observed
                .inserted
                .get("game_native_packet")
                .map_or(0, Vec::len);
            self.summary.deliveries += observed.deliveries.values().map(Vec::len).sum::<usize>();
            self.summary.draws += observed.effects.iter().filter(|e| e.0 == "draw").count();
            for (name, rows) in observed.inserted.iter().chain(&observed.deleted) {
                if self
                    .pair
                    .def
                    .tables()
                    .any(|t| &*t.accessor_name == name && t.schedule.is_some())
                {
                    self.summary.timers += rows.len();
                }
            }
            if let Some(text) = error
                .as_deref()
                .and_then(|s| s.strip_prefix("native_reply:"))
            {
                let packets: Vec<(u16, Vec<u8>)> = serde_json::from_str(text)?;
                if !packets.is_empty() {
                    reply = Some((call.connection, bsatn::to_vec(&packets)?));
                }
            }
        }
        serde_json::to_writer(&mut self.out, &Frame::V1 { input, observed })?;
        writeln!(self.out)?;
        if let Some((connection, args)) = reply {
            self.now += 1;
            self.call("native_world_reply", connection, args, Expect::Commit)?;
        }
        Ok(())
    }

    fn call(
        &mut self,
        name: &str,
        connection: u128,
        args: Vec<u8>,
        expected: Expect,
    ) -> Result<()> {
        let host = name == "init"
            || timer(&self.pair.def, name).is_some()
            || name.starts_with("native_shard_")
            || name == "native_world_turns"
            || name.ends_with("_answered");
        let call = |now, undo| {
            Input::Call(Call {
                reducer: name.to_string(),
                sender: if host { [0; 4] } else { OPERATOR },
                connection,
                clock_micros: now,
                seed: now,
                args: args.clone(),
                undo,
            })
        };
        self.summary
            .refused
            .check(self.pair, name, connection, &args)?;
        // What the rules hold between calls must survive the undo of each reducer.
        if name != "init" {
            self.frame(call(self.now, true), Expect::Error)?;
            self.now += 1;
        }
        self.frame(call(self.now, false), expected)?;
        // The Host deletes the row of a finished timer, unless it repeats or the call changed it.
        if let Some(table) = timer(&self.pair.def, name).map(String::from)
            && self
                .timers(&table, true)?
                .iter()
                .any(|(_, row)| *row == args)
        {
            self.frame(Input::Finish { table, row: args }, Expect::Commit)?;
        }
        Ok(())
    }

    fn query<const N: usize>(&self, table: &str, fields: [&str; N]) -> Result<Vec<[u64; N]>> {
        query(&self.pair.def, &self.pair.rows, table, fields)
    }

    fn substitute(&self, arg: &mut Value) -> Result<()> {
        if let Some(args) = arg.as_array_mut() {
            for value in args {
                self.substitute(value)?;
            }
        }
        let Some(name) = arg.as_str() else {
            return Ok(());
        };
        let id = match name {
            "$actor" | "$character" => self
                .query("game_character", ["guid"])?
                .into_iter()
                .map(|r| r[0])
                .max(),
            "$account" => self
                .query("game_account", ["id"])?
                .into_iter()
                .map(|r| r[0])
                .max(),
            "$mail" => self
                .query("game_mail", ["id"])?
                .into_iter()
                .map(|r| r[0])
                .max(),
            "$instance" => self
                .query("game_instance", ["instance_id"])?
                .into_iter()
                .map(|r| r[0])
                .max(),
            "$corpse" => self
                .query("game_world_entity", ["guid", "entry", "dead"])?
                .into_iter()
                .filter(|r| r[1] == 620 && r[2] == 1)
                .map(|r| r[0])
                .max(),
            "$creature" => self
                .query("game_world_entity", ["guid", "entry", "dead"])?
                .into_iter()
                .filter(|r| r[1] == 620 && r[2] == 0)
                .map(|r| r[0])
                .max(),
            "$enemy" => self
                .query("game_world_entity", ["guid", "entry"])?
                .into_iter()
                .filter(|r| r[1] == 51000)
                .map(|r| r[0])
                .max(),
            "$slot" | "$blade" => self
                .query("game_item_instance", ["entry", "slot", "guid"])?
                .into_iter()
                .find(|r| r[0] == 5090050)
                .map(|r| if name == "$slot" { r[1] } else { r[2] }),
            _ => return Ok(()),
        }
        .with_context(|| format!("missing {name}"))?;
        *arg = if name == "$actor" {
            json!([id, null])
        } else {
            json!(id)
        };
        Ok(())
    }

    fn first_timer(&self, table: &str, once: bool) -> Result<Option<(u64, Vec<u8>)>> {
        Ok(self.timers(table, once)?.into_iter().min())
    }

    fn timers(&self, table: &str, once: bool) -> Result<Vec<(u64, Vec<u8>)>> {
        let Some(rows) = self.pair.rows.get(table) else {
            return Ok(vec![]);
        };
        let schema = schema(&self.pair.def, table)?;
        let col = schema
            .get_column_id_by_name("scheduled_at")
            .context("missing scheduled_at")?;
        let mut timers = vec![];
        for bytes in rows {
            let row = ProductValue::decode(&schema.row_type, &mut &bytes[..])?;
            let at = row.elements[col.0 as usize].clone();
            let due =
                match ScheduleAt::try_from(at).map_err(|_| anyhow::anyhow!("invalid schedule"))? {
                    ScheduleAt::Time(t) => t.to_micros_since_unix_epoch().max(0) as u64,
                    ScheduleAt::Interval(_) if once => continue,
                    ScheduleAt::Interval(t) => self.now + t.to_micros() as u64,
                };
            timers.push((due, bytes.clone()));
        }
        Ok(timers)
    }

    fn pending(&mut self) -> Result<()> {
        let mut pending = vec![];
        for t in self.pair.def.tables() {
            if let Some(schedule) = &t.schedule {
                if let Some((time, row)) = self.first_timer(&t.accessor_name, true)? {
                    if time <= self.now + 86_400_000_000 {
                        pending.push((
                            time,
                            schedule.function_name.to_string(),
                            t.accessor_name.to_string(),
                            row,
                        ));
                    }
                }
            }
        }
        pending.sort();
        for (due, name, table, row) in pending {
            if self
                .first_timer(&table, true)?
                .is_some_and(|(_, current)| current == row)
            {
                self.now = self.now.max(due);
                self.call(&name, 0, row, Expect::Either)?;
            }
        }
        Ok(())
    }

    fn insert(&mut self, name: &str, fields: Value) -> Result<()> {
        let row = row(&self.pair.def, name, fields)?;
        self.frame(
            Input::Insert {
                table: name.into(),
                row,
            },
            Expect::Commit,
        )
    }

    fn step(&mut self, mut step: Step) -> Result<()> {
        for arg in &mut step.args {
            self.substitute(arg)?;
        }
        if step.call == "$load" {
            let rows = step.args.pop().context("missing rows")?;
            let rows: Vec<Value> = serde_json::from_value(rows)?;
            let table = step.args[1].as_str().unwrap();
            let mut bytes = (rows.len() as u32).to_le_bytes().to_vec();
            for fields in rows {
                bytes.extend(row(&self.pair.def, table, fields)?);
            }
            // LoadMode::Insert
            step.args.extend([json!([1, []]), json!(bytes)]);
            step.call = "load_rows".into();
        }
        let name = step.call.as_str();
        match name {
            "$pair" => {
                for s in steps("pair")? {
                    self.step(s)?;
                }
                return Ok(());
            }
            "$pending" => return self.pending(),
            "$insert" => return self.insert(step.args[0].as_str().unwrap(), step.args[1].clone()),
            "$finish" => {
                let table = step.args[0].as_str().unwrap().to_string();
                let row = self.pair.rows[&table][0].clone();
                return self.frame(Input::Finish { table, row }, Expect::Commit);
            }
            "$battleground" => {
                self.insert(
                    "game_battleground_template",
                    json!([2, 489, 1, 10, 1, 60, 0, 0, 0, 0, 769, 770, 0.0, 0.0, 0]),
                )?;
                self.insert(
                    "game_graveyard",
                    json!([769, 489, 1519.0, 1481.0, 352.0, 0.0, "Fixture"]),
                )?;
                return self.insert(
                    "game_graveyard",
                    json!([770, 489, 933.0, 1434.0, 346.0, 0.0, "Fixture"]),
                );
            }
            "$stock" => {
                let name = "game_item_template";
                let mut item = self.pair.rows[name]
                    .iter()
                    .find(|r| r.starts_with(&5090050u32.to_le_bytes()))
                    .context("missing vendor fixture")?
                    .clone();
                for entry in step.args {
                    let entry: u32 = serde_json::from_value(entry)?;
                    if !self.pair.rows[name]
                        .iter()
                        .any(|r| r.starts_with(&entry.to_le_bytes()))
                    {
                        item[..4].copy_from_slice(&entry.to_le_bytes());
                        self.frame(
                            Input::Insert {
                                table: name.into(),
                                row: item.clone(),
                            },
                            Expect::Commit,
                        )?;
                    }
                }
                return Ok(());
            }
            "$balance" => {
                let coins = self
                    .query("game_character", ["guid", "money"])?
                    .into_iter()
                    .find(|r| r[0] == 1)
                    .context("missing sender")?[1];
                let letters = self
                    .query("game_mail", ["id", "money"])?
                    .into_iter()
                    .filter(|r| r[1] == 100)
                    .map(|r| r[0])
                    .collect::<BTreeSet<_>>();
                ensure!(
                    json!([coins, letters.len()]) == Value::Array(step.args),
                    "sender has {coins} copper and {} payments",
                    letters.len()
                );
                return Ok(());
            }
            "$rows" => {
                let table = step.args[0].as_str().unwrap();
                let count = self.pair.rows.get(table).map_or(0, Vec::len);
                ensure!(json!(count) == step.args[1], "{table} has {count} rows");
                return Ok(());
            }
            "$restart" => {
                let tables = self
                    .pair
                    .def
                    .tables()
                    .filter(|t| t.name.starts_with("volatile_"))
                    .map(|t| t.accessor_name.to_string())
                    .collect();
                self.frame(Input::Restart { tables }, Expect::Commit)?;
                return self.step(Step {
                    call: "native_shard_start".into(),
                    ..Default::default()
                });
            }
            _ => {}
        }
        self.now += step.ms.unwrap_or(10) * 1000;
        let def = &self.pair.def;
        if matches!(name, "native_shard_start" | "native_shard_publish") {
            step.args = vec![json!(
                def.tables()
                    .map(|t| &*t.name)
                    .filter(|n| n.starts_with("volatile_"))
                    .collect::<BTreeSet<_>>()
            )];
        }
        if let Some(table) = timer(def, name) {
            if let Some((_, args)) = self.first_timer(table, false)? {
                return self.call(name, 0, args, step.expect);
            }
        }
        let args = arguments(def, name, step.args)?;
        self.call(name, step.connection, args, step.expect)
    }
}

pub fn record(pair: &mut Pair, case: &str, summary: &mut Summary) -> Result<()> {
    ensure!(
        case.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
        "invalid fixture name"
    );
    if summary.names.is_empty() {
        summary.names = pair
            .def
            .reducers()
            .filter(|r| !CUSTOM.contains(&&*r.name))
            .map(|r| r.name.to_string())
            .collect();
    }
    let calls = scenario(&pair.def, case)?;
    std::fs::create_dir_all("recordings")?;
    let file = std::fs::File::create(format!("recordings/{case}.jsonl"))?;
    let mut recording = Recording {
        pair,
        summary,
        out: BufWriter::new(file),
        now: START,
    };
    recording.call("init", 0, vec![], Expect::Commit)?;
    for step in calls {
        let name = step.call.clone();
        recording
            .step(step)
            .with_context(|| format!("fixture {name}"))?;
    }
    serde_json::to_writer(
        &mut recording.out,
        &Frame::End {
            steps: recording.pair.calls,
        },
    )?;
    writeln!(recording.out)?;
    recording.out.flush()?;
    Ok(())
}
