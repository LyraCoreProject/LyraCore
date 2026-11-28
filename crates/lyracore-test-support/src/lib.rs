mod rng;
pub use rng::Rng;

mod cli_text;
mod fixture_rows;
mod http;
mod module_wasm;
mod native_packet;
mod reducer_connection;
pub mod source_scan;
mod subscription;

pub use fixture_rows::Field;
pub use module_wasm::{module_bytes, module_bytes_with_features};
pub use native_packet::{NativeAudience, NativePacket, NativeRecipient, WorldSessionObserver};
pub use reducer_connection::{ReducerConnection, ReducerRows};
pub use subscription::TableSubscription;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub fn core_root() -> &'static Path {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let path = std::env::var_os("LYRACORE_TEST_CORE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
        let path = path
            .canonicalize()
            .expect("the test Core checkout is missing");
        assert!(
            path.join("module/Cargo.toml").is_file(),
            "not a Core checkout: {path:?}"
        );
        path
    })
}

const POLL_INTERVAL: Duration = Duration::from_millis(50);

pub const POLL_TIMEOUT: Duration = Duration::from_secs(30);

pub fn log_dir() -> PathBuf {
    std::env::temp_dir().join("lyracore-standalone-logs")
}

// Wasmtime keys entries by Module and compiler, and its cache tolerates concurrent processes.
// SpacetimeDB 2.14 publish compiles the whole Module locally to read its schema; cache that by content.
fn schema_extractor(spacetime: &OsString) -> Option<&'static Path> {
    use std::hash::{Hash, Hasher};

    static EXTRACTOR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    EXTRACTOR
        .get_or_init(|| {
            let cli = Path::new(spacetime);
            let cli = if cli.components().count() > 1 {
                cli.to_path_buf()
            } else {
                std::env::split_paths(&std::env::var_os("PATH")?)
                    .map(|dir| dir.join(cli))
                    .find(|path| path.is_file())?
            };
            // The CLI's own default is the standalone beside it; a version-manager shim has none.
            let real = fs::canonicalize(cli)
                .ok()?
                .with_file_name("spacetimedb-standalone");
            if !real.is_file() {
                return None;
            }
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            real.hash(&mut hasher);
            let cache = std::env::temp_dir()
                .join(format!("lyracore-schema-cache-{:016x}", hasher.finish()));
            caching_extractor(&real, &cache)
        })
        .as_deref()
}

// Concurrent cold extractions overrun the CLI's 60 s limit, so the first per content runs alone.
struct ColdExtraction {
    extracted: MutexGuard<'static, BTreeSet<u64>>,
    content: u64,
}

impl ColdExtraction {
    /// Waits for a running cold extraction; returns `None` once this content's schema is cached.
    fn begin(wasm: &[u8]) -> Option<Self> {
        use std::hash::{Hash, Hasher};

        static EXTRACTED: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        wasm.hash(&mut hasher);
        let content = hasher.finish();
        let extracted = EXTRACTED.lock().unwrap_or_else(PoisonError::into_inner);
        (!extracted.contains(&content)).then_some(Self { extracted, content })
    }

    fn cached(mut self) {
        self.extracted.insert(self.content);
    }
}

fn caching_extractor(real: &Path, cache: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    fs::create_dir_all(cache).ok()?;
    // The CLI clears the environment, so the script names every binary by absolute path.
    let body = format!(
        "#!/bin/sh\nset -eu\nsum=$(/usr/bin/cksum < \"$2\")\n\
                 cache=\"{cache}/${{sum% *}}-${{sum#* }}.json\"\n\
                 if [ ! -s \"$cache\" ]; then\n  \"{real}\" \"$@\" > \"$cache.$$\"\n  \
                 /bin/mv \"$cache.$$\" \"$cache\"\nfi\nexec /bin/cat \"$cache\"\n",
        cache = cache.display(),
        real = real.display()
    );
    let staged = cache.join(format!("extract-schema.{}", std::process::id()));
    fs::write(&staged, body).ok()?;
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)).ok()?;
    let script = cache.join("extract-schema.sh");
    fs::rename(&staged, &script).ok()?;
    Some(script)
}

