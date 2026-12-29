"""host-traffic.py CHECKOUT: puts the traffic test of host-traffic.rs into the Host.
With HOSTBENCH_RULES in its environment, the Host plays recorded rows to 301 synthetic players on
loopback. The crates keep their names, so a profile of this Host fits the plain one."""
from pathlib import Path
import shutil
import sys

source = Path(sys.argv[1]) / 'crates/standalone/src'


def insert(name, anchor, text):
    path = source / name
    content = path.read_text()
    if content.count(anchor) != 1:
        raise RuntimeError(f'expected one {anchor!r} in {name}')
    path.write_text(content.replace(anchor, text))


shutil.copyfile(Path(__file__).with_suffix('.rs'), source / 'native_bench.rs')
feed = '#[path = "native_feed.rs"]'
insert('native_world.rs', feed, '#[path = "native_bench.rs"]\npub mod bench;\n' + feed)
main = 'fn main() -> anyhow::Result<()> {\n'
insert('main.rs', main, main + '''    if std::env::var_os("HOSTBENCH_RULES").is_some() {
        spacetimedb_standalone::native_world::bench::run();
        return Ok(());
    }
''')
