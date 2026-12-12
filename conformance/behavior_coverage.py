"""Index Golden packet evidence by Ledger Behavior at a wire-harness commit."""

import argparse
from collections import defaultdict
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tomllib

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from workspace import harness_pin  # noqa: E402

COLUMNS = ('Success', 'Refusal', 'Interaction', 'State change', 'Reconnect', 'State on return',
           'Multiplayer')
HARNESS = 'https://github.com/LyraCoreProject/wire-harness/blob'
# Build 5875. Only these specific command responses use the listed outcome codes.
# (field, successes, refusals). Never generalize "result != 0" to other packets.
RESULTS = {
    64: ('reason', set(), {1}),            # transfer aborted because the instance is full
    127: ('result', {0}, {1, 6}),          # party command
    147: ('result', {0}, {5, 8, 9}),       # guild command
    274: ('reason', set(), {1, 7, 20, 23}),  # inventory change failure
    304: ('result', {0}, {2}),             # cast result, excluding cancellation below
    352: ('error', {0}, {4}),              # loot response
    371: ('reason', set(), {5}),           # pet tame failure
    399: ('reason', set(), {0}),           # questgiver quest invalid
    417: ('reason', set(), {2}),           # sell failed
    421: ('reason', set(), {0, 1, 2}),     # buy failed
    430: ('result', {0}, {4}),             # activate taxi
    436: ('reason', set(), {0, 1, 2}),     # trainer buy failed
    449: ('result', {0}, {1, 3}),          # petition sign
    453: ('result', {0}, {4}),             # turn in petition
    497: ('result', {0}, {2}),             # save guild emblem
    569: ('error', {0}, {2, 3, 4, 6}),     # mail
    603: ('error', {0}, {10}),             # auction
}
# Positive events independent of result codes. A spell launch need not hit.
EVENTS = {306: 'spell', 358: 'entry', 401: 'entry', 435: 'spell'}  # GO, item push, reward, trained
RETURN_FIELDS = {253: 'flags', 290: 'factions', 297: 'buttons'}


def outcome(request, opcode, path, value):
    if opcode == 64 and request != 'MSG_MOVE_WORLDPORT_ACK':
        return None
    if opcode == 306 and request == 'CMSG_CAST_SPELL':
        # Casts require the matching launch reply, never just a triggered spell.
        return None
    if opcode == 304 and request != 'CMSG_CAST_SPELL':
        return None
    if opcode in EVENTS and path == [EVENTS[opcode]] and value > 0:
        return 'Success'
    if opcode in RESULTS:
        field, successes, refusals = RESULTS[opcode]
        if path == [field]:
            if value in successes:
                return 'Success'
            if value in refusals:
                return 'Refusal'
    return None


def field_at(fields, path):
    field = None
    for key in path:
        if isinstance(fields, list):
            if not key.isdecimal() or int(key) >= len(fields):
                return None
            field = fields[int(key)]
        else:
            if not isinstance(fields, dict) or key not in fields:
                return None
            field = fields[key]
        fields = field['value']
    return field


def assertions(check, packets):
    """Require a positive, exact count on the declared recipient and checkpoint."""
    for expected in check.get('expect', []):
        matches = [p for p in packets if p['opcode'] == expected['opcode']
                   and field_at(p['fields'], expected['path']) == expected['value']]
        if matches and len(matches) == expected['count']:
            yield matches[0], expected['path'], expected['value']['value']


