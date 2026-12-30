//! Offline scenes on the real writer. See `run` for the environment variables.
use super::*;
use spacetimedb_lib::{ProductValue, ScheduleAt};
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::hash::{Hash as _, Hasher};

const START: i64 = 1_798_480_810_000_000;
const FIRST: u64 = 200_000_001;
const SECOND: i64 = 1_000_000;
const WARM: i64 = 8;
const ROUNDS: [&str; 14] = [
    "tick_creatures", "tick_melee", "tick_auras", "tick_ground_areas", "check_combat",
    "tick_periodic_effects", "fire_pending_cast", "fire_spell_impact", "run_spell_action",
    "answer_assistance_call", "wake_creature_spell_list", "ranged_impact",
    "fire_eventai_forced_despawn", "expire_eventai_summon",
];

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok()
}
fn num(name: &str, or: i64) -> i64 {
    var(name).map_or(or, |v| v.parse().unwrap())
}

fn restore(instance: &mut Instance, tables: &BTreeMap<String, Table>, image: &Path) -> Result<()> {
    use spacetimedb_datastore::system_tables::{ST_SEQUENCE_ID, StSequenceRow};
    use std::io::Read;
    let db = instance.env.replica_ctx.relational_db().clone();
    let start = || db.begin_mut_tx(IsolationLevel::Serializable, Workload::Internal);
    instance.env.tx.set_raw(start());
    let world = tx::World::open(instance.image.as_ref().unwrap(), &instance.env, &instance.def)?;
    let mut tx = instance.env.tx.take()?;
    let mut seqs = BTreeMap::new();
    let mut total = 0;
    let mut row = Vec::new();
    for (name, table) in tables {
        let Ok(file) = std::fs::File::open(image.join(name)) else {
            eprintln!("no rows for {name}");
            continue;
        };
        let mut file = BufReader::with_capacity(1 << 20, file);
        let mut header = [0; 8];
        file.read_exact(&mut header)?;
        seqs.insert(table.id, i128::from(u64::from_le_bytes(header)) + 1);
        while !file.fill_buf()?.is_empty() {
            let mut len = [0; 4];
            file.read_exact(&mut len)?;
            row.resize(u32::from_le_bytes(len) as usize, 0);
            file.read_exact(&mut row)?;
            if table.live {
                let mut count = 0;
                let edit = abi::Edit {
                    kind: abi::INSERT,
                    scan: tx::all(table.id),
                    row: row.as_slice().into(),
                };
                let status = unsafe {
                    (world.rules.edit)(world.handle, edit, callbacks::output(&mut None), &mut count)
                };
                ensure!(status == abi::OK, "live import {name} {status}");
            } else {
                db.insert(&mut tx, table.id, &row)
                    .with_context(|| format!("incompatible {name}"))?;
            }
            total += 1;
            if total % 25000 == 0 {
                db.commit_tx(tx)?;
                ensure!(unsafe { (world.rules.finish)(world.handle) } == abi::OK);
                tx = start();
            }
        }
    }
    let mut replace = Vec::new();
    for r in tx.iter(ST_SEQUENCE_ID)? {
        let mut seq = StSequenceRow::try_from(r)?;
        if let Some(&n) = seqs.get(&seq.table_id)
            && n > seq.allocated
        {
            seq.allocated = n;
            replace.push((r.pointer(), bsatn::to_vec(&seq)?));
        }
    }
    for (ptr, bytes) in replace {
        ensure!(db.delete(&mut tx, ST_SEQUENCE_ID, [ptr]) == 1);
        db.insert(&mut tx, ST_SEQUENCE_ID, &bytes)?;
    }
    db.commit_tx(tx)?;
    ensure!(unsafe { (world.rules.finish)(world.handle) } == abi::OK);
    instance.world = Some(world);
    eprintln!("restored {total} rows");
    Ok(())
}

/// The rows of one table in scan order.
fn rows_of(instance: &Instance, table: &Table) -> Result<Rows> {
    let db = instance.env.replica_ctx.relational_db();
    if table.live {
        return live_rows(instance.world.as_ref().context("missing world")?, table.id);
    }
    let tx = db.begin_mut_tx(IsolationLevel::Serializable, Workload::Internal);
    let rows = tx.iter(table.id)?.map(|row| Ok(row.to_bsatn_vec()?)).collect();
    let _ = db.rollback_mut_tx(tx);
    rows
}

