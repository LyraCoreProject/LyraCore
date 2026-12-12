import importlib.util
import json
from pathlib import Path
import sqlite3
import unittest


spec = importlib.util.spec_from_file_location('breadth', Path(__file__).parents[1] / 'breadth.py')
breadth = importlib.util.module_from_spec(spec)
spec.loader.exec_module(breadth)

PLAYER = 3
CREATURE = 0xF130_0000_0000_0001
ITEM = 0x4000_0000_0000_0002
TABLE = {'effects': [2, 6], 'auras': [3], 'targets': [1, 6], 'named_spells': ['Charge'],
         'spell_keyed': {'effects': {}, 'auras': {}, 'targets': {'26': 'module path'}}}
NAMES = {'effects': {'2': {'name': 'SPELL_EFFECT_SCHOOL_DAMAGE'}}, 'auras': {}, 'targets': {}}


def field(kind, value):
    return {'type': kind, 'value': value}


def spell_go(spell):
    return {'opcode': breadth.SMSG_SPELL_GO, 'fields': {'spell': field('unsigned', spell)}}


def update(guid, words):
    values = {f'field_{index}': field('unsigned', spell) for index, spell in words.items()}
    unit = {'guid': field('guid', guid), 'values': field('object', values)}
    return {'opcode': 0x0A9, 'fields': {'objects': field('list', [field('object', unit)])}}


def trace(scenario, *packets):
    return {'header': {'scenario': scenario,
                       'origin': {'kind': 'golden', 'provenance': {'database_commit': 'abc'}}},
            'packets': list(packets)}


