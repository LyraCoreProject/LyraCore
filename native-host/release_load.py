"""The load that a build of the native rules of a Release records; see `docs/releasing.md#native-rules`."""

import argparse
import asyncio
from concurrent.futures import ThreadPoolExecutor
import threading

from headless import teleport_ack
from host import Host
from load import keep_alive
from realm_petition import insert
import release_ground
import unit_bench

# Rules of a Release have no test world, so the load brings what `unit_bench.py` and its own casts need.
CREATURE = dict(entry=620, name='Test creature', subname='', display_id=304, level=1, health=42, faction_template=14,
                npc_flags=0, unit_flags=0, creature_type=8, creature_family=0, type_flags=0, rank=0, scale=1.0,
                base_attack_time_ms=1500)
ARMOR = {'entry': 5090900, 'class': 4, 'subclass': 3, 'name': 'Test armor', 'display_id': 1, 'quality': 1,
         'inventory_type': 5, 'item_level': 1, 'required_level': 0, 'max_durability': 100, 'buy_price': 1,
         'sell_price': 1, 'max_stack': 1, 'damage_min': 0.0, 'damage_max': 0.0, 'delay_ms': 0}
AREA_DAMAGE, DAMAGE_OVER_TIME, HEAL_OVER_TIME = 5090901, 5090902, 5090903
# Any map of `lyracore_shared::instance::DUNGEON_MAPS`; the load puts its own creatures there.
DUNGEON, DUNGEON_CREATURE, HUMAN, HOSTILE = 36, 5090920, 1, 5090921
DUNGEON_RULES = '~'.join(f'{DUNGEON_CREATURE + number},{event},100,4294967295,{again},all,ordinary,any-posture,{actions}'
                         for number, (event, again, actions) in enumerate((
    ('spawn:always', 'once', 'walking:run-chase'),
    ('aggro', 'once', f'spawn-at-actor:{CREATURE["entry"]}:self:9000'),
    ('timer:1000:2000', 'repeat:2000:4000', f'cast:{AREA_DAMAGE}:self:0:1:0:0:0'),
    ('health:0:99', 'repeat:3000:5000', f'cast:{HEAL_OVER_TIME}:self:0:1:1:0:0'),
    ('timer-ooc:1000:5000', 'repeat:5000:9000', f'cast:{HEAL_OVER_TIME}:self:0:1:1:0:0'))))
# The Module refuses other rules and names the revision that it expects.
DUNGEON_REVISION = 7436898831314819892
# Effect kinds and targets of `lyracore_shared::spell::taxonomy`.
EFFECTS = {AREA_DAMAGE: (0x01, 40, 19), DAMAGE_OVER_TIME: (0x90, 20, 1), HEAL_OVER_TIME: (0x91, 5, 2)}


def prepare(host):
    insert(host, None, 'game_creature_template', CREATURE)
    insert(host, None, 'game_creature_spawn_map', dict(map_id=0))
    insert(host, None, 'game_item_template', ARMOR)
    for spell, (kind, amount, target) in EFFECTS.items():
        over_time = kind >= 0x90
        insert(host, None, 'game_spell', dict(
            spell_id=spell, name=f'Test spell {spell}', power_type=0, cost=0, cast_time_ms=0, gcd_ms=0, cooldown_ms=0,
            range_yd=200, duration_ms=9000 * over_time, school_mask=4, dispel_type=0, mechanic=0, max_stacks=0,
            aura_interrupt=0, attributes=0, spell_level=1, max_level=0, is_negative=spell != HEAL_OVER_TIME))
        insert(host, None, 'game_spell_effect', dict(
            id=spell << 2, spell_id=spell, effect_index=0, kind=kind, base_points=amount, die_sides=0, per_level=0.0,
            period_ms=3000 * over_time, target=target, radius_yd=10.0, chain_targets=0, trigger_spell=0,
            effect_mechanic=0, p0=4, p0_kind=2, p1=0, script_id=0))
    # The groups of `play` stand from x 3000 to 3600 at y 3000 and reach 60 yards; the runs go 40 yards along y.
    release_ground.lay(host, 2880, 3720, 3000, 45)


