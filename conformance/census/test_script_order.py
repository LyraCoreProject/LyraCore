import copy
import sqlite3
import unittest

from compare_sample import compare
from script_order import compare_packets, load_rows, tie_count
from test_compare_sample import sample


class ScriptOrderTests(unittest.TestCase):
    def setUp(self):
        db = sqlite3.connect(':memory:')
        self.addCleanup(db.close)
        db.execute('CREATE TABLE quest_start_scripts (id, delay, priority, command)')
        db.executemany('INSERT INTO quest_start_scripts VALUES (?, ?, ?, ?)',
                       [(4964, 8, 0, cmd) for cmd in (0, 7, 1)])
        self.rows = load_rows(db, 'quest_start_scripts', 4964)
        self.left = [dict(row=i, invocation='accept-1', packet=dict(
            opcode=op, fields=dict(value=i), checkpoint='accept', character='actor'))
            for i, op in enumerate((150, 408, 259))]
        self.right = copy.deepcopy([self.left[0], self.left[2], self.left[1]])

    def result(self):
        return compare_packets(self.rows, self.left, self.right)

    def test_count_only_otherwise_passing_cases(self):
        self.assertEqual(self.result(), 'tied')
        evidence = dict(rows=self.rows, reference=self.left, candidate=self.right)
        reports = [compare(sample(), sample(), ok, scripts=evidence) for ok in (True, False)]
        reports.append(compare(sample(), sample(), True))
        self.assertEqual(tie_count(reports), 1)
        self.assertEqual(compare_packets(self.rows, self.left, self.left), 'exact')

    def test_missing_duplicate_and_changed_content(self):
        self.right.pop()
        self.assertEqual(self.result(), 'different')
        self.right.append(self.right[0])
        self.assertEqual(self.result(), 'different')
        self.right[-1] = copy.deepcopy(self.left[1])
        self.right[-1]['packet']['fields']['value'] = 99
        self.assertEqual(self.result(), 'different')

    def test_boundaries(self):
        for key in ('delay', 'priority', 'id', 'table'):
            with self.subTest(key=key):
                original = self.rows[2][key]
                self.rows[2][key] = 'event_scripts' if key == 'table' else original + 1
                self.assertEqual(self.result(), 'different')
                self.rows[2][key] = original
        self.right[1]['invocation'] = 'accept-2'
        self.assertEqual(self.result(), 'different')

    def test_unrelated_packet_is_a_barrier(self):
        for trace in (self.left, self.right):
            trace.insert(2, dict(packet=dict(opcode=169, fields={})))
        self.assertEqual(self.result(), 'different')

    def test_no_permutation_within_one_command(self):
        for item in self.left + self.right:
            item['row'] = 0
        self.assertEqual(self.result(), 'different')
