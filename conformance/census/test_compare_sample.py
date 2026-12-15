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


class MovementTests(unittest.TestCase):
    guid = (0xf130 << 48) | (8 << 24) | 13

    def setUp(self):
        self.rule = dict(role='ambient', scripted=False, source='test spawn and role audit',
                         entry=8, guid=13, movement_type=1, wander_distance=6,
                         origin=self.point(0), walk_speed=2.5)
        self.rules = [{self.guid: self.rule}, {self.guid: self.rule}]

    @staticmethod
    def point(x):
        return dict(x=x, y=0, z=0)

    def move(self, start=0, end=5, **changes):
        body = dict(guid=self.guid, position=self.point(start), destination=self.point(end),
                    flags=0, kind=0, duration=1+400*abs(end-start), offsets=[])
        return dict(body, **changes)

    def trace(self, *moves):
        t = sample()
        for i, body in enumerate(moves):
            t['packets'].append(dict(checkpoint='opening', opcode=221,
                                     received_after_ms=25*i, fields=body))
        return t

    def judge(self, a, b):
        return compare(self.trace(*a), self.trace(*b), True, movement=self.rules)

    def test_count_and_timing_are_free_only_for_verified_wanderers(self):
        left = [self.move()]
        right = [self.move(0, -3), self.move(-3, 2)]
        self.assertTrue(self.judge(left, right)['passed'])
        self.assertTrue(self.judge([], right)['passed'])
        for key in ('source', 'scripted', 'role', 'origin', 'walk_speed'):
            value = self.rule.pop(key)
            result = self.judge(left, right)
            self.assertFalse(result['passed'])
            self.assertTrue(result['navigation_review'])
            self.rule[key] = value
        self.rule['guid'] = 77
        self.assertTrue(self.judge(left, right)['navigation_review'])

    def test_illegal_wander(self):
        for move in (self.move(flags=256), self.move(duration=1001), self.move(0, 7)):
            self.assertTrue(self.judge([], [move])['movement']['differences'])
        self.rule['movement_type'] = 0
        self.assertTrue(self.judge([], [self.move()])['movement']['differences'])

    def test_linear_spline_uses_signed_destination_offsets(self):
        # Midpoint (3, 4, 0) gives two five-yard legs instead of a six-yard chord.
        packed = 12 | ((-16 & 2047) << 11)
        self.assertTrue(self.judge([], [self.move(0, 6, duration=4001, offsets=[packed])])['passed'])
        self.assertFalse(self.judge([], [self.move(0, 6, offsets=[packed])])['passed'])

    def test_involved_move_remains_exact(self):
        for role in ('target', 'script', 'escort', 'chase', 'involved', 'pet'):
            self.rule['role'] = role
            self.assertTrue(self.judge([self.move()], [self.move()])['passed'])
            self.assertTrue(self.judge([self.move()], [self.move(0, 4)])['movement']['differences'])

    def test_fixed_patrol_can_start_on_another_leg(self):
        a, b = self.move(), self.move(5, 0)
        self.rule.update(movement_type=2, route=[dict(x, speed=2.5) for x in (a, b)])
        self.assertTrue(self.judge([a, b], [b, a])['passed'])
        for moves in ([b, b], [b], [b, self.move(0, 4)], [b, dict(a, duration=201)]):
            self.assertTrue(self.judge([a, b], moves)['movement']['differences'])
