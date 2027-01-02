from contextlib import redirect_stdout
import copy
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import release_update
from release_update import RULES, Realm, Refused, Table, differences, restless_columns


def tables(**rows):
    return {name: Table(['id', 'money', 'seen'], list(rows)) for name, rows in rows.items()}


class GitHubRequestsTest(unittest.TestCase):
    def test_only_the_list_of_releases_is_asked_for_with_the_token(self):
        with tempfile.TemporaryDirectory() as directory, redirect_stdout(io.StringIO()):
            work = Path(directory)
            real = work / 'real/curl'
            real.parent.mkdir()
            real.write_text('#!/bin/sh\necho "$@"\ncase $* in *@-*) cat ;; esac\n')
            real.chmod(0o755)
            path = f'{real.parent}:{os.environ["PATH"]}'
            with patch.dict(os.environ, {'GH_TOKEN': 'secret', 'PATH': path}):
                realm = Realm(work / 'check')
                _, listed = realm.run('curl', '-q', '-sSL', release_update.RELEASES)
                _, loaded = realm.run('curl', '-q', release_update.DOWNLOADS)
        self.assertEqual(listed, f'-q --header @- -q -sSL {release_update.RELEASES}\nAuthorization: Bearer secret\n')
        self.assertEqual(loaded, f'-q {release_update.DOWNLOADS}\n')


class StoredRowsTest(unittest.TestCase):
    def test_conversion_may_only_replace_the_module(self):
        with tempfile.TemporaryDirectory() as directory:
            state = Path(directory)
            log = Path('native-data/replicas/1/clog/000.stdb.log')
            original = state / 'backups/update' / log
            original.parent.mkdir(parents=True)
            original.write_bytes(b'stopped')
            converted = state / log
            converted.parent.mkdir(parents=True)

            def change(prefix=b'stopped', table=6, truncates=b'\0'):
                inserted = struct.pack('<BIB64xB32xII', 1, table, 1, 2, 0, 0)
                deleted = struct.pack('<BIB64xB32xII', 1, 6, 1, 0, 0, 0)
                transaction = b'\x20' + inserted + deleted + truncates
                converted.write_bytes(prefix + struct.pack('<QQHI', 0, 0, 1, len(transaction)) + transaction + bytes(4))
                release_update.require_only_module_changed(state)

            change()
            with self.assertRaisesRegex(AssertionError, 'changed the stopped'):
                change(prefix=b'changed')
            with self.assertRaisesRegex(AssertionError, 'st_module insert'):
                change(table=1234)
            with self.assertRaisesRegex(AssertionError, 'truncated'):
                change(truncates=struct.pack('<BI', 1, 1234))

    def test_new_tables_new_columns_and_another_order_are_no_difference(self):
        before = tables(purse=[[1, 10, 0], [2, 20, 0]])
        after = {'purse': Table(['id', 'money', 'seen', 'bank'], [[2, 20, 0, 5], [1, 10, 0, 5]]), 'added': Table(['id'], [[1]])}
        self.assertEqual(differences(before, after, {}), [])

    def test_every_loss_names_its_table(self):
        before = tables(purse=[[1, 10, 0]])
        for after, reason in (
                ({}, 'the table purse is gone'),
                ({'purse': Table(['id', 'money'], [[1, 10]])}, 'purse lost its columns seen'),
                (tables(purse=[]), 'purse had 1 rows and has 0'),
                (tables(purse=[[1, 0, 0]]), 'after [1, 0, 0]'),
                (tables(purse=[[1, 10, 0], [1, 10, 0]]), 'purse had 1 rows and has 2')):
            with self.subTest(reason):
                [found] = differences(before, after, {})
                self.assertIn(reason, found)

    def test_a_column_that_a_restart_changes_is_not_compared_and_the_others_are(self):
        first, second = tables(purse=[[1, 10, 100]], calm=[[1, 1, 1]]), tables(purse=[[1, 10, 200]], calm=[[1, 1, 1]])
        ignored = restless_columns(first, second)
        self.assertEqual(ignored, {'purse': {'seen'}})
        self.assertEqual(differences(second, tables(purse=[[1, 10, 300]], calm=[[1, 1, 1]]), ignored), [])
        self.assertEqual(len(differences(second, tables(purse=[[1, 9, 300]], calm=[[1, 1, 1]]), ignored)), 1)

    def test_a_table_whose_row_count_changes_by_itself_may_not_become_empty(self):
        ten, eleven = tables(purse=[[row, 1, 0] for row in range(10)]), tables(purse=[[row, 1, 0] for row in range(11)])
        ignored = {'purse': set(eleven['purse'].columns)}
        self.assertEqual(differences(eleven, ten, ignored), [])
        self.assertEqual(differences(eleven, tables(purse=[]), ignored), ['purse had 11 rows and is empty'])

    def test_a_column_that_changes_between_any_two_reads_is_left_out(self):
        owned = {name: Table(list(columns), [[1] * len(columns)]) for name, columns in release_update.OWNED.items()}
        started, idle, restarted = (owned | tables(clock=[[1, tick, start]], events=[[1, 1, 1]] * rows)
                                    for tick, start, rows in ((0, 0, 1), (1, 0, 2), (1, 1, 2)))
        output = io.StringIO()
        with redirect_stdout(output):
            ignored = release_update.restlessness(started, idle, restarted)
        self.assertEqual(ignored['clock'], {'money', 'seen'})
        self.assertIn('not compared. Those with rows must keep some: events\n', output.getvalue())

    def test_a_table_that_keeps_nothing_to_compare_never_counts_as_kept_data(self):
        full = {name: Table(list(columns), [[1] * len(columns)]) for name, columns in release_update.OWNED.items()}
        release_update.restlessness(full, full)
        emptied = full | {'game_item_instance': full['game_item_instance']._replace(rows=[])}
        with self.assertRaisesRegex(AssertionError, 'game_item_instance is empty'):
            release_update.restlessness(emptied, emptied)
        richer = full | {'game_character': Table(full['game_character'].columns, [[1, 1, 1, 1, 2]])}
        with self.assertRaisesRegex(AssertionError, 'game_character changes without an update'):
            release_update.restlessness(full, richer)


