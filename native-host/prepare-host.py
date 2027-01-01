#!/usr/bin/env python3
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess

REVISION = '7c3ee551755dc0152d9e0b0d5241fff939d3eda0'
ROOT = Path(__file__).resolve().parent


def host_toolchain():
    pin = ROOT / 'rust-toolchain.toml'
    match = re.search(r'^\s*channel\s*=\s*"([^"]+)"', pin.read_text(), re.M)
    if not match:
        raise RuntimeError(f'cannot read the toolchain channel from {pin}')
    return match[1]


# Applied in this order. Later patches change lines that earlier ones add. No patch touches a
# file that `changes` in main() edits.
PATCHES = ('host-lock.patch', 'dev-reload.patch', 'compile-cache.patch', 'cranelift-exception-tables.patch',
    'retention.patch', 'independent-snapshots.patch', 'dev-reload-speed.patch', 'dev-reload-bodies.patch',
    'dev-reload-patch.patch', 'volatile-tables.patch', 'touched-tables.patch', 'shard-stop.patch', 'open-shards.patch',
    'http-door.patch', 'parallel-snapshot-reads.patch', 'start-schemas.patch', 'mixed-row-encoding.patch', 'idle-wakeups.patch', 'quiet-log.patch', 'timer-rollback.patch',
    'outside-writes.patch', 'volatile-sequences.patch', 'native-build.patch', 'native-actor.patch', 'native-tx.patch')
PATCHES += tuple(name for name in ('native-timers.patch', 'native-query.patch', 'native-idc.patch',
    'native-subscription.patch', 'native-program.patch', 'native-open.patch', 'native-reload.patch',
    'direct-calls.patch', 'rules-allocator.patch', 'live-reader.patch', 'transaction-counters.patch', 'sequence-cursor.patch',
    'index-key-order.patch', 'native-convert.patch', 'writer-sockets.patch', 'late-metrics.patch', 'unsaved-calls.patch',
    'control-snapshots.patch', 'world-call.patch', 'release-logs.patch', 'cut-save.patch')
    if (ROOT / name).is_file())
# Registry crates the patches change. Each is copied to `.lyracore-patched/` at its locked version.
PATCHED_CRATES = {'cranelift-codegen': '0.126.1', 'wasmtime-internal-cranelift': '39.0.1'}


