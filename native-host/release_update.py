"""Checks that `lyracore update` moves a Realm that an earlier Release made to a later one of its line, or
from 0.1 to 0.2.

Without --from it finds the moves to check. For each one it installs both archives in a home folder of its own
and plays through their real `lyracore`: an update that fails after its publish, then one that succeeds, then
one with nothing to do. docs/releasing.md says when it runs.
"""

import argparse
from collections import Counter, namedtuple
import difflib
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shlex
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time
import traceback
import urllib.request

from headless import Logon, cast, creates, spell_id
from host import ROOT, Host, free_port

RECORD = ROOT / 'packaging/first-release.sha256'
DOWNLOADS = 'https://github.com/LyraCoreProject/LyraCore/releases/download'
RELEASES = 'https://api.github.com/repos/LyraCoreProject/LyraCore/releases?per_page=100'
PLATFORM = 'linux-x86_64'
WORLD_PORT, LOGON_PORT = 8085, 3724
ACCOUNT, CHARACTER = 'UPDATECHECK', 'Updated'
# An Item of the scenario fixtures.
JERKY = 5090052
# The number that a Package gives its spell. It must be the same in each Release.
PACKAGE_SPELL = 6_000_001
COMMAND_SECONDS = 900
LOG_LINES = 60
# Longer than the minute between two firings of the honor, Instance and Game Event timers.
IDLE_SECONDS = 65
RULES = 'share/rules.so'
SCHEMA = ROOT / 'module/tests/schema-0.1.json'
# In the data of the Host since 0.2. docs/danger-zones.md#the-realm-record has its rules.
REALM_RECORD = 'native-data/realm.json'
# The Shard Start fails if the setting has a value that is not a number. Only the rules of the update that
# must fail read the second one.
BREAK, FAIL = b'ShardStart.Break', b'ShardStart.Fails'
# The first Release of 0.1 whose Realm goes to 0.2, as `FIRST_CONVERTED` in the CLI.
FIRST_CONVERTED = (0, 1, 2)
# These must hold rows, and a restart must not change these columns, or the check would prove nothing.
OWNED = {'game_account': ('id', 'username', 'salt', 'verifier'),
         'game_character': ('guid', 'account_id', 'name', 'level', 'money'),
         'game_item_instance': ('guid', 'owner_guid', 'entry', 'slot', 'stack_count'),
         'game_player_spell': ('character_guid', 'spell_id')}
# The repair after a publish counts its own changes here.
WRITTEN_BY_THE_UPDATE = {'game_import_meta': {'row_count'}}

# GitHub counts the anonymous requests of all runners behind one address together. This asks for the list of
# Releases with the token of the run, and passes each other request on as it is.
CURL = """#!/bin/sh
for url; do :; done
case $url in
    https://api.github.com/*)
        printf 'Authorization: Bearer %s\\n' "$GH_TOKEN" | {curl} -q --header @- "$@" ;;
    *) exec {curl} "$@" ;;
esac
"""

Table = namedtuple('Table', 'columns rows')


class Refused(Exception):
    pass


def version_of(archive):
    match = re.fullmatch(rf'lyracore-(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)-{PLATFORM}\.tar\.gz', archive.name)
    if not match:
        raise Refused(f'{archive.name} is not named lyracore-VERSION-{PLATFORM}.tar.gz')
    return match[1]


def numbers(version):
    return tuple(int(number) for number in version.split('-')[0].split('.'))


def begins_a_line(version):
    return numbers(version)[2] == 0


def converts(old, new):
    """Whether the update gives the database the rules of the next line."""
    return numbers(new)[:2] == (0, 2) and FIRST_CONVERTED <= numbers(old) < (0, 2, 0)


def require_move(old, new):
    same_line = numbers(new)[:2] == numbers(old)[:2] and numbers(new) > numbers(old)
    if not same_line and not converts(old, new):
        raise Refused(f'no Realm moves from LyraCore {old} to {new}. '
                      f'{RECORD.relative_to(ROOT)} names the first Release of the line.')