/// Writes a scene start. Tables no call touched are links to the image it came from.
fn dump(instance: &Instance, tables: &BTreeMap<String, Table>, touched: &HashSet<TableId>, from: &Path, to: &Path) -> Result<()> {
    use spacetimedb_datastore::system_tables::{ST_SEQUENCE_ID, StSequenceRow};
    let db = instance.env.replica_ctx.relational_db();
    let mut seqs = HashMap::new();
    let tx = db.begin_mut_tx(IsolationLevel::Serializable, Workload::Internal);
    for r in tx.iter(ST_SEQUENCE_ID)? {
        let seq = StSequenceRow::try_from(r)?;
        seqs.insert(seq.table_id, seq.allocated);
    }
    let _ = db.rollback_mut_tx(tx);
    std::fs::create_dir_all(to)?;
    for (name, table) in tables {
        // An old file can be a link to the image it came from.
        let _ = std::fs::remove_file(to.join(name));
        if !table.live && !touched.contains(&table.id) && from.join(name).exists() {
            std::fs::hard_link(from.join(name), to.join(name))?;
            continue;
        }
        let mut file = BufWriter::new(std::fs::File::create(to.join(name))?);
        file.write_all(&(seqs.get(&table.id).map_or(0, |n| *n as u64)).saturating_sub(1).to_le_bytes())?;
        for row in rows_of(instance, table)? {
            file.write_all(&(row.len() as u32).to_le_bytes())?;
            file.write_all(&row)?;
        }
    }
    Ok(())
}

fn cpu_time() -> u64 {
    unsafe extern "C" {
        fn clock_gettime(clock: i32, ts: *mut [i64; 2]) -> i32;
    }
    let mut now = [0; 2];
    assert_eq!(unsafe { clock_gettime(3, &mut now) }, 0);
    (now[0] * 1_000_000_000 + now[1]) as u64
}

unsafe extern "C" {
    fn getrusage(who: i32, usage: *mut [i64; 18]) -> i32;
    fn sched_setaffinity(pid: i32, size: usize, mask: *const u64) -> i32;
    fn prctl(option: i32, value: u64, a: u64, b: u64, c: u64) -> i32;
}
/// User and system time in us, voluntary and involuntary switches of this thread.
fn usage() -> [i64; 4] {
    let mut u = [0; 18];
    assert_eq!(unsafe { getrusage(1, &mut u) }, 0);
    [u[0] * SECOND + u[1], u[2] * SECOND + u[3], u[16], u[17]]
}
fn pin(cores: &str) {
    let mask = cores.split(',').fold(0_u64, |m, c| m | 1 << c.parse::<u32>().unwrap());
    assert_eq!(unsafe { sched_setaffinity(0, 8, &mask) }, 0);
}

/// How a window waits between its calls. A line on stdin gives the words: `back` (no pause), `spin`,
/// `sleep`, `wake` (another thread wakes the writer), `pin=4,5` and `waker=5` (cores), and `every=10`
/// (calls wait for the next multiple of 10 ms and run together).
struct Pace {
    how: String,
    every: i64,
    base: std::time::Instant,
    bell: Option<std::sync::mpsc::Receiver<()>>,
}
impl Pace {
    fn read(line: &str, due: Vec<i64>) -> Self {
        let (mut how, mut waker, mut every) = ("back".to_string(), None, 1);
        for word in line.split_whitespace() {
            match word.split_once('=') {
                Some(("pin", cores)) => pin(cores),
                Some(("waker", cores)) => waker = Some(cores.to_string()),
                Some(("every", ms)) => every = ms.parse::<i64>().unwrap() * 1000,
                _ => how = word.to_string(),
            }
        }
        unsafe { prctl(29, 1, 0, 0, 0) };
        let base = std::time::Instant::now() + std::time::Duration::from_millis(5);
        let bell = (how == "wake").then(|| {
            let (ring, bell) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                if let Some(cores) = waker {
                    pin(&cores);
                }
                unsafe { prctl(29, 1, 0, 0, 0) };
                for at in due {
                    rest(base, together(at, every));
                    if ring.send(()).is_err() {
                        break;
                    }
                }
            });
            bell
        });
        Self { how, every, base, bell }
    }
    fn wait(&self, at: i64) {
        let at = together(at, self.every);
        match &*self.how {
            "back" => {}
            "spin" => {
                while self.base.elapsed().as_micros() < at as u128 {
                    std::hint::spin_loop();
                }
            }
            "sleep" => rest(self.base, at),
            "wake" => self.bell.as_ref().unwrap().recv().unwrap(),
            other => panic!("no pace {other}"),
        }
    }
}
/// The first multiple of `every` that is not before `at`.
fn together(at: i64, every: i64) -> i64 {
    (at + every - 1).div_euclid(every) * every
}
fn rest(base: std::time::Instant, at: i64) {
    let due = base + std::time::Duration::from_micros(at as u64);
    let left = due.saturating_duration_since(std::time::Instant::now());
    if !left.is_zero() {
        std::thread::sleep(left);
    }
}

