from hashlib import sha256
from pathlib import Path
import sqlite3
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import ai_breadth
import script_breadth


PLAYER = 3
GENERAL = (0xF130 << 48) | (466 << 24) | 42
BRAUG = (0xF130 << 48) | (4489 << 24) | 43
GREETING = 'Greetings, citizen.'


def packet(checkpoint, opcode, **fields):
    return {'checkpoint': checkpoint, 'opcode': opcode,
            'fields': {name: {'value': value} for name, value in fields.items()}}


def trace(scenario, *packets, origin='golden'):
    return {'header': {'scenario': scenario, 'character_guid': PLAYER,
                       'origin': {'kind': origin}}, 'packets': packets}


class QuestCommandTests(unittest.TestCase):
    def test_inspection_credit_requires_the_same_creature_and_unique_source(self):
        db = sqlite3.connect(':memory:')
        self.addCleanup(db.close)
        db.executescript('''
            CREATE TABLE gossip_menu_option (menu_id, id, action_menu_id, action_script_id, condition_id);
            CREATE TABLE gossip_menu (entry, text_id);
            CREATE TABLE gossip_scripts (id, command, condition_id);
            CREATE TABLE conditions (condition_entry, type, value1);
            INSERT INTO gossip_menu_option VALUES (2881, 0, 2882, 2881, 7);
            INSERT INTO gossip_menu VALUES (2881, 3557), (2882, 3558);
            INSERT INTO gossip_scripts VALUES (2881, 83, 0);
            INSERT INTO conditions VALUES (7, 9, 4921);
        ''')
        guid = (0xF130 << 48) | (10668 << 24) | 77
        point = {axis: {'value': v} for axis, v in zip('xyz', (15702, 16600, 200))}
        unit = {'guid': {'value': guid}, 'object_type': {'value': 3}, 'values': {'value': {}},
                'movement': {'value': {'position': {'value': point}}}}
        credit = packet('inspect', 409, guid=guid, entry=4921, target=10668, count=1)
        sample = trace('quest_creature_credit',
                       packet('opening', 169, objects=[{'value': unit}]),
                       packet('hello', 381, guid=guid, text_id=3557),
                       packet('inspect', 381, guid=guid, text_id=3558), credit)
        sample['header']['behavior'] = 'quest_progress'
        self.assertEqual(list(script_breadth.quest_command_evidence(db, sample)),
                         [(83, 'gossip_scripts:2881@1')])
        credit['fields']['guid']['value'] = guid + 1
        self.assertEqual(list(script_breadth.quest_command_evidence(db, sample)), [])
        credit['fields']['guid']['value'] = guid
        db.execute('INSERT INTO gossip_scripts VALUES (2881, 83, 0)')
        self.assertEqual(list(script_breadth.quest_command_evidence(db, sample)), [])