def package_spell():
    """The artifact of a Package with one spell, which heals the caster by 1."""
    def claim(table, key, **fields):
        return dict(table=table, key=dict(spell_id=PACKAGE_SPELL, **key), operation='insert',
                    fields={name: dict(type=kind, value=value) for kind, columns in fields.items()
                            for name, value in columns.items()})

    spell = claim('game_spell', {}, string=dict(name='Update Check'), bool=dict(is_negative=False), u16=dict(aura_interrupt=0),
                  u8=dict(power_type=0, school_mask=2, dispel_type=0, mechanic=0, max_stacks=0, spell_level=1, max_level=0),
                  u32=dict(cost=0, cast_time_ms=0, gcd_ms=0, cooldown_ms=0, range_yd=0, duration_ms=0, attributes=0))
    effect = claim('game_spell_effect', dict(effect_index=0), f32=dict(per_level=0.0, radius_yd=0.0),
                   i32=dict(base_points=1, die_sides=0, p0=0, p1=0), u32=dict(period_ms=0, trigger_spell=0, script_id=0),
                   u8=dict(kind=2, target=0, chain_targets=0, effect_mechanic=0, p0_kind=255))
    return json.dumps(dict(version=1, package='lyracore.update-check', source_hash='0' * 64, claims=[spell, effect]))


def recorded_archive():
    return Path(RECORD.read_text().split()[1])


def published(line):
    """The full releases of a line on GitHub, the first one first. `lyracore update` offers the same ones."""
    request = urllib.request.Request(RELEASES)
    # Without a token GitHub counts all runners behind one address together.
    if token := os.environ.get('GH_TOKEN'):
        request.add_header('Authorization', f'Bearer {token}')
    with urllib.request.urlopen(request) as answer:
        releases = json.load(answer)
    found = [re.fullmatch(r'v(\d+\.\d+\.\d+)', release['tag_name'])
             for release in releases if not release['draft'] and not release['prerelease']]
    return sorted((tag[1] for tag in found if tag and numbers(tag[1])[:2] == line), key=numbers)


def download(version, folder):
    """The installer compares the archive with the digest beside it."""
    name = f'lyracore-{version}-{PLATFORM}.tar.gz'
    for file in (name, f'{name}.sha256'):
        url = f'{DOWNLOADS}/v{version}/{file}'
        print(f'Downloading {url}', flush=True)
        urllib.request.urlretrieve(url, folder / file)
    return folder / name


def download_first_release(folder):
    archive = download(version_of(recorded_archive()), folder)
    shutil.copy(RECORD, archive.with_name(archive.name + '.sha256'))
    return archive


def moves_to(candidate, folder):
    """The moves to check before `candidate` ships: the archives of the old Release and of the new one, and
    perhaps that of a still earlier Release that makes the Realm."""
    version = version_of(candidate)
    if not begins_a_line(version):
        require_move(version_of(recorded_archive()), version)
    moves = []
    if numbers(version)[:2] == (0, 2):
        first, *_, last = published((0, 1))
        if converts(last, version):
            first, last = download(first, folder), download(last, folder)
            moves += [(last, candidate, None), (last, candidate, first)]
        else:
            gap = (f'no move from 0.1 to {version} can be checked. The last published release is {last}, and a '
                   f'Realm moves only from {".".join(map(str, FIRST_CONVERTED))} on.')
            if '-' not in version:
                raise Refused(gap)
            print(f'{"::warning::" if os.environ.get("GITHUB_ACTIONS") else "Warning: "}{gap}', flush=True)
    if begins_a_line(version):
        print(f'LyraCore {version} begins a line, so two copies of it are checked.', flush=True)
        moves.append((*stand_ins(candidate, folder), None))
    else:
        moves.append((download_first_release(folder), candidate, None))
    return moves


