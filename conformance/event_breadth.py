"""World event mechanism breadth for patch 10."""

from collections import defaultdict
from datetime import datetime, timedelta, timezone
from functools import cache
from hashlib import sha256


KEY = 'world_events'
TITLE = 'World event mechanisms'
UNIT = 'event'
METHOD = (
    'Each enabled patch-10 event counts once per calendar or authored mechanism it uses. '
    'Event links distinguish positive and negative creature and GameObject spawns, positive '
    'pool gates, quest offers, creature overrides, mail and condition consumers. '
    'Coverage requires direct Golden Trace evidence. '
    'Calendar evidence checks the envoy rotation and Elwynn Faire against server time. '
    'It does not establish a transition. A quest offer must name both the '
    'event quest and an authored giver, and menu entries must have the available-quest icon. '
    'Menu, option, vendor and EventAI changes require both a start and a stop trace. Passive spawn visibility gives no credit.'
)

LABELS = {
    1: 'Calendar schedule',
    2: 'Darkmoon Faire schedule',
    3: 'Other hardcoded schedule',
    4: 'Creature appears during event',
    5: 'Creature appears outside event',
    6: 'GameObject appears during event',
    7: 'GameObject appears outside event',
    8: 'Pool activated by event',
    9: 'Quest availability',
    10: 'Creature template override',
    11: 'Creature equipment override',
    12: 'Creature model override',
    13: 'Creature start spell',
    14: 'Creature end spell',
    15: 'Event mail',
    16: 'Gossip menu condition',
    17: 'Gossip option condition',
    18: 'Vendor condition',
    19: 'Creature loot condition',
    20: 'Fishing loot condition',
    21: 'EventAI rule condition',
    22: 'Script command condition',
    23: 'Area trigger condition',
}
# Module game_events, creatures/event_data and shared ActiveGameEvent condition.
HANDLED = LABELS.keys() - {3, 12, 22}
DARKMOON = {4, 5, 23, 24}

CONSUMERS = {
    16: ('SELECT condition_id FROM gossip_menu',),
    17: ('SELECT condition_id FROM gossip_menu_option',),
    18: ('SELECT condition_id FROM npc_vendor', 'SELECT condition_id FROM npc_vendor_template'),
    19: ('''SELECT condition_id FROM creature_loot_template
            WHERE 10 BETWEEN patch_min AND patch_max''',),
    20: ('''SELECT condition_id FROM fishing_loot_template
            WHERE 10 BETWEEN patch_min AND patch_max''',),
    21: ('SELECT condition_id FROM creature_ai_events',),
    22: ('SELECT condition_id FROM creature_ai_scripts',
         'SELECT condition_id FROM quest_end_scripts'),
    23: ('''SELECT required_condition FROM areatrigger_teleport
            JOIN (SELECT id, MAX(patch) AS patch FROM areatrigger_teleport
                  WHERE patch <= 10 GROUP BY id) USING (id, patch)''',),
}


def condition_users(connection, users, events):
    rows = {entry: (kind, values) for entry, kind, *values in connection.execute('''
        SELECT condition_entry, type, value1, value2, value3, value4 FROM conditions
    ''')}

    @cache
    def used_events(condition):
        kind, values = rows.get(condition, (0, ()))
        if kind == 12:  # CONDITION_ACTIVE_GAME_EVENT, including reverse-result rows.
            return {values[0]} & events
        if kind in (-3, -2, -1):
            # vmangos requires logical operands to have lower IDs than the parent.
            operands = values[:1] if kind == -3 else values
            return set().union(*(used_events(child) for child in operands if 0 < child < condition))
        return set()

    for kind, queries in CONSUMERS.items():
        for query in queries:
            for condition, in connection.execute(query):
                found = used_events(condition)
                if found:
                    users[kind].update(found)


