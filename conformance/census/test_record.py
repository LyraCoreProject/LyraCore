import unittest
from tempfile import TemporaryDirectory
from pathlib import Path
from unittest.mock import patch

from run import group_cases, isolate, rejected_cases, split_chain


class Packs(unittest.TestCase):
    def test_single_session_rejection_is_distinct_from_transport_failure(self):
        name = "census_chain_109_1339"
        self.assertEqual(rejected_cases([name], "Error: Reference Server observations do not satisfy the scenario"), {name})
        self.assertFalse(rejected_cases([name], f"connection lost\nFAIL {name}"))
        self.assertEqual(rejected_cases([name, "other"], f"FAIL scenarios/{name}.toml"), {name})

    def test_locations_are_distinct_and_resume_without_moving(self):
        with TemporaryDirectory() as root, patch("run.D", Path(root)):
            cases = Path(root) / "cases"
            cases.mkdir()
            for name in ("first", "second"):
                (cases / f"{name}.toml").write_text("at = { map = 1, x = 16000.0, y = 16500.0, z = 500.0, orientation = 0.0 }")
                isolate(name)
            first = (cases / "first.toml").read_text()
            self.assertNotEqual(first, (cases / "second.toml").read_text())
            isolate("first")
            self.assertEqual(first, (cases / "first.toml").read_text())

    def test_rejected_checkpoint_keeps_siblings(self):
        with patch("run.combine", return_value="survivors") as combine, patch("run.digest"), \
             patch("pathlib.Path.write_text") as mark:
            remaining = split_chain("census_chain_1_2_3", '{"checkpoint": "q2_turn_in"}')
            self.assertEqual(remaining, ["survivors"])
            combine.assert_called_once_with([1, 3])
            mark.assert_called_once()

    def test_unattributed_failure_bisects(self):
        self.assertEqual(split_chain("census_chain_7_8", "fixture failed"),
                         ["census_quest_7_delivery", "census_quest_8_delivery"])

    def test_same_level_opposing_factions_do_not_share_a_login(self):
        names = ["census_quest_7_delivery", "census_quest_8_delivery"]
        fixtures = [f'[[fixtures]]\nlevel=1\nrace="{race}"' for race in ("human", "orc")]
        with patch("pathlib.Path.read_text", side_effect=fixtures):
            self.assertEqual(list(group_cases(names, 3)), names)
