import importlib.util
from pathlib import Path
import unittest


spec = importlib.util.spec_from_file_location(
    'movement_breadth', Path(__file__).parents[1] / 'movement_breadth.py')
movement = importlib.util.module_from_spec(spec)
spec.loader.exec_module(movement)


def field(value):
    return {'value': value}


def spline(spawn, entry, start, end, flags=0, opcode=0x00DD):
    return {
        'opcode': opcode,
        'fields': {
            'guid': field((0xF130 << 48) | (entry << 24) | spawn),
            'duration': field(1000),
            'flags': field(flags),
            'position': field({axis: field(value) for axis, value in zip('xyz', start)}),
            'destination': field({axis: field(value) for axis, value in zip('xyz', end)}),
        },
    }


class MovementBreadthTests(unittest.TestCase):
    def test_patrol_needs_matching_creature_and_consecutive_waypoints(self):
        start, middle, end = (0, 0, 0), (10, 0, 0), (20, 0, 0)
        spawns = {(1, 42): (2, [start, middle, end], start, 0)}
        packets = [
            spline(1, 42, start, end),
            spline(1, 99, start, middle),
            spline(1, 42, start, middle, opcode=0x00A9),
            spline(1, 42, start, middle),
        ]
        self.assertEqual(
            list(movement.observed_movement({'packets': packets}, spawns)), [(2, 1)])

    def test_wander_needs_distinct_walking_destinations_within_radius(self):
        home, first, second, outside = (0, 0, 0), (0, 2, 0), (0, 4, 0), (0, 20, 0)
        spawns = {(1, 42): (1, (), home, 5)}
        packets = [
            spline(1, 42, home, first),
            spline(1, 42, home, first),
            spline(1, 42, first, outside),
            spline(1, 42, first, second, flags=0x100),
            spline(1, 42, first, second),
        ]
        self.assertEqual(
            list(movement.observed_movement({'packets': packets}, spawns)), [(1, 1)])
