"""Condition kinds in the patch-10 World Source and reviewed Golden Trace outcomes."""

from collections import defaultdict

from gossip_breadth import CREATURE_HIGH_GUID, SMSG_GOSSIP_MESSAGE, _creatures, _options


KEY = 'condition_types'
TITLE = 'Condition types'
UNIT = 'condition'
METHOD = (
    'Each nonzero ID in the unversioned conditions table counts once by its source type. '
    'Reviewed Golden Trace outcomes count for their source condition and any operands '
    'whose results follow from that outcome. Visibility alone does not count. '
    'Handled means the shared Module evaluator or patch-10 importer implements the type.'
)

NOT, OR, AND = -3, -2, -1
NAMES = {
    -3: 'Not',
    -2: 'Or',
    -1: 'And',
    0: 'None',
    1: 'Aura',
    2: 'Item',
    3: 'Item equipped',
    4: 'Area ID',
    5: 'Reputation rank min',
    6: 'Team',
    7: 'Skill',
    8: 'Quest rewarded',
    9: 'Quest taken',
    10: 'Argent Dawn commission aura',
    11: 'Saved variable',
    12: 'Active game event',
    13: 'Cannot path to victim',
    14: 'Race class',
    15: 'Level',
    16: 'Source entry',
    17: 'Spell',
    18: 'Instance script',
    19: 'Quest available',
    20: 'Nearby creature',
    21: 'Nearby GameObject',
    22: 'Quest absent',
    23: 'Item with bank',
    24: 'WoW patch',
    25: 'Escort',
    26: 'Active holiday',
    27: 'Gender',
    28: 'Is player',
    29: 'Skill below',
    30: 'Reputation rank max',
    31: 'Has flag',
    32: 'Last waypoint',
    33: 'Map ID',
    34: 'Instance data',
    35: 'Map event data',
    36: 'Map event active',
    37: 'Line of sight',
    38: 'Distance to target',
    39: 'Is moving',
    40: 'Has pet',
    41: 'Health percent',
    42: 'Mana percent',
    43: 'Is in combat',
    44: 'Reaction',
    45: 'Is in group',
    46: 'Is alive',
    47: 'Map event targets',
    48: 'Object is spawned',
    49: 'Object loot state',
    50: 'GameObject meets condition',
    51: 'PvP rank',
    52: 'Database spawn GUID',
    53: 'Local time',
    54: 'Distance to position',
    55: 'GameObject state',
    56: 'Nearby player',
    57: 'Creature group member',
    58: 'Creature group dead',
    59: 'Area explored',
}

# crates/lyracore-shared/src/condition.rs (CODES), plus WOW_PATCH in importer/src/conditions.rs.
HANDLED = {
    NOT, OR, AND, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24,
    25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59,
}

