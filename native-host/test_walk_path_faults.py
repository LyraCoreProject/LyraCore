from struct import pack
import unittest
from unittest.mock import Mock, patch

from paths import class_progression, travel_death
from walk_client import Client


class ContainerTest(unittest.TestCase):
    def test_interrupted_open_clears_the_attacker_before_retrying(self):
        player = Client(None, '', '')
        player.guid = 1
        player.point = (0, 0, 0)
        player.points = {3: player.point}
        player.types = {2: 3, 3: 5}
        player.fields = {1: {22: 100}, 2: {22: 100}, 3: {3: travel_death.WATER_BARREL}}
        player.world = Mock()
        player.world.collect.return_value = []
        requests = []
        opening = pack('<IHB', travel_death.OPENING, 0x0800, 1) + b'\x03'

        def send(op, body):
            requests.append((op, body))
            if (op, body) == (0x12e, opening):
                if requests.count((op, body)) == 1:
                    player.me[46] = travel_death.IN_COMBAT
                    player.observe(0x143, pack('<QQ', 2, 1))
                    player.observe(0x130, pack('<IBB', travel_death.OPENING, 2, 0x23))
                else:
                    self.assertFalse(player.me[46] & travel_death.IN_COMBAT)
                    player.observe(0x160, pack('<QB4xB', 3, 1, 1))
            elif op == 0x95:
                self.assertEqual(requests[-2], (0x13d, pack('<Q', 2)))
                self.assertEqual(body[8:], b'.kill\0')
                player.fields[2][22] = 0
                player.me[46] = 0

        player.world.send.side_effect = send
        with patch.object(player, 'approach'), patch.object(player, 'release') as release:
            self.assertIn('item slots=1', travel_death.chest(player))
        self.assertEqual(requests.count((0x12e, opening)), 2)
        self.assertEqual(requests.count((0xb1, pack('<Q', 3))), 2)
        release.assert_called_once_with(3)


class ChannelTest(unittest.TestCase):
    def test_missed_channel_does_not_count_against_the_landed_channel(self):
        spell = class_progression.DRAIN
        channel_start = (0x139, pack('<II', spell, 5000))
        channel_end = (0x13a, pack('<I', 0))
        spell_go = b'\x01\x01\x00' + pack('<IH', spell, 0)
        miss = (0x132, spell_go + pack('<BBQB', 0, 1, 2, 2))
        hit = (0x132, spell_go + pack('<BQB', 1, 2, 0))
        damage = (0x250, b'\x01\x02\x01\x01' + pack('<II9xB', spell, 10, 1))

        for landed_starts in (1, 2):
            with self.subTest(landed_starts=landed_starts):
                player = Client(None, '', '')
                player.guid = 1
                player.world = Mock()
                player.world.read.side_effect = [
                    channel_start, miss, *([channel_start] * landed_starts), hit,
                    *([damage] * 5), channel_end,
                ]
                player.world.collect.side_effect = [[channel_end], []]
                with patch.object(class_progression.time, 'sleep'):
                    if landed_starts == 1:
                        self.assertIn('damage=[10, 10, 10, 10, 10]',
                                      class_progression.channel(player, 2))
                    else:
                        with self.assertRaisesRegex(ValueError, r'durations=\[5000, 5000\]'):
                            class_progression.channel(player, 2)
