import importlib.util
from pathlib import Path
import sqlite3
import unittest


spec = importlib.util.spec_from_file_location(
    'item_breadth', Path(__file__).parents[1] / 'item_breadth.py')
item_breadth = importlib.util.module_from_spec(spec)
spec.loader.exec_module(item_breadth)

OWNER = 5
OBSERVER = 6
ITEM_HIGH_WORD = 0x4000_0000
ITEM = ITEM_HIGH_WORD << 32


def field(kind, value):
    return {'type': kind, 'value': value}


def obj(guid, kind, words):
    return field('object', {
        'guid': field('guid', guid),
        'kind': field('unsigned', kind),
        'values': field('object', {f'field_{index}': field('unsigned', word)
                                   for index, word in words.items()}),
    })


def update(checkpoint, *objects, character=None, opcode=0x0A9):
    return {
        'opcode': opcode, 'checkpoint': checkpoint, 'character': character,
        'fields': {'objects': field('list', list(objects))},
    }


def trace(name, *packets, origin='golden', characters=None):
    header = {'scenario': name, 'origin': {'kind': origin}, 'character_guid': OWNER}
    if characters is not None:
        header.update(character_guid=0, characters=characters)
    return {'header': header, 'packets': list(packets)}


class InventoryBreadthTests(unittest.TestCase):
    def setUp(self):
        self.connection = sqlite3.connect(':memory:')
        self.addCleanup(self.connection.close)
        self.connection.execute('''
            CREATE TABLE item_template (entry INTEGER, patch INTEGER, inventory_type INTEGER,
                                        PRIMARY KEY (entry, patch))
        ''')

    def measure(self, rows, traces=()):
        self.connection.executemany('INSERT INTO item_template VALUES (?, ?, ?)', rows)
        return item_breadth.measure(self.connection, traces)

    def test_universe_uses_latest_patch_before_filtering_non_equipment(self):
        users, covered, handled, names = self.measure([
            (1, 0, 1), (1, 10, 18), (1, 11, 16), (2, 6, 18),
            (3, 3, 1), (3, 10, 0), (4, 11, 26), (5, 10, 28), (6, 10, 24),
        ])
        self.assertEqual(users, {18: {1, 2}, 24: {6}, 28: {5}})
        self.assertEqual(covered, {})
        self.assertEqual(handled, {18, 24, 28})
        self.assertEqual(names, {18: 'Bag', 24: 'Ammunition', 28: 'Relic'})

    def test_evidence_uses_owner_slot_changes_and_same_packet_item_entries(self):
        packets = [
            update('opening', obj(OWNER, 2, {516: 1, 517: ITEM_HIGH_WORD}),
                   obj(ITEM + 1, 2, {3: 101}), obj(ITEM + 2, 2, {3: 102})),
            # An unchanged field is an echo. Backpack contents are outside the equipped slots.
            update('echo', obj(OWNER, 0, {516: 1, 532: 2, 533: ITEM_HIGH_WORD})),
            update('unresolved', obj(OWNER, 0, {516: 99})),
            update('equip', obj(OWNER, 0, {516: 2, 524: 3, 525: ITEM_HIGH_WORD}),
                   obj(ITEM + 3, 3, {3: 103}), opcode=0x1F6),
            update('reconnect', obj(OWNER, 3, {486: 4, 487: ITEM_HIGH_WORD}),
                   obj(ITEM + 4, 2, {3: 104})),
            update('clear', obj(OWNER, 0, {486: 0, 487: 0})),
        ]
        _, covered, _, _ = self.measure(
            [(101, 10, 21), (102, 10, 17), (103, 10, 18), (104, 10, 1)],
            [trace('equipment', *packets)],
        )
        self.assertEqual(covered, {17: ('equipment', 102), 18: ('equipment', 103)})

    def test_ammo_uses_owner_values_and_the_first_evidence_is_deterministic(self):
        opening = update('opening', obj(OWNER, 2, {1223: 105}))
        ammo = update('changed', obj(OWNER, 0, {1223: 107}))
        earlier = update('changed', obj(OWNER, 0, {1223: 106}))
        traces = [
            trace('z', opening, earlier),
            trace('a', opening, ammo, earlier),
            trace('0_candidate', opening, ammo, origin='candidate'),
            dict(trace('0_rolls', opening, ammo), roll_check={}),
            trace('0_observer', opening, update('changed', obj(OBSERVER, 0, {1223: 106}))),
            trace('0_no_baseline', ammo),
            trace('0_opening', opening, update('opening', obj(OWNER, 0, {1223: 106}))),
            trace('0_wrong_type', opening, update('changed', obj(OWNER, 0, {1223: 108}))),
        ]
        rows = [(105, 10, 24), (106, 10, 24), (107, 10, 24), (108, 10, 15)]
        _, covered, _, _ = self.measure(rows, reversed(traces))
        self.assertEqual(covered, {24: ('a', 106)})
        self.assertEqual(item_breadth.measure(self.connection, traces)[1], covered)

    def test_named_recipient_must_see_its_own_equipment_change_and_item(self):
        named = {'owner': OWNER, 'observer': OBSERVER}
        packets = [
            update('opening', obj(OWNER, 2, {}), obj(ITEM + 1, 2, {3: 101}), character='owner'),
            update('opening', obj(OBSERVER, 2, {}), character='observer'),
            update('peer', obj(OWNER, 0, {486: 1, 487: ITEM_HIGH_WORD}), character='observer'),
            update('unknown', obj(OBSERVER, 0, {486: 1, 487: ITEM_HIGH_WORD}),
                   character='observer'),
            update('owner', obj(OWNER, 0, {486: 1, 487: ITEM_HIGH_WORD}), character='owner'),
        ]
        _, covered, _, _ = self.measure(
            [(101, 10, 1)], [trace('a', *packets[:-1], characters=named),
                             trace('b', *packets, characters=named)],
        )
        self.assertEqual(covered, {1: ('b', 101)})


if __name__ == '__main__':
    unittest.main()
