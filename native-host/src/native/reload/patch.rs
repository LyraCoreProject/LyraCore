use super::*;
use crate::host::native::loader::{Dispatch, Lookup};
use libloading::Library;

pub(super) const KINDS: &[&str] = if cfg!(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
)) {
    &["whole", "replace", "clear"]
} else {
    &["whole"]
};

fn open(digest: &str) -> Result<(Library, Dispatch, Lookup)> {
    let library = publish::patch(digest)?;
    let base = unsafe { **library.get::<*const Dispatch>(b"lyracore_base_v1")? };
    let lookup = unsafe { *library.get::<Lookup>(b"lyracore_lookup_v1")? };
    Ok((library, base, lookup))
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
                self.patches < 4096,
                "restart the development Host to release old patches"
            );
            let digest = request.artifact.clone();
            Some(tokio::task::spawn_blocking(move || open(&digest)).await??)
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
                let lookup = match patch {
                    Some((library, base, lookup)) => {
                        // TLS destructors can outlive both the patch and the generation.
                        std::mem::forget(library);
                        ensure!(
                            std::ptr::fn_addr_eq(base, dispatch),
                            "patch built for other rules"
                        );
                        Some(lookup)
                    }
                    None => None,
                };
                unsafe { dispatch(true, lookup) };
                // What the old code computed and kept is dropped before the next call.
                writer.native_instance().last_writer = Default::default();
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
