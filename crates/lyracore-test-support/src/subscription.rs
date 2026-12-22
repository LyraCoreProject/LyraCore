use std::collections::BTreeMap;
use std::net::{Shutdown, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use serde_json::{json, Map, Value};
use tungstenite::{Message, WebSocket};

use crate::reducer_connection::open_socket;
use crate::POLL_TIMEOUT;

/// The row type of each table, from the `/schema?version=10` Module definition.
pub(crate) struct RowTypes {
    types: Vec<Value>,
    tables: BTreeMap<String, Value>,
}

impl RowTypes {
    pub(crate) fn from_definition(schema: &Value) -> Option<Self> {
        let types = crate::schema_section(schema, "Typespace")["types"]
            .as_array()?
            .clone();
        let tables = crate::schema_section(schema, "Tables")
            .as_array()?
            .iter()
            .map(|table| {
                let name = table["source_name"].as_str()?.to_owned();
                Some((name, json!({"Ref": table["product_type_ref"].as_u64()?})))
            })
            .collect::<Option<_>>()?;
        Some(Self { types, tables })
    }

    // Keys products by field and sums by variant; the node keys only the initial rows itself.
    fn named(&self, kind: &Value, value: Value) -> Result<Value, String> {
        let mismatch = || format!("a subscribed value does not fit its type {kind}");
        if let Some(index) = kind["Ref"].as_u64() {
            let kind = usize::try_from(index)
                .ok()
                .and_then(|index| self.types.get(index))
                .ok_or_else(mismatch)?;
            return self.named(kind, value);
        }
        if let Some(fields) = kind["Product"]["elements"].as_array() {
            let mut values = match value {
                Value::Array(values) if values.len() == fields.len() => values.into_iter(),
                Value::Object(named) if named.len() == fields.len() => {
                    let mut named = named;
                    let ordered: Option<Vec<Value>> = fields
                        .iter()
                        .map(|field| named.remove(field["name"]["some"].as_str()?))
                        .collect();
                    ordered.ok_or_else(mismatch)?.into_iter()
                }
                _ => return Err(mismatch()),
            };
            return fields
                .iter()
                .map(|field| {
                    let name = field["name"]["some"].as_str().ok_or_else(mismatch)?;
                    let value = values.next().ok_or_else(mismatch)?;
                    Ok((
                        name.to_owned(),
                        self.named(&field["algebraic_type"], value)?,
                    ))
                })
                .collect::<Result<Map<_, _>, String>>()
                .map(Value::Object);
        }
        if let Some(variants) = kind["Sum"]["variants"].as_array() {
            let named = |name: &str| {
                variants
                    .iter()
                    .find(|variant| variant["name"]["some"] == name)
            };
            let (variant, value) = match value {
                Value::Array(pair) => {
                    let [tag, value] = <[Value; 2]>::try_from(pair).map_err(|_| mismatch())?;
                    let variant = tag
                        .as_u64()
                        .and_then(|tag| variants.get(usize::try_from(tag).ok()?));
                    (variant, value)
                }
                Value::Object(tagged) if tagged.len() == 1 => {
                    let (name, value) = tagged.into_iter().next().ok_or_else(mismatch)?;
                    (named(&name), value)
                }
                _ => return Err(mismatch()),
            };
            let variant = variant.ok_or_else(mismatch)?;
            let name = variant["name"]["some"].as_str().ok_or_else(mismatch)?;
            let value = self.named(&variant["algebraic_type"], value)?;
            return Ok(json!({ name: value }));
        }
        match (kind.get("Array"), value) {
            // A byte array arrives as one hex string and stays one.
            (Some(element), Value::Array(values)) => values
                .into_iter()
                .map(|value| self.named(element, value))
                .collect::<Result<Vec<_>, _>>()
                .map(Value::Array),
            (_, value) => Ok(value),
        }
    }

    /// One `{table: {"deletes": [...], "inserts": [...]}}` object for a v1 JSON database update.
    fn update(&self, update: &Value) -> Result<Value, String> {
        let mut named = Map::new();
        for table in update["tables"].as_array().ok_or("missing update tables")? {
            let name = crate::accessor(table["table_name"].as_str().ok_or("missing table name")?);
            let kind = self
                .tables
                .get(name)
                .ok_or_else(|| format!("the Module definition has no table {name}"))?;
            let mut changes = Map::new();
            for change in ["deletes", "inserts"] {
                let mut rows = Vec::new();
                for query in table["updates"].as_array().ok_or("missing query updates")? {
                    for row in query[change].as_array().ok_or("missing changed rows")? {
                        let row = serde_json::from_str(row.as_str().ok_or("row is not JSON text")?)
                            .map_err(|error| error.to_string())?;
                        rows.push(self.named(kind, row)?);
                    }
                }
                changes.insert(change.to_owned(), Value::Array(rows));
            }
            named.insert(name.to_owned(), Value::Object(changes));
        }
        Ok(Value::Object(named))
    }
}

struct Updates {
    socket: WebSocket<TcpStream>,
    rows: Arc<RowTypes>,
}

impl Updates {
    fn open(
        address: &str,
        shard: &str,
        token: &str,
        queries: &[&str],
        rows: Arc<RowTypes>,
    ) -> Result<Self, String> {
        let mut updates = Self {
            socket: open_socket(address, shard, Some(token))?,
            rows,
        };
        let subscribe = json!({"Subscribe": {"query_strings": queries, "request_id": 0}});
        updates
            .socket
            .send(Message::Text(subscribe.to_string().into()))
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + POLL_TIMEOUT;
        loop {
            let message = updates.read(Some(deadline))?;
            if message.get("InitialSubscription").is_some() {
                break;
            }
            // The node answers a query it rejects with a failed transaction and stays connected.
            if let Some(error) = message["TransactionUpdate"]["status"]["Failed"].as_str() {
                return Err(format!("the node rejected the subscription: {error}"));
            }
        }
        updates
            .socket
            .get_ref()
            .set_read_timeout(None)
            .map_err(|error| error.to_string())?;
        Ok(updates)
    }

    /// The next committed transaction that changed subscribed rows.
    fn next(&mut self) -> Result<Value, String> {
        loop {
            let message = self.read(None)?;
            let update = match message.get("TransactionUpdateLight") {
                Some(light) => &light["update"],
                None => &message["TransactionUpdate"]["status"]["Committed"],
            };
            if !update.is_null() {
                return self.rows.update(update);
            }
        }
    }

    /// The next JSON message; `Err` once a given deadline passes.
    fn read(&mut self, deadline: Option<Instant>) -> Result<Value, String> {
        loop {
            if let Some(deadline) = deadline {
                let remaining = deadline
                    .checked_duration_since(Instant::now())
                    .filter(|time| !time.is_zero())
                    .ok_or("the node did not confirm the subscription in time")?;
                self.socket
                    .get_ref()
                    .set_read_timeout(Some(remaining))
                    .map_err(|error| error.to_string())?;
            }
            match self.socket.read() {
                Ok(Message::Text(text)) => {
                    let message: Value =
                        serde_json::from_str(&text).map_err(|error| error.to_string())?;
                    if let Some(error) = message["SubscriptionError"]["error"].as_str() {
                        return Err(format!("fixture subscription failed: {error}"));
                    }
                    return Ok(message);
                }
                // Reading answers the node's pings, which keeps the connection open.
                Ok(Message::Ping(_) | Message::Pong(_)) => {}
                Ok(Message::Close(_)) => return Err("fixture WebSocket closed".into()),
                Ok(_) => return Err("unexpected fixture WebSocket frame".into()),
                Err(tungstenite::Error::Io(error))
                    if deadline.is_some()
                        && matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) => {}
                Err(error) => return Err(error.to_string()),
            }
        }
    }
}