fn share_compile_cache(data_dir: &Path) {
    let shared = std::env::temp_dir().join("lyracore-wasmtime-cache");
    fs::create_dir_all(&shared).expect("failed to create the shared Wasm compile cache");
    let cache = data_dir.join("cache");
    fs::create_dir(&cache).expect("failed to create the standalone cache directory");
    std::os::unix::fs::symlink(&shared, cache.join("wasmtime"))
        .expect("failed to link the shared Wasm compile cache");
}

// A synchronous probe must return on its own; the deadline cannot interrupt it.
pub fn poll_until(timeout: Duration, mut probe: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        let now = Instant::now();
        if now >= deadline {
            return false;
        }

        let succeeded = probe();
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        if succeeded {
            return true;
        }

        thread::sleep(POLL_INTERVAL.min(deadline.duration_since(now)));
    }
}

struct SigningKeys {
    directory: PathBuf,
    startup: Mutex<()>,
}

impl Drop for SigningKeys {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn signing_keys() -> Arc<SigningKeys> {
    static KEYS: Mutex<Weak<SigningKeys>> = Mutex::new(Weak::new());
    let mut shared = KEYS.lock().unwrap();
    if let Some(keys) = shared.upgrade() {
        return keys;
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "lyracore-fixture-keys-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir(&directory).expect("failed to create private fixture signing-key directory");
    let keys = Arc::new(SigningKeys {
        directory,
        startup: Mutex::new(()),
    });
    *shared = Arc::downgrade(&keys);
    keys
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Storage {
    Memory,
    Disk,
}

pub struct Standalone {
    child: Child,
    signing_keys: Arc<SigningKeys>,
    cli_config: PathBuf,
    address: String,
    data_dir: PathBuf,
    log_path: PathBuf,
    published: bool,
    spacetime: OsString,
    server: String,
    database: String,
    storage: Storage,
    fixture_schemas: Mutex<BTreeMap<String, Arc<fixture_rows::FixtureSchema>>>,
    shard_facts: Mutex<BTreeMap<String, Arc<ShardFacts>>>,
}

/// What a direct request needs to shape a call and to name the Shard as the CLI does.
struct ShardFacts {
    identity: String,
    reducers: BTreeMap<String, Vec<cli_text::Parameter>>,
}

fn finished(code: i32, stdout: String, stderr: String) -> Output {
    use std::os::unix::process::ExitStatusExt;

    Output {
        status: std::process::ExitStatus::from_raw(code << 8),
        stdout: stdout.into_bytes(),
        stderr: stderr.into_bytes(),
    }
}

fn interrupted(error: &str) -> Output {
    finished(
        1,
        String::new(),
        format!("{}Error: {error}\n", cli_text::UNSTABLE_WARNING),
    )
}

impl Standalone {
    pub fn start(test_name: &str) -> Self {
        Self::start_with_storage(test_name, Storage::Memory)
    }

    pub fn start_persistent(test_name: &str) -> Self {
        Self::start_with_storage(test_name, Storage::Disk)
    }

    fn start_with_storage(test_name: &str, storage: Storage) -> Self {
        // Tests of one file share a name and a process, and two can start in the same nanosecond.
        static STARTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sequence = STARTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!("{test_name}-{}-{nonce}-{sequence}", std::process::id());
        let data_dir = std::env::temp_dir().join(format!("lyracore-{name}"));
        fs::create_dir(&data_dir).expect("failed to create standalone data directory");
        share_compile_cache(&data_dir);
        let cli_config = data_dir.join("cli.toml");

        let log_dir = log_dir();
        fs::create_dir_all(&log_dir).expect("failed to create the standalone log directory");
        let log_path = log_dir.join(format!("{name}.log"));

        let spacetime = std::env::var_os("SPACETIME_BIN").unwrap_or_else(|| "spacetime".into());
        // The first node must finish creating shared signing keys before the next reads.
        let signing_keys = signing_keys();
        let startup = signing_keys
            .startup
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // A released port stays free only until the node binds it, so reserve inside this lock.
        let listener = TcpListener::bind("127.0.0.1:0").expect("failed to reserve a local port");
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let address = format!("127.0.0.1:{port}");
        let server = format!("http://{address}");
        let child = spawn_node(
            &spacetime,
            &cli_config,
            &address,
            &data_dir,
            &log_path,
            &signing_keys.directory,
            storage,
        );
        let mut standalone = Self {
            child,
            signing_keys: Arc::clone(&signing_keys),
            cli_config,
            address,
            data_dir,
            log_path,
            published: false,
            spacetime,
            server,
            database: name,
            storage,
            fixture_schemas: Mutex::new(BTreeMap::new()),
            shard_facts: Mutex::new(BTreeMap::new()),
        };
        standalone.wait_for_server();
        drop(startup);
        standalone
    }

    pub fn server(&self) -> &str {
        &self.server
    }

    pub fn shard_name(&self) -> &str {
        &self.database
    }

    pub fn cli_config_path(&self) -> &Path {
        &self.cli_config
    }

    pub fn module_logs(&self, lines: usize) -> Output {
        self.command()
            .args([
                "logs",
                "--server",
                &self.server,
                "--format",
                "json",
                "--num-lines",
                &lines.to_string(),
                &self.database,
            ])
            .output()
            .expect("failed to read the test Module logs")
    }

    pub fn owner_token(&self) -> String {
        self.stored_token().expect("private Owner Token is missing")
    }

    fn stored_token(&self) -> Option<String> {
        let config = fs::read_to_string(&self.cli_config).ok()?;
        config.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key.trim() == "spacetimedb_token").then(|| value.trim().trim_matches('"').to_owned())
        })
    }

