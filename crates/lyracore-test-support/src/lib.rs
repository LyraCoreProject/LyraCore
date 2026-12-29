mod rng;
pub use rng::Rng;

mod cli_text;
mod fixture_rows;
mod module_artifact;
mod native_packet;
mod reducer_connection;
mod subscription;

pub use fixture_rows::Field;
pub use module_artifact::{module_bytes, module_bytes_with_features};
pub use native_packet::{NativeAudience, NativePacket, NativeRecipient, WorldSessionObserver};
pub use reducer_connection::{ReducerConnection, ReducerRows};
pub use subscription::TableSubscription;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex, PoisonError, Weak};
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

/// The policy a publish to an existing Shard sends; `BreakClients` acknowledges the node's plan,
/// as `spacetime publish --yes` does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrationPolicy {
    Compatible,
    BreakClients,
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
    native_host: Option<OsString>,
    server: String,
    database: String,
    storage: Storage,
    owner_token: String,
    schemas: Mutex<BTreeMap<String, Arc<ShardSchema>>>,
}

struct ShardSchema {
    fixture: fixture_rows::FixtureSchema,
    reducers: BTreeMap<String, Vec<cli_text::Parameter>>,
    rows: Arc<subscription::RowTypes>,
}

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(45);

fn finished(code: i32, stdout: String, stderr: String) -> Output {
    use std::os::unix::process::ExitStatusExt;

    Output {
        status: std::process::ExitStatus::from_raw(code << 8),
        stdout: stdout.into_bytes(),
        stderr: stderr.into_bytes(),
    }
}

impl Standalone {
    pub fn start(test_name: &str) -> Self {
        Self::start_node(test_name, Storage::Memory, native_host())
    }

    pub fn start_persistent(test_name: &str) -> Self {
        Self::start_node(test_name, Storage::Disk, native_host())
    }

    /// Lets a caller without the Operator's token reach the Module on loopback.
    pub fn start_for_strangers(test_name: &str) -> Self {
        Self::start_node(test_name, Storage::Memory, None)
    }

    /// As `start_persistent`, on the node of `start_for_strangers`.
    pub fn start_persistent_for_strangers(test_name: &str) -> Self {
        Self::start_node(test_name, Storage::Disk, None)
    }

