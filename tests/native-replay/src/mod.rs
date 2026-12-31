mod actions;
mod arguments;
mod cases;
mod compare;
mod crowd;
mod database;
mod faults;
mod native;
pub(crate) use native::{capture, capture_unsaved};
mod reads;
mod recovery;
mod wasm;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use spacetimedb_sats::bsatn;
use spacetimedb_schema::def::ModuleDef;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use std::time::Instant;

type Rows = Vec<Vec<u8>>;
type Tables = BTreeMap<String, Rows>;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    reducer: String,
    sender: [u64; 4],
    connection: u128,
    clock_micros: u64,
    seed: u64,
    args: Vec<u8>,
    /// Fail after the last write of the reducer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    undo: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Input {
    Call(Call),
    Insert {
        table: String,
        row: Vec<u8>,
    },
    /// The Host deletes the row of a finished timer or of an answered message.
    Finish {
        table: String,
        row: Vec<u8>,
    },
    Restart {
        tables: Vec<String>,
    },
}

impl Input {
    fn name(&self) -> &str {
        match self {
            Self::Call(c) => &c.reducer,
            Self::Insert { table, .. } | Self::Finish { table, .. } => table,
            Self::Restart { .. } => "restart",
        }
    }
}

#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Observed {
    error: Option<String>,
    effects: Vec<(String, String, Vec<u8>)>,
    ids: Vec<(String, u64)>,
    inserted: Tables,
    deleted: Tables,
    deliveries: BTreeMap<String, Vec<u64>>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Frame {
    V1 { input: Input, observed: Observed },
    End { steps: usize },
}

mod routing {
    use super::*;
    use spacetimedb_lib::{ConnectionId, Identity, SpacetimeType};
    use std::collections::{HashMap, HashSet};
    use std::sync::Arc;
    include!("route.rs");

    pub fn packet(bytes: &[u8]) -> String {
        match bsatn::from_slice::<Packet>(bytes) {
            Ok(packet) => match packet.opcode {
                Some(code) => format!(" packet {} opcode {code:#06x}", packet.id),
                None => format!(" packet {} routing update", packet.id),
            },
            Err(_) => String::new(),
        }
    }

    #[derive(Default)]
    pub struct Sessions(Router);
    impl Sessions {
        pub fn deliver(&mut self, result: &mut Observed) -> Result<()> {
            if let Some(rows) = result.inserted.get("game_native_packet") {
                let packets = rows
                    .iter()
                    .map(|row| bsatn::from_slice::<Packet>(row).map(Arc::new))
                    .collect::<Result<_, _>>()?;
                for (client, packets) in self.0.route(packets, |_| true) {
                    result.deliveries.insert(
                        client.to_hex().to_string(),
                        packets.iter().map(|p| p.id).collect(),
                    );
                }
            }
            Ok(())
        }
    }
}

const READS: [&str; 5] = ["scan", "read", "count", "key", "find"];

/// Native rules hold these tables in a form of their own and write no row. Their rows and ids still count.
const HOMES: [&str; 1] = ["game_aoi_grant"];

struct Pair {
    def: ModuleDef,
    wasm: wasm::Wasm,
    native: native::Native,
    clients: [routing::Sessions; 2],
    rows: Tables,
    calls: usize,
    traced: BTreeMap<String, usize>,
    saved: Option<recovery::Saved>,
}

impl Pair {
    fn open(module: &wasmtime::Module, host: &native::Host) -> Result<Self> {
        let (wasm, def) = wasm::Wasm::open(module)?;
        let native = native::Native::open(host, &wasm.schema)?;
        Ok(Self {
            def,
            wasm,
            native,
            clients: Default::default(),
            rows: Tables::new(),
            calls: 0,
            traced: BTreeMap::new(),
            saved: None,
        })
    }

