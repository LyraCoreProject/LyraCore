import importlib.util
import json
import re
import subprocess
import sys
import unittest
from pathlib import Path
from unittest import mock


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/durable-test-targets.py"
WORKFLOW = ROOT / ".github/workflows/module-durable.yml"


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


selector = load("durable_test_targets", SCRIPT)
refresher = load("durable_test_seconds", ROOT / "scripts/durable-test-seconds.py")
JOB_SECONDS = json.loads(selector.WEIGHTS.read_text())["job_seconds"]


class DurableTargetTests(unittest.TestCase):
    def test_ci_selects_every_current_target_once(self):
        selected = []
        for job in range(len(JOB_SECONDS)):
            result = subprocess.run(
                [sys.executable, str(SCRIPT), str(job)],
                check=True,
                capture_output=True,
                text=True,
            )
            targets = result.stdout.splitlines()
            self.assertTrue(targets)
            selected.extend(targets)
        self.assertEqual(targets, [selector.ROLLS])
        expected = [path.stem for path in (ROOT / "module/tests").glob("*.rs")] + [selector.ROLLS]
        self.assertCountEqual(selected, expected)

    def test_the_workflow_runs_one_job_per_shard_the_script_assigns(self):
        workflow = WORKFLOW.read_text()
        matrix = re.search(r"shard: \[([\d, ]+)\]", workflow).group(1)
        self.assertEqual(
            [int(shard) for shard in matrix.split(",")], list(range(len(JOB_SECONDS)))
        )
        self.assertIn(f"shard ${{{{ matrix.shard }}}} of {len(JOB_SECONDS)}", workflow)

    def test_the_white_melee_rolls_run_in_their_own_job_and_no_other(self):
        workflow = WORKFLOW.read_text()
        name = f"tier1::{selector.ROLLS}_matches_its_golden_trace"
        self.assertIn(f'[ "$target" = {selector.ROLLS} ]', workflow)
        self.assertIn(f"libtest+=(--exact {name})", workflow)
        self.assertIn(f"libtest+=(--skip {name})", workflow)
        self.assertIn(f"fn {selector.ROLLS}_matches_its_golden_trace(", (ROOT / "module/tests/conformance/tier1.rs").read_text())

    def test_every_step_pinned_to_a_shard_names_a_shard_that_exists(self):
        pinned = {int(shard) for shard in re.findall(r"matrix\.shard == (\d+)", WORKFLOW.read_text())}
        self.assertTrue(pinned)
        self.assertLess(max(pinned), len(JOB_SECONDS))

    def test_the_shards_test_the_module_that_one_job_builds(self):
        workflow = WORKFLOW.read_text()
        self.assertEqual(workflow.count("run: python3 scripts/build-durable-native.py fixture-module\n"), 1)
        self.assertIn("    needs: module\n", workflow)

    def test_every_branch_and_pull_request_tests_native_rules(self):
        jobs = WORKFLOW.read_text().split("\njobs:\n")[1]
        self.assertIn("LYRACORE_TEST_FIXTURE_MODULE: ${{ github.workspace }}/fixture-module\n", jobs)
        self.assertIn("LYRACORE_TEST_RULES: native\n", jobs)
        self.assertNotRegex(jobs, "head_ref|base_ref|wasm32")

    def test_the_shards_share_the_test_host_and_every_native_feature_set(self):
        workflow = WORKFLOW.read_text()
        self.assertIn("chmod +x fixture-module/lyracore-durable-host", workflow)
        builder = load("build_durable_native", ROOT / "scripts/build-durable-native.py")
        features = set()
        for path in (ROOT / "module/tests").rglob("*.rs"):
            features.update(re.findall(r'module_bytes_with_features\("([^"]*)"\)', path.read_text()))
        self.assertEqual(set(builder.FEATURES.values()), features | {builder.FEATURES["fixture"]})
        self.assertEqual(len(builder.FEATURES), len(features) + 1)

    def test_ci_branch_runs_native_and_keeps_each_groups_log_even_on_failure(self):
        workflow = WORKFLOW.read_text()
        self.assertIn('branches: [main, ci/native-durable]', workflow)
        self.assertIn("github.ref == 'refs/heads/ci/native-durable'", workflow)
        self.assertIn("set -o pipefail", workflow)
        self.assertIn("2>&1 | tee durable.log", workflow)
        self.assertIn("name: durable-log-${{ matrix.shard }}", workflow)

    def test_new_targets_are_included_and_deleted_targets_are_not(self):
        jobs, _ = selector.partition(
            ["new", "existing"], {"existing": 30, "deleted": 600}, (0, 0)
        )
        self.assertCountEqual([target for job in jobs for target in job], ["new", "existing"])

    def test_assignment_does_not_depend_on_directory_order(self):
        targets = ["a", "b", "c", "d"]
        self.assertEqual(
            selector.partition(targets, {}, (0, 0, 0)),
            selector.partition(reversed(targets), {}, (0, 0, 0)),
        )

    def test_the_longest_target_goes_to_the_least_loaded_job_counting_its_other_work(self):
        jobs, totals = selector.partition(
            ["c", "a", "b"], {"a": 50, "b": 40, "c": 30}, (0, 0, 82)
        )
        self.assertEqual(jobs, [["a"], ["b", "c"], []])
        self.assertEqual(totals, [50, 70, 82])


