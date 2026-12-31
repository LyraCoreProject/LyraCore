import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
CHECK = ROOT / 'scripts/check'
STAGES = ['fmt', 'scans', 'clippy', 'module-tests', 'packages', 'tools']


def check(*args, cwd=ROOT, env=None):
    return subprocess.run([str(Path(cwd) / 'scripts/check'), *args], capture_output=True, text=True,
                          env={**os.environ, **(env or {})})


class Stages(unittest.TestCase):
    def test_the_list_names_every_stage(self):
        self.assertEqual(check('--list').stdout.split(), STAGES)

    def test_one_job_of_the_rust_workflow_runs_each_stage(self):
        workflow = (ROOT / '.github/workflows/rust.yml').read_text()
        matrix = workflow.split('stage: [', 1)[1].split(']', 1)[0].split(', ')
        # The Release workflow shares this one.
        self.assertIn('uses: ./.github/actions/check-packages\n', workflow)
        action = (ROOT / '.github/actions/check-packages/action.yml').read_text()
        runs = [line.split('scripts/check ', 1)[1] for line in (workflow + action).splitlines()
                if 'run: scripts/check ' in line]
        named = [stage for run in runs if '$' not in run for stage in run.split()]
        self.assertEqual(sorted(matrix + named), sorted(STAGES))
        self.assertIn('${{ matrix.stage }}', runs)

    def test_the_rust_workflow_runs_cargo_only_through_the_script(self):
        workflow = (ROOT / '.github/workflows/rust.yml').read_text()
        self.assertNotIn('cargo ', workflow)

    def test_a_dry_run_prints_the_commands_and_runs_none(self):
        result = check('--dry-run', 'clippy')
        self.assertEqual(result.returncode, 0)
        self.assertEqual([line.split()[:2] for line in result.stdout.splitlines()],
                         [['cargo', 'clippy'], ['cargo', 'check']])

    def test_an_unknown_stage_and_no_stage_are_refused(self):
        self.assertEqual(check('durable').returncode, 2)
        self.assertEqual(check().returncode, 2)
        self.assertEqual(check('--dry-run').returncode, 2)


class Run(unittest.TestCase):
    def setUp(self):
        self.directory = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (self.directory / 'scripts').mkdir()
        shutil.copy(CHECK, self.directory / 'scripts/check')
        (self.directory / 'packages').mkdir()
        self.bin = self.directory / 'bin'
        self.bin.mkdir()
        self.seen = self.directory / 'seen'

    def cargo(self, script):
        cargo = self.bin / 'cargo'
        cargo.write_text(f'#!/bin/bash\n{script}\n')
        cargo.chmod(0o755)
        return {'PATH': f'{self.bin}:{os.environ["PATH"]}', 'SEEN': str(self.seen)}

    def official(self, *names):
        official = self.directory / 'official'
        for name in names:
            (official / name / 'src').mkdir(parents=True)
        return str(official)

    def test_a_failed_command_stops_the_stage_and_is_named(self):
        env = self.cargo('echo "$*" >> "$SEEN"; [[ $1 != check ]]')
        result = check('clippy', 'module-tests', cwd=self.directory, env=env)
        self.assertEqual(result.returncode, 1)
        self.assertIn('FAILED', result.stderr)
        self.assertIn('cargo check --target wasm32-unknown-unknown', result.stderr)
        self.assertEqual(len(self.seen.read_text().splitlines()), 2)

    def test_packages_are_linked_for_the_stage_and_unlinked_after_it(self):
        env = self.cargo('ls packages >> "$SEEN"')
        env['LYRACORE_OFFICIAL_PACKAGES'] = self.official('dungeons', 'playerbots')
        result = check('packages', cwd=self.directory, env=env)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.seen.read_text().split(), ['dungeons', 'playerbots'] * 3)
        self.assertEqual(os.listdir(self.directory / 'packages'), [])

    def test_packages_are_unlinked_after_a_failure(self):
        env = self.cargo('exit 1')
        env['LYRACORE_OFFICIAL_PACKAGES'] = self.official('dungeons')
        self.assertEqual(check('packages', cwd=self.directory, env=env).returncode, 1)
        self.assertEqual(os.listdir(self.directory / 'packages'), [])

    def test_an_installed_package_is_left_as_it_is(self):
        (self.directory / 'packages/dungeons').mkdir()
        env = self.cargo('true')
        env['LYRACORE_OFFICIAL_PACKAGES'] = self.official('dungeons', 'playerbots')
        result = check('packages', cwd=self.directory, env=env)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('packages/dungeons is already installed', result.stdout)
        self.assertEqual(os.listdir(self.directory / 'packages'), ['dungeons'])

    def test_packages_without_a_checkout_is_refused(self):
        result = check('packages', cwd=self.directory, env=self.cargo('true'))
        self.assertEqual(result.returncode, 1)
        self.assertIn('LYRACORE_OFFICIAL_PACKAGES', result.stderr)
        self.assertFalse(self.seen.exists())


if __name__ == '__main__':
    unittest.main()
