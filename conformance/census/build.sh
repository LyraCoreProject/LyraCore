# Run inside the Argus Tier 1 slot with its per-worktree lock held.
cache="$HOME/.cache/lyracore-scratch/census/artifacts"
mkdir -p "$cache" || exit 2
revision=$(git rev-parse HEAD) || exit 2
adapter=$(sha256sum module/tests/conformance/tier1.rs | cut -d' ' -f1)
if [[ ! -s $cache/$revision.wasm ]]; then
  say "building Module for $revision"
  ARGUS_BUILD_MIN_MIB=10240 "$HOME/argus-locks/with-build-slot" cargo build --locked --release --target wasm32-unknown-unknown -p lyracore-module \
    --no-default-features --features=debug_reducers,package_test_fixture,conformance_test_fixture \
    > "$out/build.log" 2>&1 || { tail -30 "$out/build.log"; exit 2; }
  cp "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/lyracore_module.wasm" "$cache/module.pending" &&
    mv "$cache/module.pending" "$cache/$revision.wasm" || exit 2
fi
export CENSUS_WASM="$cache/$revision.wasm"
export CENSUS_TEST="$cache/$revision-$adapter"
if [[ ! -x $CENSUS_TEST ]]; then
  say "building census transport"
  ARGUS_BUILD_MIN_MIB=10240 "$HOME/argus-locks/with-build-slot" cargo test --locked -p lyracore-module --test native_conformance --no-run --message-format=json \
    > "$cache/artifacts" 2>> "$out/build.log" || { tail -30 "$out/build.log"; exit 2; }
  binary=$(jq -r 'select(.target.name == "native_conformance" and .executable != null) | .executable' "$cache/artifacts" | tail -1)
  cp "$binary" "$cache/test.pending" && mv "$cache/test.pending" "$CENSUS_TEST" || exit 2
fi
say "reusing $revision artifacts for $# sessions"