SUITE_LOG = """\
2026-11-18T10:00:00.0000000Z echo "targets: a c b"
2026-11-18T10:00:01.0000000Z targets: a c b
2026-11-18T10:00:11.0000000Z      Running tests/a.rs (target/debug/deps/a-1)
2026-11-18T10:00:21.0000000Z      Running tests/c.rs (target/debug/deps/c-1)
2026-11-18T10:03:21.0000000Z      Running tests/b.rs (target/debug/deps/b-1)
2026-11-18T10:05:21.0000000Z test result: ok. 1 passed
2026-11-18T10:05:22.0000000Z ##[group]Run actions/cache@v6
2026-11-18T10:09:00.0000000Z      Running tests/a.rs (target/debug/deps/a-1)
"""


class RefreshTests(unittest.TestCase):
    def test_a_job_extra_counts_only_the_steps_some_jobs_run(self):
        def step(name, start, end):
            return {"name": name, "startedAt": f"2026-11-18T10:{start}Z", "completedAt": f"2026-11-18T10:{end}Z"}

        job = {
            "steps": [
                step("Build the module wasm", "00:00", "01:30"),
                step("Check populated items reimports", "01:30", "02:00"),
                step("Produce the conformance scoreboard", "02:00", "02:20"),
                step("Check coverage preparation after a terrain change", "02:20", "03:00"),
            ],
        }
        self.assertEqual(refresher.job_extra_seconds(job), 70)

    def test_counted_steps_match_the_steps_the_workflow_pins_to_a_shard(self):
        pinned = re.findall(r"- name: (.+)\n(?:\s+id: .+\n)?\s+if: matrix\.shard == \d+", WORKFLOW.read_text())
        self.assertTrue(pinned)
        self.assertEqual(set(pinned), refresher.SHARD_STEPS)

    def test_a_log_without_a_targets_line_is_refused(self):
        with self.assertRaisesRegex(ValueError, "targets"):
            refresher.suite_target_seconds("2026-11-18T10:00:00.0000000Z nothing here")

    def test_the_rolls_job_does_not_set_the_weight_of_native_conformance(self):
        log = SUITE_LOG.replace("targets: a c b", f"targets: {selector.ROLLS}").replace(
            "a.rs", "native_conformance.rs"
        )
        self.assertEqual(refresher.suite_target_seconds(log), {})

    def test_a_run_is_measured_without_the_jobs_that_run_no_durable_test(self):
        jobs = [
            {"name": "module", "databaseId": 3, "steps": []},
            {"name": "durable (0)", "databaseId": 1, "steps": []},
            {"name": "scoreboard", "databaseId": 2, "steps": []},
        ]
        log = "2026-01-01T00:00:00.0000000Z targets: white_melee_outcomes\n"
        replies = [json.dumps({"conclusion": "success", "jobs": jobs}), log]
        with mock.patch.object(refresher, "gh", side_effect=replies):
            self.assertEqual(refresher.measure_run(1), ({}, [0]))

    def test_a_target_runs_until_the_next_one_starts_and_the_last_until_its_step_ends(self):
        seconds = refresher.suite_target_seconds(SUITE_LOG)
        self.assertEqual([seconds["a"], seconds["c"], seconds["b"]], [10, 180, 120])


if __name__ == "__main__":
    unittest.main()
