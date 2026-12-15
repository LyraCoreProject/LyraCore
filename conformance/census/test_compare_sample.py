"""Opening controls for the census, independent of recorded subjects."""
import unittest

from compare_sample import compare


def sample():
    player = {'guid': 7, 'kind': 2, 'values': {
        'field_0': 7, 'field_2': 25, 'field_22': 100, 'field_198': 45,
        'field_536': 11, 'field_718': 182 + (4 << 16), 'field_719': 300,
    }}
    item = {'guid': 11, 'kind': 2, 'values': {
        'field_0': 11, 'field_2': 3, 'field_3': 83, 'field_6': 7, 'field_8': 7,
        'field_14': 4, 'field_16': 3,
    }}
    npc = {'guid': 13, 'kind': 2, 'values': {'field_0': 13, 'field_2': 9, 'field_3': 8}}
    frames = [(298, {'spells': [{'id': 123}], 'cooldowns': []}),
              (169, {'objects': [player, item, npc]}),
              (169, {'objects': [{'guid': 7, 'kind': 0, 'values': {'field_22': 110}}]})]
    return {'header': {'character_guid': 7}, 'packets': [
        {'checkpoint': 'opening', 'stream': {'kind': 'opening'}, 'opcode': op, 'fields': fields}
        for op, fields in frames]}


class OpeningTests(unittest.TestCase):
    def test_login_and_action_must_both_pass(self):
        self.assertTrue(compare(sample(), sample(), True)['passed'])
        self.assertFalse(compare(sample(), sample(), False)['passed'])
        for subject, field in [(0, 22), (0, 198), (0, 718), (1, 14), (1, 16), (2, 30), (2, 147)]:
            with self.subTest(subject=subject, field=field):
                bad = sample()
                bad['packets'][1]['fields']['objects'][subject]['values'][f'field_{field}'] = 1
                report = compare(sample(), bad, True)
                self.assertTrue(report['action_pass'])
                self.assertFalse(report['passed'])

    def test_identity_must_follow_the_slot(self):
        candidate = sample()
        player, item, _ = candidate['packets'][1]['fields']['objects']
        item['guid'] = item['values']['field_0'] = 12
        with self.assertRaises(ValueError):
            compare(sample(), candidate, True)
        player['values']['field_536'] = 12
        self.assertTrue(compare(sample(), candidate, True)['passed'])

    def test_missing_actor_and_move_cannot_pass(self):
        candidate = sample()
        candidate['packets'][1]['fields']['objects'].pop()
        self.assertFalse(compare(sample(), candidate, True)['passed'])
        candidate = sample()
        candidate['packets'].append({'checkpoint': 'opening', 'opcode': 221, 'fields': {'guid': 13}})
        self.assertTrue(compare(sample(), candidate, True)['navigation_review'])
