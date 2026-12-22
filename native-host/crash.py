"""Kills the Host at random moments while Characters trade, shop, learn, turn in quests, hunt and
roll for loot. Checks that each Character has exactly what it owned and was owed at the last
committed transaction, that nothing was paid for twice and that what was owed is paid."""

from collections import Counter
from contextlib import suppress
import random
import struct
import threading
import time

from realm_petition import insert
import stored_tables

ROUNDS = 6
BLADE, JERKY = 5090050, 5090052
WOLF, ELDER, QUESTGIVER, VENDOR = 51000, 51002, 51003, 51004
CULL, ERRAND = 5090680, 5090681
CONJURE = 5090682
LESSONS = range(5090700, 5090800)
FACTION = 50900
MAILBOX = 0xf110000000000b01
JERKY_PRICE, BLADE_PRICE, ERRAND_MONEY, ERRAND_STANDING, WOLF_MONEY = 10, 25, 7, 10, 17
BANK_SLOT_PRICES = (1000, 10000)  # The shopper cannot afford the third.
# A backpack has room for all that a run gives. The blades that a Loot Roll gives need two stacks.
JERKY_STACK, BLADE_STACK, REWARD, WON = 1000, 5, 6, 7
BACKPACK = range(23, 39)
# The columns that `character::owned` compares and that both tables have.
PROGRESS = ('money', 'xp', 'level', 'bank_bag_slots')
TABLES = ('game_character', 'game_world_entity', 'game_item_instance', 'game_mail', 'game_corpse_loot',
          'game_quest_reward_spell', 'game_character_quest', 'game_player_spell', 'game_player_reputation',
          'game_pending_spell_impact')


def check(host):
    # The clients skip the intro, and a lost connection leaves the world at once.
    host.call('native_set_world_settings', ['Welcome to LyraCore.', True, 1, False])
    prepare(host)
    names = {'seller': (1000, 1000), 'buyer': (1001, 1000), 'shopper': (1000, 1300), 'errander': (1000, 1600),
             'hunter': (1300, 1000), 'winner': (1300, 1300), 'passer': (1301, 1300)}
    guids = {name: host.character(name.capitalize(), at=(0, x, y, 0)) for name, (x, y) in names.items()}
    committed = stored_tables.last_commit(host, TABLES)
    turns, owed = Counter(), Counter()
    world = enter(host, guids)
    equip(host, guids)
    for kills in range(1, ROUNDS + 1):
        moment = random.uniform(0.3, 2)
        before = play_until_killed(host, world, moment, committed, turns)
        for name, guid in guids.items():
            [saved] = [row for row in before['game_character'] if row['guid'] == guid]
            [unit] = [row for row in before['game_world_entity'] if row['guid'] == guid]
            assert progress(saved) == progress(unit), f'{name} was not saved with its last change'
        balance(before, guids, turns, kills)
        unchanged(before, state(host), guids)
        owed['reward spells'] += len(before['game_quest_reward_spell'])
        owed['reward spells in flight'] += sum(row['spell_id'] == CONJURE for row in before['game_pending_spell_impact'])
        owed['Items on a corpse'] += sum(row['won'] for row in before['game_corpse_loot'])
        owed['Items in the mail'] += len(before['game_mail'])
        print(f'Killed after {moment:.2f} s. Turns so far: {dict(turns)}; owed so far: {dict(owed)}', flush=True)
        world = enter(host, guids)
        host.wait_until(lambda: not rows(host, 'game_quest_reward_spell'), 'a login did not pay an owed reward spell')
        unchanged(before, state(host), guids)
    assert len(turns) == 5, f'a Character never finished a turn: {turns}'
    assert len(+owed) == 4, f'the Host never died with one of these owed: {owed}'
    assert any(row['bank_bag_slots'] for row in rows(host, 'game_character')), 'the shopper never bought a bank slot'
    world = pay_with_little_room(host, world, guids)
    pay_the_winner(host, world, guids)


