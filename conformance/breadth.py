"""Measure how much of the World Source's content the Golden Traces exercise, by kind.

Writes `conformance/breadth.md` and `conformance/breadth/summary.json` from the pinned World
Source and the Golden Traces at `.wire-harness-rev`. The README section "Breadth" defines the
measure. Each dimension supplies its content by kind and evidence from the traces.
"""

import argparse
from collections import defaultdict
from contextlib import closing
from dataclasses import dataclass
import json
import os
from pathlib import Path
import sqlite3
import sys
import tomllib

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ai_breadth  # noqa: E402
import combat_breadth  # noqa: E402
import condition_breadth  # noqa: E402
import event_breadth  # noqa: E402
import gameobject_breadth  # noqa: E402
import gossip_breadth  # noqa: E402
import item_breadth  # noqa: E402
import item_use_breadth  # noqa: E402
import loot_breadth  # noqa: E402
import loot_rule_breadth  # noqa: E402
import movement_breadth  # noqa: E402
import proc_breadth  # noqa: E402
import profession_breadth  # noqa: E402
import quest_breadth  # noqa: E402
import script_breadth  # noqa: E402
import spell_counts  # noqa: E402
from workspace import harness_pin  # noqa: E402


ROOT = Path(__file__).resolve().parents[1]
DATA = ROOT / 'conformance/breadth'
REPORT = ROOT / 'conformance/breadth.md'
SUMMARY = DATA / 'summary.json'
THRESHOLD_PERCENT = 95
VMANGOS_COMMIT = 'd9173eca3ea08dd985c52dabbcc826898d1d0b77'

SMSG_SPELL_GO = 0x132
UPDATE_OBJECTS = (0x0A9, 0x1F6)
# UNIT_FIELD_AURA, build 5875: OBJECT_END + 0x29, 48 words.
AURA_FIELDS = range(47, 95)
# Players, creatures and pets carry unit fields; other objects reuse these indices.
UNIT_HIGH_GUIDS = (0x0000, 0xF130, 0xF140)
EXAMPLES = 3


@dataclass(frozen=True)
class Slot:
    effect: int
    aura: int
    target_a: int
    target_b: int


@dataclass(frozen=True)
class Dimension:
    key: str
    title: str
    kinds: object = None
    # Whether a named-spell override in the importer makes this dimension's kinds handled.
    named: bool = False
    unit: str = 'spell'
    method: str = ''


def dimensions():
    return [
        Dimension('effects', 'Spell effects', lambda slot: (slot.effect,), True),
        Dimension('auras', 'Aura types', lambda slot: (slot.aura,) if slot.aura else (), True),
        Dimension('targets', 'Implicit targets',
                  lambda slot: tuple(t for t in (slot.target_a, slot.target_b) if t), False),
    ]


def spell_rows(connection):
    """Every build-5875 spell: id -> (name, nonempty slots)."""
    columns = ['entry', 'name'] + [f'{field}{slot}' for slot in (1, 2, 3)
                                   for field in ('effect', 'effectApplyAuraName',
                                                 'effectImplicitTargetA', 'effectImplicitTargetB')]
    spells = {}
    for entry, name, *values in spell_counts.latest(connection, 'spell_template', 'entry', columns):
        slots = tuple(Slot(*values[i:i + 4]) for i in range(0, 12, 4) if values[i])
        spells[entry] = (name, slots)
    return spells


def trainable(classes):
    """The trainable class spells of `spell_counts.counts`, each once: id -> name."""
    return {spell['id']: spell['name'] for row in classes for spell in row['spells']}


def unit_guid(guid):
    return guid >> 48 in UNIT_HIGH_GUIDS


def trace_evidence(traces):
    """Spell ids each Golden Trace shows: (scenario, spell) pairs cast and holding an aura."""
    cast, aura = set(), set()
    for trace in traces:
        if trace['header']['origin']['kind'] != 'golden':
            continue
        scenario = trace['header']['scenario']
        for packet in trace['packets']:
            fields = packet['fields']
            if packet['opcode'] == SMSG_SPELL_GO and 'spell' in fields:
                cast.add((scenario, fields['spell']['value']))
            elif packet['opcode'] in UPDATE_OBJECTS:
                for item in fields.get('objects', {}).get('value', []):
                    unit = item['value']
                    if not unit_guid(unit.get('guid', {}).get('value', 0)):
                        continue
                    values = unit.get('values', {}).get('value', {})
                    for index in AURA_FIELDS:
                        word = values.get(f'field_{index}')
                        if word and word['value']:
                            aura.add((scenario, word['value']))
    return cast, aura


