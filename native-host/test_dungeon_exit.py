from types import SimpleNamespace
import unittest
from unittest.mock import patch

from paths import dungeon_raid as dungeon


class DungeonExitTest(unittest.TestCase):
    def test_death_en_route_stops_the_party_before_the_first_portal(self):
        party = [SimpleNamespace(me={22: 100}) for _ in range(4)]

        def travel(players, point):
            clear.assert_called_once_with(party)
            players[2].me[22] = 0

        with (
            patch.object(dungeon, 'clear') as clear,
            patch.object(dungeon, 'travel', travel),
            patch.object(dungeon, 'portal') as portal,
            patch.object(dungeon, 'shared'),
        ):
            with self.assertRaisesRegex(ValueError, 'member 3 died'):
                dungeon.leave_mines(party)
            portal.assert_not_called()
