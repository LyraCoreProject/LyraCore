import unittest
from unittest.mock import patch

from report import checkpoints, fractional_gain, signature, transaction


class Score(unittest.TestCase):
    def test_packed_transactions_need_their_own_receipt(self):
        def update(phase, entry):
            values = {"field_198": {"value": entry}}
            obj = {"value": {"values": {"value": values}}}
            return {"checkpoint": "q40_" + phase, "opcode": 169, "fields": {"objects": {"value": [obj]}}}

        packets = [update("accept", 40),
                   {"checkpoint": "q40_complete", "opcode": 397, "fields": {"entry": {"value": 40}}},
                   {"checkpoint": "q85_turn_in", "opcode": 401, "fields": {"entry": {"value": 85}}},
                   update("turn_in", 0)]
        self.assertFalse(transaction(checkpoints(packets, "40"), 40))
        packets.append({"checkpoint": "q40_turn_in", "opcode": 401, "fields": {"entry": {"value": 40}}})
        self.assertTrue(transaction(checkpoints(packets, "40"), 40))

    def test_gameplay_and_masks(self):
        diff = dict(rule="field", opcode=401, field_path=["xp"], checkpoint="turn_in")
        self.assertEqual(signature(diff), ("field", 401, "xp"))
        self.assertIsNone(signature(dict(diff, checkpoint="opening")))
        self.assertIsNone(signature(dict(diff, rule="time_tolerance")))
        self.assertIsNone(signature(dict(diff, opcode=397, field_path=["title"])))
        self.assertEqual(signature(dict(diff, opcode=397, field_path=["money"])), ("field", 397, "money"))
        missing = dict(diff, rule="missing_packet", field_path=[])
        self.assertEqual(signature(missing), ("missing_packet", 401, "-"))


class StandingTest(unittest.TestCase):
    def allows(self, entry="5", difference=1, **changes):
        diff = dict(checkpoint="turn_in", rule="exact_field", opcode=292, packet_index=0,
                    field_path=["standings", "0", "standing"],
                    actual=dict(type="signed", value=28 + difference),
                    expected=dict(type="signed", value=28))
        diff.update(changes)
        packet = dict(checkpoint="turn_in", stream=dict(kind="reply"), opcode=292,
                      fields=dict(standings=dict(value=[dict(value=dict(index=dict(value=19)))])))
        with patch("report.Path.read_text", return_value='[[fixtures]]\nrace="human"\nlevel=1'), \
             patch("report.Path.read_bytes", return_value=b"{}"), \
             patch("report.json.loads", return_value={"packets": [packet]}):
            return fractional_gain("sample", entry, diff)

    def test_half_point(self):
        self.assertTrue(self.allows(difference=1))
        self.assertTrue(self.allows(difference=-1))
        self.assertFalse(self.allows(difference=2))

    def test_whole_gain(self):
        self.assertFalse(self.allows(entry="783"))

    def test_unrelated_changes(self):
        self.assertFalse(self.allows(rule="missing_packet"))
        self.assertFalse(self.allows(field_path=["standings", "0", "index"]))
        self.assertFalse(self.allows(opcode=401))


if __name__ == "__main__":
    unittest.main()