def covered(dimension, spells, cast, aura):
    """Kind -> the (scenario, spell) pairs that exercise it."""
    found = defaultdict(set)
    for evidence, aura_only in ((cast, False), (aura, True)):
        for scenario, spell in evidence:
            for slot in spells.get(spell, ('', ()))[1]:
                if aura_only and not slot.aura:
                    continue
                for kind in dimension.kinds(slot):
                    found[kind].add((scenario, spell))
    return found


def universe(dimension, spells, ids):
    """Kind -> the trainable spells whose slots use it."""
    users = defaultdict(set)
    for spell in ids:
        for slot in spells[spell][1]:
            for kind in dimension.kinds(slot):
                users[kind].add(spell)
    return users


def handled_kinds(dimension, table, spells, users):
    """The kinds the importer gives a Module kind: by its id table, or through a named override."""
    handled = set(table[dimension.key]) | {int(kind) for kind in table['spell_keyed'][dimension.key]}
    if dimension.named:
        named = set(table['named_spells'])
        handled |= {kind for kind, using in users.items()
                    if any(spells[spell][0] in named for spell in using)}
    return handled


def blocked_kinds(entries, dimension):
    blocked = {}
    for entry in entries:
        if set(entry) != {'dimension', 'kind', 'reason'} or not str(entry['reason']).strip():
            raise ValueError(f'blocked entry needs dimension, kind and a reason: {entry}')
        if entry['dimension'] == dimension.key:
            blocked[entry['kind']] = entry['reason']
    return blocked


def measure(dimension, spells, ids, cast, aura, table, blocked_entries):
    users = universe(dimension, spells, ids)
    found = covered(dimension, spells, cast, aura)
    evidence = {kind: min(found[kind]) for kind in users if kind in found}
    return rank(dimension, users, evidence, handled_kinds(dimension, table, spells, users),
                blocked_entries)


def rank(dimension, users, evidence, handled, blocked_entries):
    blocked = blocked_kinds(blocked_entries, dimension)
    unknown = set(blocked) - set(users)
    if unknown:
        unit = 'trainable spell' if dimension.unit == 'spell' else dimension.unit
        raise ValueError(f'{dimension.key}: blocked kinds no {unit} uses: {sorted(unknown)}')
    kinds = sorted((kind for kind in users if kind not in blocked),
                   key=lambda kind: (-len(users[kind]), kind))
    return {
        'dimension': dimension,
        'kinds': kinds,
        'users': users,
        'covered': {kind: evidence[kind] for kind in kinds if kind in evidence},
        'handled': handled,
        'blocked': blocked,
    }


def totals(result):
    kinds, users, found = result['kinds'], result['users'], result['covered']
    return {
        'name': result['dimension'].title,
        'kinds': len(kinds),
        'covered': len(found),
        'weight': sum(len(users[kind]) for kind in kinds),
        'covered_weight': sum(len(users[kind]) for kind in found),
        'unhandled': sum(1 for kind in kinds if kind not in result['handled']),
        'blocked': len(result['blocked']),
    }


def percent(part, whole):
    """Tenths of a percent, rounded down, so the scoreboard prints the same digits."""
    if whole == 0:
        return 'n/a'
    tenths = part * 1000 // whole
    return f'{tenths // 10}.{tenths % 10}%'


def meets(total):
    return total['weight'] > 0 and total['covered_weight'] * 100 >= THRESHOLD_PERCENT * total['weight']


def label(names, result, kind):
    if 'labels' in result:
        return result['labels'][kind]
    entry = names[result['dimension'].key].get(str(kind))
    return entry['name'] if entry else 'unknown'