class ReleaseTest(unittest.TestCase):
    def test_the_record_names_the_first_release_of_a_line(self):
        digest, name = release_update.RECORD.read_text().split()
        self.assertRegex(digest, '^[0-9a-f]{64}$')
        self.assertTrue(release_update.begins_a_line(release_update.version_of(Path(name))))

    def test_only_a_later_release_of_the_line_takes_over_a_realm(self):
        for new in ('0.1.1', '0.1.1-pr.5.2', '0.1.10'):
            release_update.require_move('0.1.0', new)
        for new in ('0.1.0', '0.1.0-rc.1', '0.2.1', '1.1.1', '0.0.1'):
            with self.subTest(new), self.assertRaisesRegex(Refused, 'first-release.sha256'):
                release_update.require_move('0.1.0', new)

    def test_0_2_takes_over_a_realm_of_the_last_0_1_releases(self):
        for old in ('0.1.2', '0.1.3-pr.5.2'):
            release_update.require_move(old, '0.2.0-pr.5.2')
        for old, new in (('0.1.1', '0.2.0'), ('0.1.2', '0.3.0'), ('0.1.2', '1.2.0')):
            with self.subTest(old, new=new), self.assertRaisesRegex(Refused, 'no Realm moves'):
                release_update.require_move(old, new)

    def test_a_prerelease_of_a_first_release_begins_a_line_too(self):
        self.assertTrue(release_update.begins_a_line('0.2.0-pr.5.2'))
        self.assertTrue(release_update.begins_a_line('0.2.0-rc.1'))
        self.assertFalse(release_update.begins_a_line('0.1.1-pr.5.2'))

    def test_an_archive_with_another_name_is_refused(self):
        with self.assertRaises(Refused):
            release_update.version_of(Path('release.tar.gz'))


class CopyTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.folder = Path(directory.name)

    def installed(self, version, rules=b'reads ShardStart.Break at its start'):
        release = self.folder / f'lyracore-{version}-linux-x86_64'
        (release / 'share').mkdir(parents=True)
        (release / 'release.json').write_text(json.dumps({'version': version, 'os': 'linux'}, indent=2))
        (release / RULES).write_bytes(rules)
        return release

    def test_the_version_of_a_failing_copy_comes_before_every_candidate_so_an_update_leaves_the_link(self):
        for version in ('0.1.1', '0.1.1-pr.5.2', '0.1.1-rc.1'):
            with self.subTest(version):
                failing, found, _ = release_update.failing_copy(self.installed(version))
                self.assertEqual(found, '0.1.1-0.fails')
                self.assertEqual(failing.name, 'lyracore-0.1.1-0.fails-linux-x86_64')
                # The launcher reads this file with sed, one field on each line.
                self.assertIn('\n  "version": "0.1.1-0.fails",\n', (failing / 'release.json').read_text())
                shutil.rmtree(failing)

    def test_only_the_failing_copy_reads_the_setting_that_breaks_its_start(self):
        release = self.installed('0.1.1')
        failing, _, digest = release_update.failing_copy(release)
        rules = (failing / RULES).read_bytes()
        self.assertEqual(rules, b'reads ShardStart.Fails at its start')
        self.assertEqual(digest, hashlib.sha256(rules).hexdigest())
        self.assertEqual(json.loads((failing / 'release.json').read_text())['rules_sha256'], digest)
        self.assertEqual((release / RULES).read_bytes(), b'reads ShardStart.Break at its start')
        self.assertIn('"version": "0.1.1"', (release / 'release.json').read_text())

    def test_rules_that_cannot_be_broken_are_refused(self):
        with self.assertRaisesRegex(AssertionError, 'do not read the setting'):
            release_update.failing_copy(self.installed('0.1.1', b'other rules'))

    def test_two_copies_stand_in_for_the_first_release_of_a_line(self):
        earlier, later = '0.3.0-rc.1', '0.3.1'
        release = self.installed('0.3.0-pr.5.2')
        archive = self.folder / f'{release.name}.tar.gz'
        subprocess.run(['tar', '-czf', archive, '-C', self.folder, release.name], check=True)
        work = self.folder / 'work'
        work.mkdir()
        archives = list(release_update.stand_ins(archive, work))
        self.assertEqual([release_update.version_of(copy) for copy in archives], [earlier, later])
        release_update.require_move(earlier, later)
        found = []
        for copy in archives:
            self.assertEqual(copy.with_name(copy.name + '.sha256').read_text(),
                             f'{hashlib.sha256(copy.read_bytes()).hexdigest()}  {copy.name}\n')
            subprocess.run(['tar', '-xzf', copy, '-C', self.folder], check=True)
            unpacked = self.folder / copy.name.removesuffix('.tar.gz')
            manifest = json.loads((unpacked / 'release.json').read_text())
            self.assertEqual(manifest['version'], release_update.version_of(copy))
            found.append((unpacked / RULES).read_bytes())
            self.assertEqual(manifest['rules_sha256'], hashlib.sha256(found[-1]).hexdigest())
        self.assertNotEqual(*found)
        self.assertEqual(sorted(path.name for path in work.iterdir()), sorted(name for copy in archives for name in (copy.name, copy.name + '.sha256')))


def archives(*versions):
    return [Path(f'lyracore-{version}-linux-x86_64.tar.gz') for version in versions]


class MovesTest(unittest.TestCase):
    """What the check does without --from. A tag with `!` is a prerelease on GitHub."""

    def moves(self, candidate, *tags):
        listed = [{'tag_name': tag.removesuffix('!'), 'draft': False, 'prerelease': tag.endswith('!')} for tag in tags]
        listed.append({'tag_name': 'v0.1.99', 'draft': True, 'prerelease': False})
        output = io.StringIO()
        with patch('urllib.request.urlopen', lambda _: io.BytesIO(json.dumps(listed).encode())), \
                patch.object(release_update, 'download', lambda version, _: archives(version)[0]), \
                patch.object(release_update, 'download_first_release', lambda _: release_update.recorded_archive()), \
                patch.object(release_update, 'stand_ins', lambda *_: archives('0.2.0-rc.1', '0.2.1')), \
                redirect_stdout(output):
            moves = release_update.moves_to(archives(candidate)[0], Path('folder'))
        return [release_update.path(*move) for move in moves], output.getvalue()

    def test_0_2_is_reached_from_the_last_published_0_1_release(self):
        moves, output = self.moves('0.2.0-pr.5.2', 'v0.2.0-rc.1!', 'v0.1.10', 'v0.1.2', 'v0.1.11-rc.1!', 'v0.1.1', 'v0.1.0')
        self.assertEqual(moves, ['0.1.10 to 0.2.0-pr.5.2', '0.1.0 to 0.1.10 to 0.2.0-pr.5.2', '0.2.0-rc.1 to 0.2.1'])
        self.assertNotIn('no move', output)

    def test_a_full_release_needs_a_published_0_1_release_that_can_move(self):
        published = 'v0.1.1', 'v0.1.0', 'v0.1.2-rc.1!'
        moves, output = self.moves('0.2.0-rc.1', *published)
        self.assertEqual(moves, ['0.2.0-rc.1 to 0.2.1'])
        self.assertIn('no move from 0.1 to 0.2.0-rc.1 can be checked. The last published release is 0.1.1', output)
        with self.assertRaisesRegex(Refused, 'no move from 0.1 to 0.2.0 can be checked'):
            self.moves('0.2.0', *published)

    def test_a_later_release_is_reached_from_the_first_one_of_its_line(self):
        self.assertEqual(self.moves('0.2.1', 'v0.2.0', 'v0.1.2', 'v0.1.0'),
                         (['0.1.2 to 0.2.1', '0.1.0 to 0.1.2 to 0.2.1', '0.2.0 to 0.2.1'], ''))
        with self.assertRaisesRegex(Refused, 'first-release.sha256'):
            self.moves('0.3.1', 'v0.2.0', 'v0.1.2', 'v0.1.0')


