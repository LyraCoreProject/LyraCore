//! Compiled programs for Development reload.
//!
//! A publish loads the same program twice, to check it and then to install it, and the next
//! Host start loads it again. Wasmtime's own cache answers both from disk: it compresses the
//! compiled program when it stores it and decompresses it for every load, which for a 34 MB
//! Module costs more than a second on each side. Here the last program stays in memory for the
//! second load, and its compiled form goes to disk uncompressed, from another thread, for the
//! next start.
//!
//! A program that is compiled is registered with the compiler's body cache, so that only the
//! functions whose bytes changed since the last program are translated.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use wasmtime::{Engine, Module};

/// A program compiled for the main and the procedure engine.
type Compiled = (Module, Module);

pub(super) struct DevModules {
    dir: Option<PathBuf>,
    last: Mutex<Option<(blake3::Hash, Compiled)>>,
}

impl DevModules {
    /// `dir` holds the compiled form of the last program between Host runs.
    pub(super) fn new(dir: Option<PathBuf>) -> Self {
        Self {
            dir: dir.and_then(Self::of_this_build),
            last: Mutex::default(),
        }
    }

    fn file(&self, program: &blake3::Hash) -> Option<PathBuf> {
        Some(
            self.dir
                .as_ref()?
                .join(format!("{}.cwasm", program.to_hex())),
        )
    }

    /// A directory under `dir` for this build of the Host. Wasmtime tells a compiled program of
    /// another wasmtime version or configuration apart, and not one of a Host whose patches to
    /// the compiler differ.
    fn of_this_build(dir: PathBuf) -> Option<PathBuf> {
        let host = std::fs::metadata(std::env::current_exe().ok()?).ok()?;
        let built = host
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        Some(dir.join(format!("{}-{}", built.as_nanos(), host.len())))
    }

    /// The compiled `program`, for `sync` and for `procedures`.
    pub(super) fn load(
        &self,
        sync: &Engine,
        procedures: &Engine,
        program: &[u8],
    ) -> wasmtime::Result<Compiled> {
        let hash = blake3::hash(program);
        let mut last = self
            .last
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((_, compiled)) = last.as_ref().filter(|(known, _)| *known == hash) {
            return Ok(compiled.clone());
        }
        let file = self.file(&hash);
        let stored = file
            .as_deref()
            .filter(|file| file.is_file())
            .and_then(|file| {
                // SAFETY: the file is the `Module::serialize` output of this build of the Host, see
                // `of_this_build`, renamed into place only once complete.
                let load = |engine| unsafe { Module::deserialize_file(engine, file) }.ok();
                Some((load(sync)?, load(procedures)?))
            });
        let compiled = match stored {
            Some(compiled) => compiled,
            None => {
                // Functions the last program had too are not translated again.
                let unchanged = wasmtime_internal_cranelift::body_cache::register(program);
                let module = Module::new(sync, program);
                drop(unchanged);
                let module = module?;
                let bytes = module.serialize()?;
                // SAFETY: `bytes` is this process's own `Module::serialize` output, unmodified.
                let shared = unsafe { Module::deserialize(procedures, &bytes) };
                let procedure = match shared {
                    Ok(procedure) => procedure,
                    // The engines cannot share compiled code.
                    Err(_) => Module::new(procedures, program)?,
                };
                if let Some(file) = file {
                    std::thread::spawn(move || store(&file, &bytes));
                }
                (module, procedure)
            }
        };
        *last = Some((hash, compiled.clone()));
        Ok(compiled)
    }
}

/// Leaves `bytes` at `file` and removes the programs stored before it, by any build.
fn store(file: &Path, bytes: &[u8]) {
    let Some(dir) = file.parent() else { return };
    let partial = file.with_extension("partial");
    let written = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&partial, bytes))
        .and_then(|()| std::fs::rename(&partial, file));
    if let Err(error) = written {
        log::warn!(
            "could not store the compiled Module at {}: {error}",
            file.display()
        );
        return;
    }
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let other = entry.path();
        if other != file
            && other
                .extension()
                .is_some_and(|extension| extension == "cwasm")
        {
            let _ = std::fs::remove_file(other);
        }
    }
    // What other builds of the Host stored is of no use to this one.
    let builds = dir.parent().and_then(|all| std::fs::read_dir(all).ok());
    for entry in builds.into_iter().flatten().flatten() {
        let other = entry.path();
        if other != dir && std::fs::remove_dir_all(&other).is_err() {
            let _ = std::fs::remove_file(other);
        }
    }
}
