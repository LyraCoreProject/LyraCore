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
# No code runs this often in a recording of about a minute. LLVM 22 counts a few `select` instructions
# wrongly, and one such count makes all other code look unused.
IMPOSSIBLE = 10**11
# rustc calls functions of other crates through a table of addresses, unless this level is partial.
# `-z now` still makes the table read-only at the start. direct-calls.patch has the same for the Host.
DIRECT_CALLS = {'x86_64-unknown-linux-gnu': ('-Crelro-level=partial', '-Clink-arg=-Wl,-z,now')}


def compile_crate(command):
    """Runs as Cargo's RUSTC_WRAPPER. With RUSTFLAGS, C code and the crate hashes would change too."""
    if any(argument.startswith('--target') for argument in command):
        command += os.environ['LYRACORE_RULES_FLAGS'].split('\x1f')
    os.execvp(command[0], command)


def build(platform, target, *flags):
    subprocess.run(['cargo', 'build', '--locked', '--release', '-p', 'lyracore-module', '--lib',
                    '--features', 'debug_reducers', '--target', platform], cwd=ROOT, check=True,
                   env=dict(os.environ, RUSTC_WRAPPER=__file__, CARGO_TARGET_DIR=str(target),
                            LYRACORE_RULES_FLAGS='\x1f'.join((*DIRECT_CALLS.get(platform, ()), *flags))))
    return target / platform / 'release' / LIBRARY


def largest_counts(tool, profile):
    """{function: its largest count} of the ten functions with the largest counts."""
    text = subprocess.check_output([tool, 'show', '--topn=10', profile], text=True)
    return {name: int(count) for name, count in re.findall(r'(?m)^  (\S+), max count = (\d+)$', text)}


def combine(tool, counts, profile):
    """Merges the counts, without the functions that hold an impossible one. Those get no profile."""
    whole = profile.with_suffix('.whole')
    subprocess.run([tool, 'merge', '--sparse', '-o', whole, *counts], check=True)
    wrong = [name for name, count in largest_counts(tool, whole).items() if count > IMPOSSIBLE]
    print('functions with an impossible count:', wrong or 'none', flush=True)
    leave_out = ['--no-function=^(' + '|'.join(map(re.escape, wrong)) + ')$'] if wrong else []
    subprocess.run([tool, 'merge', '--sparse', *leave_out, '-o', profile, whole], check=True)
    whole.unlink()
    if max(largest_counts(tool, profile).values()) > IMPOSSIBLE:
        sys.exit('the profile is wrong: more than ten functions hold an impossible count')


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
    combine(merge, counts.glob('*.profraw'), profile)
    shutil.rmtree(counting)
    final = ROOT / 'target/release-rules/final'
    shutil.copyfile(build(platform, final, f'-Cprofile-use={profile}'), output / LIBRARY)
    shutil.rmtree(final)  # Useless for the next build, which has another profile.


if __name__ == '__main__':
    if 'LYRACORE_RULES_FLAGS' in os.environ:
        compile_crate(sys.argv[1:])
    main()
