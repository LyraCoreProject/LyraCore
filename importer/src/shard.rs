use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::load::{hex_text, Batch, Mode, Published, TableLoad, LOAD_ROWS};

/// The target Shard. The first request resolves the node and the Operator's token and reads the
/// published Module definition once for the Shard and all its clones; see
/// `docs/data-ingestion.md` for how `--server` resolves.
#[derive(Clone)]
pub(crate) struct Shard {
    pub(crate) server: String,
    pub(crate) db: String,
    node: Arc<OnceLock<Node>>,
    published: Arc<OnceLock<Published>>,
}

struct Node {
    address: String,
    token: String,
}

impl Shard {
    pub(crate) fn new(server: String, db: String) -> Result<Self> {
        if db.is_empty()
            || !db
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            bail!("--db {db:?} is not a Shard name: use lowercase letters, digits and hyphens");
        }
        Ok(Self {
            server,
            db,
            node: Arc::default(),
            published: Arc::default(),
        })
    }

    pub(crate) fn call_reducer(&self, reducer: &str, payload: &str) -> Result<()> {
        self.call_reducer_args(reducer, &[json!(payload)])
    }

    pub(crate) fn call_reducer_args(&self, reducer: &str, args: &[Value]) -> Result<()> {
        let body = serde_json::to_vec(args).context("encode reducer arguments")?;
        self.request(
            "POST",
            &format!("/v1/database/{}/call/{reducer}", self.db),
            Some("application/json"),
            &body,
        )
        .map_err(|error| anyhow!("{reducer} failed: {error:#}"))?;
        Ok(())
    }

    pub(crate) fn stamp_family(
        &self,
        family: &str,
        source_sha: &str,
        file_hash: &str,
        row_count: u64,
    ) -> Result<()> {
        self.call_reducer_args(
            "stamp_import_meta",
            &[
                json!(family),
                json!(source_sha),
                json!(file_hash),
                json!(row_count),
            ],
        )
        .with_context(|| format!("stamp_import_meta({family})"))
    }

    /// A Shard on a test node, reached with the node's own CLI configuration.
    #[cfg(test)]
    pub(crate) fn on(node: &lyracore_test_support::Standalone) -> Self {
        let shard = Self::new(node.server().to_owned(), node.shard_name().to_owned()).unwrap();
        let config = std::fs::read_to_string(node.cli_config_path()).unwrap();
        let resolved = Node::resolve(&shard.server, toml::from_str(&config).unwrap()).unwrap();
        assert!(shard.node.set(resolved).is_ok());
        shard
    }

    /// Sends `table` an empty `insert` for `family`. It commits nothing, and fails when the
    /// published `load_rows` does not load that table for that family.
    pub(crate) fn probe(&self, family: &str, table: &str) -> Result<()> {
        self.call_reducer_args(
            LOAD_ROWS.0,
            &[
                json!(family),
                json!(table),
                Mode::Insert.json(),
                json!(hex_text(&0u32.to_le_bytes())),
            ],
        )
    }

    /// Encodes every load against the published Module and probes each table, so a Module that
    /// cannot take a load refuses the run before its first write.
    pub(crate) fn prepare_loads(&self, loads: &[TableLoad]) -> Result<Vec<Batch>> {
        if loads.is_empty() {
            return Ok(Vec::new());
        }
        let published = self.published()?;
        published.require_load_rows()?;
        let mut tables = std::collections::BTreeSet::new();
        let mut batches = Vec::new();
        for load in loads {
            if !tables.insert((load.family, load.table)) {
                bail!(
                    "the plan loads {} for the {} family twice; each load clears the other",
                    load.table,
                    load.family
                );
            }
            batches.extend(published.batches(load, LOAD_BATCH_BYTES)?);
        }
        for (family, table) in tables {
            self.probe(family, table).with_context(|| format!("the Shard's Module cannot load {table} for the {family} family: publish the Module from this importer's checkout, then import"))?;
        }
        Ok(batches)
    }

    /// Sends each batch as one `load_rows` transaction, in order.
    pub(crate) fn load(&self, batches: &[Batch]) -> Result<()> {
        let mut at = 0;
        while at < batches.len() {
            let table = &batches[at];
            let started = Instant::now();
            let end = at
                + batches[at..]
                    .iter()
                    .take_while(|batch| batch.family == table.family && batch.table == table.table)
                    .count();
            let (mut rows, mut bytes) = (0, 0);
            for (index, batch) in batches[at..end].iter().enumerate() {
                self.call_reducer_args(
                    LOAD_ROWS.0,
                    &[
                        json!(batch.family),
                        json!(batch.table),
                        batch.mode.json(),
                        json!(hex_text(&batch.rows)),
                    ],
                )
                .with_context(|| {
                    format!(
                        "{} {} batch {} of {}",
                        batch.family,
                        batch.table,
                        index + 1,
                        end - at
                    )
                })?;
                rows += batch.row_count;
                bytes += batch.rows.len();
            }
            eprintln!(
                "{} {}: {rows} rows in {} load_rows calls, {bytes} BSATN bytes, {:.2}s",
                table.family,
                table.table,
                end - at,
                started.elapsed().as_secs_f64()
            );
            at = end;
        }
        Ok(())
    }

    // Each SQL statement commits separately; a failed sequence requires an idempotent rerun.
    pub(crate) fn run_sql_statements(&self, stmts: &[String], label: &str) -> Result<()> {
        let stmts = in_published_order(stmts, self.published()?)
            .with_context(|| format!("{label}: no import statements applied"))?;
        for (n, s) in stmts.iter().enumerate() {
            eprintln!(
                "{label} sql [{}/{}]: {}…",
                n + 1,
                stmts.len(),
                s.char_indices()
                    .nth(60)
                    .map_or(s.as_str(), |(at, _)| &s[..at])
            );
            self.sql(s)
                .map_err(|error| anyhow!("statement {} failed: {error:#}", n + 1))?;
        }
        Ok(())
    }

    /// The node's SQL response body: one `{schema, rows}` object per statement.
    pub(crate) fn query_json(&self, label: &str, query: &str) -> Result<String> {
        self.sql(query)
            .map_err(|error| anyhow!("{label} SQL query failed: {error:#}\n  query: {query}"))
    }

    fn sql(&self, statement: &str) -> Result<String> {
        self.request(
            "POST",
            &format!("/v1/database/{}/sql", self.db),
            None,
            statement.as_bytes(),
        )
    }

    pub(crate) fn published(&self) -> Result<&Published> {
        if let Some(published) = self.published.get() {
            return Ok(published);
        }
        let definition = self
            .send(
                "GET",
                &format!("/v1/database/{}/schema?version=10", self.db),
                None,
                &[],
            )
            .context("read the Module definition")?;
        let published = Published::read(
            &serde_json::from_str(&definition).context("parse the Module definition")?,
        )?;
        Ok(self.published.get_or_init(|| published))
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Result<String> {
        self.published()?;
        self.send(method, path, content_type, body)
    }

    fn send(
        &self,
        method: &str,
        path: &str,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Result<String> {
        if body.len() > NODE_BODY_LIMIT {
            bail!(
                "the request body is {} bytes; the node accepts at most {NODE_BODY_LIMIT}",
                body.len()
            );
        }
        let node = self.node()?;
        let response = lyracore_http::request(
            &node.address,
            method,
            path,
            Some(&node.token),
            content_type,
            body,
        )
        .map_err(|error| anyhow!("{} did not answer: {error}", node.address))?;
        if !(200..300).contains(&response.status) {
            bail!("HTTP {}: {}", response.status, response.body.trim_end());
        }
        Ok(response.body)
    }

    fn node(&self) -> Result<&Node> {
        if let Some(node) = self.node.get() {
            return Ok(node);
        }
        let path = cli_config_path()?;
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => {
                return Err(error).with_context(|| format!("read {}", path.display()));
            }
        };
        // A TOML error quotes the offending line, which may hold the token.
        let config: CliConfig = toml::from_str(&text)
            .map_err(|_| anyhow!("{} is not a SpacetimeDB CLI configuration", path.display()))?;
        let node = Node::resolve(&self.server, config)
            .with_context(|| format!("reach --server {} with {}", self.server, path.display()))?;
        Ok(self.node.get_or_init(|| node))
    }
}