class Realm(Host):
    """The Realm of a project folder. The installed `lyracore` starts and stops its Host."""

    def __init__(self, work):
        self.home = work / 'home'
        self.releases = self.home / '.local/share/lyracore/releases'
        super().__init__(self.home / '.local/bin/lyracore')
        self.folder = work / 'realm'
        self.state = self.folder / '.lyracore'
        self.database = 'lyracore'
        self.http_port, self.world_port, self.logon_port = free_port(), WORLD_PORT, LOGON_PORT
        self.password = secrets.token_hex(6)
        self.home.mkdir(parents=True)
        self.tools = work / 'tools'
        self.tools.mkdir()
        if os.environ.get('GH_TOKEN'):
            curl = self.tools / 'curl'
            curl.write_text(CURL.format(curl=shlex.quote(shutil.which('curl'))))
            curl.chmod(0o755)

    def run(self, *command, **options):
        """Runs a command as the Operator and returns its exit code and output, which it also prints."""
        env = {name: value for name, value in os.environ.items()
               if not name.startswith(('LYRACORE_', 'SPACETIME', 'XDG_'))}
        env |= {'HOME': str(self.home), 'PATH': f'{self.binary.parent}:{self.tools}:{env["PATH"]}'} | options.pop('env', {})
        options.setdefault('stdin', subprocess.DEVNULL)
        print(f'$ {shlex.join(map(str, command))}', flush=True)
        # A file, because the Host could keep a pipe open after the command ends.
        with tempfile.TemporaryFile('w+') as output:
            code = subprocess.run([*map(str, command)], env=env, stdout=output, stderr=subprocess.STDOUT,
                                  timeout=COMMAND_SECONDS, **options).returncode
            output.seek(0)
            text = output.read()
        print(text, end='', flush=True)
        return code, text

    def lyracore(self, *arguments, release=None, **options):
        """Runs the `lyracore` of `release`, or else the one that the link names."""
        program = release / 'bin/lyracore' if release else self.binary
        code, text = self.run(program, *arguments, cwd=self.folder, **options)
        assert code == 0, f'`lyracore {" ".join(arguments)}` ended with {code}'
        return text

    def install(self, archive):
        version = version_of(archive)
        code, _ = self.run('sh', ROOT / 'install.sh', '--release', '--version', version,
                           env={'LYRACORE_DOWNLOAD_URL': archive.resolve().parent.as_uri()})
        assert code == 0, f'LyraCore {version} was not installed'
        return self.releases / f'lyracore-{version}-{PLATFORM}'

    def create(self):
        code, _ = self.run(self.binary, 'init', self.folder, '--http-port', self.http_port)
        assert code == 0, 'the project folder was not made'

    def start(self):
        self.lyracore('start')
        self.token = (self.state / 'native-owner-token').read_text().strip()

    def stop(self):
        self.lyracore('stop')

    def host_pid(self):
        """The Host that `lyracore` recorded, or None when it does not run."""
        try:
            record = json.loads((self.state / 'state.json').read_text())['spacetime']
            running = record and Path(os.readlink(f'/proc/{record["pid"]}/exe')).is_relative_to(self.releases.resolve())
        except OSError:
            return None
        return record['pid'] if running else None

    def require_runs(self, release):
        """The Host of `release` runs, and the folder names that Release."""
        pid = self.host_pid()
        assert pid, 'the Realm does not run'
        host = Path(os.readlink(f'/proc/{pid}/exe'))
        assert host.is_relative_to(release.resolve()), f'{host} runs, not the Host of {release.name}'
        manifest = json.loads((release / 'release.json').read_text())
        project = json.loads((self.state / 'project.json').read_text())
        assert [project[key] for key in ('release', 'core_commit')] == [manifest[key] for key in ('version', 'core_commit')], project
        self.lyracore('status')

    def module_hash(self):
        return self.rows('SELECT program_hash FROM st_module')

    def session_key(self):
        logon = Logon(self.logon_port)
        try:
            assert logon.challenge(ACCOUNT) == 0, 'the login server does not know the Account'
            status, key = logon.prove(self.password)
        finally:
            logon.close()
        assert status == 0, f'the login server refused the password with {status}'
        return key

    def play(self, guid, items=(), visit=lambda: None):
        """Logs in with the Account's password, enters the world and leaves it again."""
        client = self.log_in(guid, key=self.session_key())
        missing = set(items) - set(creates(client.entered))
        assert not missing, f'the Character entered the world without its Items {missing}'
        visit()
        client.collect()
        client.send(0x12e, cast(PACKAGE_SPELL))
        self.wait_until(lambda: any(opcode == 0x132 and spell_id(body) == PACKAGE_SPELL for opcode, body in client.collect()),
                        'the Character cannot cast its spell from a Package')
        client.close()
        self.clients.clear()
        self.await_empty('game_native_player')

    def settled_rows(self):
        """The stored rows just after a start, which is when the check reads them after an update too."""
        self.stop()
        self.start()
        return stored_rows(self)

    def end(self):
        """Stops the Host whatever state the folder is in."""
        if self.host_pid():
            self.run(self.binary, 'stop', cwd=self.folder)
        if pid := self.host_pid():
            os.kill(pid, signal.SIGKILL)

    def print_logs(self):
        for log in sorted((self.state / 'logs').glob('*.log')):
            print(f'--- the end of {log.name}')
            print('\n'.join(log.read_text(errors='replace').splitlines()[-LOG_LINES:]), flush=True)


