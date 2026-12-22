from argparse import Namespace
from struct import pack
import unittest

from walk import Walk, exclusive_paths
from walk_wire import updates


class WalkTest(unittest.TestCase):
    def test_candidate_walk_can_find_paths_that_need_the_realm(self):
        paths = ('first_session', 'race_starts', 'permission_sweep', 'economy')
        exclusive = exclusive_paths(paths)
        self.assertEqual(list(exclusive), ['race_starts', 'permission_sweep'])
        self.assertTrue(all(exclusive.values()))

    def test_only_dependents_are_blocked(self):
        rows = []
        args = Namespace(credentials=[('', '')], timeout=2)
        walk = Walk('sample', args, rows)
        walk.step('one', 'a response', lambda: int('missing'))
        walk.step('two', 'depends on one', lambda: self.fail(), needs=['one'])
        walk.step('three', 'independent', lambda: 'command accepted', assisted=True)
        walk.step('four', 'uses three', lambda: 'reply', needs=['three'])
        self.assertEqual([r['result'] for r in rows], ['fail', 'blocked', 'assisted-pass', 'pass'])
        self.assertIn('one', rows[1]['actual'])
        self.assertIn('missing', rows[0]['actual'])

    def test_creature_create_followed_by_health_and_removal_in_one_packet(self):
        body = pack('<IB', 3, 0)
        body += bytes([2, 1, 42, 3, 0x70]) + pack('<IIfff', 0x400000, 0, 1, 2, 3)
        body += bytes(32) + pack('<IIIII', 0, 0, 2000, 1, 1) + bytes(24)
        body += pack('<IBIII', 1, 1, (1 << 3) | (1 << 22), 6, 32)
        body += bytes([0, 1, 42]) + pack('<BII', 1, 1 << 22, 0)
        body += pack('<BIBB', 4, 1, 1, 42)
        self.assertEqual(list(updates(body)), [
            (42, 3, (1, 2, 3), {3: 6, 22: 32}),
            (42, None, None, {22: 0}),
            (42, None, None, None),
        ])
