use super::*;
use database::Database;
use spacetimedb_datastore::{
    locking_tx_datastore::{IndexScanPointOrRange, state_view::StateView},
    traits::MutTxDatastore,
};
use spacetimedb_lib::RawModuleDef;
use spacetimedb_primitives::{IndexId, TableId};
use spacetimedb_sats::bsatn::ToBsatn;
use spacetimedb_table::table::RowRef;
use std::collections::HashMap;
use wasmtime::{Caller, Linker, Memory, Module, Store};

struct State {
    database: Database,
    mem: Option<Memory>,
    buffers: HashMap<u32, Vec<Vec<u8>>>,
    last: u32,
    output: Vec<u8>,
    args: Vec<u8>,
    trace: Vec<u8>,
    ids: Vec<(String, u64)>,
}

impl State {
    fn iter(&mut self, m: &mut [u8], out: u32, b: Vec<Vec<u8>>) {
        self.last += 1;
        self.buffers.insert(self.last, b);
        write(m, out, self.last);
    }
    fn put(&mut self, m: &mut [u8], tid: u32, idx: Option<u32>, p: u32, n: u32) -> i32 {
        let tx = self.database.tx.as_mut().unwrap();
        let row = slice(m, p, read(m, n));
        let table = TableId(tid);
        let (cols, r, outbox) = match idx {
            Some(i) => {
                let (c, r, _) = self
                    .database
                    .db
                    .update_mut_tx(tx, table, IndexId(i), row)
                    .unwrap();
                (c, r, false)
            }
            None => {
                use spacetimedb_datastore::error::{DatastoreError, IndexError};
                let (c, r, flags) = match self.database.db.insert_mut_tx(tx, table, row) {
                    Ok(v) => v,
                    Err(DatastoreError::Index(IndexError::UniqueConstraintViolation(_))) => {
                        return 12;
                    }
                    Err(_) => panic!("insert failed on table {tid}"),
                };
                (c, r, flags.is_outbox_table)
            }
        };
        let b = r.project_product(&cols).unwrap().to_bsatn_vec().unwrap();
        if outbox {
            // InstanceEnv also advances the outbound stream in this transaction.
            let pointer = r.pointer();
            tx.record_outbox_insert(table, pointer).unwrap();
        }
        if !b.is_empty() {
            assert!(b.len() <= 8 && cols.len() == 1);
            let mut bytes = [0; 8];
            bytes[..b.len()].copy_from_slice(&b);
            let (name, _) = self
                .database
                .names
                .iter()
                .find(|(_, id)| **id == table)
                .unwrap();
            self.ids.push((name.clone(), u64::from_le_bytes(bytes)));
        }
        m[p as usize..p as usize + b.len()].copy_from_slice(&b);
        write(m, n, b.len() as u32);
        0
    }
}

fn chunks<'a>(rows: impl Iterator<Item = RowRef<'a>>) -> Vec<Vec<u8>> {
    let mut buf = vec![];
    let mut list = vec![];
    for r in rows {
        r.to_bsatn_extend(&mut buf).unwrap();
        if buf.len() > 24576 {
            list.push(std::mem::take(&mut buf));
        }
    }
    if !buf.is_empty() || list.is_empty() {
        list.push(buf);
    }
    list.reverse();
    list
}
fn mem(c: &mut Caller<'_, State>) -> Memory {
    c.data().mem.unwrap()
}
fn slice(m: &[u8], p: u32, n: u32) -> &[u8] {
    &m[p as usize..(p + n) as usize]
}
fn write(m: &mut [u8], p: u32, v: u32) {
    m[p as usize..p as usize + 4].copy_from_slice(&v.to_le_bytes());
}
fn read(m: &[u8], p: u32) -> u32 {
    u32::from_le_bytes(slice(m, p, 4).try_into().unwrap())
}