def stored_rows(realm):
    """The durable tables by name. A timer has no rows here, because each start may arm it again."""
    tables = {}
    for [name] in realm.rows('SELECT table_name FROM st_table'):
        if name.startswith(('st_', 'volatile_')):
            continue
        [result] = realm.sql(f'SELECT * FROM {name}')
        columns = [element['name']['some'] for element in result['schema']['elements']]
        tables[name] = Table(columns, [] if 'scheduled_at' in columns else result['rows'])
    return tables


def projected(table, columns):
    """How often each row occurs, cut down to `columns`."""
    places = [table.columns.index(column) for column in columns]
    return Counter(json.dumps([row[place] for place in places]) for row in table.rows)


def restless_columns(first, second):
    """The columns that a restart changes without an update, by table."""
    restless = {name: {column for column in table.columns if projected(table, [column]) != projected(second[name], [column])}
                for name, table in first.items()}
    return {name: columns for name, columns in restless.items() if columns}


def differences(before, after, ignored):
    """What `after` no longer holds of `before`, one text for each table. New tables and columns are allowed."""
    found = []
    for name, table in before.items():
        if name not in after:
            found.append(f'the table {name} is gone')
            continue
        lost = [column for column in table.columns if column not in after[name].columns]
        if lost:
            found.append(f'{name} lost its columns {", ".join(lost)}')
            continue
        columns = [column for column in table.columns if column not in ignored.get(name, ())]
        if not columns:
            if table.rows and not after[name].rows:
                found.append(f'{name} had {len(table.rows)} rows and is empty')
            continue
        old, new = projected(table, columns), projected(after[name], columns)
        if old != new:
            examples = [f'\n    {word} {row}' for word, rows in (('before', old - new), ('after', new - old)) for row in list(rows)[:3]]
            found.append(f'{name} had {len(table.rows)} rows and has {len(after[name].rows)}. '
                         f'Columns {", ".join(columns)}:{"".join(examples)}')
    return found


def require_same(before, after, ignored, what):
    found = differences(before, after, ignored)
    assert not found, f'{what} changed stored rows:\n  ' + '\n  '.join(found)
    print(f'{what} kept {sum(len(table.rows) for table in before.values())} rows in {len(before)} tables.', flush=True)


def restlessness(*reads):
    """The columns that change between two reads without an update, which the comparisons leave out.
    Refuses a Realm on which the comparisons would prove nothing."""
    ignored = {}
    for first, second in zip(reads, reads[1:]):
        for name, columns in restless_columns(first, second).items():
            ignored.setdefault(name, set()).update(columns)
    last = reads[-1]
    for name, columns in OWNED.items():
        assert last[name].rows, f'{name} is empty'
        assert not ignored.get(name, set()) & set(columns), f'{name} changes without an update: {ignored[name]}'
    whole = {name for name, columns in ignored.items() if columns >= set(last[name].columns)}
    print('These columns change without an update, so they are not compared:')
    for name in sorted(ignored.keys() - whole):
        print(f'  {name}: {", ".join(sorted(ignored[name]))}')
    print(f'These tables are not compared. Those with rows must keep some: {", ".join(sorted(whole)) or "none"}', flush=True)
    return {name: ignored.get(name, set()) | WRITTEN_BY_THE_UPDATE.get(name, set())
            for name in ignored.keys() | WRITTEN_BY_THE_UPDATE.keys()}


def failing_copy(release):
    """A copy of an installed Release whose publish stores its rules and then fails, because their Shard Start
    fails. Returns it with its version and the SHA-256 of those rules.

    An update moves the `lyracore` link to a later version than the link names. This one comes before
    every other prerelease of the same version, so the link stays when the check deletes the copy."""
    assert BREAK in (release / RULES).read_bytes(), 'the rules do not read the setting that breaks their start'
    version = json.loads((release / 'release.json').read_text())['version'].split('-')[0] + '-0.fails'
    copy = release.with_name(f'lyracore-{version}-{PLATFORM}')
    shutil.copytree(release, copy, copy_function=os.link)
    write_manifest(copy, version=version)
    return copy, version, change_rules(copy, lambda rules: rules.replace(BREAK, FAIL))


def write_manifest(release, **changes):
    """The files can be shared with another copy, so this replaces them and never writes into one."""
    file = release / 'release.json'
    manifest = json.loads(file.read_text()) | changes
    file.unlink()
    file.write_text(json.dumps(manifest, indent=2) + '\n')