    fn shard_facts(&self, database: &str, token: Option<&str>) -> Option<Arc<ShardFacts>> {
        let mut known = self.shard_facts.lock().unwrap();
        if let Some(facts) = known.get(database) {
            return Some(Arc::clone(facts));
        }
        let get = |path: &str| {
            http::request(&self.address, "GET", path, token, None, &[])
                .ok()
                .filter(|response| response.status == 200)
        };
        let identity = get(&format!("/v1/database/{database}/identity"))?.body;
        let schema = get(&format!("/v1/database/{database}/schema?version=9"))?.body;
        let facts = Arc::new(ShardFacts {
            identity,
            reducers: cli_text::reducer_parameters(&schema)?,
        });
        known.insert(database.to_owned(), Arc::clone(&facts));
        Some(facts)
    }

    /// `None` leaves the call to the CLI: the node did not run it, or the CLI words the outcome.
    fn call_directly(
        &self,
        database: &str,
        reducer: &str,
        args: &[&str],
        token: Option<&str>,
    ) -> Option<Output> {
        let facts = self.shard_facts(database, token)?;
        let arguments = cli_text::reducer_arguments(facts.reducers.get(reducer)?, args);
        let response = match http::request(
            &self.address,
            "POST",
            &format!("/v1/database/{database}/call/{reducer}"),
            token,
            Some("application/json"),
            arguments.as_bytes(),
        ) {
            Ok(response) => response,
            Err(http::Failure::NotSent) => return None,
            Err(http::Failure::Interrupted(error)) => return Some(interrupted(&error)),
        };
        if !(400..600).contains(&response.status) {
            return Some(finished(
                0,
                String::new(),
                cli_text::UNSTABLE_WARNING.to_owned(),
            ));
        }
        // The node refuses these before the reducer runs, and the CLI adds the signature.
        let refusal = response.body.to_ascii_lowercase();
        if ["invalid arguments", "no such reducer", "no such procedure"]
            .iter()
            .any(|prefix| refusal.starts_with(prefix))
        {
            self.shard_facts.lock().unwrap().remove(database);
            return None;
        }
        let url = format!(
            "{}/v1/database/{}/call/{reducer}",
            self.server, facts.identity
        );
        Some(finished(
            1,
            String::new(),
            cli_text::call_stderr(response.status, &response.body, &url),
        ))
    }