def render(results, names, spells, revision, database):
    tag, sha = revision
    lines = [
        '# Breadth',
        '',
        'Generated by `conformance/breadth.py` from the World Source',
        f'at database commit `{database}` (build 5875),',
        f'the Golden Traces of harness `{tag}` (`{sha}`)',
        f'and vmangos C++ at `{VMANGOS_COMMIT}`. Do not edit it by hand.',
        '',
        '- **Spell universe.** The trainable class spells `conformance/spell_counts.py` lists, each once.',
        '  A kind is an effect id, an aura type or an implicit target id in one of their effect slots.',
        '  Its weight is the number of those spells that use it.',
        '- **Spell coverage.** A Golden Trace exercises a kind when it casts a spell with that kind',
        '  (SMSG_SPELL_GO), or when a unit holds an aura of that spell (a UNIT_FIELD_AURA word in an',
        '  update) and the kind is in one of its aura slots. The spell can be any World Source spell.',
        '  Statistical traces keep only their first packets, so their rolls cover nothing here.',
        '- **Spell handling.** The importer gives the kind a Module kind, so the Module has a code path for it.',
        '  `conformance/breadth/spell-handled.json` lists the ids; a test in `importer/src/spell.rs`',
        '  recomputes it from the importer. An effect id is handled when `supported_effect` accepts it',
        '  for some misc value with no target or the home-bind target, or it applies an aura. An aura',
        '  type is handled when `aura_mod_to_kind` gives it a kind (a flag kind counts), and',
        '  OVERRIDE_CLASS_SCRIPTS is handled for retained rage. A target id is handled when',
        '  `resolve_target` gives it a kind, or the importer reads it as a location',
        '  (`LOCATION_TARGET_CODES`). An effect id or aura type is also handled when a trainable spell',
        '  that uses it has a named override with a script kind in `importer/src/spell_overrides.rs`.',
        '  Under `spell_keyed`, `spell-handled.json` names the few kinds the Module handles by spell id.',
        '  Handled does not mean conforming: each unhandled kind is one Feature Ledger known gap.',
        f'- **Threshold.** Parity needs {THRESHOLD_PERCENT}% weighted coverage in every dimension.',
        '  Only `conformance/breadth/blocked.toml` can exclude a kind, with a reason.',
        '',
        *(f'- **{r["dimension"].title}.** {r["dimension"].method}'
          for r in results if r['dimension'].method),
        '',
        '## Summary',
        '',
        '| Dimension | Kinds covered | Weighted covered | Unhandled kinds | Blocked kinds |'
        f' At {THRESHOLD_PERCENT}% |',
        '| --- | ---: | ---: | ---: | ---: | --- |',
    ]
    for result in results:
        total = totals(result)
        lines.append(
            f"| {total['name']} | {total['covered']} / {total['kinds']} | "
            f"{percent(total['covered_weight'], total['weight'])} "
            f"({total['covered_weight']} / {total['weight']}) | {total['unhandled']} | "
            f"{total['blocked']} | {'yes' if meets(total) else 'no'} |")
    for result in results:
        dimension, users = result['dimension'], result['users']
        unit = dimension.unit
        count_title = 'Spells' if unit == 'spell' else 'Weight'
        lines += [
            '',
            f'## {dimension.title}: uncovered kinds',
            '',
            'Ranked by weight. Examples are the lowest trainable spell ids that use the kind.'
            if dimension.kinds else f'Ranked by weight. Examples show {unit} IDs.',
            '',
            f'| Rank | Kind | Name | {count_title} | Handled | Examples |',
            '| ---: | ---: | --- | ---: | --- | --- |',
        ]
        rank = 0
        for kind in result['kinds']:
            if kind in result['covered']:
                continue
            rank += 1
            examples = ', '.join(f'{entry} {spells[entry][0]}' if unit == 'spell' else str(entry)
                                 for entry in sorted(users[kind])[:EXAMPLES])
            lines.append(f"| {rank} | {kind} | {label(names, result, kind)} | {len(users[kind])} | "
                         f"{'yes' if kind in result['handled'] else 'no'} | {examples} |")
        if rank == 0:
            lines.append('| | | none | | | |')
        lines += [
            '',
            f'### {dimension.title}: covered kinds',
            '',
            f'| Kind | Name | {count_title} | Handled | First evidence |',
            '| ---: | --- | ---: | --- | --- |',
        ]
        for kind in result['kinds']:
            if kind in result['covered']:
                scenario, entry = result['covered'][kind]
                lines.append(f"| {kind} | {label(names, result, kind)} | {len(users[kind])} | "
                             f"{'yes' if kind in result['handled'] else 'no'} | `{scenario}` {unit} {entry} |")
        if result['blocked']:
            lines += ['', f'### {dimension.title}: blocked kinds', '',
                      '| Kind | vmangos name | Reason |', '| ---: | --- | --- |']
            for kind, reason in sorted(result['blocked'].items()):
                lines.append(f'| {kind} | {label(names, result, kind)} | {reason} |')
    return '\n'.join(lines) + '\n'


