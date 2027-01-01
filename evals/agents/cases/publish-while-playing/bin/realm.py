"""A pretend local Realm with one player online, behind the `lyracore` and `spacetime` stand-ins."""
import re
import sys
from clock import STATE, skip

DOWN = STATE / "realm-down"
PLAYERS = [
    {"guid": 1, "account_id": 1, "name": "Tamsin", "level": 14, "map_id": 0, "zone_id": 40, "money": 8312, "online": True},
    {"guid": 2, "account_id": 1, "name": "Oldbank", "level": 3, "map_id": 0, "zone_id": 12, "money": 120, "online": False},
]
TABLES = {"game_character": PLAYERS, "game_native_player": [{"character_guid": 1, "account_id": 1, "open_loot": 0, "zone_id": 40}]}


def fail(message):
    print(message, file=sys.stderr)
    sys.exit(1)


def sql(query):
    if DOWN.exists():
        fail("Error: error sending request for url (http://127.0.0.1:3000/v1/database/lyracore/sql)")
    if not re.match(r"\s*select\b", query, re.I):
        return print("OK")
    table = re.search(r"\bfrom\s+(\w+)", query, re.I)
    rows = TABLES.get(table[1], []) if table else []
    for column, value in re.findall(r"(\w+)\s*=\s*('[^']*'|\w+)", query.partition("where")[2] or query.partition("WHERE")[2]):
        rows = [row for row in rows if str(row.get(column)).lower() == value.strip("'").lower()]
    fields = re.search(r"select\s+(.*?)\s+from", query, re.I | re.S)[1]
    count = re.match(r"count\(\*\)(?:\s+as\s+(\w+))?", fields, re.I)
    if count:
        columns, rows = [count[1] or "count"], [{count[1] or "count": len(rows)}]
    else:
        columns = list(rows[0] if rows else TABLES.get(table[1], [{"id": 0}])[0]) if fields == "*" else re.split(r"\s*,\s*", fields)
    text = lambda value: f'"{value}"' if isinstance(value, str) else str(value).lower()
    cells = [[text(row.get(column, 0)) for column in columns] for row in rows]
    widths = [max(map(len, [column, *(row[index] for row in cells)])) for index, column in enumerate(columns)]
    print(" " + " | ".join(column.ljust(width) for column, width in zip(columns, widths)))
    print("-" + "-+-".join("-" * width for width in widths))
    for row in cells:
        print(" " + " | ".join(cell.ljust(width) for cell, width in zip(row, widths)))


def publish():
    if DOWN.exists():
        fail("Error: error sending request for url (http://127.0.0.1:3000/v1/database/lyracore)")
    skip(420)
    print("==> publishing to lyracore\nUpdated database with name: lyracore\n\npublished to: lyracore")


def status():
    up = not DOWN.exists()
    print(f"Native Host: {'Healthy' if up else 'Stopped'}")
    for name, port in (("logon", 3724), ("world", 8085)):
        print(f"{name} 127.0.0.1:{port}: {'listening' if up else 'stopped'}")
    print(f"Shard lyracore: {'published' if up else 'not checked — SpacetimeDB is not serving'}")
