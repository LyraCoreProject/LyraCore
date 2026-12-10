from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from conformance.workspace import check_spacetime_version, harness_pin, scratch, tier1_scenarios


SCRATCH = scratch("conformance")


def scratch_directory():
    SCRATCH.mkdir(parents=True, exist_ok=True)
    return tempfile.TemporaryDirectory(dir=SCRATCH)


class SpacetimeVersionTests(unittest.TestCase):
    def test_required_version_comes_from_the_module_pin(self):
        with scratch_directory() as directory:
            root = Path(directory)
            (root / "module").mkdir()
            (root / "module/Cargo.toml").write_text('[dependencies]\nspacetimedb = { version = "=9.8.7" }\n')
            with patch("subprocess.run", return_value=subprocess.CompletedProcess(
                    [], 0, "spacetimedb tool version 9.8.7; spacetimedb-lib version 9.8.7;", "")):
                check_spacetime_version(root, executable="spacetime")

    def test_unavailable_or_unrecognized_cli_is_a_setup_failure(self):
        root = Path(__file__).resolve().parents[2]
        for response in [
            FileNotFoundError("missing CLI"),
            subprocess.TimeoutExpired("spacetime", 10),
            subprocess.CompletedProcess([], 0, "unrecognized version", ""),
            subprocess.CompletedProcess([], 1, "", "version command failed"),
        ]:
            with self.subTest(response=response):
                options = ({"side_effect": response} if isinstance(response, Exception)
                           else {"return_value": response})
                with patch("subprocess.run", **options):
                    with self.assertRaisesRegex(RuntimeError, "required .*version install"):
                        check_spacetime_version(root)


class Tier1ScenarioTests(unittest.TestCase):
    def test_only_lines_that_start_with_fn_name_a_tier1_test(self):
        with scratch_directory() as directory:
            root = Path(directory)
            tests = root / "module/tests/conformance/tier1.rs"
            tests.parent.mkdir(parents=True)
            tests.write_text("    fn kept_matches_its_golden_trace() =\n"
                             "// fn commented_matches_its_golden_trace() =\n"
                             "pub fn public_matches_its_golden_trace() {}\n"
                             "#[test] fn inline_matches_its_golden_trace() {}\n")
            self.assertEqual(tier1_scenarios(root), {"kept"})


class HarnessPinTests(unittest.TestCase):
    def test_pin_skips_comment_and_blank_lines(self):
        with scratch_directory() as directory:
            root = Path(directory)
            (root / ".wire-harness-rev").write_text(
                "# Read the notes first.\n\nv0.2.0-conformance.9 " + "b" * 40 + "\n")
            self.assertEqual(harness_pin(root), ("v0.2.0-conformance.9", "b" * 40))
