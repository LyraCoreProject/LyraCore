"""Checks what a restart does with a Realm in the middle of play, by the rules of ADR 0013 (§3 to §7).

A scene sets something up, yields when the Host may die, and goes on when the Shard has started
again. All scenes of one kill share it, so the start has to settle all of them at once. The check
goes on after a scene fails, and names every one that did at the end."""

import re
import struct
import time
import traceback

from crash import opcodes
from headless import cast
from host import ROOT
from realm_petition import insert
from shard_stop import SLOW_START
import stored_tables

START = 'native_shard_start'
# The Module's `client_disconnected`, which the Host calls for each connection of the last run after a start.
DISCONNECT = 'on_disconnect'
# The tables whose last committed rows the scenes compare with.
KEPT = ('game_character', 'game_character_quest', 'game_character_death', 'game_group_member')
DOWNTIME_SECONDS = 60
# What everything that a downtime must not consume has left, so it would not survive one.
SHORT_SECONDS = 45
# How far apart a time in the log and one that this check took may be.
SLACK_SECONDS = 3
PARTLY_LOOTED_SECONDS = 300
HOUR = 3600
THIRTY_DAYS = 30 * 24 * HOUR
TICK_MS, IDLE_TICK_MS = 125, 600_000
IN_COMBAT, IN_FLIGHT = 0x80000, 0x100000
GHOST = 0x10

WOLF, VENDOR, BOAR = 51000, 51004, 51008
BLADE, JERKY = 5090050, 5090052
TAME_BEAST = 50300
WARSONG_GULCH = 489
DESERTER = 26013
MAIN_HAND = 15

BRUTE, TOTEM = 5091000, 5091001
PLAY_ONLY, REAL_TIME, CONJURED, VIAL = 5091010, 5091011, 5091012, 5091013
TRAP, CHEST, DUEL_FLAG = 5091020, 5091021, 5091022
ERRAND = 5091030
NODES, PATH = (5091040, 5091041), 5091042
ENCHANTMENT = 5091050
(BUFF, SHORT_BUFF, CURSE, HOWL, CHARM, SUMMON_TOTEM, PLACE_TRAP, CONJURE, POISON, CHALLENGE, REST,
 SHORT_REST, KILL) = range(5091100, 5091113)

# The columns that the second of two starts in a row may change, because they hold its own time.
OWN_TIME = {'game_gm_ticket_system': 'last_change_micros', 'game_mail_sweep': 'last_check',
            'game_native_admission_limits': 'started_secs', 'game_realm_list_snapshot': 'refresh_at'}
# Durable tables in which §7 lets no start leave a row.
ENDED = ('game_charm', 'game_duel', 'game_hunter_trap', 'game_battleground', 'game_battleground_player',
         'game_battleground_entry_point', 'game_chat_channel_member', 'game_reputation_session', 'game_area_aura_source',
         'game_area_aura_copy', 'game_ground_area_aura', 'game_encounter_spawn')
# The first digits of the guid of a creature, a pet too.
CREATURE = 0xf13, 0xf14
# Durable tables that also hold rows of creatures, and the column that names the creature.
OF_CREATURES = {'game_aura': 'target_guid', 'game_spell_cd': 'caster_guid', 'game_corpse_loot': 'corpse_guid'}


def check(host):
    host.call('native_set_world_settings', ['Welcome to LyraCore.', True, 1, False])
    prepare(host)
    log = StartLog(host)
    failed = restart_with(host, log, IN_THE_MIDDLE, before_start=lambda: kill_during_the_start(host, log))
    failed += restart_with(host, log, OVER_A_DOWNTIME, downtime=DOWNTIME_SECONDS)
    # A start on the result of a start.
    for _ in range(2):
        host.restart(before_start=log.mark)
    log.read()
    for judge in (log.starts_write_only_named_tables, log.starts_leave_nothing_of_the_last_run,
                  log.disconnects_after_a_start_write_nothing, log.a_second_start_writes_nothing):
        failed += judged(judge.__name__, judge)
    # The runner would delete every Character that a scene created, one call each.
    host.characters = host.character_guids()
    assert not failed, f'{len(failed)} failed: {", ".join(failed)}'


def restart_with(host, log, scenes, downtime=0, before_start=None):
    """Kills the Host once in the middle of all the scenes. Returns the names of those that fail."""
    host.call('debug_rearm_creature_tick', [TICK_MS])
    playing = []
    for scene in scenes:
        stage = Stage(host)
        script = scene(host, stage)
        next(script)
        playing.append((scene.__name__, script))
    # A scene that finds a creature after the restart then knows that the start placed it.
    host.call('debug_rearm_creature_tick', [IDLE_TICK_MS])
    if before_start:
        host.sql("INSERT INTO game_package_config (id,package_name,key,value) "
                 f"VALUES (0,'debug','ShardStart.Break','{SLOW_START}')")
    committed = stored_tables.last_commit(host, KEPT)
    host.process.kill()
    Stage.killed = time.time()
    host.process.wait()
    log.mark()
    Stage.before = committed()
    if before_start:
        before_start()
    time.sleep(max(0, Stage.killed + downtime - time.time()))
    for client in host.clients:
        client.close()
    host.clients.clear()
    host.start()
    host.wait_until(host.answers, 'the Shard did not start')
    if before_start:
        host.sql("DELETE FROM game_package_config WHERE package_name = 'debug'")
    return [name for name, script in playing for name in judged(name, lambda: next(script, None))]


def judged(name, judge):
    """Returns the name in a list if `judge` fails."""
    try:
        judge()
    except Exception:
        traceback.print_exc()
        print(f'  FAIL {name}', flush=True)
        return [name]
    print(f'  PASS {name}', flush=True)
    return []