# A checkpoint name has meaning only for the reviewed scenario inputs.
SCENARIO_HASHES = {
    'eventai_distance_condition': 'cd81ac0349ec0ff597b13d260c54291c3130f397fa2ba9983e286345dcc57dea',
    'eventai_nearby_object': '811e26c8c251a959c922b0237044081e58989968d107359d08001c767cf842e0',
    'eventai_player_condition': '1e557a9581a9567a786780b1b1f0a18c9c8465b62952a7a7192cdccf71756b7b',
    'eventai_spawn_condition': 'fcc0d95e82c9562ce11c4807bb675c19f4b187e1935e08c486ebddefeac2eb10',
    'gossip_nearby_condition': 'bf7abdd16f72f75ec4b62ad547f4c17b0939cbaa4e1c23cd6c6fdfeac75ed844',
    'gossip_option_conditions': '2e5b11a4f567aa4f205e6a32aea9f4bd7885c661d1d7a420b40ad614598fdfd5',
    'gossip_skill_condition': 'b6aea62e121e062566b904297def1910cb6270e8bda04b8e6c4cdde7ed8267af',
    'gossip_state_conditions': '5284b85331fae541f5db87efe6bd3065457f3940000fe66e41e0580a28b7cb04',
    'gossip_world_conditions': '099e967c00135c390f2806f386d2c0466c011acb574326de1b4e0aaa90906cc6',
    'portal_rank_condition': '008506f1597f34b88e018d0b77260772dd32a995c0d6a4a19f1c1b8bccc3f924',
    'quest_alive_condition': '39e6a6644ded52622fb919f420146b5e632e32abea98fc127bd03a89d2df9960',
    'quest_area_condition': '00a70176acc263b417a1b42eaa6854b603f560dddea048a0503b63fb21eaec5e',
    'gossip_aura_conditions': '8081bf39a2db41560835c839d54e180ea570830c1d0d236661949b16765e1e64',
    'gossip_event_conditions': 'c78ec1e1e32663a452aab8a1546603f749462bece8f001598365a7462ebf924c',
    'gossip_greeting_conditions': '628383eccfaa24192ab2059657901a6de4df0b255c2d8f586f68ebbbcda89e73',
    'gossip_quest_item': '79d618a7890ffb6485464c94ec2aff82ed8bec65766e22e38eec497d4add5867',
    'gossip_conditions': '7537f3d92b5dcf40c4a363ce917fabe6e48cc1c0af705604a73c62d68ad8316b',
    'gossip_menu': '7c947cc5d3c12accdf75133bdcce02bd9646b6e44243b3d3c3ad03ff4eafca01',
    'vendor_offers': '435f39c8caca44b261e12f74680b6c21ebc4553e7b10fce2eaf2e4cd7416af29',
    'creature_script_behavior': 'cee28d3a82ed6d6c936ed7d082f142f5bd1f63685774241d0a89f004dc5798aa',
}


def _dependencies(kind, values):
    if kind == NOT:
        return values[:1]
    if kind in (OR, AND):
        return values[:2] + tuple(value for value in values[2:] if value)
    return ()


def _valid_graph(rows, condition_id, ancestors=frozenset()):
    if condition_id not in rows or condition_id in ancestors:
        return False
    kind, values, _ = rows[condition_id]
    return all(_valid_graph(rows, child, ancestors | {condition_id})
               for child in _dependencies(kind, values))


def _proved(rows, condition_id, result):
    kind, values, flags = rows[condition_id]
    yield kind, condition_id
    raw_result = result ^ bool(flags & 1)
    if kind == NOT or (kind == AND and raw_result) or (kind == OR and not raw_result):
        for child in _dependencies(kind, values):
            yield from _proved(rows, child, not raw_result if kind == NOT else raw_result)


def _field(fields, name, default=None):
    return fields.get(name, {}).get('value', default)


def _packets(trace, checkpoint, opcode, **expected):
    for packet in trace.get('packets', ()):
        if packet['checkpoint'] == checkpoint and packet['opcode'] == opcode:
            fields = packet['fields']
            if all(_field(fields, name) == value for name, value in expected.items()):
                yield fields


def _entry(guid):
    if guid >> 48 == CREATURE_HIGH_GUID:
        return (guid >> 24) & 0xFFFFFF
    return None


def _option_matches(fields, option):
    return [
        item['value'] for item in _field(fields, 'options', ())
        if (_field(item['value'], 'text') in option.label_hashes
            and _field(item['value'], 'icon') == option.icon
            and _field(item['value'], 'coded') == option.coded)
    ]