    /// `None` leaves the statement to the CLI: the node did not run it, or it changed nothing.
    fn sql_directly(&self, database: &str, query: &str, token: Option<&str>) -> Option<Output> {
        let response = match http::request(
            &self.address,
            "POST",
            &format!("/v1/database/{database}/sql"),
            token,
            None,
            query.as_bytes(),
        ) {
            Ok(response) => response,
            Err(http::Failure::NotSent) => return None,
            Err(http::Failure::Interrupted(error)) => return Some(interrupted(&error)),
        };
        if (400..600).contains(&response.status) {
            let facts = self.shard_facts(database, token)?;
            let url = format!("{}/v1/database/{}/sql", self.server, facts.identity);
            return Some(finished(
                1,
                String::new(),
                cli_text::sql_stderr(response.status, &response.body, &url),
            ));
        }
        match cli_text::sql_stdout(&response.body) {
            Ok(stdout) => Some(finished(0, stdout, cli_text::UNSTABLE_WARNING.to_owned())),
            Err(cli_text::Unsupported) => {
                let reads = query
                    .trim_start()
                    .get(..6)
                    .is_some_and(|verb| verb.eq_ignore_ascii_case("select"));
                assert!(
                    reads,
                    "the node answered a statement that is not a SELECT in a shape the CLI would \
                     have to render, and running it again would repeat its writes: {query}\n{}",
                    response.body
                );
                None
            }
        }
    }

    pub fn publish_module(&mut self) {
        self.publish_module_bytes(module_bytes());
    }

    pub fn publish_module_bytes(&mut self, wasm: &[u8]) {
        self.publish_bytes(wasm, &[]);
    }

    pub fn publish_module_anonymous(&mut self) {
        self.publish_bytes(module_bytes(), &["--anonymous"]);
    }

    fn publish_bytes(&mut self, wasm: &[u8], extra: &[&str]) {
        let database = self.database.clone();
        self.publish(&database, "published-module.wasm", wasm, extra);
    }

    pub fn publish_named_module_bytes(&mut self, database: &str, wasm: &[u8]) {
        assert!(
            self.storage == Storage::Disk,
            "named databases need durable storage"
        );
        self.publish(database, "published-named-module.wasm", wasm, &[]);
    }

    pub fn describe(&self) -> serde_json::Value {
        self.describe_database(&self.database)
    }

    fn describe_database(&self, database: &str) -> serde_json::Value {
        let output = self
            .command()
            .args(["describe", "-s", &self.server, "--json", database])
            .output()
            .expect("failed to describe the database");
        self.assert_ok(&output);
        serde_json::from_slice(&output.stdout).expect("the schema is not JSON")
    }

    /// Unnamed columns take their declared default or their type's zero; String values are quoted.
    pub fn insert_row(&self, table: &str, fields: &[Field]) {
        self.insert_rows(table, &[fields]);
    }

    pub fn insert_rows(&self, table: &str, rows: &[&[Field]]) {
        self.insert_rows_database(&self.database, table, rows);
    }

    pub fn insert_row_database(&self, database: &str, table: &str, fields: &[Field]) {
        self.insert_rows_database(database, table, &[fields]);
    }

    fn insert_rows_database(&self, database: &str, table: &str, rows: &[&[Field]]) {
        let sql = self.fixture_schema(database).insert(table, rows);
        self.assert_sql_database(database, &sql);
    }

    fn fixture_schema(&self, database: &str) -> Arc<fixture_rows::FixtureSchema> {
        Arc::clone(
            self.fixture_schemas
                .lock()
                .unwrap()
                .entry(database.to_owned())
                .or_insert_with(|| {
                    Arc::new(fixture_rows::FixtureSchema::from_describe(
                        &self.describe_database(database),
                    ))
                }),
        )
    }

