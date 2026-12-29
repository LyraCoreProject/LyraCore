// Each buffer lives until the next synchronous request on this writer.
#[repr(C)]
pub struct Bytes {
    pub ptr: *const u8,
    pub len: usize,
}
pub type Sink = extern "C" fn(*mut (), u32, Bytes, *mut Bytes) -> bool;
pub type Dispatch = unsafe extern "C" fn(u32, Bytes, Sink, *mut ()) -> i32;
pub const OPEN: u32 = 1;
pub const CALL: u32 = 2;
pub const TRACE: u32 = 3;
pub const ERROR: u32 = 4;
pub const REDUCER: u32 = 5;
pub const TABLE: u32 = 6;
pub const COUNT: u32 = 7;
pub const CLEAR: u32 = 8;
pub const ALL: u32 = 9;
pub const SCAN: u32 = 10;
pub const REMOVE: u32 = 11;
pub const DELETE: u32 = 12;
pub const PUT: u32 = 13;
