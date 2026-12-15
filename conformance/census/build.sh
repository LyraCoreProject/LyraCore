# The Tier 1 wrapper already owns the worktree lock. Only a cold cache needs both build slots.
cache="$HOME/.cache/lyracore-scratch/census/artifacts"
mkdir -p "$cache" || exit 2
revision=$(git rev-parse HEAD) || exit 2
adapter=$(sha256sum module/tests/conformance/tier1.rs | cut -d' ' -f1) || exit 2
export CENSUS_WASM="$cache/$revision.wasm"
export CENSUS_TEST="$cache/$revision-$adapter"

build_census() (
  if [[ -d $cache/$revision.attempt ]]; then
    say "incomplete census cache for $revision after its build window"
    exit 2
  fi
  exec 6>>"$HOME/argus-locks/build.1" || exit 2
  flock 6 || exit 2
  exec 7>>"$HOME/argus-locks/build.2" || exit 2
  flock 7 || exit 2
  if [[ -s $CENSUS_WASM && -x $CENSUS_TEST ]]; then exit 0; fi
  until awk '/^MemAvailable:/ { ok = $2 >= 7 * 1024 * 1024 } END { exit !ok }' /proc/meminfo; do
    sleep 5
  done
  # An interrupted build needs review before another window on this commit.
  mkdir "$cache/$revision.attempt" || exit 2
  if [[ ! -s $CENSUS_WASM ]]; then
    say "building Module for $revision"
    cargo build --locked --release --target wasm32-unknown-unknown -p lyracore-module \
      --no-default-features --features=debug_reducers,package_test_fixture,conformance_test_fixture || exit 2
    cp "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/lyracore_module.wasm" "$CENSUS_WASM.pending" &&
      mv "$CENSUS_WASM.pending" "$CENSUS_WASM" || exit 2
  fi
  if [[ ! -x $CENSUS_TEST ]]; then
    say "building census transport"
    cargo test --locked -p lyracore-module --test native_conformance --no-run --message-format=json \
      > "$out/artifacts" || exit 2
    binary=$(jq -r 'select(.target.name == "native_conformance" and .executable != null) | .executable' "$out/artifacts" | tail -1) || exit 2
    cp "$binary" "$CENSUS_TEST.pending" && mv "$CENSUS_TEST.pending" "$CENSUS_TEST" || exit 2
  fi
)
if [[ ! -s $CENSUS_WASM || ! -x $CENSUS_TEST ]]; then
  build_census > "$out/build.log" 2>&1 || { tail -30 "$out/build.log"; exit 2; }
fi
say "reusing $revision artifacts for $# sessions"
