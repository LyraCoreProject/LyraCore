import unittest
from unittest.mock import patch

from run import group_cases, split_chain


class Packs(unittest.TestCase):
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
