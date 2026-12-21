import math
from struct import pack, unpack_from
import unittest
from unittest.mock import Mock

from paths.dungeon_raid import cast_hit


class DungeonFacingTest(unittest.TestCase):
    def test_taunt_tracks_a_target_that_crossed_during_the_first_cast(self):
        tank = Mock(guid=1, point=(0, 0, 0), points={2: (1, 0, 0)})
        turns = []

        def send(op, body):
            if op == 0xda:
                turns.append(unpack_from('<f', body, 20)[0])

        def collect():
            if len(turns) == 1:
                tank.points[2] = (-6, -1, 0)
                return [(0x130, pack('<IBB', 355, 2, 0x7c))]
            return [(0x132, bytes([1, 1, 0]) + pack('<IHBQB', 355, 0, 1, 2, 0))]

        tank.send = send
        tank.collect = collect
        cast_hit(tank, 355, 2)
        self.assertEqual(len(turns), 2)
        self.assertLess(math.cos(turns[1]), 0)
        tank.approach.assert_called_once_with(2)