def spawn_users(connection, users, events):
    for table, positive, negative in (('creature', 4, 5), ('gameobject', 6, 7)):
        for event, pooled in connection.execute(f'''
            SELECT link.event,
                EXISTS (SELECT 1 FROM pool_{table} AS pool
                        WHERE pool.guid = spawn.guid AND 10 BETWEEN pool.patch_min AND pool.patch_max)
                OR EXISTS (SELECT 1 FROM pool_{table}_template AS pool
                        WHERE pool.id = spawn.id AND 10 BETWEEN pool.patch_min AND pool.patch_max)
            FROM game_event_{table} AS link JOIN {table} AS spawn USING (guid)
            WHERE 10 BETWEEN spawn.patch_min AND spawn.patch_max AND spawn.spawn_flags & 2 = 0
        '''):
            if abs(event) in events:
                users[negative if event < 0 else 8 if pooled else positive].add(abs(event))


def quest_events(connection, events):
    quests = defaultdict(set)
    for quest, event in connection.execute('''
        SELECT link.quest, link.event FROM game_event_quest AS link
        WHERE link.patch_min <= 10 AND EXISTS (
            SELECT 1 FROM quest_template WHERE entry = link.quest AND patch <= 10
        )
    '''):
        if event in events:
            quests[quest].add(event)
    return quests


def universe(connection):
    users = defaultdict(set)
    events = set()
    for event, hardcoded in connection.execute('''
        SELECT entry, hardcoded FROM game_event
        WHERE entry > 0 AND length > 0 AND disabled = 0 AND 10 BETWEEN patch_min AND patch_max
    '''):
        events.add(event)
        kind = 1 if not hardcoded else 2 if event in DARKMOON else 3
        users[kind].add(event)
    spawn_users(connection, users, events)
    quests = quest_events(connection, events)
    if quests:
        users[9].update(set().union(*quests.values()))
    for event, *fields in connection.execute('''
        SELECT event, entry_id, equipment_id, display_id, spell_start, spell_end
        FROM game_event_creature_data AS data
        JOIN (SELECT guid, event, MAX(patch) AS patch FROM game_event_creature_data
              WHERE patch <= 10 GROUP BY guid, event) USING (guid, event, patch)
        JOIN creature USING (guid)
        WHERE 10 BETWEEN creature.patch_min AND creature.patch_max AND creature.spawn_flags & 2 = 0
    '''):
        if event in events:
            for kind, value in enumerate(fields, start=10):
                if value:
                    users[kind].add(event)
    for event, in connection.execute('SELECT DISTINCT event FROM game_event_mail'):
        if abs(event) in events:
            users[15].add(abs(event))
    condition_users(connection, users, events)
    return users, quests


def offered_quests(packet):
    fields = packet['fields']
    if packet['opcode'] == 0x0188:  # SMSG_QUESTGIVER_QUEST_DETAILS
        yield fields.get('entry', {}).get('value')
    elif packet['opcode'] in (0x017D, 0x0185):  # Gossip menu or quest list.
        for quest in fields.get('quests', {}).get('value', []):
            details = quest['value']
            if details.get('icon', {}).get('value') == 5:  # DIALOG_STATUS_AVAILABLE
                yield details['entry']['value']