    pub fn call(&self, reducer: &str, args: &[&str]) -> Output {
        self.call_database(&self.database, reducer, args)
    }

    pub fn call_database(&self, database: &str, reducer: &str, args: &[&str]) -> Output {
        let direct = self
            .stored_token()
            .and_then(|token| self.call_directly(database, reducer, args, Some(&token)));
        if let Some(output) = direct {
            return output;
        }
        let mut command = self.command();
        command.args(["call", "-s", &self.server, database, reducer, "--"]);
        command.args(args);
        command.output().expect("failed to call reducer")
    }

    pub fn connect_reducers(&self, queries: &[&str]) -> ReducerConnection {
        self.connect_shard_reducers(&self.database, queries)
    }

    pub fn connect_shard_reducers(&self, shard_name: &str, queries: &[&str]) -> ReducerConnection {
        ReducerConnection::connect(
            &self.address,
            shard_name,
            Some(&self.owner_token()),
            queries,
        )
        .expect("failed to connect to fixture as Operator")
    }

    pub fn connect_reducers_anonymous(&self, queries: &[&str]) -> ReducerConnection {
        ReducerConnection::connect(&self.address, &self.database, None, queries)
            .expect("failed to connect anonymously to fixture")
    }

    pub fn subscribe(&self, queries: &[&str]) -> TableSubscription {
        TableSubscription::start(self.command(), &self.server, &self.database, queries)
    }

