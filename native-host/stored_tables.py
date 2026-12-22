"""Decodes a Shard's commit log and snapshots into the ids of the tables they hold rows of."""

from collections import defaultdict
import struct

from retention import snapshot_file

# The byte width of each fixed-size type, by its tag in an encoded column type.
WIDTHS = {5: 1, 6: 1, 7: 1, 8: 2, 9: 2, 10: 4, 11: 4, 12: 8, 13: 8, 14: 16, 15: 16, 16: 32, 17: 32, 18: 4, 19: 8}
SUM, PRODUCT, ARRAY, STRING = 1, 2, 3, 4


def row_layouts(host):
    """Maps each table id to the layout of its rows, which `end_of` can step over."""
    columns = defaultdict(list)
    for table, position, encoded in host.rows('SELECT table_id, col_pos, col_type FROM st_column'):
        columns[table].append((position, bytes.fromhex(encoded)))
    return {table: product([layout(encoded, 0)[0] for _, encoded in sorted(rows)]) for table, rows in columns.items()}


def layout(encoded, at):
    """Reads one encoded column type. Returns its layout and the offset after it."""
    tag = encoded[at]
    at += 1
    if tag in WIDTHS:
        return WIDTHS[tag], at
    if tag == STRING:
        return (ARRAY, 1), at
    if tag == ARRAY:
        element, at = layout(encoded, at)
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
        member, at = layout(encoded, at)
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


def logged_transactions(segments, layouts):
    """Yields the reducer and the changed tables of each transaction in the log segments."""
    for segment in segments:
        data = segment.read_bytes()
        assert data[:6] == b'(ds)^2', segment
        at = 10
        while at + 22 <= len(data):
            _, _, count, length = struct.unpack_from('<QQHI', data, at)
            at += 22
            end = at + length
            if not count or end + 4 > len(data):  # Preallocated space, or a commit the Host still writes.
                break
            for _ in range(count):
                reducer, tables, at = transaction(data, at, layouts)
                yield reducer, tables
            assert at == end, f'{segment}: a commit ends at {end}, not {at}'
            at += 4


def transaction(data, at, layouts):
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
        for _ in ('inserts', 'deletes'):
            changed, at = varint(data, at)
            for _ in range(changed):
                [table] = struct.unpack_from('<I', data, at)
                rows, at = varint(data, at + 4)
                tables.add(table)
                for _ in range(rows):
                    at = end_of(layouts[table], data, at)
        truncated, at = varint(data, at)
        tables.update(struct.unpack_from(f'<{truncated}I', data, at))
        at += 4 * truncated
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