def pay_with_little_room(host, world, guids):
    """Rewards in the air compete for the last room. Each one arrives whole or stays owed, also when
    the Host dies then. Returns the clients of the new Host."""
    guid = guids['errander']
    fill(host, guid, REWARD + 2)
    before = belongings(state(host))[guid, JERKY]
    for _ in range(5):
        turn_in(host, world)
    host.wait_until(lambda: len(rows(host, 'game_quest_reward_spell')) == 4, 'not one reward of five arrived')
    time.sleep(2)  # The others land too.
    refused = state(host)
    assert len(refused['game_quest_reward_spell']) == 4, 'a reward without room is not owed any more'
    assert belongings(refused)[guid, JERKY] == before + 5 * REWARD, (before, belongings(refused)[guid, JERKY])
    kill(host)
    world = enter(host, guids)  # Without room this login cannot pay.
    recovered = state(host)
    assert len(recovered['game_quest_reward_spell']) == 4, 'a restart took a refused reward off the books'
    unchanged(refused, recovered, guids)
    host.sql(f'UPDATE game_item_template SET max_stack = {2 * JERKY_STACK} WHERE entry = {JERKY}')
    world['errander'].close()
    host.wait_until(lambda: not host.rows(f'SELECT guid FROM game_world_entity WHERE guid = {guid}'), 'the errander stayed')
    world['errander'] = host.log_in(guid)
    host.wait_until(lambda: not rows(host, 'game_quest_reward_spell'), 'a login with room did not pay an owed reward spell')
    unchanged(refused, state(host), guids)
    return world


def pay_the_winner(host, world, guids):
    """Every corpse goes. What was won on one has to come by mail, in stacks that a mailbox gives."""
    before = state(host)
    for corpse in {row['corpse_guid'] for row in before['game_corpse_loot'] if row['won']}:
        with suppress(RuntimeError):  # The corpse can decay first.
            host.call('debug_force_despawn', [corpse])
    host.wait_until(lambda: not any(row['won'] for row in rows(host, 'game_corpse_loot')), 'a won Item stayed on its corpse')
    after = state(host)
    unchanged(before, after, guids)
    assert all(row['item_stack_count'] <= BLADE_STACK for row in after['game_mail']), after['game_mail']
    while open_letter(host, world['winner']):
        pass
    opened, blades = state(host), (guids['winner'], BLADE)
    assert belongings(opened)[blades] == belongings(after)[blades], 'a letter held more than it gave'
    assert blades in {(row['owner_guid'], row['entry']) for row in opened['game_item_instance']}, 'no letter was opened'


def prepare(host):
    # An errand far above the level of its Character is never worth less.
    errand = {'quest_level': 60, 'reward_money': ERRAND_MONEY, 'reward_spell_cast': CONJURE,
              'rew_rep_faction_1': FACTION, 'rew_rep_value_1': ERRAND_STANDING}
    for quest, columns in ((CULL, {}), (ERRAND, errand)):
        insert(host, None, 'game_quest_template', {'entry': quest, 'min_level': 0, 'quest_level': 2,
            'title': f'Quest {quest}', 'reward_money': 0, 'reward_xp': 90, 'repeatable': True} | columns)
    for index, creature in enumerate((WOLF, ELDER)):
        insert(host, None, 'game_quest_objective', {'id': CULL + index, 'quest_entry': CULL, 'obj_index': index,
            'kind': 0, 'target_entry': creature, 'required_count': 60000})
    for role in (0, 1):  # The creature starts the quest and ends it.
        insert(host, None, 'game_creature_quest', {'id': ERRAND + role, 'creature_entry': QUESTGIVER, 'quest_entry': ERRAND, 'role': role})
    spell = {'power_type': 0, 'cost': 0, 'cast_time_ms': 0, 'gcd_ms': 0, 'cooldown_ms': 0, 'range_yd': 30,
        'duration_ms': 0, 'school_mask': 1, 'dispel_type': 0, 'mechanic': 0, 'max_stacks': 0, 'aura_interrupt': 0,
        'attributes': 0, 'spell_level': 1, 'max_level': 0, 'is_negative': False}
    # A cast, and then a flight of a second.
    insert(host, None, 'game_spell', spell | {'spell_id': CONJURE, 'name': 'Conjure Jerky', 'cast_time_ms': 400, 'speed_yps': 5.0})
    for lesson in LESSONS:
        insert(host, None, 'game_spell', spell | {'spell_id': lesson, 'name': f'Lesson {lesson}'})
    # E_CREATE_ITEM on T_TARGET_ALLY, with P_ITEM_ENTRY.
    insert(host, None, 'game_spell_effect', {'id': CONJURE << 2, 'spell_id': CONJURE, 'effect_index': 0, 'kind': 7,
        'base_points': REWARD, 'die_sides': 0, 'per_level': 0.0, 'period_ms': 0, 'target': 2, 'radius_yd': 0.0,
        'chain_targets': 0, 'trigger_spell': 0, 'effect_mechanic': 0, 'p0': JERKY, 'p0_kind': 8, 'p1': 0, 'script_id': 0})
    host.sql(f'DELETE FROM game_creature_loot WHERE creature_entry = {WOLF}')
    for creature, item, count in ((WOLF, JERKY, 1), (ELDER, BLADE, WON)):
        insert(host, None, 'game_creature_loot', {'id': 5090900 + creature, 'creature_entry': creature,
            'item_entry': item, 'chance_bp': 10000, 'count': count, 'group_id': 0})
    host.sql(f'UPDATE game_creature_template SET money_min = {WOLF_MONEY}, money_max = {WOLF_MONEY}, level = 1, max_level = 1 WHERE entry = {WOLF}')
    for item, stack in ((JERKY, JERKY_STACK), (BLADE, BLADE_STACK)):
        host.sql(f'UPDATE game_item_template SET max_stack = {stack} WHERE entry = {item}')
    host.call('debug_stage_meeting_stone', [5090611, MAILBOX, 1, 60, 1581, 0, 1300, 1300, 0])
    host.sql('UPDATE game_gameobject_template SET type_id = 19 WHERE entry = 5090611')


