#!/usr/bin/env python3
"""Build the native rules of a Release with a profile that it records itself.

`docs/releasing.md#native-rules` explains the steps and what they need.
"""

import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
LIBRARY = 'liblyracore_module' + ('.dylib' if sys.platform == 'darwin' else '.so')
# LLVM 22 counts some `select` instructions wrongly, and one such count makes all other code look unused.
COUNTING = '-Cllvm-args=-pgo-instr-select=false'
# No code runs this often in a recording of about a minute.
IMPOSSIBLE = 10**11


def compile_crate(command):
    """Runs as Cargo's RUSTC_WRAPPER. With RUSTFLAGS, C code and the crate hashes would change too."""
    if any(argument.startswith('--target') for argument in command):
        command += os.environ['LYRACORE_RULES_FLAGS'].split('\x1f')
    os.execvp(command[0], command)


def build(platform, target, *flags):
    subprocess.run(['cargo', 'build', '--locked', '--release', '-p', 'lyracore-module', '--lib',
                    '--features', 'debug_reducers', '--target', platform], cwd=ROOT, check=True,
                   env=dict(os.environ, RUSTC_WRAPPER=__file__, CARGO_TARGET_DIR=str(target),
                            LYRACORE_RULES_FLAGS='\x1f'.join((COUNTING, *flags))))
    return target / platform / 'release' / LIBRARY


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path, help='directory for the library and its profile')
    parser.add_argument('--host', type=Path, required=True, help='spacetimedb-standalone of the same commit')
    args = parser.parse_args()

    platform = next(line.split()[1] for line in subprocess.check_output(['rustc', '-vV'], text=True).splitlines()
                    if line.startswith('host:'))
    sysroot = Path(subprocess.check_output(['rustc', '--print', 'sysroot'], text=True).strip())
    merge = sysroot / 'lib/rustlib' / platform / 'bin/llvm-profdata'
    if not merge.exists():
        sys.exit('llvm-profdata is missing: run `rustup component add llvm-tools`')

    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    profile = output / 'rules.profdata'
    counting = ROOT / 'target/release-rules/counting'
    counts = counting / 'counts'
    shutil.rmtree(counts, ignore_errors=True)
    counts.mkdir(parents=True)

    library = build(platform, counting, f'-Cprofile-generate={counts}')
    # The library saves its counts there when the Host stops.
    os.environ['LLVM_PROFILE_FILE'] = str(counts / '%p.profraw')
    sys.path.insert(0, str(ROOT / 'native-host'))
    from release_load import play
    play(args.host.resolve(), library)
    subprocess.run([merge, 'merge', '--sparse', '-o', profile, *counts.glob('*.profraw')], check=True)
    summary = subprocess.check_output([merge, 'show', profile], text=True)
    largest = int(re.search(r'Maximum internal block count: (\d+)', summary)[1])
    if largest > IMPOSSIBLE:
        sys.exit(f'the profile is wrong: it says that one piece of code ran {largest} times')
    shutil.rmtree(counting)
    shutil.copyfile(build(platform, ROOT / 'target/release-rules/final', f'-Cprofile-use={profile}'), output / LIBRARY)


if __name__ == '__main__':
    if 'LYRACORE_RULES_FLAGS' in os.environ:
        compile_crate(sys.argv[1:])
    main()
