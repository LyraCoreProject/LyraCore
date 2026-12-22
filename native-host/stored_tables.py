"""Decodes a Shard's commit log and snapshots into the ids of the tables they hold rows of, and the
log into the rows of some tables."""

from collections import defaultdict
import struct

from retention import snapshot_file

# The byte width of each fixed-size type, by its tag in an encoded column type.
WIDTHS = {5: 1, 6: 1, 7: 1, 8: 2, 9: 2, 10: 4, 11: 4, 12: 8, 13: 8, 14: 16, 15: 16, 16: 32, 17: 32, 18: 4, 19: 8}
SUM, PRODUCT, ARRAY, STRING = 1, 2, 3, 4
# The same types with a reader for each that `struct` knows. The wider integers stay bytes.
READERS = WIDTHS | {tag: struct.Struct('<' + code) for tag, code in
                    {5: '?', 6: 'b', 7: 'B', 8: 'h', 9: 'H', 10: 'i', 11: 'I', 12: 'q', 13: 'Q', 18: 'f', 19: 'd'}.items()}
CRC32C = list(range(256))
for _ in range(8):
    CRC32C = [crc >> 1 ^ 0x82f63b78 * (crc & 1) for crc in CRC32C]


def crc32c(data):
    crc = 0xffffffff
    for byte in data:
        crc = CRC32C[(crc ^ byte) & 0xff] ^ crc >> 8
    return crc ^ 0xffffffff


def row_layouts(host, database=None):
    """Maps each table id to the layout of its rows, which `end_of` can step over."""
    columns = defaultdict(list)
    for table, position, encoded in host.rows('SELECT table_id, col_pos, col_type FROM st_column', database):
        columns[table].append((position, bytes.fromhex(encoded)))
    return {table: product([layout(encoded, 0)[0] for _, encoded in sorted(rows)]) for table, rows in columns.items()}


def reader(host, table, database=None):
    """Returns the table's id and a function that reads one of its encoded rows into a dict."""
    [[number]] = host.rows(f"SELECT table_id FROM st_table WHERE table_name = '{table}'", database)
    columns = [(name, layout(bytes.fromhex(encoded), 0, READERS)[0]) for _, name, encoded in
               sorted(host.rows(f'SELECT col_pos, col_name, col_type FROM st_column WHERE table_id = {number}', database))]

    def read(row):
        at, values = 0, {}
        for name, column in columns:
            values[name], at = value_of(column, row, at)
        assert at == len(row), f'{len(row) - at} bytes left of a row of {table}'
        return values
    return number, read


def last_commit(host, names):
    """Returns a function that reads the rows of the named tables from the log as its last
    transaction left them, and returns them as dicts by table. The Host must be up now; the
    function also works while it is down."""
    layouts = row_layouts(host)
    readers = {name: reader(host, name) for name in names}
    checked = {}

    def read():
        segments = sorted(host.data.glob('replicas/*/clog/*.log'))
        assert int(segments[0].name.split('.')[0]) == 0, 'the log no longer goes back to the first transaction'
        rows = {table: set() for table, _ in readers.values()}
        for _ in logged_transactions(segments, layouts, rows, checked):
            pass
        return {name: [decoded(row) for row in rows[table]] for name, (table, decoded) in readers.items()}

    return read


def layout(encoded, at, leaves=WIDTHS):
    """Reads one encoded column type. Returns its layout and the offset after it."""
    tag = encoded[at]
    at += 1
    if tag in leaves:
        return leaves[tag], at
    if tag == STRING:
        return (ARRAY, 1), at
    if tag == ARRAY:
        element, at = layout(encoded, at, leaves)
        return (ARRAY, element), at
    assert tag in (SUM, PRODUCT), f'unknown type tag {tag}'
    [count] = struct.unpack_from('<I', encoded, at)
    at += 4
    members = []
    for _ in range(count):
        named = encoded[at] == 0
        at += 1
        if named:
            at += 4 + struct.unpack_from('<I', encoded, at)[0]
        member, at = layout(encoded, at, leaves)
        members.append(member)
    return ((SUM, members) if tag == SUM else product(members)), at


def product(members):
    """Adjacent fixed widths become one, so a row of plain numbers takes one step."""
    joined = []
    for member in members:
        if isinstance(member, int) and joined and isinstance(joined[-1], int):
            joined[-1] += member
        else:
            joined.append(member)
    return joined[0] if len(joined) == 1 else joined


