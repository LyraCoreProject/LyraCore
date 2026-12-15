import hashlib
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from capacity import invoke
from run import pinned_revision


class Replay(unittest.TestCase):
    def test_revision_stays_fixed_for_three_hours(self):
        with TemporaryDirectory() as root, patch("run.D", Path(root)), \
                patch("run.subprocess.run") as fetch, patch("run.subprocess.check_output") as head:
            head.side_effect = ["a" * 40, "b" * 40]
            self.assertEqual(pinned_revision(), "a" * 40)
            self.assertEqual(pinned_revision(), "a" * 40)
            fetch.assert_called_once()
            os.utime(Path(root) / "replay.revision", (0, 0))
            self.assertEqual(pinned_revision(), "b" * 40)
            self.assertEqual(fetch.call_count, 2)

    def test_low_memory_delays_replay_before_launch(self):
        with TemporaryDirectory() as root, patch("capacity.D", Path(root)), \
                patch("capacity.available", side_effect=[4500, 7200]) as memory, \
                patch("capacity.time.sleep") as wait, patch("capacity.resources"), \
                patch("capacity.subprocess.run") as launch:
            launch.return_value.returncode = 75
            self.assertEqual(invoke(["python3", "replay.py"], Path(root) / "log"), 75)
            self.assertEqual(memory.call_count, 2)
            wait.assert_called_once_with(10)
            launch.assert_called_once()

    def test_warm_cache_needs_no_build_locks(self):
        with TemporaryDirectory() as root:
            home = Path(root)
            cache = home / ".cache/lyracore-scratch/census/artifacts"
            cache.mkdir(parents=True)
            adapter = home / "module/tests/conformance/tier1.rs"
            adapter.parent.mkdir(parents=True)
            adapter.write_bytes(b"test adapter")
            wasm = cache / "revision.wasm"
            wasm.write_bytes(b"module")
            transport = cache / ("revision-" + hashlib.sha256(adapter.read_bytes()).hexdigest())
            transport.touch(mode=0o755)
            script = Path(__file__).with_name("build.sh").resolve()
            result = subprocess.run(
                ["bash", "-c", 'git() { echo revision; }; say() { echo "$@"; }; source "$1"; '
                 'echo "$CENSUS_WASM" "$CENSUS_TEST"', "test", script],
                cwd=home, env=dict(os.environ, HOME=root), check=True, capture_output=True, text=True)
            self.assertIn(f"{wasm} {transport}", result.stdout)
            self.assertFalse((home / "argus-locks").exists())

    def test_missing_artifacts_queue_once_even_if_the_build_fails(self):
        for command in ("build", "test"):
            with self.subTest(command=command), TemporaryDirectory() as root:
                home = Path(root)
                adapter = home / "module/tests/conformance/tier1.rs"
                adapter.parent.mkdir(parents=True)
                adapter.write_text("test adapter")
                cache = home / ".cache/lyracore-scratch/census/artifacts"
                cache.mkdir(parents=True)
                if command == "test":
                    (cache / "revision.wasm").write_bytes(b"module")
                queue = home / "argus-locks/with-build-slot"
                queue.parent.mkdir()
                queue.write_text('#!/bin/bash\necho "$1 $2" >> calls\nexit 75\n')
                queue.chmod(0o700)
                script = Path(__file__).with_name("build.sh").resolve()
                for _ in range(2):
                    result = subprocess.run(
                        ["bash", "-c", 'git() { echo revision; }; say() { echo "$@"; }; '
                         'cargo() { exit 99; }; out=.; source "$1"', "test", script],
                        cwd=home, env=dict(os.environ, HOME=root), capture_output=True)
                    self.assertEqual(result.returncode, 2)
                self.assertEqual((home / "calls").read_text(), f"cargo {command}\n")
                self.assertEqual(list(queue.parent.iterdir()), [queue])