pub struct TableSubscription {
    stream: TcpStream,
    reader: Option<JoinHandle<()>>,
    updates: Arc<Mutex<Result<Vec<Value>, String>>>,
}

impl TableSubscription {
    pub(crate) fn start(
        address: &str,
        shard: &str,
        token: &str,
        queries: &[&str],
        rows: Arc<RowTypes>,
    ) -> Self {
        let mut updates = Updates::open(address, shard, token, queries, rows)
            .expect("failed to subscribe to fixture");
        let stream = updates
            .socket
            .get_ref()
            .try_clone()
            .expect("failed to share the subscription socket");
        let recorded = Arc::new(Mutex::new(Ok(Vec::new())));
        let reader = thread::spawn({
            let recorded = Arc::clone(&recorded);
            move || loop {
                match updates.next() {
                    Ok(update) => recorded.lock().unwrap().as_mut().unwrap().push(update),
                    Err(error) => {
                        *recorded.lock().unwrap() = Err(error);
                        return;
                    }
                }
            }
        });
        Self {
            stream,
            reader: Some(reader),
            updates: recorded,
        }
    }

    pub fn inserts(&self, table: &str) -> Vec<Value> {
        self.rows(table, "inserts")
    }

    pub fn deletes(&self, table: &str) -> Vec<Value> {
        self.rows(table, "deletes")
    }

    /// One `{table: {inserts, deletes}}` per committed transaction, in commit order.
    pub fn updates(&self) -> Vec<Value> {
        self.updates
            .lock()
            .unwrap()
            .as_ref()
            .expect("fixture subscription failed")
            .clone()
    }