def prepare_patched_crates(checkout):
    missing = {name: version for name, version in PATCHED_CRATES.items()
        if not (checkout / '.lyracore-patched' / name).exists()}
    if not missing:
        return
    metadata = subprocess.check_output(
        ['cargo', f'+{host_toolchain()}', 'metadata', '--format-version', '1', '--locked'],
        cwd=checkout, text=True)
    packages = json.loads(metadata)['packages']
    for name, version in missing.items():
        source = next(Path(package['manifest_path']).parent for package in packages
            if package['name'] == name and package['version'] == version
            and package['source'].startswith('registry+'))
        shutil.copytree(source, checkout / '.lyracore-patched' / name)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--checkout', type=Path, required=True)
    parser.add_argument('--build', action='store_true')
    args = parser.parse_args()
    checkout = args.checkout.resolve()
    if not checkout.exists():
        subprocess.run(['git', 'clone', '--depth', '1', '--branch', 'v2.14.0',
            'https://github.com/clockworklabs/SpacetimeDB.git', str(checkout)], check=True)
    revision = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=checkout, text=True).strip()
    if revision != REVISION:
        raise RuntimeError(f'expected SpacetimeDB {REVISION}, got {revision}')
    # The checkout records the patch set it holds. A different set starts again from upstream,
    # because one patch cannot be told apart from the patches layered on it.
    patches = hashlib.sha256(b''.join((ROOT / name).read_bytes() for name in PATCHES)).hexdigest()
    applied = checkout / '.lyracore-patched/applied'
    stale = not applied.is_file() or applied.read_text() != patches
    if stale:
        subprocess.run(['git', 'restore', '--source=HEAD', '--worktree', '--', '.'], cwd=checkout, check=True)
        shutil.rmtree(checkout / '.lyracore-patched', ignore_errors=True)
    prepare_patched_crates(checkout)
    changes = {
        'crates/standalone/Cargo.toml': ('[dependencies]', '[dependencies]\nwow_srp = "=0.7.0"\nmio = { version = "1", features = ["os-poll", "os-ext"] }\nflate2.workspace = true\nspacetimedb-auth.workspace = true\nspacetimedb-data-structures.workspace = true\nspacetimedb-fs-utils.workspace = true'),
        'crates/standalone/src/lib.rs': ('mod control_db;', 'mod control_db;\npub mod native_world;'),
    }
    for name, (old, new) in changes.items():
        original = subprocess.check_output(['git', 'show', f'HEAD:{name}'], cwd=checkout, text=True)
        if original.count(old) != 1:
            raise RuntimeError(f'unexpected upstream file: {name}')
        desired = original.replace(old, new, 1)
        target = checkout / name
        current = target.read_text()
        if current not in (original, desired):
            raise RuntimeError(f'refusing to overwrite unrelated changes in {target}')
        if current != desired:
            target.write_text(desired)
    if stale:
        for name in PATCHES:
            subprocess.run(['git', 'apply', str(ROOT / name)], cwd=checkout, check=True)
        applied.write_text(patches)
    sources = {
        'cut_save': 'crates/commitlog/src/cut_save.rs',
        'retention': 'crates/engine/src/retention.rs',
        'writers': 'crates/engine/src/writers.rs',
        'recorder': 'crates/engine/src/recorder.rs',
        'volatile_tests': 'crates/engine/src/volatile_tests.rs',
        'ephemeral_tests': 'crates/datastore/src/locking_tx_datastore/ephemeral_tests.rs',
        'compile_cache': 'crates/core/src/host/wasmtime/compile_cache.rs',
        'dev_modules': 'crates/core/src/host/wasmtime/dev_modules.rs',
        'http_door': 'crates/client-api/src/http_door.rs',
        'http_door_tests': 'crates/standalone/src/native_http_door_tests.rs',
        'mod': 'crates/standalone/src/native_world.rs',
        'convert': 'crates/standalone/src/native_convert.rs',
        'realm_record': 'crates/standalone/src/native_realm_record.rs',
        'feed': 'crates/standalone/src/native_feed.rs',
        'sockets': 'crates/standalone/src/native_sockets.rs',
        'desk': 'crates/standalone/src/native_desk.rs',
        'stop': 'crates/standalone/src/native_stop.rs',
        'wire': 'crates/standalone/src/native_wire.rs',
        'update_object': 'crates/standalone/src/native_update_object.rs',
        'limits': 'crates/standalone/src/native_limits.rs',
        'motion': 'crates/standalone/src/native_motion.rs',
        'motion_opcodes': 'crates/standalone/src/native_motion_opcodes.rs',
        'delivery_rows': 'crates/standalone/src/native_delivery_rows.rs',
    }
    files = {ROOT / f'src/{name}.rs': destination for name, destination in sources.items()}
    files[ROOT.parent / 'crates/lyracore-shared/src/movement_flags.rs'] = 'crates/standalone/src/native_movement_flags.rs'
    for source in sorted((ROOT / 'src/native').rglob('*.rs')):
        files[source] = Path('crates/core/src/host') / source.relative_to(ROOT / 'src')
    for source, destination in files.items():
        target = checkout / destination
        if not target.is_file() or source.read_bytes() != target.read_bytes():
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
    if args.build:
        env = dict(os.environ, CARGO_BUILD_JOBS=os.environ.get('CARGO_BUILD_JOBS', '3'),
            CARGO_PROFILE_RELEASE_DEBUG='0')
        messages = subprocess.run(['cargo', f'+{host_toolchain()}', 'build', '--release', '--locked',
            '-p', 'spacetimedb-standalone', '--message-format=json-render-diagnostics'],
            cwd=checkout, env=env, check=True, stdout=subprocess.PIPE, text=True).stdout
        # A Cargo configuration can put the target folder elsewhere. `lyracore dev up` starts this file.
        [host] = [message['executable'] for message in map(json.loads, messages.splitlines())
            if message.get('executable') and message['target']['name'] == 'spacetimedb-standalone']
        print(host)


if __name__ == '__main__':
    main()
