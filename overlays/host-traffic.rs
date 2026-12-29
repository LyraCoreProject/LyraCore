//! The whole Host with recorded rules, and players on loopback in a second process.
//! `HOSTBENCH_DIR` holds the recording and `LYRACORE_RULES_DIR` the replayer.
use super::*;
use crate::StandaloneOptions;
use spacetimedb::config::CertificateAuthority;
use spacetimedb::db::{Config, Storage};
use spacetimedb::messages::control_db::HostType;
use spacetimedb::util::jobs::JobCores;
use spacetimedb_client_api::{ControlStateWriteAccess, DatabaseDef};
use spacetimedb_paths::cli::{PrivKeyPath, PubKeyPath};
use spacetimedb_paths::server::ServerDataDir;
use spacetimedb_paths::FromPathUnchecked;
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use wow_srp::normalized_string::NormalizedString;

unsafe extern "C" {
    fn clock_gettime(clock: i32, ts: *mut [i64; 2]) -> i32;
    fn getsockopt(fd: i32, level: i32, name: i32, value: *mut u8, len: *mut u32) -> i32;
    fn dlopen(name: *const std::ffi::c_char, flags: i32) -> *mut std::ffi::c_void;
    fn dlsym(
        handle: *mut std::ffi::c_void,
        name: *const std::ffi::c_char,
    ) -> *mut std::ffi::c_void;
}

fn clock_ns(clock: i32) -> u64 {
    let mut ts = [0; 2];
    unsafe { clock_gettime(clock, &mut ts) };
    ts[0] as u64 * 1_000_000_000 + ts[1] as u64
}
fn now_us() -> u64 {
    clock_ns(1) / 1000
}
fn var<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name).map_or(default, |v| v.parse().ok().expect("a number"))
}

/// CPU nanoseconds and context switches of each kind of thread.
fn threads() -> BTreeMap<String, [u64; 3]> {
    let mut all = BTreeMap::<String, [u64; 3]>::new();
    for task in std::fs::read_dir("/proc/self/task").unwrap().flatten() {
        let read = |file: &str| std::fs::read_to_string(task.path().join(file)).unwrap_or_default();
        let (name, stat, status) = (read("comm"), read("schedstat"), read("status"));
        let name = name.trim();
        let name = if name.starts_with("rules-") { "writer" } else { name };
        let switches = |kind: &str| {
            let line = status.lines().find(|line| line.starts_with(kind));
            line.and_then(|line| line.split_whitespace().nth(1)?.parse().ok()).unwrap_or(0)
        };
        let row = all.entry(name.to_string()).or_default();
        row[0] += stat.split(' ').next().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0);
        row[1] += switches("voluntary_ctxt_switches");
        row[2] += switches("nonvoluntary_ctxt_switches");
    }
    all
}

pub fn run() {
    if std::env::var_os("HOSTBENCH_PORT").is_some() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(var("PLAYER_THREADS", 4))
            .enable_all()
            .build();
        return runtime.unwrap().block_on(players());
    }
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(var("HOST_THREADS", 2)).enable_all().build();
    runtime.unwrap().block_on(host()).unwrap();
}