    fn run(&mut self, input: &Input) -> Result<Observed> {
        if let Input::Call(call) = input {
            ensure!(
                call.seed == call.clock_micros,
                "2.14 seeds the reducer from its timestamp"
            );
        }
        if let Input::Restart { .. } = input {
            self.saved = Some(recovery::capture(&self.def, &self.rows)?);
        }
        self.calls += 1;
        let mut left = self.wasm.step(input)?;
        let mut right = self.native.step(input)?;
        if matches!(input, Input::Restart { .. }) {
            self.clients = Default::default();
        }
        let ids = right.ids.iter().map(|_| "id");
        let unsaved = self.native.unsaved.then_some("unsaved");
        for kind in right
            .effects
            .iter()
            .map(|e| &*e.0)
            .chain(ids)
            .chain(unsaved)
        {
            *self.traced.entry(kind.into()).or_default() += 1;
        }
        // Native rules keep rows between calls, so the reads of a game call differ. What it does with
        // them may not. The fixture reducers read the same rows in both builds.
        if !input.name().starts_with("replay_") {
            for observed in [&mut left, &mut right] {
                observed.effects.retain(|e| !READS.contains(&&*e.0));
            }
        }
        for observed in [&mut left, &mut right] {
            observed.effects.retain(|e| !HOMES.contains(&&*e.1));
        }
        self.clients[0].deliver(&mut left)?;
        self.clients[1].deliver(&mut right)?;
        compare::results(&self.def, &left, &right).context("expected WASM, observed native")?;
        self.rows = self.wasm.snapshot()?;
        let native = self.native.snapshot()?;
        compare::tables(&self.def, "snapshot", &self.rows, &native)
            .context("expected WASM, observed native")?;
        if input.name() == "native_shard_start"
            && left.error.is_none()
            && let Some(before) = self.saved.take()
        {
            recovery::check(before, recovery::capture(&self.def, &self.rows)?)?;
        }
        Ok(left)
    }

    fn play(&mut self, path: &Path) -> Result<()> {
        let mut ended = false;
        for line in BufReader::new(std::fs::File::open(path)?).lines() {
            ensure!(!ended, "data after end of recording");
            let step = self.calls + 1;
            match serde_json::from_str(&line?).with_context(|| format!("invalid frame {step}"))? {
                Frame::V1 { input, observed } => {
                    let actual = self
                        .run(&input)
                        .with_context(|| format!("call {step} {}", input.name()))?;
                    compare::results(&self.def, &observed, &actual).with_context(|| {
                        format!("call {step} {} changed since recording", input.name())
                    })?;
                }
                Frame::End { steps } => {
                    ensure!(
                        steps == self.calls,
                        "expected {steps} steps, read {}",
                        self.calls
                    );
                    ended = true;
                }
            }
        }
        ensure!(ended && self.calls > 0, "empty or truncated recording");
        Ok(())
    }
}

#[test]
#[ignore = "requires the native image without checks"]
fn count_reads() -> Result<()> {
    let host = &native::Host::load()?;
    // The rules use the stack of the Shard's writer, which is as large.
    let count = |scene: fn(&native::Host) -> Result<_>| {
        std::thread::scope(|scope| {
            let writer = std::thread::Builder::new().stack_size(32 << 20);
            let scene = writer.spawn_scoped(scope, || scene(host))?;
            scene.join().expect("the rules panicked")
        })
    };
    let mut found: Vec<_> = count(crowd::count)?;
    found.extend(count(actions::count)?);
    reads::check(&found)
}

#[test]
#[ignore = "requires both replay images"]
fn compare_rules() -> Result<()> {
    let start = Instant::now();
    let mut config = wasmtime::Config::new();
    config.cranelift_opt_level(wasmtime::OptLevel::None);
    let engine = wasmtime::Engine::new(&config)?;
    // The script builds both images locally and never accepts images from recordings.
    let module = wasmtime::Module::from_file(
        &engine,
        "target/wasm32-unknown-unknown/debug/lyracore_module.wasm",
    )?;
    let host = native::Host::load()?;
    let mut args: Vec<String> = serde_json::from_str(&std::env::var("LYRACORE_REPLAY_CASES")?)?;
    let full = args.is_empty();
    if full {
        let (_, def) = wasm::Wasm::open(&module)?;
        args = cases::suite(&def)?;
    }
    let run = |case: &str, summary: &mut cases::Summary, untold: Option<&'static str>| {
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(32 << 20)
                .spawn_scoped(scope, || {
                    let mut pair = Pair::open(&module, &host)?;
                    pair.native.untold = untold;
                    let result = if case.ends_with(".jsonl") {
                        pair.play(Path::new(case))
                    } else {
                        cases::record(&mut pair, case, summary)
                    };
                    summary.trace(pair.traced);
                    result
                })?
                .join()
                .map_err(|_| anyhow::anyhow!("writer panicked"))?
        })
        .with_context(|| format!("case {case}"))
    };
    let mut summary = cases::Summary::default();
    if args.iter().any(|case| case == "finished") {
        for table in ["game_transport_crossing", "game_peer_report"] {
            let result = run("finished", &mut Default::default(), Some(table));
            summary.faults.untold(table, result)?;
        }
    }
    for case in &args {
        let time = Instant::now();
        run(case, &mut summary, None)?;
        println!("{case} matched in {:.2?}", time.elapsed());
    }
    summary.report(full)?;
    println!("Replay took {:.2?}", start.elapsed());
    Ok(())
}
