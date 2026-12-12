"""Authored creature movement breadth for patch 10."""

from collections import defaultdict
from math import dist


KEY = 'creature_movement'
TITLE = 'Creature movement'
UNIT = 'spawn'
METHOD = (
    'Each enabled patch-10 moving creature spawn counts once per default movement kind. '
    'Waypoint paths use the spawn path first, then the template for each possible entry. '
    'A Golden Trace must show a moving creature spline for the same spawn and entry. '
    'Waypoint evidence joins consecutive authored points, wander evidence shows distinct '
    'walking destinations within the spawn radius including a step away from home, '
    'and cyclic evidence requires the cyclic spline flag. Idle spawns have no movement to record.'
)

LABELS = {
    1: 'Random wander',
    2: 'Spawn waypoint patrol',
    3: 'Cyclic spline patrol',
    4: 'Template waypoint patrol',
}
HANDLED = {1, 2, 4}  # world_import_creatures: wander_distance and waypoints.

SMSG_MONSTER_MOVE = 0x00DD
CYCLIC = 0x00100000
NON_WALK = CYCLIC | 0x302  # Cyclic, Flying, Runmode, Falling.
POINT_TOLERANCE = 0.15  # Spline coordinates are single-precision.
MIN_TRAVEL = 0.25


def paths(connection, table, owner):
    result = defaultdict(list)
    for entry, x, y, z in connection.execute(f'''
        SELECT {owner}, position_x, position_y, position_z FROM {table}
        WHERE script_id = 0 OR script_id IN (SELECT id FROM creature_movement_scripts)
        ORDER BY {owner}, point
    '''):
        result[entry].append((x, y, z))
    return result


def movement(connection):
    own = paths(connection, 'creature_movement', 'id')
    template = paths(connection, 'creature_movement_template', 'entry')
    users = defaultdict(set)
    spawns = {}
    for guid, *row in connection.execute('''
        SELECT guid, id, id2, id3, id4, id5, movement_type,
               position_x, position_y, position_z, wander_distance
        FROM creature
        WHERE 10 BETWEEN patch_min AND patch_max
          AND spawn_flags & 2 = 0 AND movement_type IN (1, 2, 3)
    '''):
        *entries, kind, x, y, z, radius = row
        for entry in set(entries) - {0}:
            if kind == 1:
                if radius <= 0:
                    continue
                route = ()
            else:
                route = own.get(guid) or template.get(entry)
                if not route:
                    continue
            mechanism = 4 if kind == 2 and guid not in own else kind
            users[mechanism].add(guid)
            spawns[guid, entry] = mechanism, route, (x, y, z), radius
    return users, spawns


def point(fields, name):
    value = fields.get(name, {}).get('value', {})
    if all(axis in value for axis in 'xyz'):
        return tuple(value[axis]['value'] for axis in 'xyz')
    return None


def observed_movement(trace, spawns):
    wander = defaultdict(list)
    moving_outward = set()
    for packet in trace['packets']:
        if packet['opcode'] != SMSG_MONSTER_MOVE:
            continue
        fields = packet['fields']
        guid = fields.get('guid', {}).get('value', 0)
        if guid >> 48 != 0xF130 or not fields.get('duration', {}).get('value', 0):
            continue
        spawn = guid & 0xFFFFFF
        data = spawns.get((spawn, (guid >> 24) & 0xFFFFFF))
        if data is None or 'flags' not in fields:
            continue
        kind, route, home, radius = data
        flags = fields['flags']['value']
        if kind == 3 and flags & CYCLIC:
            yield kind, spawn
        if flags & CYCLIC:
            continue
        start, end = point(fields, 'position'), point(fields, 'destination')
        if start is None or end is None or dist(start, end) < MIN_TRAVEL:
            continue
        if kind in (2, 4) and any(
            dist(start, previous) <= POINT_TOLERANCE and dist(end, following) <= POINT_TOLERANCE
            for previous, following in zip(route, route[1:] + route[:1])
        ):
            yield kind, spawn
        elif kind == 1 and not flags & NON_WALK:
            start_radius, end_radius = (dist(home[:2], p[:2]) for p in (start, end))
            if max(start_radius, end_radius) > radius + POINT_TOLERANCE:
                continue
            if end_radius > start_radius + POINT_TOLERANCE:
                moving_outward.add(guid)
            if all(dist(end, old) > POINT_TOLERANCE for old in wander[guid]):
                wander[guid].append(end)
            if len(wander[guid]) >= 2 and guid in moving_outward:
                yield kind, spawn


def measure(connection, traces):
    users, spawns = movement(connection)
    covered = {}
    for trace in traces:
        if trace['header']['origin']['kind'] != 'golden':
            continue
        for kind, spawn in observed_movement(trace, spawns):
            example = trace['header']['scenario'], spawn
            covered[kind] = min(example, covered.get(kind, example))
    return dict(users), covered, HANDLED & users.keys(), {kind: LABELS[kind] for kind in users}
