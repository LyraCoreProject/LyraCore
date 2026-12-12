from pathlib import Path
import sys
import unittest


sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import combat_breadth as combat


def packet(opcode, **fields):
    return {
        'checkpoint': 'attack',
        'opcode': opcode,
        'fields': {name: {'value': value} for name, value in fields.items()},
    }


def trace(scenario, *packets, origin='golden', **metadata):
    return {
        'header': {'scenario': scenario, 'origin': {'kind': origin}},
        'packets': packets,
        **metadata,
    }


class CombatBreadthTests(unittest.TestCase):
    def test_white_swing_uses_result_bits_and_state(self):
        swing = dict(attacker=1, victim=2, spell=0, hit_info=0x402, damage=3, victim_state=1)
        opcode = combat.SMSG_ATTACKERSTATEUPDATE
        self.assertEqual(list(combat.packet_outcomes(packet(opcode, **swing))), ['swing_normal'])
        swing.update(hit_info=0xC02, damage=1)
        self.assertEqual(list(combat.packet_outcomes(packet(opcode, **swing))), ['swing_block'])
        swing.update(hit_info=0x10, damage=0, victim_state=6)
        self.assertEqual(list(combat.packet_outcomes(packet(opcode, **swing))), ['swing_evade'])
        swing.update(spell=53)
        self.assertEqual(list(combat.packet_outcomes(packet(opcode, **swing))), [])

    def test_spell_coverage_uses_damage_or_explicit_miss(self):
        opcode = combat.SMSG_SPELLNONMELEEDAMAGELOG
        damage = dict(spell=53, caster=1, target=2, hit_info=2, damage=6, periodic=0)
        self.assertEqual(list(combat.packet_outcomes(packet(opcode, **damage))), ['spell_critical'])
        damage['periodic'] = 1
        self.assertEqual(list(combat.packet_outcomes(packet(opcode, **damage))), [])
        miss = {'value': {'guid': {'value': 2}, 'reason': {'value': 11}, 'reflect': {'value': 0}}}
        go = packet(combat.SMSG_SPELL_GO, spell=53, caster=1, hits=[{'value': 3}], misses=[miss])
        self.assertEqual(list(combat.packet_outcomes(go)), ['spell_miss_11'])

    def test_only_complete_golden_traces_count(self):
        damage = packet(combat.SMSG_SPELLNONMELEEDAMAGELOG,
                        spell=53, caster=1, target=2, hit_info=2, damage=6, periodic=0)
        traces = [trace('b', damage), trace('a', damage, spell_roll_check={}),
                  trace('c', damage), trace('0', damage, origin='synthetic')]
        users, evidence, handled, _ = combat.measure(None, traces)
        self.assertEqual(evidence, {'spell_critical': ('b', 'spell_critical')})
        self.assertEqual(users['spell_critical'], {'spell_critical'})
        self.assertNotIn('spell_miss_11', handled)
