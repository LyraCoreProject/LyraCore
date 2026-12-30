import json
import re
import unittest

from unit_bench import (
    OUTFIT_CHARACTER_AURAS, OUTFIT_CREATURE_AURAS, OUTFIT_ITEMS, READ_LIMITS, character_name, comparison, delta,
    lookup_failures, missing_metrics, outfit, over_limit, parse_metrics, reads, stopped_early, window_costs,
)

SHARD = 'c200aa'

BEFORE = '''# HELP spacetime_num_txns_total The cumulative number of transactions
# TYPE spacetime_num_txns_total counter
spacetime_num_txns_total{committed="true",db="c200aa",reducer="tick_creatures",txn_type="Reducer"} 20
spacetime_reducer_plus_query_duration_sec_bucket{db="c200aa",reducer="tick_creatures",le="0.005"} 10
spacetime_reducer_plus_query_duration_sec_bucket{db="c200aa",reducer="tick_creatures",le="0.01"} 10
spacetime_reducer_plus_query_duration_sec_bucket{db="c200aa",reducer="tick_creatures",le="+Inf"} 10
spacetime_reducer_plus_query_duration_sec_sum{db="c200aa",reducer="tick_creatures"} 0.01
spacetime_reducer_plus_query_duration_sec_count{db="c200aa",reducer="tick_creatures"} 10
spacetime_txn_cpu_time_sec_sum{db="c200aa",reducer="tick_creatures",txn_type="Reducer"} 0.005
spacetime_num_rows_inserted_total{db="c200aa",reducer_or_query="tick_creatures",table_id="4097",table_name="game_world_entity",txn_type="Reducer"} 100
'''

# Four firings after BEFORE. Three commit: each reports a write and a read transaction and updates
# two rows of a table with 12 indexes. One rolls back: it reports one transaction and no rows. An
# Sql transaction also writes a row.
AFTER = '''spacetime_num_txns_total{committed="true",db="c200aa",reducer="tick_creatures",txn_type="Reducer"} 26
spacetime_num_txns_total{committed="false",db="c200aa",reducer="tick_creatures",txn_type="Reducer"} 1
spacetime_reducer_plus_query_duration_sec_bucket{db="c200aa",reducer="tick_creatures",le="0.005"} 13
spacetime_reducer_plus_query_duration_sec_bucket{db="c200aa",reducer="tick_creatures",le="0.01"} 14
spacetime_reducer_plus_query_duration_sec_bucket{db="c200aa",reducer="tick_creatures",le="+Inf"} 14
spacetime_reducer_plus_query_duration_sec_sum{db="c200aa",reducer="tick_creatures"} 0.03
spacetime_reducer_plus_query_duration_sec_count{db="c200aa",reducer="tick_creatures"} 14
spacetime_txn_cpu_time_sec_sum{db="c200aa",reducer="tick_creatures",txn_type="Reducer"} 0.013
spacetime_num_rows_inserted_total{db="c200aa",reducer_or_query="tick_creatures",table_id="4097",table_name="game_world_entity",txn_type="Reducer"} 106
spacetime_num_rows_deleted_total{db="c200aa",reducer_or_query="tick_creatures",table_id="4097",table_name="game_world_entity",txn_type="Reducer"} 6
spacetime_num_index_rows_inserted_total{db="c200aa",reducer_or_query="tick_creatures",table_id="4097",table_name="game_world_entity",txn_type="Reducer"} 72
spacetime_num_index_rows_deleted_total{db="c200aa",reducer_or_query="tick_creatures",table_id="4097",table_name="game_world_entity",txn_type="Reducer"} 72
spacetime_num_rows_inserted_total{db="c200aa",reducer_or_query="SELECT * FROM game_account",table_id="4098",table_name="game_account",txn_type="Sql"} 1
spacetime_num_rows_inserted_total{db="ffff",reducer_or_query="tick_creatures",table_id="4097",table_name="game_world_entity",txn_type="Reducer"} 5000
spacetime_num_rows_scanned_total{db="c200aa",txn_type="Reducer"} 30
spacetime_num_rows_scanned_total{db="c200aa",txn_type="Sql"} 10
spacetime_num_index_seeks_total{db="c200aa",txn_type="Reducer"} 6
spacetime_num_bytes_written_total{db="c200aa",txn_type="Reducer"} 4000
'''


