use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

/// The fixture Module. `LYRACORE_TEST_FIXTURE_MODULE` names one that is already built, as in CI, where one
/// job builds it for every shard.
pub fn module_bytes() -> &'static [u8] {
    static FIXTURE: OnceLock<&'static [u8]> = OnceLock::new();
    FIXTURE.get_or_init(|| match std::env::var_os("LYRACORE_TEST_FIXTURE_MODULE") {
        Some(path) => read_module(Path::new(&path)).leak(),
        None => module_bytes_with_features(
            "debug_reducers,package_test_fixture,conformance_test_fixture",
        ),
    })
}

/// Every feature set shares one Cargo output, so a build replaces the one before it. Holding the bytes
/// keeps tests that alternate between feature sets from building either twice.
pub fn module_bytes_with_features(features: &str) -> &'static [u8] {
    static BUILT: Mutex<BTreeMap<String, &'static [u8]>> = Mutex::new(BTreeMap::new());
    // A failed build panics under the lock and inserts nothing, so the map stays whole.
    let mut built = BUILT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(bytes) = built.get(features) {
        return bytes;
    }
    let bytes: &'static [u8] = build_module(features).leak();
    built.insert(features.to_owned(), bytes);
    bytes
}

fn build_module(features: &str) -> Vec<u8> {
    let wasm = build_artifact(
        "lyracore-module",
        "lyracore_module",
        &[
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--no-default-features",
            "--features",
            features,
        ],
    );
    read_module(&wasm)
}

fn read_module(path: &Path) -> Vec<u8> {
    let bytes = std::fs::read(path)
        .unwrap_or_else(|error| panic!("the test Module {} is missing: {error}", path.display()));
    assert!(bytes.starts_with(b"\0asm"), "the built module is not Wasm");
    bytes
}

fn build_artifact(package: &str, target: &str, options: &[&str]) -> PathBuf {
    let workspace = super::core_root();
    let output = Command::new("cargo")
        .current_dir(workspace)
        .args([
            "build",
            "--locked",
            "-p",
            package,
            "--message-format=json-render-diagnostics",
        ])
        .args(options)
        .output()
        .expect("failed to run the test artifact build");
    assert!(
        output.status.success(),
        "the test {package} build failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    String::from_utf8(output.stdout)
        .expect("Cargo artifact output was not UTF-8")
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|message| message["reason"] == "compiler-artifact")
        .filter(|message| message["target"]["name"] == target)
        .find_map(|message| {
            message["executable"]
                .as_str()
                .map(PathBuf::from)
                .or_else(|| {
                    message["filenames"]
                        .as_array()?
                        .iter()
                        .filter_map(|filename| filename.as_str().map(PathBuf::from))
                        .find(|path| {
                            path.extension()
                                .is_some_and(|extension| extension == "wasm")
                        })
                })
        })
        .unwrap_or_else(|| panic!("Cargo did not report the built {target} artifact"))
}