    pub fn capture_updates(
        &self,
        query: &str,
        count: u32,
        action: impl FnOnce(),
    ) -> Vec<serde_json::Value> {
        struct Subscription(Child);
        impl Drop for Subscription {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut child = Subscription(
            self.command()
                .args([
                    "subscribe",
                    "-s",
                    &self.server,
                    "--print-initial-update",
                    "--timeout",
                    "45",
                    &self.database,
                    query,
                ])
                .stdout(Stdio::piped())
                .spawn()
                .expect("failed to subscribe to fixture"),
        );
        let mut reader = BufReader::new(child.0.stdout.take().unwrap());
        let mut initial = String::new();
        assert!(reader.read_line(&mut initial).unwrap() > 0);
        serde_json::from_str::<serde_json::Value>(&initial).expect("initial subscription result");
        action();
        // Keep the CLI alive until its asynchronous stdout write reaches the pipe.
        let updates: Vec<_> = reader
            .lines()
            .take(count as usize)
            .map(|line| serde_json::from_str(&line.unwrap()).expect("transaction update"))
            .collect();
        assert_eq!(updates.len(), count as usize, "subscription ended early");
        updates
    }

    pub fn assert_call(&self, reducer: &str, args: &[&str]) {
        self.assert_ok(&self.call(reducer, args));
    }

    pub fn assert_call_database(&self, database: &str, reducer: &str, args: &[&str]) {
        self.assert_ok(&self.call_database(database, reducer, args));
    }

    pub fn call_anonymous(&self, reducer: &str, args: &[&str]) -> Output {
        if let Some(output) = self.call_directly(&self.database, reducer, args, None) {
            return output;
        }
        let mut command = self.command();
        command.args([
            "call",
            "-s",
            &self.server,
            "--anonymous",
            &self.database,
            reducer,
        ]);
        command.args(args);
        command.output().expect("failed to call reducer")
    }

    pub fn assert_call_anonymous(&self, reducer: &str, args: &[&str]) {
        self.assert_ok(&self.call_anonymous(reducer, args));
    }

    pub fn clear_schedule(&self, table: &str) {
        self.assert_call("debug_clear_schedule", &[&format!("\"{table}\"")]);
    }

    pub fn assert_sql(&self, query: &str) {
        self.assert_sql_database(&self.database, query);
    }

    /// Writes each named INSERT with every published column in published order first.
    pub fn assert_sql_database(&self, database: &str, query: &str) {
        let query = lyracore_shared::import_sql::in_table_order(query, |table| {
            self.fixture_schema(database).columns(table)
        })
        .unwrap_or_else(|error| panic!("{error}: {query}"));
        self.assert_ok(&self.sql_database(database, &query));
    }

    pub fn query_rows(&self, query: &str) -> Vec<BTreeMap<String, String>> {
        self.query_database_rows(&self.database, query)
    }

    pub fn query_database_rows(
        &self,
        database: &str,
        query: &str,
    ) -> Vec<BTreeMap<String, String>> {
        let output = self.sql_database(database, query);
        self.assert_ok(&output);
        parse_text_rows(&String::from_utf8(output.stdout).expect("SQL output was not UTF-8"))
    }

    pub fn wait_until_call_succeeds(&self, reducer: &str, args: &[&str]) {
        let mut last = None;
        let settled = poll_until(POLL_TIMEOUT, || {
            let output = self.call(reducer, args);
            let ok = output.status.success();
            last = Some(output);
            ok
        });
        assert!(
            settled,
            "{reducer} did not succeed in time\n{}{}",
            describe(last.as_ref().expect("at least one attempt")),
            self.log_tail(),
        );
    }

    fn publish(&mut self, database: &str, file_name: &str, wasm: &[u8], extra: &[&str]) {
        let path = self.data_dir.join(file_name);
        fs::write(&path, wasm).expect("failed to copy private Wasm artifact");
        let mut command = self.command();
        let mut cold_extraction = None;
        if let Some(extractor) = schema_extractor(&self.spacetime) {
            command.env("SPACETIMEDB_SCHEMA_EXTRACTOR", extractor);
            cold_extraction = ColdExtraction::begin(wasm);
        }
        command
            .current_dir(core_root())
            .args(["publish", "-s", &self.server, "--bin-path"])
            .arg(&path)
            .args(extra)
            .args(["-y", database]);
        let output = command.output().expect("failed to start spacetime publish");
        if let Some(extraction) = cold_extraction.filter(|_| output.status.success()) {
            extraction.cached();
        }
        self.assert_output_success(&output, "spacetime publish failed");
        self.fixture_schemas.get_mut().unwrap().remove(database);
        self.shard_facts.get_mut().unwrap().remove(database);
        self.published = true;
    }

    pub fn process_id(&self) -> u32 {
        self.child.id()
    }

    pub fn restart_persistent(&mut self) {
        assert!(self.storage == Storage::Disk, "restart needs disk storage");
        assert!(self.published, "restart needs a published Module");
        self.child.kill().expect("failed to stop owned standalone");
        self.restart();
    }

    fn restart(&mut self) {
        let _ = self.child.wait();
        self.child = spawn_node(
            &self.spacetime,
            &self.cli_config,
            &self.address,
            &self.data_dir,
            &self.log_path,
            &self.signing_keys.directory,
            self.storage,
        );
        self.wait_for_server();
    }

    fn wait_for_server(&mut self) {
        let deadline = Instant::now() + POLL_TIMEOUT;
        loop {
            if self.answers_ping() {
                return;
            }
            if let Some(status) = self.child.try_wait().expect("failed to poll standalone") {
                panic!(
                    "standalone exited before accepting connections: {status}\n{}",
                    self.log_tail()
                );
            }
            assert!(
                Instant::now() < deadline,
                "standalone did not start in time\n{}",
                self.log_tail()
            );
            thread::sleep(POLL_INTERVAL);
        }
    }

    // Another socket can accept on the reserved port before the node binds; only the node answers.
    fn answers_ping(&self) -> bool {
        let Ok(mut stream) = TcpStream::connect(&self.address) else {
            return false;
        };
        let request = format!(
            "GET /v1/ping HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            self.address
        );
        let mut status = [0; 12];
        stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .is_ok()
            && stream.write_all(request.as_bytes()).is_ok()
            && stream.read_exact(&mut status).is_ok()
            && &status == b"HTTP/1.1 200"
    }

    fn sql_database(&self, database: &str, query: &str) -> Output {
        let direct = self
            .stored_token()
            .and_then(|token| self.sql_directly(database, query, Some(&token)));
        if let Some(output) = direct {
            return output;
        }
        self.command()
            .args([
                "sql",
                "-s",
                &self.server,
                "--format",
                "text",
                database,
                query,
            ])
            .output()
            .expect("failed to run SQL query")
    }

    pub fn sql_anonymous(&self, query: &str) -> Output {
        if let Some(output) = self.sql_directly(&self.database, query, None) {
            return output;
        }
        self.command()
            .args([
                "sql",
                "-s",
                &self.server,
                "--anonymous",
                "--format",
                "text",
                &self.database,
                query,
            ])
            .output()
            .expect("failed to run anonymous SQL query")
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.spacetime);
        command.args(["--config-path", self.cli_config.to_str().unwrap()]);
        command
    }