# Digest of each reviewed scenario fixes the event number and fixture state.
EVENT_PAIRS = {
    'game_event_amorous_8_start': '3c4d2653d6cc56c0bc727eb179f9866c7faddb50897c04d1d8ddf1e9513c425b',
    'game_event_amorous_8_stop': 'c26fb446a0df7315fd7f98fe68e7345b9ce340614a46aff71854893b1e89eaec',
    'game_event_gandling_2_start': '14a66f10ace70fdebbefaaeb52beb754808257f14a0b5937da8798ccbfc3e183',
    'game_event_gandling_2_stop': 'e391417272bf5865eb8f03ae1e184d1008cd4788192406140f61aaf9ce324a59',
    'game_event_guard_34_start': '8155b86b0d9ce8a2bf918dee5497c3509d4cf7f62c7bc8c3d5f3ea00e67b4e88',
    'game_event_guard_34_stop': 'f29a7bd119e31de641e2eb15dc1f7f5f18aee5709dc732e5a81cae75e782fa11',
    'game_event_status_27_start': 'e00484615984c6e3a8a9ffd2c88e6e6e117e4f365519eb07533656759c0a3aaf',
    'game_event_status_27_stop': '996f1d674c352c9d6b8e353bd39e42c0a29565b04d306bcf8f3f31da3180b056',
    'game_event_status_8_start': '27a95654d07b232060d76b8b3907bcf1e966678d58ca0aec8bff9f021cb8a66f',
    'game_event_status_8_stop': '1efb9f185c716d050b2f19214d624d84c422626b36d4de1b23857d5c9cb5d7b7',
    'game_event_switch_27_start': '2a5ef4c64f975e12a56c1f639d788d8c5c6a25b5c28a9d3e12ea9d6a9a508ba2',
    'game_event_switch_27_stop': '79895f87eced59bd11aa21e34760529a82388c0014142b4317a6c1e84d437b45',
    'game_event_39_start': '1dcae3cbaa29c8c8d595fa61ea2b9f3e75ad6e7bea584536ecdb292cc123195b',
    'game_event_39_stop': '514f0487896ace8a7ee11ce77e5c34f37c77ab3067fb66cc0beee1b675c00464',
    'game_event_8_start': 'e8c10e40af5a930eb5adf02976ad23eced0323bdbb40917a37ede42ed27a062e',
    'game_event_8_stop': '6356cded5956f738878fea6811db316a52aa19bc2a7c42f789a470cf505d5d24',
    'game_event_ai_39_start': 'e76a594e5684d1f889314a9fe33328575ea431b1d867bd5178b9a536b023d5dd',
    'game_event_ai_39_stop': '86f7c1ea4e63c112c2fe50d9482121763171569464b630249c94b9d2f96e5089',
}


def response(trace, checkpoint, opcode, creature):
    packets = [p['fields'] for p in trace['packets']
               if p['checkpoint'] == checkpoint and p['opcode'] == opcode]
    if len(packets) == 1:
        guid = packets[0].get('guid', {}).get('value', 0)
        if guid >> 48 == 0xF130 and (guid >> 24) & 0xFFFFFF == creature:
            return packets[0]
    return None


def spawn_observations(db, reviewed):
    # Both states query the same authored GUID. A missing spawn must give only
    # the ordered self-name barrier. Opening visibility alone is insufficient.
    for stem, event, key, kind, table, entry, low in (
        ('game_event_status_8', 8, 'apothecary', 4, 'creature', 16107, 3494),
        ('game_event_status_8', 8, 'cauldron', 6, 'gameobject', 181073, 73232),
        ('game_event_switch_27', -27, 'day_object', 7, 'gameobject', 178571, 20556),
        ('game_event_status_27', -27, 'day_creature', 5, 'creature', 801, 86354),
    ):
        start, stop = stem + '_start', stem + '_stop'
        if start not in reviewed or stop not in reviewed:
            continue
        if not db.execute(f"""
            SELECT 1 FROM game_event_{table} l JOIN {table} s USING(guid)
            WHERE l.event=? AND s.guid=? AND s.id=? AND 10 BETWEEN s.patch_min AND s.patch_max
              AND s.spawn_flags & 2=0
              AND NOT EXISTS (SELECT 1 FROM pool_{table} p WHERE p.guid=s.guid
                              AND 10 BETWEEN p.patch_min AND p.patch_max)
              AND NOT EXISTS (SELECT 1 FROM pool_{table}_template p WHERE p.id=s.id
                              AND 10 BETWEEN p.patch_min AND p.patch_max)
        """, (event, low, entry)).fetchone():
            continue
        present, absent = (start, stop) if event > 0 else (stop, start)
        high = 0xF130 if table == 'creature' else 0xF110
        guid = (high << 48) | (entry << 24) | low
        if event == 8:
            def creates(scenario):
                return [obj['value'] for packet in reviewed[scenario]['packets']
                        if packet['checkpoint'] == 'opening' and packet['opcode'] == 169
                        for obj in packet['fields'].get('objects', {}).get('value', ())
                        if obj['value'].get('kind', {}).get('value') in (2, 3)
                        and obj['value'].get('guid', {}).get('value') == guid]
            if len(creates(present)) != 1 or creates(absent):
                continue
        for scenario, opcode, target in ((present, 387, guid),
                                         (absent, 81, reviewed[absent]['header']['character_guid'])):
            packets = [p for p in reviewed[scenario]['packets'] if p['checkpoint'] == key]
            if (len(packets) != 1 or packets[0]['opcode'] != opcode
                    or packets[0]['fields'].get('guid', {}).get('value') != target):
                break
        else:
            yield kind, (present, abs(event))