/// A creature round, or the player, kind, opcode, place and facing of a move.
type Step = Option<(usize, usize, u32, [f32; 4])>;
const KINDS: [&str; 3] = ["native_world_motion", "turn_and_step", "turn"];

/// The calls that the players of the lab cause, with their times in us. Each runs on a circle of 6
/// yards, sends a heartbeat twice a second and turns after every fourth. The Host passes on each turn,
/// and a heartbeat after 4 yards or a second.
fn lab_calls(points: &[[f32; 3]], count: usize) -> Vec<(i64, Step)> {
    let mut seed = 29_122_026_u64;
    let mut random = || {
        seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = (seed ^ (seed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 40) as f32 / (1 << 24) as f32
    };
    let mut players: Vec<_> = points.iter().map(|_| (random() * 6.28, (random() * 500_000.) as i64, None)).collect();
    let mut calls = vec![];
    let mut half = 1_000_000;
    while calls.len() < count {
        let from = calls.len();
        calls.extend((0..4).map(|i| (half + i * 125_000, None)));
        for (p, (phase, offset, sampled)) in players.iter_mut().enumerate() {
            *phase += 0.5 * 7. / 6.;
            let t = half + *offset;
            let [x, y, z] = points[p];
            let (x, y) = (x + 6. * phase.cos(), y + 6. * phase.sin());
            if sampled.is_none_or(|(at, a, b): (i64, f32, f32)| t - at >= SECOND || (x - a).powi(2) + (y - b).powi(2) >= 16.) {
                *sampled = Some((t, x, y));
                calls.push((t, Some((p, 0, 0xee, [x, y, z, (*phase + 1.57) % std::f32::consts::TAU]))));
            }
            if random() < 0.25 {
                let kind = 1 + usize::from(*sampled == Some((t, x, y)));
                *sampled = Some((t + 1000, x, y));
                calls.push((t + 1000, Some((p, kind, 0xda, [x, y, z, (*phase + 1.7) % std::f32::consts::TAU]))));
            }
        }
        calls[from..].sort_by_key(|c| c.0);
        half += SECOND / 2;
    }
    calls
}

type Outcome = std::result::Result<(), anyhow::Error>;
/// KIND gives each kind of move its own frame in a profile.
#[inline(never)]
fn one_move<const KIND: usize>(writer: &mut crate::host::native::actor::Writer, params: CallReducerParams) -> Outcome {
    std::hint::black_box(KIND);
    std::hint::black_box(writer.call_reducer(params).outcome.into_result().map_err(Into::into))
}
#[inline(never)]
fn one_round(writer: &mut crate::host::native::actor::Writer, params: CallReducerParams) -> Outcome {
    let done = writer.call_reducer(params).outcome.into_result();
    std::hint::black_box(done.map_err(Into::into))
}

/// One hash that depends on the order of the rows and one that does not.
fn hash_of(rows: impl Iterator<Item = Vec<u8>>) -> [u64; 2] {
    let mut ordered = std::hash::DefaultHasher::new();
    let mut any = 0u64;
    for row in rows {
        row.hash(&mut ordered);
        let mut one = std::hash::DefaultHasher::new();
        row.hash(&mut one);
        any = any.wrapping_add(one.finish());
    }
    [ordered.finish(), any]
}

fn encoded(rows: &[ProductValue]) -> impl Iterator<Item = Vec<u8>> + '_ {
    rows.iter().map(|row| bsatn::to_vec(row).unwrap())
}

#[derive(Default)]
struct Work {
    ns: Vec<u64>,
    wall: u64,
    calls: u64,
}

struct Run<'a> {
    writer: &'a mut crate::host::native::actor::Writer,
    tables: Arc<BTreeMap<String, Table>>,
    names: HashMap<TableId, String>,
    timers: HashMap<TableId, (String, usize, spacetimedb_sats::ProductType)>,
    draws: Option<unsafe extern "C" fn(&mut [u64; 2])>,
    digest: Option<BufWriter<std::fs::File>>,
    show: i64,
    pressure: Vec<u64>,
    touched: HashSet<TableId>,
    count: i64,
    now: i64,
    timed: bool,
    work: BTreeMap<String, Work>,
    rounds: Vec<u64>,
    usage: [i64; 4],
    kind: usize,
    queue: BinaryHeap<std::cmp::Reverse<(i64, String, Vec<u8>, i64)>>,
    armed: HashMap<(String, Vec<u8>), i64>,
    /// RELOAD=call:library,... replaces the rules before that call; a name without a path runs
    /// lyracore_forget of the running library instead.
    reloads: Vec<(i64, String)>,
}