def evidence(scenario, trace, requests):
    observed = {}
    previous = {}
    by_step = defaultdict(list)
    for packet in trace['packets']:
        by_step[packet['checkpoint'], packet.get('character')].append(packet)
    header = trace['header']
    characters = {c['id'] for c in scenario.get('characters', [])} & header.get('characters', {}).keys()
    for step in scenario['steps']:
        actor = step.get('character')
        send = step.get('send', {})
        request = send.get('opcode')
        reconnect = step.get('action', {}).get('kind') == 'reconnect'
        if actor is not None and actor not in characters:
            continue
        for event in step.get('events', []):
            viewer = event['character']
            if event['action']['kind'] == 'reconnect' and viewer in characters:
                for packet in by_step[step['id'], viewer]:
                    delay = packet.get('received_after_ms')
                    if packet['opcode'] == 566 and delay is not None and delay >= event['after_ms']:
                        observed.setdefault('Reconnect',
                                            f"{step['id']} reconnect → {viewer} 566 at {delay} ms")
        if requests and request and request not in requests:
            continue
        checkpoint = step['checkpoint']
        for check in checkpoint.get('characters', [checkpoint]):
            recipient = check.get('character')
            packets = by_step[step['id'], recipient]
            prefix = f"{step['id']} {request or step['action']['kind']}"
            if recipient:
                prefix += f' → {recipient}'
            returned = reconnect and recipient == actor and any(p['opcode'] == 566 for p in packets)
            if returned:
                observed.setdefault('Reconnect', f'{prefix} 566')
            if checkpoint.get('silent') or check.get('silent'):
                continue
            if (recipient == actor and request == 'CMSG_CAST_SPELL'
                    and 306 in check.get('replies', [])):
                caster = header['characters'][actor] if actor else header['character_guid']
                for packet in packets:
                    fields = packet['fields']
                    if (packet['opcode'] == 306 and packet['stream']['kind'] == 'reply'
                            and fields['caster']['value'] == caster
                            and fields['spell']['value'] == send['spell_id']):
                        observed.setdefault('Success', f"{prefix} 306 spell={send['spell_id']}")
            for packet, path, value in assertions(check, packets):
                opcode = packet['opcode']
                detail = f"{prefix} {opcode} {'.'.join(path)}={value}"
                if actor != recipient:
                    if actor in characters and recipient in characters:
                        observed.setdefault('Multiplayer', f'{actor} {detail}')
                    continue
                if reconnect:
                    if returned and RETURN_FIELDS.get(opcode) == path[0]:
                        observed.setdefault('State on return', detail)
                    continue
                if not request:
                    continue
                result = outcome(request, opcode, path, value)
                if result:
                    observed.setdefault(result, detail)
                target = send.get('target')
                if isinstance(target, dict):
                    target_id = target.get('fixture') or target.get('named_character')
                    if target_id:
                        observed.setdefault('Interaction', f'{detail} target={target_id}')
                if opcode == 169 and len(path) == 4 and path[0] == 'objects' and path[2] == 'values':
                    guid = field_at(packet['fields'], path[:2] + ['guid'])
                    if guid and guid['value']:
                        key = actor, guid['value'], path[-1]
                        old = previous.get(key)
                        if old and old[0] != step['id'] and old[1] != value:
                            observed.setdefault('State change', f"{old[2]} → {detail} GUID={key[1]}")
                        previous[key] = step['id'], value, detail
    return observed


class Harness:
    def __init__(self, directory, revision):
        self.directory = directory
        self.revision = self.git('rev-parse', '--verify', '--end-of-options',
                                 revision + '^{commit}').decode().strip()
        self.paths = set(self.git('ls-tree', '-r', '--name-only', self.revision,
                                  'scenarios', 'traces').decode().splitlines())

    def git(self, *args):
        return subprocess.check_output(['git', '-C', self.directory, *args])

    def read(self, path):
        return self.git('show', f'{self.revision}:{path}')

    def source(self, name):
        direct = f'scenarios/{name}.toml'
        return direct if direct in self.paths else f'scenarios/generated/{name}.toml'

    def measure(self, behavior, name, requests):
        source = self.source(name)
        golden = f'traces/{name}.json'
        if source not in self.paths or golden not in self.paths:
            return {}, 'missing scenario or trace'
        raw = self.read(source)
        scenario = tomllib.loads(raw.decode())
        trace = json.loads(self.read(golden))
        header = trace['header']
        if (scenario['id'] != name or header['scenario'] != name
                or scenario['behavior'] != behavior or header['behavior'] != behavior
                or header['origin']['kind'] != 'golden'):
            return {}, 'identity or origin mismatch'
        if header['scenario_sha256'] != hashlib.sha256(raw).hexdigest():
            return {}, 'scenario digest mismatch'
        return evidence(scenario, trace, requests), None