/// The part of the SpacetimeDB CLI's `cli.toml` that names nodes and the caller's identity.
#[derive(Deserialize)]
struct CliConfig {
    spacetimedb_token: Option<String>,
    #[serde(default)]
    server_configs: Vec<SavedServer>,
}

#[derive(Deserialize)]
struct SavedServer {
    nickname: Option<String>,
    host: String,
    protocol: String,
}

impl Node {
    fn resolve(server: &str, config: CliConfig) -> Result<Self> {
        let (protocol, host) = match server.split_once("://") {
            Some((protocol, rest)) => (protocol, rest.trim_end_matches('/')),
            None => match config
                .server_configs
                .iter()
                .find(|saved| saved.nickname.as_deref() == Some(server) || saved.host == server)
            {
                Some(saved) => (saved.protocol.as_str(), saved.host.as_str()),
                None if server == "local" => ("http", "127.0.0.1:3000"),
                None => {
                    bail!("no saved server is named {server}; pass --server http://<host>:<port>")
                }
            },
        };
        if protocol != "http" {
            bail!("the importer reaches a node over http, not {protocol}; reach a remote node through an SSH tunnel to its loopback listener");
        }
        let token = config.spacetimedb_token.context(
            "the configuration holds no spacetimedb_token; set LYRACORE_SPACETIME_CONFIG_PATH to the Operator's configuration",
        )?;
        let has_port = host
            .rsplit_once(':')
            .is_some_and(|(_, port)| !port.contains(']'));
        let address = if has_port {
            host.to_owned()
        } else {
            format!("{host}:80")
        };
        Ok(Self { address, token })
    }
}