def summary(results, revision):
    return json.dumps({
        'threshold_percent': THRESHOLD_PERCENT,
        'harness_revision': revision[1],
        'dimensions': [totals(result) for result in results],
    }, indent=2) + '\n'


def harness_traces(root, explicit):
    """The Golden Traces directory at the pinned revision: `explicit`, or Cargo's git checkout."""
    if explicit is not None:
        return explicit
    sha = harness_pin(root)[1]
    cargo = Path(os.environ.get('CARGO_HOME', Path.home() / '.cargo'))
    for checkout in sorted((cargo / 'git/checkouts').glob(f'wire-harness-*/{sha[:7]}')):
        return checkout / 'traces'
    raise SystemExit(f'no wire-harness checkout at {sha[:7]} under {cargo}/git/checkouts; '
                     'run `cargo fetch`, or pass --traces')


def read_traces(directory):
    traces = [json.loads(path.read_text()) for path in sorted(directory.glob('*.json'))]
    if not traces:
        raise SystemExit(f'no Golden Traces in {directory}')
    return traces


def database_commit(traces):
    """The one World Source commit every Golden Trace was recorded against."""
    databases = {trace['header']['origin']['provenance']['database_commit'] for trace in traces
                 if trace['header']['origin']['kind'] == 'golden'}
    if len(databases) != 1:
        raise SystemExit(f'Golden Traces name {len(databases)} database commits: {sorted(databases)}')
    return databases.pop()


def run(connection, traces, table, blocked_entries):
    spells = spell_rows(connection)
    ids = trainable(spell_counts.counts(connection))
    cast, aura = trace_evidence(traces)
    results = [measure(dimension, spells, ids, cast, aura, table, blocked_entries)
               for dimension in dimensions()]
    for source in (
        quest_breadth, item_breadth, gameobject_breadth, gossip_breadth,
        ai_breadth, script_breadth, condition_breadth, movement_breadth, event_breadth,
        loot_breadth, loot_rule_breadth, item_use_breadth, item_use_breadth.Enchantments, profession_breadth,
        proc_breadth, combat_breadth,
    ):
        dimension = Dimension(source.KEY, source.TITLE, unit=source.UNIT, method=source.METHOD)
        users, evidence, handled, labels = source.measure(connection, traces)
        if not users or not all(users.values()):
            raise ValueError(f'{source.KEY}: empty universe or kind')
        for kind, (scenario, entry) in evidence.items():
            if entry not in users.get(kind, ()):
                raise ValueError(f'{source.KEY}: {scenario} cites unrelated {entry} for {kind}')
        result = rank(dimension, users, evidence, handled, blocked_entries)
        result['labels'] = labels
        results.append(result)
    keys = {r['dimension'].key for r in results}
    for entry in blocked_entries:
        if entry['dimension'] not in keys:
            raise ValueError(f"unknown blocked dimension: {entry['dimension']}")
    return results, spells


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--vmangos', type=Path, help='World Source SQLite (default: as spell_counts.py)')
    parser.add_argument('--traces', type=Path, help='Golden Traces directory at the pinned revision')
    args = parser.parse_args()
    path, expected = spell_counts.locate(args.vmangos, ROOT / '.import/vmangos')
    if path is None:
        raise SystemExit(f'no World Source at {expected}; pass --vmangos')
    revision = harness_pin(ROOT)
    traces = read_traces(harness_traces(ROOT, args.traces))
    database = database_commit(traces)
    table = json.loads((DATA / 'spell-handled.json').read_text())
    names = json.loads((DATA / 'spell-kind-names.json').read_text())
    blocked = tomllib.loads((DATA / 'blocked.toml').read_text()).get('blocked', [])
    with closing(sqlite3.connect(path.resolve().as_uri() + '?mode=ro', uri=True)) as connection:
        connection.execute('PRAGMA query_only = ON')
        results, spells = run(connection, traces, table, blocked)
    REPORT.write_text(render(results, names, spells, revision, database))
    SUMMARY.write_text(summary(results, revision))
    for total in map(totals, results):
        print(f"{total['name']}: {total['covered']}/{total['kinds']} kinds, "
              f"{percent(total['covered_weight'], total['weight'])} weighted, "
              f"{total['unhandled']} unhandled")


if __name__ == '__main__':
    main()