def equip(host, guids):
    for name, money in (('seller', 1000), ('buyer', 1000), ('shopper', 50000), ('errander', 0), ('hunter', 0)):
        host.call('debug_set_money', [guids[name], money])
    host.call('debug_grant_item', [guids['seller'], BLADE, 1])
    for name in ('hunter', 'winner'):
        host.call('debug_grant_quest', [guids[name], CULL])
    host.call('debug_stage_meeting_stone_group', [guids['winner'], [guids['passer']], False])
    # With a full backpack the winner of a Loot Roll has to leave the Item on the corpse.
    fill(host, guids['winner'], 0)


def fill(host, guid, room):
    """Fills the backpack with jerky, with room for this much more of it."""
    free = len(BACKPACK) * JERKY_STACK - room
    for slot, entry, count in host.rows(f'SELECT slot, entry, stack_count FROM game_item_instance WHERE owner_guid = {guid}'):
        if slot in BACKPACK:
            free -= count if entry == JERKY else JERKY_STACK
    host.call('debug_grant_item', [guid, JERKY, free])


def enter(host, guids):
    world = {name: host.log_in(guid) for name, guid in guids.items()}
    world['giver'] = put_beside(host, 'debug_spawn_at_feet', world['errander'], QUESTGIVER)
    world['vendor'] = put_beside(host, 'debug_spawn_at_feet', world['shopper'], VENDOR)
    host.sql(f"UPDATE game_world_entity SET npc_flags = 261 WHERE guid = {world['vendor']}")  # A banker too.
    return world


def put_beside(host, reducer, client, entry):
    """Calls a debug reducer that puts a creature beside the Character. Returns the creature's guid."""
    query = f'SELECT guid FROM game_world_entity WHERE entry = {entry}'
    before = host.rows(query)
    host.call(reducer, [client.guid, entry, 2])
    [[guid]] = [row for row in host.rows(query) if row not in before]
    return guid


def play_until_killed(host, world, seconds, committed, turns):
    """Lets everybody play for a while, kills the Host and starts it again. Returns the last committed rows."""
    over = threading.Event()
    failures = []

    def play(turn):
        try:
            while not over.is_set():
                turn(host, world)
                turns[turn.__name__] += 1
                time.sleep(0.03)
        except Exception as error:  # The kill breaks off whatever a Character is doing.
            if not over.is_set():
                failures.append(error)

    players = [threading.Thread(target=play, args=[turn]) for turn in (trade, shop, turn_in, hunt, roll)]
    for player in players:
        player.start()
    time.sleep(seconds)
    left = {}

    def read_log():
        for player in players:
            player.join()
        left.update(committed())

    over.set()
    kill(host, read_log)
    if failures:
        raise failures[0]
    return left


