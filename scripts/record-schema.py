#!/usr/bin/env python3
"""Turns the schema that a Host serves (`/v1/database/<name>/schema?version=10`) into the text of
module/tests/schema-0.1.json. Reads stdin and writes stdout."""
import json
import sys

sections = {name: value for section in json.load(sys.stdin)['sections'] for name, value in section.items()}
type_names = {entry['ty']: entry['source_name']['source_name'] for entry in sections['Types']}
types = {}

# The Host lists these in no fixed order.
for table in sections['Tables']:
    for part in ('indexes', 'constraints', 'sequences'):
        table[part].sort(key=json.dumps)


def named(value):
    """The value with type names in place of type numbers, which move with every new type."""
    if isinstance(value, list):
        return [named(part) for part in value]
    if not isinstance(value, dict):
        return value
    return {key: name_of(part) if key in ('Ref', 'product_type_ref') else named(part) for key, part in value.items()}


def name_of(number):
    name = type_names[number]
    if name not in types:
        types[name] = None
        types[name] = named(sections['Typespace']['types'][number])
    return name


# A schedule or an outbox is only valid with the reducers that it names.
called = {entry['function_name'] for entry in sections['Schedules']}
called |= {entry['on_result_reducer'].get('some') for entry in sections['Outboxes']}
found = {
    'Tables': named(sections['Tables']),
    'Schedules': sections['Schedules'],
    'Outboxes': sections['Outboxes'],
    'Reducers': named([entry for entry in sections['Reducers'] if entry['source_name'] in called]),
    'ExplicitNames': sections['ExplicitNames']['entries'],
}
found['Types'] = [dict(name=name, type=body) for name, body in types.items()]
print('{\n' + ',\n'.join(
    f'"{name}": [\n' + ',\n'.join(sorted(map(json.dumps, entries))) + '\n]' for name, entries in found.items()) + '\n}')