def window(after=AFTER, seconds=2):
    costs = window_costs(delta(parse_metrics(BEFORE), parse_metrics(after)), SHARD, seconds)
    costs.update(commit_log_bytes_per_second=100.0, host_cpu_cores=0.5, driver_cpu_cores=0.1)
    return costs


class CharacterNameTest(unittest.TestCase):
    def test_no_name_has_three_equal_letters_in_a_row(self):
        names = {character_name('Bench', index) for index in range(4096)}
        self.assertEqual(len(names), 4096)
        self.assertEqual([name for name in names if re.search(r'(.)\1\1', name)], [])


class ParseMetricsTest(unittest.TestCase):
    def test_reads_labels_with_escapes_and_skips_comments(self):
        samples = parse_metrics('# TYPE x counter\nx{b="say \\"hi\\"",a="back\\\\slash"} 2.5\ny 7\n')
        self.assertEqual(samples, {
            ('x', (('a', 'back\\slash'), ('b', 'say "hi"'))): 2.5,
            ('y', ()): 7.0,
        })

    def test_names_the_metrics_the_adr_lists_that_are_absent(self):
        self.assertEqual(missing_metrics(parse_metrics(AFTER)), [])
        samples = parse_metrics('spacetime_reducer_plus_query_duration_sec_count{db="c200aa",reducer="r"} 1\n')
        self.assertIn('spacetime_num_bytes_written_total', missing_metrics(samples))
        self.assertNotIn('spacetime_reducer_plus_query_duration_sec', missing_metrics(samples))


class ReadLimitTest(unittest.TestCase):
    def test_one_needless_lookup_names_the_table_that_grew(self):
        before = {'move native_world_motion': {'game_world_entity': [20, 4, 16], 'game_aura': [1, 1, 0]}}
        after = {'move native_world_motion': {'game_world_entity': [20, 4, 16], 'game_aura': [2, 2, 0]}}
        self.assertEqual(lookup_failures(before, before), [])
        self.assertIn('move native_world_motion empty or repeated 5 -> 6 (limit 5), game_aura 1 -> 2',
                      lookup_failures(after, before))

    def test_raid_growth_can_fail_inside_both_per_call_limits(self):
        small, large = 'raid-5 gw_group_loot_method', 'raid-40 gw_group_loot_method'
        before = {small: {'game_group': [100, 0, 100]}, large: {'game_group': [135, 0, 135]}}
        after = {**before, large: {'game_group': [136, 0, 135]}}
        self.assertEqual(lookup_failures(after, before),
                         [f'{large} growth from raid-5 lookups 35 -> 36 (limit 35), game_group 35 -> 36'])

    @staticmethod
    def phases(move_seeks=30, moves=50):
        def window(seeks, rows, **firings):
            return {'seconds': 10, 'per_second': {'index_seeks': seeks, 'rows_scanned': rows},
                    'reducers': {name: {'firings': count} for name, count in firings.items()}}
        moving = window(800 + moves * move_seeks, 400 + moves * 12, tick_creatures=80, native_world_motion=moves * 10)
        return {'idle': {'windows': [window(800, 400, tick_creatures=80)] * 2}, 'motion': {'windows': [moving] * 2}}

    def test_counts_a_creature_round_and_what_a_move_adds(self):
        self.assertEqual(reads(self.phases()), {
            'index_seeks per creature round': 100, 'index_seeks per move': 30,
            'rows_scanned per creature round': 50, 'rows_scanned per move': 12})
        self.assertEqual(reads(self.phases(moves=90)), reads(self.phases()))

    def test_one_more_read_per_move_is_over_the_limit(self):
        limits = reads(self.phases())
        self.assertEqual(over_limit(reads(self.phases()), limits), [])
        self.assertEqual(over_limit(reads(self.phases(move_seeks=31)), limits), ['index_seeks per move'])

    def test_a_run_without_moves_or_with_other_limits_is_an_error(self):
        with self.assertRaisesRegex(ValueError, 'native_world_motion did not run'):
            reads(self.phases(moves=0))
        with self.assertRaises(ValueError):
            over_limit(reads(self.phases()), {'index_seeks per move': 30})

    def test_the_committed_limits_name_every_count(self):
        self.assertEqual(json.loads(READ_LIMITS.read_text())['crowd'].keys(), reads(self.phases()).keys())