def change_rules(release, change):
    """Returns the SHA-256 of the new rules. The Release records it, or `lyracore` takes it for damaged."""
    file = release / RULES
    rules = change(file.read_bytes())
    file.unlink()
    file.write_bytes(rules)
    digest = hashlib.sha256(rules).hexdigest()
    write_manifest(release, rules_sha256=digest)
    return digest


def stand_ins(archive, folder):
    """The first Release of a line has no earlier one in its line. Two copies of it stand in, a release candidate
    and a later release, so that the line's own update is checked before it ships. Both have rules of their own."""
    major, minor, _ = numbers(version_of(archive))
    source = folder / 'candidate'
    source.mkdir()
    subprocess.run(['tar', '-xzf', archive, '-C', source, '--strip-components=1'], check=True)
    for mark, version in enumerate((f'{major}.{minor}.0-rc.1', f'{major}.{minor}.1')):
        name = f'lyracore-{version}-{PLATFORM}'
        write_manifest(source, version=version)
        # The loader reads nothing behind the last section of a library.
        change_rules(source, lambda rules: rules + bytes([mark]))
        copy = folder / f'{name}.tar.gz'
        source = source.rename(folder / name)
        subprocess.run(['tar', '--use-compress-program', 'gzip -1', '-cf', copy, '-C', folder, name], check=True)
        with copy.open('rb') as file:
            digest = hashlib.file_digest(file, 'sha256').hexdigest()
        copy.with_name(copy.name + '.sha256').write_text(f'{digest}  {copy.name}\n')
        yield copy
    shutil.rmtree(source)


def holds(data, digest):
    """Whether a file of a Host's data names the rules with this SHA-256."""
    return any(digest.encode() in path.read_bytes() for path in data.rglob('*') if path.is_file())


def require_recorded_release(realm, created_by, version):
    record = json.loads((realm.state / REALM_RECORD).read_text())
    expected = {'format': record['format'], 'created_by': created_by, 'updated_by': version}
    assert record == expected, f'the Realm Record is {record}, not {expected}'


def refuse_later_data(realm, version):
    """No Release can read the data of every later one. It must refuse that data and change nothing."""
    record = realm.state / REALM_RECORD
    ours = record.read_bytes()
    record.write_text(json.dumps(json.loads(ours) | {'format': 1_000_000, 'updated_by': '99.0.0'}))
    files = file_digests(record.parent)
    code, said = realm.run(realm.binary, 'start', cwd=realm.folder)
    assert code != 0 and not realm.host_pid(), 'the Realm runs on the data of a later Release'
    for name in ('99.0.0', version):
        assert f'LyraCore {name}' in said, f'the refusal does not name LyraCore {name}'
    assert file_digests(record.parent) == files, 'the refusal changed the data'
    record.write_bytes(ours)


def file_digests(folder):
    return {str(path.relative_to(folder)): hashlib.sha256(path.read_bytes()).hexdigest()
            for path in folder.rglob('*') if path.is_file()}


def require_only_module_changed(state):
    """The stopped Shard and its conversion have the same history up to one change of st_module."""
    def history(root):
        replicas = root / 'native-data/replicas'
        [log] = replicas.glob('*/clog/*.stdb.log')
        return log.read_bytes(), file_digests(log.parent.parent / 'snapshots')

    # The update renames this copy to previous only after the new Release starts.
    old, snapshots = history(state / 'backups/update')
    new, converted = history(state)
    assert snapshots == converted, 'conversion changed a snapshot'
    assert new.startswith(old), 'conversion changed the stopped Shard log'
    change = new[len(old):]
    # SpacetimeDB 2.14 Commit, Txdata with mutations only, then one insert and one delete.
    header = struct.Struct('<QQHI')
    _, _, count, size = header.unpack_from(change)
    assert count == 1 and len(change) == header.size + size + 4, 'expected one conversion transaction'
    assert change[header.size] == 0x20, 'expected only mutations in the conversion'
    at = header.size + 1
    module = struct.Struct('<BIB64xB32xI')
    for operation, kind in [('insert', 2), ('delete', 0)]:
        # StModuleRow has two identities, kind, hash, program bytes and a version string.
        tables, table, rows, found, length = module.unpack_from(change, at)
        assert (tables, table, rows, found) == (1, 6, 1, kind), f'expected only a st_module {operation}, got table {table}'
        at += module.size + length
        at += 4 + struct.unpack_from('<I', change, at)[0]
    assert change[at:-4] == b'\0', 'conversion truncated a table or wrote more rows'
    print('Before the first start only st_module changed. Every stored row, including timers, is intact.', flush=True)


