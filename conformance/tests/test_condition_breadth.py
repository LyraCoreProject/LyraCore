from pathlib import Path
import sqlite3
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import condition_breadth as conditions


class ConditionBreadthTests(unittest.TestCase):
    def test_composition_credits_only_determined_operands(self):
        rows = {
            1: (8, (25, 0, 0, 0), 0),
            2: (15, (10, 1, 0, 0), 0),
            3: (conditions.OR, (1, 2, 0, 0), 1),
            4: (conditions.NOT, (2, 0, 0, 0), 0),
            5: (conditions.AND, (1, 2, 6, 7), 0),
            6: (23, (88, 1, 0, 0), 0),
            7: (7, (164, 50, 0, 0), 0),
        }
        self.assertEqual(list(conditions._proved(rows, 3, False)), [(conditions.OR, 3)])
        self.assertEqual(list(conditions._proved(rows, 3, True)),
                         [(conditions.OR, 3), (8, 1), (15, 2)])
        self.assertEqual(list(conditions._proved(rows, 4, False)),
                         [(conditions.NOT, 4), (15, 2)])
        self.assertEqual(list(conditions._proved(rows, 5, False)), [(conditions.AND, 5)])
        self.assertEqual(list(conditions._proved(rows, 5, True)),
                         [(conditions.AND, 5), (8, 1), (15, 2), (23, 6), (7, 7)])

    def test_rejects_missing_and_cyclic_graphs(self):
        rows = {
            1: (conditions.AND, (2, 3, 0, 0), 0),
            2: (conditions.NOT, (1, 0, 0, 0), 0),
            3: (conditions.OR, (4, 5, 0, 0), 0),
        }
        self.assertFalse(conditions._valid_graph(rows, 2))
        self.assertFalse(conditions._valid_graph(rows, 3))

    def test_vendor_coverage_requires_reviewed_refusal_and_complete_listing(self):
        with sqlite3.connect(':memory:') as connection:
            self.addCleanup(connection.close)
            connection.executescript("""
                CREATE TABLE conditions(condition_entry, type, value1, value2, value3,
                                        value4, flags);
                INSERT INTO conditions VALUES (0, 0, 0, 0, 0, 0, 0),
                                              (4000, 24, 0, 0, 0, 0, 0),
                                              (4001, 24, 1, 0, 0, 0, 0),
                                              (5000, 20, 1, 5, 0, 0, 0);
                CREATE TABLE npc_vendor(entry, item, condition_id);
                INSERT INTO npc_vendor VALUES (11188, 14526, 4000);
            """)
            guid = (0xF130 << 48) | (11188 << 24) | 5

            def packet(checkpoint, opcode, **fields):
                return {'checkpoint': checkpoint, 'opcode': opcode, 'fields': {
                    name: {'value': value} for name, value in fields.items()
                }}

            scenario = 'vendor_offers'
            listing = packet('condition_list', 415, guid=guid,
                             items=[{'value': {'entry': {'value': 3371}}}])
            refusal = packet('condition_refusal', 421, guid=guid, entry=14526, reason=0)
            trace = {'header': {
                'scenario': scenario, 'origin': {'kind': 'golden'},
                'scenario_sha256': conditions.SCENARIO_HASHES[scenario],
            }, 'packets': [listing]}
            self.assertEqual(conditions.measure(connection, [trace])[1], {})
            trace['packets'].append(refusal)
            users, covered, handled, _ = conditions.measure(connection, [trace])
            self.assertEqual(users, {24: {4000, 4001}, 20: {5000}})
            self.assertEqual(handled, {20, 24})
            self.assertEqual(covered, {24: (scenario, 4000)})
            trace['header']['scenario_sha256'] = 'changed fixture'
            self.assertEqual(conditions.measure(connection, [trace])[1], {})

    def test_default_greeting_proves_only_unambiguous_higher_priority_failures(self):
        db = sqlite3.connect(':memory:')
        self.addCleanup(db.close)
        db.executescript('''
            CREATE TABLE gossip_menu (entry, text_id, condition_id);
            INSERT INTO gossip_menu VALUES (3043, 3755, 0), (3043, 3756, 3756), (3043, 3757, 3757);
        ''')
        scenario = 'gossip_world_conditions'
        guid = (conditions.CREATURE_HIGH_GUID << 48) | (10917 << 24) | 1
        packet = {'checkpoint': 'instance_data_greeting', 'opcode': conditions.SMSG_GOSSIP_MESSAGE,
                  'fields': {'guid': {'value': guid}, 'text_id': {'value': 3755}}}
        traces = {scenario: [{'packets': [packet]}]}
        with patch.object(conditions, '_creatures', return_value={10917: (3043,)}):
            self.assertEqual(list(conditions._greeting_evidence(db, traces)),
                             [(scenario, 3756, False), (scenario, 3757, False)])
            db.execute('UPDATE gossip_menu SET text_id=3755 WHERE condition_id=3756')
            self.assertEqual(list(conditions._greeting_evidence(db, traces)), [])