def _gossip_evidence(connection, traces):
    if not traces.get('gossip_conditions'):
        return
    root = 4475
    if _creatures(connection).get(914, (None,))[0] != root:
        return
    options = _options(connection).get(root, ())
    option = next((option for option in options if option.content_id == ((root << 32) | 1)), None)
    if option is None or option.target_menu != 4461:
        return
    if connection.execute(
        'SELECT 1 FROM gossip_menu WHERE entry = ? AND text_id = 5673',
        (option.target_menu,),
    ).fetchone() is None:
        return
    (condition_id,) = connection.execute(
        'SELECT condition_id FROM gossip_menu_option WHERE menu_id = ? AND id = 1',
        (root,),
    ).fetchone()
    for trace in traces['gossip_conditions']:
        for fields in _packets(trace, 'met_conditions', SMSG_GOSSIP_MESSAGE, text_id=1216):
            guid = _field(fields, 'guid', 0)
            if _entry(guid) != 914:
                continue
            matches = _option_matches(fields, option)
            if (len(matches) != 1 or _field(matches[0], 'index') != 1
                    or any(_option_matches(fields, other) == matches
                           for other in options if other != option)):
                continue
            if not any(_packets(trace, 'conditional_option', SMSG_GOSSIP_MESSAGE,
                                guid=guid, text_id=5673)):
                continue
            if not any(_packets(trace, 'option_result', 682, guid=guid, cost=10000)):
                continue
            # The same trainer's menu at level 1 still has the greeting but omits this option.
            if not any(_entry(_field(low, 'guid', 0)) == 914 and 'options' in low
                       and not _option_matches(low, option)
                       for low_trace in traces['gossip_menu']
                       for low in _packets(low_trace, 'level_gated_menu', SMSG_GOSSIP_MESSAGE,
                                           text_id=1216)):
                continue
            yield 'gossip_conditions', condition_id, True


# Scenario, fixture, creature, root menu, observed text, winning condition, higher conditions.
# Player::GetGossipTextId selects the highest passing ID. Lower IDs are unconstrained.
GREETINGS = (
    ('gossip_world_conditions', 'map_event', 7766, 1761, 2393, 0, (2394,)),
    ('gossip_world_conditions', 'instance_data', 10917, 3043, 3755, 0, (3756, 3757)),
    ('gossip_world_conditions', 'object', 14394, 5753, 6936, 0, (397,)),
    ('gossip_world_conditions', 'script', 15378, 6766, 8079, 0, (15727,)),
    ('gossip_state_conditions', 'flag', 14871, 6227, 7400, 0, (14871,)),
    ('gossip_state_conditions', 'variable', 15458, 6678, 7949, 0, (1631,)),
    ('gossip_state_conditions', 'available', 3442, 21, 519, 315, ()),
    ('gossip_greeting_conditions', 'unrewarded', 8962, 1621, 2273, 0, (60000,)),
    ('gossip_greeting_conditions', 'untaken', 4430, 284, 780, 0, (983,)),
    ('gossip_greeting_conditions', 'missing_items', 9836, 2301, 2993, 0, (11739,)),
    ('gossip_greeting_conditions', 'unskilled', 6568, 1301, 1933, 0, (174,)),
    ('gossip_greeting_conditions', 'unknown_spell', 7944, 1468, 2137, 0, (1368,)),
    ('gossip_greeting_conditions', 'race_or_reputation', 1261, 4001, 5856, 0, (4118,)),
    ('gossip_greeting_conditions', 'source_entry', 16384, 7230, 8527, 7202, ()),
    ('gossip_event_conditions', 'reveler', 15694, 6811, 8081, 0, (113,)),
    ('gossip_event_conditions', 'team', 9021, 1822, 2474, 3, ()),
    ('gossip_event_conditions', 'reputation', 6771, 4862, 5938, 1004, (1007, 1008)),
)


def _greeting_evidence(connection, traces):
    if not any(traces.get(row[0]) for row in GREETINGS):
        return
    creatures = _creatures(connection)
    for scenario, key, entry, menu, text, winner, failed in GREETINGS:
        if not traces.get(scenario) or creatures.get(entry, (None,))[0] != menu:
            continue
        rows = connection.execute(
            'SELECT text_id, condition_id FROM gossip_menu WHERE entry = ?', (menu,)
        ).fetchall()
        if ([condition for greeting, condition in rows if greeting == text] != [winner]
                or sorted(condition for _, condition in rows if condition > winner) != list(failed)):
            continue
        if any(_entry(_field(fields, 'guid', 0)) == entry
               for trace in traces[scenario]
               for fields in _packets(trace, key + '_greeting', SMSG_GOSSIP_MESSAGE, text_id=text)):
            if winner:
                yield scenario, winner, True
            for condition in failed:
                yield scenario, condition, False


