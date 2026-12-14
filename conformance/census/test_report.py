import unittest

from report import checkpoints, signature, transaction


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


if __name__ == "__main__":
    unittest.main()