    fn assert_ok(&self, output: &Output) {
        self.assert_output_success(output, &format!("command failed with {}", output.status));
    }

    pub fn assert_output_success(&self, output: &Output, context: &str) {
        assert!(
            output.status.success(),
            "{context}\n{}{}",
            describe(output),
            self.log_tail(),
        );
    }

    fn log_tail(&self) -> String {
        let Ok(log) = fs::read_to_string(&self.log_path) else {
            return String::new();
        };
        let lines: Vec<&str> = log.lines().collect();
        let tail = lines[lines.len().saturating_sub(40)..].join("\n");
        format!("standalone log ({}):\n{tail}\n", self.log_path.display())
    }
}

impl Drop for Standalone {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.data_dir);
    }
}

fn spawn_node(
    spacetime: &OsString,
    cli_config: &Path,
    address: &str,
    data_dir: &Path,
    log_path: &Path,
    signing_key_dir: &Path,
    storage: Storage,
) -> Child {
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
        .expect("failed to open the standalone log");
    let log_err = log.try_clone().expect("failed to share the standalone log");
    let mut command = Command::new(spacetime);
    command
        .args(["--config-path", cli_config.to_str().unwrap()])
        .args([
            "start",
            "--listen-addr",
            address,
            "--data-dir",
            data_dir.to_str().unwrap(),
            "--jwt-key-dir",
            signing_key_dir.to_str().unwrap(),
            "--non-interactive",
        ]);
    if storage == Storage::Memory {
        command.arg("--in-memory");
    }
    command
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err))
        .spawn()
        .expect("failed to start standalone")
}

fn describe(output: &Output) -> String {
    format!(
        "stdout:\n{}\nstderr:\n{}\n",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    )
}

fn parse_text_rows(output: &str) -> Vec<BTreeMap<String, String>> {
    let mut lines = output.lines().filter(|line| !line.trim().is_empty());
    let headers: Vec<&str> = lines
        .next()
        .expect("SQL output had no header")
        .split('|')
        .map(str::trim)
        .collect();
    let separator = lines.next().expect("SQL output had no separator");
    assert!(
        separator.chars().all(|c| c == '-' || c == '+'),
        "unexpected SQL separator: {separator}"
    );

    lines
        .map(|line| {
            let values = text_row_cells(line);
            assert_eq!(
                values.len(),
                headers.len(),
                "unexpected SQL row shape: {line}"
            );
            headers
                .iter()
                .zip(values)
                .map(|(name, value)| ((*name).to_string(), unquote(value)))
                .collect()
        })
        .collect()
}

fn text_row_cells(line: &str) -> Vec<&str> {
    let mut cells = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, character) in line.char_indices() {
        if quoted {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                quoted = false;
            }
        } else if character == '"' {
            quoted = true;
        } else if character == '|' {
            cells.push(line[start..index].trim());
            start = index + 1;
        }
    }
    assert!(!quoted, "unterminated quoted SQL cell: {line}");
    cells.push(line[start..].trim());
    cells
}