type Done = (Option<String>, Option<Arc<TxData>>);

impl Run<'_> {
    fn system(&mut self, name: &str, args: &[u8]) -> Result<Done> {
        self.call(name, [0; 48], args)
    }
    fn must(&mut self, name: &str, args: &[u8]) -> Result<()> {
        let (error, _) = self.system(name, args)?;
        error.map_or(Ok(()), |e| bail!("{name}: {e}"))
    }
    fn reload(&mut self) -> Result<()> {
        while let Some(i) = self.reloads.iter().position(|r| r.0 == self.count) {
            let (_, path) = self.reloads.remove(i);
            let instance = self.writer.native_instance();
            if path == "forget" {
                unsafe { instance.image.as_ref().unwrap().forget.context("forget")?() };
                continue;
            }
            let path = Path::new(&path).canonicalize()?;
            super::super::super::reload::swap(instance, unsafe { Image::load(&path)? })?;
            let library = std::mem::ManuallyDrop::new(unsafe { libloading::Library::new(&path)? });
            self.draws = unsafe { library.get::<unsafe extern "C" fn(&mut [u64; 2])>(b"bench_draws") }.ok().map(|f| *f);
            if let Some(read) = self.draws {
                unsafe { read(&mut [0; 2]) };
            }
            eprintln!("reloaded before call {}", self.count);
        }
        Ok(())
    }
    fn call(&mut self, name: &str, who: [u8; 48], args: &[u8]) -> Result<Done> {
        self.reload()?;
        let def = self.writer.native_instance().def.clone();
        let (id, reducer) = def.reducer_by_name(name).with_context(|| format!("no {name}"))?;
        let args = FunctionArgs::Bsatn(args.to_vec().into()).into_tuple_for_def(&def, reducer)?;
        let mut params = CallReducerParams::from_system(
            Timestamp::from_micros_since_unix_epoch(self.now),
            Identity::from_byte_array(who[..32].try_into()?),
            id,
            args,
        );
        params.caller_connection_id = ConnectionId::from_le_byte_array(who[32..].try_into()?);
        for word in &mut self.pressure {
            *word = std::hint::black_box(word.wrapping_add(1));
        }
        let (began, start) = (std::time::Instant::now(), cpu_time());
        let outcome = match name {
            "native_world_motion" => match self.kind {
                0 => one_move::<0>(self.writer, params),
                1 => one_move::<1>(self.writer, params),
                _ => one_move::<2>(self.writer, params),
            },
            _ => one_round(self.writer, params),
        };
        let (ns, wall) = (cpu_time() - start, began.elapsed().as_nanos() as u64);
        let committed = COMMITTED.take();
        let error = outcome.err().map(|e| e.to_string());
        if self.timed {
            let name = if name == KINDS[0] { KINDS[self.kind] } else { name };
            let work = self.work.entry(name.into()).or_default();
            work.ns.push(ns);
            work.wall += wall;
            work.calls += 1;
        }
        self.observe(name, error.as_deref(), committed.as_deref())?;
        self.count += 1;
        Ok((error, committed))
    }
    fn observe(&mut self, name: &str, error: Option<&str>, delta: Option<&TxData>) -> Result<()> {
        let mut draws = [0; 2];
        if let Some(read) = self.draws {
            unsafe { read(&mut draws) };
        }
        let mut changes: Vec<_> = delta
            .into_iter()
            .flat_map(|d| d.iter_table_entries())
            .filter(|(id, _)| self.names.contains_key(id))
            .map(|(id, e)| (self.names[&id].as_str(), id, &e.inserts, &e.deletes))
            .collect();
        changes.sort_unstable_by_key(|c| c.0);
        self.touched.extend(changes.iter().map(|c| c.1));
        if let Some(out) = &mut self.digest {
            write!(out, "{} {} {name} {error:?} draws {} {:x};", self.count, self.now - START, draws[0], draws[1])?;
            for (table, _, inserts, deletes) in &changes {
                let ([a, x], [b, y]) = (hash_of(encoded(inserts)), hash_of(encoded(deletes)));
                write!(out, " {table} +{} -{} {:x}/{:x}", inserts.len(), deletes.len(), a ^ b.rotate_left(1), x ^ y.rotate_left(1))?;
            }
            writeln!(out)?;
        }
        if self.show == self.count {
            for (table, _, inserts, deletes) in &changes {
                for row in deletes.iter() {
                    println!("- {table} {row:?}");
                }
                for row in inserts.iter() {
                    println!("+ {table} {row:?}");
                }
            }
        }
        Ok(())
    }
    fn pose(&mut self, name: &str, at: i64, player: u64, args: &[u8]) -> Result<()> {
        self.now = at;
        let mut who = [1; 48];
        who[32..].copy_from_slice(&u128::from(FIRST + player).to_le_bytes());
        let (error, _) = self.call(name, who, args)?;
        error.map_or(Ok(()), |e| bail!("{name}: {e}"))
    }

    /// Every player walks a small hexagon while the creatures tick 8 times a second. With CLIENT the
    /// players move as those of the lab do.
    /// SAVE=n writes the world after window n to DUMP. FROM=n goes on after window n with such an
    /// image. After window TURNS each window waits for a line on stdin.
    fn walk(&mut self, points: &[[f32; 3]], windows: usize) -> Result<()> {
        let players = points.len();
        let rate = players * 118 + 800;
        let warm = rate * 4 / 100;
        let offset = 5.196152_f32;
        let circle = [(6., 0.), (3., offset), (-3., offset), (-6., 0.), (-3., -offset), (3., -offset)];
        let window = num("CALLS", 4096) as usize;
        let held = num("FROM", 0) as usize;
        let lab = var("CLIENT").map(|_| lab_calls(points, warm + windows * window));
        let at = |i: usize| lab.as_ref().map_or((1_000_000 + i * 100_000_000 / rate) as i64, |calls| calls[i].0);
        let step = |i: usize| -> Step {
            if let Some(calls) = &lab {
                return calls[i].1;
            }
            let nt = i * 800 / rate;
            if i == 0 || nt != (i - 1) * 800 / rate {
                return None;
            }
            let n = i - nt - 1;
            let p = n % players;
            let [x, y, z] = points[p];
            let (dx, dy) = circle[(p + 1 + n / players) % 6];
            Some((p, 0, 0xee, [x + dx, y + dy, z, 0.]))
        };
        let mixed = var("TIMERS").is_some();
        if mixed {
            self.arm("tick_creatures")?;
        }
        for w in if held > 0 { held + 1 } else { 0 }..=windows {
            let mut line = String::new();
            if w as i64 > num("TURNS", i64::MAX) {
                std::io::stdin().read_line(&mut line)?;
            }
            let (from, to) = if w == 0 { (0, warm) } else { (warm + (w - 1) * window, warm + w * window) };
            let due = |i: usize| at(i) - at(from);
            self.usage = usage();
            let pace = Pace::read(&line, (from..to).map(due).collect());
            self.timed = w > 0;
            for i in from..to {
                let t = at(i);
                pace.wait(due(i));
                if mixed {
                    self.due(START + t)?;
                }
                if let Some((p, kind, opcode, pose)) = step(i) {
                    self.kind = kind;
                    let args = bsatn::to_vec(&(opcode, 28_u32, 1_u32, (10_000 + t / 1000) as u32))?;
                    let args = [args, pose.iter().flat_map(|v| v.to_le_bytes()).collect(), vec![0; 4]].concat();
                    self.pose("native_world_motion", START + t, p as u64, &args)?;
                } else {
                    self.now = START + t;
                    self.must("tick_creatures", &tick_args())?;
                }
            }
            if w > 0 {
                self.window();
            }
            if w as i64 == num("SAVE", -1) {
                let [from, to] = ["IMAGE", "DUMP"].map(|name| std::path::PathBuf::from(var(name).expect(name)));
                dump(self.writer.native_instance(), &self.tables, &self.touched, &from, &to)?;
                std::fs::copy(from.join("places"), to.join("places"))?;
                println!("saved after window {w}");
            }
        }
        Ok(())
    }

    fn change_timers(&mut self, delta: Option<&TxData>) -> Result<()> {
        let Some(delta) = delta else { return Ok(()) };
        for insert in [false, true] {
            for (id, entry) in delta.iter_table_entries() {
                let Some((name, at, _)) = self.timers.get(&id).cloned() else { continue };
                for row in if insert { &entry.inserts } else { &entry.deletes }.iter() {
                    self.timer(&name, at, row, insert)?;
                }
            }
        }
        Ok(())
    }
    fn timer(&mut self, name: &str, at: usize, row: &ProductValue, insert: bool) -> Result<()> {
        let key = (name.to_string(), bsatn::to_vec(row)?);
        if !insert {
            self.armed.remove(&key);
            return Ok(());
        }
        let when = ScheduleAt::try_from(row.elements[at].clone()).map_err(|_| anyhow::anyhow!("schedule"))?;
        let (due, repeat) = match when {
            ScheduleAt::Interval(d) => (self.now + d.to_micros(), d.to_micros()),
            ScheduleAt::Time(t) => (t.to_micros_since_unix_epoch().max(self.now), 0),
        };
        self.armed.insert(key.clone(), due);
        self.queue.push(std::cmp::Reverse((due, key.0, key.1, repeat)));
        Ok(())
    }
    fn retire(&mut self, name: &str, row: &[u8]) -> Result<()> {
        let (&id, _) = self.timers.iter().find(|(_, t)| t.0 == name).unwrap();
        let instance = self.writer.native_instance();
        let db = instance.env.replica_ctx.relational_db().clone();
        let start = cpu_time();
        let tx = db.begin_mut_tx(IsolationLevel::Serializable, Workload::Internal);
        db.writers.count();
        instance.remove_schedule(id, row)?;
        let prepared = instance.prepare()?;
        let (saved, _, read) = db.commit_tx_downgrade(tx, Workload::Update);
        instance.finish(prepared, saved);
        let _ = db.release_tx(read);
        let ns = cpu_time() - start;
        COMMITTED.take();
        if self.timed {
            *self.work.get_mut(name).unwrap().ns.last_mut().unwrap() += ns;
        }
        Ok(())
    }
    /// Runs the schedules of the Realm from the scene start.
    fn schedules(&mut self, scene: &str, windows: usize) -> Result<()> {
        self.arm("")?;
        if scene == "spells" {
            self.casts()?;
        }
        let window = num("SECONDS", 12) * SECOND;
        let mut next = START + WARM * SECOND;
        let end = next + window * windows as i64;
        while let Some(when) = self.queue.peek().map(|t| t.0.0) {
            while when > next {
                if self.timed {
                    self.window();
                }
                self.timed = true;
                next += window;
            }
            if when > end {
                break;
            }
            self.due(when)?;
        }
        Ok(())
    }
    /// Arms the schedules that the image holds, all but one.
    fn arm(&mut self, but: &str) -> Result<()> {
        let tables = self.tables.clone();
        let mut timers: Vec<_> = self.timers.iter().map(|(id, t)| (t.0.clone(), *id, t.1, t.2.clone())).collect();
        timers.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        for (name, id, at, ty) in timers.into_iter().filter(|t| t.0 != but) {
            let table = tables.values().find(|t| t.id == id).unwrap();
            for row in rows_of(self.writer.native_instance(), table)? {
                let row = ProductValue::decode(&ty, &mut row.as_slice())?;
                self.timer(&name, at, &row, true)?;
            }
        }
        Ok(())
    }
    /// Runs the schedules that are due.
    fn due(&mut self, until: i64) -> Result<()> {
        while self.queue.peek().is_some_and(|t| t.0.0 <= until) {
            let std::cmp::Reverse((when, name, row, repeat)) = self.queue.pop().unwrap();
            self.now = when;
            if name == "debug_cast_spell" {
                let (_, delta) = self.system(&name, &row)?;
                self.change_timers(delta.as_deref())?;
                continue;
            }
            let key = (name, row);
            if self.armed.get(&key) != Some(&when) {
                continue;
            }
            self.armed.remove(&key);
            if repeat > 0 {
                self.armed.insert(key.clone(), when + repeat);
                self.queue.push(std::cmp::Reverse((when + repeat, key.0.clone(), key.1.clone(), repeat)));
            }
            let (error, delta) = self.system(&key.0, &key.1)?;
            if let Some(e) = error {
                bail!("{}: {e}", key.0);
            }
            let (&id, _) = self.timers.iter().find(|(_, t)| t.0 == key.0).unwrap();
            let gone = delta.as_ref().and_then(|d| d.deletes_for_table(id).map(|rows| rows.iter().any(|r| bsatn::to_vec(r).unwrap() == key.1)));
            self.change_timers(delta.as_deref())?;
            if repeat == 0 && gone != Some(true) {
                self.retire(&key.0, &key.1)?;
            }
        }
        Ok(())
    }
    fn casts(&mut self) -> Result<()> {
        let table = &self.tables.clone()["game_melee_attack"];
        let attacks = rows_of(self.writer.native_instance(), table)?;
        let pairs: Vec<(u64, u64)> = attacks
            .iter()
            .map(|r| (u64::from_le_bytes(r[..8].try_into().unwrap()), u64::from_le_bytes(r[8..16].try_into().unwrap())))
            .collect();
        for g in 0..2 {
            let group: Vec<u64> = (0..20).map(|i| FIRST + g * 20 + i).collect();
            let mut foes: Vec<u64> = pairs.iter().filter(|p| group.contains(&p.1)).map(|p| p.0).collect();
            foes.sort_unstable();
            ensure!(foes.len() >= 3, "no foes: {pairs:?}");
            for (i, &caster) in group.iter().enumerate() {
                let (spell, target, step) = match i {
                    0..8 => (1449_u32, caster, 2),
                    8..14 => (589, foes[(i - 8) % foes.len()], 8),
                    _ => (139, group[i - 14], 12),
                };
                for sec in (0..WARM + num("SECONDS", 12) * 5).step_by(step) {
                    let at = START + sec * SECOND + (i as i64 + 1) * 25_000;
                    let args = bsatn::to_vec(&(caster, spell, target))?;
                    self.queue.push(std::cmp::Reverse((at, "debug_cast_spell".into(), args, 0)));
                }
            }
        }
        Ok(())
    }
    fn stage(&mut self, scene: &str) -> Result<()> {
        self.boot()?;
        self.must("bench_operator", &[])?;
        let raid = scene == "spells";
        let width = if raid { 20 } else { 5 };
        for i in 0..if raid { 2 } else { 4 } {
            let group: Vec<u64> = (0..width).map(|m| FIRST + i * width + m).collect();
            self.must("debug_stage_meeting_stone_group", &bsatn::to_vec(&(group[0], group[1..].to_vec(), raid))?)?;
            let size = match scene { "awake" => 0_u32, "fight" => 5, _ => 6 };
            let skip = if raid { 100_u32 } else { 0 };
            let map = if raid { i as u32 } else { 230 };
            self.must("bench_party", &bsatn::to_vec(&(group, map, skip, size, false))?)?;
        }
        Ok(())
    }
    fn boot(&mut self) -> Result<()> {
        let def = self.writer.native_instance().def.clone();
        let mut names: Vec<String> = def.tables().filter(|t| t.name.starts_with("volatile_")).map(|t| t.name.to_string()).collect();
        names.sort_unstable();
        self.must("native_shard_start", &bsatn::to_vec(&names)?)
    }

    /// Prints the mean of each reducer in the window that just ended.
    fn window(&mut self) {
        let mut line = String::new();
        let mut walls = String::new();
        let mut sum = 0;
        for (name, work) in &mut self.work {
            let ns: u64 = work.ns.iter().sum();
            sum += ns;
            if name == "tick_creatures" {
                self.rounds.push(ns / work.ns.len().max(1) as u64);
                if var("EACH").is_some() {
                    eprintln!("{:?}", work.ns.iter().map(|n| n / 1000).collect::<Vec<_>>());
                }
            }
            line += &format!(" {name} {}x{:.1}us", work.ns.len(), ns as f64 / 1000. / work.ns.len().max(1) as f64);
            work.ns.sort_unstable();
            let mid = work.ns.get(work.ns.len() / 2).map_or(0, |n| n / 1000);
            walls += &format!(" {name} {:.1}us/{mid}us", work.wall as f64 / 1000. / work.ns.len().max(1) as f64);
            work.wall = 0;
            work.ns.clear();
        }
        println!("window {:.1} ms;{line}", sum as f64 / 1e6);
        let now = usage();
        let [user, system, slept, pushed] = std::array::from_fn(|i| now[i] - self.usage[i]);
        self.usage = now;
        println!("elapsed/middle{walls}; thread user {user} system {system} us, slept {slept}, pushed off {pushed}");
    }
    fn finish(&mut self) -> Result<()> {
        self.rounds.sort_unstable();
        if let Some(mid) = self.rounds.get(self.rounds.len() / 2) {
            println!("round median {:.3} ms of {:?}", *mid as f64 / 1e6, self.rounds.iter().map(|n| n / 1000).collect::<Vec<_>>());
        }
        if self.digest.is_some() {
            let tables = self.tables.clone();
            for (name, table) in tables.iter() {
                if table.live || self.touched.contains(&table.id) {
                    let rows = rows_of(self.writer.native_instance(), table)?;
                    let [ordered, any] = hash_of(rows.iter().cloned());
                    writeln!(self.digest.as_mut().unwrap(), "end {name} {} {ordered:x}/{any:x}", rows.len())?;
                }
            }
        }
        Ok(())
    }
}