def kill(host, before_start=None):
    """Kills the Host and starts it again without the clients."""
    host.restart(before_start)
    for client in host.clients:
        client.close()
    host.clients.clear()
    host.await_empty('game_native_player')


def trade(host, world):
    """Whoever has the blade sells it to the other."""
    traders = [world['seller'], world['buyer']]
    [(owner, slot)] = [row for row in host.rows(f'SELECT owner_guid, slot FROM game_item_instance WHERE entry = {BLADE}')
                       if row[0] in (traders[0].guid, traders[1].guid)]
    seller, buyer = sorted(traders, key=lambda trader: trader.guid != owner)
    # Propose, begin, offer the blade, offer the money.
    for client, opcode, body in ((seller, 0x116, struct.pack('<Q', buyer.guid)), (buyer, 0x117, b''),
                                 (seller, 0x11d, bytes([0, 255, slot])), (buyer, 0x11f, struct.pack('<I', BLADE_PRICE))):
        client.send(opcode, body)
        client.collect()
    host.sql('UPDATE game_trade_session SET initiator_accept_after = 0, target_accept_after = 0')
    for client in (seller, buyer):
        client.send(0x11a, bytes(4))
        packets = client.collect()
    assert (0x120, struct.pack('<I', 8)) in packets, ('the trade did not complete', packets)


def shop(host, world):
    client = world['shopper']
    client.send(0x1a2, struct.pack('<QIBB', world['vendor'], JERKY, 1, 1))
    assert 0x166 in opcodes(client.collect()), 'the vendor sold nothing'
    if random.random() < 0.1:
        client.send(0x1b9, struct.pack('<Q', world['vendor']))
    host.call('debug_learn_spell', [client.guid, random.choice(LESSONS)])


def turn_in(host, world):
    client = world['errander']
    client.send(0x189, struct.pack('<QI', world['giver'], ERRAND))
    client.send(0x18e, struct.pack('<QII', world['giver'], ERRAND, 0))
    assert 0x191 in opcodes(client.collect()), 'the quest was not rewarded'


def hunt(host, world):
    client = world['hunter']
    wolf = put_beside(host, 'debug_spawn_corpse_at_feet', client, WOLF)
    client.send(0x15d, struct.pack('<Q', wolf))
    client.send(0x15e)
    client.send(0x108, bytes([0]))
    client.send(0x15f, struct.pack('<Q', wolf))
    packets = opcodes(client.collect())
    assert 0x165 in packets and 0x166 in packets, ('the corpse held nothing', packets)


def roll(host, world):
    winner, passer = world['winner'], world['passer']
    elder = put_beside(host, 'debug_spawn_corpse_at_feet', winner, ELDER)
    for client, vote in ((passer, 0), (winner, 1)):
        client.send(0x2a0, struct.pack('<QIB', elder, 0, vote))
        assert 0x2a1 in opcodes(client.collect()), 'the blade was not rolled for'
    if random.random() < 0.5:  # The winner had no room for it, and now the corpse goes.
        host.call('debug_force_despawn', [elder])
    if random.random() < 0.1:
        open_letter(host, winner)


def open_letter(host, client):
    """Destroys a stack of jerky and takes the blades of a letter instead. Returns whether there were both."""
    jerky = host.rows(f'SELECT slot FROM game_item_instance WHERE owner_guid = {client.guid} AND entry = {JERKY}')
    letters = host.rows(f'SELECT id, item_stack_count FROM game_mail WHERE recipient_guid = {client.guid} AND item_entry = {BLADE}')
    if not jerky or not letters:
        return False
    client.send(0x111, bytes([255, jerky[0][0], 0, 0, 0, 0]))
    mail, count = letters[0]
    client.send(0x246, struct.pack('<QI', MAILBOX, mail))
    packets = client.collect()
    assert (0x239, struct.pack('<IIIII', mail, 2, 0, BLADE, count)) in packets, ('the letter gave nothing', packets)
    return True


def opcodes(packets):
    return [opcode for opcode, _ in packets]


def rows(host, table):
    [result] = host.sql(f'SELECT * FROM {table}')
    names = [column['name']['some'] for column in result['schema']['elements']]
    return [dict(zip(names, row)) for row in result['rows']]