class BreadthTests(unittest.TestCase):
    def setUp(self):
        self.connection = sqlite3.connect(':memory:')
        self.addCleanup(self.connection.close)
        slots = ', '.join(f'effect{i}, effectApplyAuraName{i}, effectImplicitTargetA{i}, '
                          f'effectImplicitTargetB{i}' for i in (1, 2, 3))
        self.connection.executescript(f'''
            CREATE TABLE spell_template(entry, build, name, {slots});
        ''')

    def spell(self, entry, name, *slots, build=5875):
        values = [value for slot in slots for value in slot]
        values += [0] * (12 - len(values))
        self.connection.execute('INSERT INTO spell_template VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)',
                                (entry, build, name, *values))

    def results(self, traces, ids, blocked=()):
        spells = breadth.spell_rows(self.connection)
        cast, aura = breadth.trace_evidence(traces)
        return {result['dimension'].key: result for result in
                (breadth.measure(dimension, spells, ids, cast, aura, TABLE, list(blocked))
                 for dimension in breadth.dimensions())}, spells

    def test_spell_rows_take_the_latest_build_and_drop_empty_slots(self):
        self.spell(1, 'Old', (2, 0, 6, 0), build=4000)
        self.spell(1, 'Fireball', (2, 0, 6, 0), (6, 3, 6, 0))
        self.spell(1, 'Future', (10, 0, 1, 0), build=6000)
        self.assertEqual(breadth.spell_rows(self.connection),
                         {1: ('Fireball', (breadth.Slot(2, 0, 6, 0), breadth.Slot(6, 3, 6, 0)))})

    def test_traces_give_cast_spells_and_unit_aura_words_only(self):
        traces = [trace('cast', spell_go(10), {'opcode': breadth.SMSG_SPELL_GO, 'fields': {}}),
                  trace('auras', update(PLAYER, {47: 20, 94: 21, 95: 99, 46: 98}),
                        update(CREATURE, {50: 22}), update(ITEM, {47: 97}), update(PLAYER, {48: 0}))]
        cast, aura = breadth.trace_evidence(traces)
        self.assertEqual(cast, {('cast', 10)})
        self.assertEqual(aura, {('auras', 20), ('auras', 21), ('auras', 22)})

    def test_weights_coverage_and_handling_follow_the_rules(self):
        self.spell(1, 'Fireball', (2, 0, 6, 0), (6, 3, 6, 0))
        self.spell(2, 'Shadow Bolt', (2, 0, 6, 0))
        self.spell(3, 'Charge', (96, 0, 6, 0))
        self.spell(4, 'Totem', (87, 0, 41, 0))
        self.spell(5, 'Creature aura', (2, 0, 1, 0), (6, 3, 1, 0))
        self.spell(6, 'Pick Lock', (33, 0, 26, 0))
        # Spell 5 is not trainable, but its aura covers the aura slot's kinds, not its damage slot.
        traces = [trace('a', spell_go(2)), trace('b', update(PLAYER, {47: 5}))]
        results, _ = self.results(traces, {1: 'Fireball', 2: 'Shadow Bolt', 3: 'Charge', 4: 'Totem',
                                           6: 'Pick Lock'})
        effects, auras, targets = results['effects'], results['auras'], results['targets']
        self.assertEqual(effects['kinds'], [2, 6, 33, 87, 96])
        self.assertEqual(effects['covered'], {2: ('a', 2), 6: ('b', 5)})
        self.assertEqual(sorted(effects['handled'] & set(effects['users'])), [2, 6, 96])
        self.assertEqual(auras['covered'], {3: ('b', 5)})
        self.assertEqual(targets['covered'], {6: ('a', 2)})
        self.assertEqual(sorted(targets['handled'] & set(targets['users'])), [6, 26])
        self.assertEqual(breadth.totals(effects), {
            'name': 'Spell effects', 'kinds': 5, 'covered': 2, 'weight': 6, 'covered_weight': 3,
            'unhandled': 2, 'blocked': 0})

    def test_blocked_kinds_leave_the_universe_and_need_a_reason(self):
        self.spell(1, 'Fireball', (2, 0, 6, 0))
        self.spell(2, 'Totem', (87, 0, 0, 0))
        ids = {1: 'Fireball', 2: 'Totem'}
        blocked = [{'dimension': 'effects', 'kind': 87, 'reason': 'Cannot record.'}]
        results, _ = self.results([trace('a', spell_go(1))], ids, blocked)
        self.assertEqual(results['effects']['kinds'], [2])
        self.assertTrue(breadth.meets(breadth.totals(results['effects'])))
        for entry in ({'dimension': 'effects', 'kind': 87, 'reason': ' '},
                      {'dimension': 'effects', 'kind': 87}):
            with self.assertRaisesRegex(ValueError, 'reason'):
                self.results([], ids, [entry])
        with self.assertRaisesRegex(ValueError, 'no trainable spell uses'):
            self.results([], ids, [{'dimension': 'effects', 'kind': 5, 'reason': 'x'}])

    def test_percent_rounds_down_and_the_threshold_uses_exact_weights(self):
        self.assertEqual(breadth.percent(839, 1590), '52.7%')
        self.assertEqual(breadth.percent(1, 1), '100.0%')
        self.assertEqual(breadth.percent(0, 0), 'n/a')
        self.assertTrue(breadth.meets({'weight': 20, 'covered_weight': 19}))
        self.assertFalse(breadth.meets({'weight': 1000, 'covered_weight': 949}))
        self.assertFalse(breadth.meets({'weight': 0, 'covered_weight': 0}))

    def test_report_and_summary_are_deterministic_and_rank_by_weight(self):
        self.spell(1, 'Fireball', (2, 0, 6, 0))
        self.spell(2, 'Totem', (87, 0, 0, 0))
        self.spell(3, 'Totem', (87, 0, 0, 0))
        self.spell(4, 'Charge', (96, 0, 0, 0))
        ids = {1: 'Fireball', 2: 'Totem', 3: 'Totem', 4: 'Charge'}
        traces = [trace('a', spell_go(1))]
        revision = ('v0.2.0-conformance.1', 'f' * 40)
        results, spells = self.results(traces, ids)
        report = breadth.render(list(results.values()), NAMES, spells, revision, 'abc')
        again, spells = self.results(list(reversed(traces)), dict(reversed(ids.items())))
        self.assertEqual(report, breadth.render(list(again.values()), NAMES, spells, revision, 'abc'))
        self.assertIn('| Spell effects | 1 / 3 | 25.0% (1 / 4) | 1 | 0 | no |', report)
        self.assertIn('| 1 | 87 | unknown | 2 | no | 2 Totem, 3 Totem |', report)
        self.assertIn('| 2 | 96 | unknown | 1 | yes | 4 Charge |', report)
        self.assertIn('| 2 | SPELL_EFFECT_SCHOOL_DAMAGE | 1 | yes | `a` spell 1 |', report)
        summary = json.loads(breadth.summary(list(results.values()), revision))
        self.assertEqual(summary['threshold_percent'], 95)
        self.assertEqual(summary['dimensions'][0]['covered_weight'], 1)

    def test_content_uses_its_own_ids_and_keeps_handling_separate_from_coverage(self):
        dimension = breadth.Dimension('doors', 'Door types', unit='door', method='Count doors.')
        result = breadth.rank(dimension, {0: {2, 1}, 1: {3}, 2: {4}}, {1: ('open', 3)},
                              {0}, [{'dimension': 'doors', 'kind': 2, 'reason': 'Retired'}])
        result['labels'] = {0: 'Locked', 1: 'Open', 2: 'Old'}
        report = breadth.render([result], {}, {}, ('tag', 'sha'), 'db')
        self.assertIn('| Door types | 1 / 2 | 33.3% (1 / 3) | 1 | 1 | no |', report)
        self.assertIn('| 1 | 0 | Locked | 2 | yes | 1, 2 |', report)
        self.assertIn('| 1 | Open | 1 | no | `open` door 3 |', report)
        self.assertIn('| 2 | Old | Retired |', report)

    def test_traces_must_share_one_database_commit(self):
        other = trace('b')
        other['header']['origin']['provenance']['database_commit'] = 'def'
        with self.assertRaises(SystemExit):
            breadth.database_commit([trace('a'), other])
        self.assertEqual(breadth.database_commit([trace('a')]), 'abc')

    def test_committed_tables_name_every_kind_they_list(self):
        table = json.loads((breadth.DATA / 'spell-handled.json').read_text())
        names = json.loads((breadth.DATA / 'spell-kind-names.json').read_text())
        for key in ('effects', 'auras', 'targets'):
            for kind in table[key] + [int(kind) for kind in table['spell_keyed'][key]]:
                self.assertIn(str(kind), names[key], f'{key} {kind}')


if __name__ == '__main__':
    unittest.main()