def kill_during_the_start(host, log):
    """Kills the Host again when its start has made every write and has not committed."""
    written = log.length()
    host.start()
    host.wait_until(lambda: any('the Shard Start is slow' in path.read_text()
                                for path in host.data.glob('replicas/*/module_logs/*')), 'the start did not make its writes')
    host.process.kill()
    host.process.wait()
    assert log.length() == written, 'the interrupted start wrote something'


class Stage:
    """The place of one scene, out of reach of the others, and what the log held at the kill."""

    placed = 0
    before = killed = None

    def __init__(self, host):
        self.host = host
        self.x, self.y = 1000 + 300 * (Stage.placed % 8), 1000 + 300 * (Stage.placed // 8)
        Stage.placed += 1

    def at(self, dx=0):
        return (0, self.x + dx, self.y, 0)

    def enter(self, name, dx=0, race=1, cls=1):
        return self.host.enter_world(name, race, cls, at=self.at(dx))

    def creature(self, entry=BRUTE, dx=0, respawn_secs=HOUR):
        """Adds a creature to the world as an Operator does, so it has a spawn of its own."""
        query = f'SELECT guid FROM game_creature_spawn WHERE entry = {entry}'
        before = self.host.rows(query)
        _, x, y, z = self.at(dx)
        self.host.call('operator_create_creature_spawn', [entry, {'map_id': 0, 'x': x, 'y': y, 'z': z, 'orientation': 0,
            'movement_type': 0, 'respawn_secs': respawn_secs, 'rest': {'none': []}}])
        [[guid]] = [row for row in self.host.rows(query) if row not in before]
        self.host.wait_until(lambda: unit(self.host, guid), 'the creature did not appear')
        return guid

    def row(self, table, **match):
        """The one row of a kept table that the kill left."""
        [row] = [row for row in Stage.before[table] if all(row[name] == value for name, value in match.items())]
        return row


# The scenes of the kill in the middle of play.


def a_creature_in_a_fight(host, stage):
    wolf = stage.creature()
    fighter = stage.enter('Fighter', dx=-10)
    host.call('debug_set_level', [fighter.guid, 60])
    engage(host, wolf, fighter.guid)
    host.wait_until(lambda: unit(host, wolf)['x'] < stage.x - 5, 'the creature did not come')
    fighter.send(0x141, struct.pack('<Q', wolf))
    host.wait_until(lambda: unit(host, wolf)['health'] < unit(host, wolf)['max_health'], 'the creature was not hurt')
    host.call('debug_force_cast_at', [fighter.guid, CURSE, wolf])
    host.call('debug_cast_at', [wolf, HOWL, wolf])
    assert has_aura(host, wolf, CURSE) and has_aura(host, wolf, HOWL) and cooldowns(host, wolf)
    spawn = spawn_row(host, wolf)
    yield
    returned(host, wolf, spawn)
    assert not cooldowns(host, wolf), 'the creature kept a cooldown'


def a_character_in_the_middle_of_a_cast(host, stage):
    wolf = stage.creature(dx=2)
    caster = stage.enter('Caster')
    guid = caster.guid
    host.call('debug_set_level', [guid, 60])
    host.call('debug_set_money', [guid, 1234])
    host.call('debug_force_cast_at', [guid, BUFF, guid])
    for spell in (REST, CONJURE):
        host.call('debug_learn_spell', [guid, spell])
        caster.send(0x12e, cast(spell))
        host.wait_until(lambda: cooldowns(host, guid), 'the Character did not cast')
    host.wait_until(lambda: host.rows(f'SELECT spell_id FROM game_pending_cast WHERE caster_guid = {guid}') == [[CONJURE]],
                    'the Character is not casting')
    engage(host, wolf, guid)
    host.wait_until(lambda: unit(host, guid)['unit_flags'] & IN_COMBAT, 'the Character is not in combat')
    [[expires]], resting, jerky = aura(host, guid, BUFF), cooldowns(host, guid), items(host, guid, JERKY)
    yield
    departed(host, stage, guid)
    client = host.log_in(guid)
    body, saved = unit(host, guid), stage.row('game_character', guid=guid)
    assert (body['x'], body['y'], body['health']) == (saved['x'], saved['y'], saved['health']), (body, saved)
    assert not body['unit_flags'] & IN_COMBAT, 'the Character is still in combat'
    keeps(aura(host, guid, BUFF)[0][0], expires, 'the Aura')
    # A departure saves cooldowns in whole seconds.
    kept = [[spell, micros(end) // 1_000_000] for spell, end in resting]
    left = [[spell, micros(end) / 1_000_000] for spell, end in cooldowns(host, guid)]
    assert left == kept, (resting, left)
    client.collect()
    assert items(host, guid, JERKY) == jerky, 'the broken cast still made its Item'


def loot_on_dead_creatures(host, stage):
    winner, passer = stage.enter('Winner'), stage.enter('Passer', dx=1)
    host.call('debug_stage_meeting_stone_group', [winner.guid, [passer.guid], False])
    fill_backpack(host, winner.guid)
    won, open_roll = stage.creature(dx=2), stage.creature(dx=3)
    for corpse in (won, open_roll):
        kill(host, winner.guid, corpse)
    for client, vote in ((passer, 0), (winner, 1)):
        client.send(0x2a0, struct.pack('<QIB', won, 0, vote))
        assert 0x2a1 in opcodes(client.collect()), 'the blade was not rolled for'
    loot = 'SELECT corpse_guid, won, withheld FROM game_corpse_loot WHERE item_entry = ' + str(BLADE)
    assert sorted(row for row in host.rows(loot) if row[0] in (won, open_roll)) == sorted(
        [[won, True, False], [open_roll, False, True]]), host.rows(loot)
    spawns = [spawn_row(host, corpse) for corpse in (won, open_roll)]
    group = sorted(host.rows('SELECT character_guid FROM game_group_member'))
    yield
    for corpse, spawn in zip((won, open_roll), spawns):
        assert not unit(host, corpse), 'a dead creature is there before its time'
        assert spawn_row(host, corpse)[1:] == spawn[1:], (spawn, spawn_row(host, corpse))
        assert not host.rows(f'SELECT id FROM game_corpse_loot WHERE corpse_guid = {corpse}'), 'its loot stayed'
    mails = host.rows(f'SELECT recipient_guid, item_stack_count FROM game_mail WHERE item_entry = {BLADE}')
    assert mails == [[winner.guid, 1]], mails
    assert not items(host, winner.guid, BLADE) and not items(host, passer.guid, BLADE)
    assert sorted(host.rows('SELECT character_guid FROM game_group_member')) == group, 'the group broke up'


def loot_in_a_chest(host, stage):
    opener = stage.enter('Opener')
    host.call('debug_spawn_gameobject_at_feet', [opener.guid, CHEST, 1])
    [[chest]] = host.rows(f'SELECT guid FROM game_gameobject WHERE template_entry = {CHEST}')
    host.call('debug_use_gameobject', [opener.guid, chest])
    loot = f'SELECT item_entry, count, withheld FROM game_corpse_loot WHERE corpse_guid = {chest}'
    assert sorted(host.rows(loot)) == [[BLADE, 1, False], [JERKY, 1, False]], host.rows(loot)
    # As a Group that rolls for the blade leaves it.
    [[slot]] = host.rows(f'SELECT slot FROM game_corpse_loot WHERE corpse_guid = {chest} AND item_entry = {BLADE}')
    host.sql(f'UPDATE game_corpse_loot SET withheld = true WHERE corpse_guid = {chest} AND item_entry = {BLADE}')
    insert(host, None, 'game_loot_roll', {'id': CHEST, 'corpse_guid': chest, 'slot': slot, 'item_entry': BLADE,
        'deadline_micros': int((time.time() + HOUR) * 1_000_000), 'resolved': False})
    before = gameobject(host, chest)
    assert before['state'] == 1, before
    yield
    # Released as by its looter: closed, and full again if nobody opens it for five minutes.
    now = gameobject(host, chest)
    released = now['respawn_at_micros'] / 1_000_000 - PARTLY_LOOTED_SECONDS
    assert Stage.killed - SLACK_SECONDS < released < time.time() + SLACK_SECONDS, (Stage.killed, now)
    assert now == before | {'state': 0, 'respawn_at_micros': now['respawn_at_micros']}, (before, now)
    assert sorted(host.rows(loot)) == [[BLADE, 1, False], [JERKY, 1, False]], host.rows(loot)


def a_disabled_spawn(host, stage):
    """What a script loads has no creature and no time, as the World Source leaves it."""
    guid = stage.creature()
    host.sql(f'UPDATE game_creature_spawn SET spawn_flags = 2 WHERE guid = {guid}')
    # SCRIPT_COMMAND_REMOVE_OBJECT, which saves no time either.
    host.call('debug_run_script_step', ['source>source', 'remove-object', guid, 0])
    host.wait_until(lambda: not unit(host, guid), 'the creature stayed')
    yield
    assert not unit(host, guid), 'the start loaded a creature that waits for its script'


def a_hunter_pet(host, stage):
    tamer = stage.enter('Tamer', race=3, cls=3)
    guid = tamer.guid
    host.call('debug_set_level', [guid, 20])
    host.call('debug_force_cast_at', [guid, TAME_BEAST, stage.creature(BOAR, dx=3)])
    live = f'SELECT pet_id, live_pet_guid FROM game_hunter_pet_protocol WHERE owner_guid = {guid}'
    [[pet, body]] = host.wait_until(lambda: host.rows(live), 'the boar was not tamed')
    assert unit(host, body)
    yield
    assert not unit(host, body), 'the pet has no owner in the world'
    assert not host.rows(live), host.rows(live)
    host.log_in(guid)
    [[again, body]] = host.wait_until(lambda: [row for row in host.rows(live) if row[1]], 'the pet did not return')
    assert again == pet and unit(host, body)['owner_guid'] == guid


def a_charmed_creature(host, stage):
    wolf, charmer = stage.creature(dx=5), stage.enter('Charmer', cls=5)
    stage.x += 5
    host.call('debug_set_level', [charmer.guid, 60])
    spawn, [[faction]] = spawn_row(host, wolf), host.rows(f'SELECT faction_template FROM game_world_entity WHERE guid = {wolf}')
    host.call('debug_force_cast_at', [charmer.guid, CHARM, wolf])
    host.wait_until(lambda: host.rows('SELECT charmed_guid, charmer_guid FROM game_charm') == [[wolf, charmer.guid]],
                    'the creature was not charmed')
    assert unit(host, wolf)['faction_template'] != faction, 'the charmed creature kept its side'
    yield
    returned(host, wolf, spawn)
    assert unit(host, wolf)['faction_template'] == faction and not unit(host, wolf)['owner_guid']


def a_totem(host, stage):
    shaman = stage.enter('Shaman', race=2, cls=7)
    host.call('debug_force_cast_at', [shaman.guid, SUMMON_TOTEM, shaman.guid])
    totems = f'SELECT guid FROM game_world_entity WHERE entry = {TOTEM}'
    assert len(host.rows(totems)) == 1
    yield
    assert not host.rows(totems), 'the totem has no owner in the world'


def a_trap(host, stage):
    trapper = stage.enter('Trapper', race=3, cls=3)
    host.call('debug_force_cast_at', [trapper.guid, PLACE_TRAP, trapper.guid])
    traps = f'SELECT guid FROM game_gameobject WHERE template_entry = {TRAP}'
    assert len(host.rows(traps)) == 1
    yield
    assert not host.rows(traps), 'the trap has no owner in the world'


def a_duel(host, stage):
    first, second = stage.enter('Dueller'), stage.enter('Rival', dx=1)
    host.call('debug_learn_spell', [first.guid, CHALLENGE])
    first.send(0x12e, cast(CHALLENGE, second.guid))
    [[flag]] = host.wait_until(lambda: host.rows('SELECT flag_guid FROM game_duel'), 'no duel began')
    [[shown]] = host.rows(f'SELECT client_id FROM game_script_object_client WHERE go_guid = {flag}')
    second.send(0x16c, struct.pack('<Q', shown))
    host.wait_until(lambda: host.rows('SELECT state FROM game_duel') != [[0]], 'the duel was not accepted')
    yield
    assert not host.rows(f'SELECT guid FROM game_gameobject WHERE guid = {flag}'), 'the flag of the duel stayed'


def a_dead_character(host, stage):
    guid = stage.enter('Corpse').guid
    host.call('debug_set_health', [guid, 0])
    assert unit(host, guid)['dead']
    yield
    stage.row('game_character_death', character_guid=guid)
    assert host.rows(f'SELECT character_guid FROM game_character_death WHERE character_guid = {guid}')
    departed(host, stage, guid)
    host.log_in(guid)
    body = unit(host, guid)
    assert body['dead'] and not body['health'] and not body['player_flags'] & GHOST, body
    assert (body['x'], body['y']) == (stage.x, stage.y), body


def an_instance(host, stage):
    """The start unloads the run, and the login of the Character that was inside loads it again."""
    source, raider = stage.creature(dx=60), stage.enter('Raider').guid
    host.call('debug_create_fixture_instance', [raider])
    instance = unit(host, raider)['instance_id']
    running, finished = 910001, 910002
    for encounter, state, data in ((running, 1, 0), (finished, 2, 5)):
        host.call('debug_encounter_set_state', [instance, encounter, state, data])
    host.call('debug_encounter_spawn_wave', [instance, running, 0, BRUTE, 2, stage.x + 40, stage.y, 0, 0])
    wave = [guid for [guid] in host.rows(f'SELECT guid FROM game_encounter_spawn WHERE instance_id = {instance}')]
    assert len(wave) == 2 and all(unit(host, guid) for guid in wave)
    copies = f'SELECT guid, source_guid FROM game_creature_spawn WHERE instance_id = {instance}'

    def copy_of_source():
        return next((unit(host, copied) for copied, origin in host.rows(copies) if origin == source), None)
    assert copy_of_source(), 'the Instance has no copy of the creature'
    states = f'SELECT encounter_id, state, payload FROM game_encounter_state WHERE instance_id = {instance}'
    yield
    found = {encounter: rest for encounter, *rest in host.rows(states)}
    assert found[finished] == [2, 5], found
    assert found.get(running, [0])[0] == 0, found
    for guid in wave:
        assert not unit(host, guid) and not spawn_row(host, guid), 'a wave of the encounter stayed'
    assert host.rows(f'SELECT instance_id FROM game_instance WHERE instance_id = {instance}'), 'the Instance is gone'
    assert not host.rows(copies), 'the start loaded an Instance that nobody is in'
    host.log_in(raider)
    assert unit(host, raider)['instance_id'] == instance, 'the Character is not in its Instance'
    body = copy_of_source()
    assert body and not body['dead'] and body['instance_id'] == instance, body
    assert host.rows(states) == [[finished, 2, 5]], host.rows(states)


def a_battleground(host, stage):
    """Two Characters without a World Session play."""
    host.call('debug_fill_battleground_queue', [WARSONG_GULCH, 1, 1, 60])
    host.call('debug_accept_battleground_invitations')
    [[instance]] = host.rows('SELECT instance_id FROM game_battleground')
    host.call('debug_skip_battleground_preparation', [instance])
    entered = host.rows('SELECT character_guid, return_map, return_x, return_y, return_z FROM game_battleground_player')
    assert len(entered) == 2 and all(unit(host, guid)['map_id'] == WARSONG_GULCH for guid, *_ in entered), entered
    yield
    for guid, *place in entered:
        assert host.rows(f'SELECT map_id, x, y, z FROM game_character WHERE guid = {guid}') == [place], guid
        assert not has_aura(host, guid, DESERTER), 'the restart made a Deserter'


def a_chat_channel(host, stage):
    talker = stage.enter('Talker')
    talker.send(0x97, b'restart\0\0')
    members = f'SELECT id FROM game_chat_channel_member WHERE character_guid = {talker.guid}'
    host.wait_until(lambda: host.rows(members), 'the Character did not join')
    yield
    assert not host.rows(members), 'the Character is still in the channel'


def a_paid_flight(host, stage):
    flyer = stage.enter('Flyer')
    guid = flyer.guid
    host.call('debug_set_money', [guid, 1000])
    master = stage.creature(VENDOR, dx=2)
    host.sql(f'UPDATE game_world_entity SET npc_flags = 9 WHERE guid = {master}')
    for number, (node, dx) in enumerate(zip(NODES, (0, 2000))):
        insert(host, None, 'game_taxi_node', {'id': node, 'client_node_id': 253 + number, 'map_id': 0, 'x': stage.x + dx,
            'y': stage.y, 'z': 0, 'name': f'Node {number}', 'mount_display_horde': 295, 'mount_display_alliance': 1147})
        insert(host, None, 'game_taxi_path_node', {'id': node, 'path_id': PATH, 'node_index': number, 'map_id': 0,
            'x': stage.x + dx, 'y': stage.y, 'z': 0, 'flags': 0, 'delay_ms': 0})
        host.sql(f'INSERT INTO game_character_taxi_node (id,character_guid,node_id) VALUES (0,{guid},{node})')
    insert(host, None, 'game_taxi_path', {'id': PATH, 'source_node_id': NODES[0], 'destination_node_id': NODES[1], 'fare': 25})
    flyer.send(0x1ad, struct.pack('<QII', master, 253, 254))
    host.wait_until(lambda: unit(host, guid)['unit_flags'] & IN_FLIGHT, 'the flight did not begin')
    yield
    departed(host, stage, guid)
    host.log_in(guid)
    body = host.wait_until(lambda: [body for body in [unit(host, guid)] if body['unit_flags'] & IN_FLIGHT],
                           'the flight did not go on')[0]
    assert body['money'] == 975 and body['x'] >= stage.x, body


IN_THE_MIDDLE = (a_creature_in_a_fight, a_character_in_the_middle_of_a_cast, a_disabled_spawn, a_hunter_pet,
                 a_charmed_creature, a_totem, a_trap, a_duel, a_dead_character, an_instance, a_battleground,
                 a_chat_channel, a_paid_flight, loot_on_dead_creatures, loot_in_a_chest)


# The scenes of the kill that the Host stays down after.


def creatures_that_came_due(host, stage):
    alive, due, later = stage.creature(), stage.creature(dx=5, respawn_secs=SHORT_SECONDS), stage.creature(dx=10)
    killer = stage.enter('Killer', dx=20)
    for guid in (due, later):
        kill(host, killer.guid, guid)
    yield
    assert unit(host, alive), 'the start did not place the living creature'
    # The first pass after the start brings back what came due in the downtime.
    host.call('debug_rearm_creature_tick', [TICK_MS])
    host.wait_until(lambda: unit(host, due), 'the creature that came due did not return')
    host.call('debug_rearm_creature_tick', [IDLE_TICK_MS])
    assert not unit(host, later), 'a creature returned before its time'
    body = unit(host, due)
    assert not body['dead'] and body['health'] == body['max_health'] and body['x'] == stage.x + 5, body


def items_that_age(host, stage):
    guid = stage.enter('Keeper').guid
    for item in (PLAY_ONLY, REAL_TIME):
        host.call('debug_grant_item', [guid, item, 1])
    [[lifetime]] = host.rows(f'SELECT guid FROM game_item_instance WHERE owner_guid = {guid} AND entry = {PLAY_ONLY}')
    yield
    departed(host, stage, guid)
    host.log_in(guid)
    # The login charges the time since the kill to an Item that counts real time.
    assert items(host, guid, PLAY_ONLY), 'the Item aged while its owner was away'
    assert not items(host, guid, REAL_TIME), 'the Item did not age in real time'
    [[left]] = host.rows(f'SELECT remaining_micros FROM game_item_lifetime WHERE item_guid = {lifetime}')
    played = stage.killed - stage.row('game_character', guid=guid)['session_start_micros'] / 1_000_000
    assert SHORT_SECONDS - played - SLACK_SECONDS <= left / 1_000_000 <= SHORT_SECONDS, left


def conjured_items(host, stage):
    """The owner left 20 minutes ago, and the last start counts as the logout."""
    client = stage.enter('Conjurer', cls=8)
    guid = client.guid
    host.call('debug_grant_item', [guid, CONJURED, 1])
    client.close()
    host.clients.remove(client)
    host.wait_until(lambda: not unit(host, guid), 'the owner is still in the world')
    host.sql(f'UPDATE game_character SET last_logout_micros = {int((time.time() - 1200) * 1_000_000)} WHERE guid = {guid}')
    yield
    host.log_in(guid)
    assert items(host, guid, CONJURED), 'the time before the start counted'


def an_aura(host, stage):
    guid = stage.enter('Buffed').guid
    host.call('debug_force_cast_at', [guid, SHORT_BUFF, guid])
    [[expires]] = aura(host, guid, SHORT_BUFF)
    yield
    departed(host, stage, guid)
    host.log_in(guid)
    assert has_aura(host, guid, SHORT_BUFF), 'the downtime ended the Aura'
    keeps(aura(host, guid, SHORT_BUFF)[0][0], expires, 'the Aura')


def a_cooldown(host, stage):
    """Spell cooldowns run in real time."""
    caster = stage.enter('Rester')
    host.call('debug_learn_spell', [caster.guid, SHORT_REST])
    caster.send(0x12e, cast(SHORT_REST))
    host.wait_until(lambda: cooldowns(host, caster.guid), 'the Character did not cast')
    yield
    assert all(micros(ready) / 1_000_000 < time.time() for [_, ready] in cooldowns(host, caster.guid))


def a_timed_quest(host, stage):
    guid = stage.enter('Courier').guid
    host.call('debug_grant_quest', [guid, ERRAND])
    quest = f'SELECT failed, deadline_micros FROM game_character_quest WHERE character_guid = {guid} AND quest_entry = {ERRAND}'
    deadline = int((time.time() + SHORT_SECONDS) * 1_000_000)
    host.sql(f'UPDATE game_character_quest SET deadline_micros = {deadline} WHERE character_guid = {guid} AND quest_entry = {ERRAND}')
    yield
    host.log_in(guid)
    [[failed, now]] = host.rows(quest)
    assert not failed, 'the downtime failed the quest'
    keeps(now, deadline, 'the quest')


def a_temporary_enchantment(host, stage):
    guid = stage.enter('Poisoner').guid
    host.call('debug_grant_item', [guid, VIAL, 1])
    [[slot]] = host.rows(f'SELECT slot FROM game_item_instance WHERE owner_guid = {guid} AND entry = {VIAL}')
    [[blade]] = host.rows(f'SELECT guid FROM game_item_instance WHERE owner_guid = {guid} AND slot = {MAIN_HAND}')
    host.call('debug_use_item_on_item', [guid, slot, MAIN_HAND])
    enchantment = f'SELECT expires_at FROM game_temporary_enchantment WHERE item_guid = {blade}'
    [[expires]] = host.wait_until(lambda: host.rows(enchantment), 'the blade was not poisoned')
    yield
    host.log_in(guid)
    left = host.rows(enchantment)
    assert left, 'the downtime ended the enchantment'
    keeps(left[0][0], expires, 'the enchantment')


def a_letter_that_expired(host, stage):
    sender, recipient = (stage.enter(name).guid for name in ('Sender', 'Recipient'))
    host.call('debug_seed_mail', [recipient, sender, 'timer: restart', 'x', 5])
    host.call('debug_age_mail_fixture', [recipient, 'timer: restart', THIRTY_DAYS - SHORT_SECONDS])
    letters = "SELECT recipient_guid, money FROM game_mail WHERE subject = 'timer: restart'"
    assert host.rows(letters) == [[recipient, 5]]
    yield
    # Without an Item it does not go back to the sender.
    host.wait_until(lambda: not host.rows(letters), 'the letter outlived its time')


OVER_A_DOWNTIME = (creatures_that_came_due, conjured_items, a_letter_that_expired, items_that_age, an_aura, a_cooldown,
                   a_timed_quest, a_temporary_enchantment)


# What the scenes ask of the world.


def unit(host, guid):
    return whole_row(host, 'game_world_entity', guid)


def gameobject(host, guid):
    return whole_row(host, 'game_gameobject', guid)


def whole_row(host, table, guid):
    [result] = host.sql(f'SELECT * FROM {table} WHERE guid = {guid}')
    names = [column['name']['some'] for column in result['schema']['elements']]
    return next((dict(zip(names, row)) for row in result['rows']), None)


def spawn_row(host, guid):
    columns = "life_seq, respawn_at, x, y, z, instance_id, spawn_flags"
    [row] = host.rows(f"SELECT {columns} FROM game_creature_spawn WHERE guid = {guid}") or [None]
    return row


def returned(host, guid, spawn):
    """The creature stands at its spawn as if nothing had happened, in the same life."""
    body = unit(host, guid)
    assert body and not body['dead'] and body['health'] == body['max_health'], body
    assert [body['x'], body['y'], body['z']] == spawn[2:5], (body, spawn)
    assert not body['unit_flags'] & IN_COMBAT and not body['target_guid'], body
    assert not host.rows(f'SELECT id FROM game_aura WHERE target_guid = {guid}'), 'the creature kept an Aura'
    assert spawn_row(host, guid) == spawn, (spawn, spawn_row(host, guid))


def departed(host, stage, guid):
    """The Character left the world at its last save, with everything that the save held."""
    now, saved = whole_row(host, 'game_character', guid), stage.row('game_character', guid=guid)
    for name in ('map_id', 'x', 'y', 'z', 'health', 'power', 'money', 'xp', 'level'):
        assert now[name] == saved[name], (name, saved[name], now[name])
    assert not now['online'], 'the Character is still in the world'
    assert now['last_logout_micros'] == saved['saved_at_micros'], 'the departure has another time than the save'
    played = (saved['saved_at_micros'] - saved['session_start_micros']) / 1_000_000
    assert abs(now['played_total_secs'] - saved['played_total_secs'] - played) <= 1, (played, saved, now)


def keeps(now, before, what):
    """An end that a downtime moves on has at least the time left that it had at the kill."""
    left, owed = micros(now) / 1_000_000 - time.time(), micros(before) / 1_000_000 - Stage.killed
    assert left >= owed - SLACK_SECONDS, f'{what} had {owed:.0f} s left and has {left:.0f}'


def micros(value):
    """SQL returns a Timestamp as a product of one number."""
    while not isinstance(value, int):
        [value] = value.values() if isinstance(value, dict) else value
    return value


def kill(host, guid, creature):
    host.call('debug_force_cast_at', [guid, KILL, creature])
    host.wait_until(lambda: unit(host, creature)['dead'], 'the creature lives')


def engage(host, creature, guid):
    host.call('debug_engage', [creature, guid])
    host.call('debug_add_threat', [creature, guid, 1000])


def aura(host, guid, spell):
    return host.rows(f'SELECT expires_at FROM game_aura WHERE target_guid = {guid} AND spell_id = {spell}')


def has_aura(host, guid, spell):
    return bool(aura(host, guid, spell))


def cooldowns(host, guid):
    return sorted(host.rows(f'SELECT spell_id, ready_at FROM game_spell_cd WHERE caster_guid = {guid}'))


def items(host, guid, entry):
    return sum(count for [count] in host.rows(
        f'SELECT stack_count FROM game_item_instance WHERE owner_guid = {guid} AND entry = {entry}'))


def fill_backpack(host, guid):
    used = {slot for [slot] in host.rows(f'SELECT slot FROM game_item_instance WHERE owner_guid = {guid}')}
    for _ in set(range(23, 39)) - used:
        host.call('debug_grant_item', [guid, JERKY, 20])


# The fixtures.


def prepare(host):
    blade, jerky, wolf = f'entry = {BLADE}', f'entry = {JERKY}', f'entry = {WOLF}'
    # A creature that lives for the whole check and hurts nobody much.
    copy(host, 'game_creature_template', wolf, entry=BRUTE, health=1_000_000, max_level_health=1_000_000, aggro_range=0)
    copy(host, 'game_creature_template', wolf, entry=TOTEM, creature_type=11)
    loot = {'chance_bp': 10000, 'count': 1, 'group_id': 0}
    insert(host, None, 'game_creature_loot', {'id': 5091000, 'creature_entry': BRUTE, 'item_entry': BLADE} | loot)
    for number, item in enumerate((BLADE, JERKY)):
        insert(host, None, 'game_gameobject_loot', {'id': 5091000 + number, 'loot_id': CHEST, 'item_entry': item,
            'quest_only': False} | loot)

    copy(host, 'game_item_template', jerky, entry=PLAY_ONLY, duration_secs=SHORT_SECONDS)
    copy(host, 'game_item_template', jerky, entry=REAL_TIME, duration_secs=SHORT_SECONDS, item_flags=0x10000)
    copy(host, 'game_item_template', jerky, entry=CONJURED, item_flags=0x2)
    copy(host, 'game_item_template', jerky, entry=VIAL, spellid_1=POISON, spelltrigger_1=0)
    assert host.rows(f'SELECT entry FROM game_item_template WHERE {blade}')
    insert(host, None, 'game_item_enchantment', {'id': ENCHANTMENT, 'enchant_id': ENCHANTMENT, 'effect_index': 0, 'kind': 1,
        'amount': 0, 'spell_id': 0, 'school_mask': 0})
    insert(host, None, 'game_quest_template', {'entry': ERRAND, 'min_level': 0, 'quest_level': 1, 'title': 'Errand',
        'reward_money': 0, 'reward_xp': 0, 'limit_time': SHORT_SECONDS})

    for entry, kind in ((TRAP, 6), (CHEST, 3), (DUEL_FLAG, 16)):
        insert(host, None, 'game_gameobject_template', {'entry': entry, 'type_id': kind, 'display_id': 787,
            'name': f'Fixture {entry}', 'data0': 0, 'data1': CHEST if kind == 3 else 0, 'gather_skill_line': 0,
            'respawn_secs': 0, 'gather_gray': 0, 'lock_id': 0, 'size': 1.0})
    insert(host, None, 'game_gameobject_trap', {'entry': TRAP, 'spell_id': CURSE, 'cooldown_secs': 0})

    # E_DAMAGE 1, E_CREATE_ITEM 7, E_DUEL 34, E_ENCHANT_ITEM_TEMPORARY 0x29, E_PLACE_TRAP 0x36, E_SUMMON_TOTEM 0x40,
    # A_CONTROL 0xB0 with M_CHARM and an Aura of kind 6, A_INERT 0xB9. Targets: self 0, enemy 1, ally 2.
    hour, short = HOUR * 1000, SHORT_SECONDS * 1000
    always_hits = 0x6000
    spell(host, BUFF, 0xB9, duration_ms=hour)
    spell(host, SHORT_BUFF, 0xB9, duration_ms=short)
    spell(host, CURSE, 0xB9, 1, duration_ms=hour, is_negative=True, cast_flags=always_hits)
    spell(host, HOWL, 0xB9, duration_ms=hour, cooldown_ms=hour)
    spell(host, REST, 0xB9, duration_ms=1000, cooldown_ms=hour)
    spell(host, SHORT_REST, 0xB9, duration_ms=1000, cooldown_ms=short)
    spell(host, CONJURE, 7, 2, effect={'base_points': 1, 'p0': JERKY, 'p0_kind': 8}, cast_time_ms=hour)
    spell(host, KILL, 1, 1, effect={'base_points': 10_000_000}, is_negative=True, cast_flags=always_hits)
    spell(host, CHARM, 0xB0, 1, effect={'base_points': 60, 'p0': 5, 'p0_kind': 3, 'p1': 6}, duration_ms=hour,
          is_negative=True, cast_flags=always_hits)
    spell(host, SUMMON_TOTEM, 0x40, effect={'base_points': 5, 'die_sides': 1, 'p0': TOTEM, 'p0_kind': 9, 'p1': 1},
          duration_ms=hour, max_duration_ms=hour)
    spell(host, PLACE_TRAP, 0x36, effect={'p0': TRAP, 'p0_kind': 13, 'radius_yd': 2.0}, duration_ms=hour)
    spell(host, POISON, 0x29, effect={'base_points': SHORT_SECONDS, 'p0': ENCHANTMENT, 'p0_kind': 10})
    spell(host, CHALLENGE, 34, 1, effect={'p0': DUEL_FLAG, 'p0_kind': 13})
    if not host.rows(f'SELECT spell_id FROM game_spell WHERE spell_id = {DESERTER}'):
        spell(host, DESERTER, 0xBE, duration_ms=hour)
    prepare_warsong_gulch(host)


def prepare_warsong_gulch(host):
    insert(host, None, 'game_battleground_template', {'kind': 2, 'map_id': WARSONG_GULCH, 'min_players_per_team': 1,
        'max_players_per_team': 10, 'min_level': 1, 'max_level': 60, 'alliance_win_spell': 0, 'alliance_lose_spell': 0,
        'horde_win_spell': 0, 'horde_lose_spell': 0, 'alliance_start_loc': 769, 'horde_start_loc': 770,
        'alliance_start_o': 0.0, 'horde_start_o': 0.0, 'player_loot_id': 0})
    starts = ((1523, 1481, 352), (933, 1433, 345))
    for number in range(4):
        x, y, z = starts[number % 2]
        insert(host, None, 'game_graveyard', {'id': 769 + number, 'map_id': WARSONG_GULCH, 'x': x, 'y': y, 'z': z, 'o': 0.0,
            'name': 'Fixture'})


def copy(host, table, condition, **changes):
    [result] = host.sql(f'SELECT * FROM {table} WHERE {condition}')
    names = [column['name']['some'] for column in result['schema']['elements']]
    insert(host, None, table, dict(zip(names, result['rows'][0])) | changes)


def spell(host, number, kind, target=0, effect=None, **columns):
    insert(host, None, 'game_spell', {'spell_id': number, 'name': f'Fixture {number}', 'power_type': 0, 'cost': 0,
        'cast_time_ms': 0, 'gcd_ms': 0, 'cooldown_ms': 0, 'range_yd': 30, 'duration_ms': 0, 'school_mask': 1,
        'dispel_type': 0, 'mechanic': 0, 'max_stacks': 0, 'aura_interrupt': 0, 'attributes': 0, 'spell_level': 1,
        'max_level': 0, 'is_negative': False} | columns)
    insert(host, None, 'game_spell_effect', {'id': number << 2, 'spell_id': number, 'effect_index': 0, 'kind': kind,
        'base_points': 0, 'die_sides': 0, 'per_level': 0.0, 'period_ms': 0, 'target': target, 'radius_yd': 0.0,
        'chain_targets': 0, 'trigger_spell': 0, 'effect_mechanic': 0, 'p0': 0, 'p0_kind': 0, 'p1': 0, 'script_id': 0}
        | (effect or {}))


def named_tables(group):
    """The names in one list of `module/src/restart_tables.rs`."""
    source = (ROOT / 'module/src/restart_tables.rs').read_text()
    return re.findall(r'"(game_\w+)"', re.search(rf'const {group}: .*?\n\];', source, re.DOTALL)[0])


class StartLog:
    """Every Shard Start in the commit log, with the rows of the tables it may write before and after."""

    def __init__(self, host):
        self.host = host
        self.names = dict(host.rows('SELECT table_id, table_name FROM st_table'))
        self.layouts = stored_tables.row_layouts(host)
        self.settled = named_tables('SETTLED')
        self.readers = {name: stored_tables.reader(host, name) for name in self.settled}
        self.checked = {}
        self.marks, self.starts, self.disconnects = [], [], []

    def transactions(self, rows=None):
        return stored_tables.logged_transactions(sorted(self.host.data.glob('replicas/*/clog/*.log')), self.layouts,
                                                 rows, self.checked)

    def length(self):
        return sum(1 for _ in self.transactions())

    def mark(self):
        """The next transaction is that of a Shard Start, unless the start writes nothing durable."""
        self.marks.append(self.length())

    def read(self):
        """Collects the rows before and after each marked start, and the tables that it changed."""
        rows = {number: set() for number, _ in self.readers.values()}

        def snapshot():
            return {name: frozenset(rows[number]) for name, (number, _) in self.readers.items()}

        before, opening = {}, False
        for index, (reducer, changed) in enumerate(self.transactions(rows)):
            # The Host ends the connections of the last run before it lets anything else on the Shard.
            opening = index in before or opening and reducer in (DISCONNECT, None)
            if opening and reducer == DISCONNECT:
                self.disconnects.append({self.names[table] for table in changed})
            if index in before:
                started = reducer == START
                after = snapshot() if started else before[index]
                self.starts.append((before[index], after, {self.names[table] for table in changed} if started else set()))
            if index + 1 in self.marks:
                before[index + 1] = snapshot()
        # A mark at the end of the log has no transaction after it.
        self.starts += [(before[mark], before[mark], set()) for mark in self.marks[len(self.starts):]]

    def decoded(self, name, rows):
        _, read = self.readers[name]
        return [read(row) for row in rows]

    def starts_write_only_named_tables(self):
        written = set().union(*(changed for _, _, changed in self.starts))
        others = {name for name in written if not name.startswith('st_')} - {*self.settled}
        assert not others, f'a start wrote {sorted(others)}'

    def starts_leave_nothing_of_the_last_run(self):
        """The Host itself empties the Volatile Tables, so this looks at the durable ones."""
        left = set()
        for before, after, _ in self.starts:
            left.update(name for name in ENDED if after[name])
            left.update(name for name, column in OF_CREATURES.items()
                        if any(row[column] >> 52 in CREATURE for row in self.decoded(name, before[name] & after[name])))
        assert not left, f'a start left rows of the last run in {sorted(left)}'
        never = [name for name in (*ENDED, *OF_CREATURES) if not any(before[name] for before, *_ in self.starts)]
        print(f'no scene had rows in {never}', flush=True)

    def disconnects_after_a_start_write_nothing(self):
        """The start has settled every Character, and nobody hears of a disconnect that fails."""
        assert self.disconnects, 'the log holds no disconnect of a connection from before a start'
        written = {name for changed in self.disconnects for name in changed if not name.startswith('st_')}
        assert not written, f'a disconnect after a start wrote {sorted(written)}'

    def a_second_start_writes_nothing(self):
        before, after, _ = self.starts[-1]

        def lasting(name, rows):
            return sorted(repr({column: value for column, value in row.items() if column != OWN_TIME.get(name)})
                          for row in self.decoded(name, rows))

        written = [name for name in self.settled if lasting(name, before[name] - after[name])
                   != lasting(name, after[name] - before[name])]
        assert not written, f'the second start wrote {written}'
