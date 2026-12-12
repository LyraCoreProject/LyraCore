from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from loot_rule_breadth import Row, item_paths, matching_paths


def row(kind, entry, item, *, group=0, minimum=1, maximum=1, chance=100, condition=0):
    return Row((kind, entry, group, item, 0, 10), minimum, maximum, chance, condition)


class LootRuleBreadthTests(unittest.TestCase):
    def test_reference_paths_keep_selectors_conditions_and_ambiguity(self):
        direct = row('creature', 1, 5)
        reference = row('creature', 1, 0, minimum=-2, maximum=3, condition=9)
        # This second visit to template 2 names a group and terminates there.
        select_group = row('reference', 2, 0, minimum=-2, group=3)
        equal = row('reference', 2, 5, group=3, maximum=2, chance=0)
        quest = row('reference', 2, 6, group=4, chance=-100)
        loop = row('reference', 2, 1, minimum=-2)
        paths = tuple(item_paths([direct, reference], {2: [select_group, equal, quest, loop]}))

        self.assertEqual(len(paths), 4)
        self.assertEqual(len(matching_paths(paths, 5, 1)), 3)
        self.assertEqual(len(matching_paths(paths, 5, 2)), 2)
        selected, = [path for path in paths if 'group_reference' in path.rules]
        self.assertEqual(selected.keys, (reference.key, select_group.key, equal.key))
        self.assertEqual(selected.rules,
                         {'reference', 'group_reference', 'condition', 'group', 'equal_group'})
        gated, = matching_paths(paths, 6, 1)
        self.assertEqual(gated.rules, {'reference', 'condition', 'group', 'quest'})
