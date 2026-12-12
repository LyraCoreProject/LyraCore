import importlib.util
from pathlib import Path
import sqlite3
import unittest


spec = importlib.util.spec_from_file_location(
    'quest_breadth', Path(__file__).parents[1] / 'quest_breadth.py')
quests = importlib.util.module_from_spec(spec)
spec.loader.exec_module(quests)


def trace(scenario, *packets, origin='golden'):
    return {
        'header': {'scenario': scenario, 'origin': {'kind': origin}},
        'packets': [{'opcode': opcode, 'fields': {'entry': {'type': 'unsigned', 'value': entry}}}
                    for opcode, entry in packets],
    }


class QuestBreadthTests(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(':memory:')
        self.addCleanup(self.db.close)
        slots = ', '.join(f'{field}{i} INTEGER DEFAULT 0' for i in range(1, 5)
                          for field in ('ReqItemId', 'ReqItemCount', 'ReqCreatureOrGOId',
                                        'ReqCreatureOrGOCount', 'ReqSpellCast'))
        self.db.executescript(f'''
            CREATE TABLE quest_template(
                entry, patch DEFAULT 10, Method DEFAULT 2, SpecialFlags DEFAULT 0,
                RepObjectiveFaction DEFAULT 0, RewOrReqMoney DEFAULT 0, LimitTime DEFAULT 0,
                {slots});
            CREATE TABLE areatrigger_involvedrelation(id, quest);
        ''')

    def quest(self, entry, **fields):
        row = {'entry': entry, **fields}
        self.db.execute(f"INSERT INTO quest_template ({','.join(row)}) "
                        f"VALUES ({','.join('?' for _ in row)})", tuple(row.values()))

    def test_latest_patch_precedes_activity_filter_and_each_kind_counts_once_per_quest(self):
        self.quest(1, patch=9, LimitTime=10)
        self.quest(1, ReqItemId1=4, ReqItemCount1=2, ReqItemId4=5, ReqItemCount4=1,
                   ReqCreatureOrGOId3=-5, ReqCreatureOrGOCount3=2, RewOrReqMoney=-1)
        self.quest(1, patch=11, RepObjectiveFaction=7)
        self.quest(2, patch=8, LimitTime=1)
        self.quest(2, Method=3)
        self.quest(3, patch=4, ReqItemId1=5, ReqCreatureOrGOId2=2, RewOrReqMoney=1)
        self.quest(4, patch=11)
        self.quest(0)
        users, _, _, _ = quests.measure(self.db, [])
        self.assertEqual(users, {quests.ITEM: {1}, quests.GAMEOBJECT: {1}, quests.MONEY: {1},
                                 quests.NO_OBJECTIVE: {3}})

    def test_cast_targets_and_completion_gates_have_distinct_handling(self):
        self.quest(1, ReqCreatureOrGOId1=4, ReqCreatureOrGOCount1=2,
                   ReqCreatureOrGOId2=3, ReqCreatureOrGOCount2=1, ReqSpellCast2=18,
                   ReqCreatureOrGOId4=-5, ReqCreatureOrGOCount4=2, ReqSpellCast4=12,
                   RepObjectiveFaction=4, LimitTime=60)
        users, _, handled, names = quests.measure(self.db, [])
        self.assertEqual(set(users), {quests.CREATURE, quests.CAST_CREATURE, quests.CAST_GAMEOBJECT,
                                      quests.REPUTATION, quests.TIMED})
        self.assertEqual(set(users) - handled, {quests.CAST_GAMEOBJECT, quests.REPUTATION})
        self.assertTrue(set(users) <= names.keys())

    def test_event_packet_proves_only_event_credit_and_ignores_item_or_offer_entries(self):
        self.quest(1, SpecialFlags=2, ReqItemId1=2, ReqItemCount1=1)
        self.quest(2, SpecialFlags=3, ReqSpellCast1=12)
        self.db.executemany('INSERT INTO areatrigger_involvedrelation VALUES (?, 1)', [(7,), (8,)])
        traces = [trace('arbitrary', (0x198, 1), (0x19A, 2), (0x18D, 2), (0x191, 99)),
                  trace('quest_progress', (0x198, 2), origin='candidate')]
        users, covered, _, _ = quests.measure(self.db, traces)
        self.assertEqual(users, {quests.AREA_TRIGGER: {1}, quests.ITEM: {1}, quests.EVENT: {2}})
        self.assertEqual(covered, {quests.AREA_TRIGGER: ('arbitrary', 1)})

    def test_auto_complete_can_skip_objectives_and_evidence_is_order_independent(self):
        self.quest(1, Method=0, RepObjectiveFaction=9, RewOrReqMoney=-10)
        self.quest(2, ReqItemId1=3, ReqItemCount1=1)
        self.quest(3, ReqItemId1=4, ReqItemCount1=2)
        self.quest(4)
        traces = [trace('z', (0x191, 2)),
                  trace('a', (0x191, 3), (0x191, 2), (0x191, 4), (0x191, 1))]
        for order in (traces, reversed(traces)):
            _, covered, _, _ = quests.measure(self.db, order)
            self.assertEqual(covered, {quests.ITEM: ('a', 2), quests.MONEY: ('a', 1),
                                       quests.NO_OBJECTIVE: ('a', 4)})


if __name__ == '__main__':
    unittest.main()
