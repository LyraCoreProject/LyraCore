# Second census recorder

Use a fresh Bash shell as mathias with Python 3.12+, Rust, Docker Compose, and authenticated GitHub CLI. Set `CLIENT_DATA` to the absolute path of the licensed build 5875 Data directory containing `dbc.MPQ`. Alternatively, leave it unset to use the installed LyraCore CLI and its configured client path. Keep client extracts, runtime files and credentials local. This machine records census cases only. Tier 1 stays on `argus-record`. Replay stays on Argus.

## Provision once

Set `CORE` to the research/parity-unknowns checkout and `TRANSFER` to the private repository supplied by the overseer. Both upstream vmangos/core release assets have expired. The private packs commit holds the two retained archives from Argus and 160 assigned scenarios. Run all blocks in the same shell.

```bash
set -euo pipefail
taskset -pc 16-27 "$$"
C="$CORE/conformance/census"
D="$HOME/.cache/lyracore-scratch/census"
R="$HOME/.cache/lyracore-scratch/reference-server"
mkdir -p "$D"
export TMPDIR="$D"
cd "$D"
test "$(gh repo view "$TRANSFER" --json visibility --jq .visibility)" = PRIVATE
gh repo clone "$TRANSFER" exchange -- --branch packs
git -C exchange switch -c results/cachyos 0ebb6c5f39e67288991833752d279bcf30e0e09b
gh repo clone LyraCoreProject/wire-harness wire
git -C wire switch --detach 46d61732c87048182ae510e374e860f533d19620
test ! -e "$R"
mkdir -p "$R/cache/sha256"
cp exchange/archives/* "$R/cache/sha256/"
(cd "$R" && head -2 "$C/reference.sha256" | sha256sum -c -)
cd wire
A=adapters/vmangos
sed -i '/^  \(database\|auth\|world\):$/a\    cpuset: "16-27"' "$A/compose.yml"
sed -i "s/'--cpus', '2'/'--cpuset-cpus', '16-27', '--cpus', '2'/" "$A/setup.py"
test "$(grep -c 'cpuset: "16-27"' "$A/compose.yml")" = 3
grep -q cpuset-cpus "$A/setup.py"
taskset -c 16-27 cargo build --locked --bin vanilla-wire
export WIRE_BIN="$PWD/target/debug/vanilla-wire"
if [[ -n ${CLIENT_DATA:-} ]]; then
  export CLIENT_DATA
  test "${CLIENT_DATA:0:1}" = /
  test -f "$CLIENT_DATA/dbc.MPQ"
  cli="$D/client-path"
  cat > "$cli" <<'SH'
#!/usr/bin/env bash
[[ $1 == config ]] || exit 2
printf 'client-data %s\n' "$CLIENT_DATA"
SH
  chmod 700 "$cli"
else
  cli=$(command -v lyracore)
fi
taskset -c 16-27 "$A/reference.sh" setup --lyracore-checkout "$CORE" --lyracore-cli "$cli"
```

Docker starts containers outside the shell's affinity. The two local edits pin all three services and the extractors. The harness pins the Ubuntu and MariaDB images by digest. Setup imports the four SQL dumps and starts the instance. Use a fresh runtime so an old database cannot shadow the verified imports.

## Record and return

The four checks cover the release tarball, DB zip, extracted executable and imported World SQL respectively. Stop on any mismatch. Each checked pair needs two matching recordings. A failed case leaves the other verified files intact.

```bash
X="$D/exchange"
mkdir -p "$X/traces"
(cd "$R" && sha256sum -c "$C/reference.sha256")
taskset -c 16-27 "$A/reference.sh" up -d --wait --wait-timeout 180
trap '"$A/reference.sh" down' EXIT
for container in $("$A/reference.sh" ps -q); do
  test "$(docker inspect -f '{{.HostConfig.CpusetCpus}}' "$container")" = 16-27
done
for case in "$X"/pack/*.toml; do
  id=$(basename "$case" .toml)
  out="$X/traces/$id.json"
  test ! -e "$out" || continue
  (cd "$R" && sha256sum -c "$C/reference.sha256" --quiet)
  if ! taskset -c 16-27 "$A/reference.sh" record-checked "$case" "$out"; then
    echo "Rejected $id" >&2
    continue
  fi
  (cd "$X" && sha256sum "pack/$id.toml" "traces/$id.json" >> traces.sha256)
done
"$A/reference.sh" down
trap - EXIT
cd "$X"
cp "$C/reference.sha256" .
sha256sum -c traces.sha256 --quiet
git add traces/*.json traces.sha256 reference.sha256
git commit -m 'Return repeat-checked census traces and reference hashes'
git push origin HEAD:refs/heads/results/cachyos
```

Push a first small batch early. Resume with the same results branch and skip files already verified. For parallel workers use separate instances 2 through 6 after provisioning instance 1. Export `REFERENCE_INSTANCE` before running `"$A/reference.sh" setup` for each additional instance. Give each worker disjoint inputs and its own checksum file. Merge those files before pushing. Never upload the runtime or publish these files to the scenario catalogue.
