"""After test-native-rules.sh, use the same target's debug standalone and pass the CLI path."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile

from life import Shard, refused


def install_sample(host, root, target):
    platform = next(line.split()[1] for line in subprocess.check_output(
        ['rustc', '-vV'], text=True).splitlines() if line.startswith('host:'))
    suffix = '.dylib' if sys.platform == 'darwin' else '.so'
    sample = target / ('libnative_module' + suffix)
    digest = hashlib.sha256(sample.read_bytes()).hexdigest()
    directory = root / digest
    directory.mkdir(mode=0o700)
    shutil.copyfile(sample, directory / ('rules' + suffix)).chmod(0o500)
    receipt = dict(sha256=digest, abi=1, version='query', platform=platform)
    (directory / 'receipt.json').write_text(json.dumps(receipt))
    host.install(digest)


def comparison(host, root, cli):
    token = host.token
    host.token = None
    refused(lambda: host.sql('SELECT * FROM volatile_live'), 'HTTP 403')
    host.token = token
    host.call('put', [42])
    join = 'SELECT l.* FROM volatile_live AS l JOIN saved AS s ON l.id = s.id'
    answer = host.request('/v1/database/lyracore/sql?confirmed=true', join.encode(), 'POST', 'text/plain')
    assert json.loads(answer)[0]['rows'] == [[7, 42]]
    host.sql('UPDATE volatile_live SET value = 45 WHERE id = 7')
    host.call('forgot')
    refused(lambda: host.sql('INSERT INTO volatile_live (id, value) VALUES (5, 8), (7, 61)'))
    assert host.rows('SELECT * FROM volatile_live') == [[7, 45]]
    refused(lambda: host.sql('DELETE FROM volatile_alarm'), 'scheduled')
    refused(lambda: host.sql('DELETE FROM outgoing'), 'outbox')
    print('Loopback HTTP passed')

    (root / 'Cargo.toml').write_text('[workspace]\n')
    # The CLI knows a checkout with native rules by this file.
    (root / 'module/examples').mkdir(parents=True)
    (root / 'module/examples/native_schema.rs').touch()
    config = root / '.lyracore/native-cli.toml'
    config.parent.mkdir(mode=0o700)
    config.write_text('spacetimedb_token = ' + json.dumps(host.token))
    config.chmod(0o600)

    def sql(statement):
        return subprocess.check_output([cli, 'sql', statement], cwd=root, timeout=30, text=True)

    assert '45' in sql(join)
    sql('UPDATE saved SET value = 45 WHERE id = 7')
    host.call('forgot')
    host.call('verify', [45])
    sql('DELETE FROM volatile_live WHERE id = 7')
    assert host.rows(join) == []
    sql('INSERT INTO volatile_live (id, value) VALUES (7, 72)')
    assert '72' in sql(join)
    assert host.rows(join) == [[7, 72]]
    print('lyracore sql passed')


if __name__ == '__main__':
    target = Path(os.environ['CARGO_TARGET_DIR']).resolve() / 'debug'
    cli = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory(dir=target.parent) as tmp:
        root = Path(tmp)
        # A source checkout targets port 3000. Do not send SQL to an existing Host.
        with socket.socket() as reserved:
            reserved.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            reserved.bind(('127.0.0.1', 3000))
        host = Shard(target / 'spacetimedb-standalone', root)
        host.database = 'lyracore'
        host.http_port = 3000
        try:
            host.start()
            install_sample(host, root, target)
            comparison(host, root, cli)
        finally:
            host.stop()
            host.log.close()
