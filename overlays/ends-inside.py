#!/usr/bin/env python3
"""ends-inside.py CHECKOUT: rules whose next call the bench driver can end after any of its writes, as `spacetimedb::trap` does.
Only for tests. It changes the fetched bindings, which Cargo does not check again, so the lock file stays as it is."""
import re, subprocess, sys
from pathlib import Path
checkout, here = Path(sys.argv[1]), Path(__file__).resolve().parent
subprocess.run(['cargo', 'fetch', '--locked'], cwd=checkout, check=True)
rev = re.search(r'spacetimedb-bindings", rev = "([0-9a-f]{40})"', (checkout / 'Cargo.toml').read_text())[1]
found = list((Path.home() / '.cargo/git/checkouts').glob(f'spacetimedb-bindings-*/{rev[:7]}'))
if len(found) != 1: sys.exit(f'{len(found)} checkouts of the bindings at {rev}')
subprocess.run(['patch', '-p1', '--forward', '-i', here / 'ends-inside.patch'], cwd=found[0], check=True)
print(f'the bindings at {rev[:9]} can end a call after any write')