def creature_fields(trace, entry, low):
    if not trace:
        return
    prefix = (0xF130 << 24) | entry
    found = []
    for packet in trace['packets']:
        if packet['checkpoint'] != 'opening' or packet['opcode'] != 169:
            continue
        for obj in packet['fields'].get('objects', {}).get('value', ()):
            fields = obj['value']
            guid = fields.get('guid', {}).get('value', 0)
            if fields.get('kind', {}).get('value') not in (2, 3) or guid >> 24 != prefix:
                continue
            if low is not None and guid & 0xffffff != low:
                continue
            found.append((guid, fields['values']['value']))
    if len(found) != 1:
        return
    guid, values = found[0]
    if low is not None:
        replies = [p for p in trace['packets'] if p['checkpoint'] == 'check_spawn']
        if (len(replies) != 1 or replies[0]['opcode'] != 387
                or replies[0]['fields'].get('guid', {}).get('value') != guid
                or replies[0].get('stream', {}).get('kind') != 'reply'):
            return
    return {k: v['value'] for k, v in values.items()}


def has_aura(values, spell):
    return any(values.get(f'field_{i}') == spell for i in range(47, 95))


def effect_observations(db, reviewed):
    for key, event, entry, low in (
        ('guard', 34, 4624, 2167),
        ('gandling', 2, 1853, None),
        ('amorous', 8, 5595, 140),
    ):
        stem = f'game_event_{key}_{event}'
        start = stem + '_start'
        before, after = [creature_fields(reviewed.get(name), entry, low)
                         for name in (stem + '_stop', start)]
        if not before or not after or before.get('field_3') != entry:
            continue
        if event == 2:
            rows = db.execute("""
                SELECT s.datalong, base.display_id1, transformed.display_id1
                FROM creature_ai_events e JOIN creature_ai_scripts s ON e.action1_script=s.id
                JOIN conditions c ON c.condition_entry=s.condition_id
                JOIN spell_template t ON t.entry=s.datalong AND t.build<=5875
                JOIN creature_template base ON base.entry=e.creature_id AND base.patch<=10
                JOIN creature_template transformed ON transformed.entry=t.effectMiscValue1
                    AND transformed.patch<=10
                WHERE e.id=185301 AND e.creature_id=1853 AND e.event_type=11
                    AND e.condition_id=0 AND e.event_chance=100 AND s.command=15
                    AND s.datalong=26200 AND s.datalong2=2 AND c.type=12 AND c.value1=2
                    AND c.flags=0 AND t.effect1=6 AND t.effectApplyAuraName1=56
            """).fetchall()
            if len(rows) != 1:
                continue
            spell, base, transformed = rows[0]
            if (after.get('field_3') == entry and base != transformed
                    and before.get('field_131') == before.get('field_132') == base
                    and after.get('field_132') == base and after.get('field_131') == transformed
                    and not has_aura(before, spell) and has_aura(after, spell)):
                yield 22, (start, event)
            continue
        row = db.execute("""
            SELECT entry_id, spell_start
            FROM game_event_creature_data d JOIN creature s USING(guid)
            WHERE d.event=? AND d.guid=? AND s.id=? AND d.patch<=10
                AND 10 BETWEEN s.patch_min AND s.patch_max AND s.spawn_flags & 2=0
            ORDER BY d.patch DESC LIMIT 1
        """, (event, low, entry)).fetchone()
        if not row:
            continue
        template, spell = row
        if event == 34:
            if template == 15724 and after.get('field_3') == template:
                yield 10, (start, event)
        elif after.get('field_3') != entry:
            continue
        elif event == 8:
            # SpellEffects.cpp case 26870 applies 26869 immediately to a non-player.
            timer = db.execute("""
                SELECT effect2 FROM spell_template WHERE entry=? AND build<=5875
                ORDER BY build DESC LIMIT 1
            """, (spell,)).fetchone()
            if (template == entry and spell == 26870 and timer == (77,)
                    and not has_aura(before, 26869) and has_aura(after, 26869)):
                yield 13, (start, event)