KILL_AFTER = {
    'stop': 'the Realm stopped.',
    'trial': 'lyracore: takes the new rules',
    'copy': "Converting the Realm's database",
    'conversion': 'lyracore: has the new rules',
    'start': 'Native Realm is ready on',
    'Package apply': 'applied artifacts:',
    'world check': 'content ready',
    'record write': 'The Realm runs LyraCore',
    'cleanup': 'The data from before the update is in',
}


def enable_script(realm):
    """Exercise Package apply and the world check with one fixture map and no client files."""
    realm.call('complete_world_import', [[0]])
    (realm.state / 'world-import.json').write_text('["full-world",[0]]')
    # The fixture spell has no Datascript on disk. Its stamp would request a full client import.
    realm.sql("DELETE FROM game_package_import WHERE family = 'spell'")
    package = realm.folder / 'packages/test/data/.generated'
    package.mkdir(parents=True)
    script = dict(script_id=100001, name='test.login', event='on_login', priority=0, enabled=True, source='return')
    (package / 'script.json').write_text(json.dumps(dict(kind='script', version=1, package='test',
                                                        source_hash='0' * 64, scripts=[script])))


def interruptions(realm, old, new, ignored, guid, items, steps):
    began = time.monotonic()
    library = realm.home / 'kill-update.so'
    subprocess.run(['cc', '-shared', '-fPIC', Path(__file__).with_name('tests') / 'release_update.c',
                    '-o', library, '-ldl'], check=True)
    version = json.loads((new / 'release.json').read_text())['version']
    command = [realm.binary, 'update', '--version', version, '--yes']
    saved = realm.folder.rename(realm.folder.with_name('stopped'))
    for name in steps:
        marker = KILL_AFTER[name]
        step(f'Kill the update after {name}')
        shutil.copytree(saved, realm.folder)
        realm.start()
        script = name in ('Package apply', 'world check')
        if script:
            enable_script(realm)
        before = stored_rows(realm)
        code, text = realm.run(*command, cwd=realm.folder, start_new_session=True,
                               env={'LD_PRELOAD': str(library), 'KILL_UPDATE_AFTER': marker})
        assert code == -signal.SIGKILL and marker in text, f'update did not die at {name}'
        # The Native Host and its watchdog have their own process group.
        if pid := realm.host_pid():
            assert os.getpgid(pid) == pid
            os.killpg(pid, signal.SIGKILL)
            realm.wait_until(lambda: not realm.host_pid(), 'the Host survived the kill')
        journal = realm.state / 'update.json'
        assert journal.exists() == (name not in ('stop', 'trial', 'cleanup')), f'unexpected journal after {name}'
        if name == 'conversion':
            assert json.loads(journal.read_text())['converts'], 'the updater already passed the conversion'
            require_only_module_changed(realm.state)
            require_recorded_release(realm, '0.1', version)

        code, text = realm.run(*command, cwd=realm.folder)
        if code == 0:
            assert re.search(rf'runs LyraCore {re.escape(version)}[ ,]', text), 'the update did not say which Release runs'
            require_recorded_release(realm, '0.1', version)
            assert (realm.state / 'backups/previous/native-data').is_dir(), 'the update lost the copy'
            release = new
        else:
            previous = json.loads((old / 'release.json').read_text())['version']
            assert f'back at LyraCore {previous},' in text, 'the second update did not finish'
            release = old
        assert not journal.exists(), 'the update is unfinished'
        if not realm.host_pid():
            realm.start()
        realm.require_runs(release)
        after = stored_rows(realm)
        if script and release == new:
            for table, key, expected in [('game_script', 'script_id', 100001), ('game_package_import', 'id', 'script/test')]:
                rows = after[table].rows
                [added] = [row for row in rows if row[after[table].columns.index(key)] == expected]
                rows.remove(added)
        require_same(before, after, ignored, f'Recovery after {name}')
        realm.play(guid, items)
        realm.stop()
        print(f'After {name} the Realm runs {release.name}.', flush=True)
        shutil.rmtree(realm.folder)
    saved.rename(realm.folder)
    print(f'Interruption checks took {time.monotonic() - began:.1f} s.', flush=True)


