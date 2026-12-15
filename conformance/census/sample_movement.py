"""Check SMSG_MONSTER_MOVE against independent spawn evidence from the case setup."""
import math
from collections import defaultdict


def point(value):
    xyz = tuple(value[k] for k in 'xyz')
    if not all(map(math.isfinite, xyz)):
        raise ValueError('nonfinite position')
    return xyz


def offset(packed):
    # ByteBuffer.h:482 rounds destination minus vertex to signed quarter yards.
    def component(shift, bits):
        sign = 1 << (bits - 1)
        return (((packed >> shift) & (2 * sign - 1)) ^ sign) - sign

    return component(0, 11), component(11, 11), component(22, 10)


def duration_bounds(move, speed):
    """Enclose each encoded vertex in its rounding cell before measuring the segments."""
    if not math.isfinite(speed) or speed <= 0:
        raise ValueError('missing speed')
    start, end = point(move['position']), point(move['destination'])
    vertices = [(start, 0)]
    for packed in move['offsets']:
        x, y, z = offset(packed)
        # packet_builder.cpp:99 can shift a near-zero offset to avoid a client freeze.
        if abs(x) <= 1 and abs(y) <= 1 and z in (-3, -2, 1, 2):
            raise ValueError('ambiguous short offset')
        vertices.append((tuple(a - b / 4 for a, b in zip(end, (x, y, z))), .125))
    vertices.append((end, 0))
    # MoveSpline.cpp:127 starts at one millisecond and truncates each segment.
    low = high = 1
    for (a, r), (b, s) in zip(vertices, vertices[1:]):
        delta = [abs(x - y) for x, y in zip(a, b)]
        low += int(math.hypot(*(max(0, d-r-s) for d in delta)) * 1000 / speed)
        high += int(math.hypot(*(d+r+s for d in delta)) * 1000 / speed)
    straight = int(math.dist(start, end) * 1000 / speed) - len(vertices) + 2
    return max(1, max(low, straight) - 1), high + 1


def check_wander(move, spawn):
    if spawn['movement_type'] != 1:
        return 'not a wanderer'
    radius = spawn['wander_distance']
    if not math.isfinite(radius) or radius <= 0:
        return 'no wander distance'
    if move['kind'] != 0:
        raise ValueError('stop or facing move needs context')
    if move['flags'] != 0:
        return 'expected ordinary walking'
    # RandomMovementGenerator.cpp:47–54 draws a point around the spawn on the ground.
    if math.dist(point(move['destination'])[:2], point(spawn['origin'])[:2]) > radius:
        return 'outside wander distance'
    low, high = duration_bounds(move, spawn['walk_speed'])
    if not low <= move['duration'] <= high:
        return 'duration outside walk bounds'


def patrol_phases(move, route):
    # The route contains source legs in order, including the return legs of a shuttle.
    if not route:
        raise ValueError('missing patrol route')
    phases = set()
    for i, leg in enumerate(route):
        if any(move.get(k) != leg[k] for k in ('kind', 'flags', 'position', 'destination', 'offsets')):
            continue
        if any(move.get(k) != leg.get(k) for k in ('facing_angle', 'facing_point', 'facing_target')):
            continue
        low, high = duration_bounds(move, leg['speed'])
        if low <= move['duration'] <= high:
            phases.add(i)
    return phases


def review(left, right, evidence=None):
    """Evidence is keyed by side and wire GUID. Missing evidence never grants an exemption."""
    exact = [[], []]
    invalid, unknown = [], []
    patrols = [defaultdict(list), defaultdict(list)]
    for side, moves in enumerate((left, right)):
        rules = evidence[side] if evidence is not None else {}
        for actor, move in moves:
            guid = move['guid']
            rule = rules.get(str(guid), rules.get(guid, {}))
            if rule.get('role') in ('involved', 'escort', 'script', 'chase', 'pet', 'target'):
                exact[side].append((actor, move))
                continue
            if (rule.get('role') != 'ambient' or rule.get('scripted') is not False
                    or not rule.get('source')):
                unknown.append((side, actor, guid, 'unproved role'))
                continue
            try:
                if guid >> 48 != 0xf130 or (guid >> 24) & 0xffffff != rule['entry']:
                    raise ValueError('spawn identity')
                if guid & 0xffffff != rule['guid']:
                    raise ValueError('unbound spawn')
                if rule['movement_type'] == 2:
                    route = rule['route']
                    phases = patrol_phases(move, route)
                    previous = patrols[side][actor, guid]
                    if previous:
                        phases &= {(i+1) % len(route) for i in previous[-1]}
                    previous.append(phases)
                    error = None if phases else 'wrong patrol leg or speed'
                elif rule['movement_type'] in (0, 1):
                    error = check_wander(move, rule)
                else:
                    raise ValueError('unsupported movement generator')
                if error:
                    (invalid if side else unknown).append((side, actor, guid, error))
            except (KeyError, ValueError, TypeError, OverflowError) as exc:
                unknown.append((side, actor, guid, str(exc)))
    for actor, guid in patrols[0].keys() | patrols[1].keys():
        if len(patrols[0][actor, guid]) != len(patrols[1][actor, guid]):
            invalid.append((1, actor, guid, 'patrol count'))
        elif evidence is not None:
            a, b = (rules.get(str(guid), rules.get(guid, {})) for rules in evidence)
            if a.get('route') != b.get('route'):
                invalid.append((1, actor, guid, 'different patrol routes'))
    if exact[0] != exact[1]:
        invalid.append((1, None, None, 'involved movement differs'))
    return {'differences': invalid, 'unresolved': unknown}