class CreatureScriptBreadthTests(unittest.TestCase):
    def setUp(self):
        self.connection = sqlite3.connect(':memory:')
        self.addCleanup(self.connection.close)
        self.connection.executescript('''
            CREATE TABLE creature_ai_events (
                id, creature_id, event_type, event_param1,
                action1_script, action2_script, action3_script
            );
            INSERT INTO creature_ai_events VALUES (46603, 466, 22, 101, 46603, 0, 0);
            INSERT INTO creature_ai_events VALUES (601, 6, 4, 0, 601, 0, 0);
            INSERT INTO creature_ai_events VALUES (9503, 95, 33, 0, 9503, 0, 0);
            CREATE TABLE broadcast_text (entry, male_text, female_text);
            INSERT INTO broadcast_text VALUES (11389, 'Greetings, citizen.', '');
            CREATE TABLE creature_template (entry, patch, gossip_menu_id);
            INSERT INTO creature_template VALUES (4489, 10, 4763), (4489, 11, 9999);
            CREATE TABLE gossip_menu_option (menu_id, id, action_script_id);
            INSERT INTO gossip_menu_option VALUES (4763, 1, 72);
        ''')
        for table in script_breadth.TABLES:
            self.connection.execute(f'''
                CREATE TABLE {table} (
                    id, command, delay, datalong, dataint, dataint2, dataint3, dataint4
                )
            ''')
        self.connection.executescript('''
            INSERT INTO creature_ai_scripts VALUES (46603, 0, 0, 0, 11389, 0, 0, 0);
            INSERT INTO gossip_scripts VALUES (72, 7, 0, 6627, 0, 0, 0, 0);
            INSERT INTO spell_scripts VALUES (5784, 15, 0, 31725, 0, 0, 0, 0);
            INSERT INTO generic_scripts VALUES (72, 7, 0, 6627, 0, 0, 0, 0);
            INSERT INTO generic_scripts VALUES (72, 7, 0, 6627, 0, 0, 0, 0);
            INSERT INTO areatrigger_scripts VALUES (72, 13, 0, 6627, 0, 0, 0, 0);
        ''')
        self.emote = packet('wave', 0x105, guid=PLAYER, text_emote=101)
        self.speech = packet('wave', 0x96, guid=GENERAL, kind=11, target=PLAYER,
                             text=sha256(GREETING.encode()).hexdigest())

    def test_uses_the_observed_response_to_credit_the_event_and_command(self):
        traces = [trace('creature_script_behavior', self.emote, self.speech)]
        users, covered, handled, _ = ai_breadth.measure(self.connection, traces)
        self.assertEqual(users, {22: {46603}, 4: {601}, 33: {9503}})
        self.assertEqual(covered, {22: ('creature_script_behavior', 46603)})
        self.assertEqual(handled, {4, 22, 33})
        _, covered, _, _ = script_breadth.measure(self.connection, traces)
        self.assertEqual(covered, {0: ('creature_script_behavior', 'creature_ai_scripts:46603@1')})

    def test_wave_alone_or_unmatched_speech_earns_no_credit(self):
        wrong_speech = packet('wave', 0x96, guid=GENERAL, kind=11, target=PLAYER, text='other')
        traces = [
            trace('creature_script_behavior', self.emote),
            trace('creature_script_behavior', self.emote, wrong_speech),
            trace('creature_script_behavior', self.speech, self.emote),
            trace('creature_script_behavior', self.emote, self.speech, origin='candidate'),
            trace('other_scenario', self.emote, self.speech),
        ]
        for measure in (ai_breadth.measure, script_breadth.measure):
            _, covered, _, _ = measure(self.connection, traces)
            self.assertEqual(covered, {})

    def test_counts_duplicate_rows_and_script_ids_in_separate_tables(self):
        self.connection.execute(
            'INSERT INTO areatrigger_scripts VALUES (73, 999, 0, 0, 0, 0, 0, 0)'
        )
        users, covered, handled, _ = script_breadth.measure(self.connection, [])
        self.assertEqual(users[7], {'gossip_scripts:72@1', 'generic_scripts:72@1',
                                    'generic_scripts:72@2'})
        self.assertEqual(users[13], {'areatrigger_scripts:72@1'})
        self.assertEqual(users[999], {'areatrigger_scripts:73@2'})
        self.assertEqual(handled, {0, 7, 13, 15})
        self.assertEqual(covered, {})

    def test_command_support_is_independent_of_recorded_evidence(self):
        self.connection.executemany(
            'INSERT INTO generic_scripts VALUES (73, ?, 0, 0, 0, 0, 0, 0)',
            [(kind,) for kind in (19, 20, 69, 80, 89, 93, 94, 9999)],
        )
        _, covered, handled, _ = script_breadth.measure(self.connection, [])
        self.assertEqual(handled, {0, 7, 13, 15, 19, 20, 69, 80, 89, 93})
        self.assertEqual(covered, {})

    def test_quest_and_spell_credit_requires_the_source_and_its_result(self):
        quest = packet('answer', 0x198, entry=6627)
        menu = packet('hello', 0x17D, guid=BRAUG, text_id=5820)
        mount = packet('mount', 0x132, spell=5784, caster=PLAYER)
        follow_on = packet('mount', 0x132, spell=31725, caster=PLAYER)
        wrong_caster = packet('mount', 0x132, spell=31725, caster=PLAYER + 1)
        traces = [
            trace('quest_lore_event', quest),
            trace('mount_flourish', mount, wrong_caster),
            trace('mount_flourish', follow_on, mount),
        ]
        _, covered, _, _ = script_breadth.measure(self.connection, traces)
        self.assertEqual(covered, {})
        traces.extend([trace('quest_lore_event', menu, quest),
                       trace('mount_flourish', mount, follow_on)])
        _, covered, _, _ = script_breadth.measure(self.connection, traces)
        self.assertEqual(covered, {
            7: ('quest_lore_event', 'gossip_scripts:72@1'),
            15: ('mount_flourish', 'spell_scripts:5784@1'),
        })

    def test_spawn_needs_the_expected_stand_state_and_a_unique_script(self):
        db = self.connection
        db.executescript('''
            ALTER TABLE creature_ai_events ADD COLUMN event_param2 DEFAULT 0;
            ALTER TABLE creature_ai_events ADD COLUMN event_chance DEFAULT 100;
            ALTER TABLE creature_ai_events ADD COLUMN condition_id DEFAULT 0;
            ALTER TABLE creature_ai_events ADD COLUMN event_inverse_phase_mask DEFAULT 0;
            ALTER TABLE creature_ai_scripts ADD COLUMN datalong2 DEFAULT 0;
            ALTER TABLE creature_ai_scripts ADD COLUMN datalong3 DEFAULT 0;
            ALTER TABLE creature_ai_scripts ADD COLUMN condition_id DEFAULT 0;
            ALTER TABLE creature_ai_scripts ADD COLUMN target_type DEFAULT 0;
            ALTER TABLE creature_ai_scripts ADD COLUMN data_flags DEFAULT 0;
            INSERT INTO creature_ai_events
                (id, creature_id, event_type, event_param1, action1_script, action2_script, action3_script)
                VALUES (42, 8284, 11, 0, 71, 0, 0);
            INSERT INTO creature_ai_scripts
                (id, command, delay, datalong, dataint, dataint2, dataint3, dataint4)
                VALUES (71, 28, 0, 7, 0, 0, 0, 0);
        ''')

        def unit(guid, **values):
            fields = {k: {'value': v} for k, v in values.items()}
            return {'value': {'guid': {'value': guid}, 'movement': {}, 'values': {'value': fields}}}

        def evidence(state):
            dorius = unit((0xF130 << 48) | (8284 << 24) | 42, field_3=8284, field_22=100,
                          field_138=state, field_46=0x100)
            sample = trace('eventai_spawn_dorius', packet('opening', 169, objects=[unit(PLAYER), dorius]))
            sample['header']['behavior'] = 'creature_script_behavior'
            return list(ai_breadth.event_commands(db, sample))

        self.assertEqual(evidence(0), [])
        self.assertEqual(evidence(7), [(11, 28, 42, 71, 2)])
        db.execute('INSERT INTO creature_ai_scripts SELECT * FROM creature_ai_scripts WHERE id=71')
        self.assertEqual(evidence(7), [])

    def test_reflection_needs_combat_and_an_absent_aura_before_the_self_cast(self):
        subject = (0xF130 << 48) | (8923 << 24) | 19
        pull = packet('pull', 306, caster=PLAYER, spell=7295,
                      hits=[{'type': 'guid', 'value': subject}])
        attack = packet('pull', 323, attacker=subject, victim=PLAYER)
        reflect = packet('pull', 306, caster=subject, spell=9941,
                         hits=[{'type': 'guid', 'value': subject}])

        def observed(*packets):
            return ai_breadth._missing_aura_cast(trace('eventai_reflection', *packets),
                                                PLAYER, subject, subject, 9941)

        self.assertTrue(observed(pull, attack, reflect))
        self.assertFalse(observed(attack, pull, reflect))
        aura = {'guid': {'value': subject}, 'values': {'value': {'field_47': {'value': 9941}}}}
        active = packet('opening', 169, objects=[{'value': aura}])
        self.assertFalse(observed(active, pull, attack, reflect))
        self.assertTrue(observed(pull, attack, reflect, active))


