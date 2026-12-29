#!/usr/bin/env bash
# Offline integration test. The two arguments are a disposable Host checkout and the bindings checkout.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
checkout=$(realpath "${1:?expected Host checkout}")
bindings=$(realpath "${2:?expected bindings checkout}")
export CARGO_TARGET_DIR=$(realpath "${CARGO_TARGET_DIR:-$checkout/target}")
export LYRACORE_TEST_MODULES="$CARGO_TARGET_DIR/debug"
export CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0
jobs=${CARGO_BUILD_JOBS:-6}
export RUSTUP_TOOLCHAIN=$(sed -n 's/^channel = "\(.*\)"/\1/p' "$here/rust-toolchain.toml")

python3 "$here/prepare-host.py" --checkout "$checkout"
mkdir -p "$CARGO_TARGET_DIR"
sample=$(mktemp -d "$CARGO_TARGET_DIR/query.XXXXXXXX")
trap 'rm -rf "$sample"' EXIT
cd "$sample"
cp -R "$bindings/tests/native-module/"{src,examples,Cargo.toml} .
GIT_CEILING_DIRECTORIES="$CARGO_TARGET_DIR" git apply "$here/tests/query.patch"
cp "$here/tests/query.rs" src/
python3 - "$bindings" <<'PY'
import json, sys
from pathlib import Path
manifest = Path('Cargo.toml')
text = manifest.read_text().replace('path = "../.."', 'path = ' + json.dumps(sys.argv[1]))
manifest.write_text(text + '\n[workspace]\n')
PY
cargo build -j "$jobs" --lib --example wrong_version --example handles
cd "$checkout"
cargo test --locked -j "$jobs" -p spacetimedb-core --lib host::native:: -- --include-ignored --test-threads=1