class WindowCostsTest(unittest.TestCase):
    def test_firings_are_the_duration_count_not_the_transactions(self):
        self.assertEqual(window()['reducers']['tick_creatures']['firings'], 4)

    def test_reducer_time_is_the_change_between_two_scrapes(self):
        cost = window()['reducers']['tick_creatures']
        self.assertAlmostEqual(cost['mean_ms'], 5.0)
        self.assertAlmostEqual(cost['p95_bound_ms'], 10.0)
        self.assertAlmostEqual(cost['busy_ms_per_second'], 10.0)

    def test_cpu_per_firing_adds_the_write_and_read_transactions(self):
        self.assertAlmostEqual(window()['reducers']['tick_creatures']['cpu_ms_per_firing'], 2.0)

    def test_writes_per_firing_count_both_row_versions_of_an_update(self):
        written = window()['tables']['game_world_entity']['by_reducer']['tick_creatures']
        self.assertEqual((written['rows_per_firing'], written['index_entries_per_firing']), (3.0, 36.0))

    def test_other_databases_are_ignored(self):
        self.assertEqual(window()['tables']['game_world_entity']['rows'], 12)

    def test_database_counters_are_per_second(self):
        self.assertEqual(window()['per_second'], {'rows_scanned': 20.0, 'index_seeks': 3.0, 'bytes_written': 2000.0})

    def test_a_p95_above_the_top_finite_bucket_has_no_bound(self):
        samples = parse_metrics('\n'.join([
            'spacetime_reducer_plus_query_duration_sec_bucket{db="c200aa",reducer="tick_melee",le="0.005"} 1',
            'spacetime_reducer_plus_query_duration_sec_bucket{db="c200aa",reducer="tick_melee",le="+Inf"} 2',
            'spacetime_reducer_plus_query_duration_sec_sum{db="c200aa",reducer="tick_melee"} 0.2',
            'spacetime_reducer_plus_query_duration_sec_count{db="c200aa",reducer="tick_melee"} 2',
        ]))
        self.assertIsNone(window_costs(samples, SHARD, 1)['reducers']['tick_melee']['p95_bound_ms'])


def result(*windows):
    return {'cpu_model': 'one', 'parameters': {'seconds': 60}, 'phases': {'idle': {'windows': list(windows)}}}


def slower(sum_seconds):
    return window(AFTER.replace('_sum{db="c200aa",reducer="tick_creatures"} 0.03',
                                f'_sum{{db="c200aa",reducer="tick_creatures"}} {sum_seconds}'))


