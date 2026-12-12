from pathlib import Path
import sqlite3
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from loot_breadth import NAMES, measure


def fields(**values):
    return {name: {'value': value} for name, value in values.items()}


def response(item, *, entry=100, loot_type=1, checkpoint='loot'):
    guid = (0xF130 << 48) | (entry << 24) | 1
    return {'opcode': 0x160, 'checkpoint': checkpoint,
            'fields': fields(guid=guid, loot_type=loot_type,
                             items=[{'value': fields(entry=item, count=1)}])}


def trace(name, *packets, origin='golden'):
    return {'header': {'scenario': name, 'origin': {'kind': origin}}, 'packets': packets}


class LootBreadthTests(unittest.TestCase):
    def test_patch_and_trace_evidence(self):
        with sqlite3.connect(':memory:') as db:
            self.addCleanup(db.close)
            db.executescript('''
                CREATE TABLE creature_template (entry, patch, loot_id, pickpocket_loot_id,
                                                skinning_loot_id);
                INSERT INTO creature_template VALUES (100, 0, 1, 2, 3), (100, 11, 9, 9, 9);
                CREATE TABLE gameobject_template (entry, patch, type, data1);
                CREATE TABLE item_template (entry, patch, disenchant_id);
            ''')
            for kind in NAMES:
                db.execute(f'''
                    CREATE TABLE {kind}_loot_template (
                        entry, item, groupid, patch_min, patch_max, mincountOrRef,
                        maxcount, ChanceOrQuestChance)
                ''')
            db.executescript('''
                INSERT INTO creature_loot_template VALUES
                    (1, 10, 0, 0, 10, 1, 1, 100),
                    (1, 11, 0, 0, 9, 1, 1, 100),
                    (1, 12, 0, 0, 10, 1, 1, 0),
                    (1, 0, 0, 0, 10, -20, 1, 100);
                INSERT INTO pickpocketing_loot_template VALUES
                    (2, 13, 0, 0, 10, 1, 1, 100);
                INSERT INTO skinning_loot_template VALUES
                    (3, 13, 0, 0, 10, 1, 1, 100),
                    (3, 14, 0, 0, 10, 1, 1, 100);
            ''')
            users, covered, _, _ = measure(db, [
                trace('a', response(11), response(12), response(13, loot_type=2)),
                trace('b', response(10, checkpoint='opening')),
                trace('c', response(10), origin='candidate'),
                trace('d', response(10), response(14, loot_type=2)),
            ])

        self.assertEqual(len(users['creature']), 3)
        self.assertEqual(covered, {
            'creature': ('d', (1, 10, 0, 0, 10)),
            'skinning': ('d', (3, 14, 0, 0, 10)),
        })
