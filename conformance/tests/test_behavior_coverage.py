import hashlib
import importlib.util
import json
from pathlib import Path
import unittest
from unittest.mock import Mock


spec = importlib.util.spec_from_file_location('behavior_coverage',
                                             Path(__file__).parents[1] / 'behavior_coverage.py')
coverage = importlib.util.module_from_spec(spec)
spec.loader.exec_module(coverage)


def field(value, kind='unsigned'):
    return {'type': kind, 'value': value}


def example(step, opcode, path, value, request='CMSG_GROUP_INVITE', recipient='a'):
    expected = {'opcode': opcode, 'path': path, 'value': field(value), 'count': 1}
    check = {'character': recipient, 'expect': [expected]}
    action = {'id': step, 'character': 'a', 'send': {'opcode': request},
              'checkpoint': {'characters': [check]}}
    packet = {'character': recipient, 'checkpoint': step, 'opcode': opcode,
              'fields': {path[0]: field(value)}, 'stream': {'kind': 'reply'}}
    return action, packet


def measure(*examples, requests=()):
    steps, packets = zip(*examples)
    return coverage.evidence({'steps': steps, 'characters': [{'id': 'a'}, {'id': 'b'}]},
                             {'header': {'characters': {'a': 1, 'b': 2}}, 'packets': packets},
                             requests)


class BehaviorCoverage(unittest.TestCase):
    def test_result_needs_specific_packet_value_and_matching_assertion(self):
        success = example('failure', 127, ['result'], 0)
        refused = example('success', 127, ['result'], 1)
        self.assertEqual(set(measure(success, refused)), {'Success', 'Refusal'})
        self.assertFalse(measure(example('failure', 127, ['result'], 99)))
        self.assertFalse(measure(example('failure', 104, ['result'], 1)))
        self.assertFalse(measure(example('cancel', 304, ['result'], 2, 'CMSG_CANCEL_CAST')))
        self.assertFalse(measure(success, requests={'CMSG_GROUP_DISBAND'}))
        success[1]['fields']['result'] = field(1)
        self.assertFalse(measure(success))

    def test_full_instance_refusal_requires_the_worldport_ack_and_reason(self):
        ack = 'MSG_MOVE_WORLDPORT_ACK'
        self.assertEqual(set(measure(example('full', 64, ['reason'], 1, ack))), {'Refusal'})
        self.assertFalse(measure(example('full', 64, ['reason'], 2, ack)))
        self.assertFalse(measure(example('full', 64, ['reason'], 1, 'CMSG_AREATRIGGER')))
        self.assertFalse(measure(example('full', 62, ['map'], 1, ack)))

    def test_checkpoint_recipient_count_and_silence(self):
        step, packet = example('invite', 127, ['result'], 0)
        self.assertFalse(measure((step, dict(packet, checkpoint='opening'))))
        self.assertFalse(measure((step, dict(packet, character='b'))))
        check = step['checkpoint']['characters'][0]
        check['expect'][0]['count'] = 2
        self.assertFalse(measure((step, packet)))
        check['expect'][0]['count'] = 1
        check['silent'] = True
        self.assertFalse(measure((step, packet)))

    def test_cast_launch_matches_caster_and_spell(self):
        step, packet = example('launch', 306, ['spell'], 12, 'CMSG_CAST_SPELL')
        step['send']['spell_id'] = 12
        step['checkpoint']['characters'][0]['replies'] = [306]
        packet['fields']['caster'] = field(2, 'guid')
        self.assertFalse(measure((step, packet)))
        packet['fields']['caster'] = field(1, 'guid')
        self.assertIn('Success', measure((step, packet)))
        step['send']['spell_id'] = 13
        self.assertFalse(measure((step, packet)))

    def test_target_and_observer_are_independent(self):
        actor = example('inspect', 726, ['rank'], 1, 'MSG_INSPECT_HONOR_STATS')
        actor[0]['send']['target'] = {'named_character': 'b'}
        self.assertEqual(set(measure(actor)), {'Interaction'})
        observer = example('wave', 261, ['text_emote'], 101, 'CMSG_TEXT_EMOTE', 'b')
        self.assertEqual(set(measure(observer)), {'Multiplayer'})

    def test_state_requires_same_guid_and_different_asserted_values(self):
        def update(step, guid, value):
            action, packet = example(step, 169, ['objects', '0', 'values', 'field_190'],
                                     value, 'CMSG_TOGGLE_PVP')
            obj = {'guid': field(guid, 'guid'), 'values': field({'field_190': field(value)}, 'object')}
            packet['fields']['objects'] = field([field(obj, 'object')], 'list')
            return action, packet

        first = update('on', 1, 512)
        self.assertFalse(measure(first, update('off', 2, 0)))
        self.assertFalse(measure(first, update('again', 1, 512)))
        self.assertEqual(set(measure(first, update('off', 1, 0))), {'State change'})

    def test_reconnect_alone_does_not_demonstrate_state_on_return(self):
        step, login = example('return', 566, ['map'], 1)
        del step['send']
        step['action'] = {'kind': 'reconnect'}
        self.assertEqual(set(measure((step, login))), {'Reconnect'})
        other, flags = example('later', 253, ['flags', '0'], 32)
        del other['send']
        other['action'] = {'kind': 'reconnect'}
        flags['fields']['flags'] = field([field(32)], 'list')
        self.assertNotIn('State on return', measure((step, login), (other, flags)))
        trace = {'header': {'characters': {'a': 1}}, 'packets': [dict(login, checkpoint='later'), flags]}
        result = coverage.evidence({'steps': [other], 'characters': [{'id': 'a'}]}, trace, ())
        self.assertEqual(set(result), {'Reconnect', 'State on return'})

    def test_timed_reconnect_needs_login_after_event(self):
        step, packet = example('flight', 566, ['map'], 0, 'CMSG_ACTIVATETAXI')
        step['events'] = [{'character': 'a', 'after_ms': 40000, 'action': {'kind': 'reconnect'}}]
        packet['received_after_ms'] = 39999
        self.assertFalse(measure((step, packet)))
        packet['received_after_ms'] = 40254
        self.assertEqual(set(measure((step, packet))), {'Reconnect'})

    def test_provenance_and_digest(self):
        raw = b'id = "sample"\nbehavior = "subject"\nsteps = []'
        header = {'scenario': 'sample', 'behavior': 'subject', 'origin': {'kind': 'golden'},
                  'scenario_sha256': hashlib.sha256(raw).hexdigest()}
        harness = Mock(paths={'scenarios/generated/sample.toml', 'traces/sample.json'})
        harness.source.side_effect = lambda name: coverage.Harness.source(harness, name)

        def check():
            harness.read.side_effect = [raw, json.dumps({'header': header, 'packets': []})]
            return coverage.Harness.measure(harness, 'subject', 'sample', ())[1]

        self.assertIsNone(check())
        header['scenario_sha256'] = 'stale'
        self.assertIn('digest', check())
        header['origin']['kind'] = 'candidate'
        self.assertIn('origin', check())
        header['origin']['kind'] = 'golden'
        header['behavior'] = 'other'
        self.assertIn('identity', check())
