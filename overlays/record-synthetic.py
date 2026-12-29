"""record-synthetic.py CORE HOST RULES: plays the synthetic load of native-host/unit_bench.py to native rules.
Rules with counters write their profile to LLVM_PROFILE_FILE when the Host stops. No world data is needed."""
import hashlib
import json
import os
from pathlib import Path
import platform
import socket
import sys
import tempfile

core, host, rules = (Path(argument).resolve() for argument in sys.argv[1:4])
sys.path.insert(0, str(core / 'native-host'))
import host as hosts  # noqa: E402
import operator_creatures  # noqa: E402
import unit_bench  # noqa: E402


class NativeHost(hosts.Host):
    # With native rules the process is a watchdog, and the Host is its child.
    @property
    def pid(self):
        parent = self.process.pid
        children = Path(f'/proc/{parent}/task/{parent}/children').read_text().split()
        return int(children[0]) if children else parent

    def listens(self, port):
        try:
            socket.create_connection(('127.0.0.1', port), 0.5).close()
        except OSError:
            return False
        return True

    def publish(self, library, database=None):
        digest = hashlib.sha256(library).hexdigest()
        image = Path(os.environ['LYRACORE_RULES_DIR']) / digest
        if not image.exists():
            image.mkdir()
            (image / 'rules.so').write_bytes(library)
            receipt = dict(sha256=digest, abi=1, version='0', platform=f'{platform.machine()}-unknown-linux-gnu')
            (image / 'receipt.json').write_text(json.dumps(receipt))
        return self.request(f'/v1/database/{database or self.database}?host_type=Native', digest.encode(), 'PUT',
                            'application/octet-stream', timeout=hosts.PUBLISH_SECONDS)


class AnyTemplate:
    """Release rules have no test creature 620, so its query reads a creature of the scenario fixtures."""
    def __init__(self, host):
        self.host = host

    def sql(self, query):
        (entry, *_), *_ = sorted(self.host.rows('SELECT entry FROM game_creature_template'))
        return self.host.sql(query.replace('entry = 620', f'entry = {entry}'))


def creature_fields(host):
    # Spawns are allowed only on a map with creatures or ground.
    host.sql('INSERT INTO game_creature_spawn_map (map_id) VALUES (0)')
    return dict(operator_creatures.creature_fields(AnyTemplate(host)), level=1, npc_flags=0)



def wounds(host, paired):
    # A recording needs fights, and it does not judge their result.
    living = {guid for guid, in host.rows('SELECT guid FROM game_world_entity')}
    print('units gone after the fights:', [guid for guid in paired if guid not in living], file=sys.stderr)
    return len(paired), 0


os.umask(0o077)
unit_bench.Host = NativeHost
unit_bench.creature_fields = creature_fields
unit_bench.wounds = wounds
with tempfile.TemporaryDirectory(prefix='lyracore-rules-') as directory:
    os.environ['LYRACORE_RULES_DIR'] = directory
    sys.argv = ['unit_bench.py', '--host', str(host), '--module', str(rules), '--label', 'synthetic', '--output', str(Path(directory) / 'result.json'), *sys.argv[4:]]
    unit_bench.main()
