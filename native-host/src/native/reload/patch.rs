use super::*;
use crate::host::native::loader::Lookup;
use libloading::Library;
use openssl::sha::sha256;

pub(super) const KINDS: &[&str] = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    &["whole", "replace", "clear"]
} else {
    &["whole"]
};

pub(super) fn load_address(writer: &mut Writer) -> Option<usize> {
    #[cfg(target_os = "linux")]
    {
        use nix::libc;
        let dispatch = writer.native_instance().image.as_ref()?.dispatch?;
        let mut info = std::mem::MaybeUninit::<libc::Dl_info>::uninit();
        // dladdr fills Dl_info on success. The address belongs to the pinned whole image.
        if unsafe { libc::dladdr(dispatch as *const _, info.as_mut_ptr()) } != 0 {
            return Some(unsafe { info.assume_init() }.dli_fbase as usize);
        }
    }
    None
}

fn open(digest: &str, base: &str) -> Result<(Library, Lookup)> {
    let library = publish::patch(digest)?;
    let expected = sha256(base.as_bytes());
    let actual = unsafe { **library.get::<*const [u8; 32]>(b"lyracore_base_v1")? };
    ensure!(actual == expected, "patch built for another program");
    let lookup = unsafe { *library.get::<Lookup>(b"lyracore_lookup_v1")? };
    Ok((library, lookup))
}

impl Session {
    pub(super) async fn patch(
        &mut self,
        actor: &Actor,
        request: &Request,
        old: Arc<ModuleInfo>,
        started: Instant,
    ) -> Result<Value> {
        let program = old.module_hash.to_string();
        let patch = if request.kind == "replace" {
            ensure!(
                self.patches < 256,
                "restart the development Host to release old patches"
            );
            let digest = request.artifact.clone();
            let base = program.clone();
            Some(tokio::task::spawn_blocking(move || open(&digest, &base)).await??)
        } else {
            ensure!(request.artifact.is_empty(), "clear takes no artifact");
            None
        };
        let prepare_us = started.elapsed().as_micros();
        let pause_us = actor
            .run(move |writer| {
                let start = Instant::now();
                ensure!(
                    Arc::ptr_eq(&writer.native_info(), &old),
                    "stale writer generation"
                );
                let dispatch = writer
                    .native_instance()
                    .image
                    .as_ref()
                    .and_then(|image| image.dispatch)
                    .context("the current Module has no development dispatch")?;
                let lookup = patch.map(|(library, lookup)| {
                    // TLS destructors can outlive both the patch and the generation.
                    std::mem::forget(library);
                    lookup
                });
                unsafe { dispatch(true, lookup) };
                Ok::<_, anyhow::Error>(start.elapsed().as_micros())
            })
            .await??;
        self.revision += 1;
        self.patches += usize::from(request.kind == "replace");
        Ok(json!({
            "request_id":request.request_id,"session":self.nonce,"shard":request.shard,
            "generation":self.generation,"patch_revision":self.revision,"program":program,
            "artifact":request.artifact,"source":request.source,"columns_changed":false,
            "prepare_us":prepare_us,"pause_us":pause_us,"total_us":started.elapsed().as_micros()
        }))
    }
}
