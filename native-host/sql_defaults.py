"""Write SQL INSERTs the way SpacetimeDB 2.14 reads them: every published column, in published order,
an omitted column taking its published default; see docs/danger-zones.md §1 item 2."""

import re
import struct

INTEGERS = {f'{sign}{bits}': sign == 'I' for sign in 'UI' for bits in (8, 16, 32, 64, 128)}


def section(definition, kind):
    return next(part[kind] for part in definition['sections'] if kind in part)


def published_columns(definition):
    """Each table's published columns in stored order, as (name, default) pairs; the default is the
    declared default as an SQL literal, or None when there is none or SQL has no literal for its type."""
    types = section(definition, 'Typespace')['types']
    tables = {}
    for table in section(definition, 'Tables'):
        defaults = {default['col_id']: default['value'] for default in table.get('default_values') or []}
        elements = types[table['product_type_ref']]['Product']['elements']
        tables[table['source_name']] = [
            (element['name']['some'], literal(element['algebraic_type'], bytes.fromhex(defaults[at])) if at in defaults else None)
            for at, element in enumerate(elements)]
    return tables


def literal(kind, value):
    """The SQL literal of a declared default's little-endian BSATN bytes."""
    name = next(iter(kind)) if len(kind) == 1 and kind[next(iter(kind))] == [] else None
    elements = kind.get('Product', {}).get('elements', [])
    if len(elements) == 1 and elements[0]['name'].get('some') == '__identity__':
        return '0x' + value[::-1].hex()
    if name == 'Bool':
        return 'true' if value[0] else 'false'
    if name in INTEGERS:
        return str(int.from_bytes(value, 'little', signed=INTEGERS[name]))
    if name == 'F64':
        return repr(struct.unpack('<d', value)[0])
    if name == 'F32':
        return shortest_f32(struct.unpack('<f', value)[0])
    if name == 'String':
        return "'" + value[4:].decode().replace("'", "''") + "'"
    return None


def shortest_f32(number):
    """The shortest text that reads back as the same F32, as Rust's `{:?}` writes it (0.389, -1.0)."""
    for digits in range(1, 10):
        text = repr(float(f'{number:.{digits}g}'))
        if struct.unpack('<f', struct.pack('<f', float(text)))[0] == number:
            return text
    return repr(number)


def canonical(name):
    """SpacetimeDB 2.14 publishes `convert_case` 0.6 snake_case column names (`value1` as `value_1`)."""
    words = ['']
    for at, char in enumerate(name):
        if char in '_- ':
            words.append('')
            continue
        before = name[at - 1] if at else ''
        after = name[at + 1:at + 2]
        if (before.islower() and char.isupper()) or (before.isupper() and char.isdigit()) \
                or (before.isdigit() and char.isalpha()) or (before.islower() and char.isdigit()) \
                or (before.isupper() and char.isupper() and after.islower()):
            words.append('')
        words[-1] += char.lower()
    return '_'.join(word for word in words if word)


def statements_of(query):
    return re.split(r"(;)(?=(?:[^']*'[^']*')*[^']*$)", query)


def value_rows(text):
    """Splits `(a,b),(c,d)` into value lists, or returns None when the text is not only tuples."""
    rows, row, cell, depth, quoted = [], [], '', 0, False
    for char in text.strip():
        if char == "'":
            quoted = not quoted
        if not quoted and char == '(':
            depth += 1
            if depth == 1:
                continue
        if not quoted and char == ')':
            depth -= 1
            if depth == 0:
                rows.append(row + [cell.strip()])
                row, cell = [], ''
                continue
        if depth == 0:
            if char not in ', \n\t':
                return None
        elif not quoted and depth == 1 and char == ',':
            row.append(cell.strip())
            cell = ''
        else:
            cell += char
    return rows if depth == 0 and not quoted else None


def in_table_order(query, columns_of):
    """Writes each named INSERT with every published column in published order. `columns_of(table)`
    gives the (name, default) pairs of `published_columns`.

    Raises ValueError for a column the table lacks, a column named twice, unreadable VALUES, a row of
    the wrong length or an omitted column with no default.
    """
    statements = statements_of(query)
    for index, statement in enumerate(statements):
        match = re.match(r'(\s*INSERT INTO (\w+)\s*)\(([^)]*)\)(\s*VALUES\s*)(.*)$', statement, re.S)
        if not match:
            continue
        table = match[2]
        columns = [column.strip() for column in match[3].split(',')]
        named = [canonical(column) for column in columns]
        published = columns_of(table)
        order = [name for name, _ in published]
        for at, column in enumerate(columns):
            if named[at] not in order:
                raise ValueError(f'{table} has no column `{column}`')
            if named[at] in named[:at]:
                raise ValueError(f'{table}.{column} is named twice')
        rows = value_rows(match[5])
        if rows is None:
            raise ValueError(f'{table}: malformed VALUES')
        for row in rows:
            if len(row) != len(columns):
                raise ValueError(f'{table}: {len(row)} values for {len(columns)} columns')
        for name, default in published:
            if name not in named and default is None:
                raise ValueError(f'{table}.{name} has no value and no default')
        values = ','.join('(' + ','.join(row[named.index(name)] if name in named else default
                                         for name, default in published) + ')' for row in rows)
        statements[index] = f"{match[1]}({','.join(order)}){match[4]}{values}"
    return ''.join(statements)