async fn host() -> Result<()> {
    let root = std::path::PathBuf::from(std::env::var("HOSTBENCH_DATA")?);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root)?;
    let data = Arc::new(ServerDataDir::from_path_unchecked(root.join("data")));
    data.create()?;
    let keys = CertificateAuthority {
        jwt_pub_key_path: PubKeyPath(root.join("public")),
        jwt_priv_key_path: PrivKeyPath(root.join("private")),
    };
    keys.get_or_create_keys()?;
    let options = StandaloneOptions {
        db_config: Config { storage: Storage::Disk, page_pool_max_size: None },
        durability: Default::default(),
        websocket: Default::default(),
        module_http: Default::default(),
        wasm: Default::default(),
        v8: Default::default(),
    };
    let env = StandaloneEnv::init(options, &keys, data, JobCores::without_pinned_cores()).await?;
    // Nothing calls another Shard here.
    env.configure_idc(9)?;
    let (owner, database) = (Identity::from_byte_array([1; 32]), Identity::from_byte_array([2; 32]));
    let digest = std::env::var("HOSTBENCH_RULES")?;
    let program_bytes = spacetimedb::host::native::publish::descriptor(digest.clone().into()).await?;
    let spec = DatabaseDef {
        database_identity: database,
        program_bytes,
        num_replicas: None,
        host_type: HostType::Native,
        parent: None,
        organization: None,
    };
    let policy = spacetimedb_schema::auto_migrate::MigrationPolicy::Compatible;
    env.publish_database(&owner, spec, policy, Default::default()).await?;
    env.create_dns_record(&owner, &"bench".parse()?, &database).await?;

    let listener = listen("127.0.0.1:0".parse()?)?;
    let port = listener.local_addr()?.port();
    let (_stop, stopping) = watch::channel(false);
    let port_ = GamePort { kind: Listener::World, database: "bench".into(), listener };
    tokio::spawn(accept(env.clone(), port_, stopping));

    let cpus = std::env::var("HOSTBENCH_CPUS").unwrap_or("0-3".into());
    let mut child = std::process::Command::new("taskset")
        .args(["-c", &cpus])
        .arg(std::env::current_exe()?)
        .env("HOSTBENCH_PORT", port.to_string())
        .env_remove("LD_PRELOAD")
        .env("LLVM_PROFILE_FILE", "/dev/null")
        .env_remove("LIVE_PROFILE")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    let mut tell = child.stdin.take().unwrap();
    let mut said = std::io::BufReader::new(child.stdout.take().unwrap()).lines();
    let mut hear = move |what: &str| loop {
        let line = said.next().context("the players ended")??;
        if let Some(rest) = line.strip_prefix(what) {
            return Ok::<_, anyhow::Error>(rest.to_string());
        }
        eprintln!("players: {line}");
    };
    tokio::task::block_in_place(|| hear("ready"))?;
    tokio::time::sleep(Duration::from_secs(var("SETTLE", 8))).await;
    let window = Duration::from_secs(var("WINDOW", 35));
    let spun = spun_ns(&digest);
    if let Ok(dir) = std::env::var("LIVE_PROFILE") {
        std::fs::write(std::path::Path::new(&dir).join("go"), "")?;
    }
    writeln!(tell, "mark")?;
    let (at, cpu, before, spun_before) = (Instant::now(), clock_ns(2), threads(), spun());
    tokio::time::sleep(window).await;
    let (took, cpu, after, spun) =
        (at.elapsed().as_secs_f64(), clock_ns(2) - cpu, threads(), spun() - spun_before);
    writeln!(tell, "end")?;
    let result = tokio::task::block_in_place(|| hear("result "))?;
    child.wait()?;
    if let Ok(dir) = std::env::var("LIVE_PROFILE") {
        std::fs::remove_file(std::path::Path::new(&dir).join("go"))?;
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    let rate = |ns: u64| (ns as f64 / 1e6 / took * 100.0).round() / 100.0;
    let groups: BTreeMap<_, _> = after
        .iter()
        .map(|(name, now)| {
            let was = before.get(name).copied().unwrap_or_default();
            let of = |i: usize| now[i].saturating_sub(was[i]);
            let per_s = |n: u64| (n as f64 / took).round();
            (name.clone(), serde_json::json!([rate(of(0)), per_s(of(1)), per_s(of(2))]))
        })
        .collect();
    let writer = after["writer"][0] - before["writer"][0];
    println!(
        "{}",
        serde_json::json!({
            "seconds": took, "whole": rate(cpu), "else": rate(cpu - writer),
            "writer_host": rate(writer.saturating_sub(spun)), "rules": rate(spun),
            "threads": groups, "players": serde_json::from_str::<serde_json::Value>(&result)?,
        })
    );
    // The measurement is over, so nothing here needs an orderly stop.
    let _ = std::fs::remove_dir_all(&root);
    std::process::exit(0);
}


/// Reads the time that the replayer spent in place of the rules.
fn spun_ns(digest: &str) -> impl Fn() -> u64 {
    let path = format!("{}/{digest}/rules.so\0", std::env::var("LYRACORE_RULES_DIR").unwrap());
    let read = unsafe {
        let library = dlopen(path.as_ptr().cast(), 2 | 4);
        assert!(!library.is_null(), "the rules are not loaded");
        let symbol = dlsym(library, c"hostbench_spun_ns".as_ptr());
        std::mem::transmute::<*mut std::ffi::c_void, extern "C" fn() -> u64>(symbol)
    };
    move || read()
}

#[derive(Default)]
struct Seen {
    bytes: AtomicU64,
    reads: AtomicU64,
    opcodes: Mutex<BTreeMap<u16, [u64; 2]>>,
    /// Microseconds from another player's movement, from a commit, and from the probe's request.
    delays: Mutex<[Vec<u32>; 3]>,
    fd: std::sync::atomic::AtomicI32,
    segments: AtomicU64,
}
static COUNTING: AtomicBool = AtomicBool::new(false);
static MOVING: AtomicBool = AtomicBool::new(false);