fn unquote(value: &str) -> String {
    value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(value)
        .to_string()
}

pub fn actor(guid: impl std::fmt::Display) -> String {
    let guid: u64 = guid.to_string().parse().expect("fixture Character guid");
    format!(r#"{{"guid":{guid},"ownership":null}}"#)
}

// `describe` returns a V10 module definition: a list of sections keyed by kind, such as "Reducers".
pub fn schema_section<'a>(schema: &'a serde_json::Value, kind: &str) -> &'a serde_json::Value {
    schema["sections"]
        .as_array()
        .expect("Module definition sections")
        .iter()
        .find_map(|section| section.get(kind))
        .unwrap_or_else(|| panic!("the Module definition has no {kind} section"))
}

#[cfg(test)]
mod cli_parity;

#[cfg(test)]
mod tests {
    #[test]
    fn the_schema_extractor_runs_once_per_module_content() {
        let root =
            std::env::temp_dir().join(format!("lyracore-extractor-test-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let real = root.join("spacetimedb-standalone");
        let calls = root.join("calls");
        fs::write(
            &real,
            format!(
                "#!/bin/sh\necho x >> {}\necho \"{{\\\"module\\\":\\\"$2\\\"}}\"\n",
                calls.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&real, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let script = caching_extractor(&real, &root.join("cache")).unwrap();
        let module = root.join("module");
        let extract = |bytes: &[u8]| {
            fs::write(&module, bytes).unwrap();
            let output = Command::new(&script)
                .env_clear()
                .args([
                    "extract-schema",
                    module.to_str().unwrap(),
                    "--host-type",
                    "wasm",
                ])
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", describe(&output));
            output.stdout
        };
        let first = extract(b"one");
        assert_eq!(extract(b"one"), first);
        extract(b"two");
        assert_eq!(fs::read_to_string(&calls).unwrap().lines().count(), 2);
        fs::remove_dir_all(&root).unwrap();
    }

    use super::*;
    use std::cell::Cell;

    #[test]
    fn text_rows_preserve_the_addon_reply_separator() {
        let rows = parse_text_rows(
            "id | cmd | payload\n---+-----+--------\n1 | \"example.order.result\" | \"1|Applied\"\n",
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].len(), 3);
        assert_eq!(rows[0]["id"], "1");
        assert_eq!(rows[0]["cmd"], "example.order.result");
        assert_eq!(rows[0]["payload"], "1|Applied");
    }

    #[test]
    fn text_rows_preserve_quoted_separators_inside_structured_values() {
        let rows = parse_text_rows(
            r#"id | payload | state
---+---------+-------
1 | "before \"|\" \\ after" | (some = (message = "A|B"))
"#,
        );
        assert_eq!(rows[0]["payload"], r#"before \"|\" \\ after"#);
        assert_eq!(rows[0]["state"], r#"(some = (message = "A|B"))"#);
    }

    #[test]
    #[should_panic(expected = "unterminated quoted SQL cell")]
    fn text_rows_refuse_an_unterminated_quoted_cell() {
        parse_text_rows("id | payload\n---+--------\n1 | \"1|Applied\n");
    }

    #[test]
    fn an_immediate_success_finishes_on_the_first_probe() {
        let calls = Cell::new(0);

        assert!(poll_until(Duration::from_secs(1), || {
            calls.set(calls.get() + 1);
            true
        }));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn success_after_the_deadline_is_a_timeout() {
        assert!(!poll_until(Duration::from_millis(1), || {
            thread::sleep(Duration::from_millis(10));
            true
        }));
    }

    #[test]
    fn an_expired_budget_starts_no_further_probe() {
        let calls = Cell::new(0);

        assert!(!poll_until(Duration::from_millis(25), || {
            calls.set(calls.get() + 1);
            false
        }));
        assert_eq!(calls.get(), 1);
    }
}
