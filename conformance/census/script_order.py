"""Compare script replies using the ordering keys from vMaNGOS ScriptMgr.cpp:86."""
from collections import Counter
import json

TABLES = frozenset(name + '_scripts' for name in (
    'areatrigger', 'creature_ai', 'creature_movement', 'creature_spells', 'event',
    'gameobject', 'generic', 'gossip', 'quest_end', 'quest_start', 'spell',
))


def load_rows(db, table, script_id):
    """Read the original World rows. Keep duplicates and use one index for both traces."""
    if table not in TABLES:
        raise ValueError('unknown script table')
    cursor = db.execute(f'SELECT * FROM {table} WHERE id = ? ORDER BY id, delay, priority',
                        (script_id,))
    names = [column[0] for column in cursor.description]
    return [dict(zip(names, row), table=table) for row in cursor]


def compare_packets(rows, reference, candidate):
    """Each event carries its packet and, for proved commands, the row index and invocation."""
    def event(item):
        packet = item['packet']
        if not {'opcode', 'fields'} <= packet.keys():
            raise ValueError('incomplete packet')
        encoded = json.dumps(packet, sort_keys=True, allow_nan=False, separators=(',', ':'))
        index = item.get('row')
        if index is None:
            return None, (None, encoded)
        if type(index) is not int or not 0 <= index < len(rows):
            raise ValueError('unbound script row')
        row = rows[index]
        if (row['table'] not in TABLES or not item.get('invocation')
                or any(type(row[k]) is not int for k in ('id', 'delay', 'priority', 'command'))):
            raise ValueError('incomplete script evidence')
        key = (row['table'], row['id'], item['invocation'], row['delay'], row['priority'],
               packet.get('checkpoint'), packet.get('character'))
        return key, (index, encoded)

    left, right = ([event(item) for item in trace] for trace in (reference, candidate))
    if left == right:
        return 'exact'
    if [key for key, _ in left] != [key for key, _ in right]:
        return 'different'
    start = 0
    changed = False
    while start < len(left):
        key = left[start][0]
        end = start + 1
        while key is not None and end < len(left) and left[end][0] == key:
            end += 1
        a = [value for _, value in left[start:end]]
        b = [value for _, value in right[start:end]]
        if a != b:
            if key is None or len({index for index, _ in a}) < 2 or Counter(a) != Counter(b):
                return 'different'
            changed = True
        start = end
    return 'tied' if changed else 'different'


def tie_count(reports):
    """Count each passing case once, even when several invocations had ties."""
    return sum(report['passed'] and report.get('script_order') == 'tied' for report in reports)