ENVOYS = {18: (15103, 17125), 19: (15102, 18765), 20: (14991, 28629)}


def _envoy_window(db, first, last):
    # SQL dates have no time zone. Require the same rotation throughout the
    # query interval extended by every civil offset from UTC-12 to UTC+14.
    earliest, latest = first - 12 * 3600, last + 14 * 3600
    for event, (entry, guid) in ENVOYS.items():
        rows = db.execute("""
            SELECT start_time, end_time, occurence, length
            FROM game_event e JOIN game_event_creature l ON l.event=e.entry
            JOIN creature c USING (guid)
            WHERE e.entry=? AND c.id=? AND guid=? AND e.disabled=0 AND e.hardcoded=0
              AND 10 BETWEEN e.patch_min AND e.patch_max
              AND 10 BETWEEN c.patch_min AND c.patch_max AND c.spawn_flags & 2=0
              AND c.map=0 AND c.position_x=-8411.89 AND c.position_y=575.031 AND c.position_z=92.3179
        """, (event, entry, guid)).fetchall()
        if len(rows) != 1:
            return False
        start, end, period, duration = rows[0]
        start, end = (datetime.fromisoformat(t).replace(tzinfo=timezone.utc).timestamp()
                      for t in (start, end))
        if (period, duration) != (30240, 6240) or not start <= earliest <= latest < end:
            return False
        phase = (earliest - start) % (period * 60)
        if event == 18:
            if phase + latest - earliest >= duration * 60:
                return False
        elif phase < duration * 60 or phase + latest - earliest >= period * 60:
            return False
    return True


def _elwynn_open(seconds):
    # HardcodedEvents.cpp selects Elwynn for seven days from the first Monday
    # of even months. Installation days precede the open week.
    day = datetime.fromtimestamp(seconds, timezone.utc).date()
    first = day.replace(day=1)
    monday = first + timedelta(days=(-first.weekday()) % 7)
    return day.month % 2 == 0 and 0 <= (day - monday).days < 7


def _faire_window(db, first, last):
    if not (_elwynn_open(first - 12 * 3600) and _elwynn_open(last + 14 * 3600)):
        return False
    for event, entry, guid in ((23, 14849, 38004), (4, 14822, 56615), (23, 14849, 44187)):
        links = db.execute("""
            SELECT event FROM game_event_creature JOIN creature USING(guid)
            WHERE guid=? AND id=? AND map=0 AND position_x BETWEEN -9550 AND -9530
              AND position_y BETWEEN 65 AND 75 AND spawn_flags & 2=0
              AND 10 BETWEEN patch_min AND patch_max
        """, (guid, entry)).fetchall()
        if links != [(event,)] or not db.execute("""
            SELECT 1 FROM game_event WHERE entry=? AND disabled=0 AND hardcoded=1
              AND length>0 AND 10 BETWEEN patch_min AND patch_max
        """, (event,)).fetchone():
            return False
    return True


