use super::*;
use spacetimedb::{Identity, Serialize, rt::RemoteReducer};
use spacetimedb_lib::{Hash, db::raw_def::v9::Lifecycle};
use std::{env, fs, path::PathBuf, thread};

const IMPORT: u16 = 13;
const RELEASE: u16 = 14;
const REFUSE: u16 = 15;
const CALLS: &[&str] = &[
    "native_shard_start",
    "native_shard_publish",
    "native_shard_stop",
    "disconnect",
    "list_peer",
    "send",
    "idc_peer_call",
    "answered",
    "hello",
    "idc_peer_hello",
    "erase",
];

pub(super) fn schema(def: &mut RawModuleDefV10Builder) {
    def.build_table_with_new_type("peer", [("shard", Ty::identity())], false)
        .finish();
    def.build_table_with_new_type(
        "history",
        [("id", Ty::U64), ("action", Ty::String), ("kind", Ty::U16)],
        true,
    )
    .with_auto_inc_primary_key(0u16)
    .with_index(btree(0u16), "history_key", "id")
    .finish();
    for name in ["traveller", "inventory", "arrival"] {
        def.build_table_with_new_type(name, [("guid", Ty::U64), ("value", Ty::U32)], false)
            .with_primary_key(0u16)
            .with_unique_constraint(0u16)
            .with_index(btree(0u16), format!("{name}_key"), "guid")
            .finish();
    }
    let columns = [("id", Ty::U64), ("target", Ty::identity())];
    let arguments = [
        ("kind", Ty::U16),
        ("payload", Ty::bytes()),
        ("attempt", Ty::U32),
    ];
    let name = option_env!("OUTBOX").unwrap_or("outgoing");
    let row = def
        .build_table_with_new_type(
            name,
            ProductType::from_iter(columns.clone().into_iter().chain(arguments.clone())),
            true,
        )
        .with_auto_inc_primary_key(0u16)
        .with_index(btree(0u16), "outgoing_key", "id")
        .finish();
    def.add_outbox(
        name,
        remote::idc_peer_call::NAME,
        1u16,
        [2u16.into(), 3u16.into(), 4u16.into()],
        Some("answered"),
        Hash::from_hex(remote::idc_peer_call::SIGNATURE_HASH).unwrap(),
    );
    def.build_table_with_new_type("greeting", columns, false)
        .with_auto_inc_primary_key(0u16)
        .with_index(btree(0u16), "greeting_key", "id")
        .finish();
    def.add_outbox(
        "greeting",
        remote::idc_peer_hello::NAME,
        1u16,
        [],
        None::<&str>,
        Hash::from_hex(remote::idc_peer_hello::SIGNATURE_HASH).unwrap(),
    );
    for &name in CALLS {
        let params = match name {
            "native_shard_start" | "native_shard_publish" => {
                ProductType::from([("names", Ty::array(Ty::String))])
            }
            "list_peer" => ProductType::from([("target", Ty::identity())]),
            "send" => ProductType::from([("kinds", Ty::array(Ty::U16)), ("abort", Ty::Bool)]),
            "idc_peer_call" => ProductType::from(arguments.clone()),
            "answered" => ProductType::from([
                ("row", Ty::Ref(row)),
                ("result", Ty::result(Ty::unit(), Ty::String)),
            ]),
            _ => ProductType::unit(),
        };
        if name == "disconnect" {
            def.add_lifecycle_reducer(Lifecycle::OnDisconnect, name, params);
        } else {
            def.add_reducer(name, params);
        }
    }
}

pub(super) struct Peer {
    listed: Table,
    outgoing: Table,
    greeting: Table,
    history: Table,
    traveller: Table,
    inventory: Table,
    arrival: Table,
    reply: Option<([u8; 16], u16)>,
}

fn insert(ctx: &Context<'_>, table: Table, row: impl Serialize) {
    ctx.edit(table, abi::INSERT, Scan::All, &bsatn::to_vec(&row).unwrap())
        .unwrap();
}

fn read(ctx: &mut Context<'_>, table: Table) -> Vec<u8> {
    let mut rows = ctx
        .scan(table, Scan::All, false, |row| match row {
            Row::Bsatn(bytes) => Ok(bytes.to_vec()),
            _ => Err(abi::FAILURE),
        })
        .unwrap();
    assert_eq!(rows.len(), 1);
    rows.pop().unwrap()
}

fn marker(name: &str) -> PathBuf {
    PathBuf::from(env::var_os("LYRACORE_RULES_DIR").unwrap()).join(name)
}

pub(super) fn pause(stage: &str) {
    if fs::remove_file(marker(stage)).is_ok() {
        fs::write(marker("paused"), std::process::id().to_string()).unwrap();
        loop {
            thread::park();
        }
    }
}

impl Peer {
    pub(super) fn open(tables: &[abi::Binding]) -> Result<Self, abi::Status> {
        Ok(Self {
            listed: Table(id(tables, "peer")?),
            outgoing: Table(id(tables, option_env!("OUTBOX").unwrap_or("outgoing"))?),
            greeting: Table(id(tables, "greeting")?),
            history: Table(id(tables, "history")?),
            traveller: Table(id(tables, "traveller")?),
            inventory: Table(id(tables, "inventory")?),
            arrival: Table(id(tables, "arrival")?),
            reply: None,
        })
    }

