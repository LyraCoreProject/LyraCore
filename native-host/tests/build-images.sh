#!/usr/bin/env bash
# Builds the example images of the native Host tests in $CARGO_TARGET_DIR/debug, for LYRACORE_TEST_MODULES.
# The argument is a bindings checkout.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
bindings=$(realpath "${1:?expected bindings checkout}")
mkdir -p "${CARGO_TARGET_DIR:?expected a target directory}"
export CARGO_TARGET_DIR=$(realpath "$CARGO_TARGET_DIR")
export RUSTUP_TOOLCHAIN=$(sed -n 's/^channel = "\(.*\)"/\1/p' "$here/../rust-toolchain.toml")

sample=$(mktemp -d "$CARGO_TARGET_DIR/query.XXXXXXXX")
trap 'rm -rf "$sample"' EXIT
cd "$sample"
cp -R "$bindings/tests/native-module/"{src,examples,Cargo.toml} .
GIT_CEILING_DIRECTORIES="$CARGO_TARGET_DIR" git apply "$here/query.patch"
cp "$here/query.rs" src/
python3 - "$bindings" <<'PY'
import json, sys
from pathlib import Path
manifest = Path('Cargo.toml')
text = manifest.read_text().replace('path = "../.."', 'path = ' + json.dumps(sys.argv[1]))
manifest.write_text(text + '\n[workspace]\n')
PY
cargo build -j "${CARGO_BUILD_JOBS:-6}" --lib --example wrong_version --example handles --example home
