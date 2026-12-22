from struct import pack
import unittest
from unittest.mock import Mock, patch

from paths.dungeon_raid import interrupt


FLAMESTRIKE = (0x131, b'\x01\x02\x00' + pack('<IHI', 11829, 0, 3000))
KICK_MISS = (0x132, b'\x01\x01\x00' + pack('<IHBBQB', 1766, 0, 0, 1, 2, 1))
KICK_HIT = (0x132, b'\x01\x01\x00' + pack('<IHBQB', 1766, 0, 1, 2, 0))
CANCEL = (0x2a6, pack('<QI', 2, 11829))


class DungeonInterruptTest(unittest.TestCase):
    def setUp(self):
        self.time = Mock()
        self.time.monotonic.return_value = 0
        clock = patch('paths.dungeon_raid.time', self.time)
        clock.start()
        self.addCleanup(clock.stop)

    def client(self, incoming, exchanges):
        rogue = Mock(guid=1, evoker=2, point=(0, 0, 0), points={2: (1, 0, 0)}, events=[])
        incoming, exchanges = iter(incoming), iter(exchanges)

        def receive():
            received_at, packet = next(incoming)
            self.time.monotonic.return_value = received_at
            rogue.events.append(packet)
            return packet

        def collect():
            packets = next(exchanges)
            rogue.events.extend(packets)
            return packets

        rogue.receive = receive
        rogue.collect = collect
        return rogue

    def test_kick_retries_on_a_fresh_cast_after_cooldown(self):
        starts = [(0, FLAMESTRIKE), (12, FLAMESTRIKE), (17, FLAMESTRIKE)]
        rogue = self.client(starts, [[KICK_MISS], [KICK_HIT, CANCEL]])
        self.assertIn('Kick cancelled Flamestrike', interrupt(rogue))
        self.time.sleep.assert_called_once_with(10)

    def test_all_misses_fail_even_with_cancellations(self):
        starts = [(seconds, FLAMESTRIKE) for seconds in (0, 12, 24, 36)]
        rogue = self.client(starts, [[KICK_MISS, CANCEL]] * 4)
        with self.assertRaisesRegex(ValueError, 'never landed after 4 misses'):
            interrupt(rogue)

    def test_fails_if_flamestrike_restarts_inside_lockout(self):
        rogue = self.client([(0, FLAMESTRIKE), (4, FLAMESTRIKE)], [[KICK_HIT, CANCEL]])
        with self.assertRaisesRegex(ValueError, 'restarted Flamestrike during Kick lockout'):
            interrupt(rogue)