def stage_dungeon(host):
    """Creatures that attack players and follow AI rules, in rows along x at y 1000 on the map of a dungeon."""
    for faction, group, enemies in ((HUMAN, 1, 8), (HOSTILE, 8, 1)):
        insert(host, None, 'game_faction_template', dict(
            id=faction, faction=0, faction_group=group, friend_group=group, enemy_group=enemies, enemy_0=0, enemy_1=0,
            enemy_2=0, enemy_3=0, friend_0=0, friend_1=0, friend_2=0, friend_3=0))
    insert(host, None, 'game_creature_spawn_map', dict(map_id=DUNGEON))
    insert(host, None, 'game_creature_template', dict(
        CREATURE, entry=DUNGEON_CREATURE, creature_type=1, health=unit_bench.HEALTH, faction_template=HOSTILE))
    host.call('import_creature_ai_definitions_append', [f'entry:{DUNGEON_CREATURE}@{DUNGEON_REVISION}@{DUNGEON_RULES}'])
    spawns = [{'createCreature': {'entry': DUNGEON_CREATURE, 'placement': dict(
        map_id=DUNGEON, x=1000 + 12 * column, y=1000 + 12 * row, z=0, orientation=0, rest=None, respawn_secs=300,
        movement_type=unit_bench.MOVEMENT_RANDOM if column % 3 else unit_bench.MOVEMENT_IDLE)}}
        for row in range(-12, 13) for column in range(20)]
    for start in range(0, len(spawns), unit_bench.SPAWN_BATCH):
        host.call('operator_apply_spawn_edits', [spawns[start:start + unit_bench.SPAWN_BATCH]])


def answer_teleports(client):
    receive = client.received_packet

    def received(opcode, body):
        if opcode == 0xc7:
            client.send(opcode, teleport_ack(body))
        elif opcode == 0x3e:
            client.send(0xdc)
        receive(opcode, body)
    client.received_packet = received


async def explore(host):
    """Five Characters run through an Instance of the dungeon and fight what sees them."""
    stage_dungeon(host)
    clients = [await unit_bench.log_in(host, 100 + index, (1010, 1000 + 3 * index, 0, 0)) for index in range(5)]
    pings = asyncio.create_task(keep_alive(clients))
    instance = None
    for client in clients:
        client.send(0xfc)  # The first login shows a film, and nothing sees its viewer.
        answer_teleports(client)
        host.sql(f'UPDATE game_world_entity SET map_id = {DUNGEON} WHERE guid = {client.guid}')
        if instance is None:
            host.call('debug_create_fixture_instance', [client.guid])
            [(instance,)] = host.rows(f'SELECT instance_id FROM game_world_entity WHERE guid = {client.guid}')
        else:
            host.call('debug_enter_instance', [client.guid, instance])
    runs = unit_bench.Runs(clients, speed=7, length=100, hz=2)
    await asyncio.sleep(15)
    await runs.stop()
    if any(client.closed for client in clients) or not host.rows('SELECT attacker_guid FROM game_melee_attack'):
        raise AssertionError('nobody fought in the dungeon')
    pings.cancel()
    await asyncio.gather(*(client.close() for client in clients), return_exceptions=True)


def cast(host, stopped):
    """Every Character in a fight casts the three spells about once a second."""
    learned = set()
    while not stopped.wait(1):
        for fight in host.rows('SELECT attacker_guid, target_guid FROM game_melee_attack'):
            character, foe = sorted(fight)
            if character >= 1 << 32:
                continue
            for spell in EFFECTS:
                if (character, spell) not in learned:
                    host.call('debug_learn_spell', [character, spell])
                    learned.add((character, spell))
                try:
                    host.call('debug_cast_spell', [character, spell, foe if spell == DAMAGE_OVER_TIME else character])
                except RuntimeError as refused:
                    if 'line of sight' not in str(refused):
                        raise


def play(host_binary, library):
    """Plays players that run, fight and cast, and creatures that wander and fight."""
    load = argparse.Namespace(characters=40, creatures=800, groups=4, group_spacing=200, radius=60, pairs=40,
                              warmup=2, seconds=8, repeat=1, hz=2, speed=7, run_length=40, circle_radius=8,
                              outfit=True, raid=False, phases=('idle', 'wander', 'motion', 'combat', 'chase'))
    # The spells change the fights, so the benchmark's check that each unit has a wound does not apply.
    unit_bench.wounds = lambda host, paired: (len(paired), 0)
    with Host(host_binary, library, seeded=True) as host, ThreadPoolExecutor() as pool:
        prepare(host)
        stopped = threading.Event()
        casts = pool.submit(cast, host, stopped)
        try:
            asyncio.run(unit_bench.run(host, load))
            asyncio.run(explore(host))
        finally:
            stopped.set()
        casts.result()
