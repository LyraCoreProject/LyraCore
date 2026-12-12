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
