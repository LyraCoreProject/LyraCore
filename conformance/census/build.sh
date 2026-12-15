cache="$HOME/.cache/lyracore-scratch/census/artifacts"
mkdir -p "$cache" || exit 2
revision=$(git rev-parse HEAD) || exit 2
adapter=$(sha256sum module/tests/conformance/tier1.rs | cut -d' ' -f1) || exit 2
export CENSUS_WASM="$cache/$revision.wasm"
export CENSUS_TEST="$cache/$revision-$adapter"

build_census() (
  exec 6>>"$cache/build.lock" || exit 2
  flock 6 || exit 2
  if [[ -s $CENSUS_WASM && -x $CENSUS_TEST ]]; then exit 0; fi
  # Keep the marker after interruption so another batch cannot restart a failed compile.
  if [[ ! -s $CENSUS_WASM ]] && ! mkdir "$cache/$revision.attempt"; then
    say "check the previous build attempt for $revision"
    exit 2
  fi
  if [[ ! -s $CENSUS_WASM ]]; then
    say "building Module for $revision"
    "$HOME/argus-locks/with-build-slot" cargo build --locked --release --target wasm32-unknown-unknown -p lyracore-module \
      --no-default-features --features=debug_reducers,package_test_fixture,conformance_test_fixture || exit 2
    cp "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/lyracore_module.wasm" "$CENSUS_WASM.pending" &&
      mv "$CENSUS_WASM.pending" "$CENSUS_WASM" || exit 2
  fi
  if [[ ! -x $CENSUS_TEST ]]; then
    say "building census transport"
    "$HOME/argus-locks/with-build-slot" cargo test --locked -p lyracore-module --test native_conformance --no-run --message-format=json \
      > "$out/artifacts" || exit 2
    binary=$(jq -r 'select(.target.name == "native_conformance" and .executable != null) | .executable' "$out/artifacts" | tail -1) || exit 2
    cp "$binary" "$CENSUS_TEST.pending" && mv "$CENSUS_TEST.pending" "$CENSUS_TEST" || exit 2
  fi
)
if [[ ! -s $CENSUS_WASM || ! -x $CENSUS_TEST ]]; then
  build_census > "$out/build.log" 2>&1 || { tail -30 "$out/build.log"; exit 2; }
fi
say "reusing $revision artifacts for $# sessions"