    fn rows(&self, table: &str, change: &str) -> Vec<Value> {
        self.updates()
            .iter()
            .flat_map(|update| update[table][change].as_array().into_iter().flatten())
            .cloned()
            .collect()
    }
}

impl Drop for TableSubscription {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_types() -> RowTypes {
        let option = r#"{"Sum":{"variants":[
            {"name":{"some":"some"},"algebraic_type":{"Ref":1}},
            {"name":{"some":"none"},"algebraic_type":{"Product":{"elements":[]}}}]}}"#;
        let schema = format!(
            r#"{{"sections":[
                {{"Typespace":{{"types":[
                    {{"Product":{{"elements":[
                        {{"name":{{"some":"id"}},"algebraic_type":{{"U64":[]}}}},
                        {{"name":{{"some":"owner"}},"algebraic_type":{option}}},
                        {{"name":{{"some":"body"}},"algebraic_type":{{"Array":{{"U8":[]}}}}}},
                        {{"name":{{"some":"stops"}},"algebraic_type":{{"Array":{{"Ref":1}}}}}}]}}}},
                    {{"Product":{{"elements":[
                        {{"name":{{"some":"__identity__"}},"algebraic_type":{{"U256":[]}}}}]}}}}]}}}},
                {{"Tables":[{{"source_name":"game_letter","product_type_ref":0}}]}}]}}"#
        );
        RowTypes::from_definition(&serde_json::from_str(&schema).unwrap()).unwrap()
    }

    fn update(deletes: &[&str], inserts: &[&str]) -> Value {
        json!({"tables": [{"table_name": "volatile_game_letter", "updates": [
            {"deletes": deletes, "inserts": inserts}
        ]}]})
    }

    #[test]
    fn rows_are_keyed_by_column_and_sums_by_variant() {
        let named = row_types()
            .update(&update(
                &[r#"[7,[1,[]],"00ff",[]]"#],
                &[r#"[8,[0,["0xc200"]],"",[["0x1"],["0x2"]]]"#],
            ))
            .unwrap();
        assert_eq!(
            named,
            json!({"game_letter": {
                "deletes": [{"id": 7, "owner": {"none": {}}, "body": "00ff", "stops": []}],
                "inserts": [{
                    "id": 8,
                    "owner": {"some": {"__identity__": "0xc200"}},
                    "body": "",
                    "stops": [{"__identity__": "0x1"}, {"__identity__": "0x2"}],
                }],
            }})
        );
    }

    #[test]
    fn initial_rows_arrive_keyed_and_leave_unchanged() {
        let row = json!({
            "id": 8,
            "owner": {"some": {"__identity__": "0xc200"}},
            "body": "",
            "stops": [{"__identity__": "0x1"}],
        });
        let named = row_types()
            .update(&update(&[], &[&row.to_string()]))
            .unwrap();
        assert_eq!(named["game_letter"]["inserts"], json!([row]));
    }

    #[test]
    #[allow(
        clippy::result_large_err,
        reason = "tungstenite's handshake callback fixes its error type"
    )]
    fn a_rejected_subscription_fails_with_the_nodes_reason() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let node = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept_hdr(
                stream,
                |_: &tungstenite::handshake::server::Request,
                 mut response: tungstenite::handshake::server::Response| {
                    response.headers_mut().insert(
                        "Sec-WebSocket-Protocol",
                        tungstenite::http::HeaderValue::from_static("v1.json.spacetimedb"),
                    );
                    Ok(response)
                },
            )
            .unwrap();
            socket.read().unwrap();
            socket
                .send(Message::text(
                    r#"{"TransactionUpdate":{"status":{"Failed":"no such table"}}}"#,
                ))
                .unwrap();
            let _ = socket.read();
        });
        let opened = Updates::open(
            &address,
            "fixture",
            "token",
            &["SELECT * FROM absent"],
            Arc::new(row_types()),
        );
        assert_eq!(
            opened.err().as_deref(),
            Some("the node rejected the subscription: no such table")
        );
        node.join().unwrap();
    }

    #[test]
    fn a_row_that_does_not_fit_its_table_is_refused() {
        let types = row_types();
        assert!(types.update(&update(&[], &["[8]"])).is_err());
        assert!(types
            .update(&update(&[], &[r#"[8,[2,[]],"",[]]"#]))
            .is_err());
        assert!(types
            .update(&update(&[], &[r#"[8,{"absent":[]},"",[]]"#]))
            .is_err());
        assert!(types
            .update(&json!({"tables": [{"table_name": "absent", "updates": []}]}))
            .is_err());
    }
}
