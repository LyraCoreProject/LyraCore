# Walk a Realm

Use Python 3.10+ on Linux and dedicated test Accounts on a running, imported build 5875 Realm.
Most paths create one new Character on the first Account. Leave room in the roster.
`race_starts` needs eight free slots for its eight Warriors.
The ownership check needs a second Account. Set the two passwords in Account order.

```bash
read -rs -p 'Comma-separated passwords ' WALK_PASSWORDS
export WALK_PASSWORDS
python3 native-host/walk.py --host "$HOST" --logon-port "$LOGON_PORT" --port "$WORLD_PORT" \
  --paths first_session --accounts "$FIRST,$SECOND" --report "$HOME/walk-report"
unset WALK_PASSWORDS
```

Use `--paths first_session,first_level` for both. Omit it for all paths in filename order.
The full backpack variant buys and splits a cheap stack if available, then falls back
to GM chat for filler items if needed. Only `permission_sweep` and `race_starts` delete Characters,
and each deletes only its own. The command replaces `walk.json`
and `walk.md` in the output directory and exits 1 on failure. Ignore `elapsed_ms` in JSON
when comparing runs. Keep reports out of git.

## Add a path

Create one file here, for example `clock_check.py`. Use a lowercase Python module name.
The runner discovers it automatically. Run it with `--paths clock_check`.

Set a module-level `EXCLUSIVE` string with the reason if a path needs the Realm to itself.
The candidate runner uses it to keep that path out of parallel runs. Check for shared
creatures, objects and settings as well as dedicated Accounts.

```python
from walk_client import check
from walk_wire import u32


def run(walk):
    p = walk.player

    def clock():
        body = p.request(0x1ce, b'', 0x1cf)
        check(len(body) == 4 and u32(body) > 0, f'time reply={body.hex()}')
        return 'SMSG_QUERY_TIME_RESPONSE has a timestamp'

    walk.step('list', 'Realm listed', p.logon)
    walk.step('create', 'new human warrior', p.create, needs=['list'])
    walk.step('enter', 'self visible', p.enter, needs=['create'])
    walk.step('clock', 'World time', clock, needs=['enter'], timeout=5)
```

Steps run immediately in order. Pass a callable. Raise on failure with observed fields,
or return a short observation on success. Declare prerequisites by name in `needs`.
A failure blocks only dependents. The default deadline is 20 seconds (`--timeout`).
Use `assisted=True` for arranged state. GM commands sent by `chat` also mark the step.
Use only client requests. Never include secrets in observations.

- `walk.clients` follows Account order. Each client owns a separate socket and visible state.
  Use `logon()`, `create(race=1, job=1)`, `roster()`, `enter()` and `logout()` (allow 40 seconds).
- `send(op, body)`, `wait(op, prefix=b'')` and `request(op, body, reply, prefix=b'')`
  use little-endian payloads. `wait` and `request` return the next matching body.
  `collect()` reads through a ping and returns opcode/body pairs. Use `receive()` for
  later events such as swings. `packets(op)` returns all matching bodies read this step.
- Reads update `fields[guid]`, `me`, `points[guid]`, `standing`, `buttons` and `bags()`
  (backpack slot to item GUID). Field indices are in the protocol codec's `update_mask.rs`.
- `nearest(entry)` returns a living creature GUID or None. `move((x,y,z))` runs a straight leg,
  `approach(guid)` faces the target. Confirm arrival with an interaction. Allow travel time.
  Use `target(guid)`, `attack_until_dead(guid)`, `loot(guid)` and `gossip(guid)`.
- `accept(giver, quest)`, `turn_in(giver, quest, choice=0)`, `buy(vendor, entry, count=1)`,
  `sell(vendor, item_guid, count=1)`, `equip(backpack_slot)` and `chat(text, language=7)`
  use GUIDs for NPCs. See `first_level.py` for reward and replay checks.
