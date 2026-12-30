from collections import namedtuple
from contextlib import suppress
from sql_defaults import in_table_order, published_columns

import hashlib
import json
import os
from pathlib import Path
import platform
import re
import secrets
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

from headless import KEY, World, creates, verifier

ROOT = Path(__file__).resolve().parent.parent
MODULE = ROOT / f"target/release/liblyracore_module.{'dylib' if sys.platform == 'darwin' else 'so'}"

Account = namedtuple('Account', 'id username identity')
SETTLE_SECONDS = 30
PUBLISH_SECONDS = 600
# A Host that has the Module only as a development reload, or has lost its cache, compiles it at its start.
RESTART_SECONDS = 180
# A directory of compiled Modules that every Host of one run shares, so the first compile serves the rest.
# Leave it unset for each Host to compile into its own data directory.
CACHE_ENV = 'LYRACORE_CHECK_WASM_CACHE'
# Transfer waits end before the 30 s stale Escrow reap, which would also clear the state they wait on.
TRANSFER_SECONDS = 15


def free_port():
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        return listener.getsockname()[1]


def lan_address():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
        probe.connect(('10.255.255.255', 9))  # Selects the outgoing address and sends nothing.
        address = probe.getsockname()[0]
    assert not address.startswith('127.'), 'this machine has no address other than loopback'
    return address