def calendar_observation(db, trace):
    h = trace['header']
    name = h['scenario']
    if name == 'game_event_calendar_envoys':
        digest = 'f6b9d3d9cabad8bb64c071d8d48508274b7e917e8f04d8f364270aada6fa063a'
        probes = ('warsong', 'alterac', 'arathi')
        entry, low = ENVOYS[18]
        kind, event, window = 1, 18, _envoy_window
    elif name == 'game_event_darkmoon_elwynn':
        digest = '38bbb4ae19ab8ae206ee1e50613ce4c50777b4e6dc07e9ed672e3a5fcddae6e2'
        probes = ('setup_west', 'faire', 'setup_east')
        entry, low = 14822, 56615
        kind, event, window = 2, 4, _faire_window
    else:
        return None
    origin = h['origin']
    provenance = origin.get('provenance', {})
    if (h.get('scenario_sha256') != digest or h.get('behavior') != 'game_events'
            or origin['kind'] != 'golden' or provenance.get('server') != 'vmangos'
            or provenance.get('source_commit') != 'd9173eca3ea08dd985c52dabbcc826898d1d0b77'
            or provenance.get('database_commit') != '464179081673cfd240f7ffe7f0daf96bca0b5a70'):
        return None
    replies = [p for p in trace['packets'] if p['checkpoint'] != 'opening']
    expected = [('before', 463), (probes[0], 81), (probes[1], 387), (probes[2], 81), ('after', 463)]
    if [(p['checkpoint'], p['opcode']) for p in replies] != expected:
        return None
    if any(p['stream'] != {'kind': 'reply', 'id': p['checkpoint']} for p in replies):
        return None
    # The two silent queries end with name replies for the observing Character.
    observer = {'type': 'guid', 'value': h.get('character_guid')}
    for p in (replies[1], replies[3]):
        if not observer['value'] or p['fields'].get('guid') != observer:
            return None
    guid = (0xf130 << 48) | (entry << 24) | low
    if (replies[2]['fields'].get('status') != {'type': 'unsigned', 'value': 0}
            or replies[2]['fields'].get('guid') != {'type': 'guid', 'value': guid}):
        return None
    times = []
    for p in (replies[0], replies[-1]):
        clock = p['fields'].get('time', {})
        ms = clock.get('value')
        if (clock.get('type') != 'wall_clock_ms' or not isinstance(ms, int) or ms % 1000
                or abs(ms - h['recorded_at_unix_ms']) > 2000):
            return None
        times.append(ms // 1000)
    if 0 < times[0] <= times[1] and window(db, *times):
        return kind, (name, event)
    return None


def event_observations(db, traces):
    reviewed = {}
    for trace in traces:
        header = trace['header']
        name = header['scenario']
        if observation := calendar_observation(db, trace):
            yield observation
        if (name in EVENT_PAIRS and header['origin']['kind'] == 'golden'
                and header.get('behavior') == 'game_events'
                and header.get('scenario_sha256') == EVENT_PAIRS[name]):
            reviewed[name] = trace

    yield from spawn_observations(db, reviewed)
    yield from effect_observations(db, reviewed)
    for stem, event, npc in (('game_event_8', 8, 11118), ('game_event_39', 39, 15694),
                             ('game_event_ai_39', 39, 15694)):
        start = stem + '_start'
        pair = [reviewed.get(stem + '_stop'), reviewed.get(start)]
        if not all(pair):
            continue
        if event == 8:
            menus = [response(t, 'seasonal_gossip', 381, npc) for t in pair]
            if all(menus):
                texts = db.execute("""
                    SELECT option_text FROM gossip_menu_option JOIN conditions
                    ON condition_id = condition_entry WHERE menu_id = 349
                    AND type = 12 AND value1 = 8 AND flags = 0
                """).fetchall()
                if len(texts) == 1:
                    digest = sha256(texts[0][0].encode()).hexdigest()
                    before, after = [[o['value']['text']['value'] for o in m['options']['value']]
                                     for m in menus]
                    if before and digest not in before and sorted(after) == sorted([*before, digest]):
                        yield 17, (start, event)
            shops = [response(t, 'seasonal_vendor', 415, npc) for t in pair]
            if all(shops):
                gated = {item for item, in db.execute("""
                    SELECT item FROM npc_vendor JOIN conditions ON condition_id = condition_entry
                    WHERE entry = 11118 AND type = 12 AND value1 = 8 AND flags = 0
                """)}
                before, after = [{i['value']['entry']['value'] for i in shop['items']['value']}
                                 for shop in shops]
                if before and gated and before.isdisjoint(gated) and after == before | gated:
                    yield 18, (start, event)
            continue
        menus = [response(t, 'reveler_greeting', 381, npc) for t in pair]
        if not all(menus):
            continue
        if stem == 'game_event_39':
            before, after = [m['text_id']['value'] for m in menus]
            rows = db.execute("""
                SELECT text_id, condition_id FROM gossip_menu WHERE entry = 6811 AND
                (condition_id = 0 OR condition_id IN (SELECT condition_entry FROM conditions
                  WHERE type = 12 AND value1 = 39 AND flags = 0))
            """).fetchall()
            if (len(rows) == 2 and before != after and (before, 0) in rows
                    and any(text == after and condition for text, condition in rows)):
                yield 16, (start, event)
            continue
        spells = db.execute("""
            SELECT s.datalong FROM creature_ai_events e JOIN conditions c
            ON e.condition_id = c.condition_entry JOIN creature_ai_scripts s
            ON s.id = e.action1_script WHERE e.id = 1569402 AND e.creature_id = 15694
            AND e.event_type = 22 AND e.event_param1 = 58 AND e.event_chance = 100
            AND c.type = 12 AND c.value1 = 39 AND c.flags = 0 AND s.command = 15
        """).fetchall()
        if len(spells) != 1:
            continue
        casts = []
        for trace, menu in zip(pair, menus):
            step = [p for p in trace['packets'] if p['checkpoint'] == 'kiss_reveler']
            if not any(p['opcode'] == 261 and p['fields']['text_emote']['value'] == 58 for p in step):
                break
            casts.append(sum(p['opcode'] == 306 and p['fields']['caster'] == menu['guid']
                             and p['fields']['spell']['value'] == spells[0][0] for p in step))
        if casts == [0, 1]:
            yield 21, (start, event)


def measure(connection, traces):
    users, quests = universe(connection)
    givers = {
        high: set(connection.execute(f'''
            SELECT id, quest FROM {table}_questrelation WHERE 10 BETWEEN patch_min AND patch_max
        '''))
        for high, table in ((0xF130, 'creature'), (0xF110, 'gameobject'))
    }
    covered = dict(event_observations(connection, traces))
    for trace in traces:
        if trace['header']['origin']['kind'] != 'golden':
            continue
        for packet in trace['packets']:
            guid = packet['fields'].get('guid', {}).get('value', 0)
            related = givers.get(guid >> 48)
            if related is None:
                continue
            giver = (guid >> 24) & 0xFFFFFF
            for quest in offered_quests(packet):
                if (giver, quest) not in related:
                    continue
                # An offer shared by several events cannot identify which event enabled it.
                if len(quests.get(quest, ())) == 1:
                    event, = quests[quest]
                    example = trace['header']['scenario'], event
                    covered[9] = min(example, covered.get(9, example))
    return dict(users), covered, HANDLED & users.keys(), {kind: LABELS[kind] for kind in users}