def state(host):
    """The durable rows at one moment: two equal reads, because a corpse can decay between two queries."""
    def read():
        return {table: rows(host, table) for table in TABLES if table != 'game_world_entity'}

    previous, current = None, read()
    while current != previous:
        previous, current = current, read()
    return current


def progress(row):
    return [row[column] for column in PROGRESS]


def belongings(state):
    """How many of each Item each Character owns or is owed, by (guid, entry)."""
    items = Counter()
    for row in state['game_item_instance']:
        items[row['owner_guid'], row['entry']] += row['stack_count']
    for row in state['game_mail']:
        items[row['recipient_guid'], row['item_entry']] += row['item_stack_count']
    for row in state['game_corpse_loot']:
        if row['won']:
            items[row['reserved_for'], row['item_entry']] += row['count']
    for row in state['game_quest_reward_spell']:
        items[row['character_guid'], JERKY] += REWARD
    return items


def kept(state, guids):
    """All that a Character must find again, by what it is."""
    def of(table, *columns):
        return {(row['character_guid'], *(row[column] for column in columns)) for row in state[table]}

    everything = {
        'progress': {(row['guid'], *progress(row)) for row in state['game_character']},
        'Items': {(*key, count) for key, count in belongings(state).items()},
        'spells': of('game_player_spell', 'spell_id'),
        'reputation': of('game_player_reputation', 'faction_id', 'standing'),
        'quests': {(row['character_guid'], row['quest_entry'], row['rewarded'], *row['counts'])
                   for row in state['game_character_quest']},
    }
    return {kind: {row for row in found if row[0] in guids.values()} for kind, found in everything.items()}


def unchanged(before, after, guids):
    before, after = kept(before, guids), kept(after, guids)
    for kind in before:
        assert before[kind] == after[kind], (
            f'{kind}: lost {before[kind] - after[kind]}, gained {after[kind] - before[kind]}')


def balance(state, guids, turns, kills):
    """Each payment must match what it paid for. A kill can break off one turn of each Character,
    after it was paid for."""
    money = {name: next(row['money'] for row in state['game_character'] if row['guid'] == guid)
             for name, guid in guids.items()}
    items = belongings(state)
    counts = {row['character_guid']: row['counts'] for row in state['game_character_quest'] if row['quest_entry'] == CULL}
    standing = {row['character_guid']: row['standing'] for row in state['game_player_reputation'] if row['faction_id'] == FACTION}

    def held(name, entry):
        return items[guids[name], entry]

    sold = held('buyer', BLADE)
    assert held('seller', BLADE) + sold == 1, 'the traded blade was lost or doubled'
    assert (money['seller'], money['buyer']) == (1000 + sold * BLADE_PRICE, 1000 - sold * BLADE_PRICE), (sold, money)
    [slots] = [row['bank_bag_slots'] for row in state['game_character'] if row['guid'] == guids['shopper']]
    spent = held('shopper', JERKY) * JERKY_PRICE + sum(BANK_SLOT_PRICES[:slots])
    assert money['shopper'] + spent == 50000, (money, held('shopper', JERKY), slots)
    errands, part = divmod(held('errander', JERKY), REWARD)
    wins, lost = divmod(held('winner', BLADE), WON)
    assert (part, lost) == (0, 0), 'a reward or a won Item arrived in part'
    assert money['errander'] == errands * ERRAND_MONEY, (money, errands)
    assert standing.get(guids['errander'], 0) == errands * ERRAND_STANDING, (standing, errands)
    wolves, elders = counts[guids['hunter']][0], counts[guids['winner']][1]
    assert money['hunter'] % WOLF_MONEY == 0 and not held('passer', BLADE), (money, items)
    for turn, paid, earned in (('shop', held('shopper', JERKY), turns['shop'] + kills),
                               ('turn_in', errands, turns['turn_in'] + kills),
                               ('hunt', held('hunter', JERKY), wolves),
                               ('hunt', money['hunter'] // WOLF_MONEY, wolves),
                               ('hunt', wolves, turns['hunt'] + kills),
                               ('roll', wins, elders),
                               ('roll', elders, turns['roll'] + kills)):
        assert turns[turn] <= paid <= earned, (turn, turns[turn], paid, earned)