def end_of(value, data, at):
    if isinstance(value, int):
        return at + value
    if isinstance(value, list):
        for member in value:
            at = end_of(member, data, at)
        return at
    kind, inner = value
    if kind == SUM:
        return end_of(inner[data[at]], data, at + 1)
    [count] = struct.unpack_from('<I', data, at)
    at += 4
    if isinstance(inner, int):
        return at + count * inner
    for _ in range(count):
        at = end_of(inner, data, at)
    return at


def value_of(column, data, at):
    """Reads one value by a layout made with `READERS`. Returns it and the offset after it."""
    if isinstance(column, struct.Struct):
        return column.unpack_from(data, at)[0], at + column.size
    if isinstance(column, int):
        return data[at:at + column], at + column
    values = []
    if isinstance(column, list):
        for member in column:
            value, at = value_of(member, data, at)
            values.append(value)
        return values, at
    kind, inner = column
    if kind == SUM:
        return value_of(inner[data[at]], data, at + 1)
    [count] = struct.unpack_from('<I', data, at)
    at += 4
    if isinstance(inner, int):
        return value_of(count * inner, data, at)
    for _ in range(count):
        value, at = value_of(inner, data, at)
        values.append(value)
    return values, at


def logged_transactions(segments, layouts, rows=None, checked=None):
    """Yields the reducer and the changed tables of each transaction in the log segments. `rows` maps
    some table ids to a set of encoded rows, and each transaction changes those sets. `checked` maps
    a segment to the offset up to which an earlier call found every checksum right."""
    rows = rows or {}
    checked = {} if checked is None else checked
    for segment in segments:
        data = segment.read_bytes()
        assert data[:8] == b'(ds)^2\x01\x00', segment
        at = 10
        while at + 22 <= len(data):
            start = at
            _, _, count, length = struct.unpack_from('<QQHI', data, at)
            at += 22
            end = at + length
            if not count or end + 4 > len(data):  # Preallocated space, or a commit the Host still writes.
                break
            if end > checked.get(segment, 0):
                [checksum] = struct.unpack_from('<I', data, end)
                if crc32c(data[start:end]) != checksum:  # The Host drops a last commit it did not finish.
                    assert not any(data[end + 4:]), f'{segment}: the commit at {start} is damaged'
                    break
                checked[segment] = end
            for _ in range(count):
                reducer, tables, at = transaction(data, at, layouts, rows)
                yield reducer, tables
            assert at == end, f'{segment}: a commit ends at {end}, not {at}'
            at += 4


def transaction(data, at, layouts, rows):
    flags = data[at]
    at += 1
    reducer, tables = None, set()
    if flags & 0x80:
        length, name = struct.unpack_from('<IB', data, at)
        reducer = data[at + 5:at + 5 + name].decode()
        at += 4 + length
    if flags & 0x40:
        at += 1 + data[at]
    if flags & 0x20:
        inserts, deletes = defaultdict(set), defaultdict(set)
        for changes in (inserts, deletes):
            changed, at = varint(data, at)
            for _ in range(changed):
                [table] = struct.unpack_from('<I', data, at)
                count, at = varint(data, at + 4)
                tables.add(table)
                for _ in range(count):
                    start, at = at, end_of(layouts[table], data, at)
                    if table in rows:
                        changes[table].add(data[start:at])
        truncated, at = varint(data, at)
        emptied = struct.unpack_from(f'<{truncated}I', data, at)
        tables.update(emptied)
        at += 4 * truncated
        for table in tables & rows.keys():
            if table in emptied:
                rows[table].clear()
            rows[table] -= deletes[table]
            rows[table] |= inserts[table]
    return reducer, tables, at


def varint(data, at):
    value = shift = 0
    while True:
        byte = data[at]
        at += 1
        value |= (byte & 0x7f) << shift
        if byte < 0x80:
            return value, at
        shift += 7


def snapshot_tables(snapshot):
    """The tables a snapshot holds, with or without rows."""
    data = snapshot_file(snapshot).read_bytes()
    assert data[36:40] == b'txyz', snapshot
    # The file's hash, magic, version, database, replica, ABI version and transaction offset.
    at = 32 + 8 + 1 + 32 + 8 + 8 + 8
    [blobs] = struct.unpack_from('<I', data, at)
    at += 4 + 40 * blobs
    [count] = struct.unpack_from('<I', data, at)
    at += 4
    tables = set()
    for _ in range(count):
        table, pages = struct.unpack_from('<II', data, at)
        at += 8 + 36 * pages
        tables.add(table)
    assert at == len(data), snapshot
    return tables