class Host:
    """A Native Host on free local ports with its own data directory, the Module published and
    the Operator claimed. Use it as a context manager; it stops the process and deletes the data
    on exit. A Host that compiles the Module the same way shares the compiled code through `CACHE_ENV`.
    A development Host, or one with `own_cache`, keeps an empty cache of its own, for checks that depend
    on compiling or on losing the compiled code. With `lan` the game ports are on this machine's own
    address, because the Host does not limit the connections of loopback. A `module` that is not WASM is
    a library of native rules."""

    def __init__(self, binary, module=MODULE, dev=False, seeded=False, short_log=False, own_cache=False, lan=False):
        self.binary = Path(binary)
        self.module = Path(module)
        self.native = self.module.suffix != '.wasm'
        self.dev = dev
        self.seeded = seeded
        # With a `short_log`, each publish ends a segment of the log and little else does. A publish writes
        # a WASM Module, but only the description of a native library.
        self.segment_bytes = (1 << 16 if self.native else 1 << 25) if short_log else None
        self.own_cache = own_cache
        self.game_address = lan_address() if lan else '127.0.0.1'
        self.clients = []
        self.restorations = []
        self.identities = 0
        self.databases = []
        self.process = None
        self.token = None
        self.schemas = {}

    def __enter__(self):
        self.directory = tempfile.TemporaryDirectory(prefix='lyracore-native-check-')
        run = Path(self.directory.name)
        self.private, self.public = run / 'private.pem', run / 'public.pem'
        subprocess.run(['openssl', 'genpkey', '-algorithm', 'EC', '-pkeyopt', 'ec_paramgen_curve:P-256', '-out', str(self.private)], check=True, capture_output=True)
        self.private.chmod(0o600)
        subprocess.run(['openssl', 'ec', '-in', str(self.private), '-pubout', '-out', str(self.public)], check=True, capture_output=True)
        self.database = f'disposable-native-{time.time_ns()}'
        self.operator_token = run / 'operator-token'
        self.data = run / 'data'
        self.data.mkdir()
        self.rules = run / 'rules'
        self.rules.mkdir(mode=0o700)
        self.share_compile_cache()
        # The Host ignores `level` when there are directives, so each target that a check reads needs one.
        config = ('[logs]\nlevel = "WARN"\n'
                  'directives = ["spacetimedb_standalone::native_world=debug", "spacetimedb_engine::snapshot=info", '
                  '"spacetimedb_engine::retention=warn", "spacetimedb::host::host_controller=info"]\n')
        if self.segment_bytes:
            config += f'[commitlog]\nmax-segment-size = {self.segment_bytes}\n'
        (self.data / 'config.toml').write_text(config)
        self.log_path = run / 'host.log'
        self.log = self.log_path.open('w')
        try:
            self.start_on_free_ports()
            self.publish(self.module.read_bytes())
            self.call('claim_operator')
            self.call('install_guid_range', [0])
            if self.seeded:
                self.call('debug_seed_scenario_fixtures')
                self.ensure_home_map()
            self.characters = self.character_guids()
        except BaseException:
            self.__exit__(None, None, None)
            raise
        return self

    def share_compile_cache(self):
        """Wasmtime keys each entry by Module and compiler and writes it whole, so Hosts can fill one cache at once."""
        shared = os.environ.get(CACHE_ENV)
        if not shared or self.dev or self.own_cache or self.native:
            return
        Path(shared).mkdir(parents=True, exist_ok=True)
        (self.data / 'cache').mkdir()
        (self.data / 'cache/wasmtime').symlink_to(Path(shared).resolve())

    def ensure_home_map(self, database=None):
        # A transferred character can have a home on either continent.
        for map_id, internal, name in [(0, 'Azeroth', 'Eastern Kingdoms'), (1, 'Kalimdor', 'Kalimdor')]:
            if not self.rows(f'SELECT id FROM game_map WHERE id = {map_id}', database):
                self.sql("INSERT INTO game_map (id,internal_name,name,map_type,linked_zone,parent,player_limit,"
                         "reset_delay,ghost_entrance_map,ghost_entrance_x,ghost_entrance_y) "
                         f"VALUES ({map_id},'{internal}','{name}',0,0,0,5,0,-1,0,0)", database)

    def start_on_free_ports(self):
        """Another process can take a port between free_port() and the Host binding it, which stops the Host."""
        for _ in range(3):
            ports = set()
            while len(ports) < 3:
                ports.add(free_port())
            self.http_port, self.world_port, self.logon_port = ports
            self.start()
            self.wait_until(lambda: self.process.poll() is not None
                            or (self.listens(self.http_port) and self.identify()
                                and self.listens(self.world_port) and self.listens(self.logon_port)),
                            'native host did not start', timeout=20)
            if self.process.poll() is None:
                return
            tail = '\n'.join(self.log_text().splitlines()[-10:])
            if not re.search('already in use', tail, re.IGNORECASE):
                raise AssertionError(f'native host stopped at start:\n{tail}')
            print(f'native host found a port in use; trying new ports:\n{tail}', flush=True)
        raise AssertionError(f'native host found a port in use on every try:\n{tail}')

    def listens(self, port):
        """Whether the Host process itself listens on the port, not another process. Without /proc it assumes so."""
        try:
            fds = f'/proc/{self.pid}/fd'
            sockets = {os.readlink(f'{fds}/{fd}')[8:-1] for fd in os.listdir(fds) if os.readlink(f'{fds}/{fd}').startswith('socket:[')}
            with open('/proc/net/tcp') as table:
                rows = [row.split() for row in table.read().splitlines()[1:]]
        except OSError:
            return True
        return any(row[1].endswith(f':{port:04X}') and row[3] == '0A' and row[9] in sockets for row in rows)

    def __exit__(self, *_):
        self.stop()
        self.log.close()
        self.directory.cleanup()

    def start(self):
        env = dict(os.environ, LYRACORE_NATIVE_WORLD_ADDR=f'{self.game_address}:{self.world_port}',
            LYRACORE_NATIVE_LOGON_ADDR=f'{self.game_address}:{self.logon_port}', LYRACORE_NATIVE_DATABASE=self.database,
            LYRACORE_NATIVE_OPERATOR_TOKEN=str(self.operator_token))
        if self.dev:
            env['LYRACORE_NATIVE_DEV'] = '1'
        if self.native:
            env['LYRACORE_RULES_DIR'] = str(self.rules)
        self.process = subprocess.Popen([str(self.binary), 'start', '--listen-addr', f'127.0.0.1:{self.http_port}',
            '--data-dir', str(self.data), '--non-interactive', '--jwt-priv-key-path', str(self.private),
            '--jwt-pub-key-path', str(self.public), '--page_pool_max_size', '1073741824'],
            env=env, stdout=self.log, stderr=subprocess.STDOUT)

    def stop(self):
        """Stops the process as `lyracore stop` does, which waits this long, and kills one that takes longer."""
        if self.process and self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=15)
            except subprocess.TimeoutExpired:
                self.kill()

    def kill(self):
        """Ends the Host at once, as a power cut does. With native rules, that is two processes."""
        serving = self.pid
        # First the process that would start the other one again.
        self.process.kill()
        self.process.wait(timeout=10)
        if serving != self.process.pid:
            with suppress(ProcessLookupError):
                os.kill(serving, signal.SIGKILL)
            self.wait_until(lambda: not Path(f'/proc/{serving}').exists(), 'the killed Host still runs')

    def restart(self, before_start=None, dev=None):
        """Kills the process, runs `before_start`, then starts it on the same data and ports."""
        self.kill()
        if before_start:
            before_start()
        if dev is not None:
            self.dev = dev
        self.start()
        for database in (None, *self.databases):
            self.wait_until(lambda: self.answers(database), f'database {database or self.database} did not recover',
                            timeout=RESTART_SECONDS)

    @property
    def pid(self):
        """The process that serves. With native rules, it is the child of the process that was started."""
        if self.native:
            child = subprocess.run(['pgrep', '-P', str(self.process.pid)], capture_output=True, text=True).stdout.split()
            return int(child[0]) if child else self.process.pid
        return self.process.pid

    def log_text(self):
        self.log.flush()
        return self.log_path.read_text()

    def request(self, path, body=None, method='GET', content_type='application/json', timeout=120):
        headers = {'Content-Type': content_type}
        if self.token:
            headers['Authorization'] = 'Bearer ' + self.token
        request = urllib.request.Request(f'http://127.0.0.1:{self.http_port}{path}', body, headers, method=method)
        try:
            with urllib.request.urlopen(request, timeout=timeout) as response:
                return response.read()
        except urllib.error.HTTPError as error:
            raise RuntimeError(f'{path}: HTTP {error.code}: {error.read().decode()}') from error

    def identify(self):
        """Reads the Operator's token, which the Host writes at its first start. False until the Host answers."""
        try:
            self.token = self.operator_token.read_text()
            self.request('/v1/ping')
        except (OSError, RuntimeError):
            return False
        return True

    def answers(self, database=None):
        try:
            self.sql('SELECT id FROM game_account', database)
        except (OSError, RuntimeError):
            return False
        return True

    def install(self, library):
        """Puts native rules where the Host looks for them, as `tests/life.md` says. Returns their digest."""
        digest = hashlib.sha256(library).hexdigest()
        image = self.rules / digest
        if not image.exists():
            image.mkdir(mode=0o700)
            rules = image / ('rules' + self.module.suffix)
            rules.write_bytes(library)
            rules.chmod(0o500)
            system = 'apple-darwin' if sys.platform == 'darwin' else 'unknown-linux-gnu'
            target = f"{platform.machine().replace('arm64', 'aarch64')}-{system}"
            (image / 'receipt.json').write_text(json.dumps(dict(sha256=digest, abi=1, version='check', platform=target)))
        return digest

    def variant(self, mark):
        """The same rules with other bytes. The loader reads nothing behind a library's last section, and a
        WASM custom section changes nothing either."""
        module = self.module.read_bytes()
        return module + mark if self.native else module + b'\x00' + bytes([len(mark) + 1, len(mark)]) + mark

    def reload(self, digest, database=None):
        """Replaces the running rules and keeps the connections, as `native-host/tests/reload.md` says."""
        path = f'/v1/database/{database or self.database}/native/reload'
        state = json.loads(self.request(path))
        fields = {key: state[key] for key in ('protocol', 'shard', 'session', 'generation', 'patch_revision')}
        fields |= {'request_id': secrets.token_hex(16), 'kind': 'whole', 'artifact': digest, 'source': digest}
        return self.request(path, json.dumps(fields).encode(), 'POST', timeout=PUBLISH_SECONDS)

    def publish(self, module, database=None):
        """A development Host that runs a Module replaces it without closing a connection."""
        if self.native and self.dev and self.token and self.answers(database):
            self.schemas.pop(database or self.database, None)
            return self.reload(self.install(module), database)
        started = time.monotonic()
        self.schemas.pop(database or self.database, None)
        body = self.install(module).encode() if self.native else module
        kind, content_type = ('Native', 'application/octet-stream') if self.native else ('Wasm', 'application/wasm')
        response = self.request(f'/v1/database/{database or self.database}?host_type={kind}', body, 'PUT', content_type, timeout=PUBLISH_SECONDS)
        if time.monotonic() - started > 60:
            print(f'Module publish took {time.monotonic() - started:.0f} s', flush=True)
        return response

    def add_database(self, guid_base=1):
        """Publishes and claims another database on this Host. Returns its name."""
        database = f'{self.database}-extra-{len(self.databases) + 1}'
        self.publish(self.module.read_bytes(), database)
        self.call('claim_operator', database=database)
        self.call('install_guid_range', [guid_base], database=database)
        self.databases.append(database)
        return database

    def identity(self, database=None):
        identity = self.request(f'/v1/database/{database or self.database}/identity').decode().strip('"')
        return {'__identity__': '0x' + identity.removeprefix('0x')}

    def call(self, reducer, args=(), database=None):
        """Calls a reducer as the Operator. Raises RuntimeError when the call fails."""
        return self.request(f'/v1/database/{database or self.database}/call/{reducer}',
            json.dumps(list(args)).encode(), 'POST')

    def sql(self, query, database=None):
        database = database or self.database
        query = in_table_order(query, lambda table: self.columns(table, database))
        return json.loads(self.request(f'/v1/database/{database}/sql', query.encode(), 'POST', 'text/plain'))

    def tables(self, database):
        """The tables of the published Module, read once per database and publish."""
        if database not in self.schemas:
            definition = json.loads(self.request(f'/v1/database/{database}/schema?version=10'))
            self.schemas[database] = published_columns(definition)
        return self.schemas[database]

    def columns(self, table, database):
        """The published (name, default) columns of `table`."""
        tables = self.tables(database)
        if table not in tables:
            raise ValueError(f'the published Module has no table `{table}`')
        return tables[table]

    def rows(self, query, database=None):
        return self.sql(query, database)[0]['rows']

    def rest_for_logout(self, guid, database=None):
        """Set only RESTING on the live Character so logout completes immediately."""
        [[flags]] = self.rows(f'SELECT player_flags FROM game_world_entity WHERE guid = {guid}', database)
        self.sql(f'UPDATE game_world_entity SET player_flags = {flags | 0x20} WHERE guid = {guid}', database)

    def refused_reports(self, database=None, peer=None):
        """Whether a Peer Report of `database` to `peer` waits to be built again after a failed send."""
        where = f" WHERE peer = {self.identity(peer)['__identity__']}" if peer else ''
        return any(attempt > 0 for [attempt] in self.rows(f'SELECT attempt FROM game_peer_report_due{where}', database))

    def retried_calls(self, kind, database=None):
        """The Peer Calls of `kind` that wait in `database` to be sent again."""
        return [call for [call] in self.rows('SELECT call FROM game_peer_call_retry', database) if call[2] == kind]

    def wait_until(self, condition, message, timeout=SETTLE_SECONDS, interval=0.05):
        """Returns the first truthy result of `condition()`, or raises AssertionError(message)."""
        deadline = time.monotonic() + timeout
        while True:
            result = condition()
            if result:
                return result
            if time.monotonic() >= deadline:
                raise AssertionError(message)
            time.sleep(interval)

    def await_empty(self, table):
        self.wait_until(lambda: not self.rows(f'SELECT * FROM {table}'), f'{table} retained disconnected clients')

    def account(self, username, password=None, key=KEY, database=None):
        """Provisions an Account. Without a password it also establishes a Session for `key`, so a
        World Session can authenticate without the logon port."""
        if password is not None:
            salt = secrets.token_bytes(32)
            self.call('provision_account', [username, list(salt), list(verifier(username, password, salt))])
            return Account(self.rows(f"SELECT id FROM game_account WHERE username = '{username}'")[0][0], username, None)
        self.call('provision_account', [username, [0] * 32, [1] * 32], database=database)
        account = self.rows(f"SELECT id FROM game_account WHERE username = '{username}'", database)[0][0]
        self.identities += 1
        identity = f'0x{self.identities:064x}'
        self.call('establish_session', [account, list(key), [identity]], database=database)
        return Account(account, username, identity)

    def character(self, name, race=1, cls=1, account=None, at=None):
        """Creates a Character, by default on a new Account named after it. `at` is (map, x, y, z)."""
        account = account or self.account(name.upper())
        self.call('create_character', [account.id, name, race, cls, 0, 0, 0, 0, 0, 0])
        guid = self.rows(f"SELECT guid FROM game_character WHERE name = '{name}'")[0][0]
        if at:
            map_id, x, y, z = at
            self.sql(f'UPDATE game_character SET map_id = {map_id}, x = {x}, y = {y}, z = {z} WHERE guid = {guid}')
        return guid

    def connect(self, username='NATIVE', **options):
        """Opens a World Session that `reset()` closes. Options go to `World`."""
        client = World(self.world_port, username=username, **options)
        self.clients.append(client)
        return client

    def log_in(self, guid, key=KEY):
        """Opens a World Session for the Character's Account with `key` and enters the world. The
        Account needs a Session for `key`. The World Session keeps its entry packets in `entered`."""
        account = self.rows(f'SELECT account_id FROM game_character WHERE guid = {guid}')[0][0]
        username = self.rows(f'SELECT username FROM game_account WHERE id = {account}')[0][0]
        client = self.connect(username, key=key)
        opcode, body = client.read()
        assert (opcode, body[:1]) == (0x1ee, b'\x0c'), (hex(opcode), body.hex())
        client.send(0x3d, guid.to_bytes(8, 'little'))
        client.entered = client.collect()
        assert guid in creates(client.entered), f'Character {guid} did not enter the world'
        # CMSG_SET_ACTIVE_MOVER, as a client sends before the Realm takes its movement.
        client.send(0x26a, guid.to_bytes(8, 'little'))
        client.guid = guid
        return client

    def enter_world(self, name, race=1, cls=1, account=None, at=None):
        return self.log_in(self.character(name, race, cls, account, at))

    def character_guids(self):
        return {row[0] for row in self.rows('SELECT guid FROM game_character')}

    def restore(self, table, condition, *columns):
        """Records the columns of the row that matches `condition`, so that `reset()` writes them
        back. The columns must hold numbers or booleans. When no row matches, `reset()` deletes the
        rows that match then."""
        rows = self.rows(f'SELECT {", ".join(columns) or "*"} FROM {table} WHERE {condition}')
        assert not columns or len(rows) <= 1, f'restore() needs at most one row in {table} WHERE {condition}'
        self.restorations.append((table, condition, columns, rows))

    def reset(self):
        """Closes the World Sessions this Host opened, deletes every Character created since start
        and writes back the rows recorded by `restore()`."""
        for client in self.clients:
            client.close()
        self.clients.clear()
        self.await_empty('game_native_player')
        for guid in sorted(self.character_guids() - self.characters):
            self.call('debug_delete_character', [guid])
        while self.restorations:
            table, condition, columns, rows = self.restorations.pop()
            if not rows:
                self.sql(f'DELETE FROM {table} WHERE {condition}')
            elif columns:
                values = ', '.join(f'{column} = {json.dumps(value)}' for column, value in zip(columns, rows[0]))
                self.sql(f'UPDATE {table} SET {values} WHERE {condition}')


def warm_compile_cache(binary, module=MODULE):
    """Publishes the Module on a Host once, so the Hosts that follow take its compiled code from the shared cache.
    A cache that stays empty only costs the later Hosts their own compile, so it does not fail the run."""
    shared = Path(os.environ[CACHE_ENV])
    with Host(binary, module) as host:
        try:
            # The cache writes in the background, so the Host must live until the file is there.
            host.wait_until(lambda: any(path.is_file() and not path.name.startswith('.') for path in shared.rglob('*')),
                            'the Host stored no compiled Module', timeout=60)
        except AssertionError as error:
            print(f'warning: {error}', flush=True)