# The same creature must answer the selected wire index with the source submenu's text.
SELECTIONS = (
    ('gossip_option_conditions', 'demitrian', 14347, 5675, 6812, 5689, 6842, 5677),
    ('gossip_quest_item', 'astor', 6497, 126, 623, 125, 624, 321),
    ('gossip_quest_item', 'elder', 15575, 6814, 7935, 45013, 8186, 45013),
    ('gossip_aura_conditions', 'john', 9563, 2061, 2713, 2402, 3074, 2),
)


def _selection_evidence(connection, traces):
    if not any(traces.get(row[0]) for row in SELECTIONS):
        return
    creatures = _creatures(connection)
    menus = _options(connection)
    for scenario, key, entry, menu, text, target, answer, condition in SELECTIONS:
        if not traces.get(scenario) or creatures.get(entry, (None,))[0] != menu:
            continue
        if not connection.execute(
            'SELECT 1 FROM gossip_menu WHERE entry = ? AND text_id = ?', (menu, text)
        ).fetchone():
            continue
        if not connection.execute(
            'SELECT condition_id FROM gossip_menu WHERE entry = ? AND text_id = ?', (target, answer)
        ).fetchone():
            continue
        for trace in traces[scenario]:
            for fields in _packets(trace, key + '_greeting', SMSG_GOSSIP_MESSAGE, text_id=text):
                guid = _field(fields, 'guid', 0)
                if _entry(guid) != entry or not any(_packets(
                        trace, key + '_submenu', SMSG_GOSSIP_MESSAGE, guid=guid, text_id=answer)):
                    continue
                matches = [option for option in menus[menu]
                           if any(_field(item, 'index') == 0 for item in _option_matches(fields, option))]
                if len(matches) != 1 or matches[0].target_menu != target:
                    continue
                row = connection.execute(
                    'SELECT condition_id FROM gossip_menu_option WHERE menu_id = ? AND id = ?',
                    (menu, matches[0].content_id & 0xFFFFFFFF),
                ).fetchone()
                if row is None or row[0] != condition:
                    continue
                yield scenario, condition, True
                # John refused index 1, then answered index 0. The aura row is a plain
                # gossip option with the same NPC flag as the story that succeeded.
                if key != 'john' or len(_field(fields, 'options')) != 1:
                    continue
                if [packet['opcode'] for packet in trace['packets']
                        if packet['checkpoint'] == 'missing_aura'] != [81]:
                    continue
                if connection.execute("""
                    SELECT 1 FROM gossip_menu_option WHERE menu_id = 2061 AND id = 2
                    AND option_id = 1 AND npc_option_npcflag = 1 AND condition_id = 4866
                """).fetchone():
                    yield scenario, 4866, False


def _vendor_evidence(connection, traces):
    if not traces:
        return
    row = connection.execute(
        'SELECT condition_id FROM npc_vendor WHERE entry = 11188 AND item = 14526'
    ).fetchone()
    if row is None:
        return
    for trace in traces:
        for fields in _packets(trace, 'condition_refusal', 421, entry=14526, reason=0):
            guid = _field(fields, 'guid', 0)
            if _entry(guid) != 11188:
                continue
            # The buy path and offer list both call Player::IsVendorItemVisible.
            for offers in _packets(trace, 'condition_list', 415, guid=guid):
                entries = {_field(item['value'], 'entry') for item in _field(offers, 'items', ())}
                if 3371 in entries and 14526 not in entries:
                    yield 'vendor_offers', row[0], False


