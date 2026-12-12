from pathlib import Path
import sqlite3
import sys
import unittest
from unittest.mock import patch


sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import proc_breadth as proc


def packet(opcode, checkpoint='hit', **fields):
    return {
        'checkpoint': checkpoint,
        'opcode': opcode,
        'fields': {name: {'value': value} for name, value in fields.items()},
    }


def trace(*packets, **metadata):
    return {
        'header': {'scenario': 'shield', 'origin': {'kind': 'golden'}},
        'packets': packets,
        **metadata,
    }


class ProcBreadthTests(unittest.TestCase):
    def test_build_matched_overrides_inherit_and_zero_uses_the_header(self):
        with sqlite3.connect(':memory:') as connection:
            connection.executescript('''
                CREATE TABLE spell_template(entry, build, procFlags);
                INSERT INTO spell_template VALUES (1, 5875, 1), (2, 5875, 2), (3, 5875, 8),
                    (4, 5875, 16), (4, 6000, 64);
                CREATE TABLE spell_chain(spell_id, first_spell, build_min, build_max);
                INSERT INTO spell_chain VALUES (2, 1, 0, 5875), (3, 1, 0, 5875), (4, 1, 6000, 7000);
                CREATE TABLE spell_proc_event(entry, procFlags, build_min, build_max);
                INSERT INTO spell_proc_event VALUES (1, 12, 0, 5875), (1, 64, 5876, 7000),
                    (3, 0, 0, 5875);
            ''')
            trainable = [{'spells': [{'id': entry} for entry in (2, 3, 4)]}]
            with patch.object(proc, 'counts', return_value=trainable):
                self.assertEqual(proc.universe(connection), {4: {2}, 8: {2, 3}, 16: {4}})

    def test_proc_requires_ordered_witness_with_matching_spell_and_actor(self):
        with patch.object(proc, 'universe', return_value={8: {324}}), patch.object(
            proc, 'WITNESSES',
            {('shield', 'hit', 324, 8): ((0x14A, {'victim': 1}), (0x250, {'caster': 1, 'spell': 26364}))},
        ):
            swing = packet(0x14A, victim=1)
            damage = packet(0x250, caster=1, spell=26364)
            wrong_actor = packet(0x250, caster=2, spell=26364)
            wrong_step = packet(0x250, 'later', caster=1, spell=26364)
            insufficient = [
                trace(damage), trace(damage, swing), trace(swing, wrong_actor),
                trace(swing, wrong_step), trace(swing, damage, roll_check={}),
            ]
            self.assertEqual(proc.measure(None, insufficient)[1], {})
            self.assertEqual(proc.measure(None, [trace(swing, damage)])[1], {8: ('shield', 324)})


class InnerFireEvidenceTests(unittest.TestCase):
    def test_charge_must_drop_on_the_defender_after_each_hit(self):
        def update(step, charges, guid=5, **fields):
            values = {key: {'value': value} for key, value in dict(field_113=charges, **fields).items()}
            obj = {'guid': {'value': guid}, 'values': {'value': values}}
            return packet(169, step, objects=[{'value': obj}])

        def evidence(*packets):
            sample = trace(*packets)
            name = 'inner_fire_strikes'
            sample['header'].update(scenario=name, scenario_sha256=proc.DUELS[name])
            return [kind for kind, _ in proc.sequence_evidence(sample)]

        aura = update('inner_fire', 19, field_47=588)
        melee = packet(592, 'melee', caster=4, target=5, spell=2816, damage=186)
        ranged = packet(592, 'ranged', caster=4, target=5, spell=23675, damage=93)
        first = update('melee', 18)
        second = update('ranged', 17)
        self.assertEqual(evidence(aura, melee, first, ranged, second), [0x20, 0x200])
        self.assertEqual(evidence(aura, first, melee, ranged, second), [])
        self.assertEqual(evidence(aura, melee, update('melee', 18, guid=4)), [])
        self.assertEqual(evidence(aura, melee, first, ranged, update('ranged', 18)), [0x20])


class SealProcEvidenceTests(unittest.TestCase):
    def test_the_trigger_and_damage_must_reach_the_same_observer_in_order(self):
        def update(step, guid, **fields):
            values = {key: {'value': value} for key, value in fields.items()}
            obj = {'guid': {'value': guid}, 'values': {'value': values}}
            return packet(169, step, objects=[{'value': obj}])

        sample = trace(
            update('seal', 4, field_47=21084),
            packet(323, 'swing', attacker=4, victim=5),
            packet(330, 'swing', attacker=4, victim=5, spell=0, damage=2),
            packet(592, 'swing', caster=4, target=5, spell=25742, school=1, damage=1),
            update('swing', 5, field_22=49),
        )
        sample['header'].update(scenario='seal_swing', characters={'challenger': 4, 'challenged': 5},
                                scenario_sha256=proc.CHALLENGED_DUELS['seal_swing'])
        for p in sample['packets']:
            p['character'] = 'challenged'
        self.assertEqual(list(proc.sequence_evidence(sample)), [(4, ('seal_swing', 21084))])
        sample['packets'][3]['character'] = 'challenger'
        self.assertEqual(list(proc.sequence_evidence(sample)), [])
        sample['packets'][3]['character'] = 'challenged'
        self.assertEqual(list(proc.sequence_evidence(dict(sample, packets=sample['packets'][::-1]))), [])


class KillProcEvidenceTests(unittest.TestCase):
    def test_soul_siphon_requires_the_same_victim_and_caster_aura(self):
        step = 'drain_soul'
        victim = 17379391167980151405

        def update(guid, **fields):
            values = {key: {'value': value} for key, value in fields.items()}
            obj = {'guid': {'value': guid}, 'values': {'value': values}}
            return packet(169, step, objects=[{'value': obj}])

        sample = trace(
            packet(306, step, caster=3, spell=11675),
            update(3, field_47=11675, field_144=11675),
            packet(590, step, caster=3, target=victim, spell=11675, aura=3, damage=91),
            packet(501, step, killer=3, victim=victim),
            packet(311, step, duration=10000, slot=1),
            packet(358, step, guid=3, entry=6265, count=1),
            update(3, field_47=0, field_48=18371),
        )
        sample['header'].update(scenario='soul_siphon_kill', character_guid=3, scenario_sha256=proc.SIPHON)
        self.assertEqual(list(proc.sequence_evidence(sample)), [(2, ('soul_siphon_kill', 11675))])
        sample['packets'][3]['fields']['victim']['value'] += 1
        self.assertEqual(list(proc.sequence_evidence(sample)), [])
        sample['packets'][3]['fields']['victim']['value'] = victim
        sample['packets'] = (*sample['packets'][:-1], update(5, field_47=0, field_48=18371))
        self.assertEqual(list(proc.sequence_evidence(sample)), [])
