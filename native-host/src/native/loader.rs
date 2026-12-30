use super::callbacks::output;
use anyhow::{Result, ensure};
use libloading::Library;
use lyracore_rules_abi as abi;
use spacetimedb_lib::{RawModuleDef, bsatn};
use std::path::Path;

pub(super) type Lookup = unsafe extern "C" fn(u32) -> *const ();
pub(super) type Dispatch = unsafe extern "C" fn(bool, Option<Lookup>) -> bool;
pub(super) type Import =
    unsafe extern "C" fn(abi::Handle, u32, abi::Bytes, abi::Slice<usize>) -> abi::Status;

type OutsideWrite = unsafe extern "C" fn(abi::Handle, u32) -> abi::Status;

#[cfg_attr(test, derive(Clone))]
pub struct Image {
    pub(super) dispatch: Option<Dispatch>,
    pub(super) import: Option<Import>,
    pub(super) forget: Option<unsafe extern "C" fn()>,
    pub(super) outside_write: Option<OutsideWrite>,
    /// How many tables the rules dropped because they held too much, since the last question.
    pub(super) limit_drops: Option<unsafe extern "C" fn() -> u64>,
    pub(super) rules: &'static abi::Rules,
}

impl Image {
    /// # Safety
    /// The caller verifies a trusted local image and its dependencies before loading.
    pub unsafe fn load(path: &Path) -> Result<Self> {
        ensure!(path.is_absolute(), "native image path must be absolute");
        let library = unsafe { Library::new(path)? };
        let ptr = unsafe { library.get::<abi::Entry>(abi::SYMBOL)?() };
        let header =
            unsafe { ptr.as_ref() }.ok_or_else(|| anyhow::anyhow!("missing native ABI"))?;
        ensure!(
            header.version == abi::VERSION
                && header.rules_size == abi::HEADER.rules_size
                && header.host_size == abi::HEADER.host_size,
            "incompatible native rules ABI {}, this Host needs {}: build both from one version",
            header.version,
            abi::VERSION
        );
        let dispatch = unsafe { library.get::<Dispatch>(b"lyracore_dispatch_v2") }
            .ok()
            .map(|f| *f);
        let import = unsafe { library.get::<Import>(b"lyracore_import_v1") }
            .ok()
            .map(|f| *f);
        let forget = unsafe { library.get::<unsafe extern "C" fn()>(b"lyracore_forget") }
            .ok()
            .map(|f| *f);
        let outside_write = unsafe { library.get::<OutsideWrite>(b"lyracore_outside_write_v1") }
            .ok()
            .map(|f| *f);
        let limit_drops =
            unsafe { library.get::<unsafe extern "C" fn() -> u64>(b"lyracore_limit_drops_v1") }
                .ok()
                .map(|f| *f);
        // TLS destructors can outlive the last actor. Keep accepted images mapped.
        std::mem::forget(library);
        Ok(Self {
            dispatch,
            import,
            forget,
            outside_write,
            limit_drops,
            rules: unsafe { &*ptr.cast() },
        })
    }

    pub fn describe(&self) -> Result<RawModuleDef> {
        let mut bytes = None;
        ensure!(
            unsafe { (self.rules.describe)(output(&mut bytes)) } == abi::OK,
            "native describe failed"
        );
        let def =
            bsatn::from_slice(&bytes.ok_or_else(|| anyhow::anyhow!("missing native schema"))?)?;
        ensure!(matches!(def, RawModuleDef::V10(_)), "expected V10");
        Ok(def)
    }
}