def _event_evidence(connection, traces):
    if not traces:
        return
    row = connection.execute("""
        SELECT event.condition_id FROM creature_ai_events AS event
        JOIN creature_ai_scripts AS script ON script.id = event.action1_script
        WHERE event.id = 46603 AND event.creature_id = 466 AND event.event_type = 22
          AND event.event_param1 = 101 AND script.command = 0 AND script.dataint = 11389
    """).fetchone()
    if row is None:
        return
    text = '424f99a24f11d8c44219df7709a5b05a92e5a855a61909c0d096c4f8958f0ae6'
    for trace in traces:
        if any(_entry(_field(fields, 'guid', 0)) == 466
               for fields in _packets(trace, 'wave', 150, kind=11, text=text)):
            yield 'creature_script_behavior', row[0], True


def _world_evidence(connection, reviewed):
    if not any(reviewed.get(name) for name in (
        'eventai_spawn_condition', 'gossip_nearby_condition', 'gossip_skill_condition',
        'quest_area_condition', 'eventai_player_condition', 'eventai_distance_condition',
        'eventai_nearby_object', 'quest_alive_condition', 'portal_rank_condition',
    )):
        return
    # A fresh non-exempt Herald loses its questgiver bit through the inverted GUID rule.
    if connection.execute("""
        SELECT 1 FROM creature_ai_events e JOIN conditions c ON e.condition_id=c.condition_entry
        JOIN creature_ai_scripts s ON s.id=e.action1_script
        WHERE e.id=1589102 AND e.creature_id=15891 AND e.event_type=1 AND e.event_chance=100
          AND c.condition_entry=261 AND c.type=52 AND c.flags=1
          AND s.command=4 AND s.datalong=147 AND s.datalong2=2 AND s.datalong3=2
    """).fetchone():
        for trace in reviewed['eventai_spawn_condition']:
            created = set()
            for fields in _packets(trace, 'opening', 169):
                for obj in _field(fields, 'objects', ()):
                    data = obj['value']
                    guid = _field(data, 'guid', 0)
                    flags = _field(_field(data, 'values', {}), 'field_147')
                    if _entry(guid) == 15891 and _field(data, 'kind') in (2, 3) and flags == 2:
                        created.add(guid)
                    if guid in created and _field(data, 'kind') == 0 and flags == 0:
                        yield 'eventai_spawn_condition', 261, True

    # The sole option on Cyrus's submenu is gated by absence of a nearby drake.
    if (connection.execute("""
        SELECT 1 FROM gossip_menu_option o JOIN conditions c ON o.condition_id=c.condition_entry
        WHERE o.menu_id=1842 AND o.id=0 AND o.option_id=1 AND c.condition_entry=217
          AND c.type=20 AND c.value1=9461 AND c.value2=500 AND c.flags=1
    """).fetchone() and connection.execute("""
        SELECT 1 FROM gossip_menu_option WHERE menu_id=1841 AND id=1 AND action_menu_id=1842
    """).fetchone()):
        options = _options(connection)
        for trace in reviewed['gossip_nearby_condition']:
            for fields in _packets(trace, 'cyrus_greeting', 381, text_id=2493):
                guid = _field(fields, 'guid', 0)
                if _entry(guid) != 9459:
                    continue
                root = [o for o in options[1841] if _option_matches(fields, o)]
                if len(root) != 1 or root[0].target_menu != 1842:
                    continue
                for answer in _packets(trace, 'without_guard', 381, guid=guid, text_id=2494):
                    if len(options[1842]) == 1 and len(_option_matches(answer, options[1842][0])) == 1:
                        yield 'gossip_nearby_condition', 217, True

    # Henry's two identically worded options share the same destination. The submenu
    # greeting itself uniquely identifies the skill-below condition.
    if (connection.execute('SELECT text_id, condition_id FROM gossip_menu WHERE entry=1501 ORDER BY condition_id').fetchall()
            == [(2114, 0), (2173, 1274)] and connection.execute("""
                SELECT 1 FROM gossip_menu_option WHERE menu_id=1443 AND action_menu_id=1501
                AND condition_id=1274
            """).fetchone()):
        for trace in reviewed['gossip_skill_condition']:
            for fields in _packets(trace, 'henry_greeting', 381, text_id=2113):
                guid = _field(fields, 'guid', 0)
                if (_entry(guid) == 8696 and any(_packets(trace, 'henry_submenu', 381, guid=guid, text_id=2173))
                        and any(_packets(trace, 'buy_apprentice', 299, spell=2550))):
                    yield 'gossip_skill_condition', 1274, True

    if connection.execute("""
        SELECT 1 FROM quest_template q JOIN creature_questrelation r ON q.entry=r.quest
        WHERE r.id=738 AND q.entry=215 AND q.RequiredCondition=215
          AND 10 BETWEEN r.patch_min AND r.patch_max
          AND q.patch=(SELECT MAX(patch) FROM quest_template WHERE entry=215 AND patch<=10)
    """).fetchone():
        for trace in reviewed['quest_area_condition']:
            for fields in _packets(trace, 'hello', 381):
                guid = _field(fields, 'guid', 0)
                if (_entry(guid) == 738 and any(_packets(trace, 'status', 387, guid=guid, status=5))
                        and any(_field(q['value'], 'entry') == 215 and _field(q['value'], 'icon') == 5
                                for q in _field(fields, 'quests', ()))):
                    yield 'quest_area_condition', 215, True

    # These initial LOS casts precede the first request. The Warder's second path
    # to spell 11891 needs ten seconds in combat, beyond this entire recording.
    for name, npc, rule, condition, spell in (
        ('eventai_player_condition', 10299, 1029901, 85, 16037),
        ('eventai_distance_condition', 8149, 814901, 8149, 11891),
    ):
        if not connection.execute("""
            SELECT 1 FROM creature_ai_events e JOIN creature_ai_scripts s ON s.id=e.action1_script
            WHERE e.creature_id=? AND e.id=? AND e.condition_id=? AND e.event_type=10
              AND e.event_chance=100 AND s.command=15 AND s.datalong=? AND s.delay=0
        """, (npc, rule, condition, spell)).fetchone():
            continue
        for trace in reviewed[name]:
            for fields in _packets(trace, 'opening', 306, spell=spell):
                if (_entry(_field(fields, 'caster', 0)) == npc
                        and any(hit['value'] == trace['header']['character_guid']
                                for hit in _field(fields, 'hits', ()))):
                    yield name, condition, True

    from hashlib import sha256
    row = connection.execute("""
        SELECT b.male_text, t.name FROM creature_ai_events e
        JOIN creature_ai_scripts s ON s.id=e.action1_script
        JOIN broadcast_text b ON b.entry=s.dataint
        JOIN creature_template t ON t.entry=e.creature_id
        JOIN conditions c ON c.condition_entry=e.condition_id
        WHERE e.id=866803 AND e.creature_id=8668 AND e.event_type=22 AND e.event_param1=75
          AND e.event_chance=100 AND s.command=0 AND s.dataint=4570
          AND c.condition_entry=152620 AND c.type=21 AND c.value1=152620 AND c.value2=75
          AND c.flags=0 AND t.patch=(SELECT MAX(patch) FROM creature_template WHERE entry=8668 AND patch<=10)
    """).fetchone()
    if row:
        text, name = (sha256(value.encode()).hexdigest() for value in row)
        for trace in reviewed['eventai_nearby_object']:
            player = trace['header']['character_guid']
            entries = {(_field(obj['value'], 'guid', 0) >> 24) & 0xffffff
                       for fields in _packets(trace, 'opening', 169)
                       for obj in _field(fields, 'objects', ())
                       if _field(obj['value'], 'kind') in (2, 3)}
            if ({8668, 152620} <= entries and not entries.intersection({152621, 152622, 152631})
                    and any(_packets(trace, 'roar', 261, guid=player, text_emote=75, name=name))
                    and any(_packets(trace, 'roar', 150, target=player, kind=13, text=text, name=name))):
                yield 'eventai_nearby_object', 152620, True

    if connection.execute("""
        SELECT 1 FROM quest_start_scripts s JOIN creature_questrelation r ON r.quest=s.id
        WHERE s.id=3382 AND s.delay=0 AND s.command=22 AND s.datalong=250
          AND s.target_type=0 AND s.condition_id=116 AND r.id=8380
          AND 10 BETWEEN r.patch_min AND r.patch_max
    """).fetchone():
        for trace in reviewed['quest_alive_condition']:
            original = set()
            accepted = False
            for packet in trace['packets']:
                if packet['opcode'] != 169:
                    continue
                for obj in _field(packet['fields'], 'objects', ()):
                    data = obj['value']
                    guid = _field(data, 'guid', 0)
                    values = _field(data, 'values', {})
                    if (packet['checkpoint'] == 'opening' and _entry(guid) == 8380
                            and _field(values, 'field_35') == 35):
                        original.add(guid)
                    if packet['checkpoint'] != 'accept':
                        continue
                    if guid == trace['header']['character_guid'] and _field(values, 'field_198') == 3382:
                        accepted = True
                    if accepted and guid in original and _field(values, 'field_35') == 250:
                        yield 'quest_alive_condition', 116, True

    # The pinned human is Alliance, so the team operand of this two-way AND passes.
    # The exact refusal for this portal therefore proves the other operand failed.
    row = connection.execute("""
        SELECT a.message FROM areatrigger_teleport a
        JOIN conditions gate ON gate.condition_entry=a.required_condition
        JOIN conditions team ON team.condition_entry=gate.value1
        JOIN conditions rank ON rank.condition_entry=gate.value2
        WHERE a.id=2532 AND a.patch=(SELECT MAX(patch) FROM areatrigger_teleport WHERE id=2532 AND patch<=10)
          AND a.required_level=0 AND gate.type=-1 AND gate.flags=0 AND gate.value3=0 AND gate.value4=0
          AND team.type=6 AND team.flags=0 AND team.value1=469
          AND rank.condition_entry=59 AND rank.type=51 AND rank.flags=0 AND rank.value1=6 AND rank.value2=1
    """).fetchone()
    if row:
        message = sha256(row[0].encode()).hexdigest()
        for trace in reviewed['portal_rank_condition']:
            if any(_packets(trace, 'rank_refusal', 696, message=message)):
                yield 'portal_rank_condition', 59, False


