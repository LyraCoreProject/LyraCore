import unittest

from report import signature


class Score(unittest.TestCase):
    def test_gameplay_and_masks(self):
        diff = dict(rule="field", opcode=401, field_path=["xp"], checkpoint="turn_in")
        self.assertEqual(signature(diff), ("field", 401, "xp"))
        self.assertIsNone(signature(dict(diff, checkpoint="opening")))
        self.assertIsNone(signature(dict(diff, rule="time_tolerance")))
        self.assertIsNone(signature(dict(diff, opcode=397, field_path=["title"])))
        self.assertEqual(signature(dict(diff, opcode=397, field_path=["money"])), ("field", 397, "money"))
        missing = dict(diff, rule="missing_packet", field_path=[])
        self.assertEqual(signature(missing), ("missing_packet", 401, "-"))


if __name__ == "__main__":
    unittest.main()