def require_recorded(schema):
    """The tests of the rules compare their tables with the record, so it must show the last 0.1 release."""
    found = subprocess.run([sys.executable, '-B', ROOT / 'scripts/record-schema.py'], input=schema, stdout=subprocess.PIPE, check=True).stdout
    changed = list(difflib.unified_diff(SCHEMA.read_text().splitlines(), found.decode().splitlines(),
                                        'the record', 'the old Release', n=0, lineterm=''))
    assert not changed, f'{SCHEMA} is not the schema of the old Release. Write it again with scripts/record-schema.py:\n' + '\n'.join(changed)


def step(text):
    print(f'\n== {text}', flush=True)


def path(old, new, made_by=None):
    return ' to '.join(version_of(archive) for archive in (made_by, old, new) if archive)


def check(realm, old_archive, new_archive, made_by=None):
    """`made_by` is a still earlier Release that makes the Realm, which then moves to the old one first."""
    step(f'A Realm of LyraCore {version_of(made_by or old_archive)}')
    old = realm.install(made_by or old_archive)
    realm.create()
    realm.start()
    with tempfile.TemporaryFile() as password:
        password.write(realm.password.encode() + b'\n')
        password.seek(0)
        realm.lyracore('account', 'create', ACCOUNT, '--password-stdin', stdin=password)
    realm.call('debug_seed_scenario_fixtures')
    realm.ensure_home_map()
    client = realm.connect(ACCOUNT, key=realm.session_key())
    assert client.read()[0] == 0x1ee
    client.send(0x36, CHARACTER.encode() + bytes([0, 1, 1, 0, 0, 0, 0, 0, 0, 0]))
    assert client.read() == (0x3a, b'\x2e'), 'the Character was not created'
    client.close()
    [[guid]] = realm.rows(f"SELECT guid FROM game_character WHERE name = '{CHARACTER}'")

    realm.call('apply_package_deltas', ['spell', package_spell()])

    def earn():
        realm.call('debug_grant_item', [guid, JERKY, 6])
        realm.call('debug_set_money', [guid, 12345])
        realm.call('debug_learn_spell', [guid, PACKAGE_SPELL])
    realm.play(guid, visit=earn)
    items = {item for [item] in realm.rows(f'SELECT guid FROM game_item_instance WHERE owner_guid = {guid}')}
    realm.sql("INSERT INTO game_package_config (id,package_name,key,value) "
              f"VALUES (0,'debug','{FAIL.decode()}','yes')")
    if made_by:
        step(f'It moves to LyraCore {version_of(old_archive)} first')
        old = realm.install(old_archive)
        realm.lyracore('update', '--version', version_of(old_archive))
        realm.require_runs(old)
        realm.play(guid, items)
    if converts(version_of(old_archive), version_of(new_archive)):
        require_recorded(realm.request(f'/v1/database/{realm.database}/schema?version=10'))
    old_module = realm.module_hash()

    step(f'LyraCore {version_of(new_archive)} is installed beside it')
    new = realm.install(new_archive)
    started = realm.settled_rows()
    print(f'Leaving the Realm idle for {IDLE_SECONDS} s, to see what its timers change.', flush=True)
    time.sleep(IDLE_SECONDS)
    idle, before = stored_rows(realm), realm.settled_rows()
    ignored = restlessness(started, idle, before)
    realm.require_runs(old)

    step('An update that fails after its publish')
    failing, version, digest = failing_copy(new)
    link = os.readlink(realm.binary)
    code, _ = realm.run(failing / 'bin/lyracore', 'update', '--version', version, cwd=realm.folder)
    assert code != 0, 'the update reported success although its publish failed'
    failed = realm.state / 'backups/failed/native-data'
    assert failed.is_dir() and holds(failed, digest), 'the update failed before its publish, or did not keep the data that it left'
    assert not holds(realm.state / 'native-data', digest), 'the data of the failed update is still in use'
    assert os.readlink(realm.binary) == link, 'the failed update moved the `lyracore` link'
    shutil.rmtree(failing)
    realm.require_runs(old)
    assert realm.module_hash() == old_module, 'the Realm runs another Module than before'
    after = stored_rows(realm)
    assert {name: table.columns for name, table in after.items()} == {name: table.columns for name, table in before.items()}, 'the tables are not those from before'
    require_same(before, after, ignored, 'The failed update')
    realm.play(guid, items)

    step(f'The update to LyraCore {version_of(new_archive)}')
    before = realm.settled_rows()
    if converts(version_of(old_archive), version_of(new_archive)):
        realm.stop()
        files = file_digests(realm.state / 'native-data')
        plan = realm.lyracore('update', '--check', '--version', version_of(new_archive), release=new)
        assert 'Put these rules into the database' in plan, 'the plan omits conversion'
        assert file_digests(realm.state / 'native-data') == files, '`update --check` changed the data'
        interruptions(realm, old, new, ignored, guid, items, ['conversion'] if made_by else KILL_AFTER)
        realm.start()
        # The Operator still has the old `lyracore`, which hands over to the new one.
        realm.lyracore('update', '--version', version_of(new_archive), '--prerelease', '--yes', release=old)
    else:
        realm.lyracore('update')
    realm.require_runs(new)
    assert realm.module_hash() != old_module, 'the update did not publish the new Module'
    after = stored_rows(realm)
    require_same(before, after, ignored, 'The update')

    step('A second update')
    host, project = realm.host_pid(), (realm.state / 'project.json').read_text()
    backup = (realm.state / 'backups/previous').stat().st_ino
    # Without --version, a later release on GitHub would be installed and used.
    realm.lyracore('update', '--version', version_of(new_archive))
    assert realm.host_pid() == host, 'the second update restarted the Host'
    assert (realm.state / 'project.json').read_text() == project
    assert (realm.state / 'backups/previous').stat().st_ino == backup, 'the second update replaced the backup'
    require_same(after, stored_rows(realm), ignored, 'The second update')
    realm.play(guid, items)
    realm.stop()

    version = version_of(new_archive)
    if numbers(version) >= (0, 2, 0):
        created_by = version_of(made_by or old_archive)
        require_recorded_release(realm, '0.1' if numbers(created_by) < (0, 2, 0) else created_by, version)
        step('The data of a later Release')
        refuse_later_data(realm, version)
        realm.start()
        realm.play(guid, items)
        realm.stop()


