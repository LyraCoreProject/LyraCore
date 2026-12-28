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
//!
//! An edit to function bodies arrives as a patch: a small program that names the installed one
//! as its base, and that every instance loads next to it. Each patch replaces the one before it,
//! so it holds every function that differs from the base. A patch lasts until the next whole
//! publish or the end of the Host: the watcher that sent it publishes the whole program when it
//! starts.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use wasmtime::{Engine, Module};

/// A program compiled for the main and the procedure engine.
pub(super) type Compiled = (Module, Module);

/// The custom section that opens a program patches apply to. It holds the name of the base.
const BASE: &str = "lyracore.base";
/// The custom section that opens a patch. It holds the name of the base the patch was built for.
const PATCH: &str = "lyracore.patch";

/// The program last loaded.
struct Last {
    program: blake3::Hash,
    /// The hash the Host knows the program by.
    installed: [u8; 32],
    /// The name patches know it by, when it takes patches.
    base: Option<Vec<u8>>,
    compiled: Compiled,
    /// The patch its instances load.
    patch: Option<Compiled>,
}

pub(super) struct DevModules {
    dir: Option<PathBuf>,
    last: Mutex<Option<Last>>,
    /// Whether the instances of the installed program load a patch. `last` is locked for as long
    /// as a compile takes, and a publish asks this first. It stays set when another program is
    /// installed, which costs that program one reload the first time it is published again.
    patched: AtomicBool,
}

/// The content of the custom section `name`, when `program` opens with it.
fn opening<'a>(program: &'a [u8], name: &str) -> Option<&'a [u8]> {
    fn number(rest: &mut &[u8]) -> Option<usize> {
        let (mut value, mut shift) = (0, 0);
        loop {
            let (byte, after) = rest.split_first()?;
            *rest = after;
            value |= usize::from(byte & 0x7f) << shift;
            if *byte < 0x80 {
                return Some(value);
            }
            shift += 7;
            if shift > 28 {
                return None;
            }
        }
    }
    let mut rest = program.strip_prefix(b"\0asm\x01\0\0\0\0")?;
    let length = number(&mut rest)?;
    let mut section = rest.get(..length)?;
    let named = number(&mut section)?;
    (section.get(..named)? == name.as_bytes()).then(|| &section[named..])
}

/// Whether `program` is a patch for an installed program, not a program of its own.
pub(super) fn is_patch(program: &[u8]) -> bool {
    opening(program, PATCH).is_some()
}

/// Compiles `program` for `sync`, and gives `procedures` the same compiled code.
fn compile(
    sync: &Engine,
    procedures: &Engine,
    program: &[u8],
) -> wasmtime::Result<(Compiled, Vec<u8>)> {
    let module = Module::new(sync, program)?;
    let bytes = module.serialize()?;
    // SAFETY: `bytes` is this process's own `Module::serialize` output, unmodified.
    let shared = unsafe { Module::deserialize(procedures, &bytes) };
    let procedure = match shared {
        Ok(procedure) => procedure,
        // The engines cannot share compiled code.
        Err(_) => Module::new(procedures, program)?,
    };
    Ok(((module, procedure), bytes))
}

impl DevModules {
    /// `dir` holds the compiled form of the last program between Host runs.
    pub(super) fn new(dir: Option<PathBuf>) -> Self {
        Self {
            dir: dir.and_then(Self::of_this_build),
            last: Mutex::default(),
            patched: AtomicBool::new(false),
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

    fn last(&self) -> std::sync::MutexGuard<'_, Option<Last>> {
        self.last
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The compiled `program`, for `sync` and for `procedures`, and the patch its instances load.
    /// `installed` is the hash the Host knows the program by.
    pub(super) fn load(
        &self,
        sync: &Engine,
        procedures: &Engine,
        program: &[u8],
        installed: [u8; 32],
    ) -> wasmtime::Result<(Compiled, Option<Compiled>)> {
        let hash = blake3::hash(program);
        let mut last = self.last();
        if let Some(last) = last.as_ref().filter(|last| last.program == hash) {
            return Ok((last.compiled.clone(), last.patch.clone()));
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
                let compiled = compile(sync, procedures, program);
                drop(unchanged);
                let (compiled, bytes) = compiled?;
                if let Some(file) = file {
                    std::thread::spawn(move || store(&file, &bytes));
                }
                compiled
            }
        };
        *last = Some(Last {
            program: hash,
            installed,
            base: opening(program, BASE).map(<[u8]>::to_vec),
            compiled: compiled.clone(),
            patch: None,
        });
        Ok((compiled, None))
    }

    /// The program the Host knows as `installed`, and `patch` compiled for it.
    pub(super) fn patch(
        &self,
        sync: &Engine,
        procedures: &Engine,
        installed: [u8; 32],
        patch: &[u8],
    ) -> wasmtime::Result<(Compiled, Compiled)> {
        let last = self.last();
        let Some(last) = last.as_ref().filter(|last| last.installed == installed) else {
            anyhow::bail!("the installed Module is not the one this Host loaded last");
        };
        if last.base.is_none() || opening(patch, PATCH) != last.base.as_deref() {
            anyhow::bail!("the patch was built for another Module than the installed one");
        }
        Ok((last.compiled.clone(), compile(sync, procedures, patch)?.0))
    }

    /// Records what the instances of the `installed` program load from now on: `patch`, or
    /// the program alone.
    pub(super) fn keep(&self, installed: [u8; 32], patch: Option<Compiled>) {
        self.patched.store(patch.is_some(), Ordering::Relaxed);
        if let Some(last) = self
            .last()
            .as_mut()
            .filter(|last| last.installed == installed)
        {
            last.patch = patch;
        }
    }

    /// Whether the instances of the installed program load a patch.
    pub(super) fn patched(&self) -> bool {
        self.patched.load(Ordering::Relaxed)
    }
}

/// Leaves `bytes` at `file` and removes the programs stored before it, by any build.
fn store(file: &Path, bytes: &[u8]) {
    let Some(dir) = file.parent() else { return };
    // Hosts that share this directory can store the same program at the same time.
    let partial = file.with_extension(format!("{}.partial", std::process::id()));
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

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty program that opens with the custom section `name`, which holds `id`.
    fn program(name: &str, id: u8) -> Vec<u8> {
        let mut out = b"\0asm\x01\0\0\0\0".to_vec();
        out.push(name.len() as u8 + 2);
        out.push(name.len() as u8);
        out.extend_from_slice(name.as_bytes());
        out.push(id);
        out
    }

    #[test]
    fn development_reload_takes_a_patch_only_for_the_program_it_was_built_for() {
        let engine = Engine::default();
        let dev = DevModules::new(None);
        let base = program(BASE, 1);
        assert!(!is_patch(&base));
        assert!(is_patch(&program(PATCH, 1)));
        let patch_of = |installed, id| dev.patch(&engine, &engine, installed, &program(PATCH, id));
        let patch_loaded = || {
            dev.load(&engine, &engine, &base, [7; 32])
                .unwrap()
                .1
                .is_some()
        };

        assert!(!patch_loaded());
        assert!(patch_of([8; 32], 1).is_err());
        assert!(patch_of([7; 32], 2).is_err());
        let (_, compiled) = patch_of([7; 32], 1).unwrap();
        dev.keep([7; 32], Some(compiled));
        assert!(dev.patched() && patch_loaded());
        // A whole publish of the installed program runs it alone.
        dev.keep([7; 32], None);
        assert!(!dev.patched() && !patch_loaded());
    }
}