fn tick_args() -> Vec<u8> {
    [1_u64.to_le_bytes().as_slice(), &[0], &125_000_i64.to_le_bytes(), &u64::MAX.to_le_bytes()].concat()
}

fn points(path: &Path) -> Result<Vec<[f32; 3]>> {
    Ok(std::fs::read(path)?
        .chunks_exact(12)
        .map(|c| std::array::from_fn(|i| f32::from_le_bytes(c[i * 4..][..4].try_into().unwrap())))
        .collect())
}

/// RULES the image of the rules, IMAGE the world, SCENE what to run, DIGEST a file for one line per
/// call, SHOW the call to print in full, PRESSURE to read 32 MiB before each call, WINDOWS samples.
#[test]
#[ignore]
fn run() -> Result<()> {
    let path = Path::new(&var("RULES").context("RULES")?).canonicalize()?;
    let image = unsafe { Image::load(&path)? };
    let library = unsafe { libloading::Library::new(&path)? };
    let draws = unsafe { library.get::<unsafe extern "C" fn(&mut [u64; 2])>(b"bench_draws") }.ok().map(|f| *f);
    let bytes = bsatn::to_vec(&image.describe()?)?;
    unsafe extern "C" fn no_trace(_: abi::Sink) -> abi::Status {
        unreachable!()
    }
    unsafe extern "C" fn no_undo() {
        unreachable!()
    }
    let native = Native::open(&Host { image, trace: no_trace, undo: no_undo }, &bytes)?;
    let tables = native.tables.clone();
    let world = std::path::PathBuf::from(var("IMAGE").context("IMAGE")?);
    let load = world.clone();
    native
        .runtime
        .block_on(native.actor.inspect(move |instance| restore(instance, &tables, &load)))?;
    let tables = native.tables.clone();
    let scene = var("SCENE").context("SCENE")?;
    native.runtime.block_on(native.actor.run(move |writer| -> Result<()> {
        let def = writer.native_instance().def.clone();
        let mut timers = HashMap::new();
        for t in def.tables() {
            if let Some(s) = &t.schedule
                && ROUNDS.contains(&&s.function_name[..])
            {
                let id = tables[&*t.accessor_name].id;
                let ty = writer.native_instance().world.as_ref().unwrap().tables.0[&id].schema.row_type.clone();
                timers.insert(id, (s.function_name.to_string(), s.at_column.0 as usize, ty));
            }
        }
        let mut run = Run {
            writer,
            names: tables.iter().map(|(name, t)| (t.id, name.clone())).collect(),
            tables,
            timers,
            draws,
            digest: var("DIGEST").map(|p| Ok::<_, anyhow::Error>(BufWriter::new(std::fs::File::create(p)?))).transpose()?,
            show: num("SHOW", -1),
            pressure: vec![0; if var("PRESSURE").is_some() { 4 << 20 } else { 0 }],
            touched: HashSet::new(),
            count: 0,
            now: START,
            timed: false,
            work: BTreeMap::new(),
            rounds: vec![],
            usage: usage(),
            kind: 0,
            queue: BinaryHeap::new(),
            armed: HashMap::new(),
            reloads: var("RELOAD").iter().flat_map(|v| v.split(',')).map(|v| {
                let (call, path) = v.split_once(':').unwrap();
                (call.parse().unwrap(), path.to_string())
            }).collect(),
        };
        let windows = num("WINDOWS", 5) as usize;
        match &*scene {
            "npcs" => {
                let (error, _) = run.system("bench_npcs", &[])?;
                std::fs::write(var("OUT").context("OUT")?, error.context("no answer")?)?;
            }
            "extend" => {
                let xyz: Vec<f32> = points(Path::new(&var("PLACES").context("PLACES")?))?.concat();
                run.must("bench_extend", &bsatn::to_vec(&(num("FIRST", 151) as u64, xyz))?)?;
                let to = var("DUMP").context("DUMP")?;
                dump(run.writer.native_instance(), &run.tables, &run.touched, &world, Path::new(&to))?;
            }
            "make" => {
                run.stage(&var("STAGE").context("STAGE")?)?;
                let to = var("DUMP").context("DUMP")?;
                dump(run.writer.native_instance(), &run.tables, &run.touched, &world, Path::new(&to))?;
            }
            "walk" => run.walk(&points(&world.join("places"))?, windows)?,
            other => run.schedules(other, windows)?,
        }
        if !["npcs", "extend", "make"].contains(&&*scene) {
            run.timed = false;
            run.finish()?;
            println!("{}", run.system("bench_awake", &[])?.0.unwrap_or_default());
        }
        Ok(())
    }))?
}