fn imports(l: &mut Linker<State>) -> anyhow::Result<()> {
    l.func_wrap(
        "spacetime_10.1",
        "bytes_source_remaining_length",
        |mut c: Caller<'_, State>, _: u32, out: u32| {
            let (m, s) = mem(&mut c).data_and_store_mut(&mut c);
            write(m, out, s.args.len() as u32);
            0
        },
    )?;
    l.func_wrap(
        "spacetime_10.0",
        "bytes_source_read",
        |mut c: Caller<'_, State>, _: u32, p: u32, out: u32| {
            let (m, s) = mem(&mut c).data_and_store_mut(&mut c);
            let n = s.args.len().min(read(m, out) as usize);
            m[p as usize..p as usize + n].copy_from_slice(&s.args[..n]);
            s.args.drain(..n);
            write(m, out, n as u32);
            if s.args.is_empty() { -1 } else { 0 }
        },
    )?;

    let a = "spacetime_10.0";
    l.func_wrap(
        "replay",
        "trace",
        |mut c: Caller<'_, State>, p: u32, n: u32| {
            let (m, s) = mem(&mut c).data_and_store_mut(&mut c);
            s.trace.extend_from_slice(slice(m, p, n));
        },
    )?;
    l.func_wrap(
        a,
        "bytes_sink_write",
        |mut c: Caller<'_, State>, _: u32, p: u32, n: u32| {
            let (m, s) = mem(&mut c).data_and_store_mut(&mut c);
            s.output.extend_from_slice(slice(m, p, read(m, n)));
            0
        },
    )?;
    l.func_wrap(
        a,
        "console_log",
        |mut c: Caller<'_, State>,
         level: u32,
         _: u32,
         _: u32,
         _: u32,
         _: u32,
         _: u32,
         p: u32,
         n: u32| {
            if level <= 1 {
                let m = mem(&mut c).data(&c);
                eprintln!("{}", String::from_utf8_lossy(slice(m, p, n)));
            }
        },
    )?;
    l.func_wrap(
        "spacetime_10.5",
        "datastore_clear",
        |mut c: Caller<'_, State>, t: u32, out: u32| {
            let (m, s) = mem(&mut c).data_and_store_mut(&mut c);
            let n = s
                .database
                .tx
                .as_mut()
                .unwrap()
                .clear_table(TableId(t))
                .unwrap();
            m[out as usize..out as usize + 8].copy_from_slice(&n.to_le_bytes());
            0
        },
    )?;
    l.func_wrap(a, "console_timer_start", |_: u32, _: u32| 1)?;
    l.func_wrap(a, "console_timer_end", |_: u32| 0)?;
    for (sys, table) in [("table_id_from_name", true), ("index_id_from_name", false)] {
        l.func_wrap(
            a,
            sys,
            move |mut c: Caller<'_, State>, p: u32, n: u32, out: u32| {
                let (m, s) = mem(&mut c).data_and_store_mut(&mut c);
                let name = std::str::from_utf8(slice(m, p, n)).unwrap();
                let id = if table {
                    s.database.names[name].0
                } else {
                    s.database
                        .tx
                        .as_ref()
                        .unwrap()
                        .index_id_from_name_or_alias(name)
                        .unwrap()
                        .unwrap_or_else(|| panic!("index {name}"))
                        .0
                };
                write(m, out, id);
                0
            },
        )?;
    }
    l.func_wrap(
        a,
        "datastore_table_row_count",
        |mut c: Caller<'_, State>, t: u32, out: u32| {
            let (m, s) = mem(&mut c).data_and_store_mut(&mut c);
            let n = s
                .database
                .tx
                .as_ref()
                .unwrap()
                .table_row_count(TableId(t))
                .unwrap();
            m[out as usize..out as usize + 8].copy_from_slice(&n.to_le_bytes());
            0
        },
    )?;
    l.func_wrap(
        a,
        "datastore_table_scan_bsatn",
        |mut c: Caller<'_, State>, t: u32, out: u32| {
            let (m, s) = mem(&mut c).data_and_store_mut(&mut c);
            let b = chunks(
                s.database
                    .db
                    .iter_mut_tx(s.database.tx.as_ref().unwrap(), TableId(t))
                    .unwrap(),
            );
            s.iter(m, out, b);
            0
        },
    )?;
    for (sys, delete) in [
        ("datastore_index_scan_point_bsatn", false),
        ("datastore_delete_by_index_scan_point_bsatn", true),
    ] {
        l.func_wrap(
            "spacetime_10.4",
            sys,
            move |mut c: Caller<'_, State>, idx: u32, p: u32, n: u32, out: u32| {
                let (m, s) = mem(&mut c).data_and_store_mut(&mut c);
                let (table, _, rows) = s
                    .database
                    .tx
                    .as_ref()
                    .unwrap()
                    .index_scan_point(IndexId(idx), slice(m, p, n))
                    .unwrap();
                if delete {
                    let ids: Vec<_> = rows.map(|r| r.pointer()).collect();
                    write(
                        m,
                        out,
                        s.database
                            .db
                            .delete_mut_tx(s.database.tx.as_mut().unwrap(), table, ids),
                    );
                } else {
                    let b = chunks(rows);
                    s.iter(m, out, b);
                }
                0
            },
        )?;
    }
    for (sys, delete) in [
        ("datastore_index_scan_range_bsatn", false),
        ("datastore_delete_by_index_scan_range_bsatn", true),
    ] {
        l.func_wrap(
            a,
            sys,
            move |mut c: Caller<'_, State>,
                  idx: u32,
                  p: u32,
                  n: u32,
                  e: u32,
                  x: u32,
                  y: u32,
                  z: u32,
                  w: u32,
                  out: u32| {
                let (m, s) = mem(&mut c).data_and_store_mut(&mut c);
                let before = s.database.tx.as_ref().unwrap();
                let scan = |mem: &[u8]| {
                    let (table, it) = before
                        .index_scan_range(
                            IndexId(idx),
                            slice(mem, p, n),
                            (e as u16).into(),
                            slice(mem, x, y),
                            slice(mem, z, w),
                        )
                        .unwrap();
                    match it {
                        IndexScanPointOrRange::Point(_, r) if delete => (
                            table,
                            Some(r.map(|r| r.pointer()).collect::<Vec<_>>()),
                            vec![],
                        ),
                        IndexScanPointOrRange::Range(r) if delete => (
                            table,
                            Some(r.map(|r| r.pointer()).collect::<Vec<_>>()),
                            vec![],
                        ),
                        IndexScanPointOrRange::Point(_, r) => (table, None, chunks(r)),
                        IndexScanPointOrRange::Range(r) => (table, None, chunks(r)),
                    }
                };
                let (table, ids, b) = scan(m);
                if let Some(ids) = ids {
                    write(
                        m,
                        out,
                        s.database
                            .db
                            .delete_mut_tx(s.database.tx.as_mut().unwrap(), table, ids),
                    );
                } else {
                    s.iter(m, out, b);
                }
                0
            },
        )?;
    }
    l.func_wrap(
        a,
        "datastore_delete_all_by_eq_bsatn",
        |mut c: Caller<'_, State>, t: u32, p: u32, n: u32, out: u32| {
            let (m, s) = mem(&mut c).data_and_store_mut(&mut c);
            let table = TableId(t);
            let raw = slice(m, p, n);
            assert_eq!(read(raw, 0), 1);
            let ids: Vec<_> = s
                .database
                .db
                .iter_mut_tx(s.database.tx.as_ref().unwrap(), table)
                .unwrap()
                .filter(|r| r.to_bsatn_vec().unwrap() == raw[4..])
                .map(|r| r.pointer())
                .collect();
            write(
                m,
                out,
                s.database
                    .db
                    .delete_mut_tx(s.database.tx.as_mut().unwrap(), table, ids),
            );
            0
        },
    )?;
    l.func_wrap(
        a,
        "row_iter_bsatn_advance",
        |mut c: Caller<'_, State>, id: u32, p: u32, n: u32| {
            let (m, s) = mem(&mut c).data_and_store_mut(&mut c);
            let it = s.buffers.get_mut(&id).unwrap();
            let required = it.last().unwrap().len();
            if required > read(m, n) as usize {
                write(m, n, required as u32);
                return 11;
            }
            let b = it.pop().unwrap();
            m[p as usize..p as usize + b.len()].copy_from_slice(&b);
            write(m, n, b.len() as u32);
            if it.is_empty() {
                s.buffers.remove(&id);
                -1
            } else {
                0
            }
        },
    )?;
    l.func_wrap(
        a,
        "row_iter_bsatn_close",
        |mut c: Caller<'_, State>, id: u32| {
            c.data_mut().buffers.remove(&id);
            0
        },
    )?;
    l.func_wrap(
        a,
        "datastore_insert_bsatn",
        |mut c: Caller<'_, State>, t: u32, p: u32, n: u32| {
            let (m, s) = mem(&mut c).data_and_store_mut(&mut c);
            s.put(m, t, None, p, n)
        },
    )?;
    l.func_wrap(
        a,
        "datastore_update_bsatn",
        |mut c: Caller<'_, State>, t: u32, idx: u32, p: u32, n: u32| {
            let (m, s) = mem(&mut c).data_and_store_mut(&mut c);
            s.put(m, t, Some(idx), p, n)
        },
    )?;
    Ok(())
}
type Invoke = wasmtime::TypedFunc<(u32, u64, u64, u64, u64, u64, u64, u64, u32, u32), i32>;