class PhaseEvidenceTests(unittest.TestCase):
    def test_volley_must_follow_aggro_before_random_phase_changes(self):
        db = sqlite3.connect(':memory:')
        self.addCleanup(db.close)
        db.executescript('''
            CREATE TABLE creature_ai_events (
                creature_id, event_type, event_chance, event_inverse_phase_mask,
                condition_id, event_param1, event_param2, action1_script
            );
            CREATE TABLE creature_ai_scripts (
                id, command, datalong, datalong2, delay, target_type, data_flags, condition_id
            );
            INSERT INTO creature_ai_events VALUES
                (13196, 4, 100, 0, 0, 0, 0, 11), (13196, 9, 100, 61, 0, 0, 30, 12);
            INSERT INTO creature_ai_scripts VALUES
                (11, 44, 1, 1, 0, 0, 0, 0), (12, 15, 17228, 0, 0, 1, 8, 0);
        ''')
        lasher = (0xF130 << 48) | (13196 << 24) | 88
        hit = packet('pull', 306, caster=PLAYER, spell=13138,
                     hits=[{'type': 'guid', 'value': lasher}])
        attack = packet('pull', 323, attacker=lasher, victim=PLAYER)
        start = packet('pull', 305, caster=lasher, spell=17228, targets={'unit': {'value': PLAYER}})
        volley = packet('pull', 306, caster=lasher, spell=17228,
                        hits=[{'type': 'guid', 'value': PLAYER}])

        def evidence(*packets):
            return [kind for kind, _ in script_breadth._phase_lasher(db, packets, lasher, PLAYER)]

        self.assertEqual(evidence(hit, attack, start, volley), [])
        volley['received_after_ms'] = 9999
        self.assertEqual(evidence(hit, attack, start, volley), [44, 15])
        self.assertEqual(evidence(hit, start, attack, volley), [])
        volley['received_after_ms'] = 10000
        self.assertEqual(evidence(hit, attack, start, volley), [])


class HologramFixtureTests(unittest.TestCase):
    def test_hologram_needs_one_idle_object_at_the_expected_location(self):
        entry = 142488
        position = (16204, 16500, 500)
        guid = (0xF110 << 48) | (entry << 24) | 5
        point = {axis: {'value': v} for axis, v in zip('xyz', position)}
        values = {f'field_{index}': {'value': v} for index, v in
                  [(0, guid & 0xffffffff), (1, guid >> 32), (3, entry), (9, 32), (14, 1)]}
        unit = {'guid': {'value': guid}, 'object_type': {'value': 5}, 'values': {'value': values},
                'movement': {'value': {'position': {'value': point}}}}

        def identify(*objects):
            opening = packet('opening', 169, objects=[{'value': obj} for obj in objects])
            return script_breadth._opening_object(trace('gossip_holograms', opening), entry, position)

        self.assertEqual(identify(unit), (guid, 32))
        self.assertEqual(identify(unit, unit), (None, None))
        values['field_14']['value'] = 0
        self.assertEqual(identify(unit), (None, None))
        values['field_14']['value'] = 1
        point['x']['value'] += 1
        self.assertEqual(identify(unit), (None, None))