class FakeRealm(Realm):
    """Stands in for the installed `lyracore` and its Realm. `fault` names what the update does wrong."""

    def __init__(self, work, fault=None):
        super().__init__(work)
        self.fault = fault
        self.host, self.running = 1, False
        self.published = 'old'
        self.asked = []
        self.tables = {name: Table([*columns, 'seen'], [[1] * len(columns) + [0]]) for name, columns in release_update.OWNED.items()}

    def install(self, archive):
        release = self.releases / archive.name.removesuffix('.tar.gz')
        (release / 'share').mkdir(parents=True)
        (release / RULES).write_bytes(b'reads ShardStart.Break at its start')
        (release / 'release.json').write_text(json.dumps({'version': release_update.version_of(archive), 'core_commit': 'c'}))
        self.link_to(release)
        return release

    def link_to(self, release):
        self.binary.parent.mkdir(parents=True, exist_ok=True)
        self.binary.unlink(missing_ok=True)
        self.binary.symlink_to(release / 'bin/lyracore')

    def run(self, program, *arguments, **options):
        data = self.state / 'native-data'
        release = Path(os.path.realpath(program)).parent.parent.name.split('-', 1)[1].removesuffix('-linux-x86_64')
        target = arguments[arguments.index('--version') + 1] if '--version' in arguments else release
        if arguments[0] == 'init':
            data.mkdir(parents=True)
            self.created_by = '0.1' if release.startswith('0.1.') else release
            self.record(release)
        elif arguments[0] in ('start', 'stop'):
            realm_record = self.state / release_update.REALM_RECORD
            later = json.loads(realm_record.read_text())['updated_by'] if realm_record.exists() else release
            if later == '99.0.0' and self.fault != 'opens later data':
                if self.fault == 'writes before it refuses':
                    (data / 'log').write_text('started')
                return 1, f'format 1000000, from LyraCore {later}. This is LyraCore {"" if self.fault == "hides its version" else release}'
            self.running = arguments[0] == 'start'
            self.restart_host()
        elif 'fails' in str(program):
            digest = hashlib.sha256((program.parent.parent / RULES).read_bytes()).hexdigest()
            failed = self.state / 'backups/failed/native-data'
            failed.mkdir(parents=True)
            (failed / 'log').write_text('nothing' if self.fault == 'refuses before the publish' else f'program {digest}')
            if self.fault == 'keeps the failed data':
                (data / 'log').write_text(f'program {digest}')
            if self.fault == 'restores other rows':
                self.lose_a_row()
            if self.fault == 'moves the link':
                self.link_to(program.parent.parent)
            self.restart_host()
            return (0 if self.fault == 'hides the failure' else 1), ''
        elif '--check' in arguments:
            self.asked.append(f'check by {release}')
            if self.fault == 'converts in the check':
                (data / 'log').write_text('new rules')
            return 0, '' if self.fault == 'omits conversion' else 'Put these rules into the database.'
        elif arguments[0] == 'update' and target != self.recorded():
            self.asked.append(f'{target} by {release}')
            (self.state / 'backups/previous').mkdir(parents=True, exist_ok=True)
            self.record(target)
            self.restart_host()
            self.published = 'old' if self.fault == 'publishes nothing' else target
            if self.fault == 'loses a row':
                self.lose_a_row()
        elif arguments[0] == 'update' and self.fault == 'restarts a Realm that is up to date':
            self.restart_host()
        return 0, ''

    def recorded(self):
        return json.loads((self.state / 'project.json').read_text())['release']

    def record(self, version):
        (self.state / 'project.json').write_text(json.dumps({'release': version, 'core_commit': 'c'}))
        if not version.startswith('0.1.'):
            created_by = version if self.fault == 'forgets the creator' else self.created_by
            (self.state / release_update.REALM_RECORD).write_text(
                json.dumps({'format': 1, 'created_by': created_by, 'updated_by': version}))

    def start(self):
        self.lyracore('start')

    def restart_host(self):
        self.host += 1
        self.tables = {name: Table(table.columns, [[*row[:-1], self.host] for row in table.rows]) for name, table in self.tables.items()}

    def lose_a_row(self):
        self.tables = self.tables | {'game_item_instance': Table(self.tables['game_item_instance'].columns, [])}

    def rows(self, query, database=None):
        return [['c']] if 'st_module' not in query else [[self.published]]

    def host_pid(self):
        return self.host if self.running else None

    def require_runs(self, release):
        assert release.name == f'lyracore-{self.recorded()}-linux-x86_64'

    def call(self, *_, **options):
        pass

    ensure_home_map = play = sql = call

    def request(self, path):
        tables = [{'source_name': 'more', 'indexes': [], 'constraints': [], 'sequences': []}] if self.fault == 'has another schema' else []
        sections = {'Types': [], 'Typespace': {'types': []}, 'Tables': tables, 'Schedules': [], 'Outboxes': [],
                    'Reducers': [], 'ExplicitNames': {'entries': []}}
        return json.dumps({'sections': [{name: value} for name, value in sections.items()]}).encode()

    def session_key(self):
        return b''

    def connect(self, *_, **options):
        answers = iter([(0x1ee, b''), (0x3a, b'\x2e')])
        client = unittest.mock.Mock()
        client.read = lambda: next(answers)
        return client