/// The data segments that a socket received, one for each write of the Host up to the loopback MTU.
fn segments(fd: i32) -> u64 {
    let (mut info, mut len) = ([0_u8; 256], 256_u32);
    assert_eq!(unsafe { getsockopt(fd, 6, 11, info.as_mut_ptr(), &mut len) }, 0);
    // tcpi_data_segs_in
    u32::from_le_bytes(info[152..156].try_into().unwrap()).into()
}

async fn players() {
    // Players that never sleep, so that no write has to wake their processor.
    for _ in 0..var("PLAYER_SPIN", 0) {
        tokio::spawn(async {
            loop {
                tokio::task::yield_now().await;
            }
        });
    }
    let count: usize = var("PLAYERS", 301);
    let port: u16 = var("HOSTBENCH_PORT", 0);
    let mut seen = vec![];
    let mut entering = JoinSet::new();
    for player in 0..=count {
        let mine = Arc::new(Seen::default());
        seen.push(mine.clone());
        entering.spawn(async move {
            enter(player, player == count, port, mine).await.unwrap();
        });
        while entering.len() > 16 {
            entering.join_next().await.unwrap().unwrap();
        }
    }
    while let Some(entered) = entering.join_next().await {
        entered.unwrap();
    }
    MOVING.store(true, Relaxed);
    // The test runner has begun this line.
    println!("\nready");
    let mut lines = tokio::task::block_in_place(|| std::io::stdin().lines());
    let mut wait = |what: &str| {
        let line = tokio::task::block_in_place(|| lines.next()).unwrap().unwrap();
        assert_eq!(line, what);
    };
    wait("mark");
    for player in &seen {
        player.segments.store(segments(player.fd.load(Relaxed)), Relaxed);
    }
    COUNTING.store(true, Relaxed);
    let start = Instant::now();
    wait("end");
    COUNTING.store(false, Relaxed);
    let took = start.elapsed().as_secs_f64();
    let sum = |of: &dyn Fn(&Seen) -> u64| {
        (seen.iter().map(|p| of(p)).sum::<u64>() as f64 / took).round()
    };
    let writes = sum(&|p| segments(p.fd.load(Relaxed)) - p.segments.load(Relaxed));
    let mut opcodes = BTreeMap::<String, [f64; 2]>::new();
    let mut delays: [Vec<u32>; 3] = Default::default();
    for player in &seen {
        for (opcode, [count, bytes]) in player.opcodes.lock().unwrap().iter() {
            let total = opcodes.entry(format!("{opcode:#x}")).or_default();
            total[0] += *count as f64 / took;
            total[1] += *bytes as f64 / took;
        }
        for (all, some) in delays.iter_mut().zip(player.delays.lock().unwrap().iter()) {
            all.extend(some);
        }
    }
    opcodes.retain(|_, of| {
        *of = of.map(f64::round);
        of[0] > 1.0
    });
    let delays = delays.map(|mut all| {
        all.sort_unstable();
        let at = |q: f64| {
            let i = (all.len() as f64 * q) as usize;
            all.get(i).map_or(0.0, |us| (f64::from(*us) / 10.0).round() / 100.0)
        };
        serde_json::json!({"n": all.len(), "p50": at(0.5), "p95": at(0.95), "p99": at(0.99)})
    });
    let [relay, commit, probe] = delays;
    let result = serde_json::json!({
        "bytes": sum(&|p| p.bytes.load(Relaxed)), "writes": writes, "reads": sum(&|p| p.reads.load(Relaxed)),
        "opcodes": opcodes, "relay_ms": relay, "commit_ms": commit, "probe_ms": probe,
    });
    println!("result {result}");
    std::process::exit(0);
}