pub struct Wasm {
    pub schema: Vec<u8>,
    store: Store<State>,
    invoke: Invoke,
    trace: wasmtime::TypedFunc<(), ()>,
    undo: wasmtime::TypedFunc<(), ()>,
    forget: wasmtime::TypedFunc<(), ()>,
    ids: BTreeMap<String, u32>,
}

impl Wasm {
    pub fn open(module: &Module) -> Result<(Self, ModuleDef)> {
        let engine = module.engine();
        let mut linker = Linker::new(engine);
        imports(&mut linker)?;
        linker.func_wrap(
            "spacetime_10.0",
            "identity",
            |mut c: Caller<'_, State>, start: u32| {
                mem(&mut c).write(&mut c, start as usize, &[0; 32]).unwrap();
            },
        )?;
        linker.define_unknown_imports_as_traps(module)?;
        let mut store = Store::new(
            engine,
            State {
                database: Database::new()?,
                mem: None,
                buffers: HashMap::new(),
                last: 0,
                args: vec![],
                trace: vec![],
                output: vec![],
                ids: vec![],
            },
        );
        let instance = linker.instantiate(&mut store, module)?;
        store.data_mut().mem = instance.get_memory(&mut store, "memory");
        let mut preinit: Vec<_> = module
            .exports()
            .map(|e| e.name())
            .filter(|n| n.starts_with("__preinit__"))
            .collect();
        preinit.sort_unstable();
        for name in preinit {
            instance
                .get_typed_func::<(), ()>(&mut store, name)?
                .call(&mut store, ())?;
        }
        instance
            .get_typed_func::<u32, ()>(&mut store, "__describe_module__")?
            .call(&mut store, 1)?;
        let def = ModuleDef::try_from(bsatn::from_slice::<RawModuleDef>(&store.data().output)?)?;
        let schema = std::mem::take(&mut store.data_mut().output);
        store.data_mut().database.install(&def)?;
        let ids = def
            .reducer_ids_and_defs()
            .into_iter()
            .map(|(id, r)| (r.name.to_string(), id.0))
            .collect();
        let invoke = instance.get_typed_func(&mut store, "__call_reducer__")?;
        let trace = instance.get_typed_func(&mut store, "replay_trace")?;
        let undo = instance.get_typed_func(&mut store, "replay_undo")?;
        let forget = instance.get_typed_func(&mut store, "lyracore_forget")?;
        forget.call(&mut store, ())?;
        Ok((
            Self {
                store,
                schema,
                invoke,
                trace,
                undo,
                forget,
                ids,
            },
            def,
        ))
    }

    pub fn snapshot(&mut self) -> Result<Tables> {
        self.database().snapshot()
    }
    fn database(&mut self) -> &mut Database {
        &mut self.store.data_mut().database
    }

    pub fn step(&mut self, input: &Input) -> Result<Observed> {
        self.database().start();
        let mut result = Observed::default();
        match input {
            Input::Call(call) => {
                let id = *self.ids.get(&call.reducer).context("unknown reducer")?;
                let [a, b, c, d] = call.sender;
                let conn = call.connection;
                self.store.data_mut().args.clone_from(&call.args);
                if call.undo {
                    self.undo.call(&mut self.store, ())?;
                }
                let status = self.invoke.call(
                    &mut self.store,
                    (
                        id,
                        a,
                        b,
                        c,
                        d,
                        conn as u64,
                        (conn >> 64) as u64,
                        call.clock_micros,
                        u32::from(!call.args.is_empty()),
                        1,
                    ),
                )?;
                self.trace.call(&mut self.store, ())?;
                let state = self.store.data_mut();
                ensure!(
                    state.args.is_empty() && state.buffers.is_empty(),
                    "unread arguments or open cursor"
                );
                if status != 0 {
                    result.error = Some(String::from_utf8(std::mem::take(&mut state.output))?);
                }
                ensure!(state.output.is_empty(), "unexpected reducer output");
                result.ids = std::mem::take(&mut state.ids);
                result.effects = bsatn::from_slice(&state.trace)?;
                state.trace.clear();
            }
            _ => self.database().fixture(input)?,
        }
        self.database().complete(&mut result)?;
        if !matches!(input, Input::Call(_)) {
            self.forget.call(&mut self.store, ())?;
        }
        Ok(result)
    }
}