class ComparisonTest(unittest.TestCase):
    def test_prints_the_median_spread_and_change(self):
        table = comparison(result(slower(0.03)), result(slower(0.05), slower(0.07), slower(0.09))).splitlines()
        self.assertIn('| idle | tick_creatures mean ms | 5.000 | 15.000 (10.000–20.000) | +200.0% |', table)

    def test_marks_a_change_inside_the_combined_spread(self):
        table = comparison(result(slower(0.03), slower(0.05)), result(slower(0.04))).splitlines()
        self.assertIn('| idle | tick_creatures mean ms | 7.500 (5.000–10.000) | 7.500 | +0.0% (noise) |', table)

    def test_gives_a_p95_bucket_bound_no_change(self):
        table = comparison(result(slower(0.03)), result(slower(0.05))).splitlines()
        self.assertIn('| idle | tick_creatures p95 bucket ms | 10.000 | 10.000 | - |', table)

    def test_shows_a_table_that_leaves_the_top_three(self):
        busy = window(AFTER + ''.join(
            f'spacetime_num_rows_inserted_total{{db="c200aa",reducer_or_query="tick_creatures",table_id="5",'
            f'table_name="{table}",txn_type="Reducer"}} 500\n' for table in ('game_a', 'game_b', 'game_c')))
        table = comparison(result(window()), result(busy)).splitlines()
        self.assertIn('| idle | game_world_entity rows/s | 6.000 | 6.000 | +0.0% (noise) |', table)
        self.assertIn('| idle | game_a rows/s | 0.000 | 250 | - |', table)

    def test_warns_when_the_machines_differ(self):
        other = dict(result(window()), cpu_model='two')
        self.assertTrue(comparison(result(window()), other).startswith('Warning: the results differ in cpu_model'))


class StoppedEarlyTest(unittest.TestCase):
    def test_an_activity_that_falls_below_half_its_median_stopped(self):
        self.assertFalse(stopped_early([10.0, 9.0, 11.0]))
        self.assertTrue(stopped_early([10.0, 10.0, 4.0]))
        self.assertTrue(stopped_early([0.0]))


class RecordingHost:
    """Answers the item query `outfit` makes after each grant and records every call and statement."""

    def __init__(self):
        self.calls, self.statements = [], []

    def call(self, reducer, arguments):
        self.calls.append((reducer, arguments))

    def sql(self, statement):
        self.statements.append(statement)

    def rows(self, query):
        entry = int(query.rsplit('entry = ', 1)[1])
        return [(entry * 10,)]


class OutfitTest(unittest.TestCase):
    def test_a_character_wears_every_equipment_slot_but_shirt_and_tabard_once(self):
        slots = [slot for slot, *_ in OUTFIT_ITEMS]
        self.assertEqual(sorted(slots), [*range(0, 3), *range(4, 18)])

    def test_each_item_moves_into_its_slot_and_each_aura_gets_its_kind(self):
        host = RecordingHost()
        entries = list(range(100, 100 + len(OUTFIT_ITEMS)))
        outfit(host, [7], [9], entries)
        moves = [statement for statement in host.statements if statement.startswith('UPDATE game_item_instance')]
        self.assertEqual(moves[0], 'UPDATE game_item_instance SET slot = 0 WHERE guid = 1000')
        self.assertEqual(moves[-1], 'UPDATE game_item_instance SET slot = 17 WHERE guid = 1160')
        self.assertIn(('debug_fill_aura_slots', [7, 7, False, len(OUTFIT_CHARACTER_AURAS)]), host.calls)
        self.assertIn(('debug_fill_aura_slots', [9, 7, True, len(OUTFIT_CREATURE_AURAS)]), host.calls)
        kinds = [statement for statement in host.statements if statement.startswith('UPDATE game_aura')]
        self.assertEqual(len(kinds), len(OUTFIT_CHARACTER_AURAS) + len(OUTFIT_CREATURE_AURAS))
        self.assertIn('WHERE target_guid = 9 AND slot = 32', kinds[len(OUTFIT_CHARACTER_AURAS)])

    def test_a_raid_outfit_fills_32_buffs_and_16_debuffs(self):
        host = RecordingHost()
        outfit(host, [7], [9], list(range(100, 100 + len(OUTFIT_ITEMS))), raid=True)
        self.assertIn(('debug_fill_aura_slots', [7, 7, False, 32]), host.calls)
        self.assertIn(('debug_fill_aura_slots', [9, 7, True, 16]), host.calls)


if __name__ == '__main__':
    unittest.main()
