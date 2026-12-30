//! Counts what native rules read. The clock is fixed, so the same rules count the same in every run.
//! This is a debug build: its speed means nothing.
use super::cases::{OPERATOR, START, arguments, query, row, timer};
use super::*;
use serde_json::{Value, json};

const KINDS: [&str; 4] = ["lookups", "rows", "Host lookups", "Host rows"];
const LIMITS: &str = "cases/reads.json";
/// How far a new limit is above the count, so that a small change to a rule passes.
const MARGIN: f64 = 1.02;
const ROUND: u64 = 500_000;
const WARM: usize = 20;
const CMSG_PLAYER_LOGIN: u32 = 0x3d;
const CMSG_COMPLETE_CINEMATIC: u32 = 0xfc;
const CMSG_SET_ACTIVE_MOVER: u32 = 0x26a;

/// What one call did, and which tables the Host read for it, with the number of rows.
pub struct Played {
    pub observed: Observed,
    host_reads: Vec<(String, u64)>,
}

/// What some calls read of each table, in the order of `KINDS`. The Host serves the last two.
#[derive(Default)]
pub struct Reads {
    calls: usize,
    tables: BTreeMap<String, [i64; 4]>,
}

fn round_up(count: f64) -> f64 {
    (count * 10.).ceil() / 10.
}

impl Reads {
    pub fn one(played: &Played) -> Self {
        let mut reads = Self::default();
        reads.add(played);
        reads
    }

    pub fn add(&mut self, played: &Played) {
        self.calls += 1;
        let mut count = |table: &str, kind: usize, n: i64| {
            self.tables.entry(table.into()).or_default()[kind] += n;
        };
        for (op, table, value) in &played.observed.effects {
            match op.as_str() {
                "scan" | "count" => count(table, 0, 1),
                "read" => count(table, 1, 1),
                "find" => {
                    count(table, 0, 1);
                    // The BSATN tag of `Some`.
                    count(table, 1, i64::from(value[0] == 0));
                }
                _ => {}
            }
        }
        for (table, rows) in &played.host_reads {
            count(table, 2, 1);
            count(table, 3, *rows as i64);
        }
    }

    /// What a larger Group adds to a smaller one.
    pub fn beyond(&self, small: &Self) -> Self {
        let mut tables = self.tables.clone();
        for (table, less) in &small.tables {
            let counts = tables.entry(table.clone()).or_default();
            *counts = std::array::from_fn(|kind| counts[kind] - less[kind]);
        }
        Self { calls: 1, tables }
    }

    fn per_call(&self, count: i64) -> f64 {
        round_up(count as f64 / self.calls as f64)
    }

    fn counts(&self) -> [f64; 4] {
        std::array::from_fn(|kind| {
            self.per_call(self.tables.values().map(|counts| counts[kind]).sum())
        })
    }
}

/// Prints every count, and fails when one is above its limit.
pub fn check(found: &[(&str, Reads)]) -> Result<()> {
    let limits: BTreeMap<String, BTreeMap<String, f64>> =
        serde_json::from_str(&std::fs::read_to_string(LIMITS)?)?;
    let mut over = Vec::new();
    for (name, reads) in found {
        let counts = reads.counts();
        let limit = |kind| limits.get(*name)?.get(kind).copied();
        println!(
            "{name} (calls: {}), by table: {}",
            reads.calls,
            KINDS.join(", ")
        );
        let mut tables: Vec<_> = reads.tables.iter().collect();
        tables.sort_by_key(|(table, counts)| (std::cmp::Reverse(**counts), *table));
        for (table, counts) in tables {
            let counts = counts.map(|count| format!("{:>8.1}", reads.per_call(count)));
            println!("  {} {table}", counts.concat());
        }
        let mut passed = true;
        for (kind, count) in KINDS.into_iter().zip(counts) {
            let limit = limit(kind);
            passed &= limit.is_some_and(|limit| count <= limit);
            let limit = limit.map_or("none".into(), |limit| limit.to_string());
            println!("  {name}: {count} {kind}, limit {limit}");
        }
        if !passed {
            let line = KINDS.into_iter().zip(counts);
            let line: Vec<_> = line
                .map(|(kind, n)| format!("\"{kind}\": {}", round_up(n * MARGIN)))
                .collect();
            over.push(format!("  \"{name}\": {{{}}},", line.join(", ")));
        }
    }
    ensure!(
        over.is_empty(),
        "over a limit. To find the new read, compare the tables above with those of the last run on \
         `native-rules`. If a rule needs the read, put these lines into tests/native-replay/{LIMITS}, and \
         name the rule and both counts in the pull request:\n{}",
        over.join("\n")
    );
    ensure!(
        found.len() == limits.len(),
        "{LIMITS} names an action that this run does not count"
    );
    Ok(())
}

/// A Shard with the seeded test world, played by the native rules alone.
pub struct World {
    pub def: ModuleDef,
    native: native::Native,
    now: u64,
}

impl World {
    pub fn open(host: &native::Host) -> Result<Self> {
        let mut world = Self {
            def: host.def()?,
            native: native::Native::open(host, &host.schema()?)?,
            now: START,
        };
        world.send("init", [0; 4], 0, vec![])?;
        let live = world.def.tables().map(|table| &*table.name);
        let live: BTreeSet<_> = live.filter(|name| name.starts_with("volatile_")).collect();
        let live = arguments(&world.def, "native_shard_start", vec![json!(live)])?;
        world.send("native_shard_start", [0; 4], 0, live)?;
        world.call("claim_operator", vec![])?;
        world.call("install_guid_range", vec![json!(0)])?;
        world.call("debug_seed_scenario_fixtures", vec![])?;
        // Without its map, each login moves the home of the Character.
        world.insert(
            "game_map",
            json!([
                0,
                "Azeroth",
                "Eastern Kingdoms",
                0,
                0,
                0,
                0,
                0,
                -1,
                0.0,
                0.0,
                ""
            ]),
        )?;
        Ok(world)
    }