async fn enter(player: usize, probe: bool, port: u16, seen: Arc<Seen>) -> Result<()> {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await?;
    socket.set_nodelay(true)?;
    seen.fd.store(socket.as_raw_fd(), Relaxed);
    let mut challenge = [0; 8];
    socket.read_exact(&mut challenge).await?;
    let server_seed = u32::from_le_bytes(challenge[4..].try_into()?);
    let seed = ProofSeed::new();
    let client_seed = seed.seed();
    let name = NormalizedString::new(format!("BENCH{player}"))?;
    let (proof, crypto) = seed.into_client_header_crypto(&name, [7; 40], server_seed);
    let mut hello = vec![0, 32];
    hello.extend(0x1ed_u32.to_le_bytes());
    hello.extend(client_seed.to_le_bytes());
    hello.extend(proof);
    hello.extend((player as u32).to_le_bytes());
    socket.write_all(&hello).await?;
    let (mut encrypt, mut decrypt) = crypto.split();
    let (read, mut write) = socket.into_split();
    let (entered, ready) = oneshot::channel();
    tokio::spawn(async move {
        let mut entered = Some(entered);
        let mut read = read;
        let (mut buffer, mut held) = (vec![0; 256 * 1024], 0);
        let mut header = None;
        loop {
            let n = read.read(&mut buffer[held..]).await.unwrap();
            assert_ne!(n, 0, "the Host closed player {player}");
            let now = now_us();
            held += n;
            let counting = COUNTING.load(Relaxed);
            if counting {
                seen.bytes.fetch_add(n as u64, Relaxed);
                seen.reads.fetch_add(1, Relaxed);
            }
            let mut at = 0;
            let mut opcodes = seen.opcodes.lock().unwrap();
            let mut delays = seen.delays.lock().unwrap();
            loop {
                let rest = &buffer[at..held];
                let (size, opcode) = match header {
                    Some(header) => header,
                    None if rest.len() < 4 => break,
                    None => {
                        let plain = decrypt.decrypt_server_header(rest[..4].try_into().unwrap());
                        (usize::from(plain.size) + 2, plain.opcode)
                    }
                };
                header = Some((size, opcode));
                if rest.len() < size {
                    break;
                }
                let body = &rest[4..size];
                (header, at) = (None, at + size);
                if opcode == SMSG_AUTH_RESPONSE {
                    entered.take().unwrap().send(()).unwrap();
                }
                if !counting {
                    continue;
                }
                let count = opcodes.entry(opcode).or_default();
                count[0] += 1;
                count[1] += size as u64;
                match opcode {
                    0xee | 0xda | 0xb5 => {
                        let sent = u32::from_le_bytes(body[body.len() - 4..].try_into().unwrap());
                        delays[0].push((now as u32).wrapping_sub(sent));
                    }
                    0xdd => {
                        let sent = u64::from_le_bytes(body[body.len() - 8..].try_into().unwrap());
                        delays[1].push((now - sent) as u32);
                    }
                    0x1dd => {
                        let sent = u32::from_le_bytes(body.try_into().unwrap());
                        delays[2].push((now as u32).wrapping_sub(sent));
                    }
                    _ => {}
                }
            }
            buffer.copy_within(at..held, 0);
            held -= at;
        }
    });
    ready.await?;
    tokio::spawn(async move {
        while !MOVING.load(Relaxed) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let mut send = async |opcode: u32, body: &[u8]| {
            let mut packet = encrypt.encrypt_client_header(body.len() as u16 + 4, opcode).to_vec();
            packet.extend(body);
            write.write_all(&packet).await.unwrap();
        };
        let start = Instant::now();
        if probe {
            for n in 0_u64.. {
                tokio::time::sleep(Duration::from_millis(20 + n * 37 % 60)).await;
                send(0x1dc, &[(now_us() as u32).to_le_bytes(), [0; 4]].concat()).await;
            }
        }
        tokio::time::sleep(Duration::from_micros(player as u64 * 104_729 % 500_000)).await;
        let mut beat = tokio::time::interval(Duration::from_millis(500));
        let mut phase = player as f32;
        for n in 0_usize.. {
            beat.tick().await;
            phase += 0.5 * 7.0 / 6.0;
            let pose = |facing: f32, late: u32| {
                let mut body = 1_u32.to_le_bytes().to_vec();
                body.extend((start.elapsed().as_millis() as u32 + 1000 + late).to_le_bytes());
                for value in [-8900.0 + 6.0 * phase.cos(), -100.0 + 6.0 * phase.sin(), 80.0, facing] {
                    body.extend(value.to_le_bytes());
                }
                body.extend((now_us() as u32).to_le_bytes());
                body
            };
            let facing = phase.rem_euclid(6.28);
            send(if n == 0 { 0xb5 } else { 0xee }, &pose(facing, 0)).await;
            if (player + n) % 4 == 0 {
                send(0xda, &pose((facing + 0.5).rem_euclid(6.28), 1)).await;
            }
        }
    });
    Ok(())
}