def measure(connection, traces):
    rows = {}
    users = defaultdict(set)
    for entry, kind, a, b, c, d, flags in connection.execute("""
        SELECT condition_entry, type, value1, value2, value3, value4, flags
        FROM conditions WHERE condition_entry > 0
    """):
        rows[entry] = kind, (a, b, c, d), flags
        users[kind].add(entry)

    reviewed = defaultdict(list)
    for trace in traces:
        header = trace['header']
        scenario = header['scenario']
        if (header['origin']['kind'] == 'golden' and scenario in SCENARIO_HASHES
                and header.get('scenario_sha256') == SCENARIO_HASHES[scenario]):
            reviewed[scenario].append(trace)

    covered = {}
    evidence = (
        _world_evidence(connection, reviewed),
        _gossip_evidence(connection, reviewed),
        _greeting_evidence(connection, reviewed),
        _selection_evidence(connection, reviewed),
        _vendor_evidence(connection, reviewed['vendor_offers']),
        _event_evidence(connection, reviewed['creature_script_behavior']),
    )
    for witnesses in evidence:
        for scenario, entry, result in witnesses:
            if _valid_graph(rows, entry):
                for kind, condition_id in _proved(rows, entry, result):
                    proof = scenario, condition_id
                    covered[kind] = min(proof, covered.get(kind, proof))
    labels = {kind: NAMES.get(kind, 'Unknown condition') for kind in users}
    return dict(users), covered, HANDLED & users.keys(), labels