    fn send(
        &mut self,
        name: &str,
        sender: [u64; 4],
        connection: u64,
        args: Vec<u8>,
    ) -> Result<Played> {
        self.now += 100;
        let observed = self.native.step(&Input::Call(Call {
            reducer: name.into(),
            sender,
            connection: connection.into(),
            clock_micros: self.now,
            seed: self.now,
            args,
            undo: false,
        }))?;
        ensure!(observed.error.is_none(), "{name}: {:?}", observed.error);
        let host_reads = self.native.host_reads.iter();
        let host_reads = host_reads.map(|&(table, rows)| (self.native.table_name(table), rows));
        Ok(Played {
            host_reads: host_reads.collect(),
            observed,
        })
    }

    /// Calls a reducer as the Operator.
    pub fn call(&mut self, name: &str, args: Vec<Value>) -> Result<Played> {
        let args = arguments(&self.def, name, args)?;
        self.send(name, OPERATOR, 0, args)
    }

    /// Sends a message of the Character's client.
    pub fn message(&mut self, guid: u64, opcode: u32, body: Vec<u8>) -> Result<Played> {
        self.client(
            "native_world_receive",
            guid,
            vec![json!(opcode), json!(body)],
        )
        .with_context(|| format!("message {opcode:#x} of Character {guid:#x}"))
    }

    fn client(&mut self, name: &str, guid: u64, args: Vec<Value>) -> Result<Played> {
        let args = arguments(&self.def, name, args)?;
        self.send(name, OPERATOR, guid, args)
    }

    pub fn insert(&mut self, table: &str, fields: Value) -> Result<()> {
        let row = row(&self.def, table, fields)?;
        let table = table.into();
        self.native.step(&Input::Insert { table, row }).map(drop)
    }

    pub fn wait(&mut self, micros: u64) {
        self.now += micros;
    }

    /// Runs the first timer of a scheduled reducer.
    pub fn fire(&mut self, name: &str) -> Result<Played> {
        let table = timer(&self.def, name).context("not a scheduled reducer")?;
        let rows = self.native.snapshot()?;
        let timer = rows.get(table).and_then(|timers| timers.first());
        let timer = timer.with_context(|| format!("no timer for {name}"))?;
        self.send(name, [0; 4], 0, timer.clone())
    }

    pub fn round(&mut self) -> Result<Played> {
        self.now += ROUND;
        self.fire("tick_creatures")
    }

    /// Counts this many creature rounds, after some that nobody counts.
    pub fn rounds(&mut self, counted: usize) -> Result<Reads> {
        for _ in 0..WARM {
            self.round()?;
        }
        let mut reads = Reads::default();
        for _ in 0..counted {
            reads.add(&self.round()?);
        }
        Ok(reads)
    }

    pub fn rows<const N: usize>(
        &mut self,
        table: &str,
        fields: [&str; N],
    ) -> Result<Vec<[u64; N]>> {
        query(&self.def, &self.native.snapshot()?, table, fields)
    }

    /// Creates a Character, by default where its race starts, and connects a client to it.
    pub fn connect(&mut self, name: &str, class: u8, place: Option<[f32; 2]>) -> Result<u64> {
        let secret = json!(vec![0; 32]);
        let account = vec![json!(name.to_uppercase()), secret.clone(), secret];
        let account = self.call("provision_account", account)?;
        let [account] = query(
            &self.def,
            &account.observed.inserted,
            "game_account",
            ["id"],
        )?[0];
        let mut fields = vec![json!(account), json!(name), json!(1), json!(class)];
        fields.resize(10, json!(0));
        let character = self.call("create_character", fields)?;
        let [guid] = query(
            &self.def,
            &character.observed.inserted,
            "game_character",
            ["guid"],
        )?[0];
        if let Some([x, y]) = place {
            self.call("replay_place", vec![json!(guid), json!(x), json!(y)])?;
        }
        self.client("replay_connect", guid, vec![json!(account)])?;
        Ok(guid)
    }

    pub fn log_in(&mut self, guid: u64) -> Result<Played> {
        let body = guid.to_le_bytes().to_vec();
        let entry = self.message(guid, CMSG_PLAYER_LOGIN, body.clone())?;
        self.message(guid, CMSG_COMPLETE_CINEMATIC, vec![])?;
        self.message(guid, CMSG_SET_ACTIVE_MOVER, body)?;
        self.position(guid)?;
        Ok(entry)
    }

    pub fn enter(&mut self, name: &str, class: u8, place: Option<[f32; 2]>) -> Result<u64> {
        let guid = self.connect(name, class, place)?;
        self.log_in(guid)?;
        Ok(guid)
    }

    pub fn position(&mut self, guid: u64) -> Result<[f32; 3]> {
        let units = self.rows("game_world_entity", ["guid", "x", "y", "z"])?;
        let unit = units.into_iter().find(|unit| unit[0] == guid);
        let [_, at @ ..] = unit.with_context(|| format!("{guid:#x} is not in the world"))?;
        Ok(at.map(|bits| f32::from_bits(bits as u32)))
    }

    pub fn step(&mut self, guid: u64, opcode: u32, flags: u32, at: [f32; 3]) -> Result<Played> {
        let mut body = [flags, (self.now / 1000) as u32]
            .map(u32::to_le_bytes)
            .concat();
        body.extend([at[0], at[1], at[2], 0.].map(f32::to_le_bytes).concat());
        body.extend(0u32.to_le_bytes());
        self.client(
            "native_world_motion",
            guid,
            vec![json!(opcode), json!(body)],
        )
    }
}