def require_free_ports():
    for port in (WORLD_PORT, LOGON_PORT):
        with socket.socket() as probe:
            if probe.connect_ex(('127.0.0.1', port)) == 0:
                raise Refused(f'a program already uses port {port}. If it is a Realm, use another machine or stop it first.')


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('candidate', type=Path, help='the archive of the later Release, with its .sha256 beside it')
    parser.add_argument('--from', dest='earlier', type=Path, metavar='ARCHIVE',
                        help='check only the move from this earlier Release, with its .sha256 beside it (default: find the moves and download their Releases)')
    parser.add_argument('--made-by', type=Path, metavar='ARCHIVE',
                        help='needs --from: the archive of a still earlier Release, which makes the Realm. It moves to that of --from first')
    parser.add_argument('--work', type=Path, default=Path.home() / '.cache/lyracore-scratch/release-update',
                        help='a folder that does not exist yet; a failed check leaves it (default: %(default)s)')
    args = parser.parse_args()
    if args.made_by and not args.earlier:
        parser.error('--made-by needs --from')
    try:
        candidate = version_of(args.candidate)
        if args.earlier:
            require_move(version_of(args.earlier), candidate)
        if args.made_by:
            require_move(version_of(args.made_by), version_of(args.earlier))
        require_free_ports()
        if args.work.exists():
            raise Refused(f'{args.work} exists. Delete it, or give another --work.')
        args.work.mkdir(parents=True)
        work = args.work.resolve()
        if args.earlier:
            moves = [(args.earlier, args.candidate, args.made_by)]
        else:
            moves = moves_to(args.candidate.resolve(), work)
    except Refused as error:
        print(f'release_update: {error}', file=sys.stderr)
        return 2
    for number, move in enumerate(moves, 1):
        folder = work / f'move-{number}'
        realm = Realm(folder)
        try:
            check(realm, *move)
        except Exception as error:
            traceback.print_exc(file=sys.stdout)
            realm.print_logs()
            print(f'\nFAILED: {error}\nThe Realm is in {folder}.')
            return 1
        finally:
            realm.end()
        shutil.rmtree(folder)
    shutil.rmtree(work)
    print('\nPASSED: ' + ', '.join(path(*move) for move in moves))
    return 0


if __name__ == '__main__':
    sys.exit(main())