class CheckTest(unittest.TestCase):
    def check(self, fault=None, versions=('0.1.0', '0.1.1')):
        with tempfile.TemporaryDirectory() as directory, \
                patch.object(release_update, 'IDLE_SECONDS', 0), \
                patch.object(release_update, 'interruptions'), \
                patch.object(release_update, 'SCHEMA', Path(directory) / 'schema.json'), \
                patch.object(release_update, 'stored_rows', lambda realm: copy.deepcopy(realm.tables)):
            names = ('Tables', 'Schedules', 'Outboxes', 'Reducers', 'ExplicitNames', 'Types')
            release_update.SCHEMA.write_text('{\n' + ',\n'.join(f'"{name}": [\n\n]' for name in names) + '\n}\n')
            realm = FakeRealm(Path(directory), fault)
            release_update.check(realm, *archives(*versions))
            return realm.asked

    def test_a_good_update_passes(self):
        self.assertEqual(self.check(), ['0.1.1 by 0.1.1'])

    def test_the_old_release_hands_a_realm_of_0_1_over_to_0_2(self):
        move = ['check by 0.2.0', '0.2.0 by 0.1.2']
        self.assertEqual(self.check(versions=('0.1.2', '0.2.0')), move)
        self.assertEqual(self.check(versions=('0.1.2', '0.2.0', '0.1.0')), ['0.1.2 by 0.1.2', *move])

    def test_the_plan_must_name_conversion(self):
        with self.assertRaisesRegex(AssertionError, 'plan omits conversion'):
            self.check('omits conversion', ('0.1.2', '0.2.0'))

    def test_a_check_that_changes_the_data_fails(self):
        with self.assertRaisesRegex(AssertionError, 'changed the data'):
            self.check('converts in the check', ('0.1.2', '0.2.0'))

    def test_0_2_says_who_made_the_realm_and_refuses_the_data_of_a_later_release(self):
        self.check(versions=('0.2.0-rc.1', '0.2.1'))
        for versions in (('0.1.2', '0.2.0'), ('0.2.0-rc.1', '0.2.1')):
            for fault, reason in (
                    ('forgets the creator', 'the Realm Record is'),
                    ('opens later data', 'runs on the data of a later Release'),
                    ('hides its version', f'does not name LyraCore {versions[1]}'),
                    ('writes before it refuses', 'the refusal changed the data')):
                with self.subTest(fault, versions=versions), self.assertRaisesRegex(AssertionError, reason):
                    self.check(fault, versions)

    def test_a_0_1_release_with_another_schema_than_the_record_fails(self):
        with self.assertRaisesRegex(AssertionError, 'not the schema of the old Release'):
            self.check('has another schema', ('0.1.2', '0.2.0'))
        self.check('has another schema')

    def test_each_fault_of_an_update_fails_the_check(self):
        for fault, reason in (
                ('hides the failure', 'reported success'),
                ('refuses before the publish', 'before its publish'),
                ('keeps the failed data', 'still in use'),
                ('moves the link', 'moved the `lyracore` link'),
                ('restores other rows', 'The failed update changed stored rows'),
                ('publishes nothing', 'did not publish'),
                ('loses a row', 'The update changed stored rows'),
                ('restarts a Realm that is up to date', 'restarted the Host')):
            with self.subTest(fault), self.assertRaisesRegex(AssertionError, reason):
                self.check(fault)


if __name__ == '__main__':
    unittest.main()
