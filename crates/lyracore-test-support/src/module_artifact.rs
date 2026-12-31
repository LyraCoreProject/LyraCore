use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

/// A directory selects the native fixture. A file selects a prebuilt Wasm Module.
pub(super) fn native_fixture() -> Option<&'static Path> {
    static DIRECTORY: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIRECTORY
        .get_or_init(|| {
            let directory = std::env::var_os("LYRACORE_TEST_FIXTURE_MODULE")
                .map(PathBuf::from)
                .filter(|path| path.is_dir());
            name_rules(if directory.is_some() {
                "native"
            } else {
                "wasm"
            });
            directory
        })
        .as_deref()
}

/// Writes to the log even when the test passes, because libtest captures only the print macros.
fn name_rules(rules: &str) {
    let _ = writeln!(std::io::stderr(), "rules under test: {rules}");
    if let Some(expected) = std::env::var_os("LYRACORE_TEST_RULES") {
        assert!(
            expected == rules,
            "LYRACORE_TEST_RULES expects {expected:?} rules, but the tests would run {rules} rules"
        );
    }
}

pub(super) fn test_host() -> Option<PathBuf> {
    native_fixture().map(|dir| dir.join("lyracore-durable-host"))
}

pub(super) fn install(root: &Path, module: &[u8]) -> String {
    static FIXTURE_DIGEST: OnceLock<String> = OnceLock::new();
    let shared = std::ptr::eq(module, module_bytes());
    let hash = || format!("{:x}", Sha256::digest(module));
    let digest = if shared {
        FIXTURE_DIGEST.get_or_init(hash).clone()
    } else {
        hash()
    };
    let dir = root.join(&digest);
    if !dir.exists() {
        std::fs::create_dir(&dir).unwrap();
        let file = dir
            .join("rules")
            .with_extension(std::env::consts::DLL_EXTENSION);
        let fixture = native_fixture()
            .unwrap()
            .join("fixture")
            .with_extension(std::env::consts::DLL_EXTENSION);
        if !shared || std::fs::hard_link(fixture, &file).is_err() {
            std::fs::write(file, module).unwrap();
        }
        let target = if cfg!(target_os = "macos") {
            "apple-darwin"
        } else {
            "unknown-linux-gnu"
        };
        let receipt = serde_json::json!({
            "sha256": digest,
            "abi": 1,
            "version": env!("CARGO_PKG_VERSION"),
            "platform": format!("{}-{target}", std::env::consts::ARCH),
        });
        std::fs::write(dir.join("receipt.json"), receipt.to_string()).unwrap();
    }
    digest
}

const FIXTURE: &str = "debug_reducers,package_test_fixture,conformance_test_fixture";
pub fn module_bytes() -> &'static [u8] {
    module_bytes_with_features(FIXTURE)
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
    if let Some(dir) = native_fixture() {
        let name = match features {
            FIXTURE => "fixture",
            "" => "default",
            other => other,
        };
        let path = dir
            .join(name)
            .with_extension(std::env::consts::DLL_EXTENSION);
        return std::fs::read(&path)
            .unwrap_or_else(|error| panic!("missing native Module {}: {error}", path.display()));
    }
    if features == FIXTURE {
        if let Some(path) = std::env::var_os("LYRACORE_TEST_FIXTURE_MODULE") {
            return read_module(Path::new(&path));
        }
    }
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
