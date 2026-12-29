"""Build the private loopback Host or the native Module libraries shared by the durable jobs."""

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]
FEATURES = {
    'fixture': 'debug_reducers,package_test_fixture,conformance_test_fixture',
    'debug_reducers': 'debug_reducers',
    'default': '',
    'debug_reducers,table_removal_fixture': 'debug_reducers,table_removal_fixture',
}


def build(workspace, *args):
    subprocess.run(['cargo', 'build', '--locked', '--release', *args], cwd=workspace, check=True)
    return Path(os.environ.get('CARGO_TARGET_DIR', workspace / 'target')).resolve() / 'release'


def modules(output):
    extension = '.dylib' if sys.platform == 'darwin' else '.so'
    for name, features in FEATURES.items():
        # The other libraries only exercise schema and feature gates.
        options = (['--example', 'native_schema'] if name == 'fixture' else
                   ['--config', 'profile.release.package.lyracore-module.opt-level=0'])
        target = build(ROOT, '-p', 'lyracore-module', '--lib', '--no-default-features',
                       '--features', features, *options)
        if name == 'fixture':
            subprocess.run([target / 'examples/native_schema', output / 'definition.json'], check=True)
        shutil.copyfile(target / ('liblyracore_module' + extension), output / (name + extension))


def host(output, checkout):
    subprocess.run([sys.executable, ROOT / 'native-host/prepare-host.py',
                    '--checkout', checkout], check=True)
    patch = ROOT / 'crates/lyracore-test-support/standalone.patch'
    subprocess.run(['git', 'apply', patch], cwd=checkout, check=True)
    try:
        target = build(checkout, '-p', 'spacetimedb-standalone', '--bin', 'lyracore-durable-host')
        shutil.copy(target / 'lyracore-durable-host', output)
    finally:
        subprocess.run(['git', 'apply', '-R', patch], cwd=checkout, check=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    parser.add_argument('--host-checkout', type=Path, help='build only the Host in a disposable checkout')
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    if args.host_checkout:
        host(args.output, args.host_checkout.resolve())
    else:
        modules(args.output)