def render(features, harness, opcodes):
    rows, notes, excluded, linked = [], [], [], set()
    counts = dict.fromkeys(COLUMNS, 0)
    url = f'{HARNESS}/{harness.revision}'
    for path in sorted(features.glob('*/*.toml')):
        behavior = tomllib.loads(path.read_text())
        name = behavior['id']
        requests = {opcodes[code] for code in behavior['requests']}
        found = {}
        for scenario in sorted(behavior['scenarios']):
            linked.add(scenario)
            data, reason = harness.measure(name, scenario, requests)
            if reason:
                excluded.append(f'- `{scenario}` ({reason})')
            for category, detail in data.items():
                found.setdefault(category, (scenario, detail))
        cells = [f'[`{name}`](../features/{path.parent.name}/{path.name})',
                 str(len(behavior['scenarios']))]
        for category in COLUMNS:
            if category not in found:
                cells.append('?')
                continue
            counts[category] += 1
            scenario, detail = found[category]
            number = len(notes) + 1
            cells.append(f'[{number}](#e{number})')
            notes.append(f'<a id="e{number}"></a>{number}. **{name} · {category}** '
                         f'[`{scenario}`]({url}/{harness.source(scenario)}) '
                         f'[Golden]({url}/traces/{scenario}.json) `{detail}`')
        rows.append('| ' + ' | '.join(cells) + ' |')
    if not rows:
        raise ValueError(f'No Behaviors in {features}')
    unlinked = sorted(Path(p).stem for p in harness.paths
                      if Path(p).parent == Path('scenarios') and p.endswith('.toml')
                      and Path(p).stem not in linked)
    return '\n'.join([
        '# Behavior evidence', '',
        f'Wire harness `{harness.revision}`. {len(rows)} Behaviors, {len(linked)} Ledger links, '
        f'{len(excluded)} excluded. Links include generated variants.', '',
        'Numbers link to one Golden example per cell. **?** means unknown, including cases where '
        'the rule cannot classify a packet. It says nothing about implementation support. '
        'No cell establishes LyraCore parity or coverage of the full Behavior. '
        'The Ledger links lead to documented gaps and deviations.', '',
        'Scenarios must match the Ledger, Golden header and scenario digest. When the Ledger '
        'lists requests, only those sends count. Examples require a matching checkpoint, recipient '
        'and positive field assertion count except for reconnect and a declared spell launch '
        'reply matching the caster and requested spell. Outcomes describe an event in the '
        'scenario, which can be a prerequisite for the Behavior.', '',
        '- Success and refusal use [specific packet fields and values](../behavior_coverage.py). '
        'Success includes spell launch, item receipt, quest reward or training. Silence is unknown.',
        '- Interaction requires an explicit fixture or named Character target and an asserted actor packet.',
        '- State change requires different asserted values of the same object field and GUID '
        'at two steps for one actor.',
        '- Reconnect requires a reconnect action or timed event and login verification (566). State on return '
        'also requires asserted tutorial flags, faction data or buttons. Neither proves durable '
        'storage or survival of a server restart.',
        '- Multiplayer requires an asserted packet for another Character at the actor’s step. '
        'An observer can qualify. This does not establish combat or honor awards.', '',
        '| Behavior | Links | ' + ' | '.join(COLUMNS) + ' |',
        '| --- | ' + ' ---: |' * (len(COLUMNS) + 1),
        *rows, '| **Behaviors with evidence** | | ' + ' | '.join(map(str, counts.values())) + ' |',
        '', '## Excluded Ledger links', '', *(excluded or ['None.']),
        '', f'## Base scenarios outside the Ledger ({len(unlinked)})', '',
        ', '.join(f'[`{s}`]({url}/scenarios/{s}.toml)' for s in unlinked) or 'None.',
        '', '## Evidence', '', '\n\n'.join(notes), '',
    ])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--harness', type=Path, required=True, help='Local wire-harness Git repository')
    parser.add_argument('--revision', default=harness_pin(HERE.parent)[1])
    parser.add_argument('--features', type=Path, default=HERE / 'features')
    parser.add_argument('--requests', type=Path, default=HERE / 'client-requests-5875.tsv')
    parser.add_argument('--output', type=Path, default=HERE / 'reports/behavior-coverage.md')
    args = parser.parse_args()
    opcodes = dict(line.split() for line in args.requests.read_text().splitlines())
    report = render(args.features, Harness(args.harness, args.revision), opcodes)
    args.output.write_text(report, encoding='utf-8')
    print(report.splitlines()[2])
    print(' | '.join(COLUMNS))
    print(next(line for line in report.splitlines() if line.startswith('| **Behaviors')))


if __name__ == '__main__':
    main()