    fn start_node(test_name: &str, storage: Storage, native_host: Option<OsString>) -> Self {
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
        if module_artifact::native_fixture().is_none() {
            share_compile_cache(&data_dir);
        }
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
            node_command(native_host.as_ref(), &spacetime, &cli_config, &data_dir),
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
            native_host,
            server,
            database: name,
            storage,
            owner_token: String::new(),
            schemas: Mutex::new(BTreeMap::new()),
        };
        standalone.wait_for_server();
        drop(startup);
        standalone.owner_token = match standalone.native_host {
            Some(_) => fs::read_to_string(standalone.data_dir.join(OPERATOR_TOKEN))
                .expect("the Native Host wrote no Operator token"),
            None => standalone.issue_identity().1,
        };
        standalone
    }

    /// A new identity, in hexadecimal, and the token that calls as it.
    pub fn issue_identity(&self) -> (String, String) {
        let response = self.request("POST", "/v1/identity", None, None, &[]);
        let issued = response.as_ref().ok().and_then(|body| {
            let issued: serde_json::Value = serde_json::from_str(body).ok()?;
            let text = |field: &str| issued[field].as_str().map(str::to_owned);
            text("identity").zip(text("token"))
        });
        issued.unwrap_or_else(|| {
            panic!(
                "the node issued no identity: {response:?}\n{}",
                self.log_tail()
            )
        })
    }

    /// The response body; `Err` holds the node's error text or why it did not answer.
    fn request(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Result<String, String> {
        lyracore_http::request(&self.address, method, path, token, content_type, body)?.accepted()
    }

    pub fn server(&self) -> &str {
        &self.server
    }

    pub fn shard_name(&self) -> &str {
        &self.database
    }

    /// Writes the `spacetime` CLI configuration that holds this fixture's Owner Token.
    pub fn cli_config_path(&self) -> PathBuf {
        let config = format!("spacetimedb_token = \"{}\"\n", self.owner_token);
        fs::write(&self.cli_config, config).expect("failed to write the CLI configuration");
        self.cli_config.clone()
    }

    pub fn module_logs(&self, lines: usize) -> Output {
        let path = format!("/v1/database/{}/logs?num_lines={lines}", self.database);
        match self.request("GET", &path, Some(&self.owner_token), None, &[]) {
            Ok(logs) => finished(0, logs, String::new()),
            Err(error) => finished(1, String::new(), format!("{error}\n")),
        }
    }

    pub fn owner_token(&self) -> String {
        self.owner_token.clone()
    }

    fn schema(&self, database: &str) -> Result<Arc<ShardSchema>, String> {
        let mut known = self.schemas.lock().unwrap();
        if let Some(schema) = known.get(database) {
            return Ok(Arc::clone(schema));
        }
        let definition = self.definition(database)?;
        let schema = Arc::new(ShardSchema {
            fixture: fixture_rows::FixtureSchema::from_describe(&definition),
            reducers: cli_text::reducer_parameters(&definition)
                .ok_or("the Module definition has malformed reducers")?,
            rows: Arc::new(
                subscription::RowTypes::from_definition(&definition)
                    .ok_or("the Module definition has malformed tables")?,
            ),
        });
        known.insert(database.to_owned(), Arc::clone(&schema));
        Ok(schema)
    }

    fn published_schema(&self, database: &str) -> Arc<ShardSchema> {
        self.schema(database).unwrap_or_else(|error| {
            panic!(
                "failed to read the schema of {database}: {error}\n{}",
                self.log_tail()
            )
        })
    }

    fn definition(&self, database: &str) -> Result<serde_json::Value, String> {
        let path = format!("/v1/database/{database}/schema?version=10");
        let body = self.request("GET", &path, Some(&self.owner_token), None, &[])?;
        serde_json::from_str(&body).map_err(|error| error.to_string())
    }

    pub fn uses_native_rules(&self) -> bool {
        module_artifact::native_fixture().is_some()
    }

    pub fn publish_module(&mut self) {
        self.publish_module_bytes(module_bytes());
    }

    pub fn publish_module_bytes(&mut self, module: &[u8]) {
        let database = self.database.clone();
        self.publish(&database, module);
    }

    /// Reports a refusal at either the planning or the installation step.
    pub fn try_publish_module_bytes(
        &mut self,
        module: &[u8],
        policy: MigrationPolicy,
    ) -> Result<(), String> {
        let database = self.database.clone();
        self.try_publish(&database, module, policy)
    }

    pub fn publish_named_module_bytes(&mut self, database: &str, module: &[u8]) {
        assert!(
            self.storage == Storage::Disk,
            "named databases need durable storage"
        );
        self.publish(database, module);
    }

    pub fn describe(&self) -> serde_json::Value {
        self.definition(&self.database).unwrap_or_else(|error| {
            panic!(
                "failed to describe the database: {error}\n{}",
                self.log_tail()
            )
        })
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
        let schema = self.published_schema(database);
        if let Some(argument) = schema.fixture.reducer_rows(table, rows) {
            self.assert_call_database(database, "debug_insert_fixture_rows", &[&argument]);
        } else {
            self.assert_sql_database(database, &schema.fixture.insert(table, rows));
        }
    }

    pub fn call(&self, reducer: &str, args: &[&str]) -> Output {
        self.call_database(&self.database, reducer, args)
    }

    pub fn call_database(&self, database: &str, reducer: &str, args: &[&str]) -> Output {
        self.call_as(database, reducer, args, Some(&self.owner_token))
    }

    /// Fails with the node's error text on stderr; arguments beyond the parameters are dropped.
    fn call_as(&self, database: &str, reducer: &str, args: &[&str], token: Option<&str>) -> Output {
        let called = self.schema(database).and_then(|schema| {
            let parameters = schema
                .reducers
                .get(reducer)
                .ok_or_else(|| format!("{database} has no reducer `{reducer}`"))?;
            self.request(
                "POST",
                &format!("/v1/database/{database}/call/{reducer}"),
                token,
                Some("application/json"),
                cli_text::reducer_arguments(parameters, args).as_bytes(),
            )
        });
        match called {
            Ok(_) => finished(0, String::new(), String::new()),
            Err(error) => finished(1, String::new(), format!("{error}\n")),
        }
    }

    pub fn connect_reducers(&self, queries: &[&str]) -> ReducerConnection {
        self.connect_shard_reducers(&self.database, queries)
    }

    pub fn connect_shard_reducers(&self, shard_name: &str, queries: &[&str]) -> ReducerConnection {
        ReducerConnection::connect(&self.address, shard_name, Some(&self.owner_token), queries)
            .expect("failed to connect to fixture as Operator")
    }

    /// Needs `start_for_strangers`.
    pub fn connect_reducers_anonymous(&self, queries: &[&str]) -> ReducerConnection {
        ReducerConnection::connect(&self.address, &self.database, None, queries)
            .expect("failed to connect anonymously to fixture")
    }

    pub fn subscribe(&self, queries: &[&str]) -> TableSubscription {
        TableSubscription::start(
            &self.address,
            &self.database,
            &self.owner_token,
            queries,
            Arc::clone(&self.published_schema(&self.database).rows),
        )
    }

    /// The first `count` transactions that change the query's rows; panics after 45 s short of it.
    pub fn capture_updates(
        &self,
        query: &str,
        count: u32,
        action: impl FnOnce(),
    ) -> Vec<serde_json::Value> {
        let subscription = self.subscribe(&[query]);
        action();
        let count = count as usize;
        let mut updates = Vec::new();
        let arrived = poll_until(CAPTURE_TIMEOUT, || {
            updates = subscription.updates();
            updates.len() >= count
        });
        assert!(
            arrived,
            "{} of {count} subscription updates arrived in time",
            updates.len()
        );
        updates.truncate(count);
        updates
    }

    pub fn assert_call(&self, reducer: &str, args: &[&str]) {
        self.assert_ok(&self.call(reducer, args));
    }

    /// Sends one `load_rows` batch; `rows` is the BSATN of the table's `Vec<Row>`.
    pub fn assert_load_rows(&self, family: &str, table: &str, mode: &str, rows: &[u8]) {
        let hex: String = rows.iter().map(|byte| format!("{byte:02x}")).collect();
        self.assert_call(
            "load_rows",
            &[
                &format!("{family:?}"),
                &format!("{table:?}"),
                &format!("{{\"{mode}\":[]}}"),
                &format!("\"{hex}\""),
            ],
        );
    }

    pub fn assert_call_database(&self, database: &str, reducer: &str, args: &[&str]) {
        self.assert_ok(&self.call_database(database, reducer, args));
    }

    /// Needs `start_for_strangers`.
    pub fn call_anonymous(&self, reducer: &str, args: &[&str]) -> Output {
        self.call_as(&self.database, reducer, args, None)
    }

    pub fn call_with_token(&self, token: &str, reducer: &str, args: &[&str]) -> Output {
        self.call_as(&self.database, reducer, args, Some(token))
    }

    pub fn clear_schedule(&self, table: &str) {
        self.assert_call("debug_clear_schedule", &[&format!("\"{table}\"")]);
    }

    /// Makes the attacker's main hand due on the next melee tick, past a Character's Swing Clock.
    pub fn force_melee_swing(&self, attacker_guid: u64) {
        self.assert_sql(&format!(
            "UPDATE game_melee_attack SET last_swing_ms = 1, swing_check_ms = 0 \
             WHERE attacker_guid = {attacker_guid}"
        ));
        self.assert_sql(&format!(
            "DELETE FROM game_swing_clock WHERE character_guid = {attacker_guid}"
        ));
    }

    /// Moves an entered Character by SQL. Its cell and viewer row follow, as they do in the Module.
    pub fn move_viewer(&self, guid: u64, columns: &str) {
        self.assert_sql(&format!(
            "UPDATE game_world_entity SET {columns} WHERE guid = {guid}"
        ));
        let at = &self.query_rows(&format!(
            "SELECT x, y FROM game_world_entity WHERE guid = {guid}"
        ))[0];
        let at = |axis: &str| at[axis].parse().expect("a unit has a position");
        let (grid_x, grid_y) = lyracore_shared::spatial::grid_cell(at("x"), at("y"));
        self.assert_sql(&format!(
            "UPDATE game_world_entity SET grid_x = {grid_x}, grid_y = {grid_y}, cell = {} \
             WHERE guid = {guid}",
            lyracore_shared::spatial::grid_cell_id(grid_x, grid_y)
        ));
        self.assert_call("debug_register_aoi_viewer", &[&guid.to_string()]);
    }

    pub fn assert_sql(&self, query: &str) {
        self.assert_sql_database(&self.database, query);
    }

    /// Writes each named INSERT with every published column in published order first; an omitted
    /// column takes its published default.
    pub fn assert_sql_database(&self, database: &str, query: &str) {
        let query = lyracore_shared::import_sql::in_table_order(query, |table| {
            self.published_schema(database).fixture.columns(table)
        })
        .unwrap_or_else(|error| panic!("{error}: {query}"));
        if let Err(error) = self.sql(database, &query, Some(&self.owner_token)) {
            panic!("SQL failed: {error}\n{query}\n{}", self.log_tail());
        }
        // The Module does not see an edit by SQL, so it drops what it holds of the units.
        const FORGET: &str = "debug_forget_sight";
        let schema = self.published_schema(database);
        if schema.reducers.contains_key(FORGET) {
            let forgotten = self.call_database(database, FORGET, &[]);
            // Nobody has entered the World before the claim, so the Module holds nothing.
            if !String::from_utf8_lossy(&forgotten.stderr).contains("operator not claimed") {
                self.assert_ok(&forgotten);
            }
        }
    }

    pub fn query_rows(&self, query: &str) -> Vec<BTreeMap<String, String>> {
        self.query_database_rows(&self.database, query)
    }

    pub fn query_database_rows(
        &self,
        database: &str,
        query: &str,
    ) -> Vec<BTreeMap<String, String>> {
        self.rows(database, query, Some(&self.owner_token))
            .unwrap_or_else(|error| panic!("SQL failed: {error}\n{query}\n{}", self.log_tail()))
    }

    /// Reads as a client that presents no token; `Err` holds the node's error text. Needs
    /// `start_for_strangers`.
    pub fn query_rows_anonymous(
        &self,
        query: &str,
    ) -> Result<Vec<BTreeMap<String, String>>, String> {
        self.rows(&self.database, query, None)
    }

    fn sql(&self, database: &str, query: &str, token: Option<&str>) -> Result<String, String> {
        let path = format!("/v1/database/{database}/sql");
        self.request("POST", &path, token, None, query.as_bytes())
    }

    fn rows(
        &self,
        database: &str,
        query: &str,
        token: Option<&str>,
    ) -> Result<Vec<BTreeMap<String, String>>, String> {
        let body = self.sql(database, query, token)?;
        Ok(
            cli_text::sql_rows(&body).unwrap_or_else(|cli_text::Unsupported| {
                let shown: String = body.chars().take(2_000).collect();
                panic!("the fixture cannot write the rows of `{query}`, which begin: {shown}")
            }),
        )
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

    fn publish(&mut self, database: &str, module: &[u8]) {
        if let Err(refusal) = self.try_publish(database, module, MigrationPolicy::BreakClients) {
            panic!("{refusal}\n{}", self.log_tail());
        }
    }

    fn try_publish(
        &mut self,
        database: &str,
        module: &[u8],
        policy: MigrationPolicy,
    ) -> Result<(), String> {
        let token = Some(self.owner_token.as_str());
        let node = |method: &str, path: &str, body: &[u8]| {
            lyracore_http::request(&self.address, method, path, token, None, body).unwrap_or_else(
                |error| {
                    panic!(
                        "the node did not answer {method} {path}: {error}\n{}",
                        self.log_tail()
                    )
                },
            )
        };
        let digest;
        let (kind, body) = if self.uses_native_rules() {
            digest = module_artifact::install(&self.data_dir, module);
            ("Native", digest.as_bytes())
        } else {
            ("Wasm", module)
        };
        let mut path = format!("/v1/database/{database}?host_type={kind}");
        let exists = node("GET", &format!("/v1/database/{database}"), &[]).status == 200;
        if exists && policy == MigrationPolicy::Compatible {
            path.push_str("&policy=Compatible");
        } else if exists {
            let plan = node(
                "POST",
                &format!("/v1/database/{database}/pre_publish?host_type={kind}"),
                body,
            );
            if plan.status != 200 {
                return Err(format!(
                    "planning a migration of {database} failed ({}): {}",
                    plan.status, plan.body
                ));
            }
            let approval = serde_json::from_str::<serde_json::Value>(&plan.body)
                .ok()
                .and_then(|plan| plan["AutoMigrate"]["token"].as_str().map(str::to_owned));
            let Some(approval) = approval else {
                panic!(
                    "the node planned no automatic migration of {database} ({}): {}\n{}",
                    plan.status,
                    plan.body,
                    self.log_tail()
                );
            };
            path.push_str(&format!("&token={approval}&policy=BreakClients"));
        }
        let published = node("PUT", &path, body);
        if published.status != 200 {
            return Err(format!(
                "publishing {database} failed ({}): {}",
                published.status, published.body
            ));
        }
        self.schemas.get_mut().unwrap().remove(database);
        self.published = true;
        Ok(())
    }

    pub fn process_id(&self) -> u32 {
        self.child.id()
    }

    /// Runs the Shard Start as a new Host would, on the rows of the Shard as they are.
    pub fn start_shard_again(&self) {
        self.start_shard_again_database(&self.database);
    }

    pub fn start_shard_again_database(&self, database: &str) {
        self.assert_call_database(database, "debug_start_shard", &[]);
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
            node_command(
                self.native_host.as_ref(),
                &self.spacetime,
                &self.cli_config,
                &self.data_dir,
            ),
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

/// The Native Host that runs the fixtures in place of the upstream standalone, if one is named.
fn native_host() -> Option<OsString> {
    module_artifact::test_host()
        .map(PathBuf::into_os_string)
        .or_else(|| std::env::var_os("LYRACORE_TEST_NATIVE_HOST").filter(|path| !path.is_empty()))
}

/// The file in a data directory where a Native Host leaves the Operator's token.
const OPERATOR_TOKEN: &str = "operator-token";

fn node_command(
    native_host: Option<&OsString>,
    spacetime: &OsString,
    cli_config: &Path,
    data_dir: &Path,
) -> Command {
    let mut command = match (native_host, module_artifact::test_host()) {
        (Some(host), _) => {
            let mut command = Command::new(host);
            command.env(
                "LYRACORE_NATIVE_OPERATOR_TOKEN",
                data_dir.join(OPERATOR_TOKEN),
            );
            command
        }
        (None, Some(host)) => {
            // Only the private loopback test binary lets strangers through to the Module.
            let mut command = Command::new(host);
            command.env_remove("LYRACORE_NATIVE_OPERATOR_TOKEN");
            command
        }
        (None, None) => {
            let mut command = Command::new(spacetime);
            command.args(["--config-path", cli_config.to_str().unwrap()]);
            return command;
        }
    };
    if module_artifact::native_fixture().is_some() {
        command.env("LYRACORE_RULES_DIR", data_dir);
    } else {
        // Development reload loads a published Wasm Module once, where upstream loads it four times.
        command.env("LYRACORE_NATIVE_DEV", "1");
    }
    command
}

fn spawn_node(
    mut command: Command,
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
    command.args([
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

pub fn actor(guid: impl std::fmt::Display) -> String {
    let guid: u64 = guid.to_string().parse().expect("fixture Character guid");
    format!(r#"{{"guid":{guid},"ownership":null}}"#)
}

/// The accessor of a table, from the stored name that a subscription update carries.
pub(crate) fn accessor(stored: &str) -> &str {
    stored.strip_prefix("volatile_").unwrap_or(stored)
}

// The V10 Module definition is a list of sections keyed by kind, such as "Reducers".
pub fn schema_section<'a>(schema: &'a serde_json::Value, kind: &str) -> &'a serde_json::Value {
    schema["sections"]
        .as_array()
        .expect("Module definition sections")
        .iter()
        .find_map(|section| section.get(kind))
        .unwrap_or_else(|| panic!("the Module definition has no {kind} section"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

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
