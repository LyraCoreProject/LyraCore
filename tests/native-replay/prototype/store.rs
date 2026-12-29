// Temporary library adapter. Both saved and live tables use the writer's open transaction.
use crate::table::{Column, Index, MaybeError};
use crate::{DeserializeOwned, Serialize, Table, TryInsertError, bsatn};
use std::cell::Cell;
use std::collections::BTreeMap;

mod abi;
use abi::*;

thread_local! {
    static REPLY: Cell<Option<Reply>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
struct Reply(Sink, *mut ());

fn request<T: DeserializeOwned>(op: u32, value: impl Serialize) -> T {
    let Reply(send, context) = REPLY.get().unwrap();
    let data = bsatn::to_vec(&value).unwrap();
    let input = Bytes {
        ptr: data.as_ptr(),
        len: data.len(),
    };
    let mut output = Bytes {
        ptr: [].as_ptr(),
        len: 0,
    };
    assert!(send(context, op, input, &mut output));
    // The Host owns this buffer until the next request. Decode into owned values now.
    unsafe { bsatn::from_slice(std::slice::from_raw_parts(output.ptr, output.len)).unwrap() }
}

pub fn table_id_from_name(name: &str) -> Result<String, crate::Errno> {
    Ok(name.into())
}

pub fn datastore_clear(name: String) -> Result<u64, crate::Errno> {
    Ok(request(CLEAR, name))
}

pub fn count<T: Table>() -> u64 {
    request(COUNT, T::TABLE_NAME)
}

pub fn clear<T: Table>() -> u64 {
    request(CLEAR, T::TABLE_NAME)
}

type Bounds<'a> = Option<(u16, &'a [u8], &'a [u8])>;

fn decode<T: Table>(rows: Vec<Vec<u8>>) -> impl Iterator<Item = T::Row> {
    rows.into_iter().map(|row| bsatn::from_slice(&row).unwrap())
}

pub fn all<T: Table>() -> impl Iterator<Item = T::Row> {
    decode::<T>(request(ALL, T::TABLE_NAME))
}

pub fn scan<T: Table, I: Index>(
    prefix: &[u8],
    bounds: Bounds,
) -> impl Iterator<Item = T::Row> + use<T, I> {
    decode::<T>(request(SCAN, (I::INDEX_NAME, prefix, bounds)))
}

pub fn find<T: Table, C: Index + Column<Table = T>>(value: &C::ColType) -> Option<T::Row> {
    scan::<T, C>(&bsatn::to_vec(value).unwrap(), None).next()
}

pub fn remove<T: Table, I: Index>(prefix: &[u8], bounds: Bounds) -> u64 {
    request(REMOVE, (I::INDEX_NAME, prefix, bounds))
}

pub fn delete<T: Table, C: Index + Column<Table = T>>(value: &C::ColType) -> bool {
    remove::<T, C>(&bsatn::to_vec(value).unwrap(), None) != 0
}

pub fn delete_row<T: Table>(row: T::Row) -> bool {
    request(DELETE, (T::TABLE_NAME, bsatn::to_vec(&row).unwrap()))
}

fn put<T: Table>(index: Option<&str>, row: T::Row) -> Result<T::Row, TryInsertError<T>> {
    let bytes: Option<Vec<u8>> = request(PUT, (T::TABLE_NAME, index, bsatn::to_vec(&row).unwrap()));
    match bytes {
        Some(row) => Ok(bsatn::from_slice(&row).unwrap()),
        None => Err(TryInsertError::UniqueConstraintViolation(
            T::UniqueConstraintViolation::get().unwrap(),
        )),
    }
}

pub fn update<T: Table, C: Index + Column<Table = T>>(row: T::Row) -> T::Row {
    put::<T>(Some(C::INDEX_NAME), row).unwrap()
}

pub fn insert<T: Table>(row: T::Row) -> Result<T::Row, TryInsertError<T>> {
    put::<T>(None, row)
}

pub type Reducer = (&'static str, crate::rt::ReducerFn);
fn registry() -> &'static BTreeMap<&'static str, crate::rt::ReducerFn> {
    static REGISTRY: std::sync::OnceLock<BTreeMap<&str, crate::rt::ReducerFn>> =
        std::sync::OnceLock::new();
    REGISTRY.get_or_init(|| {
        unsafe extern "C" {
            static __start_live_reducers: u8;
            static __stop_live_reducers: u8;
        }
        let start = std::ptr::addr_of!(__start_live_reducers);
        let size = std::ptr::addr_of!(__stop_live_reducers) as usize - start as usize;
        // The prototype places only aligned Reducer pairs in this ELF section.
        let entries = unsafe {
            std::slice::from_raw_parts(start.cast::<Reducer>(), size / size_of::<Reducer>())
        };
        let reducers: BTreeMap<_, _> = entries.iter().copied().collect();
        assert_eq!(entries.len(), reducers.len());
        reducers
    })
}

fn open() {
    unsafe extern "C" {
        static __start_live_tables: u8;
        static __stop_live_tables: u8;
    }
    type Name = fn() -> &'static str;
    let start = std::ptr::addr_of!(__start_live_tables);
    let size = std::ptr::addr_of!(__stop_live_tables) as usize - start as usize;
    // Each generated table contributes one function pointer to this ELF section.
    for name in
        unsafe { std::slice::from_raw_parts(start.cast::<Name>(), size / size_of::<Name>()) }
    {
        request::<()>(TABLE, name());
    }
    for name in registry().keys() {
        request::<()>(REDUCER, name);
    }
}

fn call(data: &[u8]) -> crate::ReducerResult {
    let (sender, conn, micros, name, args): (crate::Identity, u128, i64, String, Vec<u8>) =
        bsatn::from_slice(data).unwrap();
    let ctx = crate::ReducerContext::new(
        crate::Local::__host(),
        sender,
        (conn != 0).then(|| crate::ConnectionId::from(conn)),
        crate::Timestamp::from_micros_since_unix_epoch(micros),
    );
    registry()[name.as_str()](&ctx, &args)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lyracore_live_v1(op: u32, input: Bytes, sink: Sink, ctx: *mut ()) -> i32 {
    REPLY.set(Some(Reply(sink, ctx)));
    let result = std::panic::catch_unwind(|| match op {
        OPEN => open(),
        CALL => {
            // The driver lends the argument buffer and context until dispatch returns.
            if let Err(error) = call(unsafe { std::slice::from_raw_parts(input.ptr, input.len) }) {
                request::<()>(ERROR, error.as_ref());
            }
            request::<()>(TRACE, crate::trace::take());
        }
        _ => panic!("unknown prototype command {op}"),
    });
    REPLY.set(None);
    i32::from(result.is_err())
}
