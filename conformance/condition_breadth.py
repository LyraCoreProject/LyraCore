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
    NOT, OR, AND, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 14, 15, 16, 17, 22, 23, 24,
    27, 28, 29, 30, 33, 40, 41, 42, 43, 45, 46, 51, 52, 53, 54, 59,
}

# A checkpoint name has meaning only for the reviewed scenario inputs.
SCENARIO_HASHES = {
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