// The SpacetimeDB 2.14 CLI keeps its configuration under the XDG configuration directory, and
// its `xdg` crate ignores a relative XDG_CONFIG_HOME.
fn cli_config_path() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("LYRACORE_SPACETIME_CONFIG_PATH") {
        return Ok(path.into());
    }
    let base = match std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|base| base.is_absolute())
    {
        Some(base) => base,
        None => PathBuf::from(
            std::env::var_os("HOME")
                .context("HOME is unset; set LYRACORE_SPACETIME_CONFIG_PATH")?,
        )
        .join(".config"),
    };
    Ok(base.join("spacetime/cli.toml"))
}

// axum's default request body limit, which the node keeps on its call and SQL routes.
const NODE_BODY_LIMIT: usize = 2 * 1024 * 1024;

// The call route takes JSON only, so a batch travels as hex at twice its size; 4 KiB is left
// for the other arguments.
pub(crate) const LOAD_BATCH_BYTES: usize = (NODE_BODY_LIMIT - 4096) / 2;

fn in_published_order(stmts: &[String], published: &Published) -> Result<Vec<String>> {
    use lyracore_shared::import_sql::{migration_default, PublishedColumn};
    stmts
        .iter()
        .map(|sql| {
            lyracore_shared::import_sql::in_table_order(sql, |table| {
                let columns = published.tables.get(table)?;
                Some(
                    columns
                        .iter()
                        .map(|column| PublishedColumn {
                            name: column.name.clone(),
                            default: migration_default(table, &column.name).map(str::to_owned),
                        })
                        .collect(),
                )
            })
            .map_err(anyhow::Error::msg)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::Row;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    fn definition() -> Value {
        let column = |name: &str| json!({"name": {"some": name}, "algebraic_type": {"U32": []}});
        json!({"sections": [
            {"Typespace": {"types": [
                {"Product": {"elements": [column("id")]}},
                {"Product": {"elements": [
                    column("faction_id"),
                    column("base_standing"),
                    column("base_race_mask_1"),
                ]}},
                {"Sum": {"variants": [
                    {"name": {"some": "clear"}, "algebraic_type": {"Product": {"elements": []}}},
                    {"name": {"some": "insert"}, "algebraic_type": {"Product": {"elements": []}}},
                    {"name": {"some": "scoped"}, "algebraic_type": {"Array": {"U64": []}}},
                ]}},
            ]}},
            {"Tables": [{"source_name": "game_faction", "product_type_ref": 1}]},
            {"Reducers": [{"source_name": "load_rows", "params": {"elements": [
                column("family"),
                column("table"),
                {"name": {"some": "mode"}, "algebraic_type": {"Ref": 2}},
                column("rows"),
            ]}}]},
        ]})
    }

    /// A node that answers each request in turn from `replies` and records what it received.
    fn node(replies: Vec<(u16, String)>) -> (Shard, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (sent, received) = mpsc::channel();
        std::thread::spawn(move || {
            for (status, body) in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut chunk = [0u8; 4096];
                let length = loop {
                    let read = stream.read(&mut chunk).unwrap();
                    request.extend_from_slice(&chunk[..read]);
                    let text = String::from_utf8_lossy(&request);
                    if let Some((head, _)) = text.split_once("\r\n\r\n") {
                        let length = head
                            .lines()
                            .find_map(|line| line.strip_prefix("Content-Length: "))
                            .map_or(0, |value| value.parse::<usize>().unwrap());
                        break head.len() + 4 + length;
                    }
                };
                while request.len() < length {
                    let read = stream.read(&mut chunk).unwrap();
                    request.extend_from_slice(&chunk[..read]);
                }
                sent.send(String::from_utf8(request).unwrap()).unwrap();
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let shard = Shard::new(format!("http://{address}"), "realm".into()).unwrap();
        let operator = Node {
            address,
            token: "operator-token".into(),
        };
        assert!(shard.node.set(operator).is_ok());
        (shard, received)
    }

    #[test]
    fn sql_batches_read_the_published_definition_once_and_send_each_statement_as_the_operator() {
        let (shard, requests) = node(vec![
            (200, definition().to_string()),
            (200, "[]".into()),
            (200, "[]".into()),
        ]);
        shard
            .run_sql_statements(&["DELETE FROM game_faction".into()], "first")
            .unwrap();
        shard
            .clone()
            .run_sql_statements(
                &["INSERT INTO game_faction (base_standing,faction_id,base_race_mask_1) VALUES (5,1,2)".into()],
                "second",
            )
            .unwrap();
        let requests: Vec<String> = requests.try_iter().collect();
        assert_eq!(requests.len(), 3);
        assert!(requests[0].starts_with("GET /v1/database/realm/schema?version=10 HTTP/1.1\r\n"));
        assert!(requests[1].starts_with("POST /v1/database/realm/sql HTTP/1.1\r\n"));
        assert!(requests[1].ends_with("\r\n\r\nDELETE FROM game_faction"));
        assert!(requests[2].ends_with(
            "\r\n\r\nINSERT INTO game_faction (faction_id,base_standing,base_race_mask_1) VALUES (1,5,2)"
        ));
        assert!(requests
            .iter()
            .all(|request| request.contains("\r\nAuthorization: Bearer operator-token\r\n")));
    }

    #[test]
    fn a_reducer_call_reads_the_definition_first_and_sends_its_arguments_as_one_json_array() {
        let (shard, requests) = node(vec![(200, definition().to_string()), (200, String::new())]);
        shard.stamp_family("items", "abc", "f00", 7).unwrap();
        assert!(requests
            .recv()
            .unwrap()
            .starts_with("GET /v1/database/realm/schema?version=10 HTTP/1.1\r\n"));
        let request = requests.recv().unwrap();
        assert!(request.starts_with("POST /v1/database/realm/call/stamp_import_meta HTTP/1.1\r\n"));
        assert!(request.contains("\r\nContent-Type: application/json\r\n"));
        assert!(request.ends_with("\r\n\r\n[\"items\",\"abc\",\"f00\",7]"));
    }

    #[test]
    fn a_reducer_error_reaches_the_operator_with_the_node_text() {
        let (shard, _requests) = node(vec![
            (200, definition().to_string()),
            (530, "caller is not the Operator".into()),
        ]);
        let error = shard.call_reducer("import_nav_chunks", "1,2").unwrap_err();
        assert_eq!(
            format!("{error:#}"),
            "import_nav_chunks failed: HTTP 530: caller is not the Operator"
        );
    }

    #[test]
    fn an_sql_error_names_the_statement_and_the_node_text() {
        let (shard, _requests) = node(vec![
            (200, definition().to_string()),
            (400, "no such table: `game_faction`".into()),
        ]);
        let error = shard
            .run_sql_statements(&["DELETE FROM game_faction".into()], "dbc")
            .unwrap_err();
        assert_eq!(
            format!("{error:#}"),
            "statement 1 failed: HTTP 400: no such table: `game_faction`"
        );
    }

    #[test]
    fn a_redirect_is_refused() {
        let (shard, _requests) = node(vec![(200, definition().to_string()), (301, String::new())]);
        let error = shard.call_reducer("import_nav_chunks", "1").unwrap_err();
        assert_eq!(format!("{error:#}"), "import_nav_chunks failed: HTTP 301: ");
    }

    #[test]
    fn a_service_that_is_not_a_node_is_refused_before_any_reducer_call() {
        let (shard, requests) = node(vec![(200, "<html>welcome</html>".into())]);
        let error = shard.call_reducer("import_nav_chunks", "1").unwrap_err();
        assert!(
            format!("{error:#}").contains("parse the Module definition"),
            "{error:#}"
        );
        assert_eq!(requests.try_iter().count(), 1);
    }

    #[test]
    fn a_body_over_the_node_limit_is_refused_before_sending() {
        let (shard, requests) = node(vec![(200, definition().to_string())]);
        let payload = "x".repeat(NODE_BODY_LIMIT);
        let error = shard
            .call_reducer("import_go_models", &payload)
            .unwrap_err();
        assert!(format!("{error:#}").starts_with("import_go_models failed: the request body is "));
        assert_eq!(requests.try_iter().count(), 1);
    }

    #[test]
    fn a_shard_name_outside_the_node_name_alphabet_is_refused() {
        assert!(Shard::new("local".into(), "realm/../x".into()).is_err());
        assert!(Shard::new("local".into(), "realm-2".into()).is_ok());
    }

    fn config(text: &str) -> CliConfig {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn a_saved_nickname_resolves_to_its_host_with_the_saved_token() {
        let node = Node::resolve(
            "local",
            config(
                "spacetimedb_token = \"t\"\n[[server_configs]]\nnickname = \"local\"\nhost = \"127.0.0.1:3100\"\nprotocol = \"http\"\n",
            ),
        )
        .unwrap();
        assert_eq!(
            (node.address.as_str(), node.token.as_str()),
            ("127.0.0.1:3100", "t")
        );
    }

    #[test]
    fn an_http_url_names_the_node_without_a_saved_server() {
        let address = |server| {
            Node::resolve(server, config("spacetimedb_token = \"t\""))
                .unwrap()
                .address
        };
        assert_eq!(address("http://10.0.0.5:3000/"), "10.0.0.5:3000");
        assert_eq!(address("http://[::1]"), "[::1]:80");
        assert_eq!(address("http://[::1]:3000"), "[::1]:3000");
    }

    #[test]
    fn an_https_node_is_refused() {
        let error = Node::resolve("https://realm.example", config("spacetimedb_token = \"t\""))
            .err()
            .unwrap();
        assert!(error.to_string().contains("not https"), "{error}");
    }

    #[test]
    fn a_configuration_without_a_token_is_refused() {
        let error = Node::resolve("http://127.0.0.1:3000", config(""))
            .err()
            .unwrap();
        assert!(
            error.to_string().contains("no spacetimedb_token"),
            "{error}"
        );
    }

    #[test]
    fn one_malformed_insert_refuses_the_whole_batch() {
        let published = Published::read(&definition()).unwrap();
        let result = in_published_order(
            &[
                "DELETE FROM game_faction".into(),
                "INSERT INTO game_faction (faction_id,base_standing) VALUES (1,2,3)".into(),
            ],
            &published,
        );
        assert_eq!(
            result.unwrap_err().to_string(),
            "game_faction: 3 values for 2 columns"
        );
    }

    #[test]
    fn published_columns_keep_the_row_order() {
        let published = Published::read(&definition()).unwrap();
        let names: Vec<&str> = published.tables["game_faction"]
            .iter()
            .map(|column| column.name.as_str())
            .collect();
        assert_eq!(names, ["faction_id", "base_standing", "base_race_mask_1"]);
    }

    fn faction_load() -> TableLoad {
        TableLoad::new(
            "dbc",
            "game_faction",
            vec![Row::new()
                .with("base_race_mask_1", 2u32)
                .with("faction_id", 1u32)
                .with("base_standing", 5u32)],
        )
    }

    #[test]
    fn a_load_probes_each_table_then_sends_each_batch_as_hex_bsatn_to_load_rows() {
        let (shard, requests) = node(vec![
            (200, definition().to_string()),
            (200, String::new()),
            (200, String::new()),
        ]);
        let batches = shard.prepare_loads(&[faction_load()]).unwrap();
        shard.load(&batches).unwrap();
        assert!(requests
            .recv()
            .unwrap()
            .starts_with("GET /v1/database/realm/schema?version=10 HTTP/1.1\r\n"));
        assert!(requests
            .recv()
            .unwrap()
            .ends_with("\r\n\r\n[\"dbc\",\"game_faction\",{\"insert\":[]},\"00000000\"]"));
        let request = requests.recv().unwrap();
        assert!(request.starts_with("POST /v1/database/realm/call/load_rows HTTP/1.1\r\n"));
        assert!(request.ends_with(
            "\r\n\r\n[\"dbc\",\"game_faction\",{\"clear\":[]},\"01000000010000000500000002000000\"]"
        ));
    }

    #[test]
    fn a_module_without_load_rows_refuses_the_import_before_any_write() {
        let mut older = definition();
        older["sections"][2] = json!({"Reducers": []});
        let (shard, requests) = node(vec![(200, older.to_string())]);
        let error = shard.prepare_loads(&[faction_load()]).unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with("the Shard's Module has no load_rows("),
            "{error}"
        );
        assert_eq!(requests.try_iter().count(), 1);
    }

    #[test]
    fn a_table_the_module_cannot_load_refuses_the_import_before_any_write() {
        let (shard, requests) = node(vec![
            (200, definition().to_string()),
            (
                530,
                "`game_faction` is not a table the `dbc` Import Family loads".into(),
            ),
        ]);
        let error = shard.prepare_loads(&[faction_load()]).unwrap_err();
        assert!(
            format!("{error:#}")
                .starts_with("the Shard's Module cannot load game_faction for the dbc family"),
            "{error:#}"
        );
        assert_eq!(requests.try_iter().count(), 2);
    }

    #[test]
    fn a_plan_that_loads_one_table_twice_for_one_family_is_refused() {
        let (shard, requests) = node(vec![(200, definition().to_string())]);
        let error = shard
            .prepare_loads(&[faction_load(), faction_load()])
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "the plan loads game_faction for the dbc family twice; each load clears the other"
        );
        assert_eq!(requests.try_iter().count(), 1);
    }
}
