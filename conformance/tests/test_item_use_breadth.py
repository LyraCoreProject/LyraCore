from pathlib import Path
import sqlite3
import sys
import unittest

from test_item_breadth import ITEM, field, obj, trace, update


sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import item_use_breadth
import profession_breadth


def spell_go(checkpoint, spell, cast_item=0, target=0):
    return {'checkpoint': checkpoint, 'opcode': 0x132, 'fields': {
        'spell': field('unsigned', spell),
        'cast_item': field('guid', cast_item),
        'targets': field('object', {'item': field('guid', target)}),
    }}


class ItemUseBreadthTests(unittest.TestCase):
    def setUp(self):
        self.connection = sqlite3.connect(':memory:')
        self.addCleanup(self.connection.close)

    def test_uses_latest_template_and_requires_exact_item_spell(self):
        columns = ', '.join(f'{field}_{slot} INTEGER' for slot in range(1, 6)
                            for field in ('spellid', 'spelltrigger', 'spellcharges'))
        self.connection.execute(f'CREATE TABLE item_template (entry, patch, {columns})')
        self.connection.executemany(
            'INSERT INTO item_template VALUES (' + ','.join('?' * 17) + ')',
            [(8, 9, 99, 0, 0, *([0] * 12)),
             (8, 10, 42, 0, -1, 43, 1, 0, 44, 0, 5, *([0] * 6)),
             (8, 11, 77, 0, 0, *([0] * 12))],
        )
        recording = trace('use',
                          update('opening', obj(ITEM, 2, {3: 8})),
                          spell_go('opening', 44, ITEM),
                          spell_go('cast', 44, ITEM + 1),
                          spell_go('cast', 43, ITEM),
                          spell_go('cast', 42, ITEM))
        roll = dict(trace('a_roll', *recording['packets']), roll_check={})
        users, covered, handled, _ = item_use_breadth.measure(self.connection, [recording, roll])
        self.assertEqual(users, {-1: {8}, 1: {8}})
        self.assertEqual(covered, {-1: ('use', 8)})
        self.assertEqual(handled, {-1, 1})

    def test_enchant_requires_correct_target_slot_and_value_change(self):
        self.connection.executescript('''
            CREATE TABLE spell_template (entry, build, effect1, effectMiscValue1,
                                         effect2, effectMiscValue2, effect3, effectMiscValue3);
            INSERT INTO spell_template VALUES (42, 5875, 54, 9, 54, 9, 0, 0);
            INSERT INTO spell_template VALUES (43, 5875, 53, 8, 0, 0, 0, 0);
        ''')
        recording = trace('enchant',
                          update('opening', obj(ITEM, 2, {3: 8, 22: 8}),
                                 obj(ITEM + 1, 2, {3: 8})),
                          spell_go('apply', 42, target=ITEM),
                          spell_go('apply', 43, target=ITEM),
                          update('apply', obj(ITEM, 0, {22: 8, 25: 9}),
                                 obj(ITEM + 1, 0, {22: 8})))
        users, covered, handled, _ = item_use_breadth.Enchantments.measure(
            self.connection, [recording])
        self.assertEqual(users, {53: {43}, 54: {42}})
        self.assertEqual(covered, {54: ('enchant', 42)})
        self.assertEqual(handled, {53, 54})

    def test_profession_requires_owner_transition_in_same_checkpoint(self):
        self.connection.executescript('''
            CREATE TABLE spell_template (entry, build);
            CREATE TABLE skill_line_ability (build, skill_id, spell_id);
            INSERT INTO spell_template VALUES (2575, 5875), (2576, 6000), (2018, 5875);
            INSERT INTO skill_line_ability VALUES
                (5875, 186, 2575), (5875, 186, 2575), (5875, 186, 2576), (5875, 164, 2018),
                (5874, 129, 2575);
        ''')
        def removed(checkpoint, spell):
            return {'checkpoint': checkpoint, 'opcode': 0x203,
                    'fields': {'spell': field('unsigned', spell)}}

        recording = trace('unlearn',
                          update('opening', obj(5, 2, {718: 0x100BA, 719: 75 << 16 | 1,
                                                        721: 164, 722: 75 << 16 | 1})),
                          update('skill_up', obj(5, 0, {722: 75 << 16 | 2})),
                          removed('skill_up', 2018),
                          removed('before', 2575),
                          update('drop', obj(5, 0, {718: 0, 719: 0})),
                          removed('drop', 2018),
                          removed('drop', 2575))
        users, covered, _, _ = profession_breadth.measure(self.connection, [recording])
        self.assertEqual(users, {164: {2018}, 186: {2575}})
        self.assertEqual(covered, {186: ('unlearn', 2575)})