    fn queue(&self, ctx: &mut Context<'_>, target: Identity, kind: u16) {
        let payload = if kind == IMPORT {
            assert_eq!(ctx.count(self.outgoing).unwrap(), 0);
            assert_eq!(ctx.count(self.arrival).unwrap(), 0);
            bsatn::to_vec(&(read(ctx, self.traveller), read(ctx, self.inventory))).unwrap()
        } else {
            vec![]
        };
        insert(ctx, self.outgoing, (0u64, target, kind, payload, 0u32));
        insert(ctx, self.history, (0u64, "send", kind));
        pause(&format!("send-{kind}"));
    }
}

impl Sample {
    pub(super) fn peer_call(
        &mut self,
        ctx: &mut Context<'_>,
        reducer: usize,
        args: &[u8],
    ) -> Result<(), String> {
        let name = CALLS[reducer];
        match name {
            "native_shard_publish" | "native_shard_stop" => return Ok(()),
            "native_shard_start" => {
                if marker("crossing").exists() {
                    let peer = &self.peer;
                    let count = |table| ctx.count(table).unwrap();
                    assert_eq!(count(peer.traveller), count(peer.inventory));
                    let state = match (
                        count(peer.traveller),
                        count(peer.arrival),
                        count(peer.outgoing),
                    ) {
                        (0, 0, 0) => "absent",
                        (1, 0, 0) => "resident",
                        (1, 0, 1) => "departing",
                        (1, 1, 0) => "arriving",
                        (0, 0, 1) => "departed",
                        _ => return Err("inconsistent Transfer".into()),
                    };
                    insert(ctx, peer.history, (0u64, state, 0u16));
                }
                return Ok(());
            }
            "disconnect" => {
                if let Some((connection, kind)) = self.peer.reply
                    && connection == ctx.connection
                {
                    self.peer.reply = None;
                    // The IDC route disconnects between confirming durability and sending the reply.
                    pause(&format!("reply-{kind}"));
                }
                return Ok(());
            }
            "list_peer" => {
                let target: Identity = bsatn::from_slice(args).unwrap();
                insert(ctx, self.peer.listed, target);
                return Ok(());
            }
            _ => {}
        }
        let target: Identity = bsatn::from_slice(&read(ctx, self.peer.listed)).unwrap();
        let peer = &mut self.peer;
        match name {
            "send" => {
                let (kinds, abort): (Vec<u16>, bool) = bsatn::from_slice(args).unwrap();
                for kind in kinds {
                    peer.queue(ctx, target, kind);
                }
                if abort {
                    self.put(ctx, 999);
                    return Err("undo send".into());
                }
            }
            "erase" => {
                peer.queue(ctx, target, 1);
                ctx.edit(peer.outgoing, abi::CLEAR, Scan::All, &[])
                    .map_err(|_| "outbox protected")?;
            }
            "hello" => insert(ctx, peer.greeting, (0u64, target)),
            "idc_peer_hello" | "idc_peer_call" => {
                if ctx.sender().unwrap() != target.to_byte_array() || !ctx.claims.is_empty() {
                    return Err("not a Peer Shard".into());
                }
                assert_ne!(ctx.connection, [0; 16]);
                if name == "idc_peer_hello" {
                    insert(ctx, peer.history, (0u64, "hello", 0u16));
                    return Ok(());
                }
                let (kind, payload, attempt): (u16, Vec<u8>, u32) =
                    bsatn::from_slice(args).unwrap();
                assert_eq!(attempt, 0);
                peer.reply = Some((ctx.connection, kind));
                insert(ctx, peer.history, (0u64, "receive", kind));
                if kind == IMPORT {
                    let (character, item): (Vec<u8>, Vec<u8>) =
                        bsatn::from_slice(&payload).unwrap();
                    ctx.edit(peer.traveller, abi::INSERT, Scan::All, &character)
                        .unwrap();
                    ctx.edit(peer.inventory, abi::INSERT, Scan::All, &item)
                        .unwrap();
                    insert(ctx, peer.arrival, (KEY, 1u32));
                } else if kind == RELEASE {
                    let (released, _) = ctx.edit(peer.arrival, abi::CLEAR, Scan::All, &[]).unwrap();
                    assert_eq!(released, 1);
                }
                self.put(ctx, self.rows.value.unwrap_or_default() + 1);
                pause(&format!("receive-{kind}"));
                if kind == REFUSE {
                    return Err("peer_refusal:full".into());
                }
            }
            "answered" => {
                assert_eq!(ctx.sender().unwrap(), [0; 32]);
                assert_eq!(ctx.connection, [0; 16]);
                type Call = (u64, Identity, u16, Vec<u8>, u32);
                let ((id, to, kind, _, _), result): (Call, Result<(), String>) =
                    bsatn::from_slice(args).unwrap();
                assert_ne!(id, 0);
                assert_eq!(to, target);
                if kind == REFUSE {
                    assert_eq!(result, Err("peer_refusal:full".into()));
                } else {
                    result.unwrap();
                }
                insert(ctx, peer.history, (0u64, "answer", kind));
                if kind == IMPORT {
                    for table in [peer.traveller, peer.inventory] {
                        assert_eq!(ctx.edit(table, abi::CLEAR, Scan::All, &[]).unwrap().0, 1);
                    }
                    peer.queue(ctx, target, RELEASE);
                }
                self.put(ctx, self.rows.value.unwrap_or_default() + 1);
                pause(&format!("answer-{kind}"));
                if fs::remove_file(marker("fail")).is_ok() {
                    return Err("callback failed".into());
                }
                if fs::remove_file(marker("prepare")).is_ok() {
                    self.bad_delta = true;
                }
                if fs::remove_file(marker("finish")).is_ok() {
                    self.bad_finish = true;
                }
                assert!(fs::remove_file(marker("panic")).is_err(), "callback panic");
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}
