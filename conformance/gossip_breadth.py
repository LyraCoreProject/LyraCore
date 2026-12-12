"""Measure the source action kinds of gossip option rows."""

from collections import defaultdict
from dataclasses import dataclass
from hashlib import sha256


KEY = 'gossip_options'
TITLE = 'Gossip option kinds'
METHOD = (
    'Each unversioned option row in the patch-10 World Source counts once, with ID '
    '`(menu_id << 32) | id`. A build-5875 Golden Trace covers a kind when it displays a '
    'label, icon and coded flag that uniquely match a row on a reachable creature menu '
    'consistent with the recorded greeting. '
    'Handled kinds have an imported option and a selection path in the Module.'
)
UNIT = 'gossip option'

PATCH = 10
SMSG_GOSSIP_MESSAGE = 0x017D
CREATURE_HIGH_GUID = 0xF130
GOSSIP = 1
QUESTGIVER = 2

NAMES = {
    GOSSIP: 'Gossip',
    QUESTGIVER: 'Quest giver',
    3: 'Vendor',
    4: 'Flight master',
    5: 'Trainer',
    6: 'Spirit healer',
    7: 'Spirit guide',
    8: 'Innkeeper',
    9: 'Banker',
    10: 'Petitioner',
    11: 'Tabard designer',
    12: 'Battlemaster',
    13: 'Auctioneer',
    14: 'Stable master',
    15: 'Armorer',
    16: 'Talent reset',
    17: 'Pet skill reset',
}

# world_import_gossip::options accepts these actions, and native::gossip::select
# dispatches them. The importer omits the quest-giver row and locks the battlemaster row.
HANDLED = {GOSSIP, 3, 4, 5, 6, 8, 9, 10, 11, 16, 17}


@dataclass(frozen=True)
class Option:
    content_id: int
    kind: int
    icon: int
    coded: int
    npc_mask: int
    target_menu: int
    label_hashes: frozenset[str]


def _options(connection):
    menus = defaultdict(list)
    rows = connection.execute('''
        SELECT o.menu_id, o.id, o.option_id, o.option_icon, o.box_coded, o.npc_option_npcflag,
               o.action_menu_id,
               CASE WHEN o.option_broadcast_text = 0 THEN o.option_text ELSE b.male_text END,
               b.female_text
        FROM gossip_menu_option AS o
        LEFT JOIN broadcast_text AS b ON b.entry = o.option_broadcast_text
                                      AND o.option_broadcast_text != 0
    ''')
    for menu, row, kind, icon, coded, mask, target, male, female in rows:
        labels = frozenset(sha256(label.encode()).hexdigest() for label in (male, female) if label)
        menus[menu].append(Option((menu << 32) | row, kind, icon, coded, mask, target, labels))
    return menus


def _creatures(connection):
    return {entry: (menu, flags) for entry, menu, flags in connection.execute('''
        SELECT c.entry, c.gossip_menu_id, c.npc_flags
        FROM creature_template AS c
        JOIN (
            SELECT entry, MAX(patch) AS patch FROM creature_template WHERE patch <= ? GROUP BY entry
        ) AS selected ON c.entry = selected.entry AND c.patch = selected.patch
    ''', (PATCH,))}


def _fingerprints(menus, root, npc_flags, greeting_menus):
    matches = defaultdict(set)
    pending = [root]
    visited = set()
    while pending:
        menu = pending.pop()
        if menu in visited:
            continue
        visited.add(menu)
        rows = menus.get(menu, ())
        if menu == root and not rows:
            rows = menus.get(0, ())
        # Menu zero uses the creature's spawn greeting. Other menus need a source greeting match.
        matching_greeting = menu == 0 or menu in greeting_menus
        for option in rows:
            if not option.npc_mask & npc_flags or option.kind == QUESTGIVER:
                continue
            if option.kind == GOSSIP and option.target_menu > 0:
                pending.append(option.target_menu)
            if matching_greeting:
                for label in option.label_hashes:
                    matches[label, option.icon, option.coded].add((option.kind, option.content_id))
    return matches


def _covered(connection, traces, menus):
    creatures = _creatures(connection)
    greetings = defaultdict(set)
    for menu, greeting in connection.execute('SELECT entry, text_id FROM gossip_menu'):
        greetings[greeting].add(menu)

    covered = {}
    for trace in traces:
        header = trace['header']
        if header.get('origin', {}).get('kind') != 'golden':
            continue
        for packet in trace['packets']:
            if packet['opcode'] != SMSG_GOSSIP_MESSAGE:
                continue
            fields = packet['fields']
            guid = fields.get('guid', {}).get('value', 0)
            greeting = fields.get('text_id', {}).get('value')
            creature = creatures.get((guid >> 24) & 0xFFFFFF)
            if guid >> 48 != CREATURE_HIGH_GUID or creature is None or greeting is None:
                continue
            root, flags = creature
            matches = _fingerprints(menus, root, flags, greetings.get(greeting, ()))
            # The recorded list index belongs to the filtered menu. Match wire fields instead.
            for item in fields.get('options', {}).get('value', ()):
                option = item['value']
                key = tuple(option.get(field, {}).get('value') for field in ('text', 'icon', 'coded'))
                candidates = matches.get(key, ())
                if len(candidates) == 1:
                    kind, content_id = next(iter(candidates))
                    evidence = (header['scenario'], content_id)
                    covered[kind] = min(covered.get(kind, evidence), evidence)
    return covered


def measure(connection, traces):
    """Return option rows, one Golden Trace example per covered kind, handling and labels."""
    menus = _options(connection)
    users = defaultdict(set)
    for rows in menus.values():
        for option in rows:
            users[option.kind].add(option.content_id)
    return dict(users), _covered(connection, traces, menus), HANDLED & users.keys(), dict(NAMES)
