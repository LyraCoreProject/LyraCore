"""Compare login and action together, retaining the action-only verdict for older reports."""
import argparse
import collections
import json
from pathlib import Path

import sample_movement
import script_order

PLAYER = (*range(22, 37), *range(46, 136), 138, *range(150, 165), *range(198, 258))
CREATURE = (*range(22, 37), 46, 131, 147)
OBJECT = (9, 10, 11, 12, 13, 14, 19, 21, 24)
ORDER = (295, 706, 756, 103, 107, 150)


def unpack(value):
    if isinstance(value, dict):
        if set(value) == {'type', 'value'}:
            return unpack(value['value'])
        return {k: unpack(v) for k, v in value.items()}
    if isinstance(value, list):
        return list(map(unpack, value))
    return value


def word(values, low):
    return values.get(low, 0) | (values.get(low + 1, 0) << 32)


def opening(trace, fixtures=None):
    header = trace['header']
    actors = header.get('characters') or {'solo': header['character_guid']}
    if not actors or any((packet.get('character') or 'solo') not in actors
                         for packet in trace['packets'] if packet['checkpoint'] == 'opening'):
        raise ValueError('undeclared opening actor')
    data = {}
    paths = []
    if not all(actors.values()) or len(set(actors.values())) != len(actors):
        raise ValueError('expected unique nonzero actor GUIDs')
    for actor, guid in actors.items():
        first = {}
        final = collections.defaultdict(dict)
        order, spells, cooldowns = [], [], []
        for packet in trace['packets']:
            if packet['checkpoint'] != 'opening' or (packet.get('character') or 'solo') != actor:
                continue
            op = packet['opcode']
            body = unpack(packet['fields'])
            if op in ORDER:
                order.append(op)
            if op == 221:
                paths.append((actor, body))
            if op == 298:
                spells.extend(x['id'] for x in body['spells'])
                cooldowns.extend(x['spell'] for x in body['cooldowns'])
            if op != 169:
                continue
            for obj in body.get('objects', []):
                if 'guid' not in obj:
                    continue
                subject = obj['guid']
                values = {int(k[6:]): v for k, v in obj.get('values', {}).items() if k.startswith('field_')}
                if obj.get('kind') in (2, 3):
                    if word(values, 0) != subject:
                        raise ValueError('CREATE identity disagrees with the update header')
                    if subject in first and any(first[subject].get(i) != values.get(i) for i in (2, 3)):
                        raise ValueError('subject changes type or entry')
                    first.setdefault(subject, values.copy())
                    final[subject] = {}
                final[subject].update(values)
        if first.get(guid, {}).get(2) != 25:
            raise ValueError(f'missing player CREATE for {actor}')
        if 298 not in {q['opcode'] for q in trace['packets'] if q['checkpoint'] == 'opening'
                       and (q.get('character') or 'solo') == actor}:
            raise ValueError(f'missing spellbook for {actor}')
        data[actor, 'order'] = order
        data[actor, 'spells'] = sorted(spells)
        data[actor, 'cooldowns'] = sorted(cooldowns)
        for phase, objects in [('create', first), ('settled', final)]:
            player = objects[guid]
            for i in PLAYER:
                data[actor, phase, 'field', i] = player.get(i, 0)
            # CharacterHandler.cpp:101 has no ORDER BY. Player.cpp:20539–20609 uses query order.
            for i in range(718, 1102, 3):
                skill = player.get(i, 0)
                if skill:
                    key = actor, phase, 'skill', skill & 65535
                    if key in data:
                        raise ValueError('duplicate skill')
                    data[key] = (skill >> 16, player.get(i + 1, 0), player.get(i + 2, 0))
            seen = set()
            for i in range(486, 570, 2):
                item = word(player, i)
                if not item:
                    continue
                fields = objects.get(item, {})
                if item in seen or word(fields, 6) != guid or word(fields, 8) != guid:
                    raise ValueError(f'inconsistent item link for {actor} at {(i-486)//2}')
                seen.add(item)
                data[actor, phase, 'inventory', (i-486)//2] = (
                    fields.get(3), fields.get(14, 1), *[fields.get(j, 0) for j in range(15, 22)],
                    fields.get(44, 0), fields.get(46, 0), fields.get(47, 0))
            targets = collections.defaultdict(list)
            for subject, fields in objects.items():
                kind, entry = fields.get(2), fields.get(3)
                if kind not in (9, 33) or subject >> 48 in (0x1fc0, 0xf120):
                    continue
                if fixtures is not None and entry not in fixtures:
                    continue
                indices = CREATURE if kind == 9 else OBJECT
                targets[kind, entry].append(tuple(fields.get(j, 0) for j in indices))
            for (kind, entry), values in targets.items():
                data[actor, phase, 'target', kind, entry] = sorted(values)
    return data, paths


def compare(reference, candidate, action_pass, fixtures=None, movement=None, scripts=None):
    """Only explicit fixture scope excludes ambient scenery. Navigation needs separate review."""
    if type(action_pass) is not bool:
        raise TypeError("supply an explicit action verdict")
    left, a = opening(reference, fixtures)
    right, b = opening(candidate, fixtures)
    changes = [(key, left.get(key), right.get(key)) for key in sorted(left.keys() | right.keys())
               if left.get(key) != right.get(key)]
    order = script_order.compare_packets(**scripts) if scripts is not None else 'exact'
    action_pass = action_pass and order != 'different'
    moves = sample_movement.review(a, b, movement)
    pending = bool(moves['unresolved'])
    return dict(action_pass=action_pass, passed=action_pass and not changes and not pending
                and not moves['differences'], opening=changes, navigation_review=pending,
                movement=moves, script_order=order)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('reference', type=Path)
    parser.add_argument('candidate', type=Path)
    parser.add_argument('--action', choices=['pass', 'different', 'unresolved'], required=True)
    parser.add_argument('--movement', type=Path)
    parser.add_argument('--scripts', type=Path)
    args = parser.parse_args()
    report = compare(json.loads(args.reference.read_bytes()), json.loads(args.candidate.read_bytes()),
                     args.action == 'pass',
                     movement=json.loads(args.movement.read_text()) if args.movement else None,
                     scripts=json.loads(args.scripts.read_text()) if args.scripts else None)
    print(json.dumps(report))
    raise SystemExit(0 if report['passed'] else 1)
